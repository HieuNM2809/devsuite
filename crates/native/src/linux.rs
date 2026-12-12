//! Linux, native: SSH hosts, a live overview (CPU, memory, disks, processes, services, Docker,
//! ports), running a command, and service start/stop/restart. Uses the in-process backend.

use crate::backend::{self, Pending};
use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText};
use egui_extras::{Column, TableBuilder};
use serde_json::{json, Value};
use std::collections::HashMap;

const AMBER: Color32 = Color32::from_rgb(0xd2, 0x99, 0x22);
/// Samples kept for the sparklines: 10 minutes at the 5 s refresh.
const HIST_MAX: usize = 120;
/// The full process list, read-only; `=` drops the header, `-ww` keeps long command lines whole.
const PS_CMD: &str = "LC_ALL=C ps -e -ww -o pid=,user=,pcpu=,pmem=,rss=,etime=,args=";
/// Log files offered under the path field.
const LOG_FILES: [&str; 10] = [
    "/var/log/syslog",
    "/var/log/messages",
    "/var/log/auth.log",
    "/var/log/secure",
    "/var/log/kern.log",
    "/var/log/dpkg.log",
    "/var/log/nginx/error.log",
    "/var/log/nginx/access.log",
    "/var/log/apache2/error.log",
    "/var/log/mysql/error.log",
];

/// Column the process table is sorted by.
#[derive(Clone, Copy, PartialEq, Debug)]
enum PSort {
    Pid,
    User,
    Cpu,
    Mem,
    Rss,
    Cmd,
}

/// One line of `ps`.
#[derive(Clone, Debug, PartialEq)]
struct Proc {
    pid: u32,
    user: String,
    cpu: f32,
    mem: f32,
    /// Bytes.
    rss: u64,
    /// Elapsed since start, as ps prints it ("1-02:03:04").
    time: String,
    cmd: String,
}

#[derive(Clone, Copy, PartialEq)]
enum SvcState {
    All,
    Active,
    Failed,
    Inactive,
}

/// Where the Logs tab reads from; also the index into `log_targets`.
#[derive(Clone, Copy, PartialEq, Debug)]
enum LogKind {
    File,
    Journal,
    Docker,
}

/// Last known connection state of a server, for the dot in the list.
#[derive(Clone, Copy, PartialEq)]
enum Conn {
    Busy,
    Up,
    Down,
}

/// A state-changing command waiting for the user's OK.
struct Confirm {
    title: String,
    /// What it acts on (process command line, container image), shown under the title.
    detail: String,
    ok: &'static str,
    cmd: String,
    sudo: bool,
    /// A stronger variant behind a checkbox (kill -9): label, command, chosen.
    alt: Option<(&'static str, String, bool)>,
}

#[derive(Default, Clone)]
struct Form {
    id: String,
    name: String,
    host: String,
    port: String,
    user: String,
    key: bool,
    key_path: String,
    secret: String,
    group: String,
    has_secret: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Overview,
    Processes,
    Services,
    Network,
    Logs,
    Command,
}

pub struct Linux {
    hosts: Vec<Value>,
    hosts_req: Option<Pending>,
    selected: Option<String>,
    overview: Option<Value>,
    overview_req: Option<Pending>,
    overview_at: Option<std::time::Instant>,
    auto: bool,
    tab: Tab,
    error: Option<String>,
    form: Option<Form>,
    save_req: Option<Pending>,
    cmd: String,
    sudo: bool,
    cmd_out: Option<Value>,
    cmd_req: Option<Pending>,
    filter: String,
    note: Option<String>,
    search: String,
    conn: HashMap<String, Conn>,
    /// The server the pending overview is for.
    overview_host: Option<String>,
    /// CPU and memory % per server, oldest first.
    hist: HashMap<String, Vec<[f32; 2]>>,
    procs: Vec<Proc>,
    procs_req: Option<Pending>,
    procs_at: Option<std::time::Instant>,
    procs_err: Option<String>,
    psort: PSort,
    pdesc: bool,
    pfilter: String,
    svc_state: SvcState,
    log_kind: LogKind,
    log_targets: [String; 3],
    log_lines: u32,
    log_sudo: bool,
    log_follow: bool,
    log_filter: String,
    log_text: String,
    /// stderr of a successful read (journalctl's permission hint).
    log_hint: String,
    log_err: Option<String>,
    log_req: Option<Pending>,
    log_at: Option<std::time::Instant>,
    confirm: Option<Confirm>,
    /// A confirmed action running: its command and the request.
    act_req: Option<(String, Pending)>,
}

impl Linux {
    pub fn new(ctx: &egui::Context) -> Self {
        Self {
            hosts: vec![],
            hosts_req: Some(backend::get(ctx, "/linux/hosts")),
            selected: None,
            overview: None,
            overview_req: None,
            overview_at: None,
            auto: true,
            tab: Tab::Overview,
            error: None,
            form: None,
            save_req: None,
            cmd: String::new(),
            sudo: false,
            cmd_out: None,
            cmd_req: None,
            filter: String::new(),
            note: None,
            search: String::new(),
            conn: HashMap::new(),
            overview_host: None,
            hist: HashMap::new(),
            procs: vec![],
            procs_req: None,
            procs_at: None,
            procs_err: None,
            psort: PSort::Cpu,
            pdesc: true,
            pfilter: String::new(),
            svc_state: SvcState::All,
            log_kind: LogKind::File,
            log_targets: Default::default(),
            log_lines: 500,
            log_sudo: false,
            log_follow: false,
            log_filter: String::new(),
            log_text: String::new(),
            log_hint: String::new(),
            log_err: None,
            log_req: None,
            log_at: None,
            confirm: None,
            act_req: None,
        }
    }

    /// Forgets what was read from the previous server (pending reads are dropped with it).
    fn reset_host_state(&mut self) {
        self.procs.clear();
        self.procs_req = None;
        self.procs_at = None;
        self.procs_err = None;
        self.log_text.clear();
        self.log_hint.clear();
        self.log_err = None;
        self.log_req = None;
        self.log_at = None;
        self.log_follow = false;
    }

    fn load_procs(&mut self, ctx: &egui::Context) {
        if let Some(id) = &self.selected {
            self.procs_req = Some(backend::post(ctx, "/linux/exec", json!({ "id": id, "cmd": PS_CMD, "timeout": 20 })));
            self.procs_at = Some(std::time::Instant::now());
        }
    }

    fn load_log(&mut self, ctx: &egui::Context) {
        let Some(id) = &self.selected else { return };
        let Some(cmd) = log_cmd(self.log_kind, &self.log_targets[self.log_kind as usize], self.log_lines) else { return };
        self.log_req = Some(backend::post(ctx, "/linux/exec", json!({ "id": id, "cmd": cmd, "sudo": self.log_sudo, "timeout": 30 })));
        self.log_at = Some(std::time::Instant::now());
    }

    /// Shows a log in the Logs tab (from a service or container row).
    fn open_log(&mut self, ctx: &egui::Context, kind: LogKind, target: String) {
        self.tab = Tab::Logs;
        self.log_kind = kind;
        self.log_targets[kind as usize] = target;
        self.log_text.clear();
        self.log_hint.clear();
        self.log_err = None;
        self.load_log(ctx);
    }

    /// Runs a confirmed state-changing command in the background; the result comes as a toast.
    fn act(&mut self, ctx: &egui::Context, cmd: String, sudo: bool) {
        if let Some(id) = &self.selected {
            self.act_req = Some((cmd.clone(), backend::post(ctx, "/linux/exec", json!({ "id": id, "cmd": cmd, "sudo": sudo }))));
        }
    }

    fn host(&self) -> Option<&Value> {
        let id = self.selected.as_deref()?;
        self.hosts.iter().find(|h| h["id"] == id)
    }

