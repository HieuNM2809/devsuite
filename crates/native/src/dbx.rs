//! Database extras, as in DataGrip / TablePlus / Navicat:
//! - connection environments (dev / staging / prod) with colours and a confirmation before a
//!   statement that changes data runs on prod;
//! - a SQL formatter and keyword / table / column completion in the query editor;
//! - EXPLAIN plans drawn as a tree (MySQL, PostgreSQL, SQLite);
//! - ER diagrams as Mermaid `erDiagram` text, from Strata's `/er` model;
//! - schema comparison of two databases, with the SQL to add what is missing;
//! - reading CSV / TSV / JSON / Excel files for import.

use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

// ---------- environments ----------

pub const ENVS: [(&str, &str); 4] = [("", "Không"), ("dev", "Dev"), ("staging", "Staging"), ("prod", "Production")];

fn env_path() -> std::path::PathBuf {
    devsuite_server::default_data_dir().join("native-db-env.json")
}

fn envs() -> &'static Mutex<HashMap<String, String>> {
    static E: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    E.get_or_init(|| Mutex::new(std::fs::read_to_string(env_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()))
}

/// "", "dev", "staging" or "prod".
pub fn env_of(conn: &str) -> String {
    // Test switch DEVSUITE_NATIVE_DB_ENV=<env>: every connection shows that environment.
    if let Ok(e) = std::env::var("DEVSUITE_NATIVE_DB_ENV") {
        return e;
    }
    envs().lock().unwrap().get(conn).cloned().unwrap_or_default()
}

pub fn set_env(conn: &str, env: &str) {
    let mut m = envs().lock().unwrap();
    if env.is_empty() {
        m.remove(conn);
    } else {
        m.insert(conn.to_string(), env.to_string());
    }
    if let Ok(t) = serde_json::to_string_pretty(&*m) {
        let _ = std::fs::write(env_path(), t);
    }
}

pub fn env_color(env: &str) -> Option<Color32> {
    match env {
        "dev" => Some(Color32::from_rgb(0x2d, 0xa4, 0x4e)),
        "staging" => Some(Color32::from_rgb(0xd2, 0x99, 0x22)),
        "prod" => Some(Color32::from_rgb(0xcf, 0x22, 0x2e)),
        _ => None,
    }
}

pub fn env_short(env: &str) -> &'static str {
    match env {
        "dev" => "DEV",
        "staging" => "STG",
        "prod" => "PROD",
        _ => "",
    }
}

/// A small coloured pill with the environment name, painted at `pos` (right-aligned).
pub fn env_pill(painter: &egui::Painter, right_center: egui::Pos2, env: &str) -> Option<egui::Rect> {
    let c = env_color(env)?;
    let font = egui::FontId::new(9.5, crate::theme::bold());
    let g = painter.layout_no_wrap(env_short(env).to_string(), font, Color32::WHITE);
    let r = egui::Rect::from_min_size(right_center - egui::vec2(g.size().x + 10.0, 7.5), egui::vec2(g.size().x + 10.0, 15.0));
    painter.rect_filled(r, 7.5, c);
    painter.galley(r.center() - g.size() / 2.0, g, Color32::WHITE);
    Some(r)
}

/// The SQL without comments and string contents (for keyword checks).
fn strip(sql: &str) -> String {
    let mut out = String::new();
    let c: Vec<char> = sql.chars().collect();
    let mut i = 0;
    while i < c.len() {
        if c[i] == '-' && c.get(i + 1) == Some(&'-') || c[i] == '#' {
            while i < c.len() && c[i] != '\n' {
                i += 1;
            }
        } else if c[i] == '/' && c.get(i + 1) == Some(&'*') {
            i += 2;
            while i + 1 < c.len() && !(c[i] == '*' && c[i + 1] == '/') {
                i += 1;
            }
            i += 2;
        } else if c[i] == '\'' || c[i] == '"' || c[i] == '`' {
            let q = c[i];
            i += 1;
            while i < c.len() && c[i] != q {
                i += if c[i] == '\\' { 2 } else { 1 };
            }
            i += 1;
            out.push_str(" x ");
        } else {
            out.push(c[i]);
            i += 1;
        }
    }
    out
}

/// The statement changes data or schema (INSERT, UPDATE, DELETE, DROP, ALTER…).
pub fn is_write(sql: &str) -> bool {
    const W: [&str; 14] = ["insert", "update", "delete", "drop", "truncate", "alter", "create", "replace", "rename", "grant", "revoke", "merge", "upsert", "call"];
    strip(sql).split(';').any(|st| {
        let words: Vec<String> = st.split(|c: char| !c.is_alphanumeric() && c != '_').filter(|w| !w.is_empty()).map(str::to_lowercase).collect();
        // WITH … (DELETE|UPDATE|INSERT) counts too.
        words.first().is_some_and(|w| W.contains(&w.as_str())) || (words.first().is_some_and(|w| w == "with") && words.iter().any(|w| matches!(w.as_str(), "delete" | "update" | "insert")))
    })
}

// ---------- formatter ----------

const KEYWORDS: &[&str] = &[
    "select", "from", "where", "and", "or", "not", "in", "is", "null", "like", "between", "exists", "as", "on", "join", "left", "right", "inner", "outer", "full", "cross", "group", "by", "order", "having", "limit", "offset", "union", "all", "distinct", "insert", "into", "values", "update", "set", "delete", "create", "table", "alter",
    "drop", "index", "view", "primary", "key", "foreign", "references", "default", "case", "when", "then", "else", "end", "asc", "desc", "with", "returning", "count", "sum", "avg", "min", "max", "true", "false", "add", "column", "constraint", "unique", "if", "using", "natural", "except", "intersect", "explain", "analyze", "describe", "show", "truncate",
    "replace", "ignore", "duplicate", "lateral", "over", "partition", "window", "cast", "coalesce", "interval", "date", "now", "rows", "range", "unsigned", "auto_increment", "engine", "charset", "collate", "varchar", "int", "bigint", "text", "boolean", "timestamp", "datetime", "decimal", "float", "double", "json", "jsonb", "serial",
];

