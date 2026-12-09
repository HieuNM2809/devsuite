//! API client, native. Reads the Relay workspace (collections, environments, globals) through
//! Relay's own API with DevSuite's built-in session, sends requests directly from Rust (reqwest),
//! and writes changes back to Relay only when you save (Ctrl+S).
//!
//! Supported: methods, {{variables}} (environment, collection, globals, {{$guid}} {{$timestamp}}
//! {{$isoTimestamp}} {{$randomInt}}), :path variables, headers, raw / JSON / urlencoded / form-data
//! (text fields) / GraphQL bodies, auth none / inherit / bearer / basic / API key.
//! Not yet: pre-request and test scripts, file uploads, OAuth 2, WebSocket.

use crate::backend::{self, Pending};
use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText};
use serde_json::{json, Value};
use std::collections::HashMap;

const METHODS: [&str; 7] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];

fn method_color(m: &str) -> Color32 {
    match m {
        "GET" => Color32::from_rgb(0x2e, 0xa0, 0x43),
        "POST" => Color32::from_rgb(0xd2, 0x99, 0x22),
        "PUT" => Color32::from_rgb(0x2f, 0x6f, 0xe4),
        "PATCH" => Color32::from_rgb(0x8a, 0x57, 0xe5),
        "DELETE" => Color32::from_rgb(0xcf, 0x22, 0x2e),
        _ => Color32::from_rgb(0x6e, 0x77, 0x81),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum ReqTab {
    Params,
    Headers,
    Body,
    Auth,
}

#[derive(Clone, Copy, PartialEq)]
enum ResTab {
    Body,
    Headers,
}

struct Tab {
    /// Request id in the workspace (None = a new request not saved yet).
    id: Option<String>,
    req: Value,
    dirty: bool,
    req_tab: ReqTab,
    res_tab: ResTab,
    pretty: bool,
    sending: Option<Pending>,
    response: Option<Value>,
    error: Option<String>,
}

impl Tab {
    fn new(id: Option<String>, req: Value) -> Self {
        Self { id, req, dirty: false, req_tab: ReqTab::Params, res_tab: ResTab::Body, pretty: true, sending: None, response: None, error: None }
    }
}

pub struct Api {
    state: Option<Value>,
    load: Option<Pending>,
    save: Option<Pending>,
    status: Option<(String, bool)>,
    tabs: Vec<Tab>,
    active: usize,
    filter: String,
    /// Test switch DEVSUITE_NATIVE_API_SEND=<url>: once the workspace is loaded, opens a new
    /// GET request for that URL and sends it.
    demo: Option<String>,
}

async fn relay_call(method: reqwest::Method, path: &'static str, body: Option<Value>) -> Result<Value, String> {
    let (url, sid) = backend::relay_session().await?;
    let client = reqwest::Client::new();
    let mut rq = client.request(method, format!("{}{}", url.trim_end_matches('/'), path)).header("X-Relay", "1").header("Cookie", format!("relay_sid={sid}"));
    if let Some(b) = body {
        rq = rq.header("Content-Type", "application/json").body(b.to_string());
    }
    let r = rq.send().await.map_err(|e| e.to_string())?;
    let status = r.status();
    let v: Value = r.json().await.map_err(|e| e.to_string())?;
    if status.is_success() {
        Ok(v)
    } else {
        Err(v["error"].as_str().map(str::to_string).unwrap_or_else(|| status.to_string()))
    }
}

impl Api {
    pub fn new(ctx: &egui::Context) -> Self {
        Self {
            state: None,
            load: Some(backend::spawn(ctx, relay_call(reqwest::Method::GET, "/api/state", None))),
            save: None,
            status: None,
            tabs: vec![],
            active: 0,
            filter: String::new(),
            demo: std::env::var("DEVSUITE_NATIVE_API_SEND").ok(),
        }
    }

    fn poll(&mut self) {
        if let Some(r) = self.load.as_ref().and_then(Pending::poll) {
            self.load = None;
            match r {
                Ok(v) => self.state = Some(v["state"].clone()).filter(|s| s.is_object()).or(Some(json!({ "collections": [], "environments": [], "globals": [] }))),
                Err(e) => self.status = Some((format!("Could not load the Relay workspace: {e}"), true)),
            }
        }
        if let Some(r) = self.save.as_ref().and_then(Pending::poll) {
            self.save = None;
            self.status = Some(match r {
                Ok(v) if v["readOnly"].as_bool() == Some(true) => ("Your Relay workspace is read-only: not saved".into(), true),
                Ok(_) => ("Saved to Relay".into(), false),
                Err(e) => (format!("Not saved: {e}"), true),
            });
        }
        for t in &mut self.tabs {
            if let Some(r) = t.sending.as_ref().and_then(Pending::poll) {
                t.sending = None;
                match r {
                    Ok(v) => {
                        t.response = Some(v);
                        t.error = None;
                    }
                    Err(e) => {
                        t.response = None;
                        t.error = Some(e);
                    }
                }
            }
        }
    }

    fn open(&mut self, req: &Value) {
        let id = req["id"].as_str().map(str::to_string);
        if let Some(i) = self.tabs.iter().position(|t| t.id.is_some() && t.id == id) {
            self.active = i;
            return;
        }
        self.tabs.push(Tab::new(id, req.clone()));
        self.active = self.tabs.len() - 1;
    }

    fn new_request(&mut self) {
        self.tabs.push(Tab::new(
            None,
            json!({ "type": "request", "name": "Untitled Request", "method": "GET", "url": "", "headers": [], "params": [], "pathVars": [],
                    "body": { "mode": "none", "raw": "", "rawLang": "json", "formdata": [], "urlencoded": [], "graphql": { "query": "", "variables": "" } },
                    "auth": { "type": "inherit" } }),
        ));
        self.active = self.tabs.len() - 1;
    }

    /// Writes the tab's request into the workspace (or into the first collection when it is new) and saves.
    fn save_tab(&mut self, ctx: &egui::Context, i: usize) {
        let Some(state) = self.state.as_mut() else { return };
        let t = &mut self.tabs[i];
        let mut req = t.req.clone();
        match &t.id {
            Some(id) => {
                if !replace_node(state.get_mut("collections").unwrap_or(&mut Value::Null), id, &req) {
                    self.status = Some(("This request no longer exists in Relay".into(), true));
                    return;
                }
            }
            None => {
                let id = format!("{:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
                req["id"] = json!(id);
                let cols = state["collections"].as_array_mut();
                let Some(first) = cols.and_then(|c| c.first_mut()) else {
                    self.status = Some(("Create a collection in Relay first".into(), true));
                    return;
                };
                if !first["items"].is_array() {
                    first["items"] = json!([]);
                }
                first["items"].as_array_mut().unwrap().push(req.clone());
                t.id = Some(id);
                t.req = req;
            }
        }
        t.dirty = false;
        let body = json!({ "state": state });
        self.status = Some(("Saving…".into(), false));
        self.save = Some(backend::spawn(ctx, relay_call(reqwest::Method::PUT, "/api/state", Some(body))));
    }

    fn send(&mut self, ctx: &egui::Context, i: usize) {
        let Some(state) = &self.state else { return };
        let t = &mut self.tabs[i];
        let vars = variables(state, t.id.as_deref());
        let auth = effective_auth(state, t.id.as_deref(), &t.req["auth"]);
        let spec = build(&t.req, &vars, &auth);
        t.error = None;
        t.sending = Some(backend::spawn(ctx, send_request(spec)));
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        self.poll();
        if self.state.is_some() {
            if let Some(url) = self.demo.take() {
                self.new_request();
                let t = self.tabs.last_mut().unwrap();
                t.req["url"] = json!(url);
                t.req["name"] = json!("Test request");
                sync_params_from_url(&mut t.req);
                self.send(&ctx, self.tabs.len() - 1);
            }
        }
        egui::Panel::left("api-tree").resizable(true).default_size(260.0).frame(egui::Frame::new().fill(p.panel).inner_margin(8)).show(ui, |ui| self.sidebar(ui, p));
        egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg)).show(ui, |ui| {
            if let Some((m, e)) = &self.status {
                egui::Frame::new().inner_margin(egui::Margin::symmetric(10, 4)).show(ui, |ui| {
                    ui.label(RichText::new(m).size(12.0).color(if *e { Color32::from_rgb(0xcf, 0x22, 0x2e) } else { p.fg2 }));
                });
            }
            if self.tabs.is_empty() {
                ui.vertical_centered(|ui| {
                    ui.add_space(ui.available_height() / 2.0 - 30.0);
                    ui.label(RichText::new(if self.load.is_some() { "Loading the Relay workspace…" } else { "Open a request from the left, or create a new one." }).color(p.fg2));
                    if ui.button("+ New request").clicked() {
                        self.new_request();
                    }
                });
                return;
            }
            self.tabs_bar(ui, p);
            let i = self.active.min(self.tabs.len() - 1);
            let (mut send, mut save) = (false, false);
            egui::Frame::new().inner_margin(10).show(ui, |ui| {
                let (s, v) = request_ui(ui, p, &mut self.tabs[i]);
                send = s;
                save = v;
            });
            if ui.input(|x| x.modifiers.ctrl && x.key_pressed(egui::Key::S)) {
                save = true;
            }
            if send {
                self.send(&ctx, i);
            }
            if save && self.save.is_none() {
                self.save_tab(&ctx, i);
            }
        });
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Collections").strong().size(15.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("+ New").on_hover_text("New request").clicked() {
                    self.new_request();
                }
            });
        });
        let mut changed_env = false;
        if let Some(state) = self.state.as_mut() {
            let envs: Vec<(String, String)> = state["environments"].as_array().map(|a| a.iter().map(|e| (e["id"].as_str().unwrap_or("").to_string(), e["name"].as_str().unwrap_or("").to_string())).collect()).unwrap_or_default();
            let cur = state["activeEnv"].as_str().map(str::to_string);
            let label = envs.iter().find(|(id, _)| Some(id) == cur.as_ref()).map(|(_, n)| n.clone()).unwrap_or_else(|| "No environment".into());
            egui::ComboBox::from_id_salt("api-env").selected_text(label).width(ui.available_width() - 8.0).show_ui(ui, |ui| {
                if ui.selectable_label(cur.is_none(), "No environment").clicked() {
                    state["activeEnv"] = Value::Null;
                    changed_env = true;
                }
                for (id, name) in &envs {
                    if ui.selectable_label(cur.as_deref() == Some(id), name).clicked() {
                        state["activeEnv"] = json!(id);
                        changed_env = true;
                    }
                }
            });
        }
        let _ = changed_env;
        ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text("🔍  Filter requests…").desired_width(f32::INFINITY));
        ui.add_space(4.0);
        let mut open: Option<Value> = None;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            if self.load.is_some() {
                ui.spinner();
            }
            let f = self.filter.to_lowercase();
            if let Some(cols) = self.state.as_ref().and_then(|s| s["collections"].as_array()) {
                for c in cols {
                    tree(ui, p, c, &f, &mut open, 0);
                }
                if cols.is_empty() {
                    ui.label(RichText::new("No collections in Relay yet.").color(p.fg2));
                }
            }
        });
        if let Some(r) = open {
            self.open(&r);
        }
    }

    fn tabs_bar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let mut close = None;
        egui::Frame::new().fill(p.panel).inner_margin(egui::Margin::symmetric(8, 5)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::horizontal().id_salt("api-tabs").show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (i, t) in self.tabs.iter().enumerate() {
                        let on = i == self.active;
                        let m = t.req["method"].as_str().unwrap_or("GET");
                        let mut job = egui::text::LayoutJob::default();
                        job.append(m, 0.0, egui::TextFormat { color: method_color(m), font_id: egui::FontId::proportional(11.0), ..Default::default() });
                        job.append(&format!(" {}{}", t.req["name"].as_str().unwrap_or(""), if t.dirty { " ●" } else { "" }), 0.0, egui::TextFormat { color: p.fg, font_id: egui::FontId::proportional(13.0), ..Default::default() });
                        let b = ui.add(egui::Button::new(job).fill(if on { p.bg } else { Color32::TRANSPARENT }).stroke(if on { egui::Stroke::new(1.0, p.border) } else { egui::Stroke::NONE }));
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
        }
    }
}