    fn load_overview(&mut self, ctx: &egui::Context) {
        if let Some(id) = &self.selected {
            self.overview_req = Some(backend::post(ctx, "/linux/overview", json!({ "id": id })));
            self.overview_at = Some(std::time::Instant::now());
            self.overview_host = Some(id.clone());
            // A connected server keeps its green dot while it refreshes.
            let c = self.conn.entry(id.clone()).or_insert(Conn::Busy);
            if *c == Conn::Down {
                *c = Conn::Busy;
            }
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(r) = self.hosts_req.as_ref().and_then(Pending::poll) {
            self.hosts_req = None;
            match r {
                Ok(v) => {
                    self.hosts = v["hosts"].as_array().cloned().unwrap_or_default();
                    if self.selected.is_none() {
                        if let Some(id) = self.hosts.first().and_then(|h| h["id"].as_str()) {
                            self.selected = Some(id.to_string());
                            self.load_overview(ctx);
                        }
                    }
                }
                Err(e) => self.error = Some(e),
            }
        }
        if let Some(r) = self.overview_req.as_ref().and_then(Pending::poll) {
            self.overview_req = None;
            let host = self.overview_host.take().unwrap_or_default();
            match r {
                Ok(v) => {
                    self.conn.insert(host.clone(), Conn::Up);
                    push_sample(self.hist.entry(host).or_default(), &v);
                    self.overview = Some(v);
                    self.error = None;
                }
                Err(e) => {
                    self.conn.insert(host, Conn::Down);
                    self.error = Some(e);
                }
            }
        }
        if let Some(r) = self.procs_req.as_ref().and_then(Pending::poll) {
            self.procs_req = None;
            match r {
                Ok(v) => {
                    let list = parse_ps(v["stdout"].as_str().unwrap_or(""));
                    if list.is_empty() {
                        self.procs_err = Some(exec_error(&v));
                    } else {
                        self.procs = list;
                        self.procs_err = None;
                    }
                }
                Err(e) => self.procs_err = Some(e),
            }
        }
        if let Some(r) = self.log_req.as_ref().and_then(Pending::poll) {
            self.log_req = None;
            match r {
                Ok(v) if v["code"].as_i64().unwrap_or(0) == 0 => {
                    self.log_text = v["stdout"].as_str().unwrap_or("").to_string();
                    self.log_hint = v["stderr"].as_str().unwrap_or("").trim().to_string();
                    self.log_err = None;
                }
                // A missing file or a denied read: stop following so it is not retried every 3 s.
                Ok(v) => {
                    self.log_err = Some(exec_error(&v));
                    self.log_follow = false;
                }
                Err(e) => {
                    self.log_err = Some(e);
                    self.log_follow = false;
                }
            }
        }
        if let Some((what, r)) = self.act_req.as_ref().and_then(|(w, q)| q.poll().map(|r| (w.clone(), r))) {
            self.act_req = None;
            match r {
                Ok(v) if v["code"].as_i64().unwrap_or(-1) == 0 => crate::kit::toast(ctx, crate::kit::Kind::Ok, crate::i18n::tf(format!("Xong: {what}"))),
                Ok(v) => crate::kit::toast(ctx, crate::kit::Kind::Error, format!("{what}: {}", exec_error(&v))),
                Err(e) => crate::kit::toast(ctx, crate::kit::Kind::Error, format!("{what}: {}", crate::i18n::tf(e))),
            }
            // Show the new state of services and processes.
            self.load_overview(ctx);
            if self.procs_at.is_some() {
                self.load_procs(ctx);
            }
        }
        if let Some(r) = self.save_req.as_ref().and_then(Pending::poll) {
            self.save_req = None;
            match r {
                Ok(v) => {
                    self.form = None;
                    if let Some(id) = v["host"]["id"].as_str() {
                        self.selected = Some(id.to_string());
                    }
                    self.hosts_req = Some(backend::get(ctx, "/linux/hosts"));
                    self.load_overview(ctx);
                }
                Err(e) => self.error = Some(e),
            }
        }
        if let Some(r) = self.cmd_req.as_ref().and_then(Pending::poll) {
            self.cmd_req = None;
            match r {
                Ok(v) => self.cmd_out = Some(v),
                Err(e) => self.cmd_out = Some(json!({ "code": -1, "stdout": "", "stderr": crate::i18n::tf(e) })),
            }
        }
        // Auto refresh every 5 s while the overview is shown.
        if self.auto && self.error.is_none() && self.form.is_none() && self.overview_req.is_none() && self.selected.is_some() {
            let due = self.overview_at.map_or(true, |t| t.elapsed().as_secs() >= 5);
            if due {
                self.load_overview(ctx);
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(500));
            }
        }
        // The process list loads when its tab opens and then follows the auto refresh; a followed
        // log re-reads every 3 s. Both only while their tab is shown, and both are read-only.
        if self.form.is_none() && self.selected.is_some() {
            let due = |at: Option<std::time::Instant>, secs: u64| at.map_or(true, |t| t.elapsed().as_secs() >= secs);
            if self.tab == Tab::Processes && self.procs_req.is_none() && self.procs_err.is_none() && (self.procs_at.is_none() || (self.auto && due(self.procs_at, 5))) {
                self.load_procs(ctx);
            }
            if self.tab == Tab::Logs && self.log_follow && self.log_req.is_none() {
                if due(self.log_at, 3) {
                    self.load_log(ctx);
                } else {
                    ctx.request_repaint_after(std::time::Duration::from_millis(500));
                }
            }
        }
    }

    fn run(&mut self, ctx: &egui::Context, cmd: String, sudo: bool) {
        if let Some(id) = &self.selected {
            self.tab = Tab::Command;
            self.cmd = cmd.clone();
            self.cmd_out = None;
            self.cmd_req = Some(backend::post(ctx, "/linux/exec", json!({ "id": id, "cmd": cmd, "sudo": sudo })));
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette, actions: &mut Vec<crate::Action>) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);

