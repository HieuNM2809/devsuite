//! Git, native (Fork-like): repository tabs, branches/tags/stashes, the commit graph, commit
//! details with colored diffs, staging, commit and fetch/pull/push. Uses the in-process backend
//! (`/git/snapshot`, `/git/commit`, `/git/diff`, `/git/exec`).

use crate::backend::{self, Pending};
use crate::theme::Palette;
use eframe::egui::{self, Color32, Pos2, RichText, Stroke};
use serde_json::{json, Value};
use std::path::PathBuf;

const LANE_COLORS: [u32; 8] = [0x2f6fe4, 0x2ea043, 0xd2992e, 0xc2456e, 0x8957e5, 0x1f9bb5, 0xe36209, 0x6e7781];
const ROW_H: f32 = 26.0;
const LANE_W: f32 = 14.0;

fn lane_color(i: u16) -> Color32 {
    let v = LANE_COLORS[i as usize % LANE_COLORS.len()];
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}
fn red() -> Color32 {
    Color32::from_rgb(0xcf, 0x22, 0x2e)
}
fn green() -> Color32 {
    Color32::from_rgb(0x2e, 0xa0, 0x43)
}

/// What the diff pane shows.
#[derive(Clone, PartialEq)]
enum DiffSel {
    Commit { sha: String, base: Option<String>, path: String },
    Unstaged { path: String, untracked: bool },
    Staged { path: String },
}

struct Repo {
    path: String,
    snap: Option<Value>,
    snap_req: Option<Pending>,
    selected: Option<String>,
    detail: Option<Value>,
    detail_req: Option<Pending>,
    diff_sel: Option<DiffSel>,
    diff: Option<Value>,
    diff_req: Option<Pending>,
    message: String,
    op_req: Option<(String, Pending)>,
    output: Option<(String, bool)>,
    filter: String,
}

impl Repo {
    fn new(ctx: &egui::Context, path: String) -> Self {
        let mut r = Self {
            path,
            snap: None,
            snap_req: None,
            selected: None,
            detail: None,
            detail_req: None,
            diff_sel: None,
            diff: None,
            diff_req: None,
            message: String::new(),
            op_req: None,
            output: None,
            filter: String::new(),
        };
        r.refresh(ctx);
        r
    }

    fn name(&self) -> String {
        PathBuf::from(&self.path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| self.path.clone())
    }

    fn refresh(&mut self, ctx: &egui::Context) {
        self.snap_req = Some(backend::post(ctx, "/git/snapshot", json!({ "repo": self.path, "all": true, "limit": 2000 })));
    }

    fn select(&mut self, ctx: &egui::Context, sha: &str) {
        self.selected = Some(sha.to_string());
        self.diff_sel = None;
        self.diff = None;
        self.detail = None;
        if sha != "WIP" {
            let stash = self.snap.as_ref().and_then(|s| s["refs"]["stashes"].as_array()).is_some_and(|a| a.iter().any(|x| x["sha"] == sha));
            self.detail_req = Some(backend::post(ctx, "/git/commit", json!({ "repo": self.path, "sha": sha, "stash": stash })));
        }
    }

    fn show_diff(&mut self, ctx: &egui::Context, sel: DiffSel) {
        let args: Vec<String> = match &sel {
            DiffSel::Commit { sha, base: Some(b), path } => vec!["diff".into(), "-M".into(), b.clone(), sha.clone(), "--".into(), path.clone()],
            DiffSel::Commit { sha, base: None, path } => vec!["show".into(), "--format=".into(), sha.clone(), "--".into(), path.clone()],
            DiffSel::Unstaged { path, untracked: true } => vec!["diff".into(), "--no-index".into(), "--".into(), "/dev/null".into(), path.clone()],
            DiffSel::Unstaged { path, .. } => vec!["diff".into(), "--".into(), path.clone()],
            DiffSel::Staged { path } => vec!["diff".into(), "--cached".into(), "-M".into(), "--".into(), path.clone()],
        };
        self.diff_sel = Some(sel);
        self.diff = None;
        self.diff_req = Some(backend::post(ctx, "/git/diff", json!({ "repo": self.path, "args": args })));
    }