fn tree(ui: &mut egui::Ui, p: &Palette, node: &Value, f: &str, open: &mut Option<Value>, depth: usize) {
    let kind = node["type"].as_str().unwrap_or("request");
    if kind == "request" || kind == "ws" {
        let name = node["name"].as_str().unwrap_or("");
        let url = node["url"].as_str().unwrap_or("");
        if !f.is_empty() && !name.to_lowercase().contains(f) && !url.to_lowercase().contains(f) {
            return;
        }
        let m = if kind == "ws" { "WS" } else { node["method"].as_str().unwrap_or("GET") };
        let mut job = egui::text::LayoutJob::default();
        job.append(&format!("{m:<6}"), 0.0, egui::TextFormat { color: method_color(m), font_id: egui::FontId::monospace(11.0), ..Default::default() });
        job.append(name, 4.0, egui::TextFormat { color: p.fg, font_id: egui::FontId::proportional(13.0), ..Default::default() });
        if ui.selectable_label(false, job).on_hover_text(url).clicked() && kind == "request" {
            *open = Some(node.clone());
        }
        return;
    }
    let icon = if kind == "collection" { "📚" } else { "📁" };
    egui::CollapsingHeader::new(format!("{icon} {}", node["name"].as_str().unwrap_or("")))
        .id_salt(node["id"].as_str().unwrap_or(""))
        .default_open(depth == 0 && node["open"].as_bool().unwrap_or(false) || !f.is_empty())
        .show(ui, |ui| {
            for it in node["items"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
                tree(ui, p, it, f, open, depth + 1);
            }
        });
}

