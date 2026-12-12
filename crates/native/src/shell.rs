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
            ("F1", "Bảng phím tắt này"),
            ("Ctrl+Shift+N", "Trung tâm thông báo"),
            ("Ctrl+Alt+L", "Khoá DevSuite (Windows Hello)"),
        ],
    ),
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
        ],
    ),
    ("API", &[("Ctrl+Enter", "Gửi request"), ("Ctrl+S", "Lưu vào Relay"), ("Ctrl+T", "Request mới"), ("Ctrl+W", "Đóng tab")]),
    ("Git", &[("Ctrl+Enter", "Commit (trong ô message)"), ("F5", "Làm mới")]),
    ("Terminal", &[("Ctrl+Shift+T", "Tab mới"), ("Ctrl+Shift+W", "Đóng tab"), ("Ctrl+= / Ctrl+-", "Cỡ chữ"), ("Ctrl+Shift+F", "Tìm trong output")]),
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
            ("Esc", "Bỏ chọn"),
        ],
    ),
    ("Lịch", &[("R / F5", "Tải lại")]),
    (
        "Mermaid",
        &[
            ("Ctrl+Enter", "Vẽ lại"),
            ("Ctrl+S", "Lưu file"),
            ("Ctrl+/", "Bật/tắt comment %%"),
            ("Ctrl+lăn chuột", "Phóng to / thu nhỏ"),
            ("Nhấp đúp", "Vừa khung"),
            ("Esc", "Thoát toàn màn"),
        ],
    ),
    ("Gõ Việt", &[("Ctrl+Shift / Alt+Z", "Chuyển Việt/Anh trong mọi ứng dụng (theo cài đặt)")]),
];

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
    let m = egui::Modal::new(egui::Id::NULL.with("shortcuts")).frame(egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(12).inner_margin(20)).show(ctx, |ui| {
        ui.set_width(760.0f32.min(ctx.content_rect().width() - 80.0));
        ui.horizontal(|ui| {
            ui.label(RichText::new(t("Phím tắt")).size(18.0).family(theme::semibold()));
            ui.add_space(12.0);
            let r = ui.add(egui::TextEdit::singleline(q).id(egui::Id::NULL.with("shortcuts-q")).hint_text(t("Lọc…")).desired_width(220.0).min_size(egui::vec2(0.0, 24.0)));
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
        ui.add_space(10.0);
        let ql = fold_text(q.trim());
        egui::ScrollArea::vertical().max_height(ctx.content_rect().height() * 0.7).show(ui, |ui| {
            if !SHORTCUTS.iter().any(|(g, list)| list.iter().any(|(k, w)| row_matches(&ql, g, k, w))) {
                kit::empty_state(ui, p, "keyboard", RichText::new(crate::i18n::tf(format!("Không có kết quả cho “{}”", q.trim()))).size(14.0).color(p.fg), t("Thử từ khác hoặc ngắn hơn. Gõ không dấu cũng được."), |_| {});
                return;
            }
            ui.columns(2, |cols| {
                let mut h = [0.0f32; 2];
                for (g, list) in SHORTCUTS {
                    let rows: Vec<&(&str, &str)> = list.iter().filter(|(k, w)| row_matches(&ql, g, k, w)).collect();
                    if rows.is_empty() {
                        continue;
                    }
                    // Fill the shorter column.
                    let c = if h[0] <= h[1] { 0 } else { 1 };
                    h[c] += 30.0 + rows.len() as f32 * 26.0;
                    let ui = &mut cols[c];
                    ui.add_space(6.0);
                    ui.label(RichText::new(t(g).to_uppercase()).size(11.0).family(theme::semibold()).color(p.accent));
                    ui.add_space(2.0);
                    for (k, w) in rows {
                        ui.horizontal(|ui| {
                            ui.set_min_height(24.0);
                            // The keys keep their width; the text takes the rest (cut with … if need be).
                            let gap = ui.spacing().item_spacing.x;
                            let keys_w: f32 = k.split(" / ").map(|part| ui.fonts_mut(|f| f.layout_no_wrap(t(part).to_string(), egui::FontId::monospace(11.5), p.fg2).size().x) + 14.0 + gap).sum();
                            let lw = (ui.available_width() - keys_w - 8.0).max(60.0);
                            ui.allocate_ui_with_layout(egui::vec2(lw, 22.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                ui.set_min_width(lw);
                                ui.add(egui::Label::new(RichText::new(t(w)).color(p.fg)).truncate()).on_hover_text(t(w));
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                for part in k.split(" / ").collect::<Vec<_>>().into_iter().rev() {
                                    keycap(ui, p, part);
                                }
                            });
                        });
                    }
                }
            });
        });
    });
    if m.should_close() {
        *open = false;
    }
}

fn keycap(ui: &mut egui::Ui, p: &Palette, k: &'static str) {
    egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(5).inner_margin(egui::Margin::symmetric(6, 1)).show(ui, |ui| {
        ui.label(RichText::new(t(k)).size(11.5).monospace().color(p.fg2));
    });
}

fn ago(at: i64) -> String {
    let d = (chrono::Local::now().timestamp() - at).max(0);
    match d {
        0..=59 => t("vừa xong").to_string(),
        60..=3599 => crate::i18n::tf(format!("{} phút trước", d / 60)),
        _ => chrono::DateTime::from_timestamp(at, 0).map(|x| x.with_timezone(&chrono::Local).format("%H:%M").to_string()).unwrap_or_default(),
    }
}

/// The notification centre: a panel next to the sidebar listing every message of this session.
pub fn notes_ui(ctx: &egui::Context, p: &Palette, open: &mut bool, left: f32) {
    if !*open {
        return;
    }
    kit::notes_read(ctx);
    let (list, _) = kit::notes(ctx);
    let screen = ctx.content_rect();
    let h = (screen.height() - 40.0).min(560.0);
    let area = egui::Area::new(egui::Id::NULL.with("notes-panel")).order(egui::Order::Foreground).fixed_pos(egui::pos2(left + 8.0, screen.bottom() - h - 12.0)).show(ctx, |ui| {
        egui::Frame::new()
            .fill(p.bg)
            .stroke(Stroke::new(1.0, p.border))
            .corner_radius(10)
            .shadow(egui::epaint::Shadow { offset: [0, 10], blur: 32, spread: 0, color: Color32::from_black_alpha(if p.dark { 120 } else { 40 }) })
            .inner_margin(12)
            .show(ui, |ui| {
                ui.set_width(380.0);
                ui.set_height(h - 24.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(t("Thông báo")).size(15.0).family(theme::semibold()));
                    ui.label(RichText::new(list.len().to_string()).color(p.fg3));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if kit::icon_btn(ui, p, "close", t("Đóng")).clicked() {
                            *open = false;
                        }
                        if !list.is_empty() && kit::btn(ui, p, "trash", t("Xoá hết")).clicked() {
                            kit::notes_clear(ctx);
                        }
                    });
                });
                ui.separator();
                if list.is_empty() {
                    kit::empty_state(ui, p, "info", t("Chưa có thông báo"), t("Kết quả lưu, gửi, lỗi… của các công cụ sẽ nằm ở đây."), |_| {});
                    return;
                }
                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    for n in list.iter().rev() {
                        let color = match n.kind {
                            kit::Kind::Info => p.accent,
                            kit::Kind::Ok => kit::GREEN,
                            kit::Kind::Error => kit::RED,
                        };
                        let fr = egui::Frame::new().fill(p.bg2).corner_radius(8).inner_margin(egui::Margin { left: 12, right: 10, top: 7, bottom: 7 }).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.add(egui::Label::new(RichText::new(&n.text).color(p.fg)).wrap());
                            ui.label(RichText::new(format!("{} · {}", if n.tool.is_empty() { "DevSuite" } else { &n.tool }, ago(n.at))).size(11.0).color(p.fg3));
                        });
                        let r = fr.response.rect;
                        ui.painter().rect_filled(egui::Rect::from_min_size(r.min, egui::vec2(3.0, r.height())), egui::CornerRadius { nw: 8, sw: 8, ne: 0, se: 0 }, color);
                        fr.response.context_menu(|ui| {
                            if ui.button(t("Copy nội dung")).clicked() {
                                ui.ctx().copy_text(n.text.clone());
                                ui.close();
                            }
                        });
                        ui.add_space(4.0);
                    }
                });
            });
    });
    // Click outside closes.
    if ctx.input(|i| i.pointer.any_pressed()) && !area.response.contains_pointer() && ctx.input(|i| i.pointer.interact_pos()).is_some_and(|p| p.x > left) {
        *open = false;
    }
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        *open = false;
    }
}

