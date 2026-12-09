//! Database, native: the Strata engine (MySQL, PostgreSQL, SQLite, MongoDB, Redis, Elasticsearch)
//! with saved connections, a database/object tree, table data (filter, sort, pages), structure
//! and DDL, and SQL query tabs with result grids. Same connection profiles as the Strata app.

use crate::backend::{self, Pending};
use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText};
use egui_extras::{Column, TableBuilder};
use serde_json::{json, Value};
use std::collections::HashMap;

const KINDS: [&str; 6] = ["mysql", "postgres", "sqlite", "mongodb", "redis", "elasticsearch"];

fn enc(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

fn red() -> Color32 {
    Color32::from_rgb(0xcf, 0x22, 0x2e)
}

fn kind_color(kind: &str) -> Color32 {
    match kind {
        "mysql" => Color32::from_rgb(0x00, 0x75, 0x8f),
        "postgres" => Color32::from_rgb(0x33, 0x67, 0x91),
        "sqlite" => Color32::from_rgb(0x44, 0x88, 0xcc),
        "mongodb" => Color32::from_rgb(0x47, 0xa2, 0x48),
        "redis" => Color32::from_rgb(0xd8, 0x2c, 0x20),
        _ => Color32::from_rgb(0xf0, 0xa0, 0x30),
    }
}

/// One node of the tree: a database and its objects (loaded when expanded).
#[derive(Default)]
struct DbNode {
    objects: Option<Vec<Value>>,
    req: Option<Pending>,
    error: Option<String>,
}

#[derive(Default)]
struct ConnNode {
    dbs: Option<Vec<Value>>,
    req: Option<Pending>,
    error: Option<String>,
    db_nodes: HashMap<String, DbNode>,
}

#[derive(Clone, Copy, PartialEq)]
enum TableView {
    Data,
    Structure,
    Ddl,
}

enum TabKind {
    Table {
        db: String,
        schema: Option<String>,
        name: String,
        view: TableView,
        page: u64,
        filter: String,
        sort: Option<(String, bool)>,
        data: Option<Value>,
        data_req: Option<Pending>,
        structure: Option<Value>,
        structure_req: Option<Pending>,
        ddl: Option<String>,
        ddl_req: Option<Pending>,
    },
    Query {
        db: Option<String>,
        sql: String,
        results: Option<Value>,
        req: Option<Pending>,
        result_idx: usize,
    },
}

struct Tab {
    conn: String,
    title: String,
    kind: TabKind,
    error: Option<String>,
}

#[derive(Clone, Default)]
struct Form {
    raw: Value,
    name: String,
    kind: String,
    host: String,
    port: String,
    user: String,
    password: String,
    database: String,
    file: String,
    tls: bool,
    group: String,
    test: Option<String>,
}

pub struct Database {
    conns: Vec<Value>,
    conns_req: Option<Pending>,
    nodes: HashMap<String, ConnNode>,
    tabs: Vec<Tab>,
    active: usize,
    form: Option<Form>,
    form_req: Option<(bool, Pending)>,
    error: Option<String>,
    filter: String,
    /// Test switch DEVSUITE_NATIVE_DB_OPEN=<db>/<table>[;<sql>]: on the first connection, opens a
    /// query tab running <sql> and the table.
    demo: Option<String>,
}

impl Database {
    pub fn new(ctx: &egui::Context) -> Self {
        Self {
            conns: vec![],
            conns_req: Some(backend::get(ctx, "strata:/connections")),
            nodes: HashMap::new(),
            tabs: vec![],
            active: 0,
            form: None,
            form_req: None,
            error: None,
            filter: String::new(),
            demo: std::env::var("DEVSUITE_NATIVE_DB_OPEN").ok(),
        }
    }

    fn conn(&self, id: &str) -> Option<&Value> {
        self.conns.iter().find(|c| c["id"] == id)
    }

    fn load_dbs(&mut self, ctx: &egui::Context, id: &str) {
        let n = self.nodes.entry(id.to_string()).or_default();
        n.error = None;
        n.req = Some(backend::get(ctx, &format!("strata:/connections/{}/databases", enc(id))));
    }

    fn load_objects(&mut self, ctx: &egui::Context, id: &str, db: &str) {
        let n = self.nodes.entry(id.to_string()).or_default().db_nodes.entry(db.to_string()).or_default();
        n.error = None;
        n.req = Some(backend::get(ctx, &format!("strata:/connections/{}/objects?db={}", enc(id), enc(db))));
    }

    fn open_table(&mut self, ctx: &egui::Context, conn: &str, db: &str, o: &Value) {
        let name = o["name"].as_str().unwrap_or("").to_string();
        let schema = o["schema"].as_str().map(str::to_string);
        if let Some(i) = self.tabs.iter().position(|t| t.conn == conn && matches!(&t.kind, TabKind::Table { db: d, name: n, schema: s, .. } if d == db && *n == name && *s == schema)) {
            self.active = i;
            return;
        }
        let mut t = Tab {
            conn: conn.to_string(),
            title: name.clone(),
            kind: TabKind::Table {
                db: db.to_string(),
                schema,
                name,
                view: TableView::Data,
                page: 0,
                filter: String::new(),
                sort: None,
                data: None,
                data_req: None,
                structure: None,
                structure_req: None,
                ddl: None,
                ddl_req: None,
            },
            error: None,
        };
        load_data(ctx, &mut t);
        self.tabs.push(t);
        self.active = self.tabs.len() - 1;
    }

    fn new_query(&mut self, conn: &str, db: Option<String>) {
        let n = self.tabs.iter().filter(|t| matches!(t.kind, TabKind::Query { .. })).count() + 1;
        let cname = self.conn(conn).and_then(|c| c["name"].as_str()).unwrap_or("").to_string();
        self.tabs.push(Tab {
            conn: conn.to_string(),
            title: format!("Query {n} · {cname}"),
            kind: TabKind::Query { db, sql: String::new(), results: None, req: None, result_idx: 0 },
            error: None,
        });
        self.active = self.tabs.len() - 1;
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(r) = self.conns_req.as_ref().and_then(Pending::poll) {
            self.conns_req = None;
            match r {
                Ok(v) => {
                    self.conns = v.as_array().cloned().unwrap_or_default();
                    let first = self.conns.first().and_then(|c| c["id"].as_str()).map(str::to_string);
                    if let (Some(demo), Some(id)) = (self.demo.take(), first) {
                        let (target, sql) = match demo.split_once(';') {
                            Some((a, b)) => (a.to_string(), Some(b.to_string())),
                            None => (demo.clone(), None),
                        };
                        if let Some((db, table)) = target.split_once('/') {
                            self.load_dbs(ctx, &id);
                            self.load_objects(ctx, &id, db);
                            self.open_table(ctx, &id, db, &json!({ "name": table }));
                            if let Some(q) = sql {
                                self.new_query(&id, Some(db.to_string()));
                                if let Some(TabKind::Query { sql, req, .. }) = self.tabs.last_mut().map(|t| &mut t.kind) {
                                    *sql = q.clone();
                                    *req = Some(backend::post(ctx, &format!("strata:/connections/{}/execute", enc(&id)), json!({ "db": db, "query": q })));
                                }
                            }
                        }
                    }
                }
                Err(e) => self.error = Some(e),
            }
        }
        for n in self.nodes.values_mut() {
            if let Some(r) = n.req.as_ref().and_then(Pending::poll) {
                n.req = None;
                match r {
                    Ok(v) => n.dbs = Some(v.as_array().cloned().unwrap_or_default()),
                    Err(e) => n.error = Some(e),
                }
            }
            for d in n.db_nodes.values_mut() {
                if let Some(r) = d.req.as_ref().and_then(Pending::poll) {
                    d.req = None;
                    match r {
                        Ok(v) => d.objects = Some(v.as_array().cloned().unwrap_or_default()),
                        Err(e) => d.error = Some(e),
                    }
                }
            }
        }
        for t in &mut self.tabs {
            let mut err = None;
            match &mut t.kind {
                TabKind::Table { data, data_req, structure, structure_req, ddl, ddl_req, .. } => {
                    if let Some(r) = data_req.as_ref().and_then(Pending::poll) {
                        *data_req = None;
                        match r {
                            Ok(v) => *data = Some(v),
                            Err(e) => err = Some(e),
                        }
                    }
                    if let Some(r) = structure_req.as_ref().and_then(Pending::poll) {
                        *structure_req = None;
                        match r {
                            Ok(v) => *structure = Some(v),
                            Err(e) => err = Some(e),
                        }
                    }
                    if let Some(r) = ddl_req.as_ref().and_then(Pending::poll) {
                        *ddl_req = None;
                        match r {
                            Ok(v) => *ddl = Some(v["ddl"].as_str().unwrap_or("").to_string()),
                            Err(e) => err = Some(e),
                        }
                    }
                }
                TabKind::Query { results, req, result_idx, .. } => {
                    if let Some(r) = req.as_ref().and_then(Pending::poll) {
                        *req = None;
                        match r {
                            Ok(v) => {
                                *results = Some(v);
                                *result_idx = 0;
                            }
                            Err(e) => err = Some(e),
                        }
                    }
                }
            }
            if let Some(e) = err {
                t.error = Some(e);
            }
        }
        if let Some((save, r)) = self.form_req.as_ref().and_then(|(s, p)| p.poll().map(|r| (*s, r))) {
            self.form_req = None;
            match (save, r) {
                (true, Ok(_)) => {
                    self.form = None;
                    self.conns_req = Some(backend::get(ctx, "strata:/connections"));
                }
                (false, Ok(v)) => {
                    if let Some(f) = self.form.as_mut() {
                        f.test = Some(format!("Connected: {} ({} ms)", v["server"]["version"].as_str().unwrap_or(""), v["elapsed_ms"]));
                    }
                }
                (_, Err(e)) => {
                    if let Some(f) = self.form.as_mut() {
                        f.test = Some(format!("Failed: {e}"));
                    }
                }
            }
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        egui::Panel::left("db-tree").resizable(true).default_size(270.0).frame(egui::Frame::new().fill(p.panel).inner_margin(8)).show(ui, |ui| self.tree_ui(ui, p, &ctx));
        egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg)).show(ui, |ui| {
            if self.form.is_some() {
                self.form_ui(ui, p, &ctx);
                return;
            }
            self.tabs_ui(ui, p, &ctx);
        });
    }

    fn tree_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Connections").strong().size(15.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("+ New").clicked() {
                    self.form = Some(Form { kind: "mysql".into(), port: "3306".into(), host: "127.0.0.1".into(), ..Default::default() });
                }
            });
        });
        ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text("🔍  Filter tables…").desired_width(f32::INFINITY));
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(red()));
        }
        let f = self.filter.to_lowercase();
        let mut actions: Vec<TreeAct> = vec![];
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for c in &self.conns {
                let id = c["id"].as_str().unwrap_or("").to_string();
                let kind = c["kind"].as_str().unwrap_or("");
                let node = self.nodes.get(&id);
                let head = egui::CollapsingHeader::new(RichText::new(format!("● {}", c["name"].as_str().unwrap_or(""))).color(kind_color(kind)).strong())
                    .id_salt(&id)
                    .default_open(false)
                    .show(ui, |ui| {
                        let Some(node) = node else {
                            ui.spinner();
                            return;
                        };
                        if let Some(e) = &node.error {
                            ui.label(RichText::new(e).size(12.0).color(red()));
                            if ui.small_button("Retry").clicked() {
                                actions.push(TreeAct::LoadDbs(id.clone()));
                            }
                        }
                        let Some(dbs) = &node.dbs else {
                            if node.error.is_none() {
                                ui.spinner();
                            }
                            return;
                        };
                        for d in dbs {
                            let db = d["name"].as_str().unwrap_or("").to_string();
                            let dn = node.db_nodes.get(&db);
                            let r = egui::CollapsingHeader::new(RichText::new(format!("🗄 {db}"))).id_salt((&id, &db)).show(ui, |ui| {
                                let Some(dn) = dn else {
                                    ui.spinner();
                                    return;
                                };
                                if let Some(e) = &dn.error {
                                    ui.label(RichText::new(e).size(12.0).color(red()));
                                }
                                let Some(objs) = &dn.objects else {
                                    if dn.error.is_none() {
                                        ui.spinner();
                                    }
                                    return;
                                };
                                let mut shown = 0;
                                for o in objs {
                                    let name = o["name"].as_str().unwrap_or("");
                                    if !f.is_empty() && !name.to_lowercase().contains(&f) {
                                        continue;
                                    }
                                    shown += 1;
                                    let kind = o["kind"].as_str().unwrap_or("table");
                                    let icon = match kind {
                                        "view" => "👁",
                                        "function" | "procedure" => "ƒ",
                                        "collection" => "▤",
                                        _ => "▦",
                                    };
                                    let label = match o["schema"].as_str() {
                                        Some(s) if !s.is_empty() && s != "public" => format!("{icon} {s}.{name}"),
                                        _ => format!("{icon} {name}"),
                                    };
                                    let r = ui.selectable_label(false, label);
                                    let r = if let Some(rows) = o["rows"].as_u64() { r.on_hover_text(format!("{kind} · ~{rows} rows")) } else { r };
                                    if r.clicked() {
                                        actions.push(TreeAct::OpenTable(id.clone(), db.clone(), o.clone()));
                                    }
                                }
                                if shown == 0 {
                                    ui.label(RichText::new("No objects").size(12.0).color(p.fg3));
                                }
                            });
                            if r.header_response.clicked() && dn.is_none_or(|x| x.objects.is_none() && x.req.is_none()) {
                                actions.push(TreeAct::LoadObjects(id.clone(), db.clone()));
                            }
                            r.header_response.context_menu(|ui| {
                                if ui.button("New query here").clicked() {
                                    actions.push(TreeAct::Query(id.clone(), Some(db.clone())));
                                    ui.close();
                                }
                                if ui.button("Refresh").clicked() {
                                    actions.push(TreeAct::LoadObjects(id.clone(), db.clone()));
                                    ui.close();
                                }
                            });
                        }
                    });
                if head.header_response.clicked() && node.is_none_or(|n| n.dbs.is_none() && n.req.is_none()) {
                    actions.push(TreeAct::LoadDbs(id.clone()));
                }
                head.header_response.context_menu(|ui| {
                    if ui.button("New query").clicked() {
                        actions.push(TreeAct::Query(id.clone(), None));
                        ui.close();
                    }
                    if ui.button("Refresh").clicked() {
                        actions.push(TreeAct::LoadDbs(id.clone()));
                        ui.close();
                    }
                    if ui.button("Edit connection").clicked() {
                        actions.push(TreeAct::Edit(c.clone()));
                        ui.close();
                    }
                    if ui.button("Close connection").clicked() {
                        actions.push(TreeAct::Close(id.clone()));
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Delete connection").clicked() {
                        actions.push(TreeAct::Delete(id.clone()));
                        ui.close();
                    }
                });
            }
            if self.conns.is_empty() && self.conns_req.is_none() {
                ui.label(RichText::new("No connections yet.").color(p.fg2));
            }
        });
        for a in actions {
            match a {
                TreeAct::LoadDbs(id) => self.load_dbs(ctx, &id),
                TreeAct::LoadObjects(id, db) => self.load_objects(ctx, &id, &db),
                TreeAct::OpenTable(id, db, o) => self.open_table(ctx, &id, &db, &o),
                TreeAct::Query(id, db) => self.new_query(&id, db),
                TreeAct::Edit(c) => self.form = Some(form_from(&c)),
                TreeAct::Close(id) => {
                    let _ = backend::post(ctx, &format!("strata:/connections/{}/close", enc(&id)), json!({}));
                    self.nodes.remove(&id);
                }
                TreeAct::Delete(id) => {
                    let _ = backend::call(ctx, "DELETE", &format!("strata:/connections/{}", enc(&id)), None);
                    self.nodes.remove(&id);
                    self.tabs.retain(|t| t.conn != id);
                    self.active = self.active.min(self.tabs.len().saturating_sub(1));
                    self.conns.retain(|c| c["id"] != id.as_str());
                }
            }
        }
    }

    fn tabs_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        if self.tabs.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() / 2.0 - 40.0);
                ui.label(RichText::new("Open a table from the tree, or right-click a connection → New query.").color(p.fg2));
                if let Some(c) = self.conns.first().and_then(|c| c["id"].as_str()).map(str::to_string) {
                    if ui.button("New query").clicked() {
                        self.new_query(&c, None);
                    }
                }
            });
            return;
        }
        let mut close = None;
        egui::Frame::new().fill(p.panel).inner_margin(egui::Margin::symmetric(8, 5)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::horizontal().id_salt("db-tabs").show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (i, t) in self.tabs.iter().enumerate() {
                        let on = i == self.active;
                        let icon = if matches!(t.kind, TabKind::Query { .. }) { "⌨" } else { "▦" };
                        let b = ui.add(egui::Button::new(format!("{icon} {}", t.title)).fill(if on { p.bg } else { Color32::TRANSPARENT }).stroke(if on { egui::Stroke::new(1.0, p.border) } else { egui::Stroke::NONE }));
                        if b.clicked() {
                            self.active = i;
                        }
                        if b.middle_clicked() {
                            close = Some(i);
                        }
                        if on && ui.small_button("✕").clicked() {
                            close = Some(i);
                        }
                    }
                });
            });
        });
        if let Some(i) = close {
            self.tabs.remove(i);
            self.active = self.active.min(self.tabs.len().saturating_sub(1));
            return;
        }
        let i = self.active.min(self.tabs.len() - 1);
        let tab = &mut self.tabs[i];
        egui::Frame::new().inner_margin(10).show(ui, |ui| {
            if let Some(e) = tab.error.clone() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(e).color(red()));
                    if ui.small_button("✕").clicked() {
                        tab.error = None;
                    }
                });
            }
            if matches!(tab.kind, TabKind::Table { .. }) {
                table_tab_ui(ui, p, ctx, tab);
            } else {
                query_tab_ui(ui, p, ctx, tab);
            }
        });
    }

    fn form_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        let busy = self.form_req.is_some();
        let f = self.form.as_mut().unwrap();
        let mut save = false;
        let mut test = false;
        let mut cancel = false;
        egui::Frame::new().inner_margin(20).show(ui, |ui| {
            ui.label(RichText::new(if f.raw["id"].as_str().unwrap_or("").is_empty() { "New connection" } else { "Edit connection" }).strong().size(18.0));
            ui.add_space(8.0);
            egui::Grid::new("db-form").num_columns(2).spacing([14.0, 10.0]).show(ui, |ui| {
                let w = 340.0;
                ui.label("Name");
                ui.add(egui::TextEdit::singleline(&mut f.name).desired_width(w));
                ui.end_row();
                ui.label("Type");
                let before = f.kind.clone();
                egui::ComboBox::from_id_salt("db-kind").selected_text(&f.kind).show_ui(ui, |ui| {
                    for k in KINDS {
                        ui.selectable_value(&mut f.kind, k.to_string(), k);
                    }
                });
                if before != f.kind {
                    f.port = match f.kind.as_str() {
                        "mysql" => "3306",
                        "postgres" => "5432",
                        "mongodb" => "27017",
                        "redis" => "6379",
                        "elasticsearch" => "9200",
                        _ => "",
                    }
                    .into();
                }
                ui.end_row();
                if f.kind == "sqlite" {
                    ui.label("File");
                    ui.add(egui::TextEdit::singleline(&mut f.file).hint_text("D:\\data\\app.db").desired_width(w));
                    ui.end_row();
                } else {
                    ui.label("Host");
                    ui.add(egui::TextEdit::singleline(&mut f.host).desired_width(w));
                    ui.end_row();
                    ui.label("Port");
                    ui.add(egui::TextEdit::singleline(&mut f.port).desired_width(90.0));
                    ui.end_row();
                    ui.label("User");
                    ui.add(egui::TextEdit::singleline(&mut f.user).desired_width(w));
                    ui.end_row();
                    ui.label("Password");
                    let saved = f.raw["has_password"].as_bool().unwrap_or(false);
                    ui.add(egui::TextEdit::singleline(&mut f.password).password(true).hint_text(if saved { "saved (leave empty to keep)" } else { "" }).desired_width(w));
                    ui.end_row();
                    ui.label("Database");
                    ui.add(egui::TextEdit::singleline(&mut f.database).hint_text("optional").desired_width(w));
                    ui.end_row();
                    ui.label("TLS");
                    ui.checkbox(&mut f.tls, "Use TLS/SSL");
                    ui.end_row();
                }
                ui.label("Group");
                ui.add(egui::TextEdit::singleline(&mut f.group).hint_text("optional").desired_width(w));
                ui.end_row();
            });
            ui.label(RichText::new("SSH tunnel and extra options are kept as set in the Strata app.").size(12.0).color(p.fg3));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.add_enabled(!busy, egui::Button::new(RichText::new("Save").color(Color32::WHITE)).fill(p.accent)).clicked() {
                    save = true;
                }
                if ui.add_enabled(!busy, egui::Button::new("Test")).clicked() {
                    test = true;
                }
                if ui.button("Cancel").clicked() {
                    cancel = true;
                }
                if busy {
                    ui.spinner();
                }
            });
            if let Some(t) = &f.test {
                ui.label(RichText::new(t).color(if t.starts_with("Failed") { red() } else { Color32::from_rgb(0x2e, 0xa0, 0x43) }));
            }
        });
        if cancel {
            self.form = None;
            return;
        }
        if save || test {
            let body = form_body(f);
            f.test = None;
            self.form_req = Some((save, if save { backend::post(ctx, "strata:/connections", body) } else { backend::post(ctx, "strata:/connections/test", body) }));
        }
    }
}

