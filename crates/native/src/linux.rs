//! Linux, native: SSH hosts, a live overview (CPU, memory, disks, processes, services, Docker,
//! ports), running a command, and service start/stop/restart. Uses the in-process backend.

use crate::backend::{self, Pending};
use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText};
use egui_extras::{Column, TableBuilder};
use serde_json::{json, Value};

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
            match r {
                Ok(v) => {
                    self.overview = Some(v);
                    self.error = None;
                }
                Err(e) => self.error = Some(e),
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
                Err(e) => self.cmd_out = Some(json!({ "code": -1, "stdout": "", "stderr": e })),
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
    }

    fn run(&mut self, ctx: &egui::Context, cmd: String, sudo: bool) {
        if let Some(id) = &self.selected {
            self.tab = Tab::Command;
            self.cmd = cmd.clone();
            self.cmd_out = None;
            self.cmd_req = Some(backend::post(ctx, "/linux/exec", json!({ "id": id, "cmd": cmd, "sudo": sudo })));
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);

        // Host list
        egui::Panel::left("linux-hosts").resizable(true).default_size(230.0).frame(egui::Frame::new().fill(p.panel).inner_margin(10)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Servers").strong().size(15.0));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("+ Add").clicked() {
                        self.form = Some(Form { port: "22".into(), ..Default::default() });
                    }
                });
            });
            ui.add_space(6.0);
            if self.hosts.is_empty() && self.hosts_req.is_none() {
                ui.label(RichText::new("No servers yet. Add one to see its CPU, memory, disks and services.").color(p.fg2));
            }
            let mut pick = None;
            let mut last_group = String::new();
            for h in &self.hosts {
                let group = h["group"].as_str().unwrap_or("").to_string();
                if group != last_group && !group.is_empty() {
                    ui.add_space(4.0);
                    ui.label(RichText::new(group.to_uppercase()).size(11.0).color(p.fg3));
                    last_group = group;
                }
                let id = h["id"].as_str().unwrap_or("");
                let on = self.selected.as_deref() == Some(id);
                let resp = ui.add_sized(
                    [ui.available_width(), 44.0],
                    egui::Button::new(
                        RichText::new(format!("{}\n{}@{}", h["name"].as_str().unwrap_or(""), h["user"].as_str().unwrap_or(""), h["host"].as_str().unwrap_or(""))).size(12.5),
                    )
                    .fill(if on { p.sel } else { Color32::TRANSPARENT })
                    .wrap_mode(egui::TextWrapMode::Truncate)
                    .stroke(egui::Stroke::NONE),
                );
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
                    ui.label(RichText::new(e).color(Color32::from_rgb(0xcf, 0x22, 0x2e)));
                }
                return;
            }
            let Some(h) = self.host().cloned() else {
                ui.centered_and_justified(|ui| ui.label(RichText::new("Pick or add a server.").color(p.fg2)));
                return;
            };
            self.header(ui, p, &h, &ctx);
            if let Some(e) = &self.error {
                ui.label(RichText::new(e).color(Color32::from_rgb(0xcf, 0x22, 0x2e)));
            }
            if let Some(n) = &self.note {
                ui.label(RichText::new(n).color(p.fg2));
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                for (t, l) in [(Tab::Overview, "Overview"), (Tab::Processes, "Processes"), (Tab::Services, "Services"), (Tab::Network, "Network & Docker"), (Tab::Command, "Run command")] {
                    ui.selectable_value(&mut self.tab, t, l);
                }
            });
            ui.add_space(6.0);
            let Some(o) = self.overview.clone() else {
                if self.overview_req.is_some() {
                    ui.label(RichText::new("Connecting…").color(p.fg2));
                } else if self.error.is_some() && ui.button("Retry").clicked() {
                    self.error = None;
                    self.load_overview(&ctx);
                }
                if self.tab == Tab::Command {
                    self.command_ui(ui, p, &ctx);
                }
                return;
            };
            match self.tab {
                Tab::Overview => overview_ui(ui, p, &o),
                Tab::Processes => self.processes_ui(ui, p, &o, &ctx),
                Tab::Services => self.services_ui(ui, p, &o, &ctx),
                Tab::Network => network_ui(ui, p, &o),
                Tab::Command => self.command_ui(ui, p, &ctx),
            }
        });
    }

    fn header(&mut self, ui: &mut egui::Ui, p: &Palette, h: &Value, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            ui.label(RichText::new(h["name"].as_str().unwrap_or("")).strong().size(18.0));
            if let Some(o) = &self.overview {
                ui.label(RichText::new(format!("{} · {} · up {}", o["os"].as_str().unwrap_or(""), o["kernel"].as_str().unwrap_or(""), fmt_uptime(o["uptime"].as_f64().unwrap_or(0.0)))).color(p.fg2));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Delete").clicked() {
                    if let Some(id) = self.selected.take() {
                        let _ = backend::post(ctx, "/linux/hosts/delete", json!({ "id": id }));
                        self.overview = None;
                        self.hosts.retain(|x| x["id"] != id.as_str());
                    }
                }
                if ui.button("Edit").clicked() {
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
                if ui.button("SSH in terminal").on_hover_text("Open ssh in Windows Terminal").clicked() {
                    let target = format!("{}@{}", h["user"].as_str().unwrap_or(""), h["host"].as_str().unwrap_or(""));
                    let port = h["port"].as_u64().unwrap_or(22).to_string();
                    let wt = std::process::Command::new("wt.exe").args(["ssh", "-p", &port, &target]).spawn();
                    if wt.is_err() {
                        let _ = std::process::Command::new("cmd.exe").args(["/c", "start", "ssh", "-p", &port, &target]).spawn();
                    }
                }
                if ui.button(if self.overview_req.is_some() { "…" } else { "↻" }).on_hover_text("Refresh").clicked() {
                    self.error = None;
                    self.load_overview(ctx);
                }
                ui.checkbox(&mut self.auto, "Auto 5s");
            });
        });
    }

    fn processes_ui(&mut self, ui: &mut egui::Ui, p: &Palette, o: &Value, ctx: &egui::Context) {
        let procs = o["processes"].as_array().cloned().unwrap_or_default();
        let mut kill = None;
        card(ui, p, |ui| {
            TableBuilder::new(ui)
                .striped(true)
                .column(Column::exact(70.0))
                .column(Column::exact(100.0))
                .column(Column::exact(70.0))
                .column(Column::exact(70.0))
                .column(Column::exact(90.0))
                .column(Column::remainder().clip(true))
                .column(Column::exact(60.0))
                .header(28.0, |mut h| {
                    for t in ["PID", "User", "CPU %", "MEM %", "RSS", "Command", ""] {
                        h.col(|ui| {
                            ui.label(RichText::new(t).strong().color(p.fg2));
                        });
                    }
                })
                .body(|body| {
                    body.rows(30.0, procs.len(), |mut row| {
                        let x = &procs[row.index()];
                        row.col(|ui| {
                            ui.label(x["pid"].to_string());
                        });
                        row.col(|ui| {
                            ui.label(x["user"].as_str().unwrap_or(""));
                        });
                        row.col(|ui| {
                            ui.label(format!("{:.1}", x["cpu"].as_f64().unwrap_or(0.0)));
                        });
                        row.col(|ui| {
                            ui.label(format!("{:.1}", x["mem"].as_f64().unwrap_or(0.0)));
                        });
                        row.col(|ui| {
                            ui.label(crate::onedrive::fmt_size(x["rss"].as_u64().unwrap_or(0)));
                        });
                        row.col(|ui| {
                            ui.label(RichText::new(x["cmd"].as_str().unwrap_or("")).monospace());
                        });
                        row.col(|ui| {
                            if ui.small_button("Kill").clicked() {
                                kill = x["pid"].as_u64();
                            }
                        });
                    });
                });
        });
        if let Some(pid) = kill {
            self.run(ctx, format!("kill {pid}"), true);
        }
    }

    fn services_ui(&mut self, ui: &mut egui::Ui, p: &Palette, o: &Value, ctx: &egui::Context) {
        let all = o["services"].as_array().cloned().unwrap_or_default();
        ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text("🔍  Filter services…").desired_width(260.0));
        let f = self.filter.to_lowercase();
        let svcs: Vec<&Value> = all.iter().filter(|s| f.is_empty() || s["name"].as_str().unwrap_or("").to_lowercase().contains(&f)).collect();
        let mut act: Option<(String, &str)> = None;
        card(ui, p, |ui| {
            TableBuilder::new(ui)
                .striped(true)
                .column(Column::exact(230.0).clip(true))
                .column(Column::exact(90.0))
                .column(Column::exact(90.0))
                .column(Column::remainder().clip(true))
                .column(Column::exact(200.0))
                .header(28.0, |mut h| {
                    for t in ["Service", "Active", "State", "Description", ""] {
                        h.col(|ui| {
                            ui.label(RichText::new(t).strong().color(p.fg2));
                        });
                    }
                })
                .body(|body| {
                    body.rows(30.0, svcs.len(), |mut row| {
                        let s = svcs[row.index()];
                        let name = s["name"].as_str().unwrap_or("").to_string();
                        let active = s["active"].as_str().unwrap_or("");
                        row.col(|ui| {
                            ui.label(RichText::new(&name).strong());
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
                            ui.label(s["sub"].as_str().unwrap_or(""));
                        });
                        row.col(|ui| {
                            ui.label(RichText::new(s["desc"].as_str().unwrap_or("")).color(p.fg2));
                        });
                        row.col(|ui| {
                            ui.horizontal(|ui| {
                                for a in ["start", "stop", "restart", "status"] {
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
            let cmd = if a == "status" { format!("systemctl status {name} --no-pager -n 30") } else { format!("systemctl {a} {name}") };
            self.run(ctx, cmd, a != "status");
        }
    }

    fn command_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        let mut go = false;
        ui.horizontal(|ui| {
            let r = ui.add(egui::TextEdit::singleline(&mut self.cmd).hint_text("Command, e.g. df -h").font(egui::TextStyle::Monospace).desired_width(ui.available_width() - 170.0));
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                go = true;
            }
            ui.checkbox(&mut self.sudo, "sudo");
            if ui.add_enabled(self.cmd_req.is_none(), egui::Button::new("Run")).clicked() {
                go = true;
            }
        });
        if go && !self.cmd.trim().is_empty() {
            let (c, s) = (self.cmd.clone(), self.sudo);
            self.run(ctx, c, s);
        }
        ui.add_space(6.0);
        if self.cmd_req.is_some() {
            ui.label(RichText::new("Running…").color(p.fg2));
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
}

fn form_ui(ui: &mut egui::Ui, p: &Palette, f: &mut Form, save: &mut bool, close: &mut bool, busy: bool) {
    ui.label(RichText::new(if f.id.is_empty() { "Add server" } else { "Edit server" }).strong().size(18.0));
    ui.add_space(8.0);
    card(ui, p, |ui| {
        egui::Grid::new("linux-form").num_columns(2).spacing([14.0, 10.0]).show(ui, |ui| {
            let w = 320.0;
            ui.label("Name");
            ui.add(egui::TextEdit::singleline(&mut f.name).hint_text("optional").desired_width(w));
            ui.end_row();
            ui.label("Host");
            ui.add(egui::TextEdit::singleline(&mut f.host).hint_text("10.0.0.5 or example.com").desired_width(w));
            ui.end_row();
            ui.label("Port");
            ui.add(egui::TextEdit::singleline(&mut f.port).desired_width(80.0));
            ui.end_row();
            ui.label("User");
            ui.add(egui::TextEdit::singleline(&mut f.user).desired_width(w));
            ui.end_row();
            ui.label("Sign in with");
            ui.horizontal(|ui| {
                ui.radio_value(&mut f.key, false, "Password");
                ui.radio_value(&mut f.key, true, "Private key");
            });
            ui.end_row();
            if f.key {
                ui.label("Key file");
                ui.add(egui::TextEdit::singleline(&mut f.key_path).hint_text("C:\\Users\\me\\.ssh\\id_ed25519").desired_width(w));
                ui.end_row();
            }
            ui.label(if f.key { "Passphrase" } else { "Password" });
            ui.add(egui::TextEdit::singleline(&mut f.secret).password(true).hint_text(if f.has_secret { "saved (leave empty to keep)" } else { "" }).desired_width(w));
            ui.end_row();
            ui.label("Group");
            ui.add(egui::TextEdit::singleline(&mut f.group).hint_text("optional, e.g. Production").desired_width(w));
            ui.end_row();
        });
        ui.label(RichText::new("The password is encrypted with Windows (DPAPI): only your Windows account can read it.").size(12.0).color(p.fg3));
    });
    ui.horizontal(|ui| {
        if ui.add_enabled(!busy, egui::Button::new(RichText::new("Save").color(Color32::WHITE)).fill(p.accent)).clicked() {
            *save = true;
        }
        if ui.button("Cancel").clicked() {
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

fn meter(ui: &mut egui::Ui, p: &Palette, title: &str, pct: f32, detail: String) {
    egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(12).show(ui, |ui| {
        ui.set_width(220.0);
        ui.label(RichText::new(title).color(p.fg2));
        ui.label(RichText::new(format!("{pct:.0}%")).size(26.0).strong());
        let color = if pct > 90.0 { Color32::from_rgb(0xcf, 0x22, 0x2e) } else if pct > 70.0 { Color32::from_rgb(0xd2, 0x99, 0x22) } else { p.accent };
        ui.add(egui::ProgressBar::new(pct / 100.0).fill(color).desired_height(6.0));
        ui.label(RichText::new(detail).size(12.0).color(p.fg3));
    });
}

fn overview_ui(ui: &mut egui::Ui, p: &Palette, o: &Value) {
    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        let mem = &o["mem"];
        let total = mem["total"].as_u64().unwrap_or(1).max(1);
        let used = mem["used"].as_u64().unwrap_or(0);
        let load: Vec<String> = o["load"].as_array().map(|a| a.iter().map(|x| format!("{:.2}", x.as_f64().unwrap_or(0.0))).collect()).unwrap_or_default();
        ui.horizontal_wrapped(|ui| {
            meter(ui, p, "CPU", o["cpu"].as_f64().unwrap_or(0.0) as f32, format!("{} cores · load {}", o["ncpu"], load.join(" ")));
            meter(ui, p, "Memory", used as f32 * 100.0 / total as f32, format!("{} of {}", crate::onedrive::fmt_size(used), crate::onedrive::fmt_size(total)));
            let st = mem["swapTotal"].as_u64().unwrap_or(0);
            if st > 0 {
                let su = mem["swapUsed"].as_u64().unwrap_or(0);
                meter(ui, p, "Swap", su as f32 * 100.0 / st as f32, format!("{} of {}", crate::onedrive::fmt_size(su), crate::onedrive::fmt_size(st)));
            }
        });
        ui.add_space(8.0);
        ui.label(RichText::new("Disks").strong());
        card(ui, p, |ui| {
            for d in o["disks"].as_array().cloned().unwrap_or_default() {
                let pct = d["pct"].as_u64().unwrap_or(0) as f32;
                ui.horizontal(|ui| {
                    ui.add_sized([180.0, 20.0], egui::Label::new(RichText::new(d["mount"].as_str().unwrap_or("")).strong()).truncate());
                    let color = if pct > 90.0 { Color32::from_rgb(0xcf, 0x22, 0x2e) } else if pct > 75.0 { Color32::from_rgb(0xd2, 0x99, 0x22) } else { p.accent };
                    ui.add(egui::ProgressBar::new(pct / 100.0).fill(color).desired_width(260.0).desired_height(8.0));
                    ui.label(RichText::new(format!(
                        "{pct:.0}% · {} free of {} · {}",
                        crate::onedrive::fmt_size(d["avail"].as_u64().unwrap_or(0)),
                        crate::onedrive::fmt_size(d["size"].as_u64().unwrap_or(0)),
                        d["type"].as_str().unwrap_or("")
                    ))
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
            ui.label(RichText::new("Signed in").strong());
            card(ui, p, |ui| {
                for u in users {
                    ui.label(RichText::new(u).monospace());
                }
            });
        }
    });
}

fn network_ui(ui: &mut egui::Ui, p: &Palette, o: &Value) {
    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        ui.label(RichText::new("Interfaces").strong());
        card(ui, p, |ui| {
            for n in o["net"].as_array().cloned().unwrap_or_default() {
                let addrs: Vec<String> = n["addrs"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
                ui.horizontal(|ui| {
                    ui.add_sized([120.0, 20.0], egui::Label::new(RichText::new(n["iface"].as_str().unwrap_or("")).strong()));
                    ui.add_sized([70.0, 20.0], egui::Label::new(RichText::new(n["state"].as_str().unwrap_or("")).color(p.fg2)));
                    ui.label(RichText::new(addrs.join("  ")).monospace());
                });
            }
        });
        let docker = o["docker"].as_array().cloned().unwrap_or_default();
        if !docker.is_empty() {
            ui.label(RichText::new("Docker containers").strong());
            card(ui, p, |ui| {
                for d in docker {
                    ui.horizontal(|ui| {
                        ui.add_sized([200.0, 20.0], egui::Label::new(RichText::new(d["name"].as_str().unwrap_or("")).strong()).truncate());
                        ui.add_sized([260.0, 20.0], egui::Label::new(RichText::new(d["image"].as_str().unwrap_or("")).color(p.fg2)).truncate());
                        ui.label(d["status"].as_str().unwrap_or(""));
                    });
                }
            });
        }
        ui.label(RichText::new("Listening ports").strong());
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
}

fn fmt_uptime(s: f64) -> String {
    let s = s as u64;
    let (d, h, m) = (s / 86400, s % 86400 / 3600, s % 3600 / 60);
    if d > 0 { format!("{d}d {h}h") } else if h > 0 { format!("{h}h {m}m") } else { format!("{m}m") }
}