        // Host list
        egui::Panel::left("linux-hosts").resizable(true).default_size(230.0).frame(egui::Frame::new().fill(p.panel).inner_margin(10)).show(ui, |ui| {
            let (_, add) = crate::kit::section(ui, p, "linux-servers", "Servers", self.hosts.len(), true, Some(crate::i18n::t("Thêm server")));
            if add {
                self.form = Some(Form { port: "22".into(), ..Default::default() });
            }
            ui.add_space(6.0);
            if self.hosts.is_empty() && self.hosts_req.is_none() {
                ui.label(RichText::new(crate::i18n::t("Chưa có server nào. Bấm + để thêm server SSH.")).color(p.fg2));
            }
            if self.hosts.len() > 1 || !self.search.is_empty() {
                ui.add(egui::TextEdit::singleline(&mut self.search).hint_text(crate::i18n::t("Tìm…")).desired_width(f32::INFINITY));
                ui.add_space(4.0);
            }
            let q = self.search.trim().to_lowercase();
            let mut pick = None;
            let mut last_group = String::new();
            for h in &self.hosts {
                if !host_matches(h, &q) {
                    continue;
                }
                let group = h["group"].as_str().unwrap_or("").to_string();
                if group != last_group && !group.is_empty() {
                    ui.add_space(4.0);
                    // Same spaced capitals as the SERVERS header above.
                    let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 22.0), egui::Sense::hover());
                    let spaced: String = group.to_uppercase().chars().flat_map(|c| [c, '\u{200A}']).collect();
                    ui.painter().text(egui::pos2(r.left() + 8.0, r.center().y), egui::Align2::LEFT_CENTER, spaced, egui::FontId::new(11.0, crate::theme::semibold()), p.fg2);
                    last_group = group;
                }
                let id = h["id"].as_str().unwrap_or("");
                let on = self.selected.as_deref() == Some(id);
                // Server row: icon, name, user@host underneath.
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 40.0), egui::Sense::click());
                let row_bg = if on { p.sel } else if resp.hovered() { p.bg3 } else { p.panel };
                if on || resp.hovered() {
                    ui.painter().rect_filled(rect, 6.0, row_bg);
                }
                // On the selection fill the accent icon and grey address lose contrast: use fg / fg2.
                crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(rect.left() + 16.0, rect.center().y), egui::vec2(18.0, 18.0)), "server", 18.0, if on { p.fg } else { p.fg2 });
                ui.painter().text(egui::pos2(rect.left() + 34.0, rect.top() + 12.0), egui::Align2::LEFT_CENTER, h["name"].as_str().unwrap_or(""), egui::FontId::proportional(13.0), p.fg);
                ui.painter().text(egui::pos2(rect.left() + 34.0, rect.top() + 28.0), egui::Align2::LEFT_CENTER, format!("{}@{}", h["user"].as_str().unwrap_or(""), h["host"].as_str().unwrap_or("")), egui::FontId::proportional(11.5), if on { p.fg2 } else { p.fg3 });
                // Connection dot on the icon, only for servers read in this session (nothing is probed).
                let state = self.conn.get(id).copied();
                if let Some(c) = state {
                    let at = egui::pos2(rect.left() + 23.0, rect.center().y + 6.0);
                    ui.painter().circle_filled(at, 4.6, row_bg);
                    ui.painter().circle_filled(at, 3.3, match c { Conn::Up => crate::kit::GREEN, Conn::Busy => AMBER, Conn::Down => crate::kit::RED });
                }
                let resp = match state {
                    Some(Conn::Up) => resp.on_hover_text(crate::i18n::t("Đã kết nối")),
                    Some(Conn::Busy) => resp.on_hover_text(crate::i18n::t("Đang kết nối…")),
                    Some(Conn::Down) => resp.on_hover_text(crate::i18n::t("Không kết nối được server")),
                    None => resp,
                };
                if resp.clicked() {
                    pick = Some(id.to_string());
                }
            }
            if let Some(id) = pick {
                if self.selected.as_deref() != Some(&id) {
                    self.selected = Some(id);
                    self.overview = None;
                    self.error = None;
                    self.cmd_out = None;
                    self.reset_host_state();
                    self.load_overview(&ctx);
                }
            }
        });

        egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg2).inner_margin(14)).show(ui, |ui| {
            if let Some(form) = self.form.as_mut() {
                let mut close = false;
                let mut save = false;
                form_ui(ui, p, form, &mut save, &mut close, self.save_req.is_some());
                if close {
                    self.form = None;
                }
                if save {
                    let f = self.form.clone().unwrap();
                    let mut body = json!({ "id": f.id, "name": f.name, "host": f.host, "port": f.port.parse::<u16>().unwrap_or(22), "user": f.user,
                        "auth": if f.key { "key" } else { "password" }, "keyPath": f.key_path, "group": f.group });
                    if !f.secret.is_empty() || !f.has_secret {
                        body["secret"] = json!(f.secret);
                    }
                    self.save_req = Some(backend::post(&ctx, "/linux/hosts", body));
                }
                if let Some(e) = &self.error {
                    ui.label(RichText::new(crate::i18n::tf(e.clone())).color(Color32::from_rgb(0xcf, 0x22, 0x2e)));
                }
                return;
            }
            let Some(h) = self.host().cloned() else {
                ui.centered_and_justified(|ui| ui.label(RichText::new(crate::i18n::t("Chọn hoặc thêm một server.")).color(p.fg2)));
                return;
            };
            self.header(ui, p, &h, &ctx, actions);
            // Without an overview the error gets its own card below; with one it is a line.
            if let (Some(e), true) = (&self.error, self.overview.is_some()) {
                ui.label(RichText::new(crate::i18n::tf(e.clone())).color(Color32::from_rgb(0xcf, 0x22, 0x2e)));
            }
            if let Some(n) = &self.note {
                ui.label(RichText::new(n).color(p.fg2));
            }
            if let Some((what, _)) = &self.act_req {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(12.0).color(p.accent));
                    ui.label(RichText::new(what).monospace().size(12.0).color(p.fg2));
                });
            }
            ui.add_space(6.0);
            ui.add_space(8.0);
            let Some(o) = self.overview.clone() else {
                if self.overview_req.is_some() {
                    ui.label(RichText::new(crate::i18n::t("Đang kết nối…")).color(p.fg2));
                } else if let Some(e) = self.error.clone() {
                    let red = Color32::from_rgb(0xcf, 0x22, 0x2e);
                    let mut retry = false;
                    egui::Frame::new().fill(crate::kit::mix(p.bg2, red, 0.07)).stroke(egui::Stroke::new(1.0, crate::kit::mix(p.border, red, 0.35))).corner_radius(10).inner_margin(egui::Margin::same(16)).show(ui, |ui| {
                        // As wide as the toolbar above it.
                        ui.set_width(ui.available_width());
                        ui.horizontal_top(|ui| {
                            let (r, _) = ui.allocate_exact_size(egui::vec2(36.0, 36.0), egui::Sense::hover());
                            // Dark themes: a stronger tile and a lighter red keep the icon readable.
                            ui.painter().rect_filled(r, 9.0, crate::kit::mix(p.bg2, red, if p.dark { 0.32 } else { 0.15 }));
                            crate::icons::paint(ui, r, "alert", 18.0, if p.dark { Color32::from_rgb(0xff, 0x8a, 0x80) } else { red });
                            ui.add_space(6.0);
                            ui.vertical(|ui| {
                                ui.label(RichText::new(crate::i18n::t("Không kết nối được server")).family(crate::theme::semibold()).size(14.0).color(p.fg));
                                ui.add_space(2.0);
                                ui.add(egui::Label::new(RichText::new(crate::i18n::tf(e.clone())).size(12.5).color(p.fg2)).wrap());
                                ui.add_space(10.0);
                                ui.horizontal(|ui| {
                                    retry = crate::kit::btn(ui, p, "refresh", crate::i18n::t("Thử lại")).clicked();
                                    ui.label(RichText::new(crate::i18n::t("Kiểm tra địa chỉ, cổng và server SSH có đang chạy.")).size(12.0).color(p.fg3));
                                });
                            });
                        });
                    });
                    if retry {
                        self.error = None;
                        self.load_overview(&ctx);
                    }
                }
                match self.tab {
                    Tab::Command => self.command_ui(ui, p, &ctx),
                    Tab::Logs => self.logs_ui(ui, p, &Value::Null, &ctx),
                    _ => {}
                }
                return;
            };
            match self.tab {
                Tab::Overview => {
                    let hist = self.selected.as_ref().and_then(|id| self.hist.get(id)).map(Vec::as_slice).unwrap_or(&[]);
                    overview_ui(ui, p, &o, hist)
                }
                Tab::Processes => self.processes_ui(ui, p, &ctx),
                Tab::Services => self.services_ui(ui, p, &o, &ctx),
                Tab::Network => match network_ui(ui, p, &o) {
                    Some(("log", name)) => self.open_log(&ctx, LogKind::Docker, name),
                    Some((_, name)) => {
                        let image = o["docker"].as_array().and_then(|a| a.iter().find(|d| d["name"] == name.as_str())).and_then(|d| d["image"].as_str()).unwrap_or("").to_string();
                        self.confirm = Some(Confirm { title: crate::i18n::tf(format!("Khởi động lại container {name}?")), detail: image, ok: crate::i18n::t("Khởi động lại"), cmd: format!("docker restart -- {}", sh_quote(&name)), sudo: false, alt: None });
                    }
                    None => {}
                },
                Tab::Logs => self.logs_ui(ui, p, &o, &ctx),
                Tab::Command => self.command_ui(ui, p, &ctx),
            }
        });
        self.confirm_ui(&ctx, p);
    }

    /// The confirmation of a kill / stop / restart; runs it on OK.
    fn confirm_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(c) = self.confirm.as_mut() else { return };
        let mut answer = None;
        let m = egui::Modal::new(egui::Id::NULL.with("linux-confirm")).frame(egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18)).show(ctx, |ui| {
            ui.set_width(500.0);
            ui.label(RichText::new(&c.title).family(crate::theme::semibold()).size(15.0));
            if !c.detail.is_empty() {
                ui.add(egui::Label::new(RichText::new(&c.detail).monospace().size(12.0).color(p.fg2)).truncate());
            }
            ui.add_space(10.0);
            ui.label(RichText::new(crate::i18n::t("Lệnh sẽ chạy trên server:")).size(12.0).color(p.fg3));
            let cmd = match &c.alt {
                Some((_, alt, true)) => alt.clone(),
                _ => c.cmd.clone(),
            };
            egui::Frame::new().fill(p.bg2).corner_radius(6).inner_margin(8).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(RichText::new(format!("{}{cmd}", if c.sudo { "sudo " } else { "" })).monospace().size(12.5)).wrap());
            });
            ui.add_space(6.0);
            if let Some((label, _, on)) = c.alt.as_mut() {
                ui.checkbox(on, *label);
            }
            ui.checkbox(&mut c.sudo, "sudo");
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.add(egui::Button::new(RichText::new(c.ok).color(Color32::WHITE)).fill(crate::kit::RED).min_size(egui::vec2(0.0, 30.0)).corner_radius(7)).clicked() {
                    answer = Some(true);
                }
                if crate::kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked() {
                    answer = Some(false);
                }
            });
        });
        if m.should_close() && answer.is_none() {
            answer = Some(false);
        }
        match answer {
            Some(true) => {
                if let Some(c) = self.confirm.take() {
                    let cmd = match c.alt {
                        Some((_, alt, true)) => alt,
                        _ => c.cmd,
                    };
                    self.act(ctx, cmd, c.sudo);
                }
            }
            Some(false) => self.confirm = None,
            None => {}
        }
    }

    fn header(&mut self, ui: &mut egui::Ui, p: &Palette, h: &Value, ctx: &egui::Context, actions: &mut Vec<crate::Action>) {
        ui.horizontal(|ui| {
            ui.label(RichText::new(h["name"].as_str().unwrap_or("")).family(crate::theme::bold()).size(14.5));
            ui.label(RichText::new(format!("{}@{}:{}", h["user"].as_str().unwrap_or(""), h["host"].as_str().unwrap_or(""), h["port"].as_u64().unwrap_or(22))).size(12.5).color(p.fg3));
            ui.add_space(12.0);
            // Tabs in the header row, underlined like the WebView app's.
            crate::kit::tabs(ui, p, &mut self.tab, &[(Tab::Overview, crate::i18n::t("Tổng quan")), (Tab::Processes, crate::i18n::t("Tiến trình")), (Tab::Services, crate::i18n::t("Dịch vụ")), (Tab::Network, crate::i18n::t("Mạng & Docker")), (Tab::Logs, crate::i18n::t("Nhật ký")), (Tab::Command, crate::i18n::t("Chạy lệnh"))]);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // Less used actions go in a menu so the tabs keep their room. Every button on
                // this row is 30 px tall, outlined like Edit.
                let more = crate::kit::btn(ui, p, "chevron-down", "").on_hover_text(crate::i18n::t("Thêm"));
                let mut wt = false;
                let mut delete = false;
                egui::Popup::menu(&more).show(|ui| {
                    ui.checkbox(&mut self.auto, crate::i18n::t("Tự làm mới mỗi 5 giây"));
                    if ui.button(crate::i18n::t("Mở ssh trong Windows Terminal")).clicked() {
                        wt = true;
                        ui.close();
                    }
                    ui.separator();
                    if ui.button(RichText::new(crate::i18n::t("Xoá server")).color(crate::kit::RED)).clicked() {
                        delete = true;
                        ui.close();
                    }
                });
                if crate::kit::btn(ui, p, "refresh", "").on_hover_text(crate::i18n::t("Làm mới")).clicked() {
                    self.error = None;
                    self.load_overview(ctx);
                    // The open tab's own data refreshes with it.
                    match self.tab {
                        Tab::Processes => {
                            self.procs_err = None;
                            self.load_procs(ctx);
                        }
                        Tab::Logs if self.log_req.is_none() => self.load_log(ctx),
                        _ => {}
                    }
                }
                if delete {
                    self.reset_host_state();
                    if let Some(id) = self.selected.take() {
                        let _ = backend::post(ctx, "/linux/hosts/delete", json!({ "id": id }));
                        self.overview = None;
                        self.hosts.retain(|x| x["id"] != id.as_str());
                    }
                }
                if crate::kit::btn(ui, p, "edit", crate::i18n::t("Sửa")).clicked() {
                    self.form = Some(Form {
                        id: h["id"].as_str().unwrap_or("").into(),
                        name: h["name"].as_str().unwrap_or("").into(),
                        host: h["host"].as_str().unwrap_or("").into(),
                        port: h["port"].as_u64().unwrap_or(22).to_string(),
                        user: h["user"].as_str().unwrap_or("").into(),
                        key: h["auth"] == "key",
                        key_path: h["keyPath"].as_str().unwrap_or("").into(),
                        group: h["group"].as_str().unwrap_or("").into(),
                        has_secret: h["hasSecret"].as_bool().unwrap_or(false),
                        secret: String::new(),
                    });
                }
                if ui.add(crate::kit::primary("Terminal SSH", p).min_size(egui::vec2(0.0, 30.0)).corner_radius(7)).on_hover_text(crate::i18n::t("Mở phiên ssh trong tab Terminal của DevSuite")).clicked() {
                    let target = format!("{}@{}", h["user"].as_str().unwrap_or(""), h["host"].as_str().unwrap_or(""));
                    let mut args = vec!["-p".to_string(), h["port"].as_u64().unwrap_or(22).to_string()];
                    if h["auth"] == "key" {
                        if let Some(k) = h["keyPath"].as_str().filter(|k| !k.is_empty()) {
                            args.extend(["-i".to_string(), k.to_string()]);
                        }
                    }
                    args.push(target);
                    let title = h["name"].as_str().filter(|n| !n.is_empty()).or(h["host"].as_str()).unwrap_or("ssh").to_string();
                    actions.push(crate::Action::Ssh(title, args));
                }
                if wt {
                    let target = format!("{}@{}", h["user"].as_str().unwrap_or(""), h["host"].as_str().unwrap_or(""));
                    let port = h["port"].as_u64().unwrap_or(22).to_string();
                    let wt = std::process::Command::new("wt.exe").args(["ssh", "-p", &port, &target]).spawn();
                    if wt.is_err() {
                        let _ = std::process::Command::new("cmd.exe").args(["/c", "start", "ssh", "-p", &port, &target]).spawn();
                    }
                }
            });
        });
    }

    /// Every process (not just the overview's top 30), sortable by column and filterable.
    fn processes_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        let q = self.pfilter.trim().to_lowercase();
        let mut rows: Vec<&Proc> = self.procs.iter().filter(|x| proc_matches(x, &q)).collect();
        sort_procs(&mut rows, self.psort, self.pdesc);
        let mut refresh = false;
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.pfilter).hint_text(crate::i18n::t("Lọc theo lệnh, người dùng, PID…")).desired_width(280.0));
            let (shown, total) = (rows.len(), self.procs.len());
            ui.label(RichText::new(crate::i18n::tf(format!("{shown} / {total} tiến trình"))).size(12.0).color(p.fg3));
            if self.procs_req.is_some() {
                ui.add(egui::Spinner::new().size(12.0).color(p.accent));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                refresh = crate::kit::btn(ui, p, "refresh", "").on_hover_text(crate::i18n::t("Làm mới")).clicked();
            });
        });
        if let Some(e) = &self.procs_err {
            ui.label(RichText::new(crate::i18n::tf(e.clone())).color(crate::kit::RED));
        }
        ui.add_space(4.0);
        if self.procs.is_empty() && self.procs_req.is_some() {
            crate::kit::skeleton(ui, p, 8);
            return;
        }
        let (by, desc) = (self.psort, self.pdesc);
        let mut kill: Option<(u32, String)> = None;
        let mut sort_click = None;
        card(ui, p, |ui| {
            TableBuilder::new(ui)
                .id_salt("linux-procs")
                .striped(true)
                .column(Column::exact(70.0))
                .column(Column::exact(100.0))
                .column(Column::exact(70.0))
                .column(Column::exact(70.0))
                .column(Column::exact(90.0))
                .column(Column::exact(100.0))
                .column(Column::remainder().clip(true))
                .column(Column::exact(60.0))
                .header(28.0, |mut h| {
                    let cols = [("PID", Some(PSort::Pid)), (crate::i18n::t("Người dùng"), Some(PSort::User)), ("CPU %", Some(PSort::Cpu)), ("MEM %", Some(PSort::Mem)), ("RSS", Some(PSort::Rss)), (crate::i18n::t("Đã chạy"), None), (crate::i18n::t("Lệnh"), Some(PSort::Cmd)), ("", None)];
                    for (t, s) in cols {
                        h.col(|ui| {
                            let on = s == Some(by);
                            let text = if on { format!("{t} {}", if desc { "↓" } else { "↑" }) } else { t.to_string() };
                            let r = ui.add(egui::Label::new(RichText::new(text).family(crate::theme::semibold()).color(if on { p.accent } else { p.fg2 })).sense(if s.is_some() { egui::Sense::click() } else { egui::Sense::hover() }));
                            if r.clicked() {
                                sort_click = s;
                            }
                        });
                    }
                })
                .body(|body| {
                    body.rows(30.0, rows.len(), |mut row| {
                        let x = rows[row.index()];
                        row.col(|ui| {
                            ui.label(x.pid.to_string());
                        });
                        row.col(|ui| {
                            ui.add(egui::Label::new(&x.user).truncate());
                        });
                        row.col(|ui| {
                            ui.label(RichText::new(format!("{:.1}", x.cpu)).color(if x.cpu >= 50.0 { AMBER } else { p.fg }));
                        });
                        row.col(|ui| {
                            ui.label(RichText::new(format!("{:.1}", x.mem)).color(if x.mem >= 20.0 { AMBER } else { p.fg }));
                        });
                        row.col(|ui| {
                            ui.label(crate::onedrive::fmt_size(x.rss));
                        });
                        row.col(|ui| {
                            ui.label(RichText::new(&x.time).color(p.fg2));
                        });
                        row.col(|ui| {
                            ui.add(egui::Label::new(RichText::new(&x.cmd).monospace()).truncate()).on_hover_text(&x.cmd);
                        });
                        row.col(|ui| {
                            if ui.small_button(crate::i18n::t("Dừng")).clicked() {
                                kill = Some((x.pid, x.cmd.clone()));
                            }
                        });
                    });
                });
        });
        if let Some(s) = sort_click {
            if s == self.psort {
                self.pdesc = !self.pdesc;
            } else {
                self.psort = s;
                // Numbers start biggest first, names A to Z.
                self.pdesc = matches!(s, PSort::Cpu | PSort::Mem | PSort::Rss);
            }
        }
        if let Some((pid, cmd)) = kill {
            self.confirm = Some(Confirm {
                title: crate::i18n::tf(format!("Dừng tiến trình {pid}?")),
                detail: cmd,
                ok: crate::i18n::t("Dừng"),
                cmd: format!("kill {pid}"),
                sudo: true,
                alt: Some((crate::i18n::t("Buộc dừng ngay (SIGKILL, kill -9)"), format!("kill -9 {pid}"), false)),
            });
        }
        if refresh {
            self.procs_err = None;
            self.load_procs(ctx);
        }
    }

    fn services_ui(&mut self, ui: &mut egui::Ui, p: &Palette, o: &Value, ctx: &egui::Context) {
        let all = o["services"].as_array().cloned().unwrap_or_default();
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text(crate::i18n::t("Lọc dịch vụ…")).desired_width(260.0));
            crate::kit::seg(ui, p, &mut self.svc_state, &[(SvcState::All, crate::i18n::t("Tất cả")), (SvcState::Active, "active"), (SvcState::Failed, "failed"), (SvcState::Inactive, "inactive")]);
        });
        ui.add_space(4.0);
        let f = self.filter.trim().to_lowercase();
        let svcs: Vec<&Value> = all.iter().filter(|s| svc_matches(s, &f, self.svc_state)).collect();
        let mut act: Option<(String, &str)> = None;
        card(ui, p, |ui| {
            TableBuilder::new(ui)
                .id_salt("linux-services")
                .striped(true)
                .column(Column::exact(230.0).clip(true))
                .column(Column::exact(90.0))
                .column(Column::exact(90.0))
                .column(Column::remainder().clip(true))
                .column(Column::exact(250.0))
                .header(28.0, |mut h| {
                    for t in [crate::i18n::t("Dịch vụ"), "Active", crate::i18n::t("Trạng thái"), crate::i18n::t("Mô tả"), ""] {
                        h.col(|ui| {
                            ui.label(RichText::new(t).family(crate::theme::semibold()).color(p.fg2));
                        });
                    }
                })
                .body(|body| {
                    body.rows(30.0, svcs.len(), |mut row| {
                        let s = svcs[row.index()];
                        let name = s["name"].as_str().unwrap_or("").to_string();
                        let active = s["active"].as_str().unwrap_or("");
                        row.col(|ui| {
                            ui.label(RichText::new(&name).family(crate::theme::semibold()));
                        });
                        row.col(|ui| {
                            let c = match active {
                                "active" => Color32::from_rgb(0x2e, 0xa0, 0x43),
                                "failed" => Color32::from_rgb(0xcf, 0x22, 0x2e),
                                _ => p.fg3,
                            };
                            ui.label(RichText::new(active).color(c));
                        });
                        row.col(|ui| {
                            let sub = s["sub"].as_str().unwrap_or("");
                            let c = match sub {
                                "running" => Color32::from_rgb(0x2e, 0xa0, 0x43),
                                "failed" => Color32::from_rgb(0xcf, 0x22, 0x2e),
                                "exited" | "dead" => p.fg3,
                                _ => AMBER,
                            };
                            ui.label(RichText::new(sub).color(c));
                        });
                        row.col(|ui| {
                            ui.label(RichText::new(s["desc"].as_str().unwrap_or("")).color(p.fg2));
                        });
                        row.col(|ui| {
                            ui.horizontal(|ui| {
                                for a in ["start", "stop", "restart", "status", "log"] {
                                    if ui.small_button(a).clicked() {
                                        act = Some((name.clone(), a));
                                    }
                                }
                            });
                        });
                    });
                });
        });
        if let Some((name, a)) = act {
            match a {
                // Read-only: status in Run command, the unit's journal in Logs.
                "status" => self.run(ctx, format!("systemctl status --no-pager -n 30 -- {}", sh_quote(&format!("{name}.service"))), false),
                "log" => self.open_log(ctx, LogKind::Journal, name),
                _ => {
                    let desc = all.iter().find(|s| s["name"] == name.as_str()).and_then(|s| s["desc"].as_str()).unwrap_or("").to_string();
                    let (title, ok) = match a {
                        "start" => (crate::i18n::tf(format!("Khởi động dịch vụ {name}?")), crate::i18n::t("Khởi động")),
                        "stop" => (crate::i18n::tf(format!("Dừng dịch vụ {name}?")), crate::i18n::t("Dừng dịch vụ")),
                        _ => (crate::i18n::tf(format!("Khởi động lại dịch vụ {name}?")), crate::i18n::t("Khởi động lại")),
                    };
                    self.confirm = Some(Confirm { title, detail: desc, ok, cmd: service_cmd(a, &name), sudo: true, alt: None });
                }
            }
        }
    }

    fn command_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        let mut go = false;
        ui.horizontal(|ui| {
            let r = ui.add(egui::TextEdit::singleline(&mut self.cmd).hint_text(crate::i18n::t("Lệnh shell, ví dụ: df -h")).font(egui::TextStyle::Monospace).desired_width(ui.available_width() - 170.0));
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                go = true;
            }
            ui.checkbox(&mut self.sudo, "sudo");
            if ui.add_enabled(self.cmd_req.is_none(), egui::Button::new(crate::i18n::t("Chạy"))).clicked() {
                go = true;
            }
        });
        if go && !self.cmd.trim().is_empty() {
            let (c, s) = (self.cmd.clone(), self.sudo);
            self.run(ctx, c, s);
        }
        ui.add_space(6.0);
        if self.cmd_req.is_some() {
            ui.label(RichText::new(crate::i18n::t("Đang chạy…")).color(p.fg2));
        }
        if let Some(o) = &self.cmd_out {
            let code = o["code"].as_i64().unwrap_or(-1);
            ui.label(RichText::new(format!("exit {code}")).color(if code == 0 { Color32::from_rgb(0x2e, 0xa0, 0x43) } else { Color32::from_rgb(0xcf, 0x22, 0x2e) }));
            let mut text = format!("{}{}", o["stdout"].as_str().unwrap_or(""), o["stderr"].as_str().unwrap_or(""));
            card(ui, p, |ui| {
                egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
                    ui.add(egui::TextEdit::multiline(&mut text).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY).frame(egui::Frame::NONE));
                });
            });
        }
    }

    /// The end of a log file, a unit's journal or a container's log; Follow re-reads it every 3 s.
    fn logs_ui(&mut self, ui: &mut egui::Ui, p: &Palette, o: &Value, ctx: &egui::Context) {
        let mut go = false;
        ui.horizontal(|ui| {
            let before = self.log_kind;
            crate::kit::seg(ui, p, &mut self.log_kind, &[(LogKind::File, "File"), (LogKind::Journal, "journalctl"), (LogKind::Docker, "Docker")]);
            if self.log_kind != before {
                self.log_text.clear();
                self.log_hint.clear();
                self.log_err = None;
                self.log_req = None;
                self.log_follow = false;
            }
            let k = self.log_kind as usize;
            let hint = match self.log_kind {
                LogKind::File => crate::i18n::t("Đường dẫn file, ví dụ /var/log/syslog"),
                LogKind::Journal => crate::i18n::t("Unit, ví dụ nginx (trống: toàn bộ journal)"),
                LogKind::Docker => crate::i18n::t("Tên container"),
            };
            let r = ui.add(egui::TextEdit::singleline(&mut self.log_targets[k]).hint_text(hint).font(egui::TextStyle::Monospace).desired_width(320.0));
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                go = true;
            }
            // Common files, or this server's services / containers.
            let more = crate::kit::btn(ui, p, "chevron-down", "").on_hover_text(crate::i18n::t("Gợi ý"));
            let mut chosen = None;
            egui::Popup::menu(&more).show(|ui| {
                egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                    for s in log_suggestions(self.log_kind, o) {
                        if ui.button(RichText::new(&s).monospace()).clicked() {
                            chosen = Some(s);
                            ui.close();
                        }
                    }
                });
            });
            if let Some(s) = chosen {
                self.log_targets[k] = s;
                go = true;
            }
            egui::ComboBox::from_id_salt("linux-log-n").width(70.0).selected_text(self.log_lines.to_string()).show_ui(ui, |ui| {
                for n in [100, 200, 500, 1000, 2000] {
                    ui.selectable_value(&mut self.log_lines, n, n.to_string());
                }
            });
            ui.label(crate::i18n::t("dòng"));
            ui.checkbox(&mut self.log_sudo, "sudo");
            ui.checkbox(&mut self.log_follow, crate::i18n::t("Theo dõi")).on_hover_text(crate::i18n::t("Đọc lại mỗi 3 giây"));
            let ready = log_cmd(self.log_kind, &self.log_targets[k], self.log_lines).is_some();
            if ui.add_enabled(ready && self.log_req.is_none(), crate::kit::primary(crate::i18n::t("Xem"), p).min_size(egui::vec2(0.0, 30.0)).corner_radius(7)).clicked() {
                go = true;
            }
        });
        if go {
            self.log_err = None;
            self.load_log(ctx);
        }
        ui.add_space(4.0);
        let q = self.log_filter.trim().to_lowercase();
        let shown: std::borrow::Cow<str> = if q.is_empty() { std::borrow::Cow::Borrowed(self.log_text.as_str()) } else { std::borrow::Cow::Owned(filter_lines(&self.log_text, &q)) };
        let mut copy = false;
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.log_filter).hint_text(crate::i18n::t("Lọc…")).desired_width(260.0));
            if !self.log_text.is_empty() {
                let (n, total) = (shown.lines().count(), self.log_text.lines().count());
                ui.label(RichText::new(crate::i18n::tf(format!("{n} / {total} dòng"))).size(12.0).color(p.fg3));
            }
            if self.log_req.is_some() {
                ui.add(egui::Spinner::new().size(12.0).color(p.accent));
            }
            if let Some(cmd) = log_cmd(self.log_kind, &self.log_targets[self.log_kind as usize], self.log_lines) {
                ui.add(egui::Label::new(RichText::new(format!("{}{cmd}", if self.log_sudo { "sudo " } else { "" })).monospace().size(11.5).color(p.fg3)).truncate());
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                copy = crate::kit::btn(ui, p, "copy", "").on_hover_text("Copy").clicked();
            });
        });
        if copy {
            ctx.copy_text(shown.to_string());
        }
        if let Some(e) = &self.log_err {
            ui.add(egui::Label::new(RichText::new(crate::i18n::tf(e.clone())).color(crate::kit::RED)).wrap());
        }
        if !self.log_hint.is_empty() {
            ui.add(egui::Label::new(RichText::new(&self.log_hint).size(12.0).color(AMBER)).wrap());
        }
        ui.add_space(4.0);
        if self.log_text.is_empty() && self.log_req.is_none() {
            if self.log_err.is_none() {
                ui.label(RichText::new(crate::i18n::t("Chọn file log, unit systemd hoặc container Docker rồi bấm Xem.")).color(p.fg2));
            }
            return;
        }
        // Errors red, warnings amber; selectable so lines can be copied.
        let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap: f32| {
            let mut job = egui::text::LayoutJob::default();
            for line in buf.as_str().split_inclusive('\n') {
                let c = match line_level(line) {
                    2 => crate::kit::RED,
                    1 => AMBER,
                    _ => p.fg,
                };
                job.append(line, 0.0, egui::text::TextFormat::simple(egui::FontId::monospace(12.0), c));
            }
            job.wrap.max_width = wrap;
            ui.fonts_mut(|f| f.layout_job(job))
        };
        card(ui, p, |ui| {
            egui::ScrollArea::both().id_salt("linux-log").auto_shrink(false).stick_to_bottom(true).show(ui, |ui| {
                let mut text: &str = &shown;
                ui.add(egui::TextEdit::multiline(&mut text).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY).frame(egui::Frame::NONE).layouter(&mut layouter));
            });
        });
    }
}