enum TreeAct {
    LoadDbs(String),
    LoadObjects(String, String),
    OpenTable(String, String, Value),
    Query(String, Option<String>),
    Edit(Value),
    Close(String),
    Delete(String),
}

fn form_from(c: &Value) -> Form {
    let s = |k: &str| c[k].as_str().unwrap_or("").to_string();
    Form {
        raw: c.clone(),
        name: s("name"),
        kind: s("kind"),
        host: s("host"),
        port: c["port"].as_u64().filter(|p| *p > 0).map(|p| p.to_string()).unwrap_or_default(),
        user: s("user"),
        password: String::new(),
        database: s("database"),
        file: s("file"),
        tls: c["tls"].as_bool().unwrap_or(false),
        group: s("group"),
        test: None,
    }
}

/// The profile to save: the stored one (keeps SSH and options) with the form's fields on top.
fn form_body(f: &Form) -> Value {
    let mut v = if f.raw.is_object() { f.raw.clone() } else { json!({}) };
    v["name"] = json!(if f.name.trim().is_empty() { format!("{} {}", f.kind, f.host) } else { f.name.trim().to_string() });
    v["kind"] = json!(f.kind);
    v["host"] = json!(f.host.trim());
    v["port"] = json!(f.port.trim().parse::<u16>().unwrap_or(0));
    v["user"] = json!(f.user.trim());
    v["database"] = json!(f.database.trim());
    v["file"] = json!(f.file.trim());
    v["tls"] = json!(f.tls);
    v["group"] = json!(f.group.trim());
    v.as_object_mut().map(|o| o.remove("open"));
    if f.password.is_empty() {
        v.as_object_mut().map(|o| o.remove("password"));
    } else {
        v["password"] = json!(f.password);
    }
    v
}

