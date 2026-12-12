//! Elasticsearch cluster view (Elasticvue-style) inside the Database tool: cluster health and
//! stats, nodes, indices with their actions, a document search and a REST console. Every call
//! goes through Strata's console (`/connections/{id}/execute` with `METHOD /path` + body), so it
//! uses the connection's saved address and credentials.

use crate::backend::{self, Pending};
use crate::database::{enc, grid_ui, GridOut};
use crate::kit;
use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText, Stroke};
use egui_extras::{Column, TableBuilder};
use serde_json::{json, Value};
use std::collections::BTreeSet;

#[derive(Clone, Copy, PartialEq)]
enum View {
    Cluster,
    Nodes,
    Indices,
    Search,
    Rest,
    Manage,
}

/// Sections of the Manage view.
#[derive(Clone, Copy, PartialEq)]
enum Mg {
    Aliases,
    Templates,
    Ilm,
    Snapshots,
}

/// Query DSL words the REST body completes (plus the fields of the index in the path).
const DSL: &[&str] = &[
    "query", "bool", "must", "must_not", "should", "filter", "minimum_should_match", "match", "match_all", "match_none", "match_phrase", "match_phrase_prefix", "multi_match", "query_string", "simple_query_string", "term", "terms", "range", "gte", "gt", "lte", "lt", "exists", "prefix",
    "wildcard", "regexp", "fuzzy", "ids", "nested", "path", "has_child", "has_parent", "geo_distance", "geo_bounding_box", "function_score", "script_score", "boosting", "constant_score", "dis_max", "boost", "fields", "operator", "analyzer", "fuzziness", "size", "from", "sort", "order",
    "asc", "desc", "_source", "includes", "excludes", "aggs", "aggregations", "terms", "date_histogram", "histogram", "calendar_interval", "fixed_interval", "avg", "sum", "min", "max", "cardinality", "value_count", "stats", "extended_stats", "percentiles", "top_hits", "composite",
    "highlight", "pre_tags", "post_tags", "track_total_hits", "search_after", "collapse", "script", "source", "params", "lang", "settings", "mappings", "properties", "type", "keyword", "text", "long", "integer", "date", "boolean", "object", "number_of_shards",
    "number_of_replicas", "index_patterns", "template", "priority", "aliases", "policy", "phases", "hot", "warm", "cold", "delete", "actions", "rollover", "max_age", "max_size", "max_docs", "min_age", "shrink", "forcemerge", "set_priority", "indices", "ignore_unavailable",
    "include_global_state", "rename_pattern", "rename_replacement", "doc", "upsert", "doc_as_upsert",
];

/// The field names of an index mapping (`a`, `a.b` …), for completion.
fn mapping_fields(v: &Value) -> Vec<String> {
    fn walk(props: &Value, prefix: &str, out: &mut Vec<String>) {
        for (k, f) in props.as_object().into_iter().flatten() {
            let full = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
            out.push(full.clone());
            if !prefix.is_empty() {
                out.push(k.clone());
            }
            walk(&f["properties"], &full, out);
            for (sub, _) in f["fields"].as_object().into_iter().flatten() {
                out.push(format!("{full}.{sub}"));
            }
        }
    }
    let mut out = vec![];
    for (_, idx) in v.as_object().into_iter().flatten() {
        walk(&idx["mappings"]["properties"], "", &mut out);
    }
    out.sort();
    out.dedup();
    out
}

/// What the Database tool should do for this view.
pub enum EsAct {
    /// Open an index as a table tab (filter, sort, edit documents): (database = cluster, index).
    OpenIndex(String, String),
}

enum Modal {
    Json { title: String, text: String },
    Create { name: String, shards: String, replicas: String, mappings: String },
    Confirm { text: String, label: String, method: String, path: String },
    Alias { index: String, alias: String },
    /// A JSON body sent with an editable method and path (templates, ILM policies, repositories…).
    Editor { title: String, method: String, path: String, body: String },
}

pub struct EsView {
    conn: String,
    view: View,
    info: Option<Value>,
    info_req: Option<Pending>,
    health: Option<Value>,
    health_req: Option<Pending>,
    stats: Option<Value>,
    stats_req: Option<Pending>,
    nodes: Option<Value>,
    nodes_req: Option<Pending>,
    indices: Option<Value>,
    indices_req: Option<Pending>,
    aliases: Option<Value>,
    aliases_req: Option<Pending>,
    idx_filter: String,
    show_hidden: bool,
    idx_sort: (String, bool),
    selected: BTreeSet<String>,
    /// An index action running: (label, request, show the JSON answer).
    op: Option<(String, Pending, bool)>,
    modal: Option<Modal>,
    note: Option<(String, bool)>,
    s_index: String,
    s_query: String,
    s_size: String,
    s_from: u64,
    s_req: Option<Pending>,
    s_res: Option<Value>,
    s_json: bool,
    r_method: String,
    r_path: String,
    r_body: String,
    r_req: Option<(Pending, std::time::Instant)>,
    r_res: Option<Result<Value, String>>,
    r_ms: u128,
    r_hist: Vec<(String, String, String)>,
    s_pending_demo: bool,
    r_complete: crate::dbx::Complete,
    /// Completion words, and the index they were loaded for.
    r_words: Vec<(String, &'static str)>,
    r_words_for: Option<String>,
    r_words_req: Option<(String, Pending)>,
    mg: Mg,
    /// The section shown and its data (templates: composable, then legacy).
    mg_loaded: Option<Mg>,
    mg_data: Option<Result<Value, String>>,
    mg_data2: Option<Value>,
    mg_req: Option<Pending>,
    mg_req2: Option<Pending>,
    snap_repo: String,
    snaps: Option<Result<Value, String>>,
    snaps_req: Option<Pending>,
}

/// Sends one console request (`METHOD /path` and an optional JSON body).
fn es(ctx: &egui::Context, conn: &str, method: &str, path: &str, body: Option<&str>) -> Pending {
    let q = match body.map(str::trim).filter(|b| !b.is_empty()) {
        Some(b) => format!("{method} {path}\n{b}"),
        None => format!("{method} {path}"),
    };
    backend::post(ctx, &format!("strata:/connections/{}/execute", enc(conn)), json!({ "query": q, "max_rows": 10000 }))
}

/// The JSON answer of an execute call: a single "response" value, or rows turned back into objects.
fn raw(v: &Value) -> Value {
    let rs = &v["results"][0];
    let cols: Vec<String> = rs["columns"].as_array().map(|a| a.iter().map(|c| c["name"].as_str().unwrap_or("").to_string()).collect()).unwrap_or_default();
    let rows = rs["rows"].as_array().cloned().unwrap_or_default();
    if cols.len() == 1 && rs["columns"][0]["type_name"] == "json" && rows.len() == 1 && cols[0] == "response" {
        return rows[0][0].clone();
    }
    Value::Array(
        rows.iter()
            .map(|r| {
                let mut m = serde_json::Map::new();
                for (i, c) in cols.iter().enumerate() {
                    m.insert(c.clone(), r[i].clone());
                }
                Value::Object(m)
            })
            .collect(),
    )
}

fn num(v: &Value) -> u64 {
    v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())).or_else(|| v.as_f64().map(|f| f as u64)).unwrap_or(0)
}

fn health_color(h: &str) -> Color32 {
    match h {
        "green" => Color32::from_rgb(0x2e, 0xa0, 0x43),
        "yellow" => Color32::from_rgb(0xd2, 0x99, 0x22),
        "red" => Color32::from_rgb(0xcf, 0x22, 0x2e),
        _ => Color32::GRAY,
    }
}

fn size(n: u64) -> String {
    crate::onedrive::fmt_size(n)
}

fn pill(ui: &mut egui::Ui, text: &str, c: Color32) {
    egui::Frame::new().fill(c.gamma_multiply(0.16)).corner_radius(10).inner_margin(egui::Margin::symmetric(8, 2)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            let (r, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
            ui.painter().circle_filled(r.center(), 4.0, c);
            ui.label(RichText::new(text).size(12.0).family(crate::theme::semibold()).color(c));
        });
    });
}