    fn git(&mut self, ctx: &egui::Context, label: &str, args: &[&str]) {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        self.op_req = Some((label.to_string(), backend::post(ctx, "/git/exec", json!({ "repo": self.path, "args": args }))));
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(r) = self.snap_req.as_ref().and_then(Pending::poll) {
            self.snap_req = None;
            match r {
                Ok(v) => {
                    self.snap = Some(v);
                    let first = self.snap.as_ref().and_then(|s| s["rows"][0]["sha"].as_str()).map(str::to_string);
                    let still = self.selected.as_ref().is_some_and(|sel| self.snap.as_ref().and_then(|s| s["rows"].as_array()).is_some_and(|a| a.iter().any(|x| x["sha"] == sel.as_str())));
                    if !still {
                        if let Some(f) = first {
                            self.select(ctx, &f);
                        }
                    } else if self.selected.as_deref() == Some("WIP") {
                        if let Some(sel) = self.diff_sel.clone() {
                            self.show_diff(ctx, sel);
                        }
                    }
                }
                Err(e) => self.output = Some((e, true)),
            }
        }
        if let Some(r) = self.detail_req.as_ref().and_then(Pending::poll) {
            self.detail_req = None;
            match r {
                Ok(v) => self.detail = Some(v),
                Err(e) => self.output = Some((e, true)),
            }
        }
        if let Some(r) = self.diff_req.as_ref().and_then(Pending::poll) {
            self.diff_req = None;
            match r {
                Ok(v) => self.diff = Some(v),
                Err(e) => self.output = Some((e, true)),
            }
        }
        let done = self.op_req.as_ref().and_then(|(l, p)| p.poll().map(|r| (l.clone(), r)));
        if let Some((label, r)) = done {
            self.op_req = None;
            match r {
                Ok(v) => {
                    let code = v["code"].as_i64().unwrap_or(-1);
                    let text = format!("{}{}", v["stdout"].as_str().unwrap_or(""), v["stderr"].as_str().unwrap_or("")).trim().to_string();
                    if code == 0 {
                        if label == "Commit" {
                            self.message.clear();
                        }
                        self.output = Some((if text.is_empty() { format!("{label}: done") } else { format!("{label}: {text}") }, false));
                    } else {
                        self.output = Some((format!("{label} failed: {text}"), true));
                    }
                }
                Err(e) => self.output = Some((format!("{label} failed: {e}"), true)),
            }
            self.refresh(ctx);
        }
    }
}

pub struct Git {
    repos: Vec<Repo>,
    active: usize,
    recent: Vec<String>,
    open_path: String,
    opening: bool,
}

#[derive(serde::Serialize, serde::Deserialize, Default)]
struct Saved {
    open: Vec<String>,
    active: usize,
    recent: Vec<String>,
}

fn saved_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-git.json")
}

impl Git {
    pub fn new(ctx: &egui::Context) -> Self {
        let s: Saved = std::fs::read_to_string(saved_path()).ok().and_then(|s| serde_json::from_str(s.trim_start_matches('\u{feff}')).ok()).unwrap_or_default();
        let repos: Vec<Repo> = s.open.into_iter().filter(|p| PathBuf::from(p).join(".git").exists()).map(|p| Repo::new(ctx, p)).collect();
        let active = s.active.min(repos.len().saturating_sub(1));
        Self { opening: repos.is_empty(), repos, active, recent: s.recent, open_path: String::new() }
    }

    fn save(&self) {
        let s = Saved { open: self.repos.iter().map(|r| r.path.clone()).collect(), active: self.active, recent: self.recent.clone() };
        let _ = std::fs::write(saved_path(), serde_json::to_string_pretty(&s).unwrap_or_default());
    }

    fn open(&mut self, ctx: &egui::Context, path: &str) -> Result<(), String> {
        let out = devsuite_server::git::run_git(path.trim(), &["rev-parse".into(), "--show-toplevel".into()], None).map_err(|e| e.to_string())?;
        if out.code != 0 {
            return Err(format!("Not a git repository: {}", path.trim()));
        }
        let top = out.stdout.trim().replace('/', "\\");
        if let Some(i) = self.repos.iter().position(|r| r.path.eq_ignore_ascii_case(&top)) {
            self.active = i;
        } else {
            self.repos.push(Repo::new(ctx, top.clone()));
            self.active = self.repos.len() - 1;
        }
        self.recent.retain(|r| !r.eq_ignore_ascii_case(&top));
        self.recent.insert(0, top);
        self.recent.truncate(15);
        self.opening = false;
        self.save();
        Ok(())
    }