fn form_ui(ui: &mut egui::Ui, p: &Palette, f: &mut Form, save: &mut bool, close: &mut bool, busy: bool) {
    ui.label(RichText::new(if f.id.is_empty() { crate::i18n::t("Thêm server SSH") } else { crate::i18n::t("Sửa server") }).family(crate::theme::semibold()).size(18.0));
    ui.add_space(8.0);
    card(ui, p, |ui| {
        egui::Grid::new("linux-form").num_columns(2).spacing([14.0, 10.0]).show(ui, |ui| {
            let w = 320.0;
            ui.label(crate::i18n::t("Tên hiển thị"));
            ui.add(egui::TextEdit::singleline(&mut f.name).hint_text("optional").desired_width(w));
            ui.end_row();
            ui.label("Host");
            ui.add(egui::TextEdit::singleline(&mut f.host).hint_text(crate::i18n::t("192.168.1.10 hoặc server.example.com")).desired_width(w));
            ui.end_row();
            ui.label(crate::i18n::t("Cổng"));
            ui.add(egui::TextEdit::singleline(&mut f.port).desired_width(80.0));
            ui.end_row();
            ui.label(crate::i18n::t("Người dùng"));
            ui.add(egui::TextEdit::singleline(&mut f.user).desired_width(w));
            ui.end_row();
            ui.label(crate::i18n::t("Đăng nhập bằng"));
            ui.horizontal(|ui| {
                ui.radio_value(&mut f.key, false, crate::i18n::t("Mật khẩu"));
                ui.radio_value(&mut f.key, true, "Private key");
            });
            ui.end_row();
            if f.key {
                ui.label("File key");
                ui.add(egui::TextEdit::singleline(&mut f.key_path).hint_text("C:\\Users\\me\\.ssh\\id_ed25519").desired_width(w));
                ui.end_row();
            }
            ui.label(if f.key { "Passphrase" } else { crate::i18n::t("Mật khẩu") });
            ui.add(egui::TextEdit::singleline(&mut f.secret).password(true).hint_text(if f.has_secret { crate::i18n::t("đã lưu (để trống để giữ nguyên)") } else { "" }).desired_width(w));
            ui.end_row();
            ui.label(crate::i18n::t("Nhóm"));
            ui.add(egui::TextEdit::singleline(&mut f.group).hint_text(crate::i18n::t("Production / Staging (tuỳ chọn)")).desired_width(w));
            ui.end_row();
        });
        ui.label(RichText::new(crate::i18n::t("Mật khẩu được mã hoá bằng Windows DPAPI: chỉ tài khoản Windows này giải mã được.")).size(12.0).color(p.fg3));
    });
    ui.horizontal(|ui| {
        if ui.add_enabled(!busy, egui::Button::new(RichText::new(crate::i18n::t("Lưu")).color(Color32::WHITE)).fill(p.accent)).clicked() {
            *save = true;
        }
        if ui.button(crate::i18n::t("Huỷ")).clicked() {
            *close = true;
        }
    });
}