fn replace_node(items: &mut Value, id: &str, new: &Value) -> bool {
    let Some(arr) = items.as_array_mut() else { return false };
    for it in arr.iter_mut() {
        if it["id"] == id {
            *it = new.clone();
            return true;
        }
        if let Some(ch) = it.get_mut("items") {
            if replace_node(ch, id, new) {
                return true;
            }
        }
    }
    false
}

/// Path of nodes from a collection down to the request with this id.
fn path_to<'a>(items: &'a [Value], id: &str, acc: &mut Vec<&'a Value>) -> bool {
    for it in items {
        if it["id"] == id {
            return true;
        }
        if let Some(ch) = it["items"].as_array() {
            acc.push(it);
            if path_to(ch, id, acc) {
                return true;
            }
            acc.pop();
        }
    }
    false
}

fn add_kv(map: &mut HashMap<String, String>, rows: &Value) {
    for r in rows.as_array().map(Vec::as_slice).unwrap_or(&[]) {
        if r["enabled"].as_bool() != Some(false) {
            if let Some(k) = r["key"].as_str().filter(|k| !k.is_empty()) {
                map.entry(k.to_string()).or_insert_with(|| r["value"].as_str().unwrap_or("").to_string());
            }
        }
    }
}

/// Variables in Relay's order: environment, collection, globals.
fn variables(state: &Value, id: Option<&str>) -> HashMap<String, String> {
    let mut m = HashMap::new();
    if let Some(env) = state["environments"].as_array().and_then(|a| a.iter().find(|e| e["id"] == state["activeEnv"])) {
        add_kv(&mut m, &env["values"]);
    }
    if let (Some(id), Some(cols)) = (id, state["collections"].as_array()) {
        let mut path = vec![];
        if path_to(cols, id, &mut path) {
            if let Some(c) = path.first() {
                add_kv(&mut m, &c["variables"]);
            }
        }
    }
    add_kv(&mut m, &state["globals"]);
    m
}