    /// Opens a folder from another tool (e.g. "Open in Git").
    #[allow(dead_code)]
    pub fn open_folder(&mut self, ctx: &egui::Context, path: &str) {
        let _ = self.open(ctx, path);
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        for r in &mut self.repos {
            r.poll(&ctx);
        }
        // Repository tabs
        let mut close = None;
        let mut pick = None;
        egui::Frame::new().fill(p.panel).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                for (i, r) in self.repos.iter().enumerate() {
                    let on = i == self.active && !self.opening;
                    let b = ui.add(egui::Button::new(RichText::new(r.name()).strong()).fill(if on { p.bg } else { Color32::TRANSPARENT }).stroke(if on { Stroke::new(1.0, p.border) } else { Stroke::NONE }))
                        .on_hover_text(&r.path);
                    if b.clicked() {
                        pick = Some(i);
                    }
                    if b.middle_clicked() {
                        close = Some(i);
                    }
                    b.context_menu(|ui| {
                        if ui.button("Close").clicked() {
                            close = Some(i);
                            ui.close();
                        }
                        if ui.button("Show in Explorer").clicked() {
                            let _ = devsuite_server::onedrive::open_in_shell(std::path::Path::new(&r.path), false);
                            ui.close();
                        }
                    });
                }
                if ui.button("+").on_hover_text("Open a repository").clicked() {
                    self.opening = true;
                }
            });
        });
        if let Some(i) = pick {
            self.active = i;
            self.opening = false;
            self.save();
        }
        if let Some(i) = close {
            self.repos.remove(i);
            self.active = self.active.min(self.repos.len().saturating_sub(1));
            self.opening = self.repos.is_empty();
            self.save();
        }
        if self.opening || self.repos.is_empty() {
            self.open_ui(ui, p, &ctx);
            return;
        }
        let repo = &mut self.repos[self.active];
        repo_ui(ui, p, repo, &ctx);
    }

    fn open_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        let mut err = None;
        egui::Frame::new().inner_margin(24).show(ui, |ui| {
            ui.label(RichText::new("Open a repository").strong().size(18.0));
            ui.add_space(8.0);
            let mut go = None;
            ui.horizontal(|ui| {
                let r = ui.add(egui::TextEdit::singleline(&mut self.open_path).hint_text("D:\\path\\to\\repo").desired_width(460.0));
                if (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) | ui.button("Open").clicked() {
                    go = Some(self.open_path.clone());
                }
                if !self.repos.is_empty() && ui.button("Cancel").clicked() {
                    self.opening = false;
                }
            });
            if !self.recent.is_empty() {
                ui.add_space(12.0);
                ui.label(RichText::new("Recent").color(p.fg2));
                for r in self.recent.clone() {
                    if ui.link(&r).clicked() {
                        go = Some(r);
                    }
                }
            }
            if let Some(path) = go {
                if let Err(e) = self.open(ctx, &path) {
                    err = Some(e);
                }
            }
        });
        if let Some(e) = err {
            ui.label(RichText::new(e).color(red()));
        }
    }
}

fn repo_ui(ui: &mut egui::Ui, p: &Palette, repo: &mut Repo, ctx: &egui::Context) {
    let busy = repo.op_req.is_some();
    // Toolbar
    egui::Frame::new().fill(p.bg).inner_margin(egui::Margin::symmetric(12, 8)).show(ui, |ui| {
        ui.horizontal(|ui| {
            let st = repo.snap.as_ref().map(|s| s["status"].clone()).unwrap_or(Value::Null);
            ui.label(RichText::new(format!("⑂ {}", st["head"].as_str().unwrap_or("…"))).strong().size(15.0));
            let (ahead, behind) = (st["ahead"].as_u64().unwrap_or(0), st["behind"].as_u64().unwrap_or(0));
            if ahead + behind > 0 {
                ui.label(RichText::new(format!("↑{ahead} ↓{behind}")).color(p.fg2));
            }
            ui.add_space(12.0);
            for (label, args) in [("Fetch", &["fetch", "--all", "--prune"][..]), ("Pull", &["pull", "--ff-only"][..]), ("Push", &["push"][..])] {
                if ui.add_enabled(!busy, egui::Button::new(label)).clicked() {
                    repo.git(ctx, label, args);
                }
            }
            if ui.add_enabled(repo.snap_req.is_none(), egui::Button::new("↻")).on_hover_text("Refresh (F5)").clicked() || ui.input(|i| i.key_pressed(egui::Key::F5)) {
                repo.refresh(ctx);
            }
            if busy {
                ui.spinner();
                ui.label(RichText::new(repo.op_req.as_ref().map(|(l, _)| format!("{l}…")).unwrap_or_default()).color(p.fg2));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add(egui::TextEdit::singleline(&mut repo.filter).hint_text("🔍  Filter commits…").desired_width(220.0));
            });
        });
        if let Some((m, e)) = &repo.output {
            ui.label(RichText::new(m).size(12.0).color(if *e { red() } else { p.fg2 }));
        }
    });
    let Some(snap) = repo.snap.clone() else {
        ui.centered_and_justified(|ui| ui.spinner());
        return;
    };

    // Branches
    egui::Panel::left("git-refs").resizable(true).default_size(220.0).frame(egui::Frame::new().fill(p.panel).inner_margin(8)).show(ui, |ui| {
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| refs_ui(ui, p, repo, &snap, ctx));
    });
    // Details
    egui::Panel::right("git-detail").resizable(true).default_size(560.0).frame(egui::Frame::new().fill(p.bg).inner_margin(10)).show(ui, |ui| {
        if repo.selected.as_deref() == Some("WIP") {
            wip_ui(ui, p, repo, &snap, ctx);
        } else {
            detail_ui(ui, p, repo, ctx);
        }
    });
    // Graph
    egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg)).show(ui, |ui| graph_ui(ui, p, repo, &snap, ctx));
}