#[derive(Debug, PartialEq)]
enum Tok {
    Word(String),
    Str(String),
    Comment(String),
    Punct(char),
    Op(String),
}

fn tokens(s: &str) -> Vec<Tok> {
    let c: Vec<char> = s.chars().collect();
    let mut out = vec![];
    let mut i = 0;
    while i < c.len() {
        let ch = c[i];
        if ch.is_whitespace() {
            i += 1;
        } else if ch == '-' && c.get(i + 1) == Some(&'-') {
            let st = i;
            while i < c.len() && c[i] != '\n' {
                i += 1;
            }
            out.push(Tok::Comment(c[st..i].iter().collect()));
        } else if ch == '/' && c.get(i + 1) == Some(&'*') {
            let st = i;
            i += 2;
            while i + 1 < c.len() && !(c[i] == '*' && c[i + 1] == '/') {
                i += 1;
            }
            i = (i + 2).min(c.len());
            out.push(Tok::Comment(c[st..i].iter().collect()));
        } else if ch == '\'' || ch == '"' || ch == '`' {
            let st = i;
            i += 1;
            while i < c.len() && c[i] != ch {
                i += if c[i] == '\\' { 2 } else { 1 };
            }
            i = (i + 1).min(c.len());
            out.push(Tok::Str(c[st..i].iter().collect()));
        } else if ch.is_alphanumeric() || ch == '_' || ch == '$' || ch == '@' || ch == ':' && c.get(i + 1).is_some_and(|x| x.is_alphabetic()) {
            let st = i;
            i += 1;
            while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_' || c[i] == '$' || c[i] == '.') {
                i += 1;
            }
            out.push(Tok::Word(c[st..i].iter().collect()));
        } else if "(),;".contains(ch) {
            out.push(Tok::Punct(ch));
            i += 1;
        } else {
            let st = i;
            i += 1;
            while i < c.len() && "<>=!|&+-*/%:".contains(c[i]) && !(c[i] == '-' && c.get(i + 1) == Some(&'-')) {
                i += 1;
            }
            out.push(Tok::Op(c[st..i].iter().collect()));
        }
    }
    out
}

/// Formats SQL: keywords upper case, one clause per line, select lists and AND/OR conditions
/// indented. Text inside parentheses stays on its line.
pub fn format_sql(sql: &str) -> String {
    let toks = tokens(sql);
    let up = |w: &str| if KEYWORDS.contains(&w.to_lowercase().as_str()) { w.to_uppercase() } else { w.to_string() };
    let word = |i: usize| match toks.get(i) {
        Some(Tok::Word(w)) => w.to_lowercase(),
        _ => String::new(),
    };
    let mut out = String::new();
    let mut depth = 0i32;
    let mut clause = String::new();
    let mut i = 0;
    let mut need_space = false;
    let nl = |out: &mut String| {
        while out.ends_with(' ') {
            out.pop();
        }
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
    };
    while i < toks.len() {
        match &toks[i] {
            Tok::Word(w) => {
                let lw = w.to_lowercase();
                let two = format!("{lw} {}", word(i + 1));
                let starts = depth == 0
                    && (matches!(lw.as_str(), "select" | "from" | "where" | "having" | "limit" | "offset" | "values" | "set" | "returning" | "union" | "except" | "intersect" | "update" | "delete" | "insert" | "with")
                        || matches!(two.as_str(), "group by" | "order by")
                        || (matches!(lw.as_str(), "left" | "right" | "inner" | "outer" | "full" | "cross" | "natural") && (word(i + 1) == "join" || word(i + 2) == "join"))
                        || (lw == "join" && !matches!(word(i.wrapping_sub(1)).as_str(), "left" | "right" | "inner" | "outer" | "full" | "cross" | "natural")));
                // DELETE FROM / INSERT INTO keep FROM / INTO on the same line.
                let joined = depth == 0 && lw == "from" && clause == "delete";
                if starts && !joined {
                    nl(&mut out);
                    clause = lw.clone();
                    if two == "group by" || two == "order by" {
                        out.push_str(&format!("{} BY", lw.to_uppercase()));
                        i += 2;
                        need_space = true;
                        continue;
                    }
                    out.push_str(&up(w));
                    if lw == "select" {
                        // SELECT DISTINCT stays together.
                        if word(i + 1) == "distinct" {
                            out.push_str(" DISTINCT");
                            i += 1;
                        }
                        out.push_str("\n  ");
                        need_space = false;
                    } else {
                        need_space = true;
                    }
                    i += 1;
                    continue;
                }
                if depth == 0 && matches!(lw.as_str(), "and" | "or") && matches!(clause.as_str(), "where" | "having") && !(lw == "and" && toks[..i].iter().rev().take(4).any(|t| matches!(t, Tok::Word(x) if x.eq_ignore_ascii_case("between")))) {
                    nl(&mut out);
                    out.push_str("  ");
                    out.push_str(&lw.to_uppercase());
                    need_space = true;
                    i += 1;
                    continue;
                }
                if depth == 0 && lw == "on" && clause.ends_with("join") || depth == 0 && lw == "on" && (clause == "join" || clause.starts_with("left") || clause.starts_with("inner") || clause.starts_with("right") || clause.starts_with("full") || clause.starts_with("cross")) {
                    nl(&mut out);
                    out.push_str("  ON");
                    need_space = true;
                    i += 1;
                    continue;
                }
                if need_space {
                    out.push(' ');
                }
                out.push_str(&up(w));
                need_space = true;
            }
            Tok::Str(s) | Tok::Op(s) => {
                // `a.*` and `t.\`col\`` stay together.
                if need_space && !out.ends_with('.') {
                    out.push(' ');
                }
                out.push_str(s);
                need_space = true;
            }
            Tok::Comment(s) => {
                if need_space {
                    out.push(' ');
                }
                out.push_str(s);
                if s.starts_with("--") {
                    out.push('\n');
                    need_space = false;
                } else {
                    need_space = true;
                }
            }
            Tok::Punct('(') => {
                if need_space && !matches!(toks.get(i.wrapping_sub(1)), Some(Tok::Word(w)) if !KEYWORDS.contains(&w.to_lowercase().as_str()) || matches!(w.to_lowercase().as_str(), "count" | "sum" | "avg" | "min" | "max" | "coalesce" | "cast" | "now" | "exists" | "in" | "values")) || matches!(toks.get(i.wrapping_sub(1)), Some(Tok::Word(w)) if matches!(w.to_lowercase().as_str(), "in" | "values" | "exists" | "as" | "on" | "and" | "or" | "from" | "join" | "where" | "not"))
                {
                    out.push(' ');
                }
                out.push('(');
                depth += 1;
                need_space = false;
            }
            Tok::Punct(')') => {
                depth = (depth - 1).max(0);
                out.push(')');
                need_space = true;
            }
            Tok::Punct(',') => {
                out.push(',');
                if depth == 0 && clause == "select" {
                    out.push_str("\n  ");
                    need_space = false;
                } else {
                    need_space = true;
                }
            }
            Tok::Punct(';') => {
                while out.ends_with(' ') {
                    out.pop();
                }
                out.push_str(";\n\n");
                clause.clear();
                need_space = false;
            }
            Tok::Punct(c) => {
                out.push(*c);
                need_space = true;
            }
        }
        i += 1;
    }
    let mut s = out.trim_end().to_string();
    s.push('\n');
    s
}