fn meter(ui: &mut egui::Ui, p: &Palette, pct: f32, w: f32) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(w, 18.0), egui::Sense::hover());
    let bar = egui::Rect::from_min_size(egui::pos2(r.left(), r.center().y - 3.0), egui::vec2(w - 38.0, 6.0));
    ui.painter().rect_filled(bar, 3.0, p.bg3);
    let c = if pct > 90.0 { health_color("red") } else if pct > 75.0 { health_color("yellow") } else { p.accent };
    ui.painter().rect_filled(egui::Rect::from_min_size(bar.min, egui::vec2(bar.width() * (pct / 100.0).clamp(0.0, 1.0), 6.0)), 3.0, c);
    ui.painter().text(egui::pos2(r.right(), r.center().y), egui::Align2::RIGHT_CENTER, format!("{pct:.0}%"), egui::FontId::proportional(11.5), p.fg2);
}

fn card(ui: &mut egui::Ui, p: &Palette, title: &str, value: &str, sub: &str, accent: Option<Color32>) {
    egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(egui::Margin::symmetric(16, 12)).show(ui, |ui| {
        ui.set_width(190.0);
        ui.set_min_height(74.0);
        ui.vertical(|ui| {
            ui.label(RichText::new(title.to_uppercase()).size(11.0).family(crate::theme::semibold()).color(p.fg3));
            ui.label(RichText::new(value).size(22.0).family(crate::theme::bold()).color(accent.unwrap_or(p.fg)));
            if !sub.is_empty() {
                ui.label(RichText::new(sub).size(11.5).color(p.fg2));
            }
        });
    });
}

const EXAMPLES: &[(&str, &str, &str)] = &[
    ("GET", "/_cluster/health", ""),
    ("GET", "/_cat/indices?v&s=index", ""),
    ("GET", "/_cat/shards?v", ""),
    ("GET", "/_nodes/stats", ""),
    ("GET", "/_cat/aliases?v", ""),
    ("GET", "/_tasks", ""),
    ("GET", "/_snapshot", ""),
    ("GET", "/my-index/_mapping", ""),
    ("GET", "/my-index/_search", "{\n  \"query\": { \"match_all\": {} },\n  \"size\": 20\n}"),
    ("POST", "/my-index/_doc", "{\n  \"field\": \"value\"\n}"),
    ("POST", "/my-index/_update_by_query", "{\n  \"query\": { \"term\": { \"status\": \"old\" } },\n  \"script\": { \"source\": \"ctx._source.status = 'new'\" }\n}"),
    ("POST", "/_aliases", "{\n  \"actions\": [ { \"add\": { \"index\": \"my-index\", \"alias\": \"my-alias\" } } ]\n}"),
];

impl EsView {
    pub fn new(ctx: &egui::Context, conn: &str) -> Self {
        let mut v = Self {
            conn: conn.to_string(),
            view: View::Cluster,
            info: None,
            info_req: None,
            health: None,
            health_req: None,
            stats: None,
            stats_req: None,
            nodes: None,
            nodes_req: None,
            indices: None,
            indices_req: None,
            aliases: None,
            aliases_req: None,
            idx_filter: String::new(),
            show_hidden: false,
            idx_sort: ("index".into(), false),
            selected: BTreeSet::new(),
            op: None,
            modal: None,
            note: None,
            s_index: String::new(),
            s_query: String::new(),
            s_size: "50".into(),
            s_from: 0,
            s_req: None,
            s_res: None,
            s_json: false,
            r_method: "GET".into(),
            r_path: "/_cluster/health".into(),
            r_body: String::new(),
            r_req: None,
            r_res: None,
            r_ms: 0,
            r_hist: Vec::new(),
            s_pending_demo: false,
            r_complete: Default::default(),
            r_words: vec![],
            r_words_for: None,
            r_words_req: None,
            mg: Mg::Aliases,
            mg_loaded: None,
            mg_data: None,
            mg_data2: None,
            mg_req: None,
            mg_req2: None,
            snap_repo: String::new(),
            snaps: None,
            snaps_req: None,
        };
        v.reload(ctx);
        v
    }

    /// Test switch: start on a view (cluster, nodes, indices, search, rest).
    pub fn set_view(&mut self, v: &str) {
        self.view = match v {
            "nodes" => View::Nodes,
            "indices" => View::Indices,
            "search" => View::Search,
            "rest" => View::Rest,
            "manage" | "templates" | "ilm" | "snapshots" | "aliases" => {
                self.mg = match v {
                    "templates" => Mg::Templates,
                    "ilm" => Mg::Ilm,
                    "snapshots" => Mg::Snapshots,
                    _ => Mg::Aliases,
                };
                View::Manage
            }
            _ => View::Cluster,
        };
        if self.view == View::Search {
            self.s_pending_demo = true;
        }
    }

    fn reload(&mut self, ctx: &egui::Context) {
        let c = self.conn.clone();
        self.info_req = Some(es(ctx, &c, "GET", "/", None));
        self.health_req = Some(es(ctx, &c, "GET", "/_cluster/health", None));
        self.stats_req = Some(es(ctx, &c, "GET", "/_cluster/stats", None));
        self.nodes_req = Some(es(ctx, &c, "GET", "/_cat/nodes?h=name,ip,node.role,master,heap.percent,ram.percent,cpu,load_1m,disk.used_percent,version,uptime&full_id=false", None));
        self.reload_indices(ctx);
    }

    fn reload_indices(&mut self, ctx: &egui::Context) {
        let c = self.conn.clone();
        self.indices_req = Some(es(ctx, &c, "GET", "/_cat/indices?bytes=b&expand_wildcards=all&h=health,status,index,uuid,pri,rep,docs.count,docs.deleted,store.size,pri.store.size,creation.date.string", None));
        self.aliases_req = Some(es(ctx, &c, "GET", "/_cat/aliases?h=alias,index", None));
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let take = |req: &mut Option<Pending>, slot: &mut Option<Value>, note: &mut Option<(String, bool)>| {
            if let Some(r) = req.as_ref().and_then(Pending::poll) {
                *req = None;
                match r {
                    Ok(v) => *slot = Some(raw(&v)),
                    Err(e) => *note = Some((e, true)),
                }
            }
        };
        take(&mut self.info_req, &mut self.info, &mut self.note);
        take(&mut self.health_req, &mut self.health, &mut self.note);
        take(&mut self.stats_req, &mut self.stats, &mut self.note);
        take(&mut self.nodes_req, &mut self.nodes, &mut self.note);
        take(&mut self.indices_req, &mut self.indices, &mut self.note);
        take(&mut self.aliases_req, &mut self.aliases, &mut self.note);
        if let Some(r) = self.s_req.as_ref().and_then(Pending::poll) {
            self.s_req = None;
            match r {
                Ok(v) => self.s_res = Some(v),
                Err(e) => self.note = Some((e, true)),
            }
        }
        if let Some(r) = self.r_req.as_ref().and_then(|x| x.0.poll().map(|r| (r, x.1))) {
            self.r_ms = r.1.elapsed().as_millis();
            self.r_req = None;
            self.r_res = Some(r.0);
        }
        let done = self.op.as_ref().and_then(|(l, p, show)| p.poll().map(|r| (l.clone(), r, *show)));
        if let Some((label, r, show)) = done {
            self.op = None;
            match r {
                Ok(v) => {
                    if show {
                        self.modal = Some(Modal::Json { title: label, text: serde_json::to_string_pretty(&raw(&v)).unwrap_or_default() });
                    } else {
                        kit::toast(ctx, kit::Kind::Ok, format!("{label}: OK"));
                        self.mg_loaded = None;
                        self.snaps = None;
                        self.reload_indices(ctx);
                        self.health_req = Some(es(ctx, &self.conn, "GET", "/_cluster/health", None));
                    }
                }
                Err(e) => kit::toast(ctx, kit::Kind::Error, format!("{label}: {e}")),
            }
        }
    }

    fn run(&mut self, ctx: &egui::Context, label: impl Into<String>, method: &str, path: &str, body: Option<&str>, show: bool) {
        self.op = Some((label.into(), es(ctx, &self.conn, method, path, body), show));
    }

