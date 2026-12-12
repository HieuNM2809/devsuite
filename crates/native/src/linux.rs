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
                // Server row: icon, name, user@host underneath.
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 40.0), egui::Sense::click());
                if on {
                    ui.painter().rect_filled(rect, 6.0, p.sel);
                } else if resp.hovered() {
                    ui.painter().rect_filled(rect, 6.0, p.bg3);
                }
                crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(rect.left() + 16.0, rect.center().y), egui::vec2(18.0, 18.0)), "server", 18.0, if on { p.accent } else { p.fg2 });
                ui.painter().text(egui::pos2(rect.left() + 34.0, rect.top() + 12.0), egui::Align2::LEFT_CENTER, h["name"].as_str().unwrap_or(""), egui::FontId::proportional(13.0), p.fg);
                ui.painter().text(egui::pos2(rect.left() + 34.0, rect.top() + 28.0), egui::Align2::LEFT_CENTER, format!("{}@{}", h["user"].as_str().unwrap_or(""), h["host"].as_str().unwrap_or("")), egui::FontId::proportional(11.5), p.fg3);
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
            ui.add_space(6.0);
            ui.add_space(8.0);
            let Some(o) = self.overview.clone() else {
                if self.overview_req.is_some() {
                    ui.label(RichText::new(crate::i18n::t("Đang kết nối…")).color(p.fg2));
                } else if let Some(e) = self.error.clone() {
                    let red = Color32::from_rgb(0xcf, 0x22, 0x2e);
                    let mut retry = false;
                    egui::Frame::new().fill(crate::kit::mix(p.bg2, red, 0.07)).stroke(egui::Stroke::new(1.0, crate::kit::mix(p.border, red, 0.35))).corner_radius(10).inner_margin(egui::Margin::same(16)).show(ui, |ui| {
                        ui.set_max_width(720.0);
                        ui.horizontal_top(|ui| {
                            let (r, _) = ui.allocate_exact_size(egui::vec2(36.0, 36.0), egui::Sense::hover());
                            ui.painter().rect_filled(r, 9.0, crate::kit::mix(p.bg2, red, 0.15));
                            crate::icons::paint(ui, r, "alert", 18.0, red);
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

    fn header(&mut self, ui: &mut egui::Ui, p: &Palette, h: &Value, ctx: &egui::Context, actions: &mut Vec<crate::Action>) {
        ui.horizontal(|ui| {
            ui.label(RichText::new(h["name"].as_str().unwrap_or("")).family(crate::theme::bold()).size(14.5));
            ui.label(RichText::new(format!("{}@{}:{}", h["user"].as_str().unwrap_or(""), h["host"].as_str().unwrap_or(""), h["port"].as_u64().unwrap_or(22))).size(12.5).color(p.fg3));
            ui.add_space(12.0);
            // Tabs in the header row, underlined like the WebView app's.
            crate::kit::tabs(ui, p, &mut self.tab, &[(Tab::Overview, crate::i18n::t("Tổng quan")), (Tab::Processes, crate::i18n::t("Tiến trình")), (Tab::Services, crate::i18n::t("Dịch vụ")), (Tab::Network, crate::i18n::t("Mạng & Docker")), (Tab::Command, crate::i18n::t("Chạy lệnh"))]);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // Less used actions go in a menu so the tabs keep their room.
                let more = crate::kit::icon_btn(ui, p, "chevron-down", crate::i18n::t("Thêm"));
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
                if crate::kit::icon_btn(ui, p, "refresh", crate::i18n::t("Làm mới")).clicked() {
                    self.error = None;
                    self.load_overview(ctx);
                }
                if delete {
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
                if ui.add(crate::kit::primary("Terminal SSH", p)).on_hover_text(crate::i18n::t("Mở phiên ssh trong tab Terminal của DevSuite")).clicked() {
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
                    for t in ["PID", crate::i18n::t("Người dùng"), "CPU %", "MEM %", "RSS", crate::i18n::t("Lệnh"), ""] {
                        h.col(|ui| {
                            ui.label(RichText::new(t).family(crate::theme::semibold()).color(p.fg2));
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
                            if ui.small_button(crate::i18n::t("Dừng")).clicked() {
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
        ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text(crate::i18n::t("Lọc dịch vụ…")).desired_width(260.0));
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

fn meter(ui: &mut egui::Ui, p: &Palette, title: &str, pct: f32, detail: String) {
    egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(12).show(ui, |ui| {
        ui.set_width(220.0);
        ui.label(RichText::new(title.to_uppercase()).size(11.5).color(p.fg3));
        ui.label(RichText::new(format!("{pct:.0}%")).size(24.0).family(crate::theme::semibold()));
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
            meter(ui, p, "CPU", o["cpu"].as_f64().unwrap_or(0.0) as f32, format!("{} cores · load {}", o["ncpu"], load.join(" ")));
            meter(ui, p, crate::i18n::t("Bộ nhớ"), used as f32 * 100.0 / total as f32, format!("{} / {}", crate::onedrive::fmt_size(used), crate::onedrive::fmt_size(total)));
            let st = mem["swapTotal"].as_u64().unwrap_or(0);
            if st > 0 {
                let su = mem["swapUsed"].as_u64().unwrap_or(0);
                meter(ui, p, "Swap", su as f32 * 100.0 / st as f32, format!("{} / {}", crate::onedrive::fmt_size(su), crate::onedrive::fmt_size(st)));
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

fn network_ui(ui: &mut egui::Ui, p: &Palette, o: &Value) {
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
                        ui.label(d["status"].as_str().unwrap_or(""));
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
}

fn fmt_uptime(s: f64) -> String {
    let s = s as u64;
    let (d, h, m) = (s / 86400, s % 86400 / 3600, s % 3600 / 60);
    if d > 0 { format!("{d}d {h}h") } else if h > 0 { format!("{h}h {m}m") } else { format!("{m}m") }
}