fn refs_ui(ui: &mut egui::Ui, p: &Palette, repo: &mut Repo, snap: &Value, ctx: &egui::Context) {
    let refs = &snap["refs"];
    let mut action: Option<(String, Vec<String>)> = None;
    let mut jump: Option<String> = None;
    egui::CollapsingHeader::new(RichText::new("Branches").strong()).default_open(true).show(ui, |ui| {
        for b in refs["locals"].as_array().cloned().unwrap_or_default() {
            let name = b["name"].as_str().unwrap_or("").to_string();
            let head = b["head"].as_bool().unwrap_or(false);
            let track = b["track"].as_str().unwrap_or("");
            let text = RichText::new(format!("{}{name} {track}", if head { "● " } else { "   " }));
            let r = ui.selectable_label(false, if head { text.strong().color(p.accent) } else { text });
            if r.clicked() {
                jump = b["sha"].as_str().map(str::to_string);
            }
            if r.double_clicked() && !head {
                action = Some(("Checkout".into(), vec!["checkout".into(), name.clone()]));
            }
            r.context_menu(|ui| {
                if !head && ui.button(format!("Checkout {name}")).clicked() {
                    action = Some(("Checkout".into(), vec!["checkout".into(), name.clone()]));
                    ui.close();
                }
                if !head && ui.button(format!("Merge {name} into current")).clicked() {
                    action = Some(("Merge".into(), vec!["merge".into(), "--no-edit".into(), name.clone()]));
                    ui.close();
                }
                if !head && ui.button(format!("Delete {name}")).clicked() {
                    action = Some(("Delete branch".into(), vec!["branch".into(), "-d".into(), name.clone()]));
                    ui.close();
                }
                if ui.button("Copy name").clicked() {
                    ui.ctx().copy_text(name.clone());
                    ui.close();
                }
            });
        }
    });
    egui::CollapsingHeader::new(RichText::new("Remotes").strong()).default_open(false).show(ui, |ui| {
        for b in refs["remotes"].as_array().cloned().unwrap_or_default() {
            let name = b["name"].as_str().unwrap_or("").to_string();
            let r = ui.selectable_label(false, &name);
            if r.clicked() {
                jump = b["sha"].as_str().map(str::to_string);
            }
            r.context_menu(|ui| {
                if let Some(local) = name.split_once('/').map(|x| x.1.to_string()) {
                    if ui.button(format!("Checkout as {local}")).clicked() {
                        action = Some(("Checkout".into(), vec!["checkout".into(), "--track".into(), name.clone()]));
                        ui.close();
                    }
                }
            });
        }
    });
    egui::CollapsingHeader::new(RichText::new("Tags").strong()).default_open(false).show(ui, |ui| {
        for b in refs["tags"].as_array().cloned().unwrap_or_default() {
            if ui.selectable_label(false, b["name"].as_str().unwrap_or("")).clicked() {
                jump = b["sha"].as_str().map(str::to_string);
            }
        }
    });
    egui::CollapsingHeader::new(RichText::new("Stashes").strong()).default_open(false).show(ui, |ui| {
        for s in refs["stashes"].as_array().cloned().unwrap_or_default() {
            let reference = s["ref"].as_str().unwrap_or("").to_string();
            let r = ui.selectable_label(false, format!("{reference} {}", s["msg"].as_str().unwrap_or("")));
            if r.clicked() {
                jump = s["sha"].as_str().map(str::to_string);
            }
            r.context_menu(|ui| {
                if ui.button("Apply").clicked() {
                    action = Some(("Stash apply".into(), vec!["stash".into(), "apply".into(), reference.clone()]));
                    ui.close();
                }
                if ui.button("Pop").clicked() {
                    action = Some(("Stash pop".into(), vec!["stash".into(), "pop".into(), reference.clone()]));
                    ui.close();
                }
                if ui.button("Drop").clicked() {
                    action = Some(("Stash drop".into(), vec!["stash".into(), "drop".into(), reference.clone()]));
                    ui.close();
                }
            });
        }
    });
    let _ = p;
    if let Some(sha) = jump {
        repo.select(ctx, &sha);
    }
    if let Some((label, args)) = action {
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        repo.git(ctx, &label, &a);
    }
}

