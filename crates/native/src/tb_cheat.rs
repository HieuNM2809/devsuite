//! Toolbox page "Tra cứu nhanh": built-in reference sheets (Git, Docker, Linux shell, PowerShell,
//! SQL, regex, HTTP status codes and headers, Vim, Markdown, cron, kubectl, SSH). Each entry is a
//! snippet and a one-line description. A search across every sheet ignores case and Vietnamese
//! marks; clicking an entry copies its snippet; starred entries are kept in native-tb-cheat.json
//! and listed in the "Yêu thích" sheet.

use crate::i18n::{t, tf};
use crate::kit;
use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText, Sense, Stroke, Vec2};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

// ---------- data ----------

pub struct Entry {
    /// Unique within its sheet; with the sheet id it makes the entry's id.
    pub key: &'static str,
    /// The snippet, copied as is (never translated).
    pub code: &'static str,
    /// One line in Vietnamese, shown through `t`.
    pub desc: &'static str,
}

pub struct Sheet {
    pub id: &'static str,
    /// Shown through `t`.
    pub name: &'static str,
    pub icon: &'static str,
    pub entries: &'static [Entry],
}

const fn e(key: &'static str, code: &'static str, desc: &'static str) -> Entry {
    Entry { key, code, desc }
}

/// The id of an entry, as saved in the favourites: "sheet:key".
pub fn entry_id(s: &Sheet, e: &Entry) -> String {
    format!("{}:{}", s.id, e.key)
}

/// The sheet and entry indexes of an id.
pub fn find(id: &str) -> Option<(usize, usize)> {
    let (sid, key) = id.split_once(':')?;
    let si = SHEETS.iter().position(|s| s.id == sid)?;
    let ei = SHEETS[si].entries.iter().position(|e| e.key == key)?;
    Some((si, ei))
}

// ---------- search ----------

/// Lower case without accents or Vietnamese marks ("Nhánh" and "nhanh" match).
pub fn fold(s: &str) -> String {
    s.chars().filter(|c| !('\u{300}'..='\u{36f}').contains(c)).map(crate::palette::fold).collect()
}

/// The search words of a query, folded.
pub fn words(q: &str) -> Vec<String> {
    fold(q).split_whitespace().map(str::to_string).collect()
}

/// Everything a query is matched against: the snippet, the description in Vietnamese and in the
/// current language, the sheet's name and the entry's key.
fn haystack(s: &Sheet, e: &Entry) -> String {
    fold(&format!("{}\n{}\n{}\n{}\n{}\n{}", e.code, e.desc, t(e.desc), s.name, t(s.name), e.key))
}

/// The entries matching every word of the query, grouped by sheet in sheet order; within a sheet
/// the entries whose snippet holds every word come first. An empty query matches nothing.
pub fn search(query: &str) -> Vec<(usize, usize)> {
    let ws = words(query);
    if ws.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (si, s) in SHEETS.iter().enumerate() {
        let mut hits: Vec<(bool, usize)> = s
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                let hay = haystack(s, e);
                ws.iter().all(|w| hay.contains(w.as_str()))
            })
            .map(|(ei, e)| {
                let code = fold(e.code);
                (ws.iter().all(|w| code.contains(w.as_str())), ei)
            })
            .collect();
        hits.sort_by_key(|h| !h.0);
        out.extend(hits.into_iter().map(|h| (si, h.1)));
    }
    out
}

/// Which sheet is shown.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Pick {
    Favorites,
    Sheet(usize),
}

/// The entries to list: the search results when there is a query, else the picked sheet (the
/// favourites in the order they were starred, unknown ids skipped).
pub fn view(pick: Pick, query: &str, favs: &[String]) -> Vec<(usize, usize)> {
    if !words(query).is_empty() {
        return search(query);
    }
    match pick {
        Pick::Favorites => favs.iter().filter_map(|id| find(id)).collect(),
        Pick::Sheet(si) => SHEETS.get(si).map_or(Vec::new(), |s| (0..s.entries.len()).map(|ei| (si, ei)).collect()),
    }
}

/// Stars or unstars an entry; returns whether it is now a favourite.
pub fn toggle(favs: &mut Vec<String>, id: &str) -> bool {
    if let Some(i) = favs.iter().position(|f| f == id) {
        favs.remove(i);
        false
    } else {
        favs.push(id.to_string());
        true
    }
}

/// The first line of a snippet, shortened for a toast.
fn short(code: &str) -> String {
    let line = code.lines().next().unwrap_or("").trim();
    let mut s: String = line.chars().take(60).collect();
    if line.chars().count() > 60 || code.lines().nth(1).is_some() {
        s.push('…');
    }
    s
}

// ---------- persistence ----------

#[derive(Serialize, Deserialize, Default, Debug, PartialEq)]
#[serde(default)]
pub struct Saved {
    pub version: u32,
    /// Entry ids, in the order they were starred. Ids no longer in the data are kept, so a newer
    /// version's entries survive a round trip through an older one.
    pub favorites: Vec<String>,
    /// The sheet open last ("fav" for the favourites).
    pub sheet: String,
}

pub fn to_json(s: &Saved) -> String {
    serde_json::to_string_pretty(s).unwrap_or_default()
}

pub fn from_json(text: &str) -> Result<Saved, String> {
    let mut s: Saved = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())?;
    let mut seen = std::collections::HashSet::new();
    s.favorites.retain(|f| !f.trim().is_empty() && seen.insert(f.clone()));
    Ok(s)
}

fn data_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-tb-cheat.json")
}

fn shot() -> bool {
    std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some()
}

/// Writes next to the target and renames over it, so a crash never leaves half a file.
fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Saves run on their own thread; a write overtaken by a newer one is dropped.
static SAVE_SEQ: AtomicU64 = AtomicU64::new(0);
static SAVE_LOCK: Mutex<u64> = Mutex::new(0);

fn save_in_background(path: PathBuf, text: String, err: Arc<Mutex<Option<String>>>) {
    let seq = SAVE_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
    std::thread::spawn(move || {
        let mut last = SAVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if seq <= *last {
            return;
        }
        *last = seq;
        if let Err(e) = write_atomic(&path, &text) {
            *err.lock().unwrap_or_else(|e| e.into_inner()) = Some(e.to_string());
        }
    });
}

// ---------- state ----------

#[derive(Clone, PartialEq)]
struct ViewKey {
    pick: Pick,
    query: String,
    fav_rev: u64,
    english: bool,
}

pub struct State {
    loaded: bool,
    pick: Pick,
    query: String,
    favs: Vec<String>,
    /// Bumped when the favourites change.
    fav_rev: u64,
    view_key: Option<ViewKey>,
    view: Vec<(usize, usize)>,
    /// The highlighted entry, by id (kept while the list changes around it).
    selected: Option<String>,
    scroll_to_sel: bool,
    focus_search: bool,
    /// The entry copied last and when (egui time), for the check mark.
    copied: Option<(String, f64)>,
    /// Ids of the favourites file that are not in this version's data, kept on save.
    unknown_favs: Vec<String>,
    save_err: Arc<Mutex<Option<String>>>,
    pending_toast: Option<String>,
}

impl Default for State {
    fn default() -> Self {
        State {
            loaded: false,
            pick: Pick::Sheet(0),
            query: String::new(),
            favs: Vec::new(),
            fav_rev: 0,
            view_key: None,
            view: Vec::new(),
            selected: None,
            scroll_to_sel: false,
            focus_search: false,
            copied: None,
            unknown_favs: Vec::new(),
            save_err: Arc::new(Mutex::new(None)),
            pending_toast: None,
        }
    }
}

/// The star of the favourites.
const STAR: Color32 = Color32::from_rgb(0xe8, 0xa3, 0x17);