fn table_ref(db: &str, schema: &Option<String>, name: &str) -> Value {
    json!({ "database": db, "schema": schema, "name": name })
}

fn load_data(ctx: &egui::Context, t: &mut Tab) {
    let conn = t.conn.clone();
    if let TabKind::Table { db, schema, name, page, filter, sort, data_req, .. } = &mut t.kind {
        let sort: Vec<Value> = sort.iter().map(|(c, d)| json!({ "column": c, "desc": d })).collect();
        *data_req = Some(backend::post(
            ctx,
            &format!("strata:/connections/{}/data", enc(&conn)),
            json!({ "table": table_ref(db, schema, name), "page": page, "page_size": 200, "sort": sort, "filter": filter, "count": true }),
        ));
    }
    t.error = None;
}

fn table_tab_ui(ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, t: &mut Tab) {
    let mut reload = false;
    let conn = t.conn.clone();
    let TabKind::Table { db, schema, name, view, page, filter, sort, data, data_req, structure, structure_req, ddl, ddl_req } = &mut t.kind else { return };
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("{db} › {name}")).strong().size(15.0));
        ui.add_space(10.0);
        let before = *view;
        ui.selectable_value(view, TableView::Data, "Data");
        ui.selectable_value(view, TableView::Structure, "Structure");
        ui.selectable_value(view, TableView::Ddl, "DDL");
        let q = format!("db={}&schema={}&name={}", enc(db), enc(schema.as_deref().unwrap_or("")), enc(name));
        if *view != before {
            if *view == TableView::Structure && structure.is_none() {
                *structure_req = Some(backend::get(ctx, &format!("strata:/connections/{}/describe?{q}", enc(&conn))));
            }
            if *view == TableView::Ddl && ddl.is_none() {
                *ddl_req = Some(backend::get(ctx, &format!("strata:/connections/{}/ddl?{q}", enc(&conn))));
            }
        }
    });
    ui.add_space(4.0);
    match *view {
        TableView::Data => {
            ui.horizontal(|ui| {
                let r = ui.add(egui::TextEdit::singleline(filter).hint_text("WHERE …  (e.g. id > 10)").font(egui::TextStyle::Monospace).desired_width(ui.available_width() - 330.0));
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    *page = 0;
                    reload = true;
                }
                if ui.button("Apply").clicked() {
                    *page = 0;
                    reload = true;
                }
                let total = data.as_ref().and_then(|d| d["total"].as_u64());
                let pages = total.map(|t| t.div_ceil(200).max(1));
                if ui.add_enabled(*page > 0, egui::Button::new("‹")).clicked() {
                    *page -= 1;
                    reload = true;
                }
                ui.label(format!("Page {}{}", *page + 1, pages.map(|p| format!(" / {p}")).unwrap_or_default()));
                if ui.add_enabled(pages.is_none_or(|p| *page + 1 < p), egui::Button::new("›")).clicked() {
                    *page += 1;
                    reload = true;
                }
                if ui.button("↻").clicked() {
                    reload = true;
                }
                if let Some(t) = total {
                    ui.label(RichText::new(format!("{t} rows")).color(p.fg3));
                }
            });
            if data_req.is_some() {
                ui.spinner();
            }
            if let Some(d) = data.clone() {
                let r = &d["result"];
                if let Some(st) = r["statement"].as_str() {
                    ui.label(RichText::new(st).monospace().size(11.5).color(p.fg3));
                }
                let mut clicked_col = None;
                grid_ui(ui, p, r, ("table", name.as_str()), sort.as_ref(), &mut clicked_col);
                if let Some(c) = clicked_col {
                    *sort = match sort.take() {
                        Some((s, false)) if s == c => Some((c, true)),
                        Some((s, true)) if s == c => None,
                        _ => Some((c, false)),
                    };
                    reload = true;
                }
            }
        }
        TableView::Structure => {
            if structure_req.is_some() {
                ui.spinner();
            }
            if let Some(s) = structure.clone() {
                structure_ui(ui, p, &s);
            }
        }
        TableView::Ddl => {
            if ddl_req.is_some() {
                ui.spinner();
            }
            if let Some(d) = ddl.as_mut() {
                egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
                    ui.add(egui::TextEdit::multiline(d).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY));
                });
            }
        }
    }
    if reload {
        load_data(ctx, t);
    }
}