fn card(ui: &mut egui::Ui, p: &Palette, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(12).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui)
    });
    ui.add_space(8.0);
}

/// A gauge card; `spark` adds the recent history under the bar.
fn meter(ui: &mut egui::Ui, p: &Palette, title: &str, pct: f32, detail: String, spark: Option<&[f32]>) {
    egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(12).show(ui, |ui| {
        ui.set_width(220.0);
        ui.label(RichText::new(title.to_uppercase()).size(11.5).color(p.fg3));
        ui.label(RichText::new(format!("{pct:.0}%")).size(24.0).family(crate::theme::semibold()));
        let color = if pct > 90.0 { Color32::from_rgb(0xcf, 0x22, 0x2e) } else if pct > 70.0 { Color32::from_rgb(0xd2, 0x99, 0x22) } else { p.accent };
        ui.add(egui::ProgressBar::new(pct / 100.0).fill(color).desired_height(6.0));
        if let Some(vals) = spark {
            ui.add_space(4.0);
            sparkline(ui, p, vals);
        }
        ui.label(RichText::new(detail).size(12.0).color(p.fg3));
    });
}

/// The last `HIST_MAX` samples as a line with a light fill, newest on the right, 0–100 % high.
fn sparkline(ui: &mut egui::Ui, p: &Palette, vals: &[f32]) {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 28.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 4.0, p.bg2);
    let pts = spark_points(vals, rect.shrink(1.0), HIST_MAX);
    if pts.len() >= 2 {
        // Quads from the line down to the bottom: the area is not convex, so no polygon fill.
        let fill = p.accent.gamma_multiply(0.18);
        let mut mesh = egui::Mesh::default();
        let bottom = rect.bottom() - 1.0;
        for w in pts.windows(2) {
            let i = mesh.vertices.len() as u32;
            mesh.colored_vertex(w[0], fill);
            mesh.colored_vertex(w[1], fill);
            mesh.colored_vertex(egui::pos2(w[1].x, bottom), fill);
            mesh.colored_vertex(egui::pos2(w[0].x, bottom), fill);
            mesh.add_triangle(i, i + 1, i + 2);
            mesh.add_triangle(i, i + 2, i + 3);
        }
        ui.painter().add(egui::Shape::mesh(mesh));
        ui.painter().line(pts, egui::Stroke::new(1.5, p.accent));
    }
    if resp.hovered() && !vals.is_empty() {
        let n = vals.len();
        let avg = vals.iter().sum::<f32>() / n as f32;
        let max = vals.iter().copied().fold(0.0f32, f32::max);
        resp.on_hover_text(crate::i18n::tf(format!("{n} lần đo gần nhất: trung bình {avg:.0}%, cao nhất {max:.0}%")));
    }
}