/// The auth that applies: the request's own, or the nearest folder/collection's for "inherit".
fn effective_auth(state: &Value, id: Option<&str>, own: &Value) -> Value {
    if own["type"].as_str().unwrap_or("inherit") != "inherit" {
        return own.clone();
    }
    if let (Some(id), Some(cols)) = (id, state["collections"].as_array()) {
        let mut path = vec![];
        if path_to(cols, id, &mut path) {
            for n in path.iter().rev() {
                if n["auth"]["type"].as_str().is_some_and(|t| t != "inherit") {
                    return n["auth"].clone();
                }
            }
        }
    }
    json!({ "type": "none" })
}

fn resolve(s: &str, vars: &HashMap<String, String>) -> String {
    let mut out = String::new();
    let mut rest = s;
    for _ in 0..3 {
        out.clear();
        while let Some(i) = rest.find("{{") {
            out.push_str(&rest[..i]);
            let after = &rest[i + 2..];
            let Some(j) = after.find("}}") else {
                out.push_str(&rest[i..]);
                rest = "";
                break;
            };
            let name = after[..j].trim();
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
            let v = match name {
                "$guid" | "$randomUUID" => Some(uuid_v4()),
                "$timestamp" => Some(now.as_secs().to_string()),
                "$isoTimestamp" => Some(chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)),
                "$randomInt" => Some((now.subsec_nanos() % 1000).to_string()),
                n => vars.get(n).cloned(),
            };
            match v {
                Some(v) => out.push_str(&v),
                None => out.push_str(&rest[i..i + 2 + j + 2]),
            }
            rest = &after[j + 2..];
        }
        out.push_str(rest);
        if !out.contains("{{") || out == s {
            break;
        }
        let again = out.clone();
        return resolve_once_more(&again, vars);
    }
    out
}

fn resolve_once_more(s: &str, vars: &HashMap<String, String>) -> String {
    let mut out = s.to_string();
    for (k, v) in vars {
        out = out.replace(&format!("{{{{{k}}}}}"), v);
    }
    out
}

fn uuid_v4() -> String {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let h = format!("{:032x}", n ^ (n.rotate_left(64)).wrapping_mul(0x9e3779b97f4a7c15_u128));
    format!("{}-{}-4{}-a{}-{}", &h[0..8], &h[8..12], &h[13..16], &h[17..20], &h[20..32])
}

