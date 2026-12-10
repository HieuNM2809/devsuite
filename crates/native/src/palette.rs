//! The app-wide command palette (Ctrl+K), like the WebView app's quick pick (`.qp`): type to
//! filter tools, appearance presets and commands, arrows to move, Enter to run.

use crate::icons;
use crate::theme::{self, Palette};
use eframe::egui::{self, Key, RichText, Sense, Stroke};

#[derive(Default)]
pub struct PaletteUi {
    pub open: bool,
    q: String,
    sel: usize,
    focus: bool,
}

pub struct Item {
    pub icon: &'static str,
    pub title: String,
    pub desc: String,
    pub key: String,
    pub id: String,
}

impl Item {
    pub fn new(icon: &'static str, title: impl Into<String>, desc: impl Into<String>, key: impl Into<String>, id: impl Into<String>) -> Self {
        Self { icon, title: title.into(), desc: desc.into(), key: key.into(), id: id.into() }
    }
}

/// Fuzzy match: every query character appears in order. Lower score is better.
fn score(q: &str, text: &str) -> Option<usize> {
    if q.is_empty() {
        return Some(0);
    }
    let t = text.to_lowercase();
    if let Some(i) = t.find(q) {
        return Some(i);
    }
    let mut pos = 0;
    let mut gaps = 0;
    for c in q.chars() {
        let rest = &t[pos..];
        let i = rest.find(c)?;
        gaps += i;
        pos += i + c.len_utf8();
    }
    Some(100 + gaps)
}

impl PaletteUi {
    pub fn new(open: bool) -> Self {
        Self { open, ..Default::default() }
    }

    /// Draws the palette when open; returns the id of the chosen item.
    pub fn ui(&mut self, ctx: &egui::Context, p: &Palette, items: &[Item]) -> Option<String> {
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, Key::K)) {
            self.open = !self.open;
        }
        if !self.open {
            self.focus = false;
            return None;
        }
        let q = self.q.trim().to_lowercase();
        let mut list: Vec<(usize, &Item)> = items.iter().filter_map(|it| score(&q, &format!("{} {}", it.title, it.desc)).map(|s| (s, it))).collect();
        list.sort_by_key(|(s, _)| *s);
        self.sel = self.sel.min(list.len().saturating_sub(1));
        let mut chosen = None;
        let (up, down, enter, esc) = ctx.input(|i| (i.key_pressed(Key::ArrowUp), i.key_pressed(Key::ArrowDown), i.key_pressed(Key::Enter), i.key_pressed(Key::Escape)));
        if esc {
            self.close();
            return None;
        }
        if down && !list.is_empty() {
            self.sel = (self.sel + 1) % list.len();
        }
        if up && !list.is_empty() {
            self.sel = (self.sel + list.len() - 1) % list.len();
        }
        if enter {
            chosen = list.get(self.sel).map(|(_, it)| it.id.clone());
        }
        // Dim the app behind.
        let screen = ctx.content_rect();
        let bg = egui::Area::new(egui::Id::NULL.with("pal-dim")).order(egui::Order::Foreground).fixed_pos(screen.min).show(ctx, |ui| {
            let (r, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter().rect_filled(r, 0.0, egui::Color32::from_black_alpha(if p.dark { 90 } else { 50 }));
            resp
        });
        if bg.inner.clicked() {
            self.close();
            return None;
        }
        let w = 620.0f32.min(screen.width() - 40.0);
        egui::Area::new(egui::Id::NULL.with("pal"))
            .order(egui::Order::Tooltip)
            .fixed_pos(egui::pos2(screen.center().x - w / 2.0, screen.top() + 60.0))
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(p.bg2)
                    .stroke(Stroke::new(1.0, p.border))
                    .corner_radius(8)
                    .shadow(egui::epaint::Shadow { offset: [0, 16], blur: 48, spread: 0, color: egui::Color32::from_black_alpha(if p.dark { 130 } else { 50 }) })
                    .show(ui, |ui| {
                        ui.set_width(w);
                        egui::Frame::new().fill(p.bg).corner_radius(egui::CornerRadius { nw: 8, ne: 8, sw: 0, se: 0 }).inner_margin(egui::Margin::symmetric(12, 8)).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                icons::show(ui, "search", 16.0, p.fg3);
                                let r = ui.add(egui::TextEdit::singleline(&mut self.q).frame(egui::Frame::NONE).hint_text(crate::i18n::t("Mở công cụ, đổi giao diện, chạy lệnh…")).font(egui::FontId::proportional(14.0)).desired_width(f32::INFINITY));
                                if !self.focus {
                                    r.request_focus();
                                    self.focus = true;
                                }
                                if r.changed() {
                                    self.sel = 0;
                                }
                            });
                        });
                        ui.painter().hline(ui.min_rect().x_range(), ui.cursor().top(), Stroke::new(1.0, p.border));
                        egui::ScrollArea::vertical().max_height(screen.height() * 0.5).show(ui, |ui| {
                            ui.add_space(4.0);
                            if list.is_empty() {
                                ui.add_space(8.0);
                                ui.vertical_centered(|ui| ui.label(RichText::new(crate::i18n::t("Không có lệnh phù hợp")).color(p.fg3)));
                                ui.add_space(8.0);
                            }
                            for (i, (_, it)) in list.iter().enumerate() {
                                let (r, resp) = ui.allocate_exact_size(egui::vec2(w, 30.0), Sense::click());
                                let r = r.shrink2(egui::vec2(4.0, 1.0));
                                if i == self.sel {
                                    ui.painter().rect_filled(r, 4.0, p.sel);
                                    if up || down {
                                        ui.scroll_to_rect(r, None);
                                    }
                                } else if resp.hovered() {
                                    ui.painter().rect_filled(r, 4.0, p.bg3);
                                }
                                icons::paint(ui, egui::Rect::from_center_size(egui::pos2(r.left() + 16.0, r.center().y), egui::vec2(16.0, 16.0)), it.icon, 16.0, p.fg2);
                                let t = ui.painter().text(egui::pos2(r.left() + 34.0, r.center().y), egui::Align2::LEFT_CENTER, &it.title, egui::FontId::proportional(13.0), p.fg);
                                ui.painter().text(egui::pos2(t.right() + 10.0, r.center().y), egui::Align2::LEFT_CENTER, &it.desc, egui::FontId::proportional(12.0), p.fg3);
                                ui.painter().text(egui::pos2(r.right() - 10.0, r.center().y), egui::Align2::RIGHT_CENTER, &it.key, egui::FontId::proportional(11.5), p.fg3);
                                if resp.clicked() {
                                    chosen = Some(it.id.clone());
                                }
                            }
                            ui.add_space(4.0);
                        });
                    });
            });
        if chosen.is_some() {
            self.close();
        }
        chosen
    }

    fn close(&mut self) {
        self.open = false;
        self.q.clear();
        self.sel = 0;
    }
}

/// The presets as palette items (`theme:<id>`).
pub fn theme_items(current: &str) -> Vec<Item> {
    theme::PRESETS
        .iter()
        .map(|t| Item::new(if t.dark { "moon" } else { "sun" }, crate::i18n::tf(format!("Giao diện: {}", t.label)), if t.id == current { "current" } else { "" }, "", format!("theme:{}", t.id)))
        .collect()
}