impl State {
    fn load(&mut self) {
        self.loaded = true;
        // Screenshots show the built-in state, never the user's favourites.
        if shot() {
            return;
        }
        let text = match std::fs::read_to_string(data_path()) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(e) => {
                self.pending_toast = Some(tf(format!("Không đọc được danh sách yêu thích: {}", e)));
                return;
            }
        };
        match from_json(&text) {
            Ok(s) => {
                let (known, unknown): (Vec<String>, Vec<String>) = s.favorites.into_iter().partition(|f| find(f).is_some());
                self.favs = known;
                self.unknown_favs = unknown;
                self.pick = if s.sheet == "fav" {
                    Pick::Favorites
                } else {
                    SHEETS.iter().position(|x| x.id == s.sheet).map_or(Pick::Sheet(0), Pick::Sheet)
                };
            }
            Err(e) => self.pending_toast = Some(tf(format!("Không đọc được danh sách yêu thích: {}", e))),
        }
    }

    fn save(&self) {
        if shot() {
            return;
        }
        let sheet = match self.pick {
            Pick::Favorites => "fav".to_string(),
            Pick::Sheet(si) => SHEETS.get(si).map_or("", |s| s.id).to_string(),
        };
        let mut favorites = self.favs.clone();
        favorites.extend(self.unknown_favs.iter().cloned());
        let saved = Saved { version: 1, favorites, sheet };
        save_in_background(data_path(), to_json(&saved), self.save_err.clone());
    }

    fn refresh_view(&mut self) {
        let key = ViewKey { pick: self.pick, query: self.query.clone(), fav_rev: self.fav_rev, english: crate::i18n::english() };
        if self.view_key.as_ref() == Some(&key) {
            return;
        }
        let query_changed = self.view_key.as_ref().is_none_or(|k| k.query != key.query || k.pick != key.pick);
        self.view = view(self.pick, &self.query, &self.favs);
        self.view_key = Some(key);
        // A new search or sheet starts at its first entry; otherwise the selection stays if it is
        // still listed.
        let listed = |id: &String| self.view.iter().any(|&(si, ei)| entry_id(&SHEETS[si], &SHEETS[si].entries[ei]) == *id);
        if query_changed && !words(&self.query).is_empty() {
            self.selected = self.view.first().map(|&(si, ei)| entry_id(&SHEETS[si], &SHEETS[si].entries[ei]));
        } else if query_changed || !self.selected.as_ref().is_some_and(listed) {
            self.selected = None;
        }
    }

    fn open(&mut self, pick: Pick) {
        if self.pick != pick || !self.query.is_empty() {
            self.pick = pick;
            self.query.clear();
            self.save();
        }
    }

    fn toggle_fav(&mut self, ctx: &egui::Context, si: usize, ei: usize) {
        let id = entry_id(&SHEETS[si], &SHEETS[si].entries[ei]);
        let on = toggle(&mut self.favs, &id);
        self.fav_rev += 1;
        self.save();
        let msg = if on { t("Đã thêm vào Yêu thích") } else { t("Đã bỏ khỏi Yêu thích") };
        kit::toast(ctx, kit::Kind::Info, msg);
    }

    fn copy(&mut self, ctx: &egui::Context, si: usize, ei: usize, now: f64) {
        let e = &SHEETS[si].entries[ei];
        ctx.copy_text(e.code.to_string());
        kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã sao chép: {}", short(e.code))));
        let id = entry_id(&SHEETS[si], e);
        self.copied = Some((id.clone(), now));
        self.selected = Some(id);
    }

    fn sel_pos(&self) -> Option<usize> {
        let id = self.selected.as_ref()?;
        self.view.iter().position(|&(si, ei)| entry_id(&SHEETS[si], &SHEETS[si].entries[ei]) == *id)
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        if !self.loaded {
            self.load();
        }
        let ctx = ui.ctx().clone();
        let now = ui.input(|i| i.time);
        if let Some(m) = self.pending_toast.take() {
            kit::toast(&ctx, kit::Kind::Error, m);
        }
        if let Some(e) = self.save_err.lock().unwrap_or_else(|e| e.into_inner()).take() {
            kit::toast(&ctx, kit::Kind::Error, tf(format!("Không lưu được danh sách yêu thích: {}", e)));
        }
        if let Some((_, at)) = &self.copied {
            if now - at > 1.5 {
                self.copied = None;
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(200));
            }
        }
        self.refresh_view();

        let narrow = ui.available_width() < 600.0;
        self.keys(&ctx, now);
        self.toolbar(ui, p, narrow);
        let y = ui.cursor().top();
        ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, p.border));

        if narrow {
            egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg).inner_margin(egui::Margin::symmetric(8, 8))).show(ui, |ui| self.entries(ui, p, now, true));
        } else {
            egui::Panel::left("tb-cheat-sheets")
                .resizable(true)
                .default_size(210.0)
                .size_range(170.0..=320.0)
                .frame(egui::Frame::new().fill(p.panel).inner_margin(egui::Margin::symmetric(0, 6)))
                .show(ui, |ui| self.sheets(ui, p));
            egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg).inner_margin(egui::Margin::symmetric(12, 10))).show(ui, |ui| self.entries(ui, p, now, false));
        }
    }

    fn keys(&mut self, ctx: &egui::Context, now: f64) {
        let search_id = egui::Id::NULL.with("tb-cheat-search");
        let focused = ctx.memory(|m| m.focused());
        let free = focused.is_none() || focused == Some(search_id);
        let (find, up, down, enter, fav) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::COMMAND, egui::Key::F),
                free && i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                free && i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                free && i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
                free && i.consume_key(egui::Modifiers::COMMAND, egui::Key::D),
            )
        });
        if find {
            self.focus_search = true;
        }
        if (up || down) && !self.view.is_empty() {
            let next = match (self.sel_pos(), down) {
                (None, _) => 0,
                (Some(c), true) => (c + 1).min(self.view.len() - 1),
                (Some(c), false) => c.saturating_sub(1),
            };
            let (si, ei) = self.view[next];
            self.selected = Some(entry_id(&SHEETS[si], &SHEETS[si].entries[ei]));
            self.scroll_to_sel = true;
        }
        if let Some(pos) = self.sel_pos() {
            let (si, ei) = self.view[pos];
            if enter {
                self.copy(ctx, si, ei, now);
            }
            if fav {
                self.toggle_fav(ctx, si, ei);
            }
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, p: &Palette, narrow: bool) {
        egui::Frame::new().fill(p.panel).inner_margin(egui::Margin::symmetric(10, 7)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.spacing_mut().interact_size.y = 30.0;
                let picker_w = if narrow { (ui.available_width() * 0.42).clamp(120.0, 200.0) } else { 0.0 };
                let w = (ui.available_width() - picker_w - if narrow { 6.0 } else { 0.0 }).max(120.0);
                // The search box: an icon and a frameless edit in one 30 px field.
                let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 30.0), Sense::hover());
                let has_focus = ui.memory(|m| m.has_focus(egui::Id::NULL.with("tb-cheat-search")));
                ui.painter().rect(rect, 7.0, p.bg, Stroke::new(1.0, if has_focus { p.accent } else { crate::theme::border2(p) }), egui::StrokeKind::Inside);
                crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(rect.left() + 15.0, rect.center().y), Vec2::splat(14.0)), "search", 14.0, p.fg3);
                let clear_w = if self.query.is_empty() { 0.0 } else { 26.0 };
                let edit_rect = egui::Rect::from_min_max(egui::pos2(rect.left() + 28.0, rect.top()), egui::pos2(rect.right() - 6.0 - clear_w, rect.bottom()));
                let r = ui.put(
                    edit_rect,
                    egui::TextEdit::singleline(&mut self.query)
                        .id(egui::Id::NULL.with("tb-cheat-search"))
                        .frame(egui::Frame::NONE)
                        .hint_text(t("Tìm trong mọi bảng, gõ không dấu cũng được (Ctrl+F)"))
                        .align(egui::Align2::LEFT_CENTER)
                        .desired_width(edit_rect.width()),
                );
                if self.focus_search {
                    r.request_focus();
                    self.focus_search = false;
                }
                if r.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    self.query.clear();
                }
                if clear_w > 0.0 {
                    let cr = egui::Rect::from_center_size(egui::pos2(rect.right() - 17.0, rect.center().y), Vec2::splat(24.0));
                    if ui.put(cr, |ui: &mut egui::Ui| kit::icon_btn(ui, p, "close", t("Xóa tìm kiếm"))).clicked() {
                        self.query.clear();
                    }
                }
                if narrow {
                    let label = match self.pick {
                        Pick::Favorites => format!("★ {}", t("Yêu thích")),
                        Pick::Sheet(si) => t(SHEETS[si].name).to_string(),
                    };
                    let mut pick = None;
                    egui::ComboBox::from_id_salt("tb-cheat-picker").selected_text(label).width(picker_w - 8.0).height(420.0).show_ui(ui, |ui| {
                        if ui.selectable_label(self.pick == Pick::Favorites, format!("★ {} ({})", t("Yêu thích"), self.favs.len())).clicked() {
                            pick = Some(Pick::Favorites);
                        }
                        for (si, s) in SHEETS.iter().enumerate() {
                            if ui.selectable_label(self.pick == Pick::Sheet(si), t(s.name)).clicked() {
                                pick = Some(Pick::Sheet(si));
                            }
                        }
                    });
                    if let Some(pk) = pick {
                        self.open(pk);
                    }
                }
            });
        });
    }

    /// The list of sheets on the left. While searching, each shows its number of matches.
    fn sheets(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let searching = !words(&self.query).is_empty();
        let mut counts = vec![0usize; SHEETS.len()];
        if searching {
            for &(si, _) in &self.view {
                counts[si] += 1;
            }
        }
        let mut pick = None;
        egui::ScrollArea::vertical().id_salt("tb-cheat-sheets-scroll").auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            let fav_n = if searching { String::new() } else { self.favs.len().to_string() };
            let r = kit::tree_row(ui, p, "star", t("Yêu thích"), &fav_n, false, !searching && self.pick == Pick::Favorites);
            if r.clicked() {
                pick = Some(Pick::Favorites);
            }
            ui.add_space(4.0);
            let y = ui.cursor().top();
            ui.painter().hline(ui.max_rect().x_range().shrink(10.0), y, Stroke::new(1.0, p.border));
            ui.add_space(5.0);
            for (si, s) in SHEETS.iter().enumerate() {
                let n = if searching { counts[si] } else { s.entries.len() };
                let sel = if searching { false } else { self.pick == Pick::Sheet(si) };
                let r = kit::tree_row(ui, p, s.icon, t(s.name), &n.to_string(), false, sel);
                if r.clicked() {
                    pick = Some(Pick::Sheet(si));
                }
            }
        });
        if let Some(pk) = pick {
            self.open(pk);
        }
    }

    fn entries(&mut self, ui: &mut egui::Ui, p: &Palette, now: f64, narrow: bool) {
        let ctx = ui.ctx().clone();
        let searching = !words(&self.query).is_empty();
        // Header: what is listed and how many.
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let (icon, title) = if searching {
                ("search", t("Kết quả tìm kiếm"))
            } else {
                match self.pick {
                    Pick::Favorites => ("star", t("Yêu thích")),
                    Pick::Sheet(si) => (SHEETS[si].icon, t(SHEETS[si].name)),
                }
            };
            let (r, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
            crate::icons::paint(ui, r, icon, 16.0, p.accent);
            ui.label(RichText::new(title).size(15.0).family(crate::theme::semibold()).color(p.fg));
            let n = self.view.len();
            let count = if searching { tf(format!("{} kết quả", n)) } else { tf(format!("{} mục", n)) };
            ui.label(RichText::new(count).size(12.0).color(p.fg3));
            if !narrow {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(t("Bấm để sao chép · ↑↓ Enter · Ctrl+D: yêu thích")).size(11.5).color(p.fg3));
                });
            }
        });
        ui.add_space(6.0);

        if self.view.is_empty() {
            if searching {
                let mut clear = false;
                kit::empty_state(ui, p, "search", RichText::new(t("Không tìm thấy kết quả")).family(crate::theme::semibold()), t("Thử từ khóa khác, không cần gõ dấu."), |ui| {
                    clear = kit::btn(ui, p, "close", t("Xóa tìm kiếm")).clicked();
                });
                if clear {
                    self.query.clear();
                }
            } else {
                kit::empty_state(ui, p, "star", RichText::new(t("Chưa có mục yêu thích")).family(crate::theme::semibold()), t("Bấm ngôi sao cạnh một mục để ghim nó vào đây."), |_| {});
            }
            return;
        }

        let scroll_to = std::mem::take(&mut self.scroll_to_sel);
        let mut copy = None;
        let mut star = None;
        let mut pick = None;
        let show_sheet = searching || self.pick == Pick::Favorites;
        egui::ScrollArea::vertical().id_salt("tb-cheat-entries").auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut last_sheet = None;
            for &(si, ei) in &self.view {
                let s = &SHEETS[si];
                let en = &s.entries[ei];
                let id = entry_id(s, en);
                // Search results are grouped under their sheet's name.
                if searching && last_sheet != Some(si) {
                    if last_sheet.is_some() {
                        ui.add_space(8.0);
                    }
                    let h = group_heading(ui, p, s);
                    if h.clicked() {
                        pick = Some(Pick::Sheet(si));
                    }
                    last_sheet = Some(si);
                }
                let fav = self.favs.contains(&id);
                let sel = self.selected.as_ref() == Some(&id);
                let copied = self.copied.as_ref().is_some_and(|c| c.0 == id);
                let label = if show_sheet && !searching { Some(s) } else { None };
                let (resp, starred) = entry_row(ui, p, (si, ei), en, label, fav, sel, copied, narrow);
                if starred {
                    star = Some((si, ei));
                } else if resp.clicked() {
                    copy = Some((si, ei));
                }
                if sel && scroll_to {
                    resp.scroll_to_me(None);
                }
            }
            ui.add_space(8.0);
        });
        if let Some((si, ei)) = copy {
            self.copy(&ctx, si, ei, now);
        }
        if let Some((si, ei)) = star {
            self.toggle_fav(&ctx, si, ei);
        }
        if let Some(pk) = pick {
            self.open(pk);
        }
    }
}