/// Everything needed to send: method, final URL, headers and body bytes.
fn build(req: &Value, vars: &HashMap<String, String>, auth: &Value) -> Value {
    let r = |s: &str| resolve(s, vars);
    let mut url = r(req["url"].as_str().unwrap_or(""));
    for pv in req["pathVars"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
        if let Some(k) = pv["key"].as_str().filter(|k| !k.is_empty()) {
            url = url.replace(&format!(":{k}"), &r(pv["value"].as_str().unwrap_or("")));
        }
    }
    if !url.contains("://") && !url.is_empty() {
        url = format!("http://{url}");
    }
    let mut headers: Vec<(String, String)> = req["headers"]
        .as_array()
        .map(|a| a.iter().filter(|h| h["enabled"].as_bool() != Some(false) && h["key"].as_str().is_some_and(|k| !k.is_empty())).map(|h| (r(h["key"].as_str().unwrap()), r(h["value"].as_str().unwrap_or("")))).collect())
        .unwrap_or_default();
    let has = |hs: &Vec<(String, String)>, k: &str| hs.iter().any(|(x, _)| x.eq_ignore_ascii_case(k));
    match auth["type"].as_str().unwrap_or("none") {
        "bearer" => headers.push(("Authorization".into(), format!("Bearer {}", r(auth["bearer"]["token"].as_str().or(auth["token"].as_str()).unwrap_or(""))))),
        "basic" => {
            use base64::Engine;
            let u = r(auth["basic"]["username"].as_str().or(auth["username"].as_str()).unwrap_or(""));
            let pw = r(auth["basic"]["password"].as_str().or(auth["password"].as_str()).unwrap_or(""));
            headers.push(("Authorization".into(), format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{u}:{pw}")))));
        }
        "apikey" => {
            let k = r(auth["apikey"]["key"].as_str().unwrap_or(""));
            let v = r(auth["apikey"]["value"].as_str().unwrap_or(""));
            if auth["apikey"]["in"].as_str() == Some("query") {
                url.push(if url.contains('?') { '&' } else { '?' });
                url.push_str(&format!("{}={}", enc(&k), enc(&v)));
            } else if !k.is_empty() {
                headers.push((k, v));
            }
        }
        _ => {}
    }
    let b = &req["body"];
    let mut body = String::new();
    match b["mode"].as_str().unwrap_or("none") {
        "raw" => {
            body = r(b["raw"].as_str().unwrap_or(""));
            if !has(&headers, "content-type") {
                let ct = match b["rawLang"].as_str().unwrap_or("text") {
                    "json" => "application/json",
                    "xml" => "application/xml",
                    "html" => "text/html",
                    "javascript" => "application/javascript",
                    _ => "text/plain",
                };
                headers.push(("Content-Type".into(), ct.into()));
            }
        }
        "urlencoded" => {
            body = b["urlencoded"]
                .as_array()
                .map(|a| a.iter().filter(|x| x["enabled"].as_bool() != Some(false) && x["key"].as_str().is_some_and(|k| !k.is_empty())).map(|x| format!("{}={}", enc(&r(x["key"].as_str().unwrap())), enc(&r(x["value"].as_str().unwrap_or(""))))).collect::<Vec<_>>().join("&"))
                .unwrap_or_default();
            if !has(&headers, "content-type") {
                headers.push(("Content-Type".into(), "application/x-www-form-urlencoded".into()));
            }
        }
        "formdata" => {
            let boundary = format!("----DevSuite{}", &uuid_v4().replace('-', "")[..16]);
            for x in b["formdata"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
                if x["enabled"].as_bool() == Some(false) || x["type"].as_str() == Some("file") {
                    continue;
                }
                if let Some(k) = x["key"].as_str().filter(|k| !k.is_empty()) {
                    body.push_str(&format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"\r\n\r\n{}\r\n", r(k), r(x["value"].as_str().unwrap_or(""))));
                }
            }
            body.push_str(&format!("--{boundary}--\r\n"));
            headers.push(("Content-Type".into(), format!("multipart/form-data; boundary={boundary}")));
        }
        "graphql" => {
            let vars_s = r(b["graphql"]["variables"].as_str().unwrap_or(""));
            let v: Value = serde_json::from_str(&vars_s).unwrap_or(json!({}));
            body = json!({ "query": r(b["graphql"]["query"].as_str().unwrap_or("")), "variables": v }).to_string();
            if !has(&headers, "content-type") {
                headers.push(("Content-Type".into(), "application/json".into()));
            }
        }
        _ => {}
    }
    let timeout = req["settings"]["timeout"].as_u64().filter(|t| *t > 0).unwrap_or(60_000);
    json!({ "method": req["method"].as_str().unwrap_or("GET"), "url": url, "headers": headers, "body": body, "timeout": timeout,
            "follow": req["settings"]["followRedirects"].as_bool() != Some(false) })
}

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

async fn send_request(spec: Value) -> Result<Value, String> {
    let client = reqwest::Client::builder()
        .redirect(if spec["follow"].as_bool() == Some(false) { reqwest::redirect::Policy::none() } else { reqwest::redirect::Policy::limited(10) })
        .timeout(std::time::Duration::from_millis(spec["timeout"].as_u64().unwrap_or(60_000)))
        .user_agent("DevSuite")
        .build()
        .map_err(|e| e.to_string())?;
    let method = reqwest::Method::from_bytes(spec["method"].as_str().unwrap_or("GET").as_bytes()).map_err(|e| e.to_string())?;
    let mut rq = client.request(method, spec["url"].as_str().unwrap_or(""));
    for h in spec["headers"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
        rq = rq.header(h[0].as_str().unwrap_or(""), h[1].as_str().unwrap_or(""));
    }
    let body = spec["body"].as_str().unwrap_or("");
    if !body.is_empty() {
        rq = rq.body(body.to_string());
    }
    let start = std::time::Instant::now();
    let r = rq.send().await.map_err(|e| {
        let mut s = e.to_string();
        let mut src = std::error::Error::source(&e);
        while let Some(x) = src {
            s.push_str(&format!(": {x}"));
            src = x.source();
        }
        s
    })?;
    let status = r.status();
    let url = r.url().to_string();
    let headers: Vec<(String, String)> = r.headers().iter().map(|(k, v)| (k.to_string(), String::from_utf8_lossy(v.as_bytes()).into_owned())).collect();
    let bytes = r.bytes().await.map_err(|e| e.to_string())?;
    let ms = start.elapsed().as_millis() as u64;
    Ok(json!({ "status": status.as_u16(), "reason": status.canonical_reason().unwrap_or(""), "url": url, "headers": headers,
               "body": String::from_utf8_lossy(&bytes), "size": bytes.len(), "ms": ms }))
}

/// Editor + response for one tab. Returns (send, save).
fn request_ui(ui: &mut egui::Ui, p: &Palette, t: &mut Tab) -> (bool, bool) {
    let mut send = false;
    let mut save = false;
    let before = t.req.clone();
    ui.horizontal(|ui| {
        let mut name = t.req["name"].as_str().unwrap_or("").to_string();
        if ui.add(egui::TextEdit::singleline(&mut name).font(egui::TextStyle::Heading).frame(egui::Frame::NONE).desired_width(ui.available_width() - 120.0)).changed() {
            t.req["name"] = json!(name);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.add_enabled(t.dirty || t.id.is_none(), egui::Button::new("💾 Save")).on_hover_text("Ctrl+S: save to Relay").clicked() {
                save = true;
            }
        });
    });
    ui.horizontal(|ui| {
        let m = t.req["method"].as_str().unwrap_or("GET").to_string();
        egui::ComboBox::from_id_salt("method").selected_text(RichText::new(&m).strong().color(method_color(&m))).width(90.0).show_ui(ui, |ui| {
            for x in METHODS {
                if ui.selectable_label(m == x, RichText::new(x).color(method_color(x))).clicked() {
                    t.req["method"] = json!(x);
                }
            }
        });
        let mut url = t.req["url"].as_str().unwrap_or("").to_string();
        let r = ui.add(egui::TextEdit::singleline(&mut url).font(egui::TextStyle::Monospace).hint_text("https://api.example.com/items?page=1").desired_width(ui.available_width() - 90.0));
        if r.changed() {
            t.req["url"] = json!(url);
            sync_params_from_url(&mut t.req);
        }
        if r.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            send = true;
        }
        let label = if t.sending.is_some() { "Sending…" } else { "Send" };
        if ui.add_enabled(t.sending.is_none(), egui::Button::new(RichText::new(label).strong().color(Color32::WHITE)).fill(p.accent).min_size(egui::vec2(80.0, 28.0))).on_hover_text("Ctrl+Enter").clicked() {
            send = true;
        }
    });
    if ui.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::Enter)) && t.sending.is_none() {
        send = true;
    }
    ui.add_space(4.0);
    let total_h = ui.available_height();
    // Request part
    ui.horizontal(|ui| {
        let count = |k: &str| t.req[k].as_array().map(|a| a.iter().filter(|x| x["key"].as_str().is_some_and(|s| !s.is_empty())).count()).unwrap_or(0);
        let (np, nh) = (count("params"), count("headers"));
        ui.selectable_value(&mut t.req_tab, ReqTab::Params, if np > 0 { format!("Params ({np})") } else { "Params".into() });
        ui.selectable_value(&mut t.req_tab, ReqTab::Headers, if nh > 0 { format!("Headers ({nh})") } else { "Headers".into() });
        ui.selectable_value(&mut t.req_tab, ReqTab::Body, "Body");
        ui.selectable_value(&mut t.req_tab, ReqTab::Auth, "Auth");
    });
    egui::ScrollArea::vertical().id_salt("req-part").max_height((total_h * 0.38).max(130.0)).auto_shrink([false, true]).show(ui, |ui| match t.req_tab {
        ReqTab::Params => {
            if kv_ui(ui, p, &mut t.req["params"], "params") {
                sync_url_from_params(&mut t.req);
            }
        }
        ReqTab::Headers => {
            kv_ui(ui, p, &mut t.req["headers"], "headers");
        }
        ReqTab::Body => body_ui(ui, p, &mut t.req["body"]),
        ReqTab::Auth => auth_ui(ui, p, &mut t.req["auth"]),
    });
    if t.req != before {
        t.dirty = true;
    }
    ui.separator();
    // Response part
    if let Some(e) = &t.error {
        ui.label(RichText::new(format!("Could not send: {e}")).color(Color32::from_rgb(0xcf, 0x22, 0x2e)));
    }
    if t.sending.is_some() {
        ui.spinner();
    }
    if let Some(r) = t.response.clone() {
        response_ui(ui, p, t, &r);
    }
    (send, save)
}