fn structure_ui(ui: &mut egui::Ui, p: &Palette, s: &Value) {
    let cols = s["columns"].as_array().cloned().unwrap_or_default();
    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        ui.label(RichText::new("Columns").strong());
        TableBuilder::new(ui)
            .id_salt("structure-cols")
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .striped(true)
            .column(Column::exact(30.0))
            .column(Column::exact(200.0))
            .column(Column::exact(180.0))
            .column(Column::exact(70.0))
            .column(Column::exact(160.0))
            .column(Column::remainder())
            .header(26.0, |mut h| {
                for t in ["", "Name", "Type", "Null", "Default", "Extra / comment"] {
                    h.col(|ui| {
                        ui.label(RichText::new(t).strong().color(p.fg2));
                    });
                }
            })
            .body(|body| {
                body.rows(26.0, cols.len(), |mut row| {
                    let c = &cols[row.index()];
                    row.col(|ui| {
                        if c["primary_key"].as_bool().unwrap_or(false) {
                            ui.label(RichText::new("🔑").color(Color32::from_rgb(0xd2, 0x99, 0x22)));
                        }
                    });
                    row.col(|ui| {
                        ui.label(RichText::new(c["name"].as_str().unwrap_or("")).strong());
                    });
                    row.col(|ui| {
                        ui.label(RichText::new(c["data_type"].as_str().unwrap_or("")).monospace());
                    });
                    row.col(|ui| {
                        ui.label(if c["nullable"].as_bool().unwrap_or(false) { "YES" } else { "NO" });
                    });
                    row.col(|ui| {
                        ui.label(RichText::new(c["default"].as_str().unwrap_or("")).monospace().color(p.fg2));
                    });
                    row.col(|ui| {
                        let extra = [c["extra"].as_str().unwrap_or(""), c["comment"].as_str().unwrap_or("")].iter().filter(|x| !x.is_empty()).cloned().collect::<Vec<_>>().join(" · ");
                        ui.label(RichText::new(extra).color(p.fg2));
                    });
                });
            });
        ui.add_space(10.0);
        let idx = s["indexes"].as_array().cloned().unwrap_or_default();
        if !idx.is_empty() {
            ui.label(RichText::new("Indexes").strong());
            for i in idx {
                let cols: Vec<String> = i["columns"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
                let tag = if i["primary"].as_bool().unwrap_or(false) { "PRIMARY" } else if i["unique"].as_bool().unwrap_or(false) { "UNIQUE" } else { "INDEX" };
                ui.label(RichText::new(format!("{tag}  {}  ({})", i["name"].as_str().unwrap_or(""), cols.join(", "))).monospace());
            }
        }
        let fks = s["foreign_keys"].as_array().cloned().unwrap_or_default();
        if !fks.is_empty() {
            ui.add_space(10.0);
            ui.label(RichText::new("Foreign keys").strong());
            for f in fks {
                ui.label(RichText::new(f.to_string()).monospace().size(12.0).color(p.fg2));
            }
        }
    });
}

