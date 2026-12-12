//! Pieces of the app shell that are not the sidebar: the keyboard shortcut sheet (F1), the
//! notification centre and reading Windows' accent colour.

use crate::i18n::t;
use crate::kit;
use crate::theme::{self, Palette};
use eframe::egui::{self, Color32, RichText, Sense, Stroke};

/// (group, [(keys, what)]). Texts are translated when drawn.
const SHORTCUTS: &[(&str, &[(&str, &str)])] = &[
    (
        "Chung",
        &[
            ("Ctrl+K", "Bảng lệnh: công cụ, kết nối, request, thư mục, lệnh"),
            ("Ctrl+1 … Ctrl+0", "Chuyển công cụ (theo thứ tự trên thanh bên)"),
            ("Ctrl+\\", "Bật/tắt xem hai công cụ cạnh nhau"),
            ("F1", "Bảng phím tắt này"),
            ("Ctrl+Shift+N", "Trung tâm thông báo"),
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
            ("Ctrl+/", "Bật/tắt comment dòng"),
            ("Ctrl+B", "Bật/tắt sidebar"),
            ("Ctrl+Shift+E / F / G", "Explorer / Tìm trong thư mục / Source Control"),
            ("Ctrl+Shift+H", "Thay thế trong thư mục"),
            ("Ctrl+`", "Bật/tắt Terminal"),
            ("Ctrl+Shift+V", "Xem trước Markdown"),
        ],
    ),
    (
        "Database",
        &[
            ("Ctrl+Enter", "Chạy query (hoặc phần đang chọn)"),
            ("Ctrl+F", "Bộ lọc (Filter Wizard)"),
            ("Ctrl+R", "Áp dụng bộ lọc"),
            ("Ctrl+S", "Lưu thay đổi trong lưới"),
        ],
    ),
    ("API", &[("Ctrl+Enter", "Gửi request"), ("Ctrl+S", "Lưu vào Relay"), ("Ctrl+T", "Request mới"), ("Ctrl+W", "Đóng tab")]),
    ("Git", &[("Ctrl+Enter", "Commit (trong ô message)")]),
    ("Terminal", &[("Ctrl+Shift+T", "Tab mới"), ("Ctrl+Shift+W", "Đóng tab"), ("Ctrl+= / Ctrl+-", "Cỡ chữ"), ("Ctrl+Shift+F", "Tìm trong output")]),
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
];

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
            ui.add(egui::TextEdit::singleline(q).hint_text(t("Lọc…")).desired_width(220.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if kit::icon_btn(ui, p, "close", t("Đóng (Esc)")).clicked() {
                    *open = false;
                }
            });
        });
        ui.add_space(10.0);
        let ql = q.trim().to_lowercase();
        egui::ScrollArea::vertical().max_height(ctx.content_rect().height() * 0.7).show(ui, |ui| {
            ui.columns(2, |cols| {
                let mut h = [0.0f32; 2];
                for (g, list) in SHORTCUTS {
                    let rows: Vec<&(&str, &str)> = list.iter().filter(|(k, w)| ql.is_empty() || k.to_lowercase().contains(&ql) || t(w).to_lowercase().contains(&ql) || t(g).to_lowercase().contains(&ql)).collect();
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
                            let lw = (ui.available_width() - 150.0).max(80.0);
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
                        if !list.is_empty() && ui.small_button(t("Xoá hết")).clicked() {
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
    let _ = Sense::hover();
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