// ---------- completion ----------

/// Names the query editor completes: (text, kind) where kind is "keyword", "table" or "column".
pub fn completion_words(tables: &[Value]) -> Vec<(String, &'static str)> {
    let mut out: Vec<(String, &'static str)> = vec![];
    for t in tables {
        if let Some(n) = t["table"]["name"].as_str() {
            out.push((n.to_string(), "table"));
        }
        for c in t["columns"].as_array().into_iter().flatten() {
            if let Some(n) = c["name"].as_str() {
                if !out.iter().any(|(x, k)| x == n && *k == "column") {
                    out.push((n.to_string(), "column"));
                }
            }
        }
    }
    for k in KEYWORDS {
        out.push((k.to_uppercase(), "keyword"));
    }
    out
}

/// Columns of a table (for `table.` and `alias.` completion).
fn columns_of(tables: &[Value], table: &str) -> Vec<(String, &'static str)> {
    tables
        .iter()
        .find(|t| t["table"]["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(table)))
        .and_then(|t| t["columns"].as_array())
        .map(|c| c.iter().filter_map(|c| c["name"].as_str().map(|n| (n.to_string(), "column"))).collect())
        .unwrap_or_default()
}

/// `FROM orders o` / `JOIN users AS u`: alias → table.
fn aliases(sql: &str) -> HashMap<String, String> {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r#"(?i)\b(?:from|join|update|into)\s+[`"\[]?([\w.]+)[`"\]]?(?:\s+(?:as\s+)?([A-Za-z_]\w*))?"#).unwrap());
    let mut m = HashMap::new();
    for c in re.captures_iter(sql) {
        let t = c[1].rsplit('.').next().unwrap_or(&c[1]).to_string();
        m.insert(t.to_lowercase(), t.clone());
        if let Some(a) = c.get(2) {
            let a = a.as_str().to_lowercase();
            if !KEYWORDS.contains(&a.as_str()) {
                m.insert(a, t);
            }
        }
    }
    m
}

#[derive(Default)]
pub struct Complete {
    open: bool,
    sel: usize,
    /// Char range of the word being completed.
    start: usize,
    end: usize,
    items: Vec<(String, &'static str)>,
}

impl Complete {
    /// Call before drawing the editor: when the list is open, arrows move, Tab / Enter insert
    /// and Esc closes (the editor does not get those keys).
    pub fn keys(&mut self, ctx: &egui::Context, id: egui::Id, sql: &mut String) {
        if !self.open || self.items.is_empty() {
            return;
        }
        let (down, up, pick, esc) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Tab) || i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
            )
        });
        let n = self.items.len();
        if down {
            self.sel = (self.sel + 1) % n;
        }
        if up {
            self.sel = (self.sel + n - 1) % n;
        }
        if esc {
            self.open = false;
        }
        if pick {
            self.insert(ctx, id, sql, self.sel);
        }
    }

    fn insert(&mut self, ctx: &egui::Context, id: egui::Id, sql: &mut String, k: usize) {
        let Some((w, _)) = self.items.get(k).cloned() else { return };
        let chars: Vec<char> = sql.chars().collect();
        let (a, b) = (self.start.min(chars.len()), self.end.min(chars.len()));
        *sql = chars[..a].iter().chain(w.chars().collect::<Vec<_>>().iter()).chain(chars[b..].iter()).collect();
        let pos = a + w.chars().count();
        if let Some(mut st) = egui::TextEdit::load_state(ctx, id) {
            st.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(pos))));
            st.store(ctx, id);
        }
        self.open = false;
    }

    /// Call after drawing the editor: updates the list from the word at the cursor and draws it.
    pub fn after(&mut self, ui: &egui::Ui, p: &Palette, out: &egui::text_edit::TextEditOutput, id: egui::Id, sql: &mut String, tables: &[Value], words: &[(String, &'static str)]) {
        let Some(cur) = out.cursor_range else {
            self.open = false;
            return;
        };
        if !out.response.has_focus() {
            self.open = false;
            return;
        }
        if out.response.changed() {
            let pos: usize = cur.primary.index.into();
            let chars: Vec<char> = sql.chars().collect();
            let pos = pos.min(chars.len());
            let mut st = pos;
            while st > 0 && (chars[st - 1].is_alphanumeric() || chars[st - 1] == '_') {
                st -= 1;
            }
            let word: String = chars[st..pos].iter().collect();
            // `alias.` or `table.`: that table's columns.
            let dotted = st > 0 && chars[st - 1] == '.';
            let pool: Vec<(String, &'static str)> = if dotted {
                let mut q = st - 1;
                while q > 0 && (chars[q - 1].is_alphanumeric() || chars[q - 1] == '_') {
                    q -= 1;
                }
                let owner: String = chars[q..st - 1].iter().collect::<String>().to_lowercase();
                let al = aliases(sql);
                columns_of(tables, al.get(&owner).map(String::as_str).unwrap_or(&owner))
            } else {
                words.to_vec()
            };
            let lw = word.to_lowercase();
            let mut items: Vec<(String, &'static str)> = if word.is_empty() && !dotted {
                vec![]
            } else {
                pool.into_iter().filter(|(w, _)| w.to_lowercase().starts_with(&lw) && w.to_lowercase() != lw).collect()
            };
            // Tables and columns before keywords, shorter first.
            items.sort_by_key(|(w, k)| (*k == "keyword", w.len()));
            items.truncate(12);
            self.open = !items.is_empty();
            self.items = items;
            self.sel = 0;
            self.start = st;
            self.end = pos;
        }
        if !self.open {
            return;
        }
        let r = out.galley.pos_from_cursor(cur.primary);
        let pos = out.galley_pos + r.left_bottom().to_vec2() + egui::vec2(0.0, 2.0);
        let mut clicked = None;
        egui::Area::new(id.with("complete")).order(egui::Order::Foreground).fixed_pos(pos).show(ui.ctx(), |ui| {
            egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(4).shadow(ui.visuals().popup_shadow).show(ui, |ui| {
                ui.set_min_width(220.0);
                for (k, (w, kind)) in self.items.iter().enumerate() {
                    let (rr, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width().max(220.0), 22.0), egui::Sense::click());
                    if k == self.sel {
                        ui.painter().rect_filled(rr, 4.0, p.sel);
                    } else if resp.hovered() {
                        ui.painter().rect_filled(rr, 4.0, p.bg3);
                    }
                    let (tag, col) = match *kind {
                        "table" => ("T", Color32::from_rgb(0x2f, 0x6f, 0xe4)),
                        "column" => ("C", Color32::from_rgb(0x8a, 0x5c, 0xd6)),
                        _ => ("K", p.fg3),
                    };
                    let tr = egui::Rect::from_center_size(egui::pos2(rr.left() + 12.0, rr.center().y), egui::vec2(16.0, 16.0));
                    ui.painter().rect_filled(tr, 3.0, col.gamma_multiply(0.18));
                    ui.painter().text(tr.center(), egui::Align2::CENTER_CENTER, tag, egui::FontId::new(10.0, crate::theme::bold()), col);
                    ui.painter().text(egui::pos2(rr.left() + 26.0, rr.center().y), egui::Align2::LEFT_CENTER, w, egui::FontId::monospace(12.5), p.fg);
                    if resp.clicked() {
                        clicked = Some(k);
                    }
                }
                ui.label(RichText::new(crate::i18n::t("Tab/Enter chèn · Esc đóng")).size(10.5).color(p.fg3));
            });
        });
        if let Some(k) = clicked {
            self.insert(ui.ctx(), id, sql, k);
        }
    }
}