fn graph_ui(ui: &mut egui::Ui, p: &Palette, repo: &mut Repo, snap: &Value, ctx: &egui::Context) {
    let rows = snap["rows"].as_array().cloned().unwrap_or_default();
    let f = repo.filter.to_lowercase();
    let idx: Vec<usize> = (0..rows.len())
        .filter(|&i| {
            f.is_empty() || {
                let r = &rows[i];
                r["subject"].as_str().unwrap_or("").to_lowercase().contains(&f) || r["author"].as_str().unwrap_or("").to_lowercase().contains(&f) || r["sha"].as_str().unwrap_or("").starts_with(&f)
            }
        })
        .collect();
    let lanes = snap["lanes"].as_u64().unwrap_or(1).max(1) as f32;
    let graph_w = if f.is_empty() { (lanes * LANE_W + 10.0).min(220.0) } else { 0.0 };
    let by_sha = &snap["refs"]["bySha"];
    let mut click = None;
    let mut action: Option<(String, Vec<String>)> = None;
    egui::ScrollArea::vertical().auto_shrink(false).show_rows(ui, ROW_H, idx.len(), |ui, range| {
        for i in range {
            let r = &rows[idx[i]];
            let sha = r["sha"].as_str().unwrap_or("");
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW_H), egui::Sense::click());
            let painter = ui.painter_at(rect);
            let sel = repo.selected.as_deref() == Some(sha);
            if sel {
                painter.rect_filled(rect, 0.0, p.sel);
            } else if resp.hovered() {
                painter.rect_filled(rect, 0.0, p.bg2);
            }
            // Graph
            if graph_w > 0.0 {
                let x = |lane: u16| rect.left() + 8.0 + lane as f32 * LANE_W;
                let (top, mid, bot) = (rect.top(), rect.center().y, rect.bottom());
                if let Some(segs) = r["g"]["segs"].as_array() {
                    for s in segs {
                        let v: Vec<u16> = s.as_array().map(|a| a.iter().map(|n| n.as_u64().unwrap_or(0) as u16).collect()).unwrap_or_default();
                        if v.len() < 4 {
                            continue;
                        }
                        let (a, b) = match v[2] {
                            0 => (Pos2::new(x(v[0]), top), Pos2::new(x(v[1]), bot)),
                            1 => (Pos2::new(x(v[0]), top), Pos2::new(x(v[1]), mid)),
                            _ => (Pos2::new(x(v[0]), mid), Pos2::new(x(v[1]), bot)),
                        };
                        painter.line_segment([a, b], Stroke::new(1.6, lane_color(v[3])));
                    }
                }
                let lane = r["g"]["idx"].as_u64().unwrap_or(0) as u16;
                let c = Pos2::new(x(lane), mid);
                if r["wip"].as_bool().unwrap_or(false) {
                    painter.circle(c, 4.5, p.bg, Stroke::new(1.6, p.fg3));
                } else {
                    painter.circle(c, 4.5, lane_color(lane), Stroke::new(1.5, p.bg));
                }
            }
            // Text
            let mut tx = rect.left() + graph_w + 6.0;
            let mid_y = rect.center().y;
            if let Some(tags) = by_sha.get(sha).and_then(Value::as_array) {
                for t in tags {
                    let name = t["name"].as_str().unwrap_or("");
                    let kind = t["type"].as_str().unwrap_or("");
                    let (bg, fg) = match kind {
                        "head" => (p.accent, Color32::WHITE),
                        "local" => (lane_color(1).gamma_multiply(0.25), p.fg),
                        "remote" => (p.bg3, p.fg2),
                        "tag" => (lane_color(2).gamma_multiply(0.3), p.fg),
                        _ => (p.bg3, p.fg2),
                    };
                    let galley = painter.layout_no_wrap(name.to_string(), egui::FontId::proportional(11.5), fg);
                    let w = galley.size().x + 12.0;
                    let br = egui::Rect::from_min_size(Pos2::new(tx, mid_y - 9.0), egui::vec2(w, 18.0));
                    painter.rect_filled(br, 9.0, bg);
                    painter.galley(Pos2::new(tx + 6.0, mid_y - galley.size().y / 2.0), galley, fg);
                    tx += w + 4.0;
                }
            }
            let right = rect.right() - 8.0;
            let date = fmt_date(r["time"].as_i64().unwrap_or(0));
            painter.text(Pos2::new(right, mid_y), egui::Align2::RIGHT_CENTER, &date, egui::FontId::proportional(12.0), p.fg3);
            let author = r["author"].as_str().unwrap_or("");
            painter.text(Pos2::new(right - 120.0, mid_y), egui::Align2::RIGHT_CENTER, author, egui::FontId::proportional(12.0), p.fg2);
            let subject_max = (right - 270.0 - tx).max(40.0);
            let subj = r["subject"].as_str().unwrap_or("");
            let color = if r["wip"].as_bool().unwrap_or(false) { p.accent } else { p.fg };
            let mut job = egui::text::LayoutJob::simple_singleline(subj.to_string(), egui::FontId::proportional(13.0), color);
            job.wrap = egui::text::TextWrapping::truncate_at_width(subject_max);
            let g = painter.layout_job(job);
            painter.galley(Pos2::new(tx, mid_y - g.size().y / 2.0), g, color);
            if resp.clicked() {
                click = Some(sha.to_string());
            }
            if sha != "WIP" {
                let sha_s = sha.to_string();
                resp.context_menu(|ui| {
                    if ui.button("Checkout this commit").clicked() {
                        action = Some(("Checkout".into(), vec!["checkout".into(), sha_s.clone()]));
                        ui.close();
                    }
                    if ui.button("Cherry-pick").clicked() {
                        action = Some(("Cherry-pick".into(), vec!["cherry-pick".into(), sha_s.clone()]));
                        ui.close();
                    }
                    if ui.button("Revert").clicked() {
                        action = Some(("Revert".into(), vec!["revert".into(), "--no-edit".into(), sha_s.clone()]));
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Copy SHA").clicked() {
                        ui.ctx().copy_text(sha_s.clone());
                        ui.close();
                    }
                });
            }
        }
    });
    if let Some(s) = click {
        repo.select(ctx, &s);
    }
    if let Some((label, args)) = action {
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        repo.git(ctx, &label, &a);
    }
}