fn response_ui(ui: &mut egui::Ui, p: &Palette, t: &mut Tab, r: &Value) {
    let status = r["status"].as_u64().unwrap_or(0);
    let c = match status {
        200..=299 => Color32::from_rgb(0x2e, 0xa0, 0x43),
        300..=399 => Color32::from_rgb(0x2f, 0x6f, 0xe4),
        400..=499 => Color32::from_rgb(0xd2, 0x99, 0x22),
        _ => Color32::from_rgb(0xcf, 0x22, 0x2e),
    };
    ui.horizontal(|ui| {
        egui::Frame::new().fill(c).corner_radius(6).inner_margin(egui::Margin::symmetric(8, 2)).show(ui, |ui| {
            ui.label(RichText::new(format!("{status} {}", r["reason"].as_str().unwrap_or(""))).strong().color(Color32::WHITE));
        });
        ui.label(RichText::new(format!("{} ms", r["ms"])).color(p.fg2));
        ui.label(RichText::new(crate::onedrive::fmt_size(r["size"].as_u64().unwrap_or(0))).color(p.fg2));
        ui.add_space(12.0);
        ui.selectable_value(&mut t.res_tab, ResTab::Body, "Body");
        let nh = r["headers"].as_array().map_or(0, Vec::len);
        ui.selectable_value(&mut t.res_tab, ResTab::Headers, format!("Headers ({nh})"));
        if t.res_tab == ResTab::Body {
            ui.checkbox(&mut t.pretty, "Pretty");
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button("Copy body").clicked() {
                ui.ctx().copy_text(r["body"].as_str().unwrap_or("").to_string());
            }
        });
    });
    match t.res_tab {
        ResTab::Body => {
            let raw = r["body"].as_str().unwrap_or("");
            let mut text = if t.pretty { serde_json::from_str::<Value>(raw).ok().and_then(|v| serde_json::to_string_pretty(&v).ok()).unwrap_or_else(|| raw.to_string()) } else { raw.to_string() };
            if text.len() > 2_000_000 {
                text.truncate(2_000_000);
                text.push_str("\n… (cut at 2 MB)");
            }
            egui::ScrollArea::both().id_salt("res-body").auto_shrink(false).show(ui, |ui| {
                let is_json = text.trim_start().starts_with(['{', '[']);
                let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap: f32| {
                    let mut job = if is_json { json_job(buf.as_str(), p) } else { egui::text::LayoutJob::simple(buf.as_str().to_string(), egui::FontId::monospace(12.5), p.fg, wrap) };
                    job.wrap.max_width = wrap;
                    ui.fonts_mut(|f| f.layout_job(job))
                };
                ui.add(egui::TextEdit::multiline(&mut text.as_str()).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY).frame(egui::Frame::NONE).layouter(&mut layouter));
            });
        }
        ResTab::Headers => {
            egui::ScrollArea::vertical().id_salt("res-headers").auto_shrink(false).show(ui, |ui| {
                egui::Grid::new("res-h").striped(true).num_columns(2).show(ui, |ui| {
                    for h in r["headers"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
                        ui.label(RichText::new(h[0].as_str().unwrap_or("")).strong());
                        ui.label(RichText::new(h[1].as_str().unwrap_or("")).monospace());
                        ui.end_row();
                    }
                });
            });
        }
    }
}