// ---------- EXPLAIN ----------

/// The EXPLAIN statement that returns a plan this module can draw, for an engine.
pub fn explain_sql(engine: &str, q: &str) -> Option<String> {
    let q = q.trim().trim_end_matches(';');
    match engine {
        "mysql" | "mariadb" => Some(format!("EXPLAIN FORMAT=JSON {q}")),
        "postgres" | "postgresql" => Some(format!("EXPLAIN (FORMAT JSON) {q}")),
        "sqlite" => Some(format!("EXPLAIN QUERY PLAN {q}")),
        _ => None,
    }
}

#[derive(Default, Debug)]
pub struct PlanNode {
    pub title: String,
    pub detail: Vec<(String, String)>,
    /// 0..1 share of the total cost, for the bar.
    pub weight: f32,
    pub warn: bool,
    pub children: Vec<PlanNode>,
}

fn sv(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        _ => v.to_string(),
    }
}

/// The plan of an EXPLAIN result set (the shape depends on the engine).
pub fn parse_plan(engine: &str, set: &Value) -> Option<PlanNode> {
    let rows = set["rows"].as_array()?;
    match engine {
        "sqlite" => {
            let cols: Vec<String> = set["columns"].as_array()?.iter().map(|c| c["name"].as_str().unwrap_or("").to_string()).collect();
            let ix = |n: &str| cols.iter().position(|c| c == n);
            let (id, parent, detail) = (ix("id")?, ix("parent")?, ix("detail")?);
            fn build(rows: &[Value], pid: i64, id: usize, parent: usize, detail: usize) -> Vec<PlanNode> {
                rows.iter()
                    .filter(|r| r[parent].as_i64() == Some(pid))
                    .map(|r| {
                        let d = sv(&r[detail]);
                        PlanNode { warn: d.starts_with("SCAN") && !d.contains("USING"), title: d, children: build(rows, r[id].as_i64().unwrap_or(-1), id, parent, detail), ..Default::default() }
                    })
                    .collect()
            }
            Some(PlanNode { title: "QUERY PLAN".into(), children: build(rows, 0, id, parent, detail), ..Default::default() })
        }
        _ => {
            let raw = rows.first()?.as_array()?.first()?;
            let v: Value = match raw {
                Value::String(s) => serde_json::from_str(s).ok()?,
                v => v.clone(),
            };
            if engine.starts_with("postgres") {
                let plan = v.get(0).map(|x| &x["Plan"]).or_else(|| v.get("Plan"))?;
                let total = plan["Total Cost"].as_f64().unwrap_or(1.0).max(1e-9);
                fn pg(n: &Value, total: f64) -> PlanNode {
                    let mut title = n["Node Type"].as_str().unwrap_or("?").to_string();
                    if let Some(r) = n["Relation Name"].as_str() {
                        title += &format!(" on {r}");
                    }
                    if let Some(a) = n["Alias"].as_str().filter(|a| Some(*a) != n["Relation Name"].as_str()) {
                        title += &format!(" {a}");
                    }
                    let mut detail = vec![];
                    for k in ["Total Cost", "Plan Rows", "Index Name", "Index Cond", "Filter", "Join Type", "Hash Cond", "Sort Key", "Actual Total Time", "Actual Rows"] {
                        if !n[k].is_null() {
                            detail.push((k.to_string(), sv(&n[k])));
                        }
                    }
                    let cost = n["Total Cost"].as_f64().unwrap_or(0.0);
                    PlanNode { warn: n["Node Type"] == "Seq Scan", title, detail, weight: (cost / total) as f32, children: n["Plans"].as_array().map(|a| a.iter().map(|c| pg(c, total)).collect()).unwrap_or_default() }
                }
                Some(pg(plan, total))
            } else {
                // MySQL: query_block → nested_loop / table / ordering_operation …
                let total = v["query_block"]["cost_info"]["query_cost"].as_str().and_then(|s| s.parse::<f64>().ok()).unwrap_or(1.0).max(1e-9);
                fn my(key: &str, n: &Value, total: f64) -> PlanNode {
                    let mut node = PlanNode { title: key.replace('_', " "), ..Default::default() };
                    if let Some(t) = n["table_name"].as_str() {
                        node.title = format!("{} on {t}", n["access_type"].as_str().unwrap_or("table"));
                        node.warn = n["access_type"] == "ALL";
                    }
                    for k in ["select_id", "possible_keys", "key", "key_length", "used_key_parts", "rows", "rows_examined_per_scan", "rows_produced_per_join", "r_rows", "filtered", "attached_condition", "sort_key", "using_filesort", "using_temporary_table", "message"] {
                        if !n[k].is_null() {
                            node.detail.push((k.to_string(), sv(&n[k])));
                        }
                    }
                    if let Some(c) = n["cost_info"]["prefix_cost"].as_str().or(n["cost_info"]["query_cost"].as_str()) {
                        node.detail.push(("cost".into(), c.to_string()));
                        node.weight = (c.parse::<f64>().unwrap_or(0.0) / total) as f32;
                    }
                    if let Some(o) = n.as_object() {
                        for (k, c) in o {
                            match c {
                                Value::Object(_) if k != "cost_info" => node.children.push(my(k, c, total)),
                                Value::Array(a) => {
                                    for x in a {
                                        if let Some((ck, cv)) = x.as_object().and_then(|m| m.iter().next()).filter(|_| x.as_object().is_some_and(|m| m.len() == 1)) {
                                            node.children.push(my(ck, cv, total));
                                        } else if x.is_object() {
                                            node.children.push(my(k, x, total));
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    node
                }
                Some(my("query_block", &v["query_block"], total))
            }
        }
    }
}

/// Draws a plan as an indented tree with cost bars; full scans are marked.
pub fn plan_ui(ui: &mut egui::Ui, p: &Palette, n: &PlanNode, depth: usize) {
    let warn = Color32::from_rgb(0xd2, 0x99, 0x22);
    ui.horizontal(|ui| {
        ui.add_space(depth as f32 * 18.0);
        let (r, _) = ui.allocate_exact_size(egui::vec2(10.0, 18.0), egui::Sense::hover());
        ui.painter().circle_filled(r.center(), 4.0, if n.warn { warn } else { p.accent });
        ui.label(RichText::new(&n.title).family(crate::theme::semibold()).color(p.fg));
        if n.warn {
            ui.label(RichText::new(crate::i18n::t("⚠ quét toàn bảng")).size(11.5).color(warn)).on_hover_text(crate::i18n::t("Đọc mọi dòng của bảng: cân nhắc thêm index cho điều kiện lọc / join"));
        }
        if n.weight > 0.0 {
            let (b, _) = ui.allocate_exact_size(egui::vec2(80.0, 8.0), egui::Sense::hover());
            ui.painter().rect_filled(b, 3.0, p.bg3);
            ui.painter().rect_filled(egui::Rect::from_min_size(b.min, egui::vec2(80.0 * n.weight.clamp(0.0, 1.0), 8.0)), 3.0, if n.weight > 0.6 { warn } else { p.accent });
        }
    });
    if !n.detail.is_empty() {
        ui.horizontal_wrapped(|ui| {
            ui.add_space(depth as f32 * 18.0 + 18.0);
            for (k, v) in &n.detail {
                ui.label(RichText::new(format!("{k}: {v}")).size(11.5).monospace().color(p.fg2));
                ui.add_space(6.0);
            }
        });
    }
    for c in &n.children {
        plan_ui(ui, p, c, depth + 1);
    }
}

// ---------- ER diagram ----------

fn mm_ident(s: &str) -> String {
    let s: String = s.chars().map(|c| if c.is_alphanumeric() || c == '_' { c } else { '_' }).collect();
    if s.is_empty() {
        "_".into()
    } else {
        s
    }
}

fn mm_type(s: &str) -> String {
    let t: String = s.split(['(', ' ']).next().unwrap_or(s).chars().filter(|c| c.is_alphanumeric() || *c == '_').collect();
    if t.is_empty() {
        "any".into()
    } else {
        t.to_lowercase()
    }
}

/// The tables an ER diagram shows: those matching `filter` (words, any of them in the name) and
/// the tables their foreign keys point to or come from, at most `max`. Returns (tables, matched).
pub fn er_subset(tables: &[Value], filter: &str, max: usize) -> (Vec<Value>, usize) {
    let name = |t: &Value| t["table"]["name"].as_str().unwrap_or("").to_lowercase();
    let words: Vec<String> = filter.split([',', ' ']).map(|w| w.trim().to_lowercase()).filter(|w| !w.is_empty()).collect();
    let hit: Vec<&Value> = tables.iter().filter(|t| words.is_empty() || words.iter().any(|w| name(t).contains(w))).collect();
    let matched = hit.len();
    let mut keep: Vec<String> = hit.iter().map(|t| name(t)).collect();
    if !words.is_empty() {
        // Neighbours through foreign keys, both ways.
        for t in tables {
            let refs: Vec<String> = t["foreign_keys"].as_array().into_iter().flatten().filter_map(|f| f["ref_table"].as_str().map(str::to_lowercase)).collect();
            let n = name(t);
            if keep.contains(&n) {
                keep.extend(refs);
            } else if refs.iter().any(|r| hit.iter().any(|h| name(h) == *r)) {
                keep.push(n);
            }
        }
    }
    let mut out: Vec<Value> = tables.iter().filter(|t| keep.contains(&name(t))).cloned().collect();
    out.truncate(max);
    (out, matched)
}

/// Mermaid `erDiagram` text for Strata's `/er` tables: columns with PK / FK marks, and one
/// relationship per foreign key.
pub fn er_mermaid(db: &str, tables: &[Value]) -> String {
    let mut s = format!("---\ntitle: {db}\n---\nerDiagram\n");
    for t in tables {
        let name = mm_ident(t["table"]["name"].as_str().unwrap_or("?"));
        let fk_cols: Vec<String> = t["foreign_keys"].as_array().into_iter().flatten().flat_map(|f| f["columns"].as_array().into_iter().flatten().filter_map(|c| c.as_str().map(str::to_string))).collect();
        s += &format!("    {name} {{\n");
        for c in t["columns"].as_array().into_iter().flatten() {
            let cn = c["name"].as_str().unwrap_or("");
            let mut keys = vec![];
            if c["primary_key"].as_bool().unwrap_or(false) {
                keys.push("PK");
            }
            if fk_cols.iter().any(|f| f == cn) {
                keys.push("FK");
            }
            s += &format!("        {} {}{}\n", mm_type(c["data_type"].as_str().unwrap_or("")), mm_ident(cn), if keys.is_empty() { String::new() } else { format!(" {}", keys.join(",")) });
        }
        s += "    }\n";
    }
    for t in tables {
        let name = mm_ident(t["table"]["name"].as_str().unwrap_or("?"));
        for f in t["foreign_keys"].as_array().into_iter().flatten() {
            if !tables.iter().any(|x| x["table"]["name"] == f["ref_table"]) {
                continue;
            }
            let target = mm_ident(f["ref_table"].as_str().unwrap_or("?"));
            let label = f["columns"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")).unwrap_or_default();
            s += &format!("    {target} ||--o{{ {name} : \"{}\"\n", label.replace('"', "'"));
        }
    }
    s
}

// ---------- schema comparison ----------

#[derive(Debug, PartialEq)]
pub enum Diff {
    /// Table only in the source.
    TableMissing(String),
    /// Table only in the target.
    TableExtra(String),
    ColumnMissing(String, String, String),
    ColumnExtra(String, String),
    /// (table, column, source type, target type)
    TypeDiffers(String, String, String, String),
}

fn cols(t: &Value) -> Vec<(String, String, bool)> {
    t["columns"].as_array().into_iter().flatten().map(|c| (c["name"].as_str().unwrap_or("").to_string(), c["data_type"].as_str().unwrap_or("").to_string(), c["nullable"].as_bool().unwrap_or(true))).collect()
}

/// What the target lacks or has extra compared with the source.
pub fn diff(source: &[Value], target: &[Value]) -> Vec<Diff> {
    let name = |t: &Value| t["table"]["name"].as_str().unwrap_or("").to_string();
    let find = |list: &[Value], n: &str| list.iter().find(|t| name(t).eq_ignore_ascii_case(n)).cloned();
    let mut out = vec![];
    for s in source {
        let n = name(s);
        match find(target, &n) {
            None => out.push(Diff::TableMissing(n)),
            Some(t) => {
                let tc = cols(&t);
                for (c, ty, _) in cols(s) {
                    match tc.iter().find(|x| x.0.eq_ignore_ascii_case(&c)) {
                        None => out.push(Diff::ColumnMissing(n.clone(), c, ty)),
                        Some(x) if !x.1.eq_ignore_ascii_case(&ty) => out.push(Diff::TypeDiffers(n.clone(), c, ty, x.1.clone())),
                        _ => {}
                    }
                }
                for (c, _, _) in tc {
                    if !cols(s).iter().any(|x| x.0.eq_ignore_ascii_case(&c)) {
                        out.push(Diff::ColumnExtra(n.clone(), c));
                    }
                }
            }
        }
    }
    for t in target {
        if find(source, &name(t)).is_none() {
            out.push(Diff::TableExtra(name(t)));
        }
    }
    out
}

/// SQL that brings the target closer to the source: CREATE TABLE (from the source's DDL when
/// Strata has it, else built from the columns), ADD COLUMN and type changes. Nothing is dropped.
pub fn diff_sql(engine: &str, source: &[Value], diffs: &[Diff]) -> String {
    let q = |s: &str| if engine == "mysql" || engine == "mariadb" { format!("`{s}`") } else { format!("\"{s}\"") };
    let mut out = String::new();
    for d in diffs {
        match d {
            Diff::TableMissing(t) => {
                let src = source.iter().find(|x| x["table"]["name"].as_str() == Some(t.as_str()));
                if let Some(ddl) = src.and_then(|s| s["ddl"].as_str()).filter(|d| !d.trim().is_empty()) {
                    out += &format!("{};\n\n", ddl.trim().trim_end_matches(';'));
                } else if let Some(s) = src {
                    let body: Vec<String> = cols(s).iter().map(|(c, ty, null)| format!("  {} {}{}", q(c), ty, if *null { "" } else { " NOT NULL" })).collect();
                    let pk: Vec<String> = s["columns"].as_array().into_iter().flatten().filter(|c| c["primary_key"].as_bool().unwrap_or(false)).filter_map(|c| c["name"].as_str().map(|n| q(n))).collect();
                    let mut lines = body;
                    if !pk.is_empty() {
                        lines.push(format!("  PRIMARY KEY ({})", pk.join(", ")));
                    }
                    out += &format!("CREATE TABLE {} (\n{}\n);\n\n", q(t), lines.join(",\n"));
                }
            }
            Diff::ColumnMissing(t, c, ty) => out += &format!("ALTER TABLE {} ADD COLUMN {} {};\n", q(t), q(c), ty),
            Diff::TypeDiffers(t, c, ty, _) => {
                if engine.starts_with("postgres") {
                    out += &format!("ALTER TABLE {} ALTER COLUMN {} TYPE {};\n", q(t), q(c), ty);
                } else if engine == "mysql" || engine == "mariadb" {
                    out += &format!("ALTER TABLE {} MODIFY COLUMN {} {};\n", q(t), q(c), ty);
                } else {
                    out += &format!("-- {t}.{c}: {ty} (SQLite cannot change a column type in place)\n");
                }
            }
            _ => {}
        }
    }
    out
}

// ---------- import ----------

/// A file read for import: column names and rows of JSON values.
pub struct Sheet {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
}

fn parse_csv(text: &str, sep: char) -> Sheet {
    let mut rows: Vec<Vec<String>> = vec![];
    let mut row = vec![];
    let mut cell = String::new();
    let mut quoted = false;
    let mut it = text.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(c) = it.next() {
        if quoted {
            if c == '"' {
                if it.peek() == Some(&'"') {
                    cell.push('"');
                    it.next();
                } else {
                    quoted = false;
                }
            } else {
                cell.push(c);
            }
        } else if c == '"' && cell.is_empty() {
            quoted = true;
        } else if c == sep {
            row.push(std::mem::take(&mut cell));
        } else if c == '\n' || c == '\r' {
            if c == '\r' && it.peek() == Some(&'\n') {
                it.next();
            }
            row.push(std::mem::take(&mut cell));
            if !(row.len() == 1 && row[0].is_empty()) {
                rows.push(std::mem::take(&mut row));
            } else {
                row.clear();
            }
        } else {
            cell.push(c);
        }
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        rows.push(row);
    }
    let columns = if rows.is_empty() { vec![] } else { rows.remove(0) };
    // Empty cells become NULL; the rest stay text (the database converts).
    let rows = rows.into_iter().map(|r| r.into_iter().map(|v| if v.is_empty() { Value::Null } else { Value::String(v) }).collect()).collect();
    Sheet { columns, rows }
}

/// Reads a CSV, TSV, JSON (array of objects) or spreadsheet file.
pub fn read_file(path: &std::path::Path) -> Result<Sheet, String> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "xlsx" | "xls" | "xlsm" | "ods" => {
            let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
            let sheets = strata_core::export::parse_spreadsheet(bytes).map_err(|e| e.to_string())?;
            let s = sheets.into_iter().next().ok_or("empty workbook")?;
            Ok(Sheet { columns: s.columns, rows: s.rows })
        }
        "json" | "jsonl" | "ndjson" => {
            let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
            let items: Vec<Value> = match serde_json::from_str::<Value>(&text) {
                Ok(Value::Array(a)) => a,
                Ok(v @ Value::Object(_)) => vec![v],
                _ => text.lines().filter(|l| !l.trim().is_empty()).map(serde_json::from_str).collect::<Result<_, _>>().map_err(|e| e.to_string())?,
            };
            let mut columns: Vec<String> = vec![];
            for it in &items {
                for k in it.as_object().into_iter().flat_map(|o| o.keys()) {
                    if !columns.contains(k) {
                        columns.push(k.clone());
                    }
                }
            }
            let rows = items
                .iter()
                .map(|it| {
                    columns
                        .iter()
                        .map(|c| match &it[c] {
                            v @ (Value::Object(_) | Value::Array(_)) => Value::String(v.to_string()),
                            v => v.clone(),
                        })
                        .collect()
                })
                .collect();
            Ok(Sheet { columns, rows })
        }
        _ => {
            let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
            let first = text.lines().next().unwrap_or("");
            let sep = if ext == "tsv" || first.matches('\t').count() > first.matches(',').count() { '\t' } else if first.matches(';').count() > first.matches(',').count() { ';' } else { ',' };
            Ok(parse_csv(&text, sep))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn writes() {
        assert!(is_write("update t set a=1"));
        assert!(is_write("  -- x\nDELETE FROM t"));
        assert!(is_write("select 1; drop table t"));
        assert!(!is_write("select * from t where note = 'delete me'"));
        assert!(!is_write("SELECT 1"));
        assert!(is_write("with x as (select 1) delete from t"));
    }

    #[test]
    fn formats() {
        let f = format_sql("select a, b, count(*) from orders o left join users u on u.id = o.user_id where a = 1 and b in (1,2) group by a order by b desc limit 10");
        assert_eq!(
            f,
            "SELECT\n  a,\n  b,\n  COUNT(*)\nFROM orders o\nLEFT JOIN users u\n  ON u.id = o.user_id\nWHERE a = 1\n  AND b IN (1, 2)\nGROUP BY a\nORDER BY b DESC\nLIMIT 10\n"
        );
        assert_eq!(format_sql("select a.* from t a"), "SELECT\n  a.*\nFROM t a\n");
        assert_eq!(format_sql("select 'a, b' from t; delete from t where x between 1 and 2"), "SELECT\n  'a, b'\nFROM t;\n\nDELETE FROM t\nWHERE x BETWEEN 1 AND 2\n");
    }

    #[test]
    fn csv() {
        let s = parse_csv("a,b\n1,\"x, \"\"y\"\"\"\n2,\n", ',');
        assert_eq!(s.columns, vec!["a", "b"]);
        assert_eq!(s.rows[0][1], json!("x, \"y\""));
        assert_eq!(s.rows[1][1], Value::Null);
    }

    #[test]
    fn er_and_diff() {
        let users = json!({"table":{"name":"users"},"columns":[{"name":"id","data_type":"int","primary_key":true,"nullable":false}],"foreign_keys":[]});
        let orders = json!({"table":{"name":"orders"},"columns":[{"name":"id","data_type":"int","primary_key":true},{"name":"user_id","data_type":"int"}],"foreign_keys":[{"columns":["user_id"],"ref_table":"users"}]});
        let m = er_mermaid("shop", &[users.clone(), orders.clone()]);
        assert!(m.contains("users ||--o{ orders : \"user_id\""));
        assert!(m.contains("int user_id FK"));
        let d = diff(&[users.clone(), orders.clone()], &[json!({"table":{"name":"users"},"columns":[{"name":"id","data_type":"bigint"}]})]);
        assert!(d.contains(&Diff::TableMissing("orders".into())));
        assert!(d.contains(&Diff::TypeDiffers("users".into(), "id".into(), "int".into(), "bigint".into())));
        let sql = diff_sql("mysql", &[users, orders], &d);
        assert!(sql.contains("CREATE TABLE `orders`"));
        assert!(sql.contains("MODIFY COLUMN `id` int"));
    }

    #[test]
    fn plans() {
        let set = json!({"columns":[{"name":"id"},{"name":"parent"},{"name":"notused"},{"name":"detail"}],"rows":[[2,0,0,"SCAN t"],[3,0,0,"SEARCH u USING INDEX x (id=?)"]]});
        let p = parse_plan("sqlite", &set).unwrap();
        assert_eq!(p.children.len(), 2);
        assert!(p.children[0].warn);
        let pg = json!({"columns":[{"name":"QUERY PLAN"}],"rows":[[[{"Plan":{"Node Type":"Hash Join","Total Cost":10.0,"Plans":[{"Node Type":"Seq Scan","Relation Name":"t","Total Cost":4.0}]}}]]]});
        let p = parse_plan("postgres", &pg).unwrap();
        assert_eq!(p.children[0].title, "Seq Scan on t");
        let my = json!({"columns":[{"name":"EXPLAIN"}],"rows":[["{\"query_block\":{\"select_id\":1,\"cost_info\":{\"query_cost\":\"2.0\"},\"table\":{\"table_name\":\"t\",\"access_type\":\"ALL\",\"cost_info\":{\"prefix_cost\":\"2.0\"}}}}"]]});
        let p = parse_plan("mysql", &my).unwrap();
        assert_eq!(p.children[0].title, "ALL on t");
        assert!(p.children[0].warn);
    }

    #[test]
    fn alias_map() {
        let a = aliases("select * from orders o join shop.users as u on u.id = o.uid");
        assert_eq!(a.get("o").map(String::as_str), Some("orders"));
        assert_eq!(a.get("u").map(String::as_str), Some("users"));
    }
}
