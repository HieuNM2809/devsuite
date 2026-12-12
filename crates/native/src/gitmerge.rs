//! Three-way merge editor for a conflicted file: pick ours / theirs / both per
//! conflict, or edit the result by hand, then save and mark resolved.

use eframe::egui::{self, Color32, RichText, Stroke};

use crate::theme::Palette;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Pick {
    None,
    Ours,
    Theirs,
    Both,
    BothRev,
}

#[derive(Debug)]
pub enum Seg {
    Same(String),
    Conflict { ours: String, base: Option<String>, theirs: String, ours_name: String, theirs_name: String, pick: Pick },
}

pub struct Merge {
    pub path: String,
    pub segs: Vec<Seg>,
    pub result: String,
    pub manual: bool,
    pub result_tab: bool,
    pub crlf: bool,
}

pub enum Out {
    Close,
    Save(String),
}

fn marker(line: &str, m: &str) -> bool {
    line.starts_with(m) && (line.len() == m.len() || line[m.len()..].starts_with([' ', '\r', '\n']))
}

/// Splits a file with git conflict markers into common text and conflicts.
pub fn parse(text: &str) -> Vec<Seg> {
    let mut segs = Vec::new();
    let mut same = String::new();
    let (mut ours, mut base, mut theirs) = (String::new(), None::<String>, String::new());
    let (mut ours_name, mut stage) = (String::new(), 0u8); // 0 outside, 1 ours, 2 base, 3 theirs
    for line in text.split_inclusive('\n') {
        match stage {
            0 if marker(line, "<<<<<<<") => {
                if !same.is_empty() {
                    segs.push(Seg::Same(std::mem::take(&mut same)));
                }
                ours_name = line[7..].trim().to_string();
                stage = 1;
            }
            0 => same.push_str(line),
            1 | 2 if marker(line, "|||||||") => {
                base = Some(String::new());
                stage = 2;
            }
            1 | 2 if marker(line, "=======") => stage = 3,
            1 => ours.push_str(line),
            2 => base.get_or_insert_with(String::new).push_str(line),
            _ if marker(line, ">>>>>>>") => {
                segs.push(Seg::Conflict { ours: std::mem::take(&mut ours), base: base.take(), theirs: std::mem::take(&mut theirs), ours_name: std::mem::take(&mut ours_name), theirs_name: line[7..].trim().to_string(), pick: Pick::None });
                stage = 0;
            }
            _ => theirs.push_str(line),
        }
    }
    if stage != 0 {
        // Unterminated conflict: keep the text as it was.
        same.push_str(&format!("<<<<<<< {ours_name}\n{ours}"));
        if stage == 3 {
            same.push_str(&format!("=======\n{theirs}"));
        }
    }
    if !same.is_empty() {
        segs.push(Seg::Same(same));
    }
    segs
}

fn ensure_nl(s: &str) -> String {
    if s.is_empty() || s.ends_with('\n') {
        s.to_string()
    } else {
        format!("{s}\n")
    }
}

/// The merged text; unresolved conflicts keep their markers.
pub fn build(segs: &[Seg]) -> String {
    let mut out = String::new();
    for s in segs {
        match s {
            Seg::Same(t) => out.push_str(t),
            Seg::Conflict { ours, base, theirs, ours_name, theirs_name, pick } => match pick {
                Pick::Ours => out.push_str(ours),
                Pick::Theirs => out.push_str(theirs),
                Pick::Both => {
                    out.push_str(&ensure_nl(ours));
                    out.push_str(theirs);
                }
                Pick::BothRev => {
                    out.push_str(&ensure_nl(theirs));
                    out.push_str(ours);
                }
                Pick::None => {
                    out.push_str(&format!("<<<<<<< {ours_name}\n{}", ensure_nl(ours)));
                    if let Some(b) = base {
                        out.push_str(&format!("||||||| base\n{}", ensure_nl(b)));
                    }
                    out.push_str(&format!("=======\n{}>>>>>>> {theirs_name}\n", ensure_nl(theirs)));
                }
            },
        }
    }
    out
}