/// A sheet's name above its search results; clicking opens the sheet.
fn group_heading(ui: &mut egui::Ui, p: &Palette, s: &Sheet) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 26.0), Sense::click());
    let hover = resp.hovered();
    crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(rect.left() + 9.0, rect.center().y), Vec2::splat(13.0)), s.icon, 13.0, p.fg3);
    let font = egui::FontId::new(12.0, crate::theme::semibold());
    ui.painter().text(egui::pos2(rect.left() + 22.0, rect.center().y), egui::Align2::LEFT_CENTER, t(s.name).to_uppercase(), font, if hover { p.accent } else { p.fg2 });
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(t("Mở bảng này"))
}

/// One entry: the snippet in a code chip, the description beside it (under it when narrow), and
/// a copy mark and a star on the right. Returns the row's response and whether the star was
/// clicked.
#[allow(clippy::too_many_arguments)]
fn entry_row(ui: &mut egui::Ui, p: &Palette, salt: (usize, usize), en: &Entry, sheet: Option<&Sheet>, fav: bool, sel: bool, copied: bool, narrow: bool) -> (egui::Response, bool) {
    let full_w = ui.available_width();
    let (pad_x, pad_y, chip_pad, actions_w, gap) = (8.0, 6.0, 7.0, 54.0, 14.0);
    let inner_w = (full_w - 2.0 * pad_x - actions_w).max(80.0);
    let (code_w, desc_w) = if narrow { (inner_w, inner_w) } else {
        let cw = (inner_w * 0.46).clamp(150.0, 460.0);
        (cw, (inner_w - cw - gap).max(60.0))
    };
    let painter = ui.painter().clone();
    let code_g = painter.layout(en.code.to_string(), egui::FontId::monospace(12.5), p.fg, code_w - 2.0 * chip_pad);
    let desc_g = painter.layout(t(en.desc).to_string(), egui::FontId::proportional(13.0), p.fg, desc_w);
    let label_g = sheet.map(|s| painter.layout_no_wrap(t(s.name).to_string(), egui::FontId::proportional(11.0), p.fg3));
    let chip_h = code_g.size().y + 8.0;
    let label_h = label_g.as_ref().map_or(0.0, |g| g.size().y + 2.0);
    let right_h = desc_g.size().y + label_h;
    let h = if narrow { chip_h + 5.0 + right_h } else { chip_h.max(right_h + 4.0) } + 2.0 * pad_y;

    let (rect, resp) = ui.allocate_exact_size(Vec2::new(full_w, h.max(34.0)), Sense::click());
    let hovered = resp.hovered();
    if sel {
        painter.rect_filled(rect, 6.0, p.sel);
    } else if hovered {
        painter.rect_filled(rect, 6.0, p.bg2);
    }
    if !sel && !hovered {
        painter.hline(rect.x_range().shrink(4.0), rect.bottom() - 0.5, Stroke::new(1.0, p.border.gamma_multiply(0.6)));
    }

    // The code chip.
    let chip = egui::Rect::from_min_size(egui::pos2(rect.left() + pad_x, rect.top() + pad_y), Vec2::new((code_g.size().x + 2.0 * chip_pad).min(code_w), chip_h));
    let chip_fill = if p.dark { p.bg3 } else { kit::mix(p.bg2, p.bg3, 0.5) };
    painter.rect(chip, 5.0, chip_fill, Stroke::new(1.0, if hovered { kit::mix(p.border, p.accent, 0.5) } else { p.border }), egui::StrokeKind::Inside);
    painter.galley(egui::pos2(chip.left() + chip_pad, chip.top() + 4.0), code_g, p.fg);

    // The description, and the sheet's name in the favourites.
    let desc_pos = if narrow { egui::pos2(rect.left() + pad_x, chip.bottom() + 5.0) } else { egui::pos2(rect.left() + pad_x + code_w + gap, rect.top() + pad_y + 4.0) };
    let desc_bottom = desc_pos.y + desc_g.size().y;
    painter.galley(desc_pos, desc_g, p.fg2);
    if let Some(g) = label_g {
        painter.galley(egui::pos2(desc_pos.x, desc_bottom + 2.0), g, p.fg3);
    }

    // The copy mark and the star, centred on the first line of the snippet.
    let cy = chip.top() + chip_h.min(26.0) / 2.0;
    let star_rect = egui::Rect::from_center_size(egui::pos2(rect.right() - pad_x - 12.0, cy), Vec2::splat(24.0));
    let copy_rect = egui::Rect::from_center_size(egui::pos2(star_rect.left() - 14.0, cy), Vec2::splat(16.0));
    if copied {
        crate::icons::paint(ui, copy_rect, "check", 15.0, kit::GREEN);
    } else if hovered || sel {
        crate::icons::paint(ui, copy_rect, "copy", 14.0, p.fg3);
    }
    let star = ui.interact(star_rect, egui::Id::NULL.with(("tb-cheat-star", salt)), Sense::click());
    if star.hovered() {
        painter.rect_filled(star_rect, 6.0, p.bg3);
    }
    if fav {
        paint_star(&painter, star_rect.center(), 8.0, STAR);
    } else {
        crate::icons::paint(ui, star_rect, "star", 15.0, if star.hovered() { STAR } else if hovered || sel { p.fg2 } else { p.fg3.gamma_multiply(0.7) });
    }
    let star_clicked = star.clicked();
    star.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(if fav { t("Bỏ khỏi Yêu thích (Ctrl+D)") } else { t("Thêm vào Yêu thích (Ctrl+D)") });
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    (resp, star_clicked)
}

/// A filled five-pointed star of outer radius `r`.
fn paint_star(painter: &egui::Painter, c: egui::Pos2, r: f32, color: Color32) {
    let pts: Vec<egui::Pos2> = (0..10)
        .map(|k| {
            let a = -std::f32::consts::FRAC_PI_2 + k as f32 * std::f32::consts::PI / 5.0;
            let rr = if k % 2 == 0 { r } else { r * 0.45 };
            egui::pos2(c.x + rr * a.cos(), c.y + rr * a.sin())
        })
        .collect();
    // The star is star-shaped around its centre, so a fan of triangles fills it.
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(c, color);
    for q in &pts {
        mesh.colored_vertex(*q, color);
    }
    for k in 0..10u32 {
        mesh.add_triangle(0, 1 + k, 1 + (k + 1) % 10);
    }
    painter.add(egui::Shape::mesh(mesh));
    // A thin outline smooths the edges.
    painter.add(egui::Shape::closed_line(pts, Stroke::new(1.0, color)));
}

// ---- data (generated) ----