fn overview_ui(ui: &mut egui::Ui, p: &Palette, o: &Value, hist: &[[f32; 2]]) {
    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        let mem = &o["mem"];
        let total = mem["total"].as_u64().unwrap_or(1).max(1);
        let used = mem["used"].as_u64().unwrap_or(0);
        let load: Vec<String> = o["load"].as_array().map(|a| a.iter().map(|x| format!("{:.2}", x.as_f64().unwrap_or(0.0))).collect()).unwrap_or_default();
        ui.horizontal_wrapped(|ui| {
            // System card, as in the WebView app's overview.
            egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(12).show(ui, |ui| {
                ui.set_width(300.0);
                ui.label(RichText::new(crate::i18n::t("HỆ THỐNG")).size(11.5).color(p.fg3));
                egui::Grid::new("linux-sys").num_columns(2).spacing([16.0, 3.0]).show(ui, |ui| {
                    for (k, v) in [("Hostname", o["hostname"].as_str().unwrap_or("—").to_string()), ("OS", o["os"].as_str().unwrap_or("—").to_string()), ("Kernel", o["kernel"].as_str().unwrap_or("—").to_string()), ("Uptime", fmt_uptime(o["uptime"].as_f64().unwrap_or(0.0)))] {
                        ui.label(RichText::new(k).size(12.5).color(p.fg2));
                        ui.add(egui::Label::new(RichText::new(v).size(12.5)).truncate());
                        ui.end_row();
                    }
                });
            });
            let cpu_hist: Vec<f32> = hist.iter().map(|s| s[0]).collect();
            let mem_hist: Vec<f32> = hist.iter().map(|s| s[1]).collect();
            meter(ui, p, "CPU", o["cpu"].as_f64().unwrap_or(0.0) as f32, format!("{} cores · load {}", o["ncpu"], load.join(" ")), Some(&cpu_hist));
            meter(ui, p, crate::i18n::t("Bộ nhớ"), used as f32 * 100.0 / total as f32, format!("{} / {}", crate::onedrive::fmt_size(used), crate::onedrive::fmt_size(total)), Some(&mem_hist));
            let st = mem["swapTotal"].as_u64().unwrap_or(0);
            if st > 0 {
                let su = mem["swapUsed"].as_u64().unwrap_or(0);
                meter(ui, p, "Swap", su as f32 * 100.0 / st as f32, format!("{} / {}", crate::onedrive::fmt_size(su), crate::onedrive::fmt_size(st)), None);
            }
        });
        ui.add_space(8.0);
        ui.label(RichText::new(crate::i18n::t("Dung lượng ổ đĩa")).family(crate::theme::semibold()));
        card(ui, p, |ui| {
            for d in o["disks"].as_array().cloned().unwrap_or_default() {
                let pct = d["pct"].as_u64().unwrap_or(0) as f32;
                ui.horizontal(|ui| {
                    ui.add_sized([180.0, 20.0], egui::Label::new(RichText::new(d["mount"].as_str().unwrap_or("")).family(crate::theme::semibold())).truncate());
                    let color = if pct > 90.0 { Color32::from_rgb(0xcf, 0x22, 0x2e) } else if pct > 75.0 { Color32::from_rgb(0xd2, 0x99, 0x22) } else { p.accent };
                    ui.add(egui::ProgressBar::new(pct / 100.0).fill(color).desired_width(260.0).desired_height(8.0));
                    ui.label(RichText::new(crate::i18n::tf(format!(
                        "{pct:.0}% · trống {} / {} · {}",
                        crate::onedrive::fmt_size(d["avail"].as_u64().unwrap_or(0)),
                        crate::onedrive::fmt_size(d["size"].as_u64().unwrap_or(0)),
                        d["type"].as_str().unwrap_or("")
                    )))
                    .color(p.fg2));
                });
            }
        });
        let failed: Vec<String> = o["services"].as_array().map(|a| a.iter().filter(|s| s["active"] == "failed").filter_map(|s| s["name"].as_str().map(str::to_string)).collect()).unwrap_or_default();
        if !failed.is_empty() {
            ui.label(RichText::new(format!("Failed services: {}", failed.join(", "))).color(Color32::from_rgb(0xcf, 0x22, 0x2e)));
        }
        let users: Vec<String> = o["users"].as_array().map(|a| a.iter().filter_map(|u| u.as_str().map(str::to_string)).collect()).unwrap_or_default();
        if !users.is_empty() {
            ui.label(RichText::new(crate::i18n::t("Đang đăng nhập")).family(crate::theme::semibold()));
            card(ui, p, |ui| {
                for u in users {
                    ui.label(RichText::new(u).monospace());
                }
            });
        }
    });
}