impl Merge {
    pub fn open(repo: &str, path: &str) -> Result<Self, String> {
        let full = std::path::Path::new(repo).join(path.replace('/', "\\"));
        let raw = std::fs::read_to_string(&full).map_err(|e| format!("{}: {e}", full.display()))?;
        let crlf = raw.contains("\r\n");
        let text = raw.replace("\r\n", "\n");
        let segs = parse(&text);
        let result = build(&segs);
        Ok(Self { path: path.to_string(), segs, result, manual: false, result_tab: false, crlf })
    }

    fn counts(&self) -> (usize, usize) {
        let total = self.segs.iter().filter(|s| matches!(s, Seg::Conflict { .. })).count();
        let done = self.segs.iter().filter(|s| matches!(s, Seg::Conflict { pick, .. } if *pick != Pick::None)).count();
        (done, total)
    }

    fn set_all(&mut self, p: Pick) {
        for s in &mut self.segs {
            if let Seg::Conflict { pick, .. } = s {
                *pick = p;
            }
        }
        self.rebuild();
    }

    fn rebuild(&mut self) {
        self.result = build(&self.segs);
        self.manual = false;
    }

    fn final_text(&self) -> String {
        if self.crlf {
            self.result.replace('\n', "\r\n")
        } else {
            self.result.clone()
        }
    }
}

const OURS: Color32 = Color32::from_rgb(0x2e, 0xa0, 0x43);
const THEIRS: Color32 = Color32::from_rgb(0x38, 0x8b, 0xfd);

fn code_block(ui: &mut egui::Ui, p: &Palette, text: &str, edge: Color32, chosen: bool) {
    let fill = if chosen { edge.gamma_multiply(0.16) } else { p.bg2 };
    egui::Frame::new().fill(fill).stroke(Stroke::new(if chosen { 1.5 } else { 1.0 }, if chosen { edge } else { p.border })).corner_radius(4).inner_margin(egui::Margin::symmetric(8, 6)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let t = if text.is_empty() { crate::i18n::t("(trống)") } else { text.trim_end_matches('\n') };
        ui.label(RichText::new(t).monospace().size(12.5).color(if text.is_empty() { p.fg3 } else { p.fg }));
    });
}