pub static SHEETS: &[Sheet] = &[
    Sheet {
        id: "git",
        name: "Git",
        icon: "git",
        entries: &[
            e("status", "git status -sb", "Xem trạng thái ngắn gọn kèm tên nhánh"),
            e("init", "git init", "Tạo kho Git mới trong thư mục hiện tại"),
            e("clone", "git clone <url> [dir]", "Sao chép một kho từ xa về máy"),
            e("add-p", "git add -p", "Chọn từng đoạn thay đổi để đưa vào vùng chờ"),
            e("add-all", "git add -A", "Đưa mọi thay đổi vào vùng chờ, kể cả tệp mới và tệp đã xóa"),
            e("commit", "git commit -m \"message\"", "Tạo commit với thông điệp ngắn"),
            e("amend", "git commit --amend --no-edit", "Gộp phần đã stage vào commit cuối, giữ nguyên thông điệp"),
            e("log", "git log --oneline --graph --decorate --all", "Lịch sử dạng cây gọn của mọi nhánh"),
            e("log-file", "git log -p -- <file>", "Lịch sử thay đổi chi tiết của một tệp"),
            e("diff", "git diff", "Thay đổi chưa stage"),
            e("diff-staged", "git diff --staged", "Thay đổi đã stage so với commit cuối"),
            e("branch", "git branch -vv", "Liệt kê nhánh local kèm nhánh đang theo dõi"),
            e("switch-c", "git switch -c <branch>", "Tạo nhánh mới và chuyển sang"),
            e("switch", "git switch <branch>", "Chuyển sang một nhánh có sẵn"),
            e("merge", "git merge --no-ff <branch>", "Gộp nhánh, luôn tạo commit merge"),
            e("rebase", "git rebase origin/main", "Đặt lại các commit của nhánh hiện tại lên trên origin/main"),
            e("rebase-i", "git rebase -i HEAD~3", "Sửa, gộp hoặc sắp xếp lại 3 commit gần nhất"),
            e("fetch", "git fetch --prune", "Tải thay đổi từ remote, bỏ các nhánh remote đã bị xóa"),
            e("pull", "git pull --rebase", "Kéo về rồi rebase thay vì tạo commit merge"),
            e("push-u", "git push -u origin <branch>", "Đẩy nhánh lần đầu và đặt nhánh theo dõi"),
            e("push-force", "git push --force-with-lease", "Ghi đè nhánh remote, nhưng dừng nếu người khác đã đẩy thêm"),
            e("stash", "git stash push -u -m \"wip\"", "Cất tạm mọi thay đổi, kể cả tệp chưa theo dõi"),
            e("stash-pop", "git stash pop", "Lấy lại phần cất tạm gần nhất"),
            e("reset-soft", "git reset --soft HEAD~1", "Bỏ commit cuối nhưng giữ thay đổi trong vùng chờ"),
            e("restore", "git restore <file>", "Hủy thay đổi chưa stage của một tệp"),
            e("restore-staged", "git restore --staged <file>", "Bỏ tệp khỏi vùng chờ, giữ nội dung đã sửa"),
            e("revert", "git revert <commit>", "Tạo commit mới đảo ngược một commit cũ"),
            e("cherry-pick", "git cherry-pick <commit>", "Áp dụng một commit từ nhánh khác vào nhánh hiện tại"),
            e("tag", "git tag -a v1.0.0 -m \"v1.0.0\"", "Tạo tag có chú thích"),
            e("blame", "git blame -L 10,20 <file>", "Ai đã sửa từng dòng từ dòng 10 đến 20"),
            e("reflog", "git reflog", "Nhật ký các vị trí HEAD từng trỏ tới, dùng để cứu commit bị mất"),
            e("clean", "git clean -fd", "Xóa tệp và thư mục chưa theo dõi (không hoàn tác được)"),
            e("remote", "git remote -v", "Liệt kê các remote và URL"),
        ],
    },
    Sheet {
        id: "docker",
        name: "Docker",
        icon: "server",
        entries: &[
            e("ps", "docker ps -a", "Liệt kê mọi container, kể cả đã dừng"),
            e("images", "docker images", "Liệt kê các image trên máy"),
            e("run", "docker run -d --name web -p 8080:80 nginx", "Chạy container nền, cổng 8080 của máy vào cổng 80 của container"),
            e("run-rm", "docker run --rm -it ubuntu bash", "Chạy container tương tác, tự xóa khi thoát"),
            e("run-v", "docker run --rm -v \"$PWD\":/app -w /app node:20 npm test", "Gắn thư mục hiện tại vào container và chạy lệnh trong đó"),
            e("run-env", "docker run -e KEY=value --env-file .env <image>", "Truyền biến môi trường vào container"),
            e("exec", "docker exec -it <container> sh", "Mở shell trong container đang chạy"),
            e("logs", "docker logs -f --tail 100 <container>", "Theo dõi log, bắt đầu từ 100 dòng cuối"),
            e("stop", "docker stop <container>", "Dừng container (SIGTERM, sau thời gian chờ thì SIGKILL)"),
            e("start", "docker start <container>", "Chạy lại container đã dừng"),
            e("rm", "docker rm -f <container>", "Xóa container, dừng trước nếu đang chạy"),
            e("rmi", "docker rmi <image>", "Xóa image"),
            e("build", "docker build -t myapp:1.0 .", "Build image từ Dockerfile trong thư mục hiện tại"),
            e("build-f", "docker build -f Dockerfile.prod --no-cache -t myapp .", "Build với Dockerfile khác và bỏ qua cache"),
            e("pull", "docker pull postgres:16", "Tải image từ registry"),
            e("tag", "docker tag myapp:1.0 registry.example.com/myapp:1.0", "Đặt thêm tên cho image để đẩy lên registry"),
            e("push", "docker push registry.example.com/myapp:1.0", "Đẩy image lên registry"),
            e("inspect", "docker inspect <container>", "Cấu hình chi tiết dạng JSON"),
            e("stats", "docker stats", "CPU, RAM, mạng của các container theo thời gian thực"),
            e("cp", "docker cp <container>:/path/file ./", "Sao chép tệp từ container ra máy"),
            e("network", "docker network ls", "Liệt kê các mạng Docker"),
            e("volume", "docker volume ls", "Liệt kê các volume"),
            e("df", "docker system df", "Dung lượng của image, container, volume và cache"),
            e("prune", "docker system prune", "Xóa container đã dừng, mạng không dùng, image treo và cache build"),
            e("compose-up", "docker compose up -d", "Khởi động các dịch vụ trong compose.yaml ở chế độ nền"),
            e("compose-build", "docker compose up -d --build", "Build lại image rồi khởi động dịch vụ"),
            e("compose-down", "docker compose down -v", "Dừng và xóa dịch vụ, kèm volume"),
            e("compose-logs", "docker compose logs -f <service>", "Theo dõi log của một dịch vụ"),
            e("compose-ps", "docker compose ps", "Trạng thái các dịch vụ của dự án"),
        ],
    },
    Sheet {
        id: "linux",
        name: "Lệnh Linux",
        icon: "linux",
        entries: &[
            e("ls", "ls -lah", "Liệt kê chi tiết, kể cả tệp ẩn, kích thước dễ đọc"),
            e("mkdir", "mkdir -p a/b/c", "Tạo thư mục, kèm thư mục cha nếu chưa có"),
            e("cp", "cp -r src/ dest/", "Sao chép thư mục đệ quy"),
            e("mv", "mv old.txt new.txt", "Đổi tên hoặc di chuyển tệp"),
            e("rm", "rm -rf <dir>", "Xóa thư mục và mọi thứ bên trong, không hỏi lại"),
            e("ln", "ln -s /path/target link", "Tạo liên kết tượng trưng"),
            e("find-name", "find . -type f -name \"*.log\"", "Tìm tệp theo tên"),
            e("find-mtime", "find . -type f -mtime -1", "Tệp được sửa trong 24 giờ qua"),
            e("grep", "grep -rn \"text\" .", "Tìm chuỗi đệ quy, kèm số dòng"),
            e("grep-l", "grep -ril \"text\" --include=\"*.js\" .", "Liệt kê tệp .js chứa chuỗi, không phân biệt hoa thường"),
            e("tail", "tail -f -n 100 app.log", "Theo dõi cuối tệp log"),
            e("less", "less +F app.log", "Xem tệp ở chế độ theo dõi; Ctrl+C để cuộn tự do"),
            e("wc", "wc -l file", "Đếm số dòng"),
            e("sort-uniq", "sort file | uniq -c | sort -rn", "Đếm các dòng trùng, nhiều nhất lên đầu"),
            e("awk", "awk '{print $1}' access.log", "In cột đầu tiên của mỗi dòng"),
            e("sed", "sed -i 's/old/new/g' file", "Thay chuỗi ngay trong tệp (GNU sed)"),
            e("xargs", "find . -name \"*.tmp\" -print0 | xargs -0 rm", "Xóa các tệp tìm được, an toàn với tên có khoảng trắng"),
            e("redirect", "cmd > out.txt 2>&1", "Ghi cả stdout và stderr vào tệp"),
            e("chmod-x", "chmod +x script.sh", "Cho phép chạy tệp"),
            e("chmod-755", "chmod 755 dir", "Chủ sở hữu toàn quyền, người khác đọc và chạy"),
            e("chown", "chown -R user:group dir", "Đổi chủ sở hữu đệ quy"),
            e("ps", "ps aux | grep <name>", "Tìm tiến trình theo tên"),
            e("htop", "htop", "Theo dõi tiến trình và tài nguyên (cần cài htop)"),
            e("kill", "kill -9 <pid>", "Buộc dừng tiến trình"),
            e("pkill", "pkill -f <pattern>", "Dừng các tiến trình có dòng lệnh khớp mẫu"),
            e("df", "df -h", "Dung lượng còn trống của các ổ"),
            e("du", "du -sh * | sort -h", "Kích thước từng mục trong thư mục, nhỏ đến lớn"),
            e("free", "free -h", "Bộ nhớ RAM và swap"),
            e("ss", "ss -tulpn", "Các cổng đang lắng nghe và tiến trình sở hữu"),
            e("curl", "curl -sS -X POST -H \"Content-Type: application/json\" -d '{\"a\":1}' <url>", "Gửi yêu cầu POST với nội dung JSON"),
            e("tar-c", "tar -czf archive.tar.gz dir/", "Nén thư mục thành .tar.gz"),
            e("tar-x", "tar -xzf archive.tar.gz -C /dest", "Giải nén .tar.gz vào thư mục đích"),
            e("systemctl", "systemctl status <service>", "Trạng thái một dịch vụ systemd"),
            e("journalctl", "journalctl -u <service> -f", "Theo dõi log của một dịch vụ"),
            e("history", "history | grep <text>", "Tìm lại lệnh đã gõ"),
        ],
    },
    Sheet {
        id: "powershell",
        name: "PowerShell",
        icon: "terminal",
        entries: &[
            e("gci", "Get-ChildItem -Recurse -Filter *.log", "Liệt kê tệp .log đệ quy"),
            e("gci-force", "Get-ChildItem -Force", "Liệt kê kể cả tệp ẩn"),
            e("tail", "Get-Content app.log -Tail 50 -Wait", "Theo dõi 50 dòng cuối của tệp"),
            e("sls", "Select-String -Path *.cs -Pattern \"TODO\"", "Tìm chuỗi trong các tệp, như grep"),
            e("mkdir", "New-Item -ItemType Directory -Force <path>", "Tạo thư mục, kèm thư mục cha"),
            e("copy", "Copy-Item <src> <dest> -Recurse", "Sao chép tệp hoặc thư mục"),
            e("move", "Move-Item old.txt new.txt", "Di chuyển hoặc đổi tên"),
            e("remove", "Remove-Item <path> -Recurse -Force", "Xóa thư mục và nội dung bên trong"),
            e("test-path", "Test-Path .\\config.json", "Kiểm tra tệp hoặc thư mục có tồn tại"),
            e("top-cpu", "Get-Process | Sort-Object CPU -Descending | Select-Object -First 10", "10 tiến trình dùng CPU nhiều nhất"),
            e("stop-process", "Stop-Process -Name notepad", "Dừng tiến trình theo tên"),
            e("services", "Get-Service | Where-Object Status -eq Running", "Các dịch vụ đang chạy"),
            e("restart-service", "Restart-Service <name>", "Khởi động lại dịch vụ (cần quyền quản trị)"),
            e("port", "Get-NetTCPConnection -LocalPort 8080", "Kết nối đang dùng cổng 8080"),
            e("tnc", "Test-NetConnection <host> -Port 443", "Kiểm tra kết nối tới một cổng"),
            e("iwr", "Invoke-WebRequest <url> -OutFile file.zip", "Tải tệp từ URL"),
            e("irm", "Invoke-RestMethod <url> | ConvertTo-Json -Depth 5", "Gọi API và in kết quả dạng JSON"),
            e("json", "Get-Content data.json -Raw | ConvertFrom-Json", "Đọc tệp JSON thành đối tượng"),
            e("csv", "Import-Csv data.csv | Where-Object { [int]$_.Age -gt 30 }", "Đọc CSV và lọc theo một cột"),
            e("export-csv", "Get-Process | Export-Csv procs.csv -NoTypeInformation", "Xuất kết quả ra tệp CSV"),
            e("env-path", "$env:PATH -split ';'", "Xem từng thư mục trong PATH"),
            e("env-set", "$env:NODE_ENV = \"production\"", "Đặt biến môi trường cho phiên hiện tại"),
            e("lines", "(Get-Content file.txt | Measure-Object -Line).Lines", "Đếm số dòng của tệp"),
            e("foreach", "1..5 | ForEach-Object { \"Item $_\" }", "Lặp qua từng phần tử của pipeline"),
            e("help", "Get-Help <cmdlet> -Examples", "Xem ví dụ cách dùng một lệnh"),
            e("gcm", "Get-Command *network*", "Tìm lệnh theo tên"),
            e("history", "Get-History", "Các lệnh đã chạy trong phiên"),
            e("policy", "Set-ExecutionPolicy -Scope CurrentUser RemoteSigned", "Cho phép chạy script cục bộ cho người dùng hiện tại"),
            e("zip", "Compress-Archive -Path dir\\* -DestinationPath out.zip", "Nén thành tệp zip"),
            e("unzip", "Expand-Archive out.zip -DestinationPath dir", "Giải nén tệp zip"),
        ],
    },
    Sheet {
        id: "sql",
        name: "SQL",
        icon: "database",
        entries: &[
            e("select", "SELECT col1, col2 FROM t WHERE x = 1 ORDER BY col1 DESC;", "Lấy dữ liệu có điều kiện và sắp xếp"),
            e("distinct", "SELECT DISTINCT city FROM customers;", "Các giá trị không trùng nhau"),
            e("limit", "SELECT * FROM t ORDER BY id LIMIT 10 OFFSET 20;", "Phân trang (MySQL, PostgreSQL, SQLite)"),
            e("like", "WHERE name LIKE 'abc%'", "So khớp mẫu: % là chuỗi bất kỳ, _ là một ký tự"),
            e("ilike", "WHERE name ILIKE '%abc%'", "(PostgreSQL) LIKE không phân biệt hoa thường"),
            e("in", "WHERE status IN ('new', 'paid')", "Thuộc một danh sách giá trị"),
            e("between", "WHERE created_at BETWEEN '2024-01-01' AND '2024-12-31'", "Trong khoảng, tính cả hai đầu"),
            e("null", "WHERE deleted_at IS NULL", "So sánh với NULL phải dùng IS / IS NOT"),
            e("join", "SELECT o.id, c.name FROM orders o JOIN customers c ON c.id = o.customer_id;", "Chỉ lấy các dòng khớp ở cả hai bảng"),
            e("left-join", "SELECT c.name, o.id FROM customers c LEFT JOIN orders o ON o.customer_id = c.id;", "Giữ mọi dòng của bảng trái, NULL khi không khớp"),
            e("group-by", "SELECT status, COUNT(*) FROM orders GROUP BY status HAVING COUNT(*) > 10;", "Gom nhóm, lọc nhóm bằng HAVING"),
            e("aggregates", "SELECT COUNT(*), SUM(total), AVG(total), MIN(total), MAX(total) FROM orders;", "Các hàm tổng hợp thường dùng"),
            e("subquery", "SELECT * FROM t WHERE id IN (SELECT t_id FROM u);", "Truy vấn con"),
            e("exists", "WHERE EXISTS (SELECT 1 FROM u WHERE u.t_id = t.id)", "Có ít nhất một dòng liên quan"),
            e("cte", "WITH big AS (SELECT * FROM orders WHERE total > 100)\nSELECT * FROM big;", "Bảng tạm đặt tên (CTE) cho truy vấn dễ đọc"),
            e("window", "SELECT name, ROW_NUMBER() OVER (PARTITION BY dept ORDER BY salary DESC) AS rn FROM emp;", "Hàm cửa sổ: đánh số trong từng nhóm"),
            e("case", "CASE WHEN total > 100 THEN 'big' ELSE 'small' END", "Biểu thức điều kiện"),
            e("coalesce", "COALESCE(phone, email, 'n/a')", "Giá trị đầu tiên khác NULL"),
            e("concat", "CONCAT(first_name, ' ', last_name)", "Nối chuỗi; PostgreSQL còn có toán tử ||"),
            e("insert", "INSERT INTO t (a, b) VALUES (1, 'x'), (2, 'y');", "Thêm nhiều dòng một lần"),
            e("update", "UPDATE t SET a = 1 WHERE id = 5;", "Sửa dữ liệu; đừng quên WHERE"),
            e("delete", "DELETE FROM t WHERE id = 5;", "Xóa dòng; thiếu WHERE sẽ xóa hết"),
            e("upsert-pg", "INSERT INTO t (id, a) VALUES (1, 'x')\nON CONFLICT (id) DO UPDATE SET a = EXCLUDED.a;", "(PostgreSQL) Thêm, hoặc cập nhật nếu trùng khóa"),
            e("upsert-mysql", "INSERT INTO t (id, a) VALUES (1, 'x')\nON DUPLICATE KEY UPDATE a = VALUES(a);", "(MySQL) Thêm, hoặc cập nhật nếu trùng khóa"),
            e("returning", "INSERT INTO t (a) VALUES (1) RETURNING id;", "(PostgreSQL) Trả về cột của dòng vừa thêm"),
            e("create-table", "CREATE TABLE users (\n  id BIGINT PRIMARY KEY,\n  email VARCHAR(255) NOT NULL UNIQUE,\n  created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP\n);", "Tạo bảng với khóa chính và ràng buộc"),
            e("identity-pg", "id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY", "(PostgreSQL) Cột tự tăng theo chuẩn SQL"),
            e("auto-increment", "id BIGINT AUTO_INCREMENT PRIMARY KEY", "(MySQL) Cột tự tăng"),
            e("alter-add", "ALTER TABLE users ADD COLUMN phone VARCHAR(20);", "Thêm cột vào bảng"),
            e("index", "CREATE INDEX idx_orders_customer ON orders (customer_id);", "Tạo chỉ mục để tìm nhanh hơn"),
            e("transaction", "BEGIN;\nUPDATE accounts SET balance = balance - 100 WHERE id = 1;\nCOMMIT; -- or ROLLBACK;", "Giao dịch: tất cả cùng thành công hoặc cùng hủy"),
            e("explain", "EXPLAIN ANALYZE SELECT * FROM orders WHERE customer_id = 1;", "Chạy và xem kế hoạch thực thi (PostgreSQL; MySQL 8.0.18+)"),
            e("show-tables", "SHOW TABLES;   -- MySQL\n\\dt            -- psql", "Liệt kê bảng: MySQL dùng SHOW TABLES, psql dùng \\dt"),
            e("describe", "DESCRIBE users;  -- MySQL\n\\d users        -- psql", "Xem cấu trúc một bảng"),
        ],
    },
    Sheet {
        id: "regex",
        name: "Biểu thức chính quy",
        icon: "regex",
        entries: &[
            e("dot", ".", "Một ký tự bất kỳ (trừ xuống dòng, nếu không bật cờ s)"),
            e("digit", "\\d", "Một chữ số; \\D là ký tự không phải số"),
            e("word", "\\w", "Chữ, số hoặc gạch dưới; \\W là ngược lại"),
            e("space", "\\s", "Khoảng trắng (cách, tab, xuống dòng); \\S là ngược lại"),
            e("set", "[abc]", "Một trong các ký tự a, b, c"),
            e("range", "[a-z0-9]", "Một ký tự trong khoảng"),
            e("not-set", "[^abc]", "Một ký tự không thuộc danh sách"),
            e("start", "^", "Đầu chuỗi (đầu dòng với cờ m)"),
            e("end", "$", "Cuối chuỗi (cuối dòng với cờ m)"),
            e("boundary", "\\bword\\b", "Ranh giới từ: khớp nguyên từ word"),
            e("star", "a*", "0 lần trở lên"),
            e("plus", "a+", "1 lần trở lên"),
            e("optional", "colou?r", "Ký tự đứng trước có hoặc không (color, colour)"),
            e("count", "a{2,5}", "Từ 2 đến 5 lần; {3} đúng 3 lần; {2,} ít nhất 2 lần"),
            e("lazy", ".*?", "Khớp ít nhất có thể (không tham lam)"),
            e("group", "(abc)", "Nhóm bắt, dùng lại bằng $1 hoặc \\1"),
            e("non-capture", "(?:abc)", "Nhóm nhưng không bắt"),
            e("named", "(?<year>\\d{4})", "Nhóm có tên (Python viết (?P<year>…))"),
            e("alternation", "cat|dog", "Cái này hoặc cái kia"),
            e("backreference", "(\\w)\\1", "Tham chiếu lại nhóm đã bắt: một ký tự lặp đôi"),
            e("lookahead", "foo(?=bar)", "foo khi ngay sau là bar (không lấy bar)"),
            e("neg-lookahead", "foo(?!bar)", "foo khi ngay sau không phải bar"),
            e("lookbehind", "(?<=\\$)\\d+", "Chuỗi số đứng sau dấu $ (không lấy dấu $)"),
            e("neg-lookbehind", "(?<![\\d-])\\d+", "Chuỗi số không đứng sau dấu trừ"),
            e("escape", "\\. \\* \\? \\( \\) \\[ \\\\", "Thêm \\ trước ký tự đặc biệt để khớp nguyên văn"),
            e("flag-i", "(?i)", "Không phân biệt hoa thường (cờ i)"),
            e("flag-m", "(?m)", "^ và $ khớp ở từng dòng (cờ m)"),
            e("flag-s", "(?s)", "Dấu . khớp cả xuống dòng (cờ s)"),
            e("email", "^[\\w.+-]+@[\\w-]+(\\.[\\w-]+)+$", "Email ở dạng đơn giản (không đủ theo chuẩn)"),
            e("ipv4", "^(\\d{1,3}\\.){3}\\d{1,3}$", "Dạng địa chỉ IPv4 (không kiểm tra giới hạn 255)"),
            e("date", "^\\d{4}-\\d{2}-\\d{2}$", "Ngày dạng YYYY-MM-DD"),
            e("phone-vn", "^(0|\\+84)\\d{9}$", "Số điện thoại Việt Nam 10 số (dạng đơn giản)"),
            e("trim", "^\\s+|\\s+$", "Khoảng trắng ở đầu hoặc cuối chuỗi"),
        ],
    },
    Sheet {
        id: "http-status",
        name: "Mã trạng thái HTTP",
        icon: "globe",
        entries: &[
            e("100", "100 Continue", "Máy chủ đã nhận phần đầu, máy khách gửi tiếp nội dung"),
            e("101", "101 Switching Protocols", "Chuyển giao thức, ví dụ nâng cấp lên WebSocket"),
            e("200", "200 OK", "Thành công"),
            e("201", "201 Created", "Đã tạo tài nguyên mới, thường kèm header Location"),
            e("202", "202 Accepted", "Đã nhận yêu cầu, sẽ xử lý sau"),
            e("204", "204 No Content", "Thành công, không có nội dung trả về"),
            e("206", "206 Partial Content", "Trả về một phần, theo header Range"),
            e("301", "301 Moved Permanently", "Đã chuyển hẳn sang địa chỉ khác"),
            e("302", "302 Found", "Chuyển hướng tạm thời"),
            e("303", "303 See Other", "Xem kết quả ở địa chỉ khác bằng GET (sau POST)"),
            e("304", "304 Not Modified", "Bản trong cache vẫn dùng được"),
            e("307", "307 Temporary Redirect", "Chuyển hướng tạm thời, giữ nguyên phương thức và nội dung"),
            e("308", "308 Permanent Redirect", "Chuyển hẳn, giữ nguyên phương thức và nội dung"),
            e("400", "400 Bad Request", "Yêu cầu sai cú pháp hoặc dữ liệu không hợp lệ"),
            e("401", "401 Unauthorized", "Chưa xác thực hoặc thông tin đăng nhập sai"),
            e("403", "403 Forbidden", "Đã xác thực nhưng không có quyền"),
            e("404", "404 Not Found", "Không tìm thấy tài nguyên"),
            e("405", "405 Method Not Allowed", "Địa chỉ này không hỗ trợ phương thức đó"),
            e("408", "408 Request Timeout", "Máy khách gửi yêu cầu quá chậm"),
            e("409", "409 Conflict", "Xung đột với trạng thái hiện tại, ví dụ trùng dữ liệu"),
            e("410", "410 Gone", "Tài nguyên đã bị xóa vĩnh viễn"),
            e("413", "413 Content Too Large", "Nội dung gửi lên quá lớn"),
            e("415", "415 Unsupported Media Type", "Content-Type không được hỗ trợ"),
            e("422", "422 Unprocessable Content", "Đúng cú pháp nhưng dữ liệu không hợp lệ"),
            e("429", "429 Too Many Requests", "Gửi quá nhiều yêu cầu, xem Retry-After"),
            e("500", "500 Internal Server Error", "Lỗi không mong muốn ở máy chủ"),
            e("501", "501 Not Implemented", "Máy chủ không hỗ trợ chức năng này"),
            e("502", "502 Bad Gateway", "Proxy nhận phản hồi lỗi từ máy chủ phía sau"),
            e("503", "503 Service Unavailable", "Máy chủ quá tải hoặc đang bảo trì"),
            e("504", "504 Gateway Timeout", "Proxy chờ máy chủ phía sau quá lâu"),
        ],
    },
    Sheet {
        id: "http-headers",
        name: "Header HTTP",
        icon: "list",
        entries: &[
            e("content-type", "Content-Type: application/json; charset=utf-8", "Kiểu dữ liệu của nội dung"),
            e("accept", "Accept: application/json", "Kiểu dữ liệu máy khách muốn nhận"),
            e("authorization", "Authorization: Bearer <token>", "Gửi token xác thực"),
            e("basic-auth", "Authorization: Basic <base64(user:pass)>", "Xác thực cơ bản, tên và mật khẩu mã hóa Base64"),
            e("cache-no-store", "Cache-Control: no-store", "Không lưu phản hồi vào cache"),
            e("cache-max-age", "Cache-Control: public, max-age=3600", "Cho phép cache trong 1 giờ"),
            e("etag", "ETag: \"33a64df5\"", "Mã phiên bản của tài nguyên"),
            e("if-none-match", "If-None-Match: \"33a64df5\"", "Chỉ trả nội dung nếu phiên bản đã đổi, không thì 304"),
            e("last-modified", "Last-Modified: Wed, 21 Oct 2015 07:28:00 GMT", "Thời điểm tài nguyên được sửa lần cuối"),
            e("content-length", "Content-Length: 348", "Độ dài nội dung, tính bằng byte"),
            e("content-encoding", "Content-Encoding: gzip", "Nội dung đã được nén"),
            e("accept-encoding", "Accept-Encoding: gzip, br", "Các kiểu nén máy khách hỗ trợ"),
            e("content-disposition", "Content-Disposition: attachment; filename=\"report.pdf\"", "Gợi ý trình duyệt tải về với tên tệp"),
            e("location", "Location: /users/42", "Địa chỉ chuyển hướng hoặc tài nguyên vừa tạo"),
            e("set-cookie", "Set-Cookie: id=abc; HttpOnly; Secure; SameSite=Lax", "Máy chủ đặt cookie"),
            e("cookie", "Cookie: id=abc; theme=dark", "Trình duyệt gửi các cookie đã lưu"),
            e("user-agent", "User-Agent: Mozilla/5.0 (...)", "Phần mềm gửi yêu cầu"),
            e("referer", "Referer: https://example.com/page", "Trang dẫn tới yêu cầu này"),
            e("origin", "Origin: https://app.example.com", "Nguồn gốc của yêu cầu, dùng cho CORS"),
            e("acao", "Access-Control-Allow-Origin: https://app.example.com", "CORS: nguồn gốc được phép đọc phản hồi"),
            e("acam", "Access-Control-Allow-Methods: GET, POST, PUT, DELETE", "CORS: các phương thức được phép"),
            e("hsts", "Strict-Transport-Security: max-age=31536000; includeSubDomains", "Buộc trình duyệt chỉ dùng HTTPS trong một năm"),
            e("csp", "Content-Security-Policy: default-src 'self'", "Chỉ cho tải tài nguyên từ chính trang"),
            e("nosniff", "X-Content-Type-Options: nosniff", "Cấm trình duyệt tự đoán kiểu dữ liệu"),
            e("retry-after", "Retry-After: 120", "Số giây nên chờ trước khi thử lại"),
            e("range", "Range: bytes=0-1023", "Chỉ lấy một đoạn của tài nguyên"),
            e("x-forwarded-for", "X-Forwarded-For: 203.0.113.7, 10.0.0.1", "Địa chỉ IP gốc của máy khách đi qua proxy"),
            e("vary", "Vary: Accept-Encoding", "Cache phải phân biệt phản hồi theo header này"),
        ],
    },
    Sheet {
        id: "vim",
        name: "Vim cơ bản",
        icon: "edit",
        entries: &[
            e("esc", "Esc", "Về chế độ thường (Normal)"),
            e("i", "i", "Chèn trước con trỏ"),
            e("a", "a", "Chèn sau con trỏ"),
            e("o", "o / O", "Mở dòng mới bên dưới / bên trên"),
            e("write", ":w", "Lưu tệp"),
            e("quit", ":q", "Thoát"),
            e("write-quit", ":wq", "Lưu rồi thoát"),
            e("force-quit", ":q!", "Thoát, bỏ mọi thay đổi"),
            e("hjkl", "h j k l", "Sang trái, xuống, lên, sang phải"),
            e("words", "w / b", "Tới đầu từ kế tiếp / trước đó"),
            e("line-ends", "0 / $", "Đầu dòng / cuối dòng"),
            e("file-ends", "gg / G", "Đầu tệp / cuối tệp"),
            e("goto-line", ":42", "Tới dòng 42"),
            e("dd", "dd", "Cắt cả dòng"),
            e("yy", "yy", "Sao chép cả dòng"),
            e("p", "p / P", "Dán sau / trước con trỏ"),
            e("x", "x", "Xóa ký tự dưới con trỏ"),
            e("dw", "dw", "Xóa tới đầu từ kế tiếp"),
            e("ciw", "ciw", "Xóa từ dưới con trỏ và chuyển sang chèn"),
            e("undo", "u", "Hoàn tác"),
            e("redo", "Ctrl+r", "Làm lại"),
            e("repeat", ".", "Lặp lại thao tác sửa vừa rồi"),
            e("search", "/text", "Tìm xuống; n tới kết quả sau, N kết quả trước"),
            e("star", "*", "Tìm từ đang ở dưới con trỏ"),
            e("replace", ":%s/old/new/g", "Thay tất cả trong tệp"),
            e("replace-confirm", ":%s/old/new/gc", "Thay tất cả, hỏi từng chỗ"),
            e("visual", "v / V / Ctrl+v", "Chọn theo ký tự / dòng / khối"),
            e("indent", ">> / <<", "Thụt lề / bỏ thụt lề dòng"),
            e("number", ":set number", "Hiện số dòng"),
            e("edit", ":e <file>", "Mở tệp khác"),
            e("split", ":sp / :vsp", "Chia cửa sổ ngang / dọc"),
        ],
    },
    Sheet {
        id: "markdown",
        name: "Markdown",
        icon: "markdown",
        entries: &[
            e("h1", "# Heading 1", "Tiêu đề cấp 1"),
            e("h2", "## Heading 2", "Tiêu đề cấp 2 (tới ###### là cấp 6)"),
            e("bold", "**bold**", "Chữ đậm"),
            e("italic", "*italic*", "Chữ nghiêng"),
            e("strike", "~~strike~~", "Gạch ngang (GFM)"),
            e("inline-code", "`code`", "Mã trong dòng"),
            e("code-block", "```js\nconsole.log(1);\n```", "Khối mã có tô màu theo ngôn ngữ"),
            e("link", "[text](https://example.com)", "Liên kết"),
            e("ref-link", "[text][id]\n\n[id]: https://example.com", "Liên kết tham chiếu, khai báo địa chỉ ở chỗ khác"),
            e("autolink", "<https://example.com>", "Liên kết tự động từ địa chỉ"),
            e("image", "![alt text](image.png)", "Chèn ảnh"),
            e("ul", "- item\n  - nested item", "Danh sách gạch đầu dòng, thụt 2 dấu cách để lồng"),
            e("ol", "1. first\n2. second", "Danh sách đánh số"),
            e("task", "- [ ] todo\n- [x] done", "Danh sách việc cần làm (GFM)"),
            e("quote", "> quoted text", "Trích dẫn"),
            e("hr", "---", "Đường kẻ ngang"),
            e("table", "| Name | Age |\n|:-----|----:|\n| An   |  30 |", "Bảng; dấu : quy định căn trái / phải (GFM)"),
            e("line-break", "line one  \nline two", "Hai dấu cách cuối dòng để xuống dòng mà không sang đoạn mới"),
            e("escape", "\\*not italic\\*", "Thêm \\ để hiện ký tự đặc biệt nguyên văn"),
            e("footnote", "Text[^1]\n\n[^1]: The note.", "Chú thích cuối trang (GFM)"),
            e("details", "<details>\n<summary>More</summary>\n\nHidden text\n</details>", "Phần thu gọn, bấm để mở (HTML trong Markdown)"),
            e("comment", "<!-- hidden comment -->", "Ghi chú không hiển thị"),
        ],
    },
    Sheet {
        id: "cron",
        name: "Cron",
        icon: "clock",
        entries: &[
            e("format", "* * * * * command", "5 trường: phút, giờ, ngày, tháng, thứ (0–7, 0 và 7 là Chủ nhật)"),
            e("every-5", "*/5 * * * *", "Mỗi 5 phút"),
            e("hourly", "0 * * * *", "Đầu mỗi giờ"),
            e("every-6h", "0 */6 * * *", "Mỗi 6 giờ (0h, 6h, 12h, 18h)"),
            e("daily-2am", "0 2 * * *", "2 giờ sáng mỗi ngày"),
            e("twice", "0 9,18 * * *", "9 giờ và 18 giờ mỗi ngày"),
            e("weekdays", "30 8 * * 1-5", "8 giờ 30 từ thứ Hai đến thứ Sáu"),
            e("office-hours", "*/15 9-17 * * 1-5", "Mỗi 15 phút trong giờ hành chính các ngày thường"),
            e("sunday", "0 0 * * 0", "Nửa đêm mỗi Chủ nhật"),
            e("monthly", "0 0 1 * *", "Nửa đêm ngày 1 mỗi tháng"),
            e("yearly", "0 0 1 1 *", "Nửa đêm ngày 1 tháng 1"),
            e("dom-or-dow", "0 0 13 * 5", "Ngày 13 HOẶC mọi thứ Sáu: đặt cả hai trường thì cron lấy hợp"),
            e("reboot", "@reboot command", "Chạy một lần khi máy khởi động"),
            e("at-hourly", "@hourly", "Như 0 * * * *"),
            e("at-daily", "@daily", "Như 0 0 * * *"),
            e("at-weekly", "@weekly", "Như 0 0 * * 0"),
            e("at-monthly", "@monthly", "Như 0 0 1 * *"),
            e("log", "0 2 * * * /opt/backup.sh >> /var/log/backup.log 2>&1", "Ghi kết quả và lỗi của tác vụ vào tệp log"),
            e("percent", "0 0 * * * tar -czf /bak/$(date +\\%F).tgz /data", "Trong crontab, % phải viết là \\%"),
            e("path", "PATH=/usr/local/bin:/usr/bin:/bin", "Cron chạy với PATH tối giản; khai báo ở đầu crontab"),
            e("mailto", "MAILTO=\"\"", "Không gửi thư kết quả tác vụ"),
            e("edit", "crontab -e", "Sửa crontab của người dùng hiện tại"),
            e("list", "crontab -l", "Xem crontab hiện tại"),
            e("remove", "crontab -r", "Xóa toàn bộ crontab (không hỏi lại)"),
        ],
    },
    Sheet {
        id: "kubectl",
        name: "Kubernetes (kubectl)",
        icon: "cloud",
        entries: &[
            e("get-pods-all", "kubectl get pods -A", "Pod của mọi namespace"),
            e("get-pods-wide", "kubectl get pods -o wide", "Pod kèm node và IP"),
            e("get-all", "kubectl get deploy,svc,ingress", "Deployment, service và ingress của namespace"),
            e("describe", "kubectl describe pod <pod>", "Chi tiết và sự kiện của một pod"),
            e("yaml", "kubectl get pod <pod> -o yaml", "Xem định nghĩa đầy đủ dạng YAML"),
            e("logs", "kubectl logs -f <pod>", "Theo dõi log của pod"),
            e("logs-deploy", "kubectl logs -f deploy/<name> -c <container>", "Log của một container trong deployment"),
            e("logs-previous", "kubectl logs <pod> --previous", "Log của lần chạy trước (khi pod bị khởi động lại)"),
            e("exec", "kubectl exec -it <pod> -- sh", "Mở shell trong pod"),
            e("apply", "kubectl apply -f manifest.yaml", "Tạo hoặc cập nhật tài nguyên từ tệp"),
            e("diff", "kubectl diff -f manifest.yaml", "Xem trước thay đổi trước khi apply"),
            e("delete", "kubectl delete -f manifest.yaml", "Xóa các tài nguyên định nghĩa trong tệp"),
            e("scale", "kubectl scale deploy/<name> --replicas=3", "Đổi số bản chạy"),
            e("set-image", "kubectl set image deploy/<name> <container>=<image>:<tag>", "Cập nhật image của deployment"),
            e("rollout-status", "kubectl rollout status deploy/<name>", "Theo dõi tiến độ triển khai"),
            e("rollout-undo", "kubectl rollout undo deploy/<name>", "Quay về phiên bản trước"),
            e("rollout-restart", "kubectl rollout restart deploy/<name>", "Khởi động lại lần lượt các pod"),
            e("port-forward", "kubectl port-forward svc/<name> 8080:80", "Chuyển cổng 8080 của máy vào cổng 80 của service"),
            e("contexts", "kubectl config get-contexts", "Liệt kê các cụm (context) đã cấu hình"),
            e("use-context", "kubectl config use-context <name>", "Chuyển sang cụm khác"),
            e("namespace", "kubectl config set-context --current --namespace=<ns>", "Đặt namespace mặc định"),
            e("top", "kubectl top pods", "CPU và RAM của pod (cần metrics-server)"),
            e("events", "kubectl get events --sort-by=.metadata.creationTimestamp", "Sự kiện theo thứ tự thời gian"),
            e("secret", "kubectl create secret generic <name> --from-literal=password=<value>", "Tạo secret từ giá trị"),
            e("secret-read", "kubectl get secret <name> -o jsonpath='{.data.password}' | base64 -d", "Đọc một khóa của secret"),
            e("debug-pod", "kubectl run tmp --rm -it --image=busybox -- sh", "Pod tạm để gỡ lỗi, tự xóa khi thoát"),
            e("cp", "kubectl cp <pod>:/path/file ./file", "Sao chép tệp từ pod ra máy"),
            e("drain", "kubectl drain <node> --ignore-daemonsets", "Chuyển pod khỏi node để bảo trì"),
            e("explain", "kubectl explain deployment.spec", "Giải thích các trường của tài nguyên"),
            e("api-resources", "kubectl api-resources", "Các loại tài nguyên cụm hỗ trợ"),
        ],
    },
    Sheet {
        id: "ssh",
        name: "SSH / SCP",
        icon: "key",
        entries: &[
            e("connect", "ssh user@host", "Kết nối tới máy chủ"),
            e("port", "ssh -p 2222 user@host", "Kết nối qua cổng khác"),
            e("identity", "ssh -i ~/.ssh/id_ed25519 user@host", "Dùng một khóa riêng cụ thể"),
            e("keygen", "ssh-keygen -t ed25519 -C \"you@example.com\"", "Tạo cặp khóa mới"),
            e("copy-id", "ssh-copy-id user@host", "Cài khóa công khai lên máy chủ để đăng nhập không cần mật khẩu"),
            e("agent", "eval \"$(ssh-agent -s)\" && ssh-add", "Nạp khóa vào ssh-agent để khỏi nhập passphrase nhiều lần"),
            e("config", "Host prod\n  HostName 203.0.113.10\n  User deploy\n  Port 2222\n  IdentityFile ~/.ssh/id_ed25519", "Khai báo trong ~/.ssh/config, sau đó chỉ cần ssh prod"),
            e("command", "ssh user@host 'df -h'", "Chạy một lệnh trên máy chủ rồi thoát"),
            e("local-forward", "ssh -L 5433:localhost:5432 user@host", "Mở cổng 5433 trên máy mình tới cổng 5432 phía máy chủ"),
            e("remote-forward", "ssh -R 8080:localhost:3000 user@host", "Cho máy chủ truy cập cổng 3000 của máy mình qua cổng 8080"),
            e("socks", "ssh -D 1080 user@host", "Proxy SOCKS qua máy chủ"),
            e("tunnel-only", "ssh -N -f -L 5433:localhost:5432 user@host", "Chỉ mở đường hầm, chạy nền, không mở shell"),
            e("jump", "ssh -J user@bastion user@internal", "Đi qua máy trung gian (bastion)"),
            e("verbose", "ssh -v user@host", "In chi tiết quá trình kết nối để gỡ lỗi"),
            e("known-hosts", "ssh-keygen -R host", "Xóa khóa cũ của máy chủ khỏi known_hosts"),
            e("key-perms", "chmod 700 ~/.ssh && chmod 600 ~/.ssh/id_ed25519", "Quyền đúng cho thư mục và khóa riêng"),
            e("scp-up", "scp file.txt user@host:/tmp/", "Gửi tệp lên máy chủ"),
            e("scp-down", "scp user@host:/var/log/app.log .", "Tải tệp từ máy chủ về"),
            e("scp-dir", "scp -r dir/ user@host:/srv/", "Sao chép cả thư mục"),
            e("scp-port", "scp -P 2222 file.txt user@host:~", "scp dùng -P (chữ hoa) để chọn cổng"),
            e("rsync", "rsync -avz --progress dir/ user@host:/srv/dir/", "Đồng bộ thư mục, chỉ gửi phần thay đổi"),
            e("rsync-delete", "rsync -avz --delete dir/ user@host:/srv/dir/", "Đồng bộ và xóa tệp không còn ở nguồn"),
            e("sftp", "sftp user@host", "Phiên truyền tệp tương tác (get, put, ls)"),
        ],
    },
];