fn detail_ui(ui: &mut egui::Ui, p: &Palette, repo: &mut Repo, ctx: &egui::Context) {
    let Some(d) = repo.detail.clone() else {
        if repo.detail_req.is_some() {
            ui.spinner();
        }
        return;
    };
    let sha = d["sha"].as_str().unwrap_or("").to_string();
    ui.label(RichText::new(d["subject"].as_str().unwrap_or("")).strong().size(15.0));
    let body = d["body"].as_str().unwrap_or("");
    if !body.is_empty() {
        ui.label(RichText::new(body).color(p.fg2));
    }
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("{} <{}>", d["author"].as_str().unwrap_or(""), d["email"].as_str().unwrap_or(""))).size(12.0).color(p.fg2));
        ui.label(RichText::new(fmt_date(d["time"].as_i64().unwrap_or(0))).size(12.0).color(p.fg3));
        if ui.small_button(&sha[..sha.len().min(10)]).on_hover_text("Copy SHA").clicked() {
            ui.ctx().copy_text(sha.clone());
        }
    });
    ui.separator();
    let base = d["base"].as_str().map(str::to_string);
    let files = d["files"].as_array().cloned().unwrap_or_default();
    let mut pick = None;
    egui::ScrollArea::vertical().id_salt("commit-files").max_height(160.0).auto_shrink([false, true]).show(ui, |ui| {
        for f in &files {
            let path = f["path"].as_str().unwrap_or("").to_string();
            let sel = matches!(&repo.diff_sel, Some(DiffSel::Commit { path: p2, .. }) if *p2 == path);
            ui.horizontal(|ui| {
                status_badge(ui, f["st"].as_str().unwrap_or("M"));
                if ui.selectable_label(sel, &path).clicked() {
                    pick = Some(path.clone());
                }
            });
        }
    });
    if pick.is_none() && repo.diff_sel.is_none() {
        pick = files.first().and_then(|f| f["path"].as_str()).map(str::to_string);
    }
    if let Some(path) = pick {
        repo.show_diff(ctx, DiffSel::Commit { sha: sha.clone(), base, path });
    }
    ui.separator();
    diff_ui(ui, p, repo);
}