/// JSON with colored keys, strings, numbers and literals.
fn json_job(s: &str, p: &Palette) -> egui::text::LayoutJob {
    let font = egui::FontId::monospace(12.5);
    let (key, string, number, lit) = if p.dark {
        (Color32::from_rgb(0x9c, 0xdc, 0xfe), Color32::from_rgb(0xce, 0x91, 0x78), Color32::from_rgb(0xb5, 0xce, 0xa8), Color32::from_rgb(0x56, 0x9c, 0xd6))
    } else {
        (Color32::from_rgb(0x04, 0x51, 0xa5), Color32::from_rgb(0xa3, 0x15, 0x15), Color32::from_rgb(0x09, 0x86, 0x58), Color32::from_rgb(0x00, 0x00, 0xff))
    };
    let mut job = egui::text::LayoutJob::default();
    let fmt = |c: Color32| egui::TextFormat { font_id: font.clone(), color: c, ..Default::default() };
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'"' {
            let start = i;
            i += 1;
            while i < b.len() && b[i] != b'"' {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            i = (i + 1).min(b.len());
            let mut k = i;
            while k < b.len() && (b[k] == b' ' || b[k] == b'\t') {
                k += 1;
            }
            let is_key = k < b.len() && b[k] == b':';
            job.append(&s[start..i], 0.0, fmt(if is_key { key } else { string }));
        } else if c == b'-' || c.is_ascii_digit() {
            let start = i;
            while i < b.len() && (b[i].is_ascii_digit() || b"-+.eE".contains(&b[i])) {
                i += 1;
            }
            job.append(&s[start..i], 0.0, fmt(number));
        } else if s[i..].starts_with("true") || s[i..].starts_with("null") {
            job.append(&s[i..i + 4], 0.0, fmt(lit));
            i += 4;
        } else if s[i..].starts_with("false") {
            job.append(&s[i..i + 5], 0.0, fmt(lit));
            i += 5;
        } else {
            let start = i;
            while i < b.len() && !(b[i] == b'"' || b[i] == b'-' || b[i].is_ascii_digit() || b[i] == b't' || b[i] == b'f' || b[i] == b'n') {
                i += 1;
            }
            if i == start {
                i += 1;
                while i < b.len() && !s.is_char_boundary(i) {
                    i += 1;
                }
            }
            job.append(&s[start..i], 0.0, fmt(p.fg));
        }
    }
    job
}

/// Key/value rows with enable checkboxes; an empty row at the end adds a new one. Returns true if changed.
fn kv_ui(ui: &mut egui::Ui, p: &Palette, rows: &mut Value, id: &str) -> bool {
    if !rows.is_array() {
        *rows = json!([]);
    }
    let arr = rows.as_array_mut().unwrap();
    let mut changed = false;
    let mut remove = None;
    let w = ((ui.available_width() - 90.0) / 2.0).max(140.0);
    egui::Grid::new(id).num_columns(4).spacing([6.0, 4.0]).show(ui, |ui| {
        ui.label("");
        ui.label(RichText::new("Key").color(p.fg2));
        ui.label(RichText::new("Value").color(p.fg2));
        ui.label("");
        ui.end_row();
        for (i, r) in arr.iter_mut().enumerate() {
            let mut on = r["enabled"].as_bool() != Some(false);
            if ui.checkbox(&mut on, "").changed() {
                r["enabled"] = json!(on);
                changed = true;
            }
            for k in ["key", "value"] {
                let mut s = r[k].as_str().unwrap_or("").to_string();
                if ui.add_sized([w, 22.0], egui::TextEdit::singleline(&mut s).font(egui::TextStyle::Monospace)).changed() {
                    r[k] = json!(s);
                    changed = true;
                }
            }
            if ui.small_button("✕").clicked() {
                remove = Some(i);
            }
            ui.end_row();
        }
    });
    if let Some(i) = remove {
        arr.remove(i);
        changed = true;
    }
    if ui.small_button("+ Add").clicked() {
        arr.push(json!({ "key": "", "value": "", "description": "", "enabled": true }));
        changed = true;
    }
    changed
}

fn sync_params_from_url(req: &mut Value) {
    let url = req["url"].as_str().unwrap_or("").to_string();
    let q = url.split_once('?').map(|(_, q)| q).unwrap_or("");
    let disabled: Vec<Value> = req["params"].as_array().map(|a| a.iter().filter(|x| x["enabled"].as_bool() == Some(false)).cloned().collect()).unwrap_or_default();
    let mut rows: Vec<Value> = q
        .split('&')
        .filter(|s| !s.is_empty())
        .map(|kv| {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            json!({ "key": k, "value": v, "description": "", "enabled": true })
        })
        .collect();
    rows.extend(disabled);
    req["params"] = json!(rows);
}