/// Interfaces, containers and ports. Returns a container action: ("log" | "restart", name).
fn network_ui(ui: &mut egui::Ui, p: &Palette, o: &Value) -> Option<(&'static str, String)> {
    let mut act = None;
    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        ui.label(RichText::new(crate::i18n::t("Card mạng")).family(crate::theme::semibold()));
        card(ui, p, |ui| {
            for n in o["net"].as_array().cloned().unwrap_or_default() {
                let addrs: Vec<String> = n["addrs"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
                ui.horizontal(|ui| {
                    ui.add_sized([120.0, 20.0], egui::Label::new(RichText::new(n["iface"].as_str().unwrap_or("")).family(crate::theme::semibold())));
                    ui.add_sized([70.0, 20.0], egui::Label::new(RichText::new(n["state"].as_str().unwrap_or("")).color(p.fg2)));
                    ui.label(RichText::new(addrs.join("  ")).monospace());
                });
            }
        });
        let docker = o["docker"].as_array().cloned().unwrap_or_default();
        if !docker.is_empty() {
            ui.label(RichText::new("Container Docker").family(crate::theme::semibold()));
            card(ui, p, |ui| {
                for d in docker {
                    ui.horizontal(|ui| {
                        ui.add_sized([200.0, 20.0], egui::Label::new(RichText::new(d["name"].as_str().unwrap_or("")).family(crate::theme::semibold())).truncate());
                        ui.add_sized([260.0, 20.0], egui::Label::new(RichText::new(d["image"].as_str().unwrap_or("")).color(p.fg2)).truncate());
                        let status = d["status"].as_str().unwrap_or("");
                        ui.label(RichText::new(status).color(if status.starts_with("Up") { Color32::from_rgb(0x2e, 0xa0, 0x43) } else { AMBER }));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let name = d["name"].as_str().unwrap_or("").to_string();
                            if ui.small_button("restart").clicked() {
                                act = Some(("restart", name.clone()));
                            }
                            if ui.small_button("log").clicked() {
                                act = Some(("log", name));
                            }
                        });
                    });
                }
            });
        }
        ui.label(RichText::new(crate::i18n::t("Cổng đang nghe")).family(crate::theme::semibold()));
        card(ui, p, |ui| {
            ui.horizontal_wrapped(|ui| {
                for x in o["ports"].as_array().cloned().unwrap_or_default() {
                    egui::Frame::new().fill(p.bg2).corner_radius(10).inner_margin(egui::Margin::symmetric(8, 2)).show(ui, |ui| {
                        ui.label(RichText::new(format!("{} {}", x["proto"].as_str().unwrap_or(""), x["local"].as_str().unwrap_or(""))).monospace().size(12.0));
                    });
                }
            });
        });
    });
    act
}

fn fmt_uptime(s: f64) -> String {
    let s = s as u64;
    let (d, h, m) = (s / 86400, s % 86400 / 3600, s % 3600 / 60);
    if d > 0 { format!("{d}d {h}h") } else if h > 0 { format!("{h}h {m}m") } else { format!("{m}m") }
}

/// Quotes `s` for a POSIX shell: nothing is special inside single quotes, and a `'` becomes `'\''`.
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// `systemctl <verb>` for a service listed by the overview (its name without ".service").
fn service_cmd(verb: &str, name: &str) -> String {
    format!("systemctl {verb} -- {}", sh_quote(&format!("{name}.service")))
}

/// The read-only command printing the last `n` lines of a log; None while a file or container
/// name is missing. An empty unit reads the whole journal.
fn log_cmd(kind: LogKind, target: &str, n: u32) -> Option<String> {
    let t = target.trim();
    match kind {
        LogKind::File if !t.is_empty() => Some(format!("tail -n {n} -- {}", sh_quote(t))),
        LogKind::Journal if t.is_empty() => Some(format!("journalctl --no-pager -n {n}")),
        LogKind::Journal => Some(format!("journalctl --no-pager -n {n} -u {}", sh_quote(t))),
        // docker logs writes the container's stderr to stderr: merge to keep the order.
        LogKind::Docker if !t.is_empty() => Some(format!("docker logs --tail {n} -- {} 2>&1", sh_quote(t))),
        _ => None,
    }
}

/// Choices under the target field: common log files, or this server's services / containers.
fn log_suggestions(kind: LogKind, o: &Value) -> Vec<String> {
    let names = |key: &str| -> Vec<String> { o[key].as_array().map(|a| a.iter().filter_map(|x| x["name"].as_str().map(str::to_string)).collect()).unwrap_or_default() };
    match kind {
        LogKind::File => LOG_FILES.iter().map(|s| s.to_string()).collect(),
        LogKind::Journal => names("services"),
        LogKind::Docker => names("docker"),
    }
}

/// 2 for an error line, 1 for a warning, 0 otherwise (colours the log viewer).
fn line_level(line: &str) -> u8 {
    let l = line.to_ascii_lowercase();
    if ["error", "fatal", "crit", "panic", "emerg", "fail"].iter().any(|w| l.contains(w)) {
        2
    } else if l.contains("warn") {
        1
    } else {
        0
    }
}

/// The lines containing `q` (already lowercase), case-insensitively.
fn filter_lines(text: &str, q: &str) -> String {
    text.lines().filter(|l| l.to_lowercase().contains(q)).collect::<Vec<_>>().join("\n")
}

/// The first `n` whitespace-separated fields of `line` and the rest, inner spacing kept.
fn fields(line: &str, n: usize) -> Option<(Vec<&str>, &str)> {
    let mut out = Vec::with_capacity(n);
    let mut rest = line.trim_start();
    while out.len() < n {
        if rest.is_empty() {
            return None;
        }
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        out.push(&rest[..end]);
        rest = rest[end..].trim_start();
    }
    Some((out, rest.trim_end()))
}

/// Parses `PS_CMD`'s output; lines that do not start with a PID (a header) are skipped.
fn parse_ps(out: &str) -> Vec<Proc> {
    out.lines()
        .filter_map(|l| {
            let (f, cmd) = fields(l, 6)?;
            Some(Proc {
                pid: f[0].parse().ok()?,
                user: f[1].to_string(),
                cpu: f[2].parse().unwrap_or(0.0),
                mem: f[3].parse().unwrap_or(0.0),
                rss: f[4].parse::<u64>().unwrap_or(0) * 1024,
                time: f[5].to_string(),
                cmd: cmd.to_string(),
            })
        })
        .collect()
}

/// `q` is lowercase; matches the PID exactly, or part of the user or command line.
fn proc_matches(x: &Proc, q: &str) -> bool {
    q.is_empty() || x.pid.to_string() == q || x.user.to_lowercase().contains(q) || x.cmd.to_lowercase().contains(q)
}

/// Sorts by `by`, ties by PID so rows do not jump between refreshes.
fn sort_procs(v: &mut [&Proc], by: PSort, desc: bool) {
    v.sort_by(|a, b| {
        let o = match by {
            PSort::Pid => a.pid.cmp(&b.pid),
            PSort::User => a.user.cmp(&b.user),
            PSort::Cpu => a.cpu.total_cmp(&b.cpu),
            PSort::Mem => a.mem.total_cmp(&b.mem),
            PSort::Rss => a.rss.cmp(&b.rss),
            PSort::Cmd => a.cmd.cmp(&b.cmd),
        };
        (if desc { o.reverse() } else { o }).then(a.pid.cmp(&b.pid))
    });
}

/// `q` is lowercase; matches the name or description, within the chosen state.
fn svc_matches(s: &Value, q: &str, st: SvcState) -> bool {
    let active = s["active"].as_str().unwrap_or("");
    let state_ok = match st {
        SvcState::All => true,
        SvcState::Active => active == "active",
        SvcState::Failed => active == "failed",
        SvcState::Inactive => active == "inactive",
    };
    state_ok && (q.is_empty() || ["name", "desc"].iter().any(|k| s[*k].as_str().unwrap_or("").to_lowercase().contains(q)))
}

/// `q` is lowercase; matches a server's name, address, user or group.
fn host_matches(h: &Value, q: &str) -> bool {
    q.is_empty() || ["name", "host", "user", "group"].iter().any(|k| h[*k].as_str().unwrap_or("").to_lowercase().contains(q))
}

/// Adds an overview's CPU and memory % to a server's history, keeping the last `HIST_MAX`.
fn push_sample(h: &mut Vec<[f32; 2]>, o: &Value) {
    let total = o["mem"]["total"].as_u64().unwrap_or(0);
    let mem = if total > 0 { o["mem"]["used"].as_u64().unwrap_or(0) as f32 * 100.0 / total as f32 } else { 0.0 };
    h.push([o["cpu"].as_f64().unwrap_or(0.0) as f32, mem]);
    if h.len() > HIST_MAX {
        h.drain(..h.len() - HIST_MAX);
    }
}

/// Sparkline points: `cap` slots across `rect`, the newest value on the right edge, 0 at the bottom.
fn spark_points(vals: &[f32], rect: egui::Rect, cap: usize) -> Vec<egui::Pos2> {
    let step = rect.width() / (cap.max(2) - 1) as f32;
    let n = vals.len().min(cap);
    vals[vals.len() - n..]
        .iter()
        .enumerate()
        .map(|(i, v)| egui::pos2(rect.right() - (n - 1 - i) as f32 * step, rect.bottom() - v.clamp(0.0, 100.0) / 100.0 * rect.height()))
        .collect()
}