fn wip_ui(ui: &mut egui::Ui, p: &Palette, repo: &mut Repo, snap: &Value, ctx: &egui::Context) {
    let st = &snap["status"];
    let unstaged = st["unstaged"].as_array().cloned().unwrap_or_default();
    let staged = st["staged"].as_array().cloned().unwrap_or_default();
    let mut sel: Option<DiffSel> = None;
    let mut action: Option<(String, Vec<String>)> = None;
    let busy = repo.op_req.is_some();
    let mut auto: Option<DiffSel> = None;
    if repo.diff_sel.is_none() && repo.diff_req.is_none() {
        if let Some(f) = unstaged.first() {
            auto = Some(DiffSel::Unstaged { path: f["path"].as_str().unwrap_or("").into(), untracked: f["untracked"].as_bool().unwrap_or(false) });
        } else if let Some(f) = staged.first() {
            auto = Some(DiffSel::Staged { path: f["path"].as_str().unwrap_or("").into() });
        }
    }
    let mut list = |ui: &mut egui::Ui, title: &str, items: &[Value], staged_list: bool, repo: &Repo| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{title} ({})", items.len())).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !items.is_empty() {
                    if staged_list {
                        if ui.add_enabled(!busy, egui::Button::new("Unstage all").small()).clicked() {
                            action = Some(("Unstage".into(), vec!["reset".into(), "-q".into()]));
                        }
                    } else if ui.add_enabled(!busy, egui::Button::new("Stage all").small()).clicked() {
                        action = Some(("Stage".into(), vec!["add".into(), "-A".into()]));
                    }
                }
            });
        });
        egui::ScrollArea::vertical().id_salt(title).max_height(140.0).auto_shrink([false, true]).show(ui, |ui| {
            for f in items {
                let path = f["path"].as_str().unwrap_or("").to_string();
                let untracked = f["untracked"].as_bool().unwrap_or(false);
                let me = if staged_list { DiffSel::Staged { path: path.clone() } } else { DiffSel::Unstaged { path: path.clone(), untracked } };
                ui.horizontal(|ui| {
                    status_badge(ui, if untracked { "?" } else { f["st"].as_str().unwrap_or("M") });
                    let r = ui.selectable_label(repo.diff_sel.as_ref() == Some(&me), &path);
                    if r.clicked() {
                        sel = Some(me.clone());
                    }
                    if r.double_clicked() {
                        action = Some(if staged_list {
                            ("Unstage".into(), vec!["restore".into(), "--staged".into(), "--".into(), path.clone()])
                        } else {
                            ("Stage".into(), vec!["add".into(), "--".into(), path.clone()])
                        });
                    }
                    r.context_menu(|ui| {
                        if staged_list {
                            if ui.button("Unstage").clicked() {
                                action = Some(("Unstage".into(), vec!["restore".into(), "--staged".into(), "--".into(), path.clone()]));
                                ui.close();
                            }
                        } else {
                            if ui.button("Stage").clicked() {
                                action = Some(("Stage".into(), vec!["add".into(), "--".into(), path.clone()]));
                                ui.close();
                            }
                            if !untracked && ui.button("Discard changes").clicked() {
                                action = Some(("Discard".into(), vec!["restore".into(), "--".into(), path.clone()]));
                                ui.close();
                            }
                        }
                    });
                });
            }
        });
    };
    list(ui, "Unstaged", &unstaged, false, repo);
    ui.separator();
    list(ui, "Staged", &staged, true, repo);
    ui.separator();
    ui.add(egui::TextEdit::multiline(&mut repo.message).hint_text("Commit message").desired_rows(3).desired_width(f32::INFINITY));
    ui.horizontal(|ui| {
        let can = !busy && !staged.is_empty() && !repo.message.trim().is_empty();
        if ui.add_enabled(can, egui::Button::new(RichText::new(format!("Commit {} file(s)", staged.len())).color(Color32::WHITE)).fill(p.accent)).clicked() {
            action = Some(("Commit".into(), vec!["commit".into(), "-m".into(), repo.message.trim().to_string()]));
        }
        if ui.add_enabled(!busy && !unstaged.is_empty(), egui::Button::new("Stash")).clicked() {
            action = Some(("Stash".into(), vec!["stash".into(), "push".into(), "-u".into()]));
        }
    });
    ui.label(RichText::new("Double-click a file to stage or unstage it.").size(11.5).color(p.fg3));
    if let Some((label, args)) = action {
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        repo.git(ctx, &label, &a);
    }
    if let Some(s) = sel.or(auto) {
        repo.show_diff(ctx, s);
    }
    ui.separator();
    diff_ui(ui, p, repo);
}

