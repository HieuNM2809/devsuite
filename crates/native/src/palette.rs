//! The app-wide command palette (Ctrl+K), like VS Code's quick open and Raycast: type to find
//! tools, database connections, saved API requests, recent folders and repositories, Mermaid
//! samples, appearance presets and commands. Arrows to move, Enter to run, Esc to close.
//! With no query, recently run entries come first, then every group.

use crate::icons;
use crate::theme::{self, Palette};
use eframe::egui::{self, Key, RichText, Sense, Stroke};

#[derive(Default)]
pub struct PaletteUi {
    pub open: bool,
    q: String,
    sel: usize,
    focus: bool,
    /// Ids of the last run entries, newest first.
    pub recent: Vec<String>,
}

pub struct Item {
    pub icon: &'static str,
    pub title: String,
    pub desc: String,
    pub key: String,
    pub id: String,
    pub group: &'static str,
}

impl Item {
    pub fn new(icon: &'static str, title: impl Into<String>, desc: impl Into<String>, key: impl Into<String>, id: impl Into<String>) -> Self {
        Self { icon, title: title.into(), desc: desc.into(), key: key.into(), id: id.into(), group: "" }
    }

    pub fn group(mut self, g: &'static str) -> Self {
        self.group = g;
        self
    }
}

/// Fuzzy match: every query character appears in order. Lower score is better; also returns
/// the matched character positions in `text` (for highlighting).
fn score(q: &str, text: &str) -> Option<(usize, Vec<usize>)> {
    if q.is_empty() {
        return Some((0, vec![]));
    }
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let qc: Vec<char> = q.chars().collect();
    // Whole substring first, earlier is better; a match at a word start wins.
    let ts: String = t.iter().collect();
    if let Some(b) = ts.find(q) {
        let i = ts[..b].chars().count();
        let word = i == 0 || !t[i - 1].is_alphanumeric();
        return Some((if word { i / 4 } else { 10 + i }, (i..i + qc.len()).collect()));
    }
    let mut pos = 0;
    let mut gaps = 0;
    let mut hits = vec![];
    for c in qc {
        if c == ' ' {
            continue;
        }
        let i = t[pos..].iter().position(|x| *x == c)?;
        gaps += i;
        hits.push(pos + i);
        pos += i + 1;
    }
    Some((100 + gaps, hits))
}

enum Row<'a> {
    Head(String),
    Item(&'a Item, Vec<usize>),
}

impl PaletteUi {
    pub fn new(open: bool) -> Self {
        Self { open, ..Default::default() }
    }