fn query_tab_ui(ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, t: &mut Tab) {
    let conn = t.conn.clone();
    let mut run: Option<String> = None;
    let TabKind::Query { db, sql, results, req, result_idx } = &mut t.kind else { return };
    ui.horizontal(|ui| {
        let can = req.is_none() && !sql.trim().is_empty();
        if ui.add_enabled(can, egui::Button::new(RichText::new("▶ Run").color(Color32::WHITE)).fill(p.accent)).on_hover_text("Ctrl+Enter").clicked() {
            run = Some(sql.clone());
        }
        ui.label(RichText::new("Database:").color(p.fg2));
        let mut d = db.clone().unwrap_or_default();
        ui.add(egui::TextEdit::singleline(&mut d).hint_text("default").desired_width(160.0));
        *db = if d.trim().is_empty() { None } else { Some(d) };
        if req.is_some() {
            ui.spinner();
        }
        if let Some(r) = results {
            ui.label(RichText::new(format!("{} ms", r["elapsed_ms"])).color(p.fg3));
        }
    });
    let editor_h = (ui.available_height() * 0.38).max(120.0);
    let resp = egui::Frame::new().stroke(egui::Stroke::new(1.0, p.border)).corner_radius(6).show(ui, |ui| {
        egui::ScrollArea::vertical().id_salt("sql").max_height(editor_h).min_scrolled_height(editor_h).show(ui, |ui| {
            ui.add_sized(
                [ui.available_width(), editor_h],
                egui::TextEdit::multiline(sql).font(egui::TextStyle::Monospace).hint_text("SELECT * FROM …   (Ctrl+Enter to run; select text to run only that)").frame(egui::Frame::NONE),
            )
        })
    });
    let te = resp.inner.inner;
    if te.has_focus() && ui.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::Enter)) && req.is_none() {
        // Run the selection if there is one.
        let sel = egui::TextEdit::load_state(ui.ctx(), te.id).and_then(|s| s.cursor.char_range()).filter(|r| !r.is_empty()).map(|r| {
            let (pa, sa): (usize, usize) = (r.primary.index.into(), r.secondary.index.into());
            let (a, b) = (pa.min(sa), pa.max(sa));
            sql.chars().skip(a).take(b - a).collect::<String>()
        });
        run = Some(sel.unwrap_or_else(|| sql.clone()));
    }
    if let Some(q) = run.filter(|q| !q.trim().is_empty()) {
        *req = Some(backend::post(ctx, &format!("strata:/connections/{}/execute", enc(&conn)), json!({ "db": db, "query": q, "max_rows": 5000 })));
        t.error = None;
        return;
    }
    ui.add_space(6.0);
    let Some(r) = results.clone() else { return };
    let sets = r["results"].as_array().cloned().unwrap_or_default();
    if sets.len() > 1 {
        ui.horizontal(|ui| {
            for i in 0..sets.len() {
                ui.selectable_value(result_idx, i, format!("Result {}", i + 1));
            }
        });
    }
    if let Some(set) = sets.get((*result_idx).min(sets.len().saturating_sub(1))) {
        if let Some(m) = set["message"].as_str() {
            ui.label(RichText::new(m).color(p.fg2));
        }
        if let Some(a) = set["affected"].as_u64() {
            ui.label(RichText::new(format!("{a} row(s) affected")).color(p.fg2));
        }
        if set["truncated"].as_bool().unwrap_or(false) {
            ui.label(RichText::new("Showing the first 5000 rows.").size(12.0).color(p.fg3));
        }
        let mut none = None;
        grid_ui(ui, p, set, ("query", "q"), None, &mut none);
    }
}