fn diff_ui(ui: &mut egui::Ui, p: &Palette, repo: &Repo) {
    if repo.diff_req.is_some() {
        ui.spinner();
        return;
    }
    let Some(d) = &repo.diff else { return };
    if d["binary"].as_bool().unwrap_or(false) {
        ui.label(RichText::new("Binary file").color(p.fg2));
        return;
    }
    let (add_bg, del_bg) = if p.dark {
        (Color32::from_rgba_unmultiplied(46, 160, 67, 45), Color32::from_rgba_unmultiplied(248, 81, 73, 45))
    } else {
        (Color32::from_rgb(0xe6, 0xff, 0xec), Color32::from_rgb(0xff, 0xeb, 0xe9))
    };
    let font = egui::FontId::monospace(12.5);
    egui::ScrollArea::both().id_salt("diff").auto_shrink(false).show(ui, |ui| {
        let hunks = d["hunks"].as_array().cloned().unwrap_or_default();
        if hunks.is_empty() {
            ui.label(RichText::new("No changes").color(p.fg3));
        }
        for h in hunks {
            ui.label(RichText::new(h["head"].as_str().unwrap_or("")).monospace().size(12.0).color(p.accent));
            let (mut o, mut n) = (h["old"].as_u64().unwrap_or(0), h["new"].as_u64().unwrap_or(0));
            for l in h["lines"].as_array().cloned().unwrap_or_default() {
                let l = l.as_str().unwrap_or("");
                let (kind, text) = l.split_at(l.chars().next().map_or(0, char::len_utf8));
                let (bg, on, nn) = match kind {
                    "+" => {
                        n += 1;
                        (add_bg, String::new(), (n - 1).to_string())
                    }
                    "-" => {
                        o += 1;
                        (del_bg, (o - 1).to_string(), String::new())
                    }
                    _ => {
                        o += 1;
                        n += 1;
                        (Color32::TRANSPARENT, (o - 1).to_string(), (n - 1).to_string())
                    }
                };
                let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width().max(900.0), 18.0), egui::Sense::hover());
                let painter = ui.painter();
                painter.rect_filled(rect, 0.0, bg);
                let y = rect.center().y;
                painter.text(Pos2::new(rect.left() + 34.0, y), egui::Align2::RIGHT_CENTER, on, font.clone(), p.fg3);
                painter.text(Pos2::new(rect.left() + 72.0, y), egui::Align2::RIGHT_CENTER, nn, font.clone(), p.fg3);
                painter.text(Pos2::new(rect.left() + 80.0, y), egui::Align2::LEFT_CENTER, format!("{kind} {}", text.replace('\t', "    ")), font.clone(), p.fg);
            }
            ui.add_space(6.0);
        }
    });
}

fn status_badge(ui: &mut egui::Ui, st: &str) {
    let (c, t) = match st {
        "A" | "?" => (Color32::from_rgb(0x2e, 0xa0, 0x43), if st == "?" { "U" } else { "A" }),
        "D" => (red(), "D"),
        "R" | "C" => (Color32::from_rgb(0x8957e5u32 as u8, 0x57, 0xe5), st),
        _ => (Color32::from_rgb(0xd2, 0x99, 0x22), "M"),
    };
    let _ = green();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 4.0, c);
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, t, egui::FontId::proportional(11.0), Color32::WHITE);
}

fn fmt_date(secs: i64) -> String {
    use chrono::{Local, TimeZone};
    if secs == 0 {
        return String::new();
    }
    Local.timestamp_opt(secs, 0).single().map(|t| t.format("%d/%m/%Y %H:%M").to_string()).unwrap_or_default()
}