// ---- end data ----

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn fold_drops_case_and_vietnamese_marks() {
        assert_eq!(fold("Trạng Thái NHÁNH"), "trang thai nhanh");
        assert_eq!(fold("Đổi tên"), "doi ten");
        // Decomposed marks (combining characters) are dropped too.
        assert_eq!(fold("Nha\u{301}nh"), "nhanh");
        assert_eq!(words("  Xóa   THƯ mục "), vec!["xoa", "thu", "muc"]);
    }

    #[test]
    fn search_ignores_marks_and_case() {
        let git_status = find("git:status").unwrap();
        for q in ["trạng thái", "trang thai", "TRANG THAI", "Trạng"] {
            assert!(search(q).contains(&git_status), "{q}");
        }
    }

    #[test]
    fn search_needs_every_word_and_matches_snippets() {
        let r = search("docker logs");
        assert!(r.contains(&find("docker:logs").unwrap()));
        assert!(r.iter().all(|&(si, _)| SHEETS[si].id == "docker"), "every word must match");
        assert!(search("kubectl port-forward").contains(&find("kubectl:port-forward").unwrap()));
        assert!(search("404").contains(&find("http-status:404").unwrap()));
        assert!(search("zzzz qqqq").is_empty());
        assert!(search("   ").is_empty());
    }

    #[test]
    fn search_groups_by_sheet_with_snippet_matches_first() {
        let r = search("log");
        let mut sheets: Vec<usize> = r.iter().map(|x| x.0).collect();
        sheets.dedup();
        let mut sorted = sheets.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sheets, sorted, "results are grouped by sheet in sheet order");
        for si in sorted {
            let in_code: Vec<bool> = r.iter().filter(|x| x.0 == si).map(|&(si, ei)| fold(SHEETS[si].entries[ei].code).contains("log")).collect();
            assert!(in_code.windows(2).all(|w| w[0] >= w[1]), "snippet matches first in {}", SHEETS[si].id);
        }
    }

    #[test]
    fn data_has_no_empty_fields_or_duplicate_ids() {
        let mut sheet_ids = HashSet::new();
        let mut entry_ids = HashSet::new();
        for s in SHEETS {
            assert!(!s.id.trim().is_empty() && !s.name.trim().is_empty() && !s.icon.trim().is_empty(), "sheet {}", s.id);
            assert!(!s.id.contains(':'), "sheet id {}", s.id);
            assert!(sheet_ids.insert(s.id), "duplicate sheet id {}", s.id);
            assert!((15..=40).contains(&s.entries.len()), "{} has {} entries", s.id, s.entries.len());
            let mut codes = HashSet::new();
            for e in s.entries {
                let id = entry_id(s, e);
                assert!(!e.key.trim().is_empty() && !e.code.trim().is_empty() && !e.desc.trim().is_empty(), "{id}");
                assert_eq!(e.desc.trim(), e.desc, "{id}: description has outer spaces");
                assert!(!e.desc.contains('\n'), "{id}: description is one line");
                assert_eq!(e.code.trim(), e.code, "{id}: snippet has outer spaces");
                assert!(entry_ids.insert(id.clone()), "duplicate id {id}");
                assert!(codes.insert(e.code), "{id}: same snippet twice in {}", s.id);
                assert_eq!(find(&id), Some((SHEETS.iter().position(|x| x.id == s.id).unwrap(), s.entries.iter().position(|x| x.key == e.key).unwrap())));
            }
        }
        assert_eq!(SHEETS.len(), 13);
    }

    #[test]
    fn view_lists_sheet_favourites_or_results() {
        assert_eq!(view(Pick::Sheet(1), "", &[]).len(), SHEETS[1].entries.len());
        let favs = vec!["ssh:connect".to_string(), "no:such".to_string(), "git:status".to_string()];
        assert_eq!(view(Pick::Favorites, "", &favs), vec![find("ssh:connect").unwrap(), find("git:status").unwrap()]);
        assert_eq!(view(Pick::Favorites, "cherry", &favs), search("cherry"));
        assert!(view(Pick::Sheet(99), "", &[]).is_empty());
    }

    #[test]
    fn toggle_adds_and_removes() {
        let mut f = Vec::new();
        assert!(toggle(&mut f, "git:status"));
        assert!(toggle(&mut f, "sql:select"));
        assert!(!toggle(&mut f, "git:status"));
        assert_eq!(f, vec!["sql:select".to_string()]);
    }

    #[test]
    fn saved_round_trips_and_cleans_up() {
        let s = Saved { version: 1, favorites: vec!["git:status".into(), "future:entry".into()], sheet: "fav".into() };
        assert_eq!(from_json(&to_json(&s)).unwrap(), s);
        let s = from_json("\u{feff}{\"favorites\":[\"a:b\",\"a:b\",\"\",\"c:d\"]}").unwrap();
        assert_eq!(s.favorites, vec!["a:b".to_string(), "c:d".to_string()]);
        assert_eq!(s.sheet, "");
        assert!(from_json("not json").is_err());
    }

    #[test]
    fn short_keeps_the_first_line() {
        assert_eq!(short("git status"), "git status");
        assert_eq!(short("BEGIN;\nCOMMIT;"), "BEGIN;…");
        assert_eq!(short(&"x".repeat(80)).chars().count(), 61);
    }
}