/// Windows' accent colour (Settings → Personalisation → Colours), if it can be read.
pub fn windows_accent() -> Option<[u8; 3]> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let out = std::process::Command::new("reg").args(["query", r"HKCU\Software\Microsoft\Windows\DWM", "/v", "AccentColor"]).creation_flags(0x0800_0000).output().ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        let hex = text.split_whitespace().find(|w| w.starts_with("0x"))?;
        let v = u32::from_str_radix(hex.trim_start_matches("0x"), 16).ok()?;
        // ABGR
        Some([(v & 0xff) as u8, ((v >> 8) & 0xff) as u8, ((v >> 16) & 0xff) as u8])
    }
    #[cfg(not(windows))]
    {
        None
    }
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
    fn every_group_has_shortcuts_and_the_asked_ones_are_listed() {
        assert!(SHORTCUTS.iter().all(|(_, l)| !l.is_empty()));
        let has = |g: &str, k: &str| SHORTCUTS.iter().any(|(x, l)| *x == g && l.iter().any(|(y, _)| *y == k));
        assert!(has("Lịch", "R / F5"));
        assert!(has("Code: dòng", "Ctrl+Shift+K"));
        assert!(has("Code: dòng", "Ctrl+J"));
        assert!(has("Database", "Ctrl+Shift+Enter"));
        assert!(has("Git", "Ctrl+Enter"));
        assert!(has("OneDrive", "F2"));
    }
}