    fn busy(&self) -> bool {
        self.info_req.is_some() || self.health_req.is_some() || self.indices_req.is_some() || self.nodes_req.is_some() || self.op.is_some()
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) -> Option<EsAct> {
        self.poll(ctx);
        if self.busy() || self.s_req.is_some() || self.r_req.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        let mut act = None;
        // Header: cluster name, health, version, then the views.
        let cluster = self.info.as_ref().and_then(|i| i["cluster_name"].as_str()).or_else(|| self.health.as_ref().and_then(|h| h["cluster_name"].as_str())).unwrap_or("Elasticsearch").to_string();
        ui.horizontal(|ui| {
            ui.label(RichText::new(&cluster).family(crate::theme::bold()).size(16.0));
            if let Some(h) = self.health.as_ref().and_then(|h| h["status"].as_str()) {
                pill(ui, h, health_color(h));
            }
            if let Some(v) = self.info.as_ref().and_then(|i| i["version"]["number"].as_str()) {
                let dist = self.info.as_ref().and_then(|i| i["version"]["distribution"].as_str()).unwrap_or("Elasticsearch");
                ui.label(RichText::new(format!("{dist} {v}")).size(12.0).color(p.fg3));
            }
            ui.add_space(12.0);
            let mut view = self.view;
            kit::tabs(ui, p, &mut view, &[(View::Cluster, "Cluster"), (View::Nodes, "Nodes"), (View::Indices, "Indices"), (View::Search, "Search"), (View::Rest, "REST"), (View::Manage, "Manage")]);
            self.view = view;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if kit::btn(ui, p, "refresh", "").on_hover_text("Refresh (F5)").clicked() || ui.input(|i| i.key_pressed(egui::Key::F5)) {
                    self.reload(ctx);
                }
                if self.busy() {
                    ui.spinner();
                }
            });
        });
        if let Some((m, e)) = self.note.clone() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(m).size(12.0).color(if e { health_color("red") } else { p.fg2 }));
                if kit::icon_btn(ui, p, "x", "").clicked() {
                    self.note = None;
                }
            });
        }
        ui.add_space(6.0);
        match self.view {
            View::Cluster => self.cluster_ui(ui, p),
            View::Nodes => self.nodes_ui(ui, p),
            View::Indices => act = self.indices_ui(ui, p, ctx, &cluster),
            View::Search => self.search_ui(ui, p, ctx),
            View::Rest => self.rest_ui(ui, p, ctx),
            View::Manage => self.manage_ui(ui, p, ctx),
        }
        self.modal_ui(ctx, p);
        act
    }

    fn cluster_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let h = self.health.clone().unwrap_or(Value::Null);
        let s = self.stats.clone().unwrap_or(Value::Null);
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(10.0, 10.0);
                let st = h["status"].as_str().unwrap_or("…");
                card(ui, p, "Health", st, &format!("{:.0}% shards active", h["active_shards_percent_as_number"].as_f64().unwrap_or(0.0)), Some(health_color(st)));
                card(ui, p, "Nodes", &num(&h["number_of_nodes"]).to_string(), &format!("{} data nodes", num(&h["number_of_data_nodes"])), None);
                card(ui, p, "Indices", &num(&s["indices"]["count"]).to_string(), &format!("{} shards", num(&s["indices"]["shards"]["total"])), None);
                card(ui, p, "Documents", &num(&s["indices"]["docs"]["count"]).to_string(), &format!("{} deleted", num(&s["indices"]["docs"]["deleted"])), None);
                card(ui, p, "Store size", &size(num(&s["indices"]["store"]["size_in_bytes"])), "", None);
                let heap_used = num(&s["nodes"]["jvm"]["mem"]["heap_used_in_bytes"]);
                let heap_max = num(&s["nodes"]["jvm"]["mem"]["heap_max_in_bytes"]).max(1);
                card(ui, p, "JVM heap", &format!("{:.0}%", heap_used as f64 * 100.0 / heap_max as f64), &format!("{} / {}", size(heap_used), size(heap_max)), None);
            });
            ui.add_space(14.0);
            ui.label(RichText::new("SHARDS").size(11.0).family(crate::theme::semibold()).color(p.fg3));
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(10.0, 10.0);
                for (k, label) in [("active_primary_shards", "Primary"), ("active_shards", "Active"), ("relocating_shards", "Relocating"), ("initializing_shards", "Initializing"), ("unassigned_shards", "Unassigned"), ("number_of_pending_tasks", "Pending tasks")] {
                    let n = num(&h[k]);
                    let warn = (k == "unassigned_shards" || k == "initializing_shards") && n > 0;
                    card(ui, p, label, &n.to_string(), "", warn.then(|| health_color("yellow")));
                }
            });
            ui.add_space(14.0);
            if let Some(i) = &self.info {
                ui.label(RichText::new("SERVER").size(11.0).family(crate::theme::semibold()).color(p.fg3));
                egui::Grid::new("es-info").num_columns(2).spacing([24.0, 6.0]).show(ui, |ui| {
                    for (label, v) in [
                        ("Cluster", i["cluster_name"].as_str().unwrap_or("")),
                        ("Cluster UUID", i["cluster_uuid"].as_str().unwrap_or("")),
                        ("Node", i["name"].as_str().unwrap_or("")),
                        ("Version", i["version"]["number"].as_str().unwrap_or("")),
                        ("Lucene", i["version"]["lucene_version"].as_str().unwrap_or("")),
                        ("Build", i["version"]["build_type"].as_str().unwrap_or("")),
                    ] {
                        ui.label(RichText::new(label).color(p.fg2));
                        ui.label(RichText::new(v).monospace());
                        ui.end_row();
                    }
                });
            }
        });
    }

    fn nodes_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let nodes = self.nodes.as_ref().and_then(Value::as_array).cloned().unwrap_or_default();
        TableBuilder::new(ui)
            .id_salt("es-nodes")
            .striped(true)
            .resizable(true)
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .column(Column::initial(200.0))
            .column(Column::initial(120.0))
            .column(Column::initial(110.0))
            .column(Column::initial(140.0))
            .column(Column::initial(140.0))
            .column(Column::initial(140.0))
            .column(Column::initial(70.0))
            .column(Column::initial(70.0))
            .column(Column::remainder())
            .header(26.0, |mut h| {
                for t in ["Name", "IP", "Roles", "Heap", "RAM", "Disk", "CPU", "Load 1m", "Version"] {
                    h.col(|ui| {
                        ui.label(RichText::new(t).family(crate::theme::semibold()).color(p.fg2));
                    });
                }
            })
            .body(|body| {
                body.rows(30.0, nodes.len(), |mut row| {
                    let n = &nodes[row.index()];
                    let s = |k: &str| n[k].as_str().unwrap_or("").to_string();
                    let f = |k: &str| n[k].as_str().and_then(|x| x.parse::<f32>().ok()).unwrap_or(0.0);
                    row.col(|ui| {
                        if s("master") == "*" {
                            ui.label(RichText::new("★").color(health_color("yellow"))).on_hover_text("Elected master");
                        }
                        ui.label(RichText::new(s("name")).family(crate::theme::semibold()));
                    });
                    row.col(|ui| {
                        ui.label(RichText::new(s("ip")).monospace().size(12.0));
                    });
                    row.col(|ui| {
                        ui.label(RichText::new(s("node.role")).monospace().size(12.0).color(p.fg2)).on_hover_text("m master · d data · i ingest · c coordinating…");
                    });
                    row.col(|ui| meter(ui, p, f("heap.percent"), 130.0));
                    row.col(|ui| meter(ui, p, f("ram.percent"), 130.0));
                    row.col(|ui| meter(ui, p, f("disk.used_percent"), 130.0));
                    row.col(|ui| {
                        ui.label(format!("{}%", s("cpu")));
                    });
                    row.col(|ui| {
                        ui.label(s("load_1m"));
                    });
                    row.col(|ui| {
                        ui.label(RichText::new(s("version")).color(p.fg2));
                    });
                });
            });
    }

    fn alias_map(&self) -> std::collections::HashMap<String, Vec<String>> {
        let mut m: std::collections::HashMap<String, Vec<String>> = Default::default();
        for a in self.aliases.as_ref().and_then(Value::as_array).into_iter().flatten() {
            if let (Some(al), Some(ix)) = (a["alias"].as_str(), a["index"].as_str()) {
                m.entry(ix.to_string()).or_default().push(al.to_string());
            }
        }
        m
    }

    fn indices_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, cluster: &str) -> Option<EsAct> {
        let mut act = None;
        let aliases = self.alias_map();
        let f = self.idx_filter.to_lowercase();
        let mut list: Vec<Value> = self
            .indices
            .as_ref()
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|i| {
                let n = i["index"].as_str().unwrap_or("");
                (self.show_hidden || !n.starts_with('.')) && (f.is_empty() || n.to_lowercase().contains(&f) || aliases.get(n).is_some_and(|a| a.iter().any(|x| x.to_lowercase().contains(&f))))
            })
            .collect();
        let (sk, sd) = self.idx_sort.clone();
        list.sort_by(|a, b| {
            let o = match sk.as_str() {
                "docs.count" | "store.size" | "pri" | "rep" => num(&a[&sk]).cmp(&num(&b[&sk])),
                _ => a[&sk].as_str().unwrap_or("").cmp(b[&sk].as_str().unwrap_or("")),
            };
            if sd { o.reverse() } else { o }
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            crate::icons::show(ui, "search", 14.0, p.fg3);
            ui.add(egui::TextEdit::singleline(&mut self.idx_filter).hint_text("Filter indices or aliases…").desired_width(260.0));
            ui.checkbox(&mut self.show_hidden, "Show hidden (.)");
            ui.label(RichText::new(format!("{} indices", list.len())).size(12.0).color(p.fg3));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(kit::primary("+ New index", p)).clicked() {
                    self.modal = Some(Modal::Create { name: String::new(), shards: "1".into(), replicas: "1".into(), mappings: String::new() });
                }
                let n = self.selected.len();
                if n > 0 {
                    let sel = self.selected.iter().cloned().collect::<Vec<_>>().join(",");
                    let b = kit::btn(ui, p, "chevron-down", &format!("{n} selected"));
                    egui::Popup::menu(&b).show(|ui| {
                        for (label, m, path) in [("Refresh", "POST", "_refresh"), ("Flush", "POST", "_flush"), ("Clear cache", "POST", "_cache/clear"), ("Force merge", "POST", "_forcemerge?max_num_segments=1"), ("Open", "POST", "_open"), ("Close", "POST", "_close")] {
                            if ui.button(label).clicked() {
                                self.run(ctx, format!("{label} ({n})"), m, &format!("/{}/{path}", sel), None, false);
                                ui.close();
                            }
                        }
                        ui.separator();
                        if ui.button(RichText::new(format!("Delete {n} indices…")).color(health_color("red"))).clicked() {
                            self.modal = Some(Modal::Confirm { text: format!("Delete these indices and all their documents?\n\n{}", sel.replace(',', "\n")), label: "Delete".into(), method: "DELETE".into(), path: format!("/{sel}") });
                            ui.close();
                        }
                    });
                    if kit::btn(ui, p, "x", "").on_hover_text("Clear selection").clicked() {
                        self.selected.clear();
                    }
                }
            });
        });
        ui.add_space(4.0);
        let cols = [("", ""), ("health", "Health"), ("index", "Index"), ("status", "Status"), ("docs.count", "Docs"), ("store.size", "Size"), ("pri", "Pri"), ("rep", "Rep"), ("aliases", "Aliases"), ("", "")];
        let mut sort_click: Option<String> = None;
        let mut menu_run: Option<(String, String, String, Option<String>, bool)> = None;
        let mut open_index: Option<String> = None;
        let mut search_in: Option<String> = None;
        TableBuilder::new(ui)
            .id_salt("es-indices")
            .striped(true)
            .resizable(true)
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .column(Column::exact(28.0))
            .column(Column::initial(80.0))
            .column(Column::initial(280.0).clip(true))
            .column(Column::initial(70.0))
            .column(Column::initial(100.0))
            .column(Column::initial(90.0))
            .column(Column::initial(44.0))
            .column(Column::initial(44.0))
            .column(Column::initial(180.0).clip(true))
            .column(Column::remainder())
            .header(26.0, |mut h| {
                for (k, t) in cols {
                    h.col(|ui| {
                        if k.is_empty() {
                            return;
                        }
                        let arrow = if self.idx_sort.0 == k { if self.idx_sort.1 { " ▼" } else { " ▲" } } else { "" };
                        if ui.add(egui::Label::new(RichText::new(format!("{t}{arrow}")).family(crate::theme::semibold()).color(p.fg2)).sense(egui::Sense::click())).clicked() && k != "aliases" {
                            sort_click = Some(k.to_string());
                        }
                    });
                }
            })
            .body(|body| {
                body.rows(30.0, list.len(), |mut row| {
                    let i = &list[row.index()];
                    let name = i["index"].as_str().unwrap_or("").to_string();
                    let closed = i["status"].as_str() == Some("close");
                    row.col(|ui| {
                        let mut on = self.selected.contains(&name);
                        if ui.checkbox(&mut on, "").changed() {
                            if on {
                                self.selected.insert(name.clone());
                            } else {
                                self.selected.remove(&name);
                            }
                        }
                    });
                    row.col(|ui| {
                        let h = i["health"].as_str().unwrap_or("");
                        if !h.is_empty() {
                            pill(ui, h, health_color(h));
                        }
                    });
                    row.col(|ui| {
                        let r = ui.add(egui::Label::new(RichText::new(&name).family(crate::theme::semibold()).color(if closed { p.fg3 } else { p.accent })).sense(egui::Sense::click()));
                        if r.clicked() {
                            search_in = Some(name.clone());
                        }
                        r.on_hover_text(format!("{}\nClick: search documents", i["uuid"].as_str().unwrap_or("")));
                    });
                    row.col(|ui| {
                        ui.label(RichText::new(i["status"].as_str().unwrap_or("")).color(if closed { health_color("yellow") } else { p.fg2 }));
                    });
                    row.col(|ui| {
                        ui.label(RichText::new(num(&i["docs.count"]).to_string()).monospace());
                    });
                    row.col(|ui| {
                        ui.label(size(num(&i["store.size"])));
                    });
                    row.col(|ui| {
                        ui.label(i["pri"].as_str().unwrap_or(""));
                    });
                    row.col(|ui| {
                        ui.label(i["rep"].as_str().unwrap_or(""));
                    });
                    row.col(|ui| {
                        if let Some(a) = aliases.get(&name) {
                            for x in a {
                                kit::badge(ui, p, x);
                            }
                        }
                    });
                    row.col(|ui| {
                        let b = kit::icon_btn(ui, p, "chevron-down", "Actions");
                        egui::Popup::menu(&b).show(|ui| {
                            ui.set_min_width(200.0);
                            if ui.button("Search documents").clicked() {
                                search_in = Some(name.clone());
                                ui.close();
                            }
                            if ui.button("Browse / edit as table").clicked() {
                                open_index = Some(name.clone());
                                ui.close();
                            }
                            ui.separator();
                            for (label, path) in [("Mapping", "_mapping"), ("Settings", "_settings"), ("Stats", "_stats"), ("Segments", "_segments")] {
                                if ui.button(label).clicked() {
                                    menu_run = Some((format!("{name} · {label}"), "GET".into(), format!("/{name}/{path}"), None, true));
                                    ui.close();
                                }
                            }
                            ui.separator();
                            for (label, path) in [("Refresh", "_refresh"), ("Flush", "_flush"), ("Clear cache", "_cache/clear"), ("Force merge", "_forcemerge?max_num_segments=1")] {
                                if ui.button(label).clicked() {
                                    menu_run = Some((format!("{label} {name}"), "POST".into(), format!("/{name}/{path}"), None, false));
                                    ui.close();
                                }
                            }
                            if ui.button(if closed { "Open index" } else { "Close index" }).clicked() {
                                menu_run = Some((format!("{} {name}", if closed { "Open" } else { "Close" }), "POST".into(), format!("/{name}/{}", if closed { "_open" } else { "_close" }), None, false));
                                ui.close();
                            }
                            if ui.button("Add alias…").clicked() {
                                self.modal = Some(Modal::Alias { index: name.clone(), alias: String::new() });
                                ui.close();
                            }
                            if ui.button("Copy name").clicked() {
                                ui.ctx().copy_text(name.clone());
                                ui.close();
                            }
                            ui.separator();
                            if ui.button(RichText::new("Delete index…").color(health_color("red"))).clicked() {
                                self.modal = Some(Modal::Confirm { text: format!("Delete index {name} and all its documents?"), label: "Delete".into(), method: "DELETE".into(), path: format!("/{name}") });
                                ui.close();
                            }
                        });
                    });
                });
            });
        if let Some(k) = sort_click {
            self.idx_sort = if self.idx_sort.0 == k { (k, !self.idx_sort.1) } else { (k.clone(), matches!(k.as_str(), "docs.count" | "store.size")) };
        }
        if let Some((label, m, path, body, show)) = menu_run {
            self.run(ctx, label, &m, &path, body.as_deref(), show);
        }
        if let Some(n) = open_index {
            act = Some(EsAct::OpenIndex(cluster.to_string(), n));
        }
        if let Some(n) = search_in {
            self.s_index = n;
            self.s_from = 0;
            self.view = View::Search;
            self.search(ctx);
        }
        act
    }

    fn search(&mut self, ctx: &egui::Context) {
        let idx = if self.s_index.trim().is_empty() { "_all".to_string() } else { self.s_index.trim().to_string() };
        let size: u64 = self.s_size.trim().parse().unwrap_or(50).clamp(1, 10000);
        let q = self.s_query.trim();
        let body = if q.starts_with('{') {
            // A full body or just a query object.
            match serde_json::from_str::<Value>(q) {
                Ok(mut v) if v.get("query").is_some() || v.get("aggs").is_some() || v.get("sort").is_some() => {
                    v["from"] = json!(self.s_from);
                    v.as_object_mut().map(|o| o.entry("size").or_insert(json!(size)));
                    v
                }
                Ok(v) => json!({ "query": v, "from": self.s_from, "size": size }),
                Err(e) => {
                    self.note = Some((format!("Invalid JSON query: {e}"), true));
                    return;
                }
            }
        } else if q.is_empty() {
            json!({ "query": { "match_all": {} }, "from": self.s_from, "size": size, "track_total_hits": true })
        } else {
            json!({ "query": { "query_string": { "query": q } }, "from": self.s_from, "size": size, "track_total_hits": true })
        };
        self.s_req = Some(es(ctx, &self.conn, "POST", &format!("/{idx}/_search"), Some(&body.to_string())));
    }

    fn search_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        if self.s_pending_demo && self.indices.is_some() {
            self.s_pending_demo = false;
            self.search(ctx);
        }
        let names: Vec<String> = self.indices.as_ref().and_then(Value::as_array).into_iter().flatten().filter_map(|i| i["index"].as_str()).filter(|n| !n.starts_with('.')).map(str::to_string).collect();
        let mut go = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            egui::ComboBox::from_id_salt("es-s-index").width(220.0).selected_text(if self.s_index.is_empty() { "All indices" } else { self.s_index.as_str() }).height(400.0).show_ui(ui, |ui| {
                if ui.selectable_label(self.s_index.is_empty(), "All indices").clicked() {
                    self.s_index.clear();
                    go = true;
                }
                for n in &names {
                    if ui.selectable_label(self.s_index == *n, n).clicked() {
                        self.s_index = n.clone();
                        go = true;
                    }
                }
            });
            let r = ui.add(egui::TextEdit::singleline(&mut self.s_query).hint_text("Lucene: status:active AND price:>100   or JSON: {\"match\": {\"name\": \"x\"}}").font(egui::TextStyle::Monospace).desired_width(ui.available_width() - 260.0));
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                go = true;
            }
            ui.label(RichText::new("size").color(p.fg3));
            ui.add(egui::TextEdit::singleline(&mut self.s_size).desired_width(44.0));
            if ui.add(kit::primary("Search", p)).clicked() {
                go = true;
            }
            ui.checkbox(&mut self.s_json, "JSON");
        });
        if go {
            self.s_from = 0;
            self.search(ctx);
        }
        ui.add_space(4.0);
        if self.s_req.is_some() {
            ui.spinner();
        }
        let Some(res) = self.s_res.clone() else {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| ui.label(RichText::new("Pick an index and search. Empty query = all documents.").color(p.fg3)));
            return;
        };
        let rs = &res["results"][0];
        let msg = rs["message"].as_str().unwrap_or("").to_string();
        let total: u64 = msg.split(" of ").nth(1).and_then(|x| x.split_whitespace().next()).and_then(|x| x.parse().ok()).unwrap_or(0);
        let size: u64 = self.s_size.trim().parse().unwrap_or(50).max(1);
        ui.horizontal(|ui| {
            ui.label(RichText::new(&msg).size(12.0).color(p.fg2));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let last = total.saturating_sub(1) / size;
                let page = self.s_from / size;
                if kit::icon_btn(ui, p, "chevron-right", "Next").clicked() && page < last {
                    self.s_from += size;
                    self.search(ctx);
                }
                ui.label(RichText::new(format!("{} / {}", page + 1, last + 1)).size(12.0));
                if kit::icon_btn(ui, p, "chevron-left", "Previous").clicked() && page > 0 {
                    self.s_from -= size;
                    self.search(ctx);
                }
            });
        });
        if self.s_json {
            let mut text = serde_json::to_string_pretty(&raw(&res)).unwrap_or_default();
            egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
                ui.add(egui::TextEdit::multiline(&mut text).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY));
            });
        } else {
            grid_ui(ui, p, rs, ("es-search", "s"), &[], &mut GridOut::default(), None);
        }
    }

    fn rest_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        let mut send = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            egui::ComboBox::from_id_salt("es-r-m").width(80.0).selected_text(&self.r_method).show_ui(ui, |ui| {
                for m in ["GET", "POST", "PUT", "DELETE", "HEAD"] {
                    ui.selectable_value(&mut self.r_method, m.to_string(), m);
                }
            });
            let r = ui.add(egui::TextEdit::singleline(&mut self.r_path).font(egui::TextStyle::Monospace).desired_width(ui.available_width() - 190.0));
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                send = true;
            }
            if ui.add(kit::primary("Send", p)).on_hover_text("Ctrl+Enter").clicked() {
                send = true;
            }
            let ex = kit::btn(ui, p, "chevron-down", "Examples");
            egui::Popup::menu(&ex).show(|ui| {
                ui.set_min_width(300.0);
                for (m, path, body) in EXAMPLES {
                    if ui.button(RichText::new(format!("{m} {path}")).monospace()).clicked() {
                        self.r_method = m.to_string();
                        self.r_path = path.to_string();
                        self.r_body = body.to_string();
                        ui.close();
                    }
                }
                if !self.r_hist.is_empty() {
                    ui.separator();
                    ui.label(RichText::new("History").size(11.0).color(p.fg3));
                    for (m, path, body) in self.r_hist.clone().iter().rev().take(15) {
                        if ui.button(RichText::new(format!("{m} {path}")).monospace()).clicked() {
                            self.r_method = m.clone();
                            self.r_path = path.clone();
                            self.r_body = body.clone();
                            ui.close();
                        }
                    }
                }
            });
        });
        if ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Enter)) {
            send = true;
        }
        // Completion words: the DSL, plus the fields of the index named in the path.
        let index = self.r_path.trim_start_matches('/').split(['/', '?']).next().unwrap_or("").to_string();
        let index = if index.starts_with('_') || index.is_empty() { String::new() } else { index };
        if let Some((i, r)) = self.r_words_req.as_ref().and_then(|(i, p)| p.poll().map(|r| (i.clone(), r))) {
            self.r_words_req = None;
            let fields = r.map(|v| mapping_fields(&raw(&v))).unwrap_or_default();
            self.r_words = fields.into_iter().map(|f| (f, "column")).chain(DSL.iter().map(|k| (k.to_string(), "keyword"))).collect();
            self.r_words_for = Some(i);
        }
        if self.r_words.is_empty() {
            self.r_words = DSL.iter().map(|k| (k.to_string(), "keyword")).collect();
        }
        if self.r_words_for.as_ref() != Some(&index) && self.r_words_req.as_ref().is_none_or(|(i, _)| *i != index) && !index.contains('*') {
            if index.is_empty() {
                self.r_words = DSL.iter().map(|k| (k.to_string(), "keyword")).collect();
                self.r_words_for = Some(index);
            } else {
                self.r_words_req = Some((index.clone(), es(ctx, &self.conn, "GET", &format!("/{index}/_mapping"), None)));
            }
        }
        if send && self.r_req.is_none() {
            let path = if self.r_path.starts_with('/') { self.r_path.clone() } else { format!("/{}", self.r_path) };
            self.r_hist.retain(|h| !(h.0 == self.r_method && h.1 == path && h.2 == self.r_body));
            self.r_hist.push((self.r_method.clone(), path.clone(), self.r_body.clone()));
            self.r_req = Some((es(ctx, &self.conn, &self.r_method, &path, Some(&self.r_body)), std::time::Instant::now()));
        }
        ui.add_space(4.0);
        let avail = ui.available_size();
        ui.horizontal_top(|ui| {
            let w = (avail.x - 12.0) / 2.0;
            ui.allocate_ui(egui::vec2(w, avail.y), |ui| {
                ui.label(RichText::new("BODY").size(11.0).family(crate::theme::semibold()).color(p.fg3));
                let id = egui::Id::NULL.with(("es-r-body", &self.conn));
                self.r_complete.keys(ctx, id, &mut self.r_body);
                let out = egui::ScrollArea::vertical()
                    .id_salt("es-r-body")
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        egui::TextEdit::multiline(&mut self.r_body)
                            .id(id)
                            .font(egui::TextStyle::Monospace)
                            .hint_text("{ \"query\": { \"match_all\": {} } }")
                            .code_editor()
                            .min_size(egui::vec2(w, avail.y - 30.0))
                            .desired_width(w)
                            .show(ui)
                    })
                    .inner;
                self.r_complete.after(ui, p, &out, id, &mut self.r_body, &[], &self.r_words);
            });
            ui.allocate_ui(egui::vec2(w, avail.y), |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("RESPONSE").size(11.0).family(crate::theme::semibold()).color(p.fg3));
                    if self.r_req.is_some() {
                        ui.spinner();
                    } else if let Some(r) = &self.r_res {
                        let ok = r.is_ok();
                        pill(ui, if ok { "OK" } else { "Error" }, if ok { health_color("green") } else { health_color("red") });
                        ui.label(RichText::new(format!("{} ms", self.r_ms)).size(11.5).color(p.fg3));
                    }
                });
                match &self.r_res {
                    Some(Ok(v)) => {
                        let rs = &v["results"][0];
                        if rs["columns"].as_array().map_or(0, Vec::len) > 1 || rs["message"].is_string() {
                            if let Some(m) = rs["message"].as_str() {
                                ui.label(RichText::new(m).size(12.0).color(p.fg2));
                            }
                            grid_ui(ui, p, rs, ("es-rest", "r"), &[], &mut GridOut::default(), None);
                        } else {
                            let mut text = serde_json::to_string_pretty(&raw(v)).unwrap_or_default();
                            egui::ScrollArea::both().id_salt("es-r-res").auto_shrink(false).show(ui, |ui| {
                                ui.add(egui::TextEdit::multiline(&mut text).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY).code_editor());
                            });
                        }
                    }
                    Some(Err(e)) => {
                        ui.label(RichText::new(e).monospace().color(health_color("red")));
                    }
                    None => {
                        ui.label(RichText::new("Send a request to see the answer. Examples are in the menu.").color(p.fg3));
                    }
                }
            });
        });
    }

    /// Manage: aliases, index templates, ILM policies and snapshots.
    fn manage_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        let before = self.mg;
        ui.horizontal(|ui| {
            kit::tabs(ui, p, &mut self.mg, &[(Mg::Aliases, "Aliases"), (Mg::Templates, "Templates"), (Mg::Ilm, "ILM"), (Mg::Snapshots, "Snapshots")]);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if kit::icon_btn(ui, p, "refresh", "Refresh").clicked() {
                    self.mg_loaded = None;
                    self.snaps = None;
                }
                let new = match self.mg {
                    Mg::Aliases => None,
                    Mg::Templates => Some((crate::i18n::t("Template mới"), "PUT", "/_index_template/my-template", "{\n  \"index_patterns\": [\"logs-*\"],\n  \"priority\": 100,\n  \"template\": {\n    \"settings\": { \"number_of_shards\": 1 },\n    \"mappings\": { \"properties\": { \"@timestamp\": { \"type\": \"date\" } } }\n  }\n}")),
                    Mg::Ilm => Some((crate::i18n::t("Policy ILM mới"), "PUT", "/_ilm/policy/my-policy", "{\n  \"policy\": {\n    \"phases\": {\n      \"hot\": { \"actions\": { \"rollover\": { \"max_age\": \"7d\", \"max_size\": \"50gb\" } } },\n      \"delete\": { \"min_age\": \"30d\", \"actions\": { \"delete\": {} } }\n    }\n  }\n}")),
                    Mg::Snapshots => Some((crate::i18n::t("Repository mới"), "PUT", "/_snapshot/my-repo", "{\n  \"type\": \"fs\",\n  \"settings\": { \"location\": \"my-repo\" }\n}")),
                };
                if let Some((title, m, path, body)) = new {
                    if ui.add(kit::primary(format!("+ {title}"), p)).clicked() {
                        self.modal = Some(Modal::Editor { title: title.to_string(), method: m.into(), path: path.into(), body: body.into() });
                    }
                }
                if self.mg == Mg::Snapshots && !self.snap_repo.is_empty() && ui.button(crate::i18n::t("Tạo snapshot")).clicked() {
                    let name = format!("snap-{}", chrono::Local::now().format("%Y%m%d-%H%M%S"));
                    self.modal = Some(Modal::Editor {
                        title: crate::i18n::t("Tạo snapshot").to_string(),
                        method: "PUT".into(),
                        path: format!("/_snapshot/{}/{name}?wait_for_completion=false", self.snap_repo),
                        body: "{\n  \"indices\": \"*\",\n  \"ignore_unavailable\": true,\n  \"include_global_state\": false\n}".into(),
                    });
                }
            });
        });
        ui.add_space(6.0);
        if self.mg != before {
            self.mg_loaded = None;
        }
        // Load the section.
        if self.mg_loaded != Some(self.mg) {
            self.mg_loaded = Some(self.mg);
            self.mg_data = None;
            self.mg_data2 = None;
            self.mg_req2 = None;
            let c = self.conn.clone();
            self.mg_req = Some(match self.mg {
                Mg::Aliases => es(ctx, &c, "GET", "/_alias", None),
                Mg::Templates => {
                    self.mg_req2 = Some(es(ctx, &c, "GET", "/_template", None));
                    es(ctx, &c, "GET", "/_index_template", None)
                }
                Mg::Ilm => es(ctx, &c, "GET", "/_ilm/policy", None),
                Mg::Snapshots => es(ctx, &c, "GET", "/_snapshot", None),
            });
        }
        if let Some(r) = self.mg_req.as_ref().and_then(Pending::poll) {
            self.mg_req = None;
            self.mg_data = Some(r.map(|v| raw(&v)));
        }
        if let Some(r) = self.mg_req2.as_ref().and_then(Pending::poll) {
            self.mg_req2 = None;
            self.mg_data2 = r.ok().map(|v| raw(&v));
        }
        if let Some(r) = self.snaps_req.as_ref().and_then(Pending::poll) {
            self.snaps_req = None;
            self.snaps = Some(r.map(|v| raw(&v)));
        }
        let data = match &self.mg_data {
            None => {
                kit::skeleton(ui, p, 5);
                return;
            }
            Some(Err(e)) => {
                ui.label(RichText::new(e).color(health_color("red")));
                if self.mg == Mg::Ilm {
                    ui.label(RichText::new(crate::i18n::t("ILM có từ Elasticsearch 6.6 (OpenSearch dùng ISM: /_plugins/_ism).")).size(12.0).color(p.fg3));
                }
                return;
            }
            Some(Ok(v)) => v.clone(),
        };
        let mut modal = None;
        let mut confirm: Option<(String, String, String, String)> = None;
        let head = |ui: &mut egui::Ui, cols: &[&str]| {
            for c in cols {
                ui.label(RichText::new(c.to_uppercase()).size(11.0).family(crate::theme::semibold()).color(p.fg3));
            }
            ui.end_row();
        };
        let json_btn = |ui: &mut egui::Ui, title: String, v: &Value, modal: &mut Option<Modal>| {
            if ui.small_button("JSON").clicked() {
                *modal = Some(Modal::Json { title, text: serde_json::to_string_pretty(v).unwrap_or_default() });
            }
        };
        egui::ScrollArea::vertical().id_salt("es-mg").auto_shrink(false).show(ui, |ui| match self.mg {
            Mg::Aliases => {
                let mut rows: Vec<(String, String, bool, Value)> = vec![];
                for (index, v) in data.as_object().into_iter().flatten() {
                    for (alias, a) in v["aliases"].as_object().into_iter().flatten() {
                        rows.push((alias.clone(), index.clone(), a["is_write_index"].as_bool().unwrap_or(false), a.clone()));
                    }
                }
                rows.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
                if rows.is_empty() {
                    ui.label(RichText::new(crate::i18n::t("Chưa có alias. Thêm alias từ tab Indices (menu của index).")).color(p.fg3));
                    return;
                }
                egui::Grid::new("es-al").striped(true).num_columns(4).spacing([24.0, 6.0]).show(ui, |ui| {
                    head(ui, &["alias", "index", "write", ""]);
                    for (alias, index, w, a) in &rows {
                        ui.label(RichText::new(alias).monospace().strong());
                        ui.label(RichText::new(index).monospace());
                        ui.label(if *w { "✓" } else { "" });
                        ui.horizontal(|ui| {
                            json_btn(ui, format!("{alias} → {index}"), a, &mut modal);
                            if ui.small_button(crate::i18n::t("Gỡ")).clicked() {
                                let body = json!({ "actions": [ { "remove": { "index": index, "alias": alias } } ] }).to_string();
                                modal = Some(Modal::Editor { title: format!("{} {alias}", crate::i18n::t("Gỡ alias")), method: "POST".into(), path: "/_aliases".into(), body });
                            }
                        });
                        ui.end_row();
                    }
                });
            }
            Mg::Templates => {
                let mut rows: Vec<(String, String, String, &'static str, Value)> = vec![];
                for t in data["index_templates"].as_array().into_iter().flatten() {
                    let it = &t["index_template"];
                    let pats = it["index_patterns"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")).unwrap_or_default();
                    rows.push((t["name"].as_str().unwrap_or("").to_string(), pats, it["priority"].to_string().replace("null", ""), "index", it.clone()));
                }
                for (name, it) in self.mg_data2.as_ref().and_then(Value::as_object).into_iter().flatten() {
                    let pats = it["index_patterns"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")).unwrap_or_default();
                    rows.push((name.clone(), pats, it["order"].to_string().replace("null", ""), "legacy", it.clone()));
                }
                // System templates (names starting with "." ) last.
                rows.sort_by_key(|r| (r.0.starts_with('.'), r.0.clone()));
                if rows.is_empty() {
                    ui.label(RichText::new(crate::i18n::t("Chưa có template.")).color(p.fg3));
                    return;
                }
                egui::Grid::new("es-tpl").striped(true).num_columns(5).spacing([24.0, 6.0]).show(ui, |ui| {
                    head(ui, &["name", "patterns", "priority", "kind", ""]);
                    for (name, pats, prio, kind, v) in &rows {
                        ui.label(RichText::new(name).monospace().strong());
                        ui.label(RichText::new(pats).monospace().size(12.0));
                        ui.label(prio.as_str());
                        ui.label(RichText::new(*kind).size(11.5).color(p.fg3));
                        ui.horizontal(|ui| {
                            json_btn(ui, name.clone(), v, &mut modal);
                            let base = if *kind == "index" { "/_index_template" } else { "/_template" };
                            if ui.small_button(crate::i18n::t("Sửa")).clicked() {
                                let mut body = v.clone();
                                if let Some(o) = body.as_object_mut() {
                                    o.remove("composed_of").filter(|c| c.as_array().is_some_and(|a| !a.is_empty())).map(|c| o.insert("composed_of".into(), c));
                                }
                                modal = Some(Modal::Editor { title: format!("Template {name}"), method: "PUT".into(), path: format!("{base}/{name}"), body: serde_json::to_string_pretty(&body).unwrap_or_default() });
                            }
                            if ui.small_button(crate::i18n::t("Xoá")).clicked() {
                                confirm = Some((format!("{} {name}?", crate::i18n::t("Xoá template")), "Delete".into(), "DELETE".into(), format!("{base}/{name}")));
                            }
                        });
                        ui.end_row();
                    }
                });
            }
            Mg::Ilm => {
                let mut rows: Vec<(&String, &Value)> = data.as_object().into_iter().flatten().collect();
                rows.sort_by_key(|r| (r.0.starts_with('.'), r.0.clone()));
                if rows.is_empty() {
                    ui.label(RichText::new(crate::i18n::t("Chưa có policy.")).color(p.fg3));
                    return;
                }
                egui::Grid::new("es-ilm").striped(true).num_columns(5).spacing([24.0, 6.0]).show(ui, |ui| {
                    head(ui, &["policy", "phases", "version", "indices", ""]);
                    for (name, v) in rows {
                        let phases = v["policy"]["phases"].as_object().map(|o| o.keys().cloned().collect::<Vec<_>>().join(" → ")).unwrap_or_default();
                        let used = v["in_use_by"]["indices"].as_array().map_or(0, Vec::len);
                        ui.label(RichText::new(name).monospace().strong());
                        ui.label(RichText::new(phases).size(12.0));
                        ui.label(v["version"].to_string());
                        ui.label(used.to_string());
                        ui.horizontal(|ui| {
                            json_btn(ui, name.clone(), v, &mut modal);
                            if ui.small_button(crate::i18n::t("Sửa")).clicked() {
                                let body = json!({ "policy": v["policy"] });
                                modal = Some(Modal::Editor { title: format!("ILM {name}"), method: "PUT".into(), path: format!("/_ilm/policy/{name}"), body: serde_json::to_string_pretty(&body).unwrap_or_default() });
                            }
                            if ui.add_enabled(used == 0, egui::Button::new(crate::i18n::t("Xoá")).small()).on_disabled_hover_text(crate::i18n::t("Policy đang được index dùng")).clicked() {
                                confirm = Some((format!("{} {name}?", crate::i18n::t("Xoá policy")), "Delete".into(), "DELETE".into(), format!("/_ilm/policy/{name}")));
                            }
                        });
                        ui.end_row();
                    }
                });
            }
            Mg::Snapshots => {
                let repos: Vec<(&String, &Value)> = data.as_object().into_iter().flatten().collect();
                if repos.is_empty() {
                    ui.label(RichText::new(crate::i18n::t("Chưa có repository. Tạo một repository (cần path.repo trong elasticsearch.yml với loại fs).")).color(p.fg3));
                    return;
                }
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("REPOSITORY").size(11.0).family(crate::theme::semibold()).color(p.fg3));
                    for (name, v) in &repos {
                        let on = self.snap_repo == **name;
                        if ui.selectable_label(on, format!("{name}  ·  {}", v["type"].as_str().unwrap_or(""))).clicked() && !on {
                            self.snap_repo = (*name).clone();
                            self.snaps = None;
                        }
                    }
                });
                if self.snap_repo.is_empty() || !repos.iter().any(|r| *r.0 == self.snap_repo) {
                    self.snap_repo = repos[0].0.clone();
                    self.snaps = None;
                }
                if self.snaps.is_none() && self.snaps_req.is_none() {
                    self.snaps_req = Some(es(ctx, &self.conn, "GET", &format!("/_snapshot/{}/_all", self.snap_repo), None));
                }
                ui.add_space(6.0);
                match &self.snaps {
                    None => kit::skeleton(ui, p, 3),
                    Some(Err(e)) => {
                        ui.label(RichText::new(e).color(health_color("red")));
                    }
                    Some(Ok(v)) => {
                        let mut list: Vec<Value> = v["snapshots"].as_array().cloned().unwrap_or_default();
                        list.reverse();
                        if list.is_empty() {
                            ui.label(RichText::new(crate::i18n::t("Repository chưa có snapshot.")).color(p.fg3));
                        }
                        egui::Grid::new("es-snap").striped(true).num_columns(6).spacing([24.0, 6.0]).show(ui, |ui| {
                            head(ui, &["snapshot", "state", "indices", "start", "duration", ""]);
                            for s in &list {
                                let name = s["snapshot"].as_str().unwrap_or("");
                                let state = s["state"].as_str().unwrap_or("");
                                ui.label(RichText::new(name).monospace().strong());
                                pill(ui, state, match state {
                                    "SUCCESS" => health_color("green"),
                                    "IN_PROGRESS" | "PARTIAL" => health_color("yellow"),
                                    _ => health_color("red"),
                                });
                                ui.label(s["indices"].as_array().map_or(0, Vec::len).to_string());
                                ui.label(RichText::new(s["start_time"].as_str().unwrap_or("").replace('T', " ").chars().take(19).collect::<String>()).size(12.0));
                                ui.label(format!("{:.1} s", s["duration_in_millis"].as_f64().unwrap_or(0.0) / 1000.0));
                                ui.horizontal(|ui| {
                                    json_btn(ui, name.to_string(), s, &mut modal);
                                    if ui.small_button(crate::i18n::t("Khôi phục")).clicked() {
                                        let body = "{\n  \"indices\": \"*\",\n  \"ignore_unavailable\": true,\n  \"include_global_state\": false,\n  \"rename_pattern\": \"(.+)\",\n  \"rename_replacement\": \"restored-$1\"\n}";
                                        modal = Some(Modal::Editor { title: format!("{} {name}", crate::i18n::t("Khôi phục")), method: "POST".into(), path: format!("/_snapshot/{}/{name}/_restore", self.snap_repo), body: body.into() });
                                    }
                                    if ui.small_button(crate::i18n::t("Xoá")).clicked() {
                                        confirm = Some((format!("{} {name}?", crate::i18n::t("Xoá snapshot")), "Delete".into(), "DELETE".into(), format!("/_snapshot/{}/{name}", self.snap_repo)));
                                    }
                                });
                                ui.end_row();
                            }
                        });
                    }
                }
            }
        });
        if let Some(m) = modal {
            self.modal = Some(m);
        }
        if let Some((text, label, method, path)) = confirm {
            self.modal = Some(Modal::Confirm { text, label, method, path });
        }
    }

    fn modal_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(mut m) = self.modal.take() else { return };
        let mut close = false;
        let mut run: Option<(String, String, String, Option<String>)> = None;
        let r = egui::Modal::new(egui::Id::NULL.with("es-modal")).frame(egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18)).show(ctx, |ui| {
            match &mut m {
                Modal::Json { title, text } => {
                    ui.set_width(720.0);
                    ui.label(RichText::new(title.as_str()).family(crate::theme::semibold()).size(16.0));
                    ui.add_space(8.0);
                    egui::ScrollArea::both().max_height(480.0).show(ui, |ui| {
                        ui.add(egui::TextEdit::multiline(text).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY).code_editor());
                    });
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Copy").clicked() {
                            ui.ctx().copy_text(text.clone());
                        }
                        if ui.button("Close").clicked() {
                            close = true;
                        }
                    });
                }
                Modal::Create { name, shards, replicas, mappings } => {
                    ui.set_width(520.0);
                    ui.label(RichText::new("New index").family(crate::theme::semibold()).size(16.0));
                    ui.add_space(8.0);
                    egui::Grid::new("es-create").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                        ui.label("Name");
                        ui.add(egui::TextEdit::singleline(name).hint_text("lowercase, no spaces").desired_width(300.0));
                        ui.end_row();
                        ui.label("Shards");
                        ui.add(egui::TextEdit::singleline(shards).desired_width(60.0));
                        ui.end_row();
                        ui.label("Replicas");
                        ui.add(egui::TextEdit::singleline(replicas).desired_width(60.0));
                        ui.end_row();
                    });
                    ui.label(RichText::new("Mappings (optional JSON)").size(12.0).color(p.fg3));
                    ui.add(egui::TextEdit::multiline(mappings).font(egui::TextStyle::Monospace).desired_rows(6).desired_width(f32::INFINITY).hint_text("{ \"properties\": { \"title\": { \"type\": \"text\" } } }"));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.add_enabled(!name.trim().is_empty(), kit::primary("Create", p)).clicked() {
                            let mut body = json!({ "settings": { "number_of_shards": shards.trim().parse::<u32>().unwrap_or(1), "number_of_replicas": replicas.trim().parse::<u32>().unwrap_or(1) } });
                            if let Ok(mp) = serde_json::from_str::<Value>(mappings.trim()) {
                                body["mappings"] = mp;
                            }
                            run = Some((format!("Create {}", name.trim()), "PUT".into(), format!("/{}", name.trim()), Some(body.to_string())));
                            close = true;
                        }
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                }
                Modal::Confirm { text, label, method, path } => {
                    ui.set_width(460.0);
                    ui.label(RichText::new("Confirm").family(crate::theme::semibold()).size(16.0));
                    ui.add_space(6.0);
                    ui.label(text.as_str());
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui.add(egui::Button::new(RichText::new(label.as_str()).color(Color32::WHITE)).fill(health_color("red"))).clicked() {
                            run = Some((format!("{label} {path}"), method.clone(), path.clone(), None));
                            close = true;
                        }
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                }
                Modal::Editor { title, method, path, body } => {
                    ui.set_width(680.0);
                    ui.label(RichText::new(title.as_str()).family(crate::theme::semibold()).size(16.0));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        egui::ComboBox::from_id_salt("es-ed-m").width(80.0).selected_text(method.as_str()).show_ui(ui, |ui| {
                            for m in ["PUT", "POST"] {
                                ui.selectable_value(method, m.to_string(), m);
                            }
                        });
                        ui.add(egui::TextEdit::singleline(path).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY));
                    });
                    egui::ScrollArea::vertical().max_height(380.0).show(ui, |ui| {
                        ui.add(egui::TextEdit::multiline(body).font(egui::TextStyle::Monospace).desired_rows(16).desired_width(f32::INFINITY).code_editor());
                    });
                    let valid = body.trim().is_empty() || serde_json::from_str::<Value>(body).is_ok();
                    if !valid {
                        ui.label(RichText::new(crate::i18n::t("JSON không hợp lệ")).size(12.0).color(health_color("red")));
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.add_enabled(valid && !path.trim().is_empty(), kit::primary(crate::i18n::t("Gửi"), p)).clicked() {
                            run = Some((title.clone(), method.clone(), path.trim().to_string(), Some(body.clone())));
                            close = true;
                        }
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                }
                Modal::Alias { index, alias } => {
                    ui.set_width(420.0);
                    ui.label(RichText::new(format!("Add alias to {index}")).family(crate::theme::semibold()).size(16.0));
                    ui.add_space(6.0);
                    ui.add(egui::TextEdit::singleline(alias).hint_text("alias name").desired_width(f32::INFINITY));
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui.add_enabled(!alias.trim().is_empty(), kit::primary("Add", p)).clicked() {
                            let body = json!({ "actions": [ { "add": { "index": index, "alias": alias.trim() } } ] });
                            run = Some((format!("Alias {}", alias.trim()), "POST".into(), "/_aliases".into(), Some(body.to_string())));
                            close = true;
                        }
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                }
            }
        });
        if r.should_close() {
            close = true;
        }
        if let Some((label, method, path, body)) = run {
            self.selected.clear();
            self.run(ctx, label, &method, &path, body.as_deref(), false);
        }
        if !close {
            self.modal = Some(m);
        }
    }
}