/// Draws the editor. Returns Close or Save(text) when the user acts.
pub fn ui(ui: &mut egui::Ui, p: &Palette, m: &mut Merge, busy: bool) -> Option<Out> {
    let mut out = None;
    let (done, total) = m.counts();
    let unresolved_markers = m.result.lines().any(|l| marker(l, "<<<<<<<") || marker(l, ">>>>>>>"));
    ui.horizontal(|ui| {
        if ui.button(crate::i18n::t("← Quay lại")).clicked() {
            out = Some(Out::Close);
        }
        ui.label(RichText::new(crate::i18n::t("Gộp 3 bên")).family(crate::theme::semibold()).size(15.0));
        ui.label(RichText::new(&m.path).color(p.fg2));
        ui.add_space(8.0);
        let c = if done == total { OURS } else { Color32::from_rgb(0xd2, 0x99, 0x22) };
        ui.label(RichText::new(crate::i18n::tf(format!("{done}/{total} xung đột đã chọn"))).color(c).size(12.5));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let save = ui.add_enabled(!busy && !unresolved_markers, egui::Button::new(RichText::new(crate::i18n::t("Lưu & đánh dấu đã giải quyết")).color(Color32::WHITE)).fill(p.accent));
            let save = if unresolved_markers { save.on_disabled_hover_text(crate::i18n::t("Kết quả vẫn còn dấu xung đột <<<<<<< / >>>>>>>")) } else { save };
            if save.clicked() {
                out = Some(Out::Save(m.final_text()));
            }
            if ui.button(crate::i18n::t("Lấy hết của họ")).clicked() {
                m.set_all(Pick::Theirs);
            }
            if ui.button(crate::i18n::t("Lấy hết của mình")).clicked() {
                m.set_all(Pick::Ours);
            }
        });
    });
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        crate::kit::tabs(ui, p, &mut m.result_tab, &[(false, crate::i18n::t("Xung đột")), (true, crate::i18n::t("Kết quả"))]);
        if m.manual {
            ui.label(RichText::new(crate::i18n::t("Đã sửa tay — chọn lại ở tab Xung đột sẽ ghi đè")).size(12.0).color(p.fg3));
        }
    });
    ui.separator();
    if m.result_tab {
        egui::ScrollArea::vertical().id_salt("merge-result").auto_shrink(false).show(ui, |ui| {
            let r = ui.add(egui::TextEdit::multiline(&mut m.result).code_editor().desired_width(f32::INFINITY).desired_rows(30));
            if r.changed() {
                m.manual = true;
            }
        });
        return out;
    }
    let mut changed = false;
    let mut n = 0;
    egui::ScrollArea::vertical().id_salt("merge-hunks").auto_shrink(false).show(ui, |ui| {
        for s in &mut m.segs {
            match s {
                Seg::Same(t) => {
                    let lines: Vec<&str> = t.trim_end_matches('\n').split('\n').collect();
                    let show = |ui: &mut egui::Ui, ls: &[&str]| {
                        if !ls.is_empty() {
                            ui.label(RichText::new(ls.join("\n")).monospace().size(12.5).color(p.fg3));
                        }
                    };
                    if lines.len() <= 7 {
                        show(ui, &lines);
                    } else {
                        show(ui, &lines[..3]);
                        ui.label(RichText::new(crate::i18n::tf(format!("⋯ {} dòng giống nhau", lines.len() - 6))).size(11.5).color(p.fg3).italics());
                        show(ui, &lines[lines.len() - 3..]);
                    }
                }
                Seg::Conflict { ours, base, theirs, ours_name, theirs_name, pick } => {
                    n += 1;
                    ui.add_space(6.0);
                    egui::Frame::new().stroke(Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(8).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(crate::i18n::tf(format!("Xung đột {n}"))).family(crate::theme::semibold()));
                            for (label, v) in [(crate::i18n::t("Của mình"), Pick::Ours), (crate::i18n::t("Của họ"), Pick::Theirs), (crate::i18n::t("Cả hai"), Pick::Both), (crate::i18n::t("Cả hai (họ trước)"), Pick::BothRev)] {
                                if ui.selectable_label(*pick == v, label).clicked() {
                                    *pick = if *pick == v { Pick::None } else { v };
                                    changed = true;
                                }
                            }
                        });
                        ui.add_space(4.0);
                        ui.columns(2, |cols| {
                            let on = |a: Pick| *pick == a || *pick == Pick::Both || *pick == Pick::BothRev;
                            cols[0].label(RichText::new(format!("● {} {}", crate::i18n::t("Của mình"), if ours_name.is_empty() { "HEAD" } else { ours_name.as_str() })).size(12.0).color(OURS));
                            code_block(&mut cols[0], p, ours, OURS, on(Pick::Ours));
                            cols[1].label(RichText::new(format!("● {} {}", crate::i18n::t("Của họ"), theirs_name)).size(12.0).color(THEIRS));
                            code_block(&mut cols[1], p, theirs, THEIRS, on(Pick::Theirs));
                        });
                        if let Some(b) = base {
                            ui.collapsing(crate::i18n::t("Bản gốc (base)"), |ui| code_block(ui, p, b, p.fg3, false));
                        }
                    });
                }
            }
        }
    });
    if changed {
        m.rebuild();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_builds() {
        let t = "a\n<<<<<<< HEAD\nours\n||||||| base\norig\n=======\ntheirs\n>>>>>>> feature\nz\n";
        let mut s = parse(t);
        assert_eq!(s.len(), 3);
        assert_eq!(build(&s), "a\n<<<<<<< HEAD\nours\n||||||| base\norig\n=======\ntheirs\n>>>>>>> feature\nz\n");
        if let Seg::Conflict { pick, .. } = &mut s[1] {
            *pick = Pick::Both;
        }
        assert_eq!(build(&s), "a\nours\ntheirs\nz\n");
        if let Seg::Conflict { pick, .. } = &mut s[1] {
            *pick = Pick::Theirs;
        }
        assert_eq!(build(&s), "a\ntheirs\nz\n");
    }
}