/// The message of a failed `/linux/exec`: its stderr, or the exit code.
fn exec_error(v: &Value) -> String {
    let e = v["stderr"].as_str().unwrap_or("").trim();
    if e.is_empty() { format!("exit {}", v["code"].as_i64().map_or("?".to_string(), |c| c.to_string())) } else { e.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_for_the_shell() {
        assert_eq!(sh_quote("nginx"), "'nginx'");
        assert_eq!(sh_quote(""), "''");
        assert_eq!(sh_quote("a b; rm -rf /"), "'a b; rm -rf /'");
        assert_eq!(sh_quote("$(id) `id` \"x\""), "'$(id) `id` \"x\"'");
        assert_eq!(sh_quote("it's"), r"'it'\''s'");
    }

    #[test]
    fn service_commands_are_quoted() {
        assert_eq!(service_cmd("restart", "nginx"), "systemctl restart -- 'nginx.service'");
        assert_eq!(service_cmd("stop", "getty@tty1"), "systemctl stop -- 'getty@tty1.service'");
        assert_eq!(service_cmd("start", "x';reboot;'"), r"systemctl start -- 'x'\'';reboot;'\''.service'");
    }

    #[test]
    fn log_commands() {
        assert_eq!(log_cmd(LogKind::File, " /var/log/syslog ", 500).as_deref(), Some("tail -n 500 -- '/var/log/syslog'"));
        assert_eq!(log_cmd(LogKind::File, "/tmp/it's.log", 100).as_deref(), Some(r"tail -n 100 -- '/tmp/it'\''s.log'"));
        assert_eq!(log_cmd(LogKind::File, "  ", 100), None);
        assert_eq!(log_cmd(LogKind::Journal, "", 200).as_deref(), Some("journalctl --no-pager -n 200"));
        assert_eq!(log_cmd(LogKind::Journal, "nginx", 200).as_deref(), Some("journalctl --no-pager -n 200 -u 'nginx'"));
        assert_eq!(log_cmd(LogKind::Docker, "web", 1000).as_deref(), Some("docker logs --tail 1000 -- 'web' 2>&1"));
        assert_eq!(log_cmd(LogKind::Docker, "", 1000), None);
    }

    #[test]
    fn log_suggestions_from_overview() {
        let o = json!({ "services": [{ "name": "nginx" }, { "name": "ssh" }], "docker": [{ "name": "web", "image": "nginx:1" }] });
        assert_eq!(log_suggestions(LogKind::Journal, &o), vec!["nginx", "ssh"]);
        assert_eq!(log_suggestions(LogKind::Docker, &o), vec!["web"]);
        assert_eq!(log_suggestions(LogKind::Docker, &Value::Null), Vec::<String>::new());
        assert_eq!(log_suggestions(LogKind::File, &Value::Null)[0], "/var/log/syslog");
    }

    #[test]
    fn log_levels_and_filter() {
        assert_eq!(line_level("Dec 12 10:00:01 web nginx[1]: [error] 12#12: open() failed"), 2);
        assert_eq!(line_level("Failed to start Foo."), 2);
        assert_eq!(line_level("WARNING: low disk"), 1);
        assert_eq!(line_level("Started Daily apt download activities."), 0);
        assert_eq!(filter_lines("a Error\nb ok\nc error\n", "error"), "a Error\nc error");
        assert_eq!(filter_lines("a\nb\n", "zzz"), "");
    }

    #[test]
    fn splits_fields_keeping_the_rest() {
        assert_eq!(fields("  1  root   x  y", 2), Some((vec!["1", "root"], "x  y")));
        assert_eq!(fields("1 root", 2), Some((vec!["1", "root"], "")));
        assert_eq!(fields("1", 2), None);
    }

    #[test]
    fn parses_ps() {
        let out = "  PID USER %CPU %MEM RSS ELAPSED COMMAND\n    1 root      0.0  0.1  11920 10-02:03:04 /sbin/init splash\n  523 www-data 12.5  3.2 204800    05:06 nginx: worker process\n    2 root 0.0 0.0 0 1-00:00:00 [kthreadd]\n   42 root\n\n";
        let p = parse_ps(out);
        assert_eq!(p.len(), 3);
        assert_eq!(p[0], Proc { pid: 1, user: "root".into(), cpu: 0.0, mem: 0.1, rss: 11920 * 1024, time: "10-02:03:04".into(), cmd: "/sbin/init splash".into() });
        assert_eq!(p[1].user, "www-data");
        assert_eq!(p[1].cpu, 12.5);
        assert_eq!(p[1].mem, 3.2);
        assert_eq!(p[1].rss, 204800 * 1024);
        assert_eq!(p[1].time, "05:06");
        assert_eq!(p[1].cmd, "nginx: worker process");
        assert_eq!(p[2].cmd, "[kthreadd]");
    }

    fn proc(pid: u32, user: &str, cpu: f32, mem: f32, cmd: &str) -> Proc {
        Proc { pid, user: user.into(), cpu, mem, rss: (mem * 1000.0) as u64, time: "00:01".into(), cmd: cmd.into() }
    }

    #[test]
    fn sorts_and_filters_processes() {
        let all = vec![proc(30, "root", 5.0, 1.0, "sshd"), proc(10, "www", 50.0, 9.0, "nginx: worker"), proc(20, "root", 5.0, 3.0, "Postgres")];
        let ids = |v: &[&Proc]| v.iter().map(|p| p.pid).collect::<Vec<_>>();
        let mut v: Vec<&Proc> = all.iter().collect();
        sort_procs(&mut v, PSort::Cpu, true);
        assert_eq!(ids(&v), [10, 20, 30]); // the tie at 5 % goes by PID
        sort_procs(&mut v, PSort::Cpu, false);
        assert_eq!(ids(&v), [20, 30, 10]);
        sort_procs(&mut v, PSort::Mem, true);
        assert_eq!(ids(&v), [10, 20, 30]);
        sort_procs(&mut v, PSort::Rss, false);
        assert_eq!(ids(&v), [30, 20, 10]);
        sort_procs(&mut v, PSort::Pid, false);
        assert_eq!(ids(&v), [10, 20, 30]);
        sort_procs(&mut v, PSort::User, false);
        assert_eq!(ids(&v), [20, 30, 10]);
        sort_procs(&mut v, PSort::Cmd, false);
        assert_eq!(ids(&v), [20, 10, 30]);
        assert!(proc_matches(&all[0], ""));
        assert!(proc_matches(&all[0], "30"));
        assert!(!proc_matches(&all[0], "3"));
        assert!(proc_matches(&all[2], "postgres"));
        assert!(proc_matches(&all[1], "www"));
        assert!(!proc_matches(&all[1], "sshd"));
    }

    #[test]
    fn filters_services() {
        let s = json!({ "name": "nginx", "active": "failed", "sub": "failed", "desc": "A high performance web server" });
        assert!(svc_matches(&s, "", SvcState::All));
        assert!(svc_matches(&s, "ngi", SvcState::Failed));
        assert!(svc_matches(&s, "web server", SvcState::All));
        assert!(!svc_matches(&s, "", SvcState::Active));
        assert!(!svc_matches(&s, "", SvcState::Inactive));
        assert!(!svc_matches(&s, "ssh", SvcState::All));
    }

    #[test]
    fn finds_servers() {
        let h = json!({ "name": "Web 1", "host": "10.0.0.5", "user": "deploy", "group": "Production" });
        assert!(host_matches(&h, ""));
        assert!(host_matches(&h, "web"));
        assert!(host_matches(&h, "10.0.0"));
        assert!(host_matches(&h, "deploy"));
        assert!(host_matches(&h, "prod"));
        assert!(!host_matches(&h, "staging"));
    }

    #[test]
    fn keeps_recent_samples() {
        let mut h = Vec::new();
        push_sample(&mut h, &json!({ "cpu": 12.5, "mem": { "total": 1000, "used": 250 } }));
        assert_eq!(h, vec![[12.5, 25.0]]);
        // A missing CPU (one /proc/stat read) or memory counts as 0.
        push_sample(&mut h, &json!({ "cpu": null, "mem": { "total": 0 } }));
        assert_eq!(h[1], [0.0, 0.0]);
        for i in 0..200 {
            push_sample(&mut h, &json!({ "cpu": i as f64, "mem": { "total": 100, "used": 1 } }));
        }
        assert_eq!(h.len(), HIST_MAX);
        assert_eq!(h.last(), Some(&[199.0, 1.0]));
        assert_eq!(h[0], [(200 - HIST_MAX) as f32, 1.0]);
    }

    #[test]
    fn sparkline_points() {
        let r = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 50.0));
        assert_eq!(spark_points(&[0.0, 50.0, 100.0], r, 3), vec![egui::pos2(0.0, 50.0), egui::pos2(50.0, 25.0), egui::pos2(100.0, 0.0)]);
        // Fewer samples than slots sit on the right; more keep only the newest.
        assert_eq!(spark_points(&[100.0], r, 3), vec![egui::pos2(100.0, 0.0)]);
        assert_eq!(spark_points(&[1.0, 2.0, 0.0, 150.0], r, 2), vec![egui::pos2(0.0, 50.0), egui::pos2(100.0, 0.0)]);
        assert!(spark_points(&[], r, 3).is_empty());
    }

    #[test]
    fn exec_errors() {
        assert_eq!(exec_error(&json!({ "code": 1, "stderr": " tail: cannot open 'x'\n" })), "tail: cannot open 'x'");
        assert_eq!(exec_error(&json!({ "code": 2, "stderr": "" })), "exit 2");
        assert_eq!(exec_error(&json!({ "code": null })), "exit ?");
    }
}