fn sync_url_from_params(req: &mut Value) {
    let url = req["url"].as_str().unwrap_or("").to_string();
    let base = url.split_once('?').map(|(b, _)| b).unwrap_or(&url).to_string();
    let q: Vec<String> = req["params"]
        .as_array()
        .map(|a| a.iter().filter(|x| x["enabled"].as_bool() != Some(false) && x["key"].as_str().is_some_and(|k| !k.is_empty())).map(|x| format!("{}={}", x["key"].as_str().unwrap(), x["value"].as_str().unwrap_or(""))).collect())
        .unwrap_or_default();
    req["url"] = json!(if q.is_empty() { base } else { format!("{base}?{}", q.join("&")) });
}

fn body_ui(ui: &mut egui::Ui, p: &Palette, b: &mut Value) {
    if !b.is_object() {
        *b = json!({ "mode": "none", "raw": "", "rawLang": "json", "urlencoded": [], "formdata": [], "graphql": { "query": "", "variables": "" } });
    }
    let mut mode = b["mode"].as_str().unwrap_or("none").to_string();
    ui.horizontal(|ui| {
        for (m, l) in [("none", "none"), ("raw", "raw"), ("urlencoded", "x-www-form-urlencoded"), ("formdata", "form-data"), ("graphql", "GraphQL")] {
            ui.radio_value(&mut mode, m.to_string(), l);
        }
        if mode == "raw" {
            let mut lang = b["rawLang"].as_str().unwrap_or("json").to_string();
            egui::ComboBox::from_id_salt("raw-lang").selected_text(&lang).show_ui(ui, |ui| {
                for l in ["json", "text", "xml", "html", "javascript"] {
                    ui.selectable_value(&mut lang, l.to_string(), l);
                }
            });
            b["rawLang"] = json!(lang);
            if lang == "json" && ui.small_button("Beautify").clicked() {
                if let Ok(v) = serde_json::from_str::<Value>(b["raw"].as_str().unwrap_or("")) {
                    b["raw"] = json!(serde_json::to_string_pretty(&v).unwrap_or_default());
                }
            }
        }
    });
    b["mode"] = json!(mode);
    match mode.as_str() {
        "raw" => {
            let mut s = b["raw"].as_str().unwrap_or("").to_string();
            if ui.add(egui::TextEdit::multiline(&mut s).font(egui::TextStyle::Monospace).desired_rows(8).desired_width(f32::INFINITY)).changed() {
                b["raw"] = json!(s);
            }
        }
        "urlencoded" => {
            kv_ui(ui, p, &mut b["urlencoded"], "urlenc");
        }
        "formdata" => {
            kv_ui(ui, p, &mut b["formdata"], "formdata");
            ui.label(RichText::new("Text fields only here; file fields are sent from the Relay web app.").size(12.0).color(p.fg3));
        }
        "graphql" => {
            for (k, rows) in [("query", 8), ("variables", 3)] {
                ui.label(RichText::new(if k == "query" { "Query" } else { "Variables (JSON)" }).color(p.fg2));
                let mut s = b["graphql"][k].as_str().unwrap_or("").to_string();
                if ui.add(egui::TextEdit::multiline(&mut s).font(egui::TextStyle::Monospace).desired_rows(rows).desired_width(f32::INFINITY)).changed() {
                    b["graphql"][k] = json!(s);
                }
            }
        }
        _ => {
            ui.label(RichText::new("This request has no body.").color(p.fg3));
        }
    }
}

fn auth_ui(ui: &mut egui::Ui, p: &Palette, a: &mut Value) {
    if !a.is_object() {
        *a = json!({ "type": "inherit" });
    }
    let mut ty = a["type"].as_str().unwrap_or("inherit").to_string();
    egui::ComboBox::from_id_salt("auth-type").selected_text(&ty).show_ui(ui, |ui| {
        for t in ["inherit", "none", "bearer", "basic", "apikey"] {
            ui.selectable_value(&mut ty, t.to_string(), t);
        }
    });
    a["type"] = json!(ty);
    let mut field = |ui: &mut egui::Ui, path: [&str; 2], label: &str, secret: bool| {
        ui.horizontal(|ui| {
            ui.add_sized([90.0, 20.0], egui::Label::new(label));
            let mut s = a[path[0]][path[1]].as_str().unwrap_or("").to_string();
            if ui.add(egui::TextEdit::singleline(&mut s).password(secret).font(egui::TextStyle::Monospace).desired_width(360.0)).changed() {
                if !a[path[0]].is_object() {
                    a[path[0]] = json!({});
                }
                a[path[0]][path[1]] = json!(s);
            }
        });
    };
    match ty.as_str() {
        "bearer" => field(ui, ["bearer", "token"], "Token", true),
        "basic" => {
            field(ui, ["basic", "username"], "Username", false);
            field(ui, ["basic", "password"], "Password", true);
        }
        "apikey" => {
            field(ui, ["apikey", "key"], "Key", false);
            field(ui, ["apikey", "value"], "Value", true);
            field(ui, ["apikey", "in"], "Add to", false);
            ui.label(RichText::new("\"header\" or \"query\"").size(12.0).color(p.fg3));
        }
        "inherit" => {
            ui.label(RichText::new("Uses the auth of the folder or collection.").color(p.fg3));
        }
        _ => {}
    }
}