    fn remember(&mut self, id: &str) {
        self.recent.retain(|r| r != id);
        self.recent.insert(0, id.to_string());
        self.recent.truncate(8);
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
        let mut rows: Vec<Row> = vec![];
        if q.is_empty() {
            let recent: Vec<&Item> = self.recent.iter().filter_map(|id| items.iter().find(|it| &it.id == id)).take(5).collect();
            if !recent.is_empty() {
                rows.push(Row::Head(crate::i18n::t("Gần đây").into()));
                rows.extend(recent.into_iter().map(|it| Row::Item(it, vec![])));
            }
            let mut groups: Vec<&'static str> = vec![];
            for it in items {
                if !groups.contains(&it.group) {
                    groups.push(it.group);
                }
            }
            for g in groups {
                let list: Vec<&Item> = items.iter().filter(|it| it.group == g).collect();
                if !g.is_empty() {
                    let extra = if list.len() > 8 { format!("  ·  {} / {}", 8, list.len()) } else { String::new() };
                    rows.push(Row::Head(format!("{}{extra}", crate::i18n::t(g))));
                }
                rows.extend(list.into_iter().take(8).map(|it| Row::Item(it, vec![])));
            }
        } else {
            let mut list: Vec<(usize, &Item, Vec<usize>)> = items
                .iter()
                .filter_map(|it| {
                    let (s, hits) = score(&q, &it.title).or_else(|| score(&q, &format!("{} {} {}", it.title, it.desc, crate::i18n::t(it.group))).map(|(s, _)| (s + 50, vec![])))?;
                    // Recently used entries rank a little higher.
                    let bonus = self.recent.iter().position(|r| r == &it.id).map_or(0, |i| 8 - i);
                    Some((s.saturating_sub(bonus), it, hits))
                })
                .collect();
            list.sort_by_key(|(s, _, _)| *s);
            rows.extend(list.into_iter().take(80).map(|(_, it, h)| Row::Item(it, h)));
        }
        let n_items = rows.iter().filter(|r| matches!(r, Row::Item(..))).count();
        self.sel = self.sel.min(n_items.saturating_sub(1));
        let mut chosen = None;
        let (up, down, enter, esc) = ctx.input(|i| (i.key_pressed(Key::ArrowUp), i.key_pressed(Key::ArrowDown), i.key_pressed(Key::Enter), i.key_pressed(Key::Escape)));
        if esc {
            self.close();
            return None;
        }
        if down && n_items > 0 {
            self.sel = (self.sel + 1) % n_items;
        }
        if up && n_items > 0 {
            self.sel = (self.sel + n_items - 1) % n_items;
        }
        let item_at = |k: usize| rows.iter().filter_map(|r| if let Row::Item(it, _) = r { Some(*it) } else { None }).nth(k);
        if enter {
            chosen = item_at(self.sel).map(|it| it.id.clone());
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
        let w = 640.0f32.min(screen.width() - 40.0);
        egui::Area::new(egui::Id::NULL.with("pal"))
            .order(egui::Order::Tooltip)
            .fixed_pos(egui::pos2(screen.center().x - w / 2.0, screen.top() + 60.0))
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(p.bg2)
                    .stroke(Stroke::new(1.0, p.border))
                    .corner_radius(10)
                    .shadow(egui::epaint::Shadow { offset: [0, 16], blur: 48, spread: 0, color: egui::Color32::from_black_alpha(if p.dark { 130 } else { 50 }) })
                    .show(ui, |ui| {
                        ui.set_width(w);
                        egui::Frame::new().fill(p.bg).corner_radius(egui::CornerRadius { nw: 10, ne: 10, sw: 0, se: 0 }).inner_margin(egui::Margin::symmetric(14, 10)).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                icons::show(ui, "search", 16.0, p.fg3);
                                let r = ui.add(
                                    egui::TextEdit::singleline(&mut self.q)
                                        .frame(egui::Frame::NONE)
                                        .hint_text(crate::i18n::t("Tìm công cụ, kết nối, request, thư mục, lệnh…"))
                                        .font(egui::FontId::proportional(15.0))
                                        .desired_width(f32::INFINITY),
                                );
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
                        egui::ScrollArea::vertical().max_height(screen.height() * 0.55).show(ui, |ui| {
                            ui.add_space(4.0);
                            if n_items == 0 {
                                ui.add_space(14.0);
                                ui.vertical_centered(|ui| ui.label(RichText::new(crate::i18n::t("Không có lệnh phù hợp")).color(p.fg3)));
                                ui.add_space(14.0);
                            }
                            let mut k = 0;
                            for row in &rows {
                                match row {
                                    Row::Head(h) => {
                                        ui.add_space(4.0);
                                        let (r, _) = ui.allocate_exact_size(egui::vec2(w, 20.0), Sense::hover());
                                        ui.painter().text(egui::pos2(r.left() + 14.0, r.center().y), egui::Align2::LEFT_CENTER, h.to_uppercase(), egui::FontId::new(10.5, theme::semibold()), p.fg3);
                                    }
                                    Row::Item(it, hits) => {
                                        let (r, resp) = ui.allocate_exact_size(egui::vec2(w, 32.0), Sense::click());
                                        let r = r.shrink2(egui::vec2(6.0, 1.0));
                                        let on = k == self.sel;
                                        if on {
                                            ui.painter().rect_filled(r, 6.0, p.sel);
                                            if up || down {
                                                ui.scroll_to_rect(r, None);
                                            }
                                        } else if resp.hovered() {
                                            ui.painter().rect_filled(r, 6.0, p.bg3);
                                        }
                                        icons::paint(ui, egui::Rect::from_center_size(egui::pos2(r.left() + 16.0, r.center().y), egui::vec2(16.0, 16.0)), it.icon, 16.0, if on { p.accent } else { p.fg2 });
                                        // Title with the matched characters in the accent colour.
                                        let mut job = egui::text::LayoutJob::default();
                                        for (ci, ch) in it.title.chars().enumerate() {
                                            let hit = hits.contains(&ci);
                                            job.append(
                                                ch.encode_utf8(&mut [0; 4]),
                                                0.0,
                                                egui::TextFormat { font_id: egui::FontId::new(13.5, if hit { theme::semibold() } else { egui::FontFamily::Proportional }), color: if hit { p.accent } else { p.fg }, ..Default::default() },
                                            );
                                        }
                                        let right_w = if it.key.is_empty() { 0.0 } else { 90.0 };
                                        let max_title = (r.width() - 44.0 - right_w) * 0.62;
                                        job.wrap = egui::text::TextWrapping::truncate_at_width(max_title);
                                        let g = ui.fonts_mut(|f| f.layout_job(job));
                                        let tw = g.size().x;
                                        ui.painter().galley(egui::pos2(r.left() + 34.0, r.center().y - g.size().y / 2.0), g, p.fg);
                                        if !it.desc.is_empty() {
                                            let mut dj = egui::text::LayoutJob::simple_singleline(it.desc.clone(), egui::FontId::proportional(12.0), p.fg3);
                                            dj.wrap = egui::text::TextWrapping::truncate_at_width((r.width() - 44.0 - right_w - tw - 12.0).max(10.0));
                                            let dg = ui.fonts_mut(|f| f.layout_job(dj));
                                            ui.painter().galley(egui::pos2(r.left() + 34.0 + tw + 10.0, r.center().y - dg.size().y / 2.0), dg, p.fg3);
                                        }
                                        if !it.key.is_empty() {
                                            let kr = ui.painter().text(egui::pos2(r.right() - 10.0, r.center().y), egui::Align2::RIGHT_CENTER, &it.key, egui::FontId::proportional(11.5), p.fg2);
                                            ui.painter().rect_stroke(kr.expand2(egui::vec2(5.0, 2.0)), 4.0, Stroke::new(1.0, p.border), egui::StrokeKind::Outside);
                                        }
                                        if resp.clicked() {
                                            chosen = Some(it.id.clone());
                                        }
                                        k += 1;
                                    }
                                }
                            }
                            ui.add_space(4.0);
                        });
                        // Footer: keys.
                        ui.painter().hline(ui.min_rect().x_range(), ui.cursor().top(), Stroke::new(1.0, p.border));
                        egui::Frame::new().inner_margin(egui::Margin::symmetric(14, 6)).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(crate::i18n::t("↑↓ chọn   Enter mở   Esc đóng")).size(11.5).color(p.fg3));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    ui.label(RichText::new(crate::i18n::tf(format!("{} mục", items.len()))).size(11.5).color(p.fg3));
                                });
                            });
                        });
                    });
            });
        if let Some(id) = &chosen {
            self.remember(id);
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
        .map(|t| Item::new(if t.dark { "moon" } else { "sun" }, crate::i18n::tf(format!("Giao diện: {}", t.label)), if t.id == current { "current" } else { "" }, "", format!("theme:{}", t.id)).group("Giao diện"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::score;

    #[test]
    fn scores() {
        assert_eq!(score("git", "Mở Git").unwrap().1, vec![3, 4, 5]);
        assert!(score("mgt", "Mở Git").is_some());
        assert!(score("xyz", "Mở Git").is_none());
        assert!(score("da", "Database").unwrap().0 < score("da", "Mở Data").unwrap().0 + 100);
    }
}