/// Result grid: column headers (click to sort when `sort` applies), NULL shown dimmed, copy cell on right-click.
fn grid_ui(ui: &mut egui::Ui, p: &Palette, rs: &Value, id: (&str, &str), sort: Option<&(String, bool)>, clicked_col: &mut Option<String>) {
    let cols: Vec<String> = rs["columns"].as_array().map(|a| a.iter().map(|c| c["name"].as_str().unwrap_or("").to_string()).collect()).unwrap_or_default();
    let rows = rs["rows"].as_array().cloned().unwrap_or_default();
    if cols.is_empty() {
        return;
    }
    egui::ScrollArea::horizontal().id_salt(("grid-h", id)).auto_shrink(false).show(ui, |ui| {
        let mut tb = TableBuilder::new(ui).id_salt(("grid", id)).striped(true).resizable(true).cell_layout(egui::Layout::left_to_right(egui::Align::Center)).column(Column::exact(44.0));
        for _ in &cols {
            tb = tb.column(Column::initial(150.0).at_least(40.0).clip(true));
        }
        tb.header(26.0, |mut h| {
            h.col(|ui| {
                ui.label(RichText::new("#").color(p.fg3));
            });
            for c in &cols {
                h.col(|ui| {
                    let arrow = match sort {
                        Some((s, d)) if s == c => if *d { " ▼" } else { " ▲" },
                        _ => "",
                    };
                    if ui.add(egui::Label::new(RichText::new(format!("{c}{arrow}")).strong().color(p.fg2)).sense(egui::Sense::click())).clicked() {
                        *clicked_col = Some(c.clone());
                    }
                });
            }
        })
        .body(|body| {
            body.rows(24.0, rows.len(), |mut row| {
                let i = row.index();
                let r = &rows[i];
                row.col(|ui| {
                    ui.label(RichText::new((i + 1).to_string()).size(11.5).color(p.fg3));
                });
                for (ci, _) in cols.iter().enumerate() {
                    row.col(|ui| {
                        let v = &r[ci];
                        let (text, dim) = match v {
                            Value::Null => ("NULL".to_string(), true),
                            Value::String(s) => (s.replace('\n', " ⏎ "), false),
                            other => (other.to_string(), false),
                        };
                        let resp = ui.add(egui::Label::new(if dim { RichText::new(&text).italics().color(p.fg3) } else { RichText::new(&text).monospace() }).truncate().sense(egui::Sense::click()));
                        resp.context_menu(|ui| {
                            if ui.button("Copy value").clicked() {
                                ui.ctx().copy_text(match v {
                                    Value::String(s) => s.clone(),
                                    other => other.to_string(),
                                });
                                ui.close();
                            }
                            if ui.button("Copy row as JSON").clicked() {
                                ui.ctx().copy_text(r.to_string());
                                ui.close();
                            }
                        });
                    });
                }
            });
        });
    });
}
