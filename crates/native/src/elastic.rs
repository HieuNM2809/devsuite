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
    Streams,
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
    /// A JSON answer (templates, ILM policies, stats…) as a folding tree or as text. `open` is the
    /// depth shown open, `gen` changes to apply it again (expand / collapse all).
    Json { title: String, text: String, value: Value, tree: bool, open: usize, gen: u32 },
    /// Two indices side by side (read-only): their `_cat/indices` numbers and a mapping diff.
    Compare { a: String, b: String, rows: Option<Result<Vec<FieldDiff>, String>>, only_diff: bool, filter: String },
    Create { name: String, shards: String, replicas: String, mappings: String },
    /// `need`: text to type before the button works (empty: none); `typed`: what was typed.
    Confirm { text: String, label: String, method: String, path: String, need: String, typed: String },
    Alias { index: String, alias: String },
    /// A JSON body sent with an editable method and path (templates, ILM policies, repositories…).
    Editor { title: String, method: String, path: String, body: String },
    /// An index mapping as a field tree (the JSON on demand).
    Mapping { index: String, rows: Vec<MapField>, json: String, show_json: bool, filter: String },
    /// A destructive request that needs a body (delete a document by query, take an alias off):
    /// `label` on its button, `what` in the toast.
    ConfirmBody { text: String, label: String, what: String, method: String, path: String, body: String },
    /// An index's settings as a tree (its own, and the defaults on demand), the JSON on demand.
    Settings { index: String, rows: Vec<SetRow>, defaults: Vec<SetRow>, json: String, show_json: bool, show_defaults: bool, filter: String, edit: Value },
    /// A document's source in a JSON editor; `confirm` shows the request before it is sent.
    /// `rounded_ok`: a number that may have been rounded was seen and accepted.
    DocEdit { index: String, id: String, text: String, seq: Option<(u64, u64)>, confirm: bool, rounded_ok: bool },
    /// Console requests that delete or rewrite data, run once confirmed.
    ConsoleConfirm { reqs: Vec<ConsoleReq> },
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
    idx_health: HealthF,
    selected: BTreeSet<String>,
    /// The index action running, and the ones waiting (a bulk action on many indices is several
    /// requests; a new action waits instead of dropping the one in flight).
    op: Option<(OpStep, Pending)>,
    op_queue: std::collections::VecDeque<OpStep>,
    op_group: u64,
    modal: Option<Modal>,
    note: Option<(String, bool)>,
    /// An auto refresh is running: the note of the round before goes only when this one is over
    /// (cleared at once, it blinked and the page jumped at every interval).
    note_stale: bool,
    /// Why the health, the nodes and the index list could not be read (None: they were).
    health_err: Option<String>,
    nodes_err: Option<String>,
    indices_err: Option<String>,
    /// The dialogs whose requests (by group) are on their way: each opens again with what was typed
    /// if the cluster refuses it, with the reason, once no other dialog is open.
    op_back: Vec<(u64, Modal)>,
    refused: std::collections::VecDeque<(Modal, String)>,
    modal_err: Option<String>,
    /// The text of the open editor when it opened, and whether closing it was held to ask.
    modal_base: Option<String>,
    modal_ask: bool,
    s_index: String,
    s_query: String,
    s_size: String,
    s_from: u64,
    s_req: Option<Pending>,
    /// The index the request in flight searches, and the one the documents shown came from: the
    /// index box may have been edited since, and a document is deleted or saved where it was found.
    s_sent: String,
    s_docs_index: String,
    s_res: Option<Value>,
    s_json: bool,
    /// The answer as indented JSON, made once for the JSON view (not on every frame).
    s_pretty: Option<String>,
    /// Discover: the documents of the answer, its aggregations and the error of the last search.
    s_docs: Vec<Value>,
    s_aggs: Option<Value>,
    s_err: Option<String>,
    /// The fields of the searched index (from its mapping) and the index they are for.
    s_fields: Vec<MapField>,
    s_fields_for: Option<String>,
    /// The fields are loaded again before the next search (F5: the mapping may have changed).
    s_fields_stale: bool,
    s_fields_req: Option<(String, Pending)>,
    /// Search once the mapping is in (it gives the time field).
    s_after_map: bool,
    s_time: Option<String>,
    /// Index in `RANGES`.
    s_range: usize,
    /// An exact span [from, to) in epoch ms picked on the histogram; it replaces the range.
    s_span: Option<(i64, i64)>,
    /// The bars being dragged over on the histogram (first, last touched).
    s_brush: Option<(usize, usize)>,
    /// The search on its way is the page shown, asked again: the open document stays open.
    s_same: bool,
    /// …by the live tail: its answer is dropped when a document was opened meanwhile.
    s_tail: bool,
    /// The filter of the index picker.
    s_pick: String,
    /// Sort: (field, descending).
    s_sort: Option<(String, bool)>,
    /// Chosen columns (none: the whole document).
    s_cols: Vec<String>,
    s_field_filter: String,
    /// The document open in the side pane.
    s_doc: Option<usize>,
    /// The open document moved by ↑ / ↓: the hits table scrolls to its row once.
    s_doc_jump: bool,
    /// The index whose mapping is loading for the mapping tree.
    map_req: Option<(String, Pending)>,
    /// The index whose settings are loading for the settings tree.
    set_req: Option<(String, Pending)>,
    /// The document loading for the editor: (index, id, request).
    doc_req: Option<(String, String, Pending)>,
    /// Console (Dev Tools): the text with its requests, the cursor (char index) and the last request sent.
    r_text: String,
    r_cursor: usize,
    /// The selection (char indices, unordered) of the last frame.
    r_sel: (usize, usize),
    r_tree: bool,
    /// When the text changed and is not saved yet.
    r_dirty: Option<std::time::Instant>,
    r_req: Option<(Pending, std::time::Instant)>,
    /// The requests still to run, the runs of the last Ctrl+Enter and the one shown.
    r_queue: std::collections::VecDeque<ConsoleReq>,
    r_runs: Vec<ConsoleRun>,
    r_show: usize,
    r_line: LineComplete,
    r_hist: Vec<HistItem>,
    r_hist_filter: String,
    /// "Clear history" clicked once: it asks before the history goes.
    r_hist_clear: bool,
    s_pending_demo: bool,
    /// Test switch: a state to open once the data is in (see set_view).
    demo: &'static str,
    /// Colours of the console text, of the answer shown and of Discover's JSON, made once per text.
    r_hl: (u64, egui::text::LayoutJob),
    r_res_hl: crate::syntax::Cache,
    s_json_hl: crate::syntax::Cache,
    /// The width and columns the index and node tables were laid out for.
    idx_cols: (f32, usize),
    node_cols: (f32, usize),
    r_complete: crate::dbx::Complete,
    /// Completion words, and the index they were loaded for.
    r_words: Vec<(String, &'static str)>,
    r_words_for: Option<String>,
    r_words_req: Option<(String, Pending)>,
    /// Fields per index whose mapping was loaded, the indices already asked for (once per
    /// connection: one panel is one connection) and the index in the path with the time it
    /// was last changed (mappings load only once the typing stops).
    r_words_cache: std::collections::HashMap<String, Vec<String>>,
    r_words_tried: std::collections::HashSet<String>,
    r_words_wait: Option<(String, std::time::Instant)>,
    mg: Mg,
    /// The section shown and its data (templates: composable, then legacy).
    mg_loaded: Option<Mg>,
    mg_filter: String,
    mg_data: Option<Result<Value, String>>,
    mg_data2: Option<Result<Value, String>>,
    mg_req: Option<Pending>,
    mg_req2: Option<Pending>,
    snap_repo: String,
    snaps: Option<Result<Value, String>>,
    snaps_req: Option<Pending>,
    /// Shards that are not started (loaded when the health shows some), and the shard whose
    /// allocation is being explained with its answer (asked for on a click).
    shards: Option<Result<Vec<ShardRow>, String>>,
    shards_req: Option<Pending>,
    explain: Option<(ShardRow, Option<Result<Value, String>>)>,
    explain_req: Option<Pending>,
    /// Discover's query builder: open, its rows, and whether any row (OR) or every row (AND) must match.
    s_qb_open: bool,
    s_qb_rows: Vec<QbRow>,
    s_qb_any: bool,
    /// Saved searches of this connection, the name typed to save one, a delete awaiting its second click.
    s_saved: Vec<SavedSearch>,
    s_save_name: String,
    s_saved_del: Option<usize>,
    /// Overview auto refresh: the interval (0 off), the last reload and when the health last came in.
    auto_secs: u64,
    auto_last: std::time::Instant,
    health_at: Option<chrono::DateTime<chrono::Local>>,
    /// Discover's histogram of hits over time: shown, wanted with the next search (only searches
    /// the user asks for send it, not paging or sorting), its request and the last answer.
    s_hist_on: bool,
    s_hist_want: bool,
    s_hist_req: Option<Pending>,
    s_hist: Option<Result<Hist, String>>,
    /// The mapping request of an index comparison: (a, b, request).
    cmp_req: Option<(String, String, Pending)>,
    /// Discover's live tail: the interval (0 off, for this session only) and the last search sent.
    s_auto: u64,
    s_auto_last: std::time::Instant,
    /// The index, query and size boxes as they were at the last search asked for: paging, sorting,
    /// F5 and the live tail repeat that one, not what is being typed since.
    s_asked: Option<Asked>,
    /// The time field of a saved search just opened, with its index: set once the mapping is in.
    s_time_open: Option<(String, TimeSel)>,
    /// The field paths and the top-level keys of `s_docs`, collected once per answer.
    s_paths: Vec<String>,
    s_keys: Vec<String>,
    /// The last index action (its group) a part of which had a problem.
    op_bad: u64,
    /// The saved parts that could not be read yet, and the last try.
    unread: Unread,
    unread_at: std::time::Instant,
    /// A dialog's write held on a production connection until it is confirmed (method, path and
    /// so on), with the dialog's text it was made from: an edit drops it.
    modal_held: Option<((String, String, String, Option<String>), String)>,
    /// The typed ends of Discover's time span, and the span they were last filled from.
    s_from_text: String,
    s_to_text: String,
    s_typed_for: Option<(i64, i64)>,
    /// The way back from "around this document", and the document to open with the next answer.
    s_back: Option<Back>,
    s_want: Option<String>,
    /// The export of every hit: its requests, then the file being written (with the message to
    /// show once it is).
    x_run: Option<Export>,
    x_write: Option<(String, std::sync::mpsc::Receiver<Result<(), String>>)>,
    r_find: Find,
    /// Counts the console's runs (the answers found in are those of one run).
    r_gen: u64,
}

/// The search left to look around a document, to go back to it.
struct Back {
    index: String,
    query: String,
    size: String,
    from: u64,
    range: usize,
    span: Option<(i64, i64)>,
    time: Option<String>,
    sort: Option<(String, bool)>,
    /// The document that was open.
    id: String,
    /// The span around the document, and the document's time as text.
    around: (i64, i64),
    at: String,
}

/// Every hit of a search on its way to a file, page by page.
struct Export {
    path: std::path::PathBuf,
    json: bool,
    /// The `_search` path and body of the first page.
    url: String,
    body: Value,
    time: Option<String>,
    cols: Vec<String>,
    docs: Vec<Value>,
    from: u64,
    total: u64,
    bytes: usize,
    req: Pending,
}

/// Find in the console's answer (its text view).
#[derive(Default)]
struct Find {
    open: bool,
    q: String,
    /// The byte ranges found, and what they were found in: (run of requests, answer, text looked for).
    hits: Vec<(usize, usize)>,
    key: Option<(u64, usize, String)>,
    cur: usize,
    /// Scroll to the current match; put the cursor in the box.
    go: bool,
    focus: bool,
    /// The answer with its matches marked, made once per match and theme.
    job: Option<(u64, egui::text::LayoutJob)>,
}

/// What a search was asked with: the text of the index, query and size boxes.
struct Asked {
    index: String,
    query: String,
    size: String,
}

/// A JSON modal for a value, shown as a tree (two levels open) when it has members.
fn json_modal(title: impl Into<String>, v: &Value) -> Modal {
    let tree = matches!(v, Value::Object(o) if !o.is_empty()) || matches!(v, Value::Array(a) if !a.is_empty());
    Modal::Json { title: title.into(), text: serde_json::to_string_pretty(v).unwrap_or_default(), value: v.clone(), tree, open: 2, gen: 0 }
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

/// Health colours, darker on light themes so text in them stays readable (GitHub's tones).
fn health_color(p: &Palette, h: &str) -> Color32 {
    let rgb = |v: u32| Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
    match (h, p.dark) {
        ("green", true) => rgb(0x3fb950),
        ("green", false) => rgb(0x1a7f37),
        ("yellow", true) => rgb(0xd29922),
        ("yellow", false) => rgb(0x9a6700),
        ("red", true) => rgb(0xf85149),
        ("red", false) => rgb(0xcf222e),
        // Date fields in the mapping and Discover.
        ("purple", true) => rgb(0xa371f7),
        ("purple", false) => rgb(0x8250df),
        _ => p.fg3,
    }
}

/// A one-line text field 30 px high, like the kit buttons beside it.
fn field(te: egui::TextEdit<'_>) -> egui::TextEdit<'_> {
    te.margin(egui::Margin::symmetric(8, 6)).align(egui::Align2::LEFT_CENTER).min_size(egui::vec2(0.0, 30.0))
}

fn size(n: u64) -> String {
    crate::onedrive::fmt_size(n)
}

/// A dialog's width: what it wants, narrower in a small window so it is not cut off (never
/// under 280).
fn fit_width(want: f32, screen: f32) -> f32 {
    want.min(screen - 80.0).max(280.0)
}

/// The height of a dialog's scrolling part: what it wants, less in a short window (`rest` is what
/// the dialog has around it), so that its buttons stay on screen.
fn fit_height(want: f32, screen: f32, rest: f32) -> f32 {
    want.min(screen - rest).max(96.0)
}

/// Below this width a toolbar wraps and its right-hand group gets a row of its own, instead of
/// drawing over the controls on the left.
const NARROW: f32 = 900.0;

/// Which Discover panes fit `w` points: (fields, hits, document). Narrow, an open document takes
/// the whole width (its × goes back to the hits) and the field list gives way first.
fn discover_panes(w: f32, doc_open: bool) -> (bool, bool, bool) {
    if doc_open && w < 760.0 {
        (false, false, true)
    } else if w < 560.0 {
        (false, true, false)
    } else {
        (true, true, doc_open)
    }
}

/// The row `delta` away from `cur` among `len` rows; None past either end.
fn doc_step(cur: usize, len: usize, delta: isize) -> Option<usize> {
    cur.checked_add_signed(delta).filter(|&to| to < len)
}

/// The index list shown, as TSV for a spreadsheet: a header, then one row per index (sizes in
/// bytes, aliases comma-separated; tabs and line breaks inside values become spaces).
fn indices_tsv(rows: &[Value], aliases: &std::collections::HashMap<String, Vec<String>>) -> String {
    let clean = |s: &str| s.replace(['\t', '\n', '\r'], " ");
    let mut out = String::from("health\tstatus\tindex\tdocs.count\tstore.size.bytes\tpri\trep\tcreation.date\taliases\n");
    for i in rows {
        let name = i["index"].as_str().unwrap_or("");
        let s = |k: &str| clean(i[k].as_str().unwrap_or(""));
        let al = aliases.get(name).map(|a| a.join(",")).unwrap_or_default();
        out.push_str(&format!("{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n", s("health"), s("status"), clean(name), num(&i["docs.count"]), num(&i["store.size"]), s("pri"), s("rep"), s("creation.date.string"), clean(&al)));
    }
    out
}

/// Discover's pager, right to left (last, next, page / pages, previous, first): the page
/// (0-based) to go to. Elasticsearch pages through the first 10 000 hits only.
fn pager(ui: &mut egui::Ui, p: &Palette, from: u64, size: u64, total: u64, busy: bool) -> Option<u64> {
    let size = size.max(1);
    let mut to = None;
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let last = last_page(total, size);
        let page = from / size;
        if ui.add_enabled(page < last && !busy, |ui: &mut egui::Ui| kit::icon_btn(ui, p, "last", crate::i18n::t("Trang cuối"))).clicked() {
            to = Some(last);
        }
        if ui.add_enabled(page < last && !busy, |ui: &mut egui::Ui| kit::icon_btn(ui, p, "chevron-right", crate::i18n::t("Trang sau"))).clicked() {
            to = Some(page + 1);
        }
        let pl = ui.label(RichText::new(format!("{} / {}", page + 1, last + 1)).size(12.0));
        if total > RESULT_WINDOW {
            pl.on_hover_text(crate::i18n::t("Chỉ duyệt được 10 000 kết quả đầu: thu hẹp truy vấn hoặc khoảng thời gian để xem phần còn lại."));
        }
        if ui.add_enabled(page > 0 && !busy, |ui: &mut egui::Ui| kit::icon_btn(ui, p, "chevron-left", crate::i18n::t("Trang trước"))).clicked() {
            to = Some(page - 1);
        }
        if ui.add_enabled(page > 0 && !busy, |ui: &mut egui::Ui| kit::icon_btn(ui, p, "first", crate::i18n::t("Trang đầu"))).clicked() {
            to = Some(0);
        }
    });
    to
}

/// A rounded tag of a fixed height, painted: a Frame inside a row (a table cell, a toolbar) takes
/// the height of the whole row, and the tags of two rows touched each other.
fn chip(ui: &mut egui::Ui, text: &str, font: egui::FontId, fg: Color32, fill: Color32, dot: bool, min: egui::Vec2) -> egui::Response {
    let g = ui.painter().layout_no_wrap(text.to_string(), font, fg);
    let (pad, dw) = if dot { (8.0, 13.0) } else { (6.0, 0.0) };
    let (r, resp) = ui.allocate_exact_size(egui::vec2((g.size().x + dw + 2.0 * pad).max(min.x), min.y), egui::Sense::hover());
    ui.painter().rect_filled(r, (min.y / 2.0).min(9.0), fill);
    if dot {
        ui.painter().circle_filled(egui::pos2(r.left() + pad + 4.0, r.center().y), 4.0, fg);
    }
    let x = if dot { r.left() + pad + dw } else { r.center().x - g.size().x / 2.0 };
    ui.painter().galley(egui::pos2(x, r.center().y - g.size().y / 2.0), g, fg);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
    resp
}

fn pill(ui: &mut egui::Ui, text: &str, c: Color32) -> egui::Response {
    chip(ui, text, egui::FontId::new(12.0, crate::theme::semibold()), c, c.gamma_multiply(0.16), true, egui::vec2(0.0, 22.0))
}

/// A grey tag (node roles, aliases), like kit::badge at a fixed height.
fn tag(ui: &mut egui::Ui, p: &Palette, text: &str) -> egui::Response {
    chip(ui, text, egui::FontId::proportional(11.0), p.fg2, p.bg3, false, egui::vec2(0.0, 18.0))
}

/// The letter of a field type, all the same width so the names beside them line up.
fn type_chip(ui: &mut egui::Ui, p: &Palette, ty: &str) -> egui::Response {
    let c = type_color(ty, p);
    chip(ui, type_tag(ty), egui::FontId::monospace(10.5), c, c.gamma_multiply(0.14), false, egui::vec2(28.0, 16.0))
}

/// Combo boxes of this row 30 points high, like the buttons beside them.
fn tall_combos(ui: &mut egui::Ui) {
    ui.spacing_mut().button_padding.y = 6.0;
    ui.spacing_mut().interact_size.y = 30.0;
}

/// Text cut with "…" to `w` points in its own font (kit::elide measures the regular one).
fn elide_font(ui: &egui::Ui, text: &str, w: f32, font: &egui::FontId) -> String {
    kit::elide_with(text, w, |t| ui.painter().layout_no_wrap(t.to_string(), font.clone(), Color32::WHITE).size().x)
}

/// The width of a text in the body font (to share out a toolbar row).
fn text_w(ui: &egui::Ui, text: &str) -> f32 {
    ui.painter().layout_no_wrap(text.to_string(), egui::TextStyle::Body.resolve(ui.style()), Color32::WHITE).size().x
}

/// Which columns of a table fit `w` points. Each is (key, width, rank): while they are too wide
/// together, the one with the highest rank goes; rank 0 always stays. A column costs its width
/// plus 9 (egui_extras' cell margins and line).
fn fit_cols(cols: &[(&'static str, f32, u8)], w: f32) -> Vec<(&'static str, f32)> {
    let mut left: Vec<(&'static str, f32, u8)> = cols.to_vec();
    while left.iter().map(|c| c.1 + 9.0).sum::<f32>() > w {
        let Some(k) = (0..left.len()).filter(|&i| left[i].2 > 0).max_by_key(|&i| left[i].2) else { break };
        left.remove(k);
    }
    left.into_iter().map(|c| (c.0, c.1)).collect()
}

/// The index list: the columns a narrow window drops are in the name's tooltip.
const IDX_COLS: &[(&str, f32, u8)] = &[("", 28.0, 0), ("health", 78.0, 0), ("index", 160.0, 0), ("status", 78.0, 3), ("docs.count", 96.0, 0), ("store.size", 88.0, 1), ("pri", 36.0, 5), ("rep", 36.0, 6), ("creation.date.string", 122.0, 4), ("aliases", 120.0, 2), ("menu", 28.0, 0)];

const NODE_COLS: &[(&str, f32, u8)] = &[("name", 150.0, 0), ("ip", 104.0, 3), ("roles", 150.0, 2), ("heap.percent", 96.0, 0), ("ram.percent", 96.0, 1), ("disk.used_percent", 96.0, 0), ("cpu", 96.0, 0), ("load_1m", 64.0, 4), ("version", 64.0, 5)];

/// How many cards of at least `min` points fit a row of `w` (gap 10), and their width.
fn card_grid(w: f32, n: usize, min: f32) -> (usize, f32) {
    let per = (((w + 10.0) / (min + 10.0)).floor().max(1.0) as usize).min(n.max(1));
    (per, ((w - 10.0 * (per - 1) as f32) / per as f32).floor())
}

/// A percentage as a bar and a number, the width of its cell; "—" when the cluster does not say.
/// `warn`: coloured when high (not RAM: the file cache keeps it near full on a healthy node).
fn meter(ui: &mut egui::Ui, p: &Palette, pct: Option<f32>, w: f32, warn: bool) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(w, 18.0), egui::Sense::hover());
    let Some(pct) = pct else {
        ui.painter().text(egui::pos2(r.left(), r.center().y), egui::Align2::LEFT_CENTER, "—", egui::FontId::proportional(11.5), p.fg3);
        return;
    };
    let bar = egui::Rect::from_min_size(egui::pos2(r.left(), r.center().y - 3.0), egui::vec2((w - 38.0).max(10.0), 6.0));
    ui.painter().rect_filled(bar, 3.0, p.bg3);
    let c = if warn && pct > 90.0 { health_color(p, "red") } else if warn && pct > 75.0 { health_color(p, "yellow") } else { p.accent };
    ui.painter().rect_filled(egui::Rect::from_min_size(bar.min, egui::vec2(bar.width() * (pct / 100.0).clamp(0.0, 1.0), 6.0)), 3.0, c);
    ui.painter().text(egui::pos2(r.right(), r.center().y), egui::Align2::RIGHT_CENTER, format!("{pct:.0}%"), egui::FontId::proportional(11.5), p.fg2);
}

/// One number of the overview, `w` points wide outside.
fn card(ui: &mut egui::Ui, p: &Palette, w: f32, title: &str, value: &str, sub: &str) {
    egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(egui::Margin::symmetric(16, 12)).show(ui, |ui| {
        ui.vertical(|ui| {
            // The frame adds its margins and its stroke.
            ui.set_width((w - 34.0).max(60.0));
            ui.set_min_height(74.0);
            ui.label(RichText::new(title.to_uppercase()).size(11.0).family(crate::theme::semibold()).color(p.fg3));
            ui.add(egui::Label::new(RichText::new(value).size(22.0).family(crate::theme::bold()).color(p.fg)).truncate());
            if !sub.is_empty() {
                ui.add(egui::Label::new(RichText::new(sub).size(11.5).color(p.fg2)).truncate());
            }
        });
    });
}

/// The phases of an ILM policy in the order an index goes through them (the JSON has them by name).
fn phase_order(phases: &serde_json::Map<String, Value>) -> Vec<String> {
    let rank = |k: &str| ["hot", "warm", "cold", "frozen", "delete"].iter().position(|x| *x == k).unwrap_or(9);
    let mut v: Vec<String> = phases.keys().cloned().collect();
    v.sort_by_key(|k| rank(k));
    v
}

/// The actions of a row of Manage: (label, can, why not, destructive). Buttons, or one menu in a
/// narrow window, where the buttons were past the right edge. The one clicked.
fn row_actions(ui: &mut egui::Ui, p: &Palette, narrow: bool, acts: &[(&str, bool, &str, bool)]) -> Option<usize> {
    let mut hit = None;
    let red = health_color(p, "red");
    let one = |ui: &mut egui::Ui, (label, can, why, danger): (&str, bool, &str, bool)| {
        let text = RichText::new(label);
        ui.add_enabled(can, egui::Button::new(if danger { text.color(red) } else { text })).on_disabled_hover_text(why).clicked()
    };
    if narrow {
        ui.horizontal(|ui| {
            ui.set_min_width(ui.available_width().max(0.0));
            let b = kit::icon_btn(ui, p, "chevron-down", crate::i18n::t("Thao tác"));
            egui::Popup::menu(&b).show(|ui| {
                for (i, a) in acts.iter().enumerate() {
                    if one(ui, *a) {
                        hit = Some(i);
                        ui.close();
                    }
                }
            });
        });
    } else {
        ui.horizontal(|ui| {
            // The rows reach the edge of the page.
            ui.set_min_width(ui.available_width().max(0.0));
            for (i, a) in acts.iter().enumerate() {
                if one(ui, *a) {
                    hit = Some(i);
                }
            }
        });
    }
    hit
}

// ---------- cluster overview ----------

/// What a cluster health status means, in one line.
fn health_text(status: &str) -> &'static str {
    match status {
        "green" => crate::i18n::t("Mọi shard chính và replica đều đã được gán."),
        "yellow" => crate::i18n::t("Mọi shard chính đã được gán, còn replica chưa gán: dữ liệu đủ nhưng chưa có bản dự phòng."),
        "red" => crate::i18n::t("Có shard chính chưa gán: một phần dữ liệu không đọc / ghi được."),
        _ => crate::i18n::t("Đang tải trạng thái cluster…"),
    }
}

/// The roles of a `_cat/nodes` `node.role` string (`dimr`, `-` for coordinating only).
fn role_names(s: &str) -> Vec<&'static str> {
    if s.trim() == "-" {
        return vec!["coordinating"];
    }
    s.chars()
        .filter_map(|c| match c {
            'm' => Some("master"),
            'd' => Some("data"),
            'h' => Some("data_hot"),
            'w' => Some("data_warm"),
            'c' => Some("data_cold"),
            'f' => Some("data_frozen"),
            's' => Some("data_content"),
            'i' => Some("ingest"),
            'l' => Some("ml"),
            'r' => Some("remote_cluster_client"),
            't' => Some("transform"),
            'v' => Some("voting_only"),
            _ => None,
        })
        .collect()
}

/// A shard that is not started (unassigned, initializing, relocating), from `_cat/shards`.
#[derive(Debug, Clone, PartialEq)]
struct ShardRow {
    index: String,
    shard: u64,
    primary: bool,
    state: String,
    /// `unassigned.reason` (INDEX_CREATED, NODE_LEFT…).
    reason: String,
    node: String,
}

/// The shards of a `_cat/shards` answer that are not STARTED: unassigned first, primaries first.
fn problem_shards(rows: &Value) -> Vec<ShardRow> {
    let s = |r: &Value, k: &str| r[k].as_str().unwrap_or("").to_string();
    let mut out: Vec<ShardRow> = rows
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["state"].as_str().is_some_and(|st| st != "STARTED"))
        .map(|r| ShardRow { index: s(r, "index"), shard: num(&r["shard"]), primary: r["prirep"].as_str() == Some("p"), state: s(r, "state"), reason: s(r, "unassigned.reason"), node: s(r, "node") })
        .collect();
    out.sort_by(|a, b| (a.state != "UNASSIGNED", !a.primary, &a.index, a.shard).cmp(&(b.state != "UNASSIGNED", !b.primary, &b.index, b.shard)));
    out
}

/// A readable form of an `unassigned.reason` code.
fn unassigned_reason(code: &str) -> &'static str {
    match code {
        "INDEX_CREATED" => crate::i18n::t("Index vừa được tạo"),
        "CLUSTER_RECOVERED" => crate::i18n::t("Cluster vừa khôi phục"),
        "INDEX_REOPENED" => crate::i18n::t("Index vừa mở lại"),
        "DANGLING_INDEX_IMPORTED" => crate::i18n::t("Nhập index mồ côi"),
        "NEW_INDEX_RESTORED" => crate::i18n::t("Khôi phục index mới từ snapshot"),
        "EXISTING_INDEX_RESTORED" => crate::i18n::t("Khôi phục index đã có từ snapshot"),
        "REPLICA_ADDED" => crate::i18n::t("Vừa thêm replica"),
        "ALLOCATION_FAILED" => crate::i18n::t("Gán shard thất bại"),
        "NODE_LEFT" => crate::i18n::t("Node chứa shard đã rời cluster"),
        "NODE_RESTARTING" => crate::i18n::t("Node đang khởi động lại"),
        "REROUTE_CANCELLED" => crate::i18n::t("Lệnh reroute bị huỷ"),
        "REINITIALIZED" => crate::i18n::t("Shard được khởi tạo lại"),
        "REALLOCATED_REPLICA" => crate::i18n::t("Replica được gán lại chỗ tốt hơn"),
        "PRIMARY_FAILED" => crate::i18n::t("Shard chính hỏng"),
        "FORCED_EMPTY_PRIMARY" => crate::i18n::t("Shard chính bị ép thành rỗng"),
        "MANUAL_ALLOCATION" => crate::i18n::t("Gán thủ công"),
        _ => "",
    }
}

/// The body of `_cluster/allocation/explain` for one shard.
fn explain_body(s: &ShardRow) -> Value {
    json!({ "index": s.index, "shard": s.shard, "primary": s.primary })
}

/// The gist of an allocation explanation: the decision, its explanation, the unassigned info
/// and the deciders that said NO, grouped by explanation with the nodes they apply to.
#[derive(Debug, Default, PartialEq)]
struct ExplainSum {
    decision: String,
    explanation: String,
    unassigned: String,
    /// (decider: explanation, nodes)
    deciders: Vec<(String, Vec<String>)>,
}

fn explain_summary(v: &Value) -> ExplainSum {
    let mut out = ExplainSum {
        decision: v["can_allocate"].as_str().or_else(|| v["can_remain_on_current_node"].as_str()).unwrap_or("").to_string(),
        explanation: v["allocate_explanation"].as_str().or_else(|| v["explanation"].as_str()).unwrap_or("").to_string(),
        ..Default::default()
    };
    let ui = &v["unassigned_info"];
    if let Some(r) = ui["reason"].as_str() {
        let mut parts = vec![r.to_string()];
        if let Some(at) = ui["at"].as_str() {
            parts.push(at.replacen('T', " ", 1).chars().take(19).collect());
        }
        if let Some(d) = ui["details"].as_str() {
            parts.push(d.to_string());
        }
        if let Some(st) = ui["last_allocation_status"].as_str() {
            parts.push(format!("last_allocation_status: {st}"));
        }
        out.unassigned = parts.join(" · ");
    }
    for n in v["node_allocation_decisions"].as_array().into_iter().flatten() {
        let node = n["node_name"].as_str().or_else(|| n["node_id"].as_str()).unwrap_or("?").to_string();
        for d in n["deciders"].as_array().into_iter().flatten().filter(|d| d["decision"].as_str() == Some("NO")) {
            let text = format!("{}: {}", d["decider"].as_str().unwrap_or(""), d["explanation"].as_str().unwrap_or(""));
            match out.deciders.iter_mut().find(|(t, _)| *t == text) {
                Some((_, nodes)) => nodes.push(node.clone()),
                None => out.deciders.push((text, vec![node.clone()])),
            }
        }
    }
    out
}

/// A node's name cut to `w` points, with a star on the elected master.
fn node_name(ui: &mut egui::Ui, p: &Palette, n: &Value, w: f32) {
    let master = n["master"].as_str() == Some("*");
    if master {
        ui.label(RichText::new("★").color(health_color(p, "yellow"))).on_hover_text(crate::i18n::t("Master đang được bầu"));
    }
    let name = n["name"].as_str().unwrap_or("");
    let font = egui::FontId::new(13.0, crate::theme::semibold());
    let shown = elide_font(ui, name, w - if master { 22.0 } else { 0.0 }, &font);
    let r = ui.label(RichText::new(shown.as_str()).font(font));
    if shown != name {
        r.on_hover_text(name);
    }
}

/// The roles worth a tag, the most telling first (the rest is in the tooltip).
fn role_tags(names: &[&'static str]) -> Vec<&'static str> {
    ["coordinating", "master", "data", "ingest", "ml", "data_hot", "data_warm", "data_cold", "data_frozen"].into_iter().filter(|r| names.contains(r)).collect()
}

/// A node's roles as small tags, as many as fit `w` (the letters of `node.role` spelled out on hover).
fn node_roles(ui: &mut egui::Ui, p: &Palette, letters: &str, w: f32) {
    let names = role_names(letters);
    let shown = role_tags(&names);
    let font = egui::FontId::proportional(11.0);
    let widths: Vec<f32> = shown.iter().map(|r| ui.painter().layout_no_wrap(r.to_string(), font.clone(), p.fg2).size().x + 12.0).collect();
    let n = tags_fit(&widths, 3.0, 30.0, w);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        for r in shown.iter().take(n) {
            tag(ui, p, r);
        }
        if shown.len() > n {
            tag(ui, p, &format!("+{}", shown.len() - n));
        }
        if shown.is_empty() && !letters.is_empty() {
            tag(ui, p, letters);
        }
    })
    .response
    .on_hover_text(format!("{letters}: {}", names.join(", ")));
}

/// How many tags of these widths fit `w`, keeping room for a "+N" tag (`more`) when some do not.
fn tags_fit(widths: &[f32], gap: f32, more: f32, w: f32) -> usize {
    let sum = |n: usize| widths[..n].iter().sum::<f32>() + gap * n.saturating_sub(1) as f32;
    if sum(widths.len()) <= w {
        return widths.len();
    }
    (0..widths.len()).rev().find(|&n| sum(n) + (if n > 0 { gap } else { 0.0 }) + more <= w).unwrap_or(0)
}

/// A number of a `_cat/nodes` row; None when the node does not give it ("-", null).
fn node_pct(n: &Value, k: &str) -> Option<f32> {
    n[k].as_str().and_then(|x| x.parse::<f32>().ok()).or_else(|| n[k].as_f64().map(|f| f as f32))
}

/// A horizontal bar split in coloured parts (value, colour), drawn `w` wide.
fn stacked_bar(ui: &mut egui::Ui, p: &Palette, parts: &[(u64, Color32)], w: f32) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(w, 10.0), egui::Sense::hover());
    ui.painter().rect_filled(r, 5.0, p.bg3);
    let total: u64 = parts.iter().map(|x| x.0).sum();
    if total == 0 {
        return;
    }
    // A part of one shard among thousands still shows (3 px); the others share what is left, so
    // the last part is never pushed past the end of the bar.
    let parts: Vec<_> = parts.iter().filter(|x| x.0 > 0).collect();
    let spare = (r.width() - 3.0 * parts.len() as f32).max(0.0);
    let mut x = r.left();
    for (n, c) in parts {
        let pw = 3.0 + spare * *n as f32 / total as f32;
        let seg = egui::Rect::from_min_max(egui::pos2(x, r.top()), egui::pos2((x + pw).min(r.right()), r.bottom()));
        ui.painter().rect_filled(seg, 3.0, *c);
        x += pw;
    }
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
    ("GET", "/my-index/_search", "{\n  \"query\": {\n    \"bool\": {\n      \"must\": [ { \"match\": { \"message\": \"error\" } } ],\n      \"filter\": [ { \"range\": { \"@timestamp\": { \"gte\": \"now-1d\" } } } ]\n    }\n  },\n  \"sort\": [ { \"@timestamp\": \"desc\" } ],\n  \"_source\": [\"@timestamp\", \"message\"],\n  \"size\": 20\n}"),
    ("GET", "/my-index/_search", "{\n  \"size\": 0,\n  \"aggs\": {\n    \"by_status\": { \"terms\": { \"field\": \"status\", \"size\": 10 } }\n  }\n}"),
    ("GET", "/my-index/_count", "{\n  \"query\": { \"term\": { \"status\": \"active\" } }\n}"),
    ("GET", "/_cluster/allocation/explain", ""),
    ("POST", "/my-index/_doc", "{\n  \"field\": \"value\"\n}"),
    ("POST", "/_bulk", "{ \"index\": { \"_index\": \"my-index\", \"_id\": \"1\" } }\n{ \"field\": \"value\" }\n{ \"delete\": { \"_index\": \"my-index\", \"_id\": \"2\" } }"),
    ("POST", "/my-index/_update_by_query", "{\n  \"query\": { \"term\": { \"status\": \"old\" } },\n  \"script\": { \"source\": \"ctx._source.status = 'new'\" }\n}"),
    ("POST", "/_aliases", "{\n  \"actions\": [ { \"add\": { \"index\": \"my-index\", \"alias\": \"my-alias\" } } ]\n}"),
];

static NULL: Value = Value::Null;

// ---------- console (Dev Tools) ----------

const METHODS: [&str; 5] = ["GET", "POST", "PUT", "DELETE", "HEAD"];

/// One request of the console text: a `METHOD /path` line, then its optional body.
#[derive(Debug, Clone, PartialEq)]
struct ConsoleReq {
    /// Lines (0-based) of the request line and of its last non-blank line.
    first: usize,
    last: usize,
    method: String,
    path: String,
    body: String,
}

/// Splits console text (Kibana Dev Tools style) into requests: a line that starts with an HTTP
/// method opens one, the lines up to the next one are its body; `#` and `//` lines are comments.
fn console_requests(text: &str) -> Vec<ConsoleReq> {
    fn finish(out: &mut [ConsoleReq], body: &mut Vec<&str>) {
        if let Some(r) = out.last_mut() {
            r.body = body.join("\n").trim().to_string();
        }
        body.clear();
    }
    let mut out: Vec<ConsoleReq> = vec![];
    let mut body: Vec<&str> = vec![];
    for (i, line) in text.lines().enumerate() {
        let t = line.trim();
        let mut parts = t.splitn(2, char::is_whitespace);
        let head = parts.next().unwrap_or("").to_ascii_uppercase();
        let rest = parts.next().unwrap_or("").trim();
        if METHODS.contains(&head.as_str()) && !rest.is_empty() && !rest.starts_with('{') {
            finish(&mut out, &mut body);
            let path = if rest.starts_with('/') { rest.to_string() } else { format!("/{rest}") };
            out.push(ConsoleReq { first: i, last: i, method: head, path, body: String::new() });
        } else if t.starts_with('#') || t.starts_with("//") {
            continue;
        } else if let Some(r) = out.last_mut() {
            body.push(line);
            if !t.is_empty() {
                r.last = i;
            }
        }
    }
    finish(&mut out, &mut body);
    out
}

/// The request the cursor is in: the last one starting at or above its line (else the first).
fn request_at(reqs: &[ConsoleReq], line: usize) -> Option<&ConsoleReq> {
    reqs.iter().rev().find(|r| r.first <= line).or(reqs.first())
}

/// The line (0-based) of a char index.
fn line_of(text: &str, at: usize) -> usize {
    text.chars().take(at).filter(|c| *c == '\n').count()
}

/// The char index where a line starts.
fn line_start(text: &str, line: usize) -> usize {
    if line == 0 {
        return 0;
    }
    let mut n = 0;
    for (i, c) in text.chars().enumerate() {
        if c == '\n' {
            n += 1;
            if n == line {
                return i + 1;
            }
        }
    }
    text.chars().count()
}

/// The console text in colours: methods, comments and the JSON bodies. The job holds the very same
/// text (the editor maps its cursor onto it).
fn console_job(text: &str, p: &Palette, font: &egui::FontId) -> egui::text::LayoutJob {
    use crate::syntax;
    if text.is_empty() {
        return egui::text::LayoutJob::simple(String::new(), font.clone(), p.fg, f32::INFINITY);
    }
    let fmt = |color: Color32| egui::text::TextFormat { font_id: font.clone(), color, ..Default::default() };
    let colors = syntax::Colors::new(p.dark, p.fg);
    let mut job = egui::text::LayoutJob::default();
    let flush = |job: &mut egui::text::LayoutJob, body: &str| {
        if !body.is_empty() {
            for s in syntax::job(body, syntax::Lang::Json, &colors, font).sections {
                job.append(&body[s.byte_range.start.0..s.byte_range.end.0], 0.0, s.format);
            }
        }
    };
    // Byte range of the body lines not yet added.
    let (mut from, mut at) = (0usize, 0usize);
    for line in text.split_inclusive('\n') {
        let t = line.trim_start();
        let word = t.split(char::is_whitespace).next().unwrap_or("");
        let comment = t.starts_with('#') || t.starts_with("//");
        let request = METHODS.contains(&word.to_ascii_uppercase().as_str()) && !t[word.len()..].trim().is_empty() && !t[word.len()..].trim_start().starts_with('{');
        if comment || request {
            flush(&mut job, &text[from..at]);
            from = at + line.len();
            if comment {
                job.append(line, 0.0, fmt(p.fg3));
            } else {
                let cut = line.len() - t.len() + word.len();
                let c = match word.to_ascii_uppercase().as_str() {
                    "DELETE" => health_color(p, "red"),
                    "GET" | "HEAD" => health_color(p, "green"),
                    _ => health_color(p, "yellow"),
                };
                job.append(&line[..cut], 0.0, fmt(c));
                job.append(&line[cut..], 0.0, fmt(p.accent));
            }
        }
        at += line.len();
    }
    flush(&mut job, &text[from..]);
    job
}

/// A request as console text.
fn req_text(method: &str, path: &str, body: &str) -> String {
    if body.trim().is_empty() { format!("{method} {path}") } else { format!("{method} {path}\n{}", body.trim()) }
}

fn console_default() -> String {
    format!(
        "# {}\nGET /_cluster/health\n\nGET /_cat/indices?v&s=index\n\nGET /_search\n{{\n  \"query\": {{ \"match_all\": {{}} }},\n  \"size\": 10\n}}\n",
        crate::i18n::t("Ctrl+Enter chạy request tại con trỏ. Mỗi request: một dòng METHOD /đường-dẫn, rồi body JSON.")
    )
}

fn console_path() -> std::path::PathBuf {
    devsuite_server::default_data_dir().join("native-es-console.json")
}

fn history_path() -> std::path::PathBuf {
    devsuite_server::default_data_dir().join("native-elastic-history.json")
}

/// One request sent from the console: kept per connection, newest last.
#[derive(Debug, Clone, PartialEq)]
struct HistItem {
    method: String,
    path: String,
    body: String,
    /// When it was sent (Unix seconds; 0 for entries from before the time was kept).
    at: i64,
}

/// Whether a JSON text has a key that names a secret (password, api_key, refresh_token…). Read
/// back from each `:`, so that a body that is not valid JSON is looked at too. Bodies are sent as
/// JSON5: a key may be in single quotes or in none.
fn has_secret_key(text: &str) -> bool {
    text.match_indices(':').any(|(i, _)| {
        let head = text[..i].trim_end();
        let key = match head.chars().last() {
            Some(q @ ('"' | '\'')) => head[..head.len() - 1].rsplit(q).next().unwrap_or(""),
            _ => bare_key(head),
        };
        let key: String = key.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
        // The end of the key for "token": `tokenizer` and `max_token_length` are not secrets.
        ["password", "passwd", "passphrase", "secret", "apikey", "accesskey", "privatekey", "credential"].iter().any(|k| key.contains(k)) || key.ends_with("token") || key == "pwd" || key == "authorization"
    })
}

/// The unquoted key a text ends with, empty when that word is not where a key can start (the
/// `password` of `"q": "password: x"` is text).
fn bare_key(head: &str) -> &str {
    let before = head.trim_end_matches(|c: char| c.is_alphanumeric() || matches!(c, '_' | '$'));
    let at = before.trim_end();
    let gap = &before[at.len()..];
    let starts = match at.chars().last() {
        None | Some('{' | ',' | '#') => true,
        // After a comment, or (the comma forgotten) after a value.
        Some('/') => !gap.is_empty() || at.lines().last().is_some_and(|l| l.trim() == "//"),
        Some('"' | '\'' | '}' | ']') => !gap.is_empty(),
        _ => gap.contains('\n'),
    };
    if starts { &head[before.len()..] } else { "" }
}

/// Where the path of a request line ends and something else typed on that line starts (a body put
/// there by mistake): the first space or `{`, else the whole length.
fn path_end(path: &str) -> usize {
    path.find(|c: char| c.is_whitespace() || c == '{').unwrap_or(path.len())
}

/// Whether a console request may carry a secret in its body (or in what follows the path on the
/// request line): that part is never written to disk.
fn secret_request(path: &str, body: &str) -> bool {
    let (head, tail) = path.split_at(path_end(path));
    let p = head.to_ascii_lowercase();
    p.split('?').next().unwrap_or("").split('/').any(|s| s == "_security" || s == "_secret") || has_secret_key(&format!("{tail}\n{body}"))
}

/// The console text as it is saved: without the bodies that may carry a secret (a comment says
/// so), and without the lines outside a request that do.
fn console_redact(text: &str) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let reqs = console_requests(text);
    // Lines above the first request belong to none: a pasted body, its request not typed yet.
    let head = reqs.first().map_or(lines.len(), |r| r.first);
    let mut hide: Vec<bool> = lines.iter().enumerate().map(|(i, l)| (i < head || l.trim().starts_with('#') || l.trim().starts_with("//")) && has_secret_key(l)).collect();
    let mut noted: std::collections::HashSet<usize> = Default::default();
    // Request lines with more than a path on them, cut after it.
    let mut cut: std::collections::HashMap<usize, String> = Default::default();
    for r in &reqs {
        let end = path_end(&r.path);
        if (r.last > r.first || end < r.path.len()) && secret_request(&r.path, &lines[r.first + 1..=r.last].join("\n")) {
            hide[r.first + 1..=r.last].fill(true);
            noted.insert(r.first);
            if end < r.path.len() {
                cut.insert(r.first, format!("{} {}", r.method, &r.path[..end]));
            }
        }
    }
    if noted.is_empty() && !hide.contains(&true) {
        return text.to_string();
    }
    let mut out: Vec<&str> = vec![];
    for (i, l) in lines.iter().enumerate() {
        if !hide[i] {
            out.push(cut.get(&i).map_or(*l, String::as_str));
        }
        if noted.contains(&i) {
            out.push(crate::i18n::t("# Body không được lưu vì có thể chứa mật khẩu hoặc khoá."));
        }
    }
    out.join("\n")
}

/// The history list of one connection's JSON entry (an array of `{method, path, body, at}`).
fn hist_parse(v: &Value) -> Vec<HistItem> {
    let s = |h: &Value, k: &str| h[k].as_str().unwrap_or("").to_string();
    v.as_array()
        .map(|a| a.iter().map(|h| HistItem { method: s(h, "method"), path: s(h, "path"), body: s(h, "body"), at: h["at"].as_i64().unwrap_or(0) }).filter(|h| !h.method.is_empty() && !h.path.is_empty()).collect())
        .unwrap_or_default()
}

fn hist_json(hist: &[HistItem]) -> Value {
    Value::Array(
        hist.iter()
            .map(|h| {
                let (path, body) = if secret_request(&h.path, &h.body) { (&h.path[..path_end(&h.path)], "") } else { (h.path.as_str(), h.body.as_str()) };
                json!({ "method": h.method, "path": path, "body": body, "at": h.at })
            })
            .collect(),
    )
}

/// Most requests kept per connection.
const HIST_MAX: usize = 100;

/// Adds a sent request to the history: the same request moves to the end, the oldest go past `HIST_MAX`.
fn hist_push(hist: &mut Vec<HistItem>, method: &str, path: &str, body: &str, at: i64) {
    hist.retain(|h| !(h.method == method && h.path == path && h.body == body));
    hist.push(HistItem { method: method.into(), path: path.into(), body: body.into(), at });
    let over = hist.len().saturating_sub(HIST_MAX);
    hist.drain(..over);
}

/// "5 phút trước"-style age of a history entry.
fn hist_age(at: i64, now: i64) -> String {
    if at <= 0 {
        return String::new();
    }
    let d = (now - at).max(0);
    if d < 60 {
        crate::i18n::t("vừa xong").to_string()
    } else if d < 3600 {
        crate::i18n::tf(format!("{} phút trước", d / 60))
    } else if d < 86_400 {
        crate::i18n::tf(format!("{} giờ trước", d / 3600))
    } else {
        crate::i18n::tf(format!("{} ngày trước", d / 86_400))
    }
}

/// One connection's entry of a per-connection file's text; null when there is none (or the file
/// is damaged: it is kept aside before the next write).
fn conn_entry(text: Option<&str>, conn: &str) -> Value {
    text.and_then(|s| serde_json::from_str::<Value>(s).ok()).and_then(|v| v.get(conn).cloned()).unwrap_or(Value::Null)
}

/// Reads one connection's entry. A file that is there but cannot be read now (locked by a virus
/// scan or a sync) is an error, not "nothing saved": saving over it would lose what it holds.
fn conn_read(path: std::path::PathBuf, conn: &str) -> Result<Value, String> {
    let text = conn_existing(std::fs::read_to_string(&path), &path)?;
    Ok(conn_entry(text.as_deref(), conn))
}

/// The console's saved state: its text, its history, and whether that history still has to move
/// from the console file (older versions kept it there) to its own.
#[derive(Debug, PartialEq)]
struct ConsoleSaved {
    text: Result<Option<String>, String>,
    hist: Result<Vec<HistItem>, String>,
    migrated: bool,
}

fn console_load(conn: &str) -> ConsoleSaved {
    console_saved(conn_read(console_path(), conn), conn_read(history_path(), conn))
}

/// `console_load` from the entries of the console file and of the history file.
fn console_saved(console: Result<Value, String>, history: Result<Value, String>) -> ConsoleSaved {
    let old = console.as_ref().map(|c| hist_parse(&c["history"])).unwrap_or_default();
    let text = match (&console, &history) {
        (Err(e), _) => Err(e.clone()),
        // Saving the text would drop the old history beside it before it could move.
        (Ok(_), Err(e)) if !old.is_empty() => Err(e.clone()),
        (Ok(c), _) => Ok(c["text"].as_str().map(str::to_string)),
    };
    let (hist, migrated) = match (history, console) {
        (Err(e), _) => (Err(e), false),
        (Ok(Value::Null), Err(e)) => (Err(e), false),
        (Ok(Value::Null), Ok(_)) => {
            let migrated = !old.is_empty();
            (Ok(old), migrated)
        }
        (Ok(h), _) => (Ok(hist_parse(&h)), false),
    };
    ConsoleSaved { text, hist, migrated }
}

/// The console text once the saved one could be read after all: the saved one while nothing was
/// typed, else both. The saved one goes last, so the cursor stays where it is.
fn console_merge(now: &str, saved: &str, default: &str) -> String {
    let (n, s) = (now.trim(), saved.trim());
    if n.is_empty() || n == default.trim() || s.contains(n) {
        saved.to_string()
    } else if n.contains(s) {
        now.to_string()
    } else {
        format!("{}\n\n{saved}", now.trim_end())
    }
}

/// Why each saved part of the view could not be read when it opened. Such a part is not written
/// until a read worked and its content was merged in (see `retry_load`).
#[derive(Default)]
struct Unread {
    text: Option<String>,
    hist: Option<String>,
    saved: Option<String>,
    prefs: Option<String>,
}

impl Unread {
    fn first(&self) -> Option<&String> {
        self.text.as_ref().or(self.hist.as_ref()).or(self.saved.as_ref()).or(self.prefs.as_ref())
    }
}

/// A per-connection JSON file with one connection's entry replaced. `existing` is the file's
/// text (None: no file); the bool is false when that text did not parse as an object, so the
/// caller keeps a copy of it before writing (the other connections' entries are in there).
fn conn_merge(existing: Option<&str>, conn: &str, entry: Value) -> (String, bool) {
    let parsed: Option<Value> = existing.filter(|s| !s.trim().is_empty()).map(|s| serde_json::from_str::<Value>(s).ok().filter(Value::is_object).unwrap_or(Value::Null));
    let ok = !matches!(parsed, Some(Value::Null));
    let mut v = parsed.filter(Value::is_object).unwrap_or_else(|| json!({}));
    v[conn] = entry;
    (serde_json::to_string(&v).unwrap_or_default(), ok)
}

/// Writes one connection's entry of a per-connection file (never in screenshot runs). A failed
/// write leaves the file as it was; the next save tries again.
fn conn_save(path: std::path::PathBuf, conn: &str, entry: Value) {
    let _ = conn_write(path, conn, entry);
}

/// The text of a per-connection file from its read result: None when there is no file yet. Any
/// other read error (locked, not UTF-8, no access) is an error, so the caller does not rewrite
/// the file with only its own entry and lose the other connections' data.
fn conn_existing(read: std::io::Result<String>, path: &std::path::Path) -> Result<Option<String>, String> {
    match read {
        Ok(s) => Ok(Some(s)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn console_save(conn: &str, text: &str) {
    conn_save(console_path(), conn, json!({ "text": console_redact(text) }));
}

fn history_save(conn: &str, hist: &[HistItem]) {
    conn_save(history_path(), conn, hist_json(hist));
}

/// A history just read, without the passwords files of older versions may hold; written again when
/// that changed it or when it still has to move to its own file.
fn hist_adopt(conn: &str, hist: Vec<HistItem>, migrated: bool) -> Vec<HistItem> {
    let clean = hist_parse(&hist_json(&hist));
    if migrated || clean != hist {
        history_save(conn, &clean);
    }
    clean
}

// ---------- console snippets ----------

/// Body pieces the console inserts at the cursor (`FIELD` / `VALUE` are selected to be typed over).
const SNIPPETS: &[(&str, &str)] = &[
    ("query: match_all", "\"query\": { \"match_all\": {} }"),
    ("query: bool", "\"query\": {\n  \"bool\": {\n    \"must\": [],\n    \"filter\": [],\n    \"should\": [],\n    \"must_not\": []\n  }\n}"),
    ("match", "{ \"match\": { \"FIELD\": \"VALUE\" } }"),
    ("match_phrase", "{ \"match_phrase\": { \"FIELD\": \"VALUE\" } }"),
    ("multi_match", "{ \"multi_match\": { \"query\": \"VALUE\", \"fields\": [\"FIELD\"] } }"),
    ("term", "{ \"term\": { \"FIELD\": \"VALUE\" } }"),
    ("terms", "{ \"terms\": { \"FIELD\": [\"VALUE\"] } }"),
    ("range", "{ \"range\": { \"FIELD\": { \"gte\": \"now-1d\", \"lte\": \"now\" } } }"),
    ("exists", "{ \"exists\": { \"field\": \"FIELD\" } }"),
    ("aggs: terms", "\"aggs\": {\n  \"by_FIELD\": {\n    \"terms\": { \"field\": \"FIELD\", \"size\": 10 }\n  }\n}"),
    ("aggs: date_histogram", "\"aggs\": {\n  \"over_time\": {\n    \"date_histogram\": { \"field\": \"FIELD\", \"calendar_interval\": \"1d\" }\n  }\n}"),
    ("aggs: stats", "\"aggs\": {\n  \"FIELD_stats\": { \"stats\": { \"field\": \"FIELD\" } }\n}"),
    ("sort", "\"sort\": [\n  { \"FIELD\": { \"order\": \"desc\" } }\n]"),
    ("_source", "\"_source\": [\"FIELD\"]"),
    ("size / from", "\"size\": 20,\n\"from\": 0"),
    ("highlight", "\"highlight\": {\n  \"fields\": { \"FIELD\": {} }\n}"),
];

/// Inserts a snippet at the cursor (char index `at`), its lines indented like the cursor's
/// line. Gives the new text and the selection: the first `FIELD` / `VALUE`, else the end.
fn insert_snippet(text: &str, at: usize, snip: &str) -> (String, (usize, usize)) {
    let chars: Vec<char> = text.chars().collect();
    let at = at.min(chars.len());
    let ls = chars[..at].iter().rposition(|c| *c == '\n').map_or(0, |i| i + 1);
    let indent: String = chars[ls..at].iter().take_while(|c| **c == ' ' || **c == '\t').collect();
    let ins = snip.replace('\n', &format!("\n{indent}"));
    let out: String = chars[..at].iter().copied().chain(ins.chars()).chain(chars[at..].iter().copied()).collect();
    let n = ins.chars().count();
    let sel = ["FIELD", "VALUE"]
        .iter()
        .filter_map(|w| ins.find(w).map(|b| (ins[..b].chars().count(), w.len())))
        .min()
        .map_or((at + n, at + n), |(c, l)| (at + c, at + c + l));
    (out, sel)
}

/// Selects a char range in an editor and gives it the focus.
fn set_selection(ctx: &egui::Context, id: egui::Id, a: usize, b: usize) {
    if let Some(mut st) = egui::TextEdit::load_state(ctx, id) {
        st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(a), egui::text::CCursor::new(b))));
        st.store(ctx, id);
    }
    ctx.memory_mut(|m| m.request_focus(id));
}

/// How long the index in a console path must stay unchanged before its mapping loads.
const MAPPING_IDLE: std::time::Duration = std::time::Duration::from_millis(400);

/// Whether the console loads the mapping of `index` now: only a name of the loaded index list
/// (exactly, never a prefix being typed), once per connection, after `idle` of no change.
fn mapping_fetch_due(index: &str, names: &[String], tried: &std::collections::HashSet<String>, idle: std::time::Duration) -> bool {
    !index.is_empty() && idle >= MAPPING_IDLE && !tried.contains(index) && names.iter().any(|n| n == index)
}

/// Console requests that destroy or rewrite data: they run only after a confirmation.
fn console_danger(r: &ConsoleReq) -> bool {
    let p = r.path.to_ascii_lowercase();
    let segs: Vec<&str> = p.split('?').next().unwrap_or("").split('/').filter(|s| !s.is_empty()).collect();
    // A bulk request with a delete action deletes documents too.
    let bulk_delete = p.contains("_bulk") && r.body.lines().any(|l| serde_json::from_str::<Value>(l.trim()).ok().is_some_and(|v| v.get("delete").is_some()));
    // An alias request with a remove_index action deletes an index.
    let remove_index = segs.contains(&"_aliases")
        && match serde_json::from_str::<Value>(r.body.trim()) {
            Ok(v) => v["actions"].as_array().is_some_and(|a| a.iter().any(|x| x.get("remove_index").is_some())),
            Err(_) => r.body.contains("remove_index"),
        };
    // Index settings rewritten, a snapshot restored over indices.
    let settings = r.method == "PUT" && segs.contains(&"_settings");
    let restore = segs.contains(&"_snapshot") && segs.contains(&"_restore");
    r.method == "DELETE"
        || bulk_delete
        || remove_index
        || settings
        || restore
        || ["_delete_by_query", "_update_by_query", "_close", "_shrink", "_split", "_clone", "_forcemerge", "_reindex"].iter().any(|x| segs.contains(x))
}

/// Whether a console request may change anything: all but GET, HEAD and the POSTs known to read
/// (or only to refresh / flush). On a production connection these ask first.
fn console_write(r: &ConsoleReq) -> bool {
    if matches!(r.method.as_str(), "GET" | "HEAD") {
        return false;
    }
    let path = r.path.split(['?', '#']).next().unwrap_or("");
    // A dot segment is resolved on the way: `/_search/../orders/_doc/1` writes a document.
    if r.method != "POST" || path.contains("..") || path.to_ascii_lowercase().contains("%2e") {
        return true;
    }
    let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    // The endpoint is the first name with "_" (no index is called so, but `_all`): what follows it
    // may be a document's id, `/orders/_doc/_search` writes one.
    let Some(k) = segs.iter().position(|s| s.starts_with('_') && *s != "_all") else { return true };
    let simulate = segs[k..].iter().any(|s| s.starts_with("_simulate"));
    match segs[k] {
        "_cluster" => segs[k + 1..] != ["allocation", "explain"],
        "_validate" => segs[k + 1..] != ["query"],
        "_ingest" | "_index_template" => !simulate,
        api => ![
            "_search", "_msearch", "_count", "_mget", "_analyze", "_explain", "_field_caps", "_termvectors", "_mtermvectors", "_terms_enum", "_rank_eval", "_knn_search", "_search_shards", "_async_search", "_pit", "_sql", "_query", "_eql", "_render", "_graph", "_refresh", "_flush",
        ]
        .contains(&api),
    }
}

/// The top of a dialog that writes on a connection whose writes ask: why it does.
fn prod_note(ui: &mut egui::Ui, p: &Palette, prod: bool) {
    if prod {
        ui.horizontal(|ui| {
            ui.label(RichText::new(" PRODUCTION ").family(crate::theme::bold()).size(12.0).color(Color32::WHITE).background_color(crate::dbx::env_color("prod").unwrap_or(kit::RED)));
            ui.add(egui::Label::new(RichText::new(crate::i18n::t("Request này thay đổi cluster production")).family(crate::theme::semibold())).wrap());
        });
    } else {
        ui.add(egui::Label::new(RichText::new(crate::i18n::t("Không đọc được danh sách môi trường của kết nối, nên mọi lệnh ghi đều cần xác nhận.")).color(kit::warn_text(p))).wrap());
    }
    ui.add_space(8.0);
}

/// Moves an editor's text cursor (char index) and gives it the focus.
fn set_cursor(ctx: &egui::Context, id: egui::Id, at: usize) {
    if let Some(mut st) = egui::TextEdit::load_state(ctx, id) {
        st.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(at))));
        st.store(ctx, id);
    }
    ctx.memory_mut(|m| m.request_focus(id));
}

/// The requests a selection (lines `a`..=`b`) runs, in order: every request it touches, or the
/// request at the cursor when it touches none (a selection inside comments above the first).
fn requests_in(reqs: &[ConsoleReq], a: usize, b: usize) -> Vec<ConsoleReq> {
    let (a, b) = (a.min(b), a.max(b));
    // A request runs up to the line before the next one (its trailing blank lines are its own).
    let hit: Vec<ConsoleReq> = reqs
        .iter()
        .enumerate()
        .filter(|(i, r)| {
            let end = reqs.get(i + 1).map_or(usize::MAX, |n| n.first.saturating_sub(1));
            r.first <= b && end >= a
        })
        .map(|(_, r)| r.clone())
        .collect();
    if hit.is_empty() {
        request_at(reqs, a).cloned().into_iter().collect()
    } else {
        hit
    }
}

/// Enter in the console: a new line with the indent of the current one, one level deeper after
/// `{` or `[`; between a bracket pair the closing one goes on its own line. Replaces the char
/// range `a..b`; gives the new text and the cursor.
fn enter_indent(text: &str, a: usize, b: usize) -> (String, usize) {
    let chars: Vec<char> = text.chars().collect();
    let (a, b) = (a.min(b).min(chars.len()), a.max(b).min(chars.len()));
    let ls = chars[..a].iter().rposition(|c| *c == '\n').map_or(0, |i| i + 1);
    let indent: String = chars[ls..a].iter().take_while(|c| **c == ' ' || **c == '\t').collect();
    let prev = chars[ls..a].iter().rev().find(|c| !c.is_whitespace()).copied();
    let next = chars[b..].iter().take_while(|c| **c != '\n').find(|c| !c.is_whitespace()).copied();
    let open = matches!(prev, Some('{' | '['));
    let (ins, cur) = if open {
        let inner = format!("{indent}  ");
        let closes = matches!((prev, next), (Some('{'), Some('}')) | (Some('['), Some(']')));
        let s = if closes { format!("\n{inner}\n{indent}") } else { format!("\n{inner}") };
        (s, 1 + inner.chars().count())
    } else {
        let s = format!("\n{indent}");
        let n = s.chars().count();
        (s, n)
    };
    // Spaces right after the cursor would push the next text out of line: they go.
    let skip = chars[b..].iter().take_while(|c| **c == ' ' || **c == '\t').count();
    let out: String = chars[..a].iter().chain(ins.chars().collect::<Vec<_>>().iter()).chain(chars[b + skip..].iter()).collect();
    (out, a + cur)
}

// ---------- console editing (Kibana's Ctrl+I, Ctrl+/, Ctrl+↑/↓, copy as cURL) ----------

/// JSON text laid out again without going through a map (serde_json would sort the keys): two
/// space indents when `pretty`, else on one line; empty `{}` / `[]` stay closed. None when the
/// text is not valid JSON.
fn json_layout(s: &str, pretty: bool) -> Option<String> {
    serde_json::from_str::<Value>(s).ok()?;
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut depth = 0usize;
    let (mut in_str, mut esc) = (false, false);
    let nl = |out: &mut String, depth: usize| {
        out.push('\n');
        out.push_str(&"  ".repeat(depth));
    };
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        if in_str {
            out.push(c);
            if esc {
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        match c {
            '"' => {
                in_str = true;
                out.push(c);
            }
            '{' | '[' => {
                let close = if c == '{' { '}' } else { ']' };
                let j = (i..chars.len()).find(|&j| !chars[j].is_whitespace());
                if j.is_some_and(|j| chars[j] == close) {
                    out.push(c);
                    out.push(close);
                    i = j.map_or(i, |j| j + 1);
                    continue;
                }
                out.push(c);
                depth += 1;
                if pretty {
                    nl(&mut out, depth);
                }
            }
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                if pretty {
                    nl(&mut out, depth);
                }
                out.push(c);
            }
            ',' => {
                out.push(',');
                if pretty {
                    nl(&mut out, depth);
                }
            }
            ':' => out.push_str(if pretty { ": " } else { ":" }),
            c if c.is_whitespace() => {}
            c => out.push(c),
        }
    }
    Some(out)
}

/// A request body formatted: one JSON value indented, or NDJSON (`_bulk`, `_msearch`) one
/// compact value per line. None when it is neither.
fn format_body(body: &str) -> Option<String> {
    if let Some(s) = json_layout(body.trim(), true) {
        return Some(s);
    }
    let lines: Vec<&str> = body.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    if lines.len() < 2 {
        return None;
    }
    lines.iter().map(|l| json_layout(l, false)).collect::<Option<Vec<_>>>().map(|v| v.join("\n"))
}

/// The console text with the body of request `r` formatted. None when there is no body, it is
/// not JSON, or comment lines sit inside it (they would be lost).
fn format_request(text: &str, r: &ConsoleReq) -> Option<String> {
    if r.body.is_empty() || r.last <= r.first {
        return None;
    }
    let lines: Vec<&str> = text.split('\n').collect();
    if r.last >= lines.len() {
        return None;
    }
    if lines[r.first + 1..=r.last].join("\n").trim() != r.body {
        return None;
    }
    let body = format_body(&r.body)?;
    let mut out: Vec<String> = lines[..=r.first].iter().map(|l| l.to_string()).collect();
    out.extend(body.lines().map(str::to_string));
    out.extend(lines[r.last + 1..].iter().map(|l| l.to_string()));
    Some(out.join("\n"))
}

/// Comments lines `a..=b` out with `# ` (after their indent), or back in when every non-blank
/// one already is a comment.
fn toggle_comment(text: &str, a: usize, b: usize) -> String {
    let (a, b) = (a.min(b), a.max(b));
    let mut lines: Vec<String> = text.split('\n').map(str::to_string).collect();
    let b = b.min(lines.len().saturating_sub(1));
    let all = lines[a.min(b)..=b].iter().filter(|l| !l.trim().is_empty()).all(|l| {
        let t = l.trim_start();
        t.starts_with('#') || t.starts_with("//")
    });
    for l in lines.iter_mut().take(b + 1).skip(a) {
        if l.trim().is_empty() {
            continue;
        }
        let indent: String = l.chars().take_while(|c| *c == ' ' || *c == '\t').collect();
        let rest = &l[indent.len()..];
        *l = if all {
            let un = rest.strip_prefix("//").or_else(|| rest.strip_prefix('#')).unwrap_or(rest);
            format!("{indent}{}", un.strip_prefix(' ').unwrap_or(un))
        } else {
            format!("{indent}# {rest}")
        };
    }
    lines.join("\n")
}

/// The lines Ctrl+/ acts on for the selection `s..e` (char indexes, `s <= e`): a selection
/// ending at the very start of a line leaves that line out.
fn comment_lines(text: &str, s: usize, e: usize) -> (usize, usize) {
    let la = line_of(text, s);
    let lb = line_of(text, e);
    if e > s && lb > la && line_start(text, lb) == e { (la, lb - 1) } else { (la, lb) }
}

/// The char index of the end of a line (before its `\n`).
fn line_end(text: &str, line: usize) -> usize {
    line_start(text, line) + text.split('\n').nth(line).map_or(0, |l| l.chars().count())
}

/// The line of the request before (or after) the cursor's line, for Ctrl+↑ / Ctrl+↓.
fn request_jump(reqs: &[ConsoleReq], line: usize, down: bool) -> Option<usize> {
    if down {
        reqs.iter().find(|r| r.first > line).map(|r| r.first)
    } else {
        reqs.iter().rev().find(|r| r.first < line).map(|r| r.first)
    }
}

/// Console requests as cURL commands (`$ES_URL` stands for the cluster's address).
fn curl_text(reqs: &[ConsoleReq]) -> String {
    let q = |s: &str| s.replace('\'', "'\\''");
    // Inside the double quotes `\`, `"`, `$` and backticks would be read by the shell.
    let dq = |s: &str| s.chars().fold(String::new(), |mut o, c| {
        if matches!(c, '\\' | '"' | '$' | '`') {
            o.push('\\');
        }
        o.push(c);
        o
    });
    reqs.iter()
        .map(|r| {
            let path = dq(&r.path);
            let head = if r.method == "HEAD" { format!("curl -I \"$ES_URL{path}\"") } else { format!("curl -X {} \"$ES_URL{path}\"", r.method) };
            if r.body.is_empty() {
                return head;
            }
            let nd = r.path.contains("_bulk") || r.path.contains("_msearch");
            if nd {
                // NDJSON needs its final newline.
                format!("{head} -H 'Content-Type: application/x-ndjson' --data-binary '{}\n'", q(&r.body))
            } else {
                format!("{head} -H 'Content-Type: application/json' -d '{}'", q(&r.body))
            }
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// A history entry as a console request (to run it again or copy it as cURL).
fn hist_req(h: &HistItem) -> ConsoleReq {
    ConsoleReq { first: 0, last: 0, method: h.method.clone(), path: h.path.clone(), body: h.body.clone() }
}

/// Endpoints the request line completes to (cluster-wide).
const ENDPOINTS: &[&str] = &[
    "/_search", "/_count", "/_cat/indices?v&s=index", "/_cat/health?v", "/_cat/nodes?v", "/_cat/shards?v", "/_cat/aliases?v", "/_cat/allocation?v", "/_cat/thread_pool?v", "/_cat/templates?v",
    "/_cluster/health", "/_cluster/stats", "/_cluster/settings", "/_cluster/allocation/explain", "/_nodes/stats", "/_aliases", "/_alias", "/_mapping", "/_settings", "/_tasks", "/_snapshot",
    "/_index_template", "/_component_template", "/_ilm/policy", "/_data_stream", "/_reindex", "/_bulk", "/_msearch", "/_sql?format=txt", "/_analyze", "/_security/_authenticate",
    "/_cat/count?v", "/_cat/master?v", "/_cat/pending_tasks?v", "/_cat/recovery?v&active_only=true", "/_cat/segments?v", "/_cat/plugins?v", "/_cat/fielddata?v", "/_cat/nodeattrs?v", "/_cat/repositories?v",
    "/_cluster/pending_tasks", "/_nodes", "/_nodes/hot_threads", "/_mget", "/_field_caps?fields=*", "/_validate/query?explain", "/_cat",
];

/// Endpoints of one index (after `/{index}`).
const INDEX_ENDPOINTS: &[&str] = &[
    "/_search", "/_count", "/_doc/", "/_doc", "/_mapping", "/_settings", "/_alias", "/_stats", "/_refresh", "/_update/", "/_update_by_query", "/_delete_by_query", "/_analyze", "/_open", "/_close", "/_forcemerge", "/_rollover",
    "/_bulk", "/_mget", "/_explain/", "/_validate/query?explain", "/_field_caps?fields=*", "/_source/", "/_termvectors/",
];

/// Whether the text before the cursor is the start of a request line (`GE`, `GET /_c…`): the
/// method / path completion works there, the body's word completion does not.
fn on_request_line(line: &str) -> bool {
    let tok: String = line.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
    if tok.is_empty() {
        return false;
    }
    let up = tok.to_ascii_uppercase();
    match line[tok.len()..].chars().next() {
        None => METHODS.iter().any(|m| m.starts_with(&up)),
        Some(c) if c.is_whitespace() => METHODS.contains(&up.as_str()),
        _ => false,
    }
}

/// Completions of a request line from the text before the cursor: the methods, then the
/// endpoints, the index names and the endpoints of the index in the path. Whole lines.
fn line_completions(line: &str, indices: &[String]) -> Vec<String> {
    if !on_request_line(line) {
        return vec![];
    }
    let Some((m, rest)) = line.split_once(char::is_whitespace) else {
        let up = line.to_ascii_uppercase();
        return METHODS.iter().filter(|x| x.starts_with(&up) && **x != up).map(|x| format!("{x} ")).collect();
    };
    let m = m.to_ascii_uppercase();
    let typed = rest.trim_start();
    let p = if typed.starts_with('/') { typed.to_string() } else { format!("/{typed}") };
    let lp = p.to_lowercase();
    let mut out: Vec<String> = ENDPOINTS.iter().map(|e| e.to_string()).collect();
    let seg = &p[1..];
    if !seg.starts_with('_') {
        match seg.split_once('/') {
            // The index name: the indices (hidden ones once a dot is typed).
            None => out.extend(indices.iter().filter(|n| !n.starts_with('.') || seg.starts_with('.')).map(|n| format!("/{n}"))),
            Some((ix, _)) if !ix.is_empty() => out.extend(INDEX_ENDPOINTS.iter().map(|e| format!("/{ix}{e}"))),
            _ => {}
        }
    }
    let mut out: Vec<String> = out.into_iter().filter(|c| c.to_lowercase().starts_with(&lp) && c.to_lowercase() != lp).collect();
    out.dedup();
    out.truncate(14);
    out.into_iter().map(|c| format!("{m} {c}")).collect()
}

/// The completion list of the console's request lines (method and path).
#[derive(Default)]
struct LineComplete {
    open: bool,
    sel: usize,
    /// Char range replaced: the line start up to the cursor.
    start: usize,
    end: usize,
    items: Vec<String>,
}

impl LineComplete {
    /// Before the editor: arrows move, Tab / Enter insert, Esc closes.
    fn keys(&mut self, ctx: &egui::Context, id: egui::Id, text: &mut String) {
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
            self.insert(ctx, id, text, self.sel);
        }
    }

    fn insert(&mut self, ctx: &egui::Context, id: egui::Id, text: &mut String, k: usize) {
        let Some(w) = self.items.get(k).cloned() else { return };
        let chars: Vec<char> = text.chars().collect();
        let (a, b) = (self.start.min(chars.len()), self.end.min(chars.len()));
        *text = chars[..a].iter().copied().chain(w.chars()).chain(chars[b..].iter().copied()).collect();
        set_cursor(ctx, id, a + w.chars().count());
        self.open = false;
    }

    /// After the editor: the list for the line at the cursor, drawn under it.
    fn after(&mut self, ui: &egui::Ui, p: &Palette, out: &egui::text_edit::TextEditOutput, id: egui::Id, text: &mut String, indices: &[String]) {
        let Some(cur) = out.cursor_range.filter(|_| out.response.has_focus()) else {
            self.open = false;
            return;
        };
        if out.response.changed() {
            let pos = cur.primary.index.0.min(text.chars().count());
            let start = line_start(text, line_of(text, pos));
            let line: String = text.chars().skip(start).take(pos - start).collect();
            self.items = line_completions(&line, indices);
            self.open = !self.items.is_empty();
            self.sel = 0;
            self.start = start;
            self.end = pos;
        }
        if !self.open {
            return;
        }
        let r = out.galley.pos_from_cursor(cur.primary);
        let pos = out.galley_pos + r.left_bottom().to_vec2() + egui::vec2(0.0, 2.0);
        let mut clicked = None;
        egui::Area::new(id.with("line-complete")).order(egui::Order::Foreground).fixed_pos(pos).show(ui.ctx(), |ui| {
            egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(4).shadow(ui.visuals().popup_shadow).show(ui, |ui| {
                ui.set_min_width(260.0);
                for (k, w) in self.items.iter().enumerate() {
                    let (rr, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width().max(260.0), 22.0), egui::Sense::click());
                    if k == self.sel {
                        ui.painter().rect_filled(rr, 4.0, p.sel);
                    } else if resp.hovered() {
                        ui.painter().rect_filled(rr, 4.0, p.bg3);
                    }
                    ui.painter().text(egui::pos2(rr.left() + 8.0, rr.center().y), egui::Align2::LEFT_CENTER, w, egui::FontId::monospace(12.5), p.fg);
                    if resp.clicked() {
                        clicked = Some(k);
                    }
                }
                ui.label(RichText::new(crate::i18n::t("Tab/Enter chèn · Esc đóng")).size(10.5).color(p.fg3));
            });
        });
        if let Some(k) = clicked {
            self.insert(ui.ctx(), id, text, k);
        }
    }
}

/// One request the console ran: its line, the answer (none while it runs) and the time.
struct ConsoleRun {
    label: String,
    res: Option<Result<Value, String>>,
    ms: u128,
    /// The answer as shown (`raw`) and as indented text, made once when it arrives rather
    /// than on every frame (a 10 000-row answer is large).
    shown: Value,
    pretty: String,
}

/// The HTTP status of a successful answer, when the backend gives it: an `http_status` on the
/// result set, or the `{"status": n}` it answers for an empty body (HEAD, some PUTs).
fn ok_status(v: &Value) -> Option<u16> {
    let rs = &v["results"][0];
    if let Some(s) = rs["http_status"].as_u64() {
        return u16::try_from(s).ok();
    }
    let r = raw(v);
    match r.as_object() {
        Some(o) if o.len() == 1 => o.get("status").and_then(Value::as_u64).and_then(|s| u16::try_from(s).ok()),
        _ => None,
    }
}

/// The status pill of a console answer: the code, or "2xx" when the backend does not give it.
fn status_text(r: &Result<Value, String>) -> (String, bool) {
    match r {
        Ok(v) => (ok_status(v).map_or_else(|| "2xx".to_string(), |s| s.to_string()), true),
        Err(e) => (parse_error(e).status.map_or_else(|| crate::i18n::t("Lỗi").to_string(), |s| s.to_string()), false),
    }
}

// ---------- cluster errors ----------

/// A loading text with the seconds waited, once the wait is felt.
fn waiting(text: &str, secs: u64) -> String {
    if secs < 2 { text.to_string() } else { format!("{text}  {secs} s") }
}

/// A cluster error, split from the backend's `HTTP 404 index_not_found_exception: reason`.
#[derive(Debug, PartialEq)]
struct EsError {
    status: Option<u16>,
    kind: String,
    reason: String,
}

fn parse_error(e: &str) -> EsError {
    let e = e.trim();
    if let Some(rest) = e.strip_prefix("HTTP ") {
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if let Ok(status) = digits.parse::<u16>() {
            let rest = &rest[digits.len()..];
            if let Some(reason) = rest.strip_prefix(':') {
                return EsError { status: Some(status), kind: String::new(), reason: reason.trim().to_string() };
            }
            if let Some(rest) = rest.strip_prefix(' ') {
                if let Some((kind, reason)) = rest.split_once(':').filter(|(k, _)| !k.is_empty() && !k.contains(' ')) {
                    return EsError { status: Some(status), kind: kind.to_string(), reason: reason.trim().to_string() };
                }
                return EsError { status: Some(status), kind: String::new(), reason: rest.trim().to_string() };
            }
        }
    }
    EsError { status: None, kind: String::new(), reason: e.to_string() }
}

/// Whether an error says that this version of Elasticsearch does not have the endpoint.
fn not_there(e: &str) -> bool {
    matches!(parse_error(e).status, Some(400 | 404 | 405))
}

/// What to check, for the common errors.
fn error_hint(e: &EsError) -> Option<&'static str> {
    let r = e.reason.to_lowercase();
    let k = e.kind.as_str();
    let hint = if r.contains("failed to parse query") {
        crate::i18n::t("Truy vấn Lucene sai cú pháp: kiểm tra ngoặc, dấu nháy, AND / OR; ký tự đặc biệt cần \\ phía trước.")
    } else if r.contains("fielddata") {
        crate::i18n::t("Trường text không sắp xếp / tổng hợp được: dùng trường .keyword của nó.")
    } else if r.contains("result window is too large") {
        crate::i18n::t("Vượt quá 10 000 kết quả: thu hẹp truy vấn hoặc dùng search_after.")
    } else if k == "index_not_found_exception" {
        crate::i18n::t("Index không tồn tại: kiểm tra tên (có thể dùng mẫu như logs-*).")
    } else if e.status == Some(401) {
        crate::i18n::t("Chưa đăng nhập được: kiểm tra user / mật khẩu hoặc API key của kết nối.")
    } else if e.status == Some(403) || k == "security_exception" {
        crate::i18n::t("Tài khoản không có quyền cho thao tác này.")
    } else if k.contains("parse") || r.starts_with("invalid json") {
        crate::i18n::t("Body sai cú pháp: kiểm tra JSON và tên các query.")
    } else if k == "resource_already_exists_exception" {
        crate::i18n::t("Đã có một index (hoặc tài nguyên) cùng tên.")
    } else if e.status == Some(429) || k == "es_rejected_execution_exception" {
        crate::i18n::t("Cluster đang quá tải: thử lại sau.")
    } else if e.status == Some(404) {
        crate::i18n::t("Không tìm thấy: kiểm tra đường dẫn.")
    } else if e.status.is_none() && ["error sending request", "connection refused", "dns error", "timed out"].iter().any(|x| r.contains(x)) {
        crate::i18n::t("Không kết nối được tới cluster: kiểm tra địa chỉ, cổng và mạng.")
    } else {
        return None;
    };
    Some(hint)
}

/// A cluster error as a card: status code, error type, reason and a hint.
fn error_card(ui: &mut egui::Ui, p: &Palette, msg: &str) {
    let e = parse_error(msg);
    let red = health_color(p, "red");
    egui::Frame::new().fill(red.gamma_multiply(0.08)).stroke(Stroke::new(1.0, red.gamma_multiply(0.45))).corner_radius(8).inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            pill(ui, &e.status.map_or_else(|| crate::i18n::t("Lỗi").to_string(), |s| format!("HTTP {s}")), red);
            if !e.kind.is_empty() {
                ui.label(RichText::new(&e.kind).monospace().color(red));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if kit::icon_btn(ui, p, "copy", crate::i18n::t("Sao chép lỗi")).clicked() {
                    ui.ctx().copy_text(msg.to_string());
                }
            });
        });
        ui.add_space(4.0);
        ui.add(egui::Label::new(RichText::new(&e.reason).color(p.fg)).selectable(true).wrap());
        if let Some(h) = error_hint(&e) {
            ui.add_space(2.0);
            ui.label(RichText::new(h).size(12.0).color(p.fg2));
        }
    });
}

// ---------- mapping ----------

/// A field of an index mapping.
#[derive(Debug, Clone, PartialEq)]
struct MapField {
    depth: usize,
    /// Dotted path (`user.name`; `title.keyword` for a multi-field).
    path: String,
    ty: String,
    /// Notable options: format, analyzer, `index: false`…
    extra: String,
    multi: bool,
}

/// The `properties` of one index of a `_mapping` answer (also the typed form of Elasticsearch 6).
fn mapping_props(idx: &Value) -> &Value {
    let m = &idx["mappings"];
    if m.get("properties").is_some() {
        return &m["properties"];
    }
    m.as_object().and_then(|o| o.values().find(|t| t.get("properties").is_some())).map_or(&NULL, |t| &t["properties"])
}

fn field_extra(f: &Value) -> String {
    let mut parts = vec![];
    for k in ["format", "analyzer", "search_analyzer", "normalizer", "ignore_above", "scaling_factor", "dims", "null_value", "copy_to", "path"] {
        if let Some(v) = f.get(k) {
            parts.push(format!("{k}: {}", v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string())));
        }
    }
    for k in ["index", "doc_values", "enabled", "norms"] {
        if f.get(k) == Some(&Value::Bool(false)) {
            parts.push(format!("{k}: false"));
        }
    }
    if let Some(d) = f.get("dynamic").filter(|d| !d.is_null()) {
        parts.push(format!("dynamic: {}", d.as_str().map(str::to_string).unwrap_or_else(|| d.to_string())));
    }
    parts.join(" · ")
}

/// The fields of a mapping's `properties` as a tree, depth first: each field, its multi-fields,
/// then its sub-fields.
fn mapping_tree(props: &Value) -> Vec<MapField> {
    fn walk(props: &Value, prefix: &str, depth: usize, out: &mut Vec<MapField>) {
        let Some(m) = props.as_object() else { return };
        let mut keys: Vec<&String> = m.keys().collect();
        keys.sort();
        for k in keys {
            let f = &m[k];
            let path = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
            let ty = f["type"].as_str().unwrap_or(if f.get("properties").is_some() { "object" } else { "" }).to_string();
            out.push(MapField { depth, path: path.clone(), ty, extra: field_extra(f), multi: false });
            for (sub, sf) in f["fields"].as_object().into_iter().flatten() {
                out.push(MapField { depth: depth + 1, path: format!("{path}.{sub}"), ty: sf["type"].as_str().unwrap_or("").to_string(), extra: field_extra(sf), multi: true });
            }
            walk(&f["properties"], &path, depth + 1, out);
        }
    }
    let mut out = vec![];
    walk(props, "", 0, &mut out);
    out
}

/// The fields of every index of a `_mapping` answer (the first type seen wins), sorted by path.
fn index_fields(v: &Value) -> Vec<MapField> {
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<MapField> = vec![];
    for (_, idx) in v.as_object().into_iter().flatten() {
        for f in mapping_tree(mapping_props(idx)) {
            if seen.insert(f.path.clone()) {
                out.push(f);
            }
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// The time field Discover sorts and filters on: `@timestamp`, else `timestamp`, else the first date field.
fn pick_time_field(fields: &[MapField]) -> Option<String> {
    let dates: Vec<&MapField> = fields.iter().filter(|f| !f.multi && matches!(f.ty.as_str(), "date" | "date_nanos")).collect();
    ["@timestamp", "timestamp"].iter().find_map(|n| dates.iter().find(|f| f.path == *n)).or(dates.first()).map(|f| f.path.clone())
}

/// The field to sort on and its type: a text field sorts on its keyword multi-field when it has one.
fn sort_field(fields: &[MapField], f: &str) -> (String, String) {
    let ty = fields.iter().find(|x| x.path == f).map(|x| x.ty.clone()).unwrap_or_default();
    if ty == "text" {
        if let Some(k) = fields.iter().find(|x| x.multi && x.ty == "keyword" && x.path.len() > f.len() && x.path.starts_with(f) && x.path[f.len()..].starts_with('.')) {
            return (k.path.clone(), k.ty.clone());
        }
    }
    (f.to_string(), ty)
}

/// A short tag for a field type, as Kibana's field icons.
fn type_tag(ty: &str) -> &'static str {
    match ty {
        "text" | "match_only_text" | "search_as_you_type" | "wildcard" => "t",
        "keyword" | "constant_keyword" => "k",
        "long" | "integer" | "short" | "byte" | "double" | "float" | "half_float" | "scaled_float" | "unsigned_long" => "#",
        "date" | "date_nanos" => "d",
        "boolean" => "b",
        "ip" => "ip",
        "geo_point" | "geo_shape" | "point" | "shape" => "geo",
        "object" | "nested" | "flattened" => "{}",
        "" => "?",
        _ => "·",
    }
}

fn type_color(ty: &str, p: &Palette) -> Color32 {
    match type_tag(ty) {
        "t" => health_color(p, "green"),
        "k" => p.accent,
        "#" => health_color(p, "yellow"),
        "d" => health_color(p, "purple"),
        _ => p.fg2,
    }
}

// ---------- settings ----------

/// A row of an index's settings: a group (`index`, `analysis`…) or a value.
#[derive(Debug, Clone, PartialEq)]
struct SetRow {
    depth: usize,
    /// Dotted path (`index.number_of_shards`).
    path: String,
    /// None for a group.
    value: Option<String>,
}

/// Settings as a tree, groups before their keys, keys sorted; arrays stay one value.
fn settings_tree(v: &Value) -> Vec<SetRow> {
    fn walk(v: &Value, prefix: &str, depth: usize, out: &mut Vec<SetRow>) {
        let Some(m) = v.as_object() else { return };
        let mut keys: Vec<&String> = m.keys().collect();
        keys.sort();
        for k in keys {
            let x = &m[k];
            let path = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
            match x {
                Value::Object(o) if !o.is_empty() => {
                    out.push(SetRow { depth, path: path.clone(), value: None });
                    walk(x, &path, depth + 1, out);
                }
                Value::String(s) => out.push(SetRow { depth, path, value: Some(s.clone()) }),
                other => out.push(SetRow { depth, path, value: Some(other.to_string()) }),
            }
        }
    }
    let mut out = vec![];
    walk(v, "", 0, &mut out);
    out
}

/// The rows of a filtered settings tree: the rows whose path or value matches, with the groups
/// above them so they stay readable.
fn settings_filter(rows: &[SetRow], f: &str) -> Vec<SetRow> {
    let f = f.trim().to_lowercase();
    if f.is_empty() {
        return rows.to_vec();
    }
    let hits: Vec<&SetRow> = rows.iter().filter(|r| r.value.is_some() && (r.path.to_lowercase().contains(&f) || r.value.as_deref().is_some_and(|v| v.to_lowercase().contains(&f)))).collect();
    rows.iter().filter(|r| hits.iter().any(|h| h.path == r.path || (r.value.is_none() && h.path.starts_with(&format!("{}.", r.path))))).cloned().collect()
}

/// The body to edit the dynamic settings people change most, from an index's own settings.
fn dynamic_settings(settings: &Value) -> Value {
    let ix = &settings["index"];
    let mut o = serde_json::Map::new();
    o.insert("number_of_replicas".into(), ix.get("number_of_replicas").cloned().unwrap_or(json!("1")));
    o.insert("refresh_interval".into(), ix.get("refresh_interval").cloned().unwrap_or(json!("1s")));
    if let Some(w) = ix.get("max_result_window") {
        o.insert("max_result_window".into(), w.clone());
    }
    json!({ "index": Value::Object(o) })
}

// ---------- document edit ----------

/// A document body typed in the editor: a JSON object, or the error with its line and column.
fn parse_doc(text: &str) -> Result<Value, String> {
    match serde_json::from_str::<Value>(text) {
        Ok(v) if v.is_object() => Ok(v),
        Ok(_) => Err(crate::i18n::t("Document phải là một object JSON { … }.").to_string()),
        Err(e) => Err(crate::i18n::tf(format!("Dòng {}, cột {}: {e}", e.line(), e.column()))),
    }
}

/// The first number of a document that saving may change, by its path: one typed with more digits
/// than a 64-bit number keeps, or one that already looks rounded by the reading (a whole number
/// past 2^53 kept as a float, 16 digits or more). The answer comes parsed, so this is a doubt, not
/// a proof: saving asks.
fn unsure_number(text: &str, v: &Value) -> Option<String> {
    fn walk(v: &Value, path: &str) -> Option<String> {
        let sub = |k: &str| if path.is_empty() { k.to_string() } else { format!("{path}.{k}") };
        match v {
            Value::Object(o) => o.iter().find_map(|(k, x)| walk(x, &sub(k))),
            Value::Array(a) => a.iter().enumerate().find_map(|(i, x)| walk(x, &sub(&i.to_string()))),
            Value::Number(n) if n.is_f64() => (n.as_f64().is_some_and(|f| f.abs() >= 9_007_199_254_740_992.0) || decimal(&n.to_string()).0.len() >= 16).then(|| path.to_string()),
            _ => None,
        }
    }
    typed_number(text).or_else(|| walk(v, ""))
}

/// A JSON number as its significant digits and power of ten, so that 1.50 and 15e-1 are the same.
fn decimal(n: &str) -> (String, i64) {
    let n = n.trim_start_matches('-');
    let (m, e) = n.split_once(['e', 'E']).unwrap_or((n, "0"));
    let (int, frac) = m.split_once('.').unwrap_or((m, ""));
    let digits = format!("{int}{frac}");
    let digits = digits.trim_start_matches('0');
    let kept = digits.trim_end_matches('0');
    if kept.is_empty() {
        return (String::new(), 0);
    }
    (kept.to_string(), e.parse::<i64>().unwrap_or(0) - frac.len() as i64 + (digits.len() - kept.len()) as i64)
}

/// The first number of a valid JSON text that parsing changes, by the key it is under.
fn typed_number(text: &str) -> Option<String> {
    let b = text.as_bytes();
    let (mut i, mut key, mut last) = (0, String::new(), String::new());
    while i < b.len() {
        let start = i;
        match b[i] {
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                last = text.get(start + 1..i).unwrap_or("").to_string();
            }
            b':' => key = std::mem::take(&mut last),
            b'-' | b'0'..=b'9' => {
                while i < b.len() && matches!(b[i], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9') {
                    i += 1;
                }
                let tok = &text[start..i];
                let same = serde_json::from_str::<serde_json::Number>(tok).is_ok_and(|n| decimal(&n.to_string()) == decimal(tok));
                if !same {
                    return Some(if key.is_empty() { tok.to_string() } else { key });
                }
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// `name` when it is one index of the cluster's list; None for an alias, a pattern, a list of
/// indices or a data stream, behind which one _id may be in several indices.
fn index_named(list: Option<&Value>, name: &str) -> Option<String> {
    let ix = name.trim();
    list.and_then(Value::as_array).into_iter().flatten().any(|i| i["index"].as_str() == Some(ix)).then(|| ix.to_string()).filter(|i| !i.is_empty())
}

/// The request that saves a document: the whole source replaced, only if nobody changed it since
/// it was read (`if_seq_no`), and visible to the next search (`refresh`).
fn doc_put_path(index: &str, id: &str, seq: Option<(u64, u64)>) -> String {
    let mut p = format!("/{index}/_doc/{}?refresh=true", enc(id));
    if let Some((s, t)) = seq {
        p.push_str(&format!("&if_seq_no={s}&if_primary_term={t}"));
    }
    p
}

/// The body of a new index from the create form: shard and replica counts (whole numbers, at
/// least one shard) and the optional mappings (a JSON object). An error rather than a silent
/// default, so an index is never created without the mappings that were typed.
fn create_body(shards: &str, replicas: &str, mappings: &str) -> Result<Value, String> {
    let shards: u32 = shards.trim().parse().ok().filter(|n| *n >= 1).ok_or_else(|| crate::i18n::t("Số shard phải là số nguyên ≥ 1.").to_string())?;
    let replicas: u32 = replicas.trim().parse().map_err(|_| crate::i18n::t("Số replica phải là số nguyên ≥ 0.").to_string())?;
    let mut body = json!({ "settings": { "number_of_shards": shards, "number_of_replicas": replicas } });
    let m = mappings.trim();
    if !m.is_empty() {
        match serde_json::from_str::<Value>(m) {
            Ok(v) if v.is_object() => body["mappings"] = v,
            Ok(_) => return Err(crate::i18n::t("Mappings phải là một object JSON { … }.").to_string()),
            Err(e) => return Err(crate::i18n::tf(format!("Mappings: dòng {}, cột {}: {e}", e.line(), e.column()))),
        }
    }
    Ok(body)
}

/// A confirmation; with `need` not empty, the button works only once `need` is typed (deleting
/// indices or a data stream: their documents cannot be brought back).
fn confirm_modal(text: String, label: &str, method: &str, path: String, need: Option<String>) -> Modal {
    Modal::Confirm { text, label: label.to_string(), method: method.to_string(), path, need: need.unwrap_or_default(), typed: String::new() }
}

/// Whether a typed confirmation matches (nothing to type: always).
fn confirm_ok(need: &str, typed: &str) -> bool {
    need.is_empty() || typed.trim() == need
}

/// What is wrong with an index name (`index`) or an alias name, by Elasticsearch's rules; None
/// when it is valid. A name with `/` or `?` would otherwise send another request than the one
/// meant (`PUT /a/_doc` indexes a document).
fn name_error(name: &str, index: bool) -> Option<&'static str> {
    let t = crate::i18n::t;
    if name.is_empty() {
        Some(if index { t("Nhập tên index") } else { t("Nhập tên alias") })
    } else if name.chars().any(|c| c.is_whitespace() || "\\/*?\"<>|,#:".contains(c)) {
        Some(t("Tên không được chứa dấu cách hay \\ / * ? \" < > | , # :"))
    } else if name.starts_with(['-', '_', '+']) {
        Some(t("Tên không được bắt đầu bằng - _ +"))
    } else if name == "." || name == ".." {
        Some(t("Tên không được là . hoặc .."))
    } else if name.len() > 255 {
        Some(t("Tên dài quá 255 byte."))
    } else if index && name.to_lowercase() != name {
        Some(t("Tên index phải là chữ thường."))
    } else {
        None
    }
}

/// Discover's index target: the names of a list (`logs-*, metrics-*`) without the spaces a URL
/// cannot carry; every index when empty.
fn index_target(s: &str) -> String {
    let parts: Vec<&str> = s.split(',').map(str::trim).filter(|x| !x.is_empty()).collect();
    if parts.is_empty() { "_all".to_string() } else { parts.join(",") }
}

/// The selected indices that still exist in a `_cat/indices` answer (deleted ones drop out, so a
/// bulk action never names an index that is gone).
fn prune_selected(sel: &mut BTreeSet<String>, list: &Value) {
    let Some(a) = list.as_array() else { return };
    let names: std::collections::HashSet<&str> = a.iter().filter_map(|i| i["index"].as_str()).collect();
    sel.retain(|n| names.contains(n.as_str()));
}

/// One request of an index action; a bulk action on many indices is several (`part` k of n, one
/// `group`).
struct OpStep {
    group: u64,
    label: String,
    method: String,
    path: String,
    body: Option<String>,
    show: bool,
    part: (usize, usize),
}

/// The longest path a bulk index action sends at once: Elasticsearch refuses a request line over
/// 4 KB (`http.max_initial_line_length`); this leaves room for the method and the protocol.
const PATH_MAX: usize = 3000;

/// The length of a path on the wire: bytes outside ASCII are percent-encoded (3 each).
fn wire_len(s: &str) -> usize {
    s.bytes().map(|b| if b.is_ascii() { 1 } else { 3 }).sum()
}

/// A path naming indices (`/a,b,c/_refresh?x`) split into paths of at most `max` on the wire,
/// each with a part of the list, in order. A path that fits, or names a single index, stays whole.
fn split_index_path(path: &str, max: usize) -> Vec<String> {
    if wire_len(path) <= max {
        return vec![path.to_string()];
    }
    let rest = path.strip_prefix('/').unwrap_or(path);
    let (list, tail) = rest.split_at(rest.find(['/', '?']).unwrap_or(rest.len()));
    let names: Vec<&str> = list.split(',').filter(|n| !n.is_empty()).collect();
    if names.len() < 2 {
        return vec![path.to_string()];
    }
    let fixed = 1 + wire_len(tail);
    let mut out = vec![];
    let mut cur = String::new();
    for n in names {
        if !cur.is_empty() && fixed + wire_len(&cur) + 1 + wire_len(n) > max {
            out.push(format!("/{cur}{tail}"));
            cur.clear();
        }
        if !cur.is_empty() {
            cur.push(',');
        }
        cur.push_str(n);
    }
    out.push(format!("/{cur}{tail}"));
    out
}

/// The first `n` characters of a text, with `…` when it was longer (a long path in a toast).
fn clip(s: &str, n: usize) -> String {
    if s.chars().count() > n { s.chars().take(n).collect::<String>() + "…" } else { s.to_string() }
}

/// Documents and bytes of some `_cat/indices` rows.
fn index_totals<'a>(rows: impl IntoIterator<Item = &'a Value>) -> (u64, u64) {
    rows.into_iter().fold((0, 0), |(d, b), i| (d.saturating_add(num(&i["docs.count"])), b.saturating_add(num(&i["store.size"]))))
}

/// A count with its thousands apart: `1 234 567`.
fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

// ---------- index list ----------

/// The health filter of the index list.
#[derive(Clone, Copy, PartialEq, Debug)]
enum HealthF {
    All,
    Green,
    Yellow,
    Red,
}

impl HealthF {
    fn name(self) -> &'static str {
        match self {
            HealthF::All => "",
            HealthF::Green => "green",
            HealthF::Yellow => "yellow",
            HealthF::Red => "red",
        }
    }
}

/// The index list shown: hidden indices (`.`) only when asked, the health filter, the text
/// filter on names and aliases, then the sort `(column, descending)`.
fn index_rows(all: &[Value], q: &str, hidden: bool, health: HealthF, aliases: &std::collections::HashMap<String, Vec<String>>, sort: &(String, bool)) -> Vec<Value> {
    let f = q.trim().to_lowercase();
    let mut list: Vec<Value> = all
        .iter()
        .filter(|i| {
            let n = i["index"].as_str().unwrap_or("");
            (hidden || !n.starts_with('.'))
                && (health == HealthF::All || i["health"].as_str() == Some(health.name()))
                && (f.is_empty() || n.to_lowercase().contains(&f) || aliases.get(n).is_some_and(|a| a.iter().any(|x| x.to_lowercase().contains(&f))))
        })
        .cloned()
        .collect();
    let (sk, sd) = sort;
    list.sort_by(|a, b| {
        let o = match sk.as_str() {
            "docs.count" | "store.size" | "pri" | "rep" => num(&a[sk]).cmp(&num(&b[sk])),
            _ => a[sk].as_str().unwrap_or("").cmp(b[sk].as_str().unwrap_or("")),
        }
        .then_with(|| a["index"].as_str().unwrap_or("").cmp(b["index"].as_str().unwrap_or("")));
        if *sd { o.reverse() } else { o }
    });
    list
}

/// What went wrong in an answer that is a success for HTTP: documents that failed, shards that
/// failed, nothing deleted, or a change the cluster has not acknowledged. None when all went well.
fn op_problem(v: &Value) -> Option<String> {
    let why = |f: &Value| [&f["cause"]["reason"], &f["reason"]["reason"], &f["reason"]].iter().find_map(|x| x.as_str()).unwrap_or("").to_string();
    let first = |l: &Value| l.get(0).map(why).unwrap_or_default();
    if let Some(n) = v["failures"].as_array().map(Vec::len).filter(|n| *n > 0) {
        return Some(crate::i18n::tf(format!("{n} document lỗi: {}", first(&v["failures"]))));
    }
    if v["errors"] == true {
        let e = v["items"].as_array().into_iter().flatten().flat_map(|i| i.as_object().into_iter().flatten()).find_map(|(_, x)| x["error"]["reason"].as_str()).unwrap_or("");
        return Some(crate::i18n::tf(format!("có document lỗi: {e}")));
    }
    let sh = &v["_shards"];
    if num(&sh["failed"]) > 0 {
        return Some(crate::i18n::tf(format!("{} / {} shard lỗi: {}", num(&sh["failed"]), num(&sh["total"]), first(&sh["failures"]))));
    }
    if num(&v["version_conflicts"]) > 0 {
        return Some(crate::i18n::t("document vừa bị thay đổi, hãy thử lại").to_string());
    }
    if v.get("deleted").is_some() && num(&v["total"]) == 0 {
        return Some(crate::i18n::t("không có document nào bị xoá").to_string());
    }
    if v["acknowledged"] == false {
        return Some(crate::i18n::t("cluster chưa xác nhận kịp, hãy tải lại sau ít phút").to_string());
    }
    None
}

/// A duration in milliseconds as people read it: 4.2 s, 12m 05s, 1h 02m.
fn dur_text(ms: f64) -> String {
    let s = (ms / 1000.0).max(0.0);
    let n = s.round() as u64;
    if n < 60 {
        format!("{s:.1} s")
    } else if n < 3600 {
        format!("{}m {:02}s", n / 60, n % 60)
    } else {
        format!("{}h {:02}m", n / 3600, n % 3600 / 60)
    }
}

/// The data streams behind these index names (.ds-NAME-2025.12.24-000007, or without the date
/// before Elasticsearch 7.11): their backing indices are hidden, the streams are what is searched.
fn data_streams<'a>(names: impl Iterator<Item = &'a str>) -> Vec<String> {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let mut out: BTreeSet<String> = Default::default();
    for n in names {
        let Some((head, gen)) = n.strip_prefix(".ds-").and_then(|x| x.rsplit_once('-')) else { continue };
        if !digits(gen) {
            continue;
        }
        let name = match head.rsplit_once('-') {
            Some((a, d)) if d.len() == 10 && d.split('.').count() == 3 && d.split('.').all(digits) => a,
            _ => head,
        };
        if !name.is_empty() && !name.starts_with('.') {
            out.insert(name.to_string());
        }
    }
    out.into_iter().collect()
}

/// A date the cluster gives in UTC, as `YYYY-MM-DD HH:MM` in local time like Discover's dates.
fn local_text(s: &str) -> String {
    match chrono::DateTime::parse_from_rfc3339(s) {
        Ok(d) => d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string(),
        Err(_) => created_text(s),
    }
}

/// An ISO date cut to `YYYY-MM-DD HH:MM`, as it is written.
fn created_text(s: &str) -> String {
    s.replacen('T', " ", 1).chars().take(16).collect()
}

// ---------- Discover ----------

/// Discover's time ranges: (label, `gte` date math).
const RANGES: &[(&str, &str)] = &[("Mọi thời gian", ""), ("15 phút qua", "now-15m"), ("1 giờ qua", "now-1h"), ("24 giờ qua", "now-24h"), ("7 ngày qua", "now-7d"), ("30 ngày qua", "now-30d"), ("1 năm qua", "now-1y")];

/// Keys that make the query box a full `_search` body rather than a query object.
const BODY_KEYS: &[&str] = &["query", "aggs", "aggregations", "sort", "size", "from", "_source", "fields", "highlight", "track_total_hits", "search_after", "collapse", "post_filter", "runtime_mappings", "script_fields", "docvalue_fields"];

/// The Discover `_search` body: the query box (Lucene query string, a query object or a full body),
/// a time range from `since` (date math like `now-15m`) on `time`, a sort (field, descending,
/// mapped type) unless the body has one, and the page.
fn search_body(q: &str, time: Option<&str>, since: Option<&str>, sort: Option<(&str, bool, &str)>, from: u64, size: u64) -> Result<Value, String> {
    let q = q.trim();
    let mut body = if q.starts_with('{') {
        let v: Value = serde_json::from_str(q).map_err(|e| format!("{}: {e}", crate::i18n::t("JSON không hợp lệ")))?;
        if v.as_object().is_some_and(|o| o.keys().any(|k| BODY_KEYS.contains(&k.as_str()))) { v } else { json!({ "query": v }) }
    } else if q.is_empty() {
        json!({ "query": { "match_all": {} } })
    } else {
        json!({ "query": { "query_string": { "query": q } } })
    };
    if let (Some(t), Some(s)) = (time, since) {
        let query = body.get("query").cloned().unwrap_or(json!({ "match_all": {} }));
        let mut range = serde_json::Map::new();
        range.insert(t.to_string(), json!({ "gte": s }));
        body["query"] = json!({ "bool": { "must": [query], "filter": [ { "range": Value::Object(range) } ] } });
    }
    if let Some((f, desc, ty)) = sort.filter(|_| body.get("sort").is_none()) {
        let mut spec = json!({ "order": if desc { "desc" } else { "asc" } });
        // Indices without the field sort it as missing instead of failing.
        if !ty.is_empty() && !matches!(ty, "text" | "object" | "nested") {
            spec["unmapped_type"] = json!(ty);
        }
        let mut o = serde_json::Map::new();
        o.insert(f.to_string(), spec);
        body["sort"] = json!([Value::Object(o)]);
    }
    body["from"] = json!(from);
    match body.get("size").and_then(Value::as_u64) {
        // The body's own size, cut on the last page: past the result window the cluster refuses it.
        Some(own) if own > 0 && from > 0 => body["size"] = json!(page_size(from, own)),
        None if body.get("size").is_none() => body["size"] = json!(size),
        _ => {}
    }
    if body.get("track_total_hits").is_none() {
        body["track_total_hits"] = json!(true);
    }
    Ok(body)
}

/// Limits a search body to an exact span [from, to) of a time field, in epoch milliseconds.
fn add_span(body: &mut Value, time: &str, span: (i64, i64)) {
    let query = body.get("query").cloned().unwrap_or(json!({ "match_all": {} }));
    let mut ends = json!({ "gte": span.0, "lt": span.1, "format": "epoch_millis" });
    if span.1 == OPEN {
        ends = without(&ends, "lt");
    }
    let range = obj1(time, ends);
    body["query"] = json!({ "bool": { "must": [query], "filter": [ { "range": range } ] } });
}

/// The page size a full JSON body in the query box asks for itself: the pages step by it, not by
/// the size box (stepping by 50 through pages of 5 skipped 45 documents each time).
fn own_size(q: &str) -> Option<u64> {
    let q = q.trim();
    if !q.starts_with('{') || !q.contains("\"size\"") {
        return None;
    }
    serde_json::from_str::<Value>(q).ok()?.get("size")?.as_u64()
}

/// The span of the bars a..=b (either order): the last bar ends where the next one starts, the
/// very last one is as wide as the one before it. None with fewer than two bars.
fn brush_span(buckets: &[(i64, u64)], a: usize, b: usize) -> Option<(i64, i64)> {
    let (a, b) = (a.min(b), a.max(b));
    let n = buckets.len();
    if n < 2 || b >= n {
        return None;
    }
    let end = if b + 1 < n { buckets[b + 1].0 } else { buckets[b].0 + (buckets[b].0 - buckets[b - 1].0) };
    Some((buckets[a].0, end)).filter(|s| s.1 > s.0)
}

/// The end of a span without an upper bound.
const OPEN: i64 = i64::MAX;

/// The span the histogram is zoomed to: the bars a..=b, within the span `now` it already shows.
/// Nothing says where the very last bar ends (a month is not as long as the one before it), so a
/// span up to it keeps the end it had, or has none.
fn zoom_span(buckets: &[(i64, u64)], a: usize, b: usize, now: Option<(i64, i64)>) -> Option<(i64, i64)> {
    let (from, to) = brush_span(buckets, a, b)?;
    let end = now.map_or(OPEN, |s| s.1);
    let to = if a.max(b) + 1 == buckets.len() { end } else { to.min(end) };
    Some((now.map_or(from, |s| from.max(s.0)), to)).filter(|s| s.1 > s.0)
}

/// A span as text: its ends, or only its start when it is open.
fn span_text((a, b): (i64, i64)) -> String {
    if b == OPEN {
        return format!("≥ {}", hist_time(a, 86_400_000));
    }
    let w = b.saturating_sub(a);
    format!("{} – {}", hist_time(a, w), hist_time(b, w))
}

/// A typed time in the zone `tz` as epoch milliseconds: `2026-12-24 14:00` (seconds optional), or a
/// day, which as an `end` is taken whole. A time the clocks skipped is read an hour later.
fn typed_time<T: chrono::TimeZone>(tz: &T, s: &str, end: bool) -> Option<i64> {
    use chrono::{Datelike, NaiveDate, NaiveDateTime};
    let s = s.trim().replacen('T', " ", 1);
    let at = ["%Y-%m-%d %H:%M:%S", "%Y-%m-%d %H:%M"].iter().find_map(|f| NaiveDateTime::parse_from_str(&s, f).ok()).or_else(|| {
        let d = NaiveDate::parse_from_str(&s, "%Y-%m-%d").ok()?;
        let d = if end { d.succ_opt()? } else { d };
        d.and_hms_opt(0, 0, 0)
    })?;
    // "26-12-24" would be the year 26.
    if !(1000..=9999).contains(&at.year()) {
        return None;
    }
    [0, 1].into_iter().find_map(|h| tz.from_local_datetime(&(at + chrono::Duration::hours(h))).earliest()).map(|d| d.timestamp_millis())
}

/// The span between two typed local times (no end: open), or what is wrong with them.
fn typed_span(from: &str, to: &str) -> Result<(i64, i64), &'static str> {
    if from.trim().is_empty() {
        return Err(crate::i18n::t("Gõ thời điểm bắt đầu"));
    }
    let read = |s: &str, end: bool| typed_time(&chrono::Local, s, end).ok_or(crate::i18n::t("Gõ ngày giờ như 2026-12-24 14:00"));
    let a = read(from, false)?;
    let b = if to.trim().is_empty() { OPEN } else { read(to, true)? };
    if a < b { Ok((a, b)) } else { Err(crate::i18n::t("Thời điểm bắt đầu phải trước thời điểm kết thúc")) }
}

/// An end of a span as `typed_time` reads it.
fn typed_text(ms: i64) -> String {
    if ms == OPEN {
        return String::new();
    }
    let s = chrono::DateTime::from_timestamp_millis(ms).map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S").to_string()).unwrap_or_default();
    s.strip_suffix(":00").map(str::to_string).unwrap_or(s)
}

/// The time of a document in epoch milliseconds, from its time field: an ISO date (in UTC without
/// a zone, as Elasticsearch reads it) or an epoch in milliseconds or seconds.
fn doc_time_ms(v: &Value) -> Option<i64> {
    use chrono::{DateTime, NaiveDate, NaiveDateTime};
    let epoch = |n: f64| Some(if n.abs() < 1.0e11 { n * 1000.0 } else { n }).filter(|n| n.is_finite() && n.abs() < 9.0e15).map(|n| n as i64);
    match v {
        Value::Array(a) => a.first().and_then(doc_time_ms),
        Value::Number(n) => epoch(n.as_f64()?),
        Value::String(s) => {
            let s = s.trim();
            if s.len() >= 9 && s.bytes().all(|b| b.is_ascii_digit()) {
                return epoch(s.parse().ok()?);
            }
            let naive = |f: &str| NaiveDateTime::parse_from_str(s, f).ok();
            DateTime::parse_from_rfc3339(s)
                .or_else(|_| DateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f%z"))
                .map(|d| d.timestamp_millis())
                .ok()
                .or_else(|| naive("%Y-%m-%dT%H:%M:%S%.f").or_else(|| naive("%Y-%m-%d %H:%M:%S%.f")).or_else(|| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()?.and_hms_opt(0, 0, 0)).map(|d| d.and_utc().timestamp_millis()))
        }
        _ => None,
    }
}

/// The documents asked for at once by the export of every hit, and the JSON it reads at most.
const EXPORT_PAGE: u64 = 1_000;
const EXPORT_BYTES: usize = 100 << 20;

/// The body of one page of the export: the search shown without its aggregations.
fn export_body(search: &Value, from: u64) -> Value {
    let mut b = without(&without(search, "aggs"), "aggregations");
    b["from"] = json!(from);
    b["size"] = json!(EXPORT_PAGE);
    b["track_total_hits"] = json!(true);
    b
}

/// How many documents a page starts with that the ones before it already ended with: new documents
/// arriving on top during an export push the last ones of a page into the next.
fn page_overlap(before: &[Value], page: &[Value]) -> usize {
    (1..=before.len().min(page.len())).rev().find(|&k| before[before.len() - k..] == page[..k]).unwrap_or(0)
}

/// An export's text: indented JSON, or CSV with a BOM so that Excel reads UTF-8 correctly.
fn export_text(docs: &[Value], json: bool, time: Option<&str>, cols: &[String]) -> String {
    if json {
        serde_json::to_string_pretty(docs).unwrap_or_default()
    } else {
        format!("\u{feff}{}", page_csv(docs, &export_columns(docs, time, cols)))
    }
}

/// Asks where to save an export of documents from `index` (`part` ends the file's name).
fn export_file(index: &str, part: &str, json: bool) -> Option<std::path::PathBuf> {
    // Every character Windows refuses in a file name (a typed pattern may hold any of them).
    let base = index.trim().replace(['*', ',', '/', '\\', ':', '?', '"', '<', '>', '|'], "_");
    let base = if base.is_empty() { "all".to_string() } else { base };
    let ext = if json { "json" } else { "csv" };
    rfd::FileDialog::new().set_title(crate::i18n::t("Xuất kết quả tìm kiếm")).set_file_name(format!("{base}{part}.{ext}")).add_filter(ext.to_uppercase(), &[ext]).save_file()
}

/// Elasticsearch pages through the first 10 000 hits only (`index.max_result_window`).
const RESULT_WINDOW: u64 = 10_000;

/// The page size actually asked for: `from + size` must stay within the result window, or the
/// cluster refuses the last page (a 30-per-page search would ask for hits 9 990..10 020).
fn page_size(from: u64, size: u64) -> u64 {
    size.min(RESULT_WINDOW.saturating_sub(from)).max(1)
}

/// The last page (0-based) of `total` hits, `size` per page, within the result window.
fn last_page(total: u64, size: u64) -> u64 {
    total.min(RESULT_WINDOW).saturating_sub(1) / size.max(1)
}

/// The backend's "N of M hits · took T ms" as (shown, total, "T ms").
fn hits_parts(msg: &str) -> Option<(u64, u64, String)> {
    let (n, rest) = msg.split_once(" of ")?;
    let total = rest.split_whitespace().next()?.parse().ok()?;
    Some((n.trim().parse().ok()?, total, msg.split_once("took ").map(|x| x.1.to_string()).unwrap_or_default()))
}

/// The most frequent values of a field in the documents of the page: (value, documents with it),
/// most first, and the number of documents that have the field. Arrays count each value once.
fn top_values(docs: &[Value], field: &str, n: usize) -> (Vec<(Value, usize)>, usize) {
    let mut seen: std::collections::HashMap<String, (Value, usize, usize)> = Default::default();
    let mut with = 0usize;
    for d in docs {
        let found = doc_value(d, field);
        let vals: Vec<&Value> = match found.as_deref() {
            None | Some(Value::Null) => continue,
            Some(Value::Array(a)) => a.iter().filter(|v| !v.is_null()).collect(),
            Some(v) => vec![v],
        };
        if vals.is_empty() {
            continue;
        }
        with += 1;
        let mut here = std::collections::HashSet::new();
        for v in vals {
            let k = v.to_string();
            if here.insert(k.clone()) {
                let order = seen.len();
                seen.entry(k).or_insert_with(|| (v.clone(), 0, order)).1 += 1;
            }
        }
    }
    let mut out: Vec<(Value, usize, usize)> = seen.into_values().collect();
    // Ties keep the order of the page.
    out.sort_by(|a, b| b.1.cmp(&a.1).then(a.2.cmp(&b.2)));
    (out.into_iter().take(n).map(|(v, c, _)| (v, c)).collect(), with)
}

/// The total of hits from the backend's "N of M rows" message (0 when it has none).
fn total_hits(msg: &str) -> u64 {
    msg.split(" of ").nth(1).and_then(|x| x.split_whitespace().next()).and_then(|x| x.parse().ok()).unwrap_or(0)
}

/// Whether a Lucene query must be wrapped before "AND …" is added: it has an OR, or terms side by
/// side (`error timeout` means error OR timeout, and "AND" would bind to the last one only).
fn query_needs_parens(q: &str) -> bool {
    if q.to_lowercase().contains(" or ") || q.contains("||") {
        return true;
    }
    // The words; spaces inside quotes and brackets do not split them.
    let (mut words, mut cur) = (vec![], String::new());
    let (mut quote, mut depth, mut esc) = (false, 0i32, false);
    for c in q.chars() {
        if esc {
            esc = false;
        } else {
            match c {
                '\\' => esc = true,
                '"' => quote = !quote,
                '(' | '[' | '{' if !quote => depth += 1,
                ')' | ']' | '}' if !quote => depth -= 1,
                _ => {}
            }
            if c.is_whitespace() && !quote && depth <= 0 {
                if !cur.is_empty() {
                    words.push(std::mem::take(&mut cur));
                }
                continue;
            }
        }
        cur.push(c);
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    let joins = |w: &str| matches!(w, "AND" | "&&");
    let unary = |w: &str| matches!(w, "NOT" | "!");
    // Two words with neither AND between them nor a NOT before the second; "a: b" is one term.
    words.windows(2).any(|w| !joins(&w[0]) && !unary(&w[0]) && !w[0].ends_with(':') && !joins(&w[1]))
}

/// Adds `field:"value"` (or `NOT field:"value"`) to a Lucene query: Kibana's filter for / out.
fn add_filter(q: &str, field: &str, v: &Value, negate: bool) -> String {
    let field: String = field.chars().flat_map(|c| if "+-=&|><!(){}[]^\"~*?:\\/ ".contains(c) { vec!['\\', c] } else { vec![c] }).collect();
    let term = match v {
        Value::Null => format!("{}_exists_:{field}", if negate { "" } else { "NOT " }),
        Value::String(s) => format!("{}{field}:\"{}\"", if negate { "NOT " } else { "" }, s.replace('\\', "\\\\").replace('"', "\\\"")),
        // A bare "-5" would read as "exclude 5".
        Value::Number(n) if n.to_string().starts_with('-') => format!("{}{field}:\"{n}\"", if negate { "NOT " } else { "" }),
        other => format!("{}{field}:{other}", if negate { "NOT " } else { "" }),
    };
    let q = q.trim();
    if q.is_empty() || q == "*" {
        term
    } else if query_needs_parens(q) {
        format!("({q}) AND {term}")
    } else {
        format!("{q} AND {term}")
    }
}

/// The documents of a search answer (rows of `_id` and source fields) as JSON objects.
fn hits_docs(rs: &Value) -> Vec<Value> {
    let cols: Vec<&str> = rs["columns"].as_array().map(|a| a.iter().map(|c| c["name"].as_str().unwrap_or("")).collect()).unwrap_or_default();
    rs["rows"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .map(|r| {
                    let mut m = serde_json::Map::new();
                    for (i, c) in cols.iter().enumerate() {
                        // Rows carry null for the fields a document lacks.
                        if !r[i].is_null() {
                            m.insert(c.to_string(), r[i].clone());
                        }
                    }
                    Value::Object(m)
                })
                .collect()
        })
        .unwrap_or_default()
}

/// A field of a document by dotted path, through objects or literal dotted keys.
fn doc_get<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    if let Some(x) = v.get(path) {
        return Some(x);
    }
    for (i, _) in path.match_indices('.') {
        if let Some(r) = v.get(&path[..i]).and_then(|x| doc_get(x, &path[i + 1..])) {
            return Some(r);
        }
    }
    None
}

/// Like doc_get, also through arrays of objects: `items.sku` of a list of items is the list of
/// their values (the column was empty although the mapping has the field).
fn doc_value<'a>(v: &'a Value, path: &str) -> Option<std::borrow::Cow<'a, Value>> {
    use std::borrow::Cow;
    if let Some(x) = doc_get(v, path) {
        return Some(Cow::Borrowed(x));
    }
    for (i, _) in path.match_indices('.') {
        let rest = &path[i + 1..];
        match v.get(&path[..i]) {
            Some(Value::Array(a)) => {
                let mut out = vec![];
                for x in a.iter().filter_map(|e| doc_value(e, rest)) {
                    match x.into_owned() {
                        Value::Array(inner) => out.extend(inner),
                        one => out.push(one),
                    }
                }
                if !out.is_empty() {
                    return Some(Cow::Owned(Value::Array(out)));
                }
            }
            Some(x) => {
                if let Some(r) = doc_value(x, rest) {
                    return Some(r);
                }
            }
            None => {}
        }
    }
    None
}

/// The time column: a full ISO date in local time, like the histogram above it (it was in UTC
/// without saying so); anything else as fmt_time.
fn time_cell(v: &Value) -> String {
    match v.as_str().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()) {
        Some(d) => d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S%.3f").to_string(),
        None => fmt_time(v),
    }
}

fn val_text(v: &Value) -> String {
    match v {
        Value::Null => "-".into(),
        Value::String(s) => s.replace('\n', " ⏎ "),
        other => other.to_string(),
    }
}

/// A date for the time column: ISO text shortened, epoch milliseconds in local time.
fn fmt_time(v: &Value) -> String {
    match v {
        Value::String(s) => s.replacen('T', " ", 1).trim_end_matches('Z').to_string(),
        // Epoch milliseconds may come as a float (`1.7e12`, scripted fields).
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().filter(|f| f.is_finite() && f.abs() < 9.0e15).map(|f| f as i64)).and_then(chrono::DateTime::from_timestamp_millis).map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S%.3f").to_string()).unwrap_or_else(|| n.to_string()),
        other => val_text(other),
    }
}

/// A document on one line, `key: value  key: value …`, for the Document column.
fn doc_job(d: &Value, skip: Option<&str>, p: &Palette) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let kf = egui::text::TextFormat { font_id: egui::FontId::new(12.0, crate::theme::semibold()), color: p.fg2, ..Default::default() };
    let vf = egui::text::TextFormat { font_id: egui::FontId::monospace(12.0), color: p.fg, ..Default::default() };
    for (k, v) in d.as_object().into_iter().flatten().filter(|(k, _)| Some(k.as_str()) != skip).take(40) {
        job.append(&format!("{k}: "), 0.0, kf.clone());
        let t = val_text(v);
        let t = if t.chars().count() > 160 { t.chars().take(160).collect::<String>() + "…" } else { t };
        job.append(&t, 0.0, vf.clone());
        job.append("    ", 0.0, vf.clone());
    }
    job
}

/// The leaf field paths of some documents (`user.name`; arrays are one value), in first-seen
/// order, `_id` left out.
fn doc_paths(docs: &[Value]) -> Vec<String> {
    fn walk(v: &Value, prefix: &str, seen: &mut std::collections::HashSet<String>, out: &mut Vec<String>) {
        for (k, x) in v.as_object().into_iter().flatten() {
            let path = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
            match x {
                Value::Object(o) if !o.is_empty() => walk(x, &path, seen, out),
                _ => {
                    if seen.insert(path.clone()) {
                        out.push(path);
                    }
                }
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    seen.insert("_id".to_string());
    let mut out = vec![];
    for d in docs {
        walk(d, "", &mut seen, &mut out);
    }
    out
}

/// The top-level keys of some documents, sorted.
fn doc_keys(docs: &[Value]) -> Vec<String> {
    let keys: BTreeSet<&String> = docs.iter().filter_map(Value::as_object).flat_map(|o| o.keys()).collect();
    keys.into_iter().cloned().collect()
}

/// The columns of an export: `_id`, then the chosen ones (the time field first), or every field.
fn export_columns(docs: &[Value], time: Option<&str>, cols: &[String]) -> Vec<String> {
    let mut out = vec!["_id".to_string()];
    let rest: Vec<String> = if cols.is_empty() { doc_paths(docs) } else { time.map(str::to_string).into_iter().chain(cols.iter().cloned()).collect() };
    for c in rest {
        if !out.contains(&c) {
            out.push(c);
        }
    }
    out
}

/// A CSV cell: text as is, null and missing empty, the rest as JSON; quoted when needed.
fn csv_cell(v: Option<&Value>) -> String {
    let s = match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(x) => x.to_string(),
    };
    if s.contains([',', '"', '\n', '\r']) || s.starts_with(' ') || s.ends_with(' ') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s
    }
}

/// A page of documents as CSV (RFC 4180, CRLF lines).
fn page_csv(docs: &[Value], cols: &[String]) -> String {
    let mut out = cols.iter().map(|c| csv_cell(Some(&Value::String(c.clone())))).collect::<Vec<_>>().join(",");
    out.push_str("\r\n");
    for d in docs {
        out.push_str(&cols.iter().map(|c| csv_cell(doc_value(d, c).as_deref())).collect::<Vec<_>>().join(","));
        out.push_str("\r\n");
    }
    out
}

// ---------- query builder ----------

/// The operator of a query builder row.
#[derive(Clone, Copy, PartialEq, Debug)]
enum QbOp {
    Is,
    IsNot,
    Match,
    OneOf,
    Exists,
    Missing,
    Gt,
    Gte,
    Lt,
    Lte,
    Between,
    Prefix,
    Wildcard,
}

const QB_OPS: [QbOp; 13] = [QbOp::Is, QbOp::IsNot, QbOp::Match, QbOp::OneOf, QbOp::Exists, QbOp::Missing, QbOp::Gt, QbOp::Gte, QbOp::Lt, QbOp::Lte, QbOp::Between, QbOp::Prefix, QbOp::Wildcard];

impl QbOp {
    fn label(self) -> &'static str {
        let t = crate::i18n::t;
        match self {
            QbOp::Is => t("là"),
            QbOp::IsNot => t("không là"),
            QbOp::Match => t("chứa (match)"),
            QbOp::OneOf => t("là một trong"),
            QbOp::Exists => t("có giá trị"),
            QbOp::Missing => t("không có giá trị"),
            QbOp::Gt => ">",
            QbOp::Gte => "≥",
            QbOp::Lt => "<",
            QbOp::Lte => "≤",
            QbOp::Between => t("trong khoảng"),
            QbOp::Prefix => t("bắt đầu bằng"),
            QbOp::Wildcard => t("khớp mẫu (* ?)"),
        }
    }

    /// The operator's name in a saved search (stable, not translated).
    fn key(self) -> &'static str {
        match self {
            QbOp::Is => "is",
            QbOp::IsNot => "is_not",
            QbOp::Match => "match",
            QbOp::OneOf => "one_of",
            QbOp::Exists => "exists",
            QbOp::Missing => "missing",
            QbOp::Gt => "gt",
            QbOp::Gte => "gte",
            QbOp::Lt => "lt",
            QbOp::Lte => "lte",
            QbOp::Between => "between",
            QbOp::Prefix => "prefix",
            QbOp::Wildcard => "wildcard",
        }
    }

    fn from_key(s: &str) -> Option<QbOp> {
        QB_OPS.iter().copied().find(|o| o.key() == s)
    }

    /// How many values the operator takes.
    fn arity(self) -> usize {
        match self {
            QbOp::Exists | QbOp::Missing => 0,
            QbOp::Between => 2,
            _ => 1,
        }
    }
}

/// One condition of the query builder: field, operator and value(s).
#[derive(Clone, Debug, PartialEq)]
struct QbRow {
    field: String,
    op: QbOp,
    value: String,
    /// The upper bound of "between".
    value2: String,
}

impl Default for QbRow {
    fn default() -> Self {
        QbRow { field: String::new(), op: QbOp::Is, value: String::new(), value2: String::new() }
    }
}

/// A value typed for a field of type `ty`: a number for numeric fields, true / false for
/// booleans, text for the rest (dates keep their text: `2024-01-01`, `now-1d`).
fn qb_value(s: &str, ty: &str) -> Result<Value, String> {
    let s = s.trim();
    match type_tag(ty) {
        "#" => s
            .parse::<i64>()
            .ok()
            .map(Value::from)
            // The upper half of unsigned_long: as a float it would be rounded to another number.
            .or_else(|| s.parse::<u64>().ok().map(Value::from))
            .or_else(|| s.parse::<f64>().ok().and_then(serde_json::Number::from_f64).map(Value::Number))
            .ok_or_else(|| crate::i18n::tf(format!("\"{s}\" không phải số"))),
        "b" => match s.to_ascii_lowercase().as_str() {
            "true" => Ok(Value::Bool(true)),
            "false" => Ok(Value::Bool(false)),
            _ => Err(crate::i18n::tf(format!("\"{s}\" không phải true / false"))),
        },
        _ => Ok(Value::String(s.to_string())),
    }
}

/// `{ key: value }`.
fn obj1(key: &str, v: Value) -> Value {
    let mut m = serde_json::Map::new();
    m.insert(key.to_string(), v);
    Value::Object(m)
}

/// One builder row as a query clause and whether it is negated (must_not); None for a row
/// without a field. Exact matches on a text field go to its keyword multi-field when it has one.
fn qb_clause(r: &QbRow, fields: &[MapField]) -> Result<Option<(Value, bool)>, String> {
    let f = r.field.trim();
    if f.is_empty() {
        return Ok(None);
    }
    let ty = fields.iter().find(|x| x.path == f).map(|x| x.ty.clone()).unwrap_or_default();
    let (exact, exact_ty) = sort_field(fields, f);
    let text_only = exact_ty == "text";
    let need = |s: &str| -> Result<String, String> {
        let s = s.trim();
        if s.is_empty() { Err(crate::i18n::tf(format!("{f}: thiếu giá trị"))) } else { Ok(s.to_string()) }
    };
    let clause = match r.op {
        QbOp::Is | QbOp::IsNot => {
            let v = qb_value(&need(&r.value)?, &ty)?;
            if text_only { obj1("match_phrase", obj1(f, v)) } else { obj1("term", obj1(&exact, v)) }
        }
        QbOp::Match => obj1("match", obj1(f, Value::String(need(&r.value)?))),
        QbOp::OneOf => {
            let vals = need(&r.value)?.split(',').map(str::trim).filter(|s| !s.is_empty()).map(|s| qb_value(s, &ty)).collect::<Result<Vec<_>, _>>()?;
            if text_only {
                json!({ "bool": { "should": vals.into_iter().map(|v| obj1("match_phrase", obj1(f, v))).collect::<Vec<_>>(), "minimum_should_match": 1 } })
            } else {
                obj1("terms", obj1(&exact, Value::Array(vals)))
            }
        }
        QbOp::Exists | QbOp::Missing => json!({ "exists": { "field": f } }),
        QbOp::Gt | QbOp::Gte | QbOp::Lt | QbOp::Lte => {
            let k = match r.op {
                QbOp::Gt => "gt",
                QbOp::Gte => "gte",
                QbOp::Lt => "lt",
                _ => "lte",
            };
            obj1("range", obj1(f, obj1(k, qb_value(&need(&r.value)?, &ty)?)))
        }
        QbOp::Between => obj1("range", obj1(f, json!({ "gte": qb_value(&need(&r.value)?, &ty)?, "lte": qb_value(&need(&r.value2)?, &ty)? }))),
        QbOp::Prefix => obj1("prefix", obj1(&exact, Value::String(need(&r.value)?))),
        QbOp::Wildcard => obj1("wildcard", obj1(&exact, Value::String(need(&r.value)?))),
    };
    Ok(Some((clause, matches!(r.op, QbOp::IsNot | QbOp::Missing))))
}

/// The query of the builder's rows: every condition (AND: a bool must / must_not) or any of them
/// (OR: a bool should with at least one match). No condition: match_all.
fn qb_query(rows: &[QbRow], any: bool, fields: &[MapField]) -> Result<Value, String> {
    let mut pos = vec![];
    let mut neg = vec![];
    for r in rows {
        if let Some((c, n)) = qb_clause(r, fields)? {
            if n { neg.push(c) } else { pos.push(c) }
        }
    }
    if pos.is_empty() && neg.is_empty() {
        return Ok(json!({ "match_all": {} }));
    }
    if neg.is_empty() && pos.len() == 1 {
        return Ok(pos.remove(0));
    }
    let mut b = serde_json::Map::new();
    if any {
        let should: Vec<Value> = pos.into_iter().chain(neg.into_iter().map(|c| json!({ "bool": { "must_not": [c] } }))).collect();
        b.insert("should".into(), Value::Array(should));
        b.insert("minimum_should_match".into(), json!(1));
    } else {
        if !pos.is_empty() {
            b.insert("must".into(), Value::Array(pos));
        }
        if !neg.is_empty() {
            b.insert("must_not".into(), Value::Array(neg));
        }
    }
    Ok(obj1("bool", Value::Object(b)))
}

// ---------- saved searches ----------

/// The time field a saved search was made with.
#[derive(Clone, Debug, PartialEq)]
enum TimeSel {
    /// Not known (saved by an older version, or an index without dates): the usual choice.
    Auto,
    /// "(không theo thời gian)" was chosen.
    Untimed,
    Field(String),
}

/// The time field of a saved search in the index's fields; the usual choice when it is gone.
fn time_field(fields: &[MapField], want: &TimeSel) -> Option<String> {
    match want {
        TimeSel::Untimed => None,
        TimeSel::Field(f) if fields.iter().any(|x| x.path == *f && !x.multi && matches!(x.ty.as_str(), "date" | "date_nanos")) => Some(f.clone()),
        _ => pick_time_field(fields),
    }
}

/// The time field to save with a search: `now`, chosen among `fields` (nothing to tell when they
/// have no date).
fn time_sel(fields: &[MapField], now: Option<&str>) -> TimeSel {
    match now {
        Some(f) => TimeSel::Field(f.to_string()),
        None if pick_time_field(fields).is_some() => TimeSel::Untimed,
        None => TimeSel::Auto,
    }
}

/// A Discover search kept by name, per connection.
#[derive(Clone, Debug, PartialEq)]
struct SavedSearch {
    name: String,
    index: String,
    query: String,
    /// The time range as date math (`now-1h`; empty: all time).
    since: String,
    cols: Vec<String>,
    /// A span picked on the histogram, instead of `since`.
    span: Option<(i64, i64)>,
    /// The time field both apply to.
    time: TimeSel,
    /// The query builder's rows (only those with a field) and its AND / OR choice.
    qb: Vec<QbRow>,
    qb_any: bool,
}

fn saved_path() -> std::path::PathBuf {
    devsuite_server::default_data_dir().join("native-es-searches.json")
}

/// The builder rows worth keeping with a saved search: those with a field.
fn qb_kept(rows: &[QbRow]) -> Vec<QbRow> {
    rows.iter().filter(|r| !r.field.trim().is_empty()).cloned().collect()
}

fn qb_rows_parse(v: &Value) -> Vec<QbRow> {
    let s = |x: &Value, k: &str| x[k].as_str().unwrap_or("").to_string();
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| Some(QbRow { field: s(x, "field"), op: QbOp::from_key(x["op"].as_str()?)?, value: s(x, "value"), value2: s(x, "value2") }))
        .filter(|r| !r.field.trim().is_empty())
        .collect()
}

fn qb_rows_json(rows: &[QbRow]) -> Value {
    Value::Array(rows.iter().map(|r| json!({ "field": r.field, "op": r.op.key(), "value": r.value, "value2": r.value2 })).collect())
}

fn saved_parse(v: &Value) -> Vec<SavedSearch> {
    let s = |x: &Value, k: &str| x[k].as_str().unwrap_or("").to_string();
    v.as_array()
        .into_iter()
        .flatten()
        .map(|x| SavedSearch {
            name: s(x, "name"),
            index: s(x, "index"),
            query: s(x, "query"),
            since: s(x, "since"),
            // [from, to] in epoch milliseconds; to is null for a span without an end.
            span: x["span"][0].as_i64().map(|a| (a, x["span"][1].as_i64().unwrap_or(OPEN))).filter(|s| s.1 > s.0),
            time: match x.get("time") {
                Some(Value::Null) => TimeSel::Untimed,
                Some(Value::String(f)) if !f.is_empty() => TimeSel::Field(f.clone()),
                _ => TimeSel::Auto,
            },
            cols: x["cols"].as_array().map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default(),
            qb: qb_rows_parse(&x["qb"]),
            qb_any: x["qb_any"].as_bool().unwrap_or(false),
        })
        .filter(|x| !x.name.trim().is_empty())
        .collect()
}

fn saved_json(list: &[SavedSearch]) -> Value {
    Value::Array(
        list.iter()
            .map(|x| {
                let mut v = json!({ "name": x.name, "index": x.index, "query": x.query, "since": x.since, "cols": x.cols });
                if let Some((a, b)) = x.span {
                    v["span"] = json!([a, Some(b).filter(|b| *b != OPEN)]);
                }
                match &x.time {
                    TimeSel::Auto => {}
                    TimeSel::Untimed => v["time"] = Value::Null,
                    TimeSel::Field(f) => v["time"] = json!(f),
                }
                if !x.qb.is_empty() {
                    v["qb"] = qb_rows_json(&x.qb);
                    v["qb_any"] = json!(x.qb_any);
                }
                v
            })
            .collect(),
    )
}

/// Saves a search: one with the same name (case and spaces aside) is replaced in place.
fn saved_upsert(list: &mut Vec<SavedSearch>, mut s: SavedSearch) {
    s.name = s.name.trim().to_string();
    let key = s.name.to_lowercase();
    match list.iter_mut().find(|x| x.name.trim().to_lowercase() == key) {
        Some(x) => *x = s,
        None => list.push(s),
    }
}

/// The index of a `RANGES` entry from its date math (all time when unknown).
fn range_index(since: &str) -> usize {
    RANGES.iter().position(|r| r.1 == since).unwrap_or(0)
}

fn saved_load(conn: &str) -> Result<Vec<SavedSearch>, String> {
    conn_read(saved_path(), conn).map(|v| saved_parse(&v))
}

/// Replaces one connection's entry of a per-connection file, atomically (never in screenshot runs).
fn conn_write(path: std::path::PathBuf, conn: &str, entry: Value) -> Result<(), String> {
    if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() {
        return Ok(());
    }
    conn_write_to(&path, conn, entry)
}

/// `conn_write` without the screenshot check. Writes are one at a time (the read-merge-write
/// would otherwise drop a concurrent writer's entry). Nothing is written when the file cannot be
/// read, or when a damaged file cannot be kept aside first.
fn conn_write_to(path: &std::path::Path, conn: &str, entry: Value) -> Result<(), String> {
    static WRITING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    let existing = conn_existing(std::fs::read_to_string(path), path)?;
    let (out, ok) = conn_merge(existing.as_deref(), conn, entry);
    if !ok {
        // A damaged file is kept aside, not overwritten.
        std::fs::copy(path, path.with_extension("json.bak")).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    crate::theme::write_atomic(path, &out)
}

/// Writes one connection's saved searches (never in screenshot runs).
fn saved_save(conn: &str, list: &[SavedSearch]) -> Result<(), String> {
    conn_write(saved_path(), conn, saved_json(list))
}

// ---------- view preferences ----------

/// Choices of the view kept per connection: the overview's auto refresh and Discover's histogram.
#[derive(Debug, Clone, PartialEq)]
struct EsPrefs {
    auto_secs: u64,
    hist: bool,
}

impl Default for EsPrefs {
    fn default() -> Self {
        EsPrefs { auto_secs: 0, hist: true }
    }
}

fn prefs_path() -> std::path::PathBuf {
    devsuite_server::default_data_dir().join("native-es-prefs.json")
}

/// One connection's preferences; an interval that is not offered any more is off.
fn prefs_parse(v: &Value) -> EsPrefs {
    let d = EsPrefs::default();
    EsPrefs { auto_secs: v["auto_secs"].as_u64().filter(|s| AUTO_REFRESH.iter().any(|a| a.0 == *s)).unwrap_or(d.auto_secs), hist: v["hist"].as_bool().unwrap_or(d.hist) }
}

fn prefs_json(p: &EsPrefs) -> Value {
    json!({ "auto_secs": p.auto_secs, "hist": p.hist })
}

fn prefs_load(conn: &str) -> Result<EsPrefs, String> {
    conn_read(prefs_path(), conn).map(|v| prefs_parse(&v))
}

/// The preferences once the saved ones could be read after all: what was changed meanwhile stays.
fn prefs_merge(now: &EsPrefs, saved: &EsPrefs) -> EsPrefs {
    let d = EsPrefs::default();
    EsPrefs { auto_secs: if now.auto_secs == d.auto_secs { saved.auto_secs } else { now.auto_secs }, hist: if now.hist == d.hist { saved.hist } else { now.hist } }
}

// ---------- hits over time ----------

/// The histogram's bucket size for a Discover time range (date math `since`):
/// (`fixed_interval` / `calendar_interval`, value); None for all time (automatic buckets).
fn hist_interval(since: &str) -> Option<(&'static str, &'static str)> {
    match since {
        "now-15m" => Some(("fixed_interval", "30s")),
        "now-1h" => Some(("fixed_interval", "1m")),
        "now-24h" => Some(("fixed_interval", "30m")),
        "now-7d" => Some(("fixed_interval", "3h")),
        "now-30d" => Some(("fixed_interval", "12h")),
        "now-1y" => Some(("calendar_interval", "1w")),
        _ => None,
    }
}

/// The histogram request: the query of a Discover search body, no hits, one date histogram on `time`.
fn hist_body(search: &Value, time: &str, since: &str) -> Value {
    let agg = match hist_interval(since) {
        Some((k, iv)) => {
            let mut h = serde_json::Map::new();
            h.insert("field".into(), json!(time));
            h.insert(k.into(), json!(iv));
            h.insert("min_doc_count".into(), json!(0));
            obj1("date_histogram", Value::Object(h))
        }
        None => json!({ "auto_date_histogram": { "field": time, "buckets": 60 } }),
    };
    json!({
        "size": 0,
        "track_total_hits": false,
        "query": search.get("query").cloned().unwrap_or(json!({ "match_all": {} })),
        "aggs": { "over_time": agg }
    })
}

/// The histogram of an answer's aggregations: (bucket start in epoch ms, documents), and the
/// interval Elasticsearch picked (automatic buckets only).
#[derive(Debug, Clone, PartialEq, Default)]
struct Hist {
    buckets: Vec<(i64, u64)>,
    interval: String,
}

fn hist_buckets(aggs: &Value) -> Hist {
    let h = &aggs["over_time"];
    Hist {
        buckets: h["buckets"].as_array().into_iter().flatten().filter_map(|b| Some((b["key"].as_i64().or_else(|| b["key"].as_f64().map(|f| f as i64))?, num(&b["doc_count"])))).collect(),
        interval: h["interval"].as_str().unwrap_or("").to_string(),
    }
}

/// The aggregations of an execute answer: the result set named "aggregations", else (a raw
/// answer) its `aggregations` key.
fn result_aggs(v: &Value) -> Option<Value> {
    v["results"].as_array().and_then(|a| a.iter().find(|rs| rs["columns"][0]["name"] == "aggregations")).map(|rs| rs["rows"][0][0].clone()).or_else(|| raw(v).get("aggregations").cloned())
}

/// A bucket start (epoch ms) in local time, with the date unless the histogram spans a few
/// hours ("08:06 … 07:06" does not say it is a day).
fn hist_time(ms: i64, span_ms: i64) -> String {
    let f = if span_ms < 12 * 3_600_000 { "%H:%M" } else if span_ms < 120 * 86_400_000 { "%m-%d %H:%M" } else { "%Y-%m-%d" };
    chrono::DateTime::from_timestamp_millis(ms).map(|d| d.with_timezone(&chrono::Local).format(f).to_string()).unwrap_or_default()
}

// ---------- index comparison ----------

/// A field of two compared mappings: its type (and notable options) on each side, None when absent.
#[derive(Debug, Clone, PartialEq)]
struct FieldDiff {
    path: String,
    a: Option<String>,
    b: Option<String>,
}

impl FieldDiff {
    fn same(&self) -> bool {
        self.a == self.b
    }
}

fn field_desc(f: &MapField) -> String {
    if f.extra.is_empty() { f.ty.clone() } else { format!("{} ({})", f.ty, f.extra) }
}

/// Every field of two mappings, by path, with its description on each side.
fn mapping_diff(a: &[MapField], b: &[MapField]) -> Vec<FieldDiff> {
    let mut m: std::collections::BTreeMap<String, FieldDiff> = Default::default();
    for f in a {
        m.entry(f.path.clone()).or_insert_with(|| FieldDiff { path: f.path.clone(), a: None, b: None }).a = Some(field_desc(f));
    }
    for f in b {
        m.entry(f.path.clone()).or_insert_with(|| FieldDiff { path: f.path.clone(), a: None, b: None }).b = Some(field_desc(f));
    }
    m.into_values().collect()
}

/// The two mappings of a `GET /a,b/_mapping` answer as one diff.
fn compare_mappings(v: &Value, a: &str, b: &str) -> Vec<FieldDiff> {
    mapping_diff(&mapping_tree(mapping_props(&v[a])), &mapping_tree(mapping_props(&v[b])))
}

/// (only in A, only in B, different) counts of a diff.
fn diff_counts(rows: &[FieldDiff]) -> (usize, usize, usize) {
    rows.iter().fold((0, 0, 0), |(x, y, z), r| match (&r.a, &r.b) {
        (Some(_), None) => (x + 1, y, z),
        (None, Some(_)) => (x, y + 1, z),
        (Some(p), Some(q)) if p != q => (x, y, z + 1),
        _ => (x, y, z),
    })
}

/// The differences as text, one line each: `- path: type` only in A, `+` only in B, `~` changed.
fn diff_text(a: &str, b: &str, rows: &[FieldDiff]) -> String {
    let mut out = format!("--- {a}\n+++ {b}\n");
    for r in rows.iter().filter(|r| !r.same()) {
        let line = match (&r.a, &r.b) {
            (Some(x), None) => format!("- {}: {x}", r.path),
            (None, Some(y)) => format!("+ {}: {y}", r.path),
            (Some(x), Some(y)) => format!("~ {}: {x} → {y}", r.path),
            _ => continue,
        };
        out.push_str(&line);
        out.push('\n');
    }
    out
}

/// The `_cat/indices` columns compared side by side: (key, label).
const CMP_STATS: &[(&str, &str)] = &[("health", "Sức khoẻ"), ("status", "Trạng thái"), ("docs.count", "Document"), ("docs.deleted", "Đã xoá"), ("store.size", "Dung lượng"), ("pri.store.size", "Dung lượng shard chính"), ("pri", "Shard chính"), ("rep", "Replica"), ("creation.date.string", "Ngày tạo")];

/// A `_cat/indices` value shown in the comparison (sizes readable).
fn cmp_value(row: Option<&Value>, key: &str) -> String {
    let Some(r) = row else { return "-".into() };
    match key {
        "store.size" | "pri.store.size" => size(num(&r[key])),
        "docs.count" | "docs.deleted" => num(&r[key]).to_string(),
        "creation.date.string" => created_text(r[key].as_str().unwrap_or("")),
        _ => r[key].as_str().map(str::to_string).unwrap_or_else(|| val_text(&r[key])),
    }
}

// ---------- auto refresh ----------

/// The `_cat/nodes` columns of the overview and the node list.
const NODES_PATH: &str = "/_cat/nodes?h=name,ip,node.role,master,heap.percent,ram.percent,cpu,load_1m,disk.used_percent,version,uptime&full_id=false";

/// The overview's auto refresh intervals: (seconds, label); 0 is off.
const AUTO_REFRESH: &[(u64, &str)] = &[(0, "Tắt"), (5, "5 giây"), (10, "10 giây"), (30, "30 giây"), (60, "1 phút"), (300, "5 phút")];

/// Whether the overview reloads now: on, nothing loading, and the interval passed.
fn auto_due(elapsed: std::time::Duration, secs: u64, busy: bool) -> bool {
    secs > 0 && !busy && elapsed >= std::time::Duration::from_secs(secs)
}

/// Whether Discover searches again by itself (a live tail): on, the interval passed, nothing
/// loading, and not `paused` (a later page or an open document would move under the reader).
fn tail_due(elapsed: std::time::Duration, secs: u64, busy: bool, paused: bool) -> bool {
    !paused && auto_due(elapsed, secs, busy)
}

// ---------- JSON tree ----------

/// What a right-click in Discover's document tree asks for.
enum TreeAct {
    /// Filter for a field's value (or out, when true).
    Filter(String, Value, bool),
    /// Show or hide a field as a column.
    Column(String),
}

/// How a JSON tree is drawn.
struct TreeOpts<'a> {
    p: &'a Palette,
    /// Objects and arrays start open down to this depth.
    open: usize,
    /// Values offer Discover's filter and column actions.
    discover: bool,
}

fn leaf_text(v: &Value, p: &Palette) -> (String, Color32) {
    match v {
        Value::String(s) if s.chars().count() > 2000 => (format!("\"{}…\"", s.chars().take(2000).collect::<String>()), health_color(p, "green")),
        Value::String(s) => (format!("\"{s}\""), health_color(p, "green")),
        Value::Number(n) => (n.to_string(), p.accent),
        Value::Bool(b) => (b.to_string(), health_color(p, "yellow")),
        Value::Null => ("null".into(), p.fg3),
        Value::Object(_) => ("{}".into(), p.fg3),
        Value::Array(_) => ("[]".into(), p.fg3),
    }
}

/// A JSON value as a folding tree; right-click a value to copy it (in Discover, to filter on it).
/// Array items keep their array's path, so a filter on one is a filter on the field.
#[allow(clippy::too_many_arguments)]
fn json_tree(ui: &mut egui::Ui, o: &TreeOpts, id: egui::Id, key: &str, path: &str, v: &Value, depth: usize, act: &mut Option<TreeAct>) {
    let p = o.p;
    let n = match v {
        Value::Object(m) => m.len(),
        Value::Array(a) => a.len(),
        _ => 0,
    };
    if n == 0 {
        let (text, color) = leaf_text(v, p);
        ui.horizontal_top(|ui| {
            let indent = ui.spacing().indent;
            ui.add_space(indent - ui.spacing().item_spacing.x);
            if !key.is_empty() {
                ui.label(RichText::new(format!("{key}:")).monospace().color(p.fg2));
            }
            // A long value wraps in a column of its own beside its name; it went on under the
            // whole tree. (No room beside a long name: one line, cut.)
            let label = egui::Label::new(RichText::new(text).monospace().color(color)).sense(egui::Sense::click());
            let label = if ui.available_width() < 60.0 { label.truncate() } else { label.wrap() };
            let r = ui.add(label);
            let r = if path.is_empty() { r } else { r.on_hover_text(path) };
            r.context_menu(|ui| {
                if ui.button(crate::i18n::t("Sao chép giá trị")).clicked() {
                    ui.ctx().copy_text(match v {
                        Value::String(s) => s.clone(),
                        x => x.to_string(),
                    });
                    ui.close();
                }
                if !path.is_empty() && ui.button(crate::i18n::t("Sao chép tên trường")).clicked() {
                    ui.ctx().copy_text(path.to_string());
                    ui.close();
                }
                if o.discover && !path.is_empty() {
                    ui.separator();
                    if ui.button(crate::i18n::t("Lọc theo giá trị này")).clicked() {
                        *act = Some(TreeAct::Filter(path.to_string(), v.clone(), false));
                        ui.close();
                    }
                    if ui.button(crate::i18n::t("Loại trừ giá trị này")).clicked() {
                        *act = Some(TreeAct::Filter(path.to_string(), v.clone(), true));
                        ui.close();
                    }
                    if ui.button(crate::i18n::t("Hiện / ẩn cột")).clicked() {
                        *act = Some(TreeAct::Column(path.to_string()));
                        ui.close();
                    }
                }
            });
        });
        return;
    }
    let st = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, depth < o.open);
    let _ = st
        .show_header(ui, |ui| {
            if !key.is_empty() {
                ui.label(RichText::new(format!("{key}:")).monospace().color(p.fg2));
            }
            let brief = if v.is_object() { format!("{{{n}}}") } else { format!("[{n}]") };
            let r = ui.add(egui::Label::new(RichText::new(brief).monospace().size(11.5).color(p.fg3)).sense(egui::Sense::click()));
            r.context_menu(|ui| {
                if kit::btn(ui, p, "copy", crate::i18n::t("Sao chép JSON")).clicked() {
                    ui.ctx().copy_text(serde_json::to_string_pretty(v).unwrap_or_default());
                    ui.close();
                }
                if !path.is_empty() && ui.button(crate::i18n::t("Sao chép tên trường")).clicked() {
                    ui.ctx().copy_text(path.to_string());
                    ui.close();
                }
            });
        })
        .body(|ui| match v {
            Value::Object(m) => {
                for (k, x) in m {
                    let sub = if path.is_empty() { k.clone() } else { format!("{path}.{k}") };
                    json_tree(ui, o, id.with(k), k, &sub, x, depth + 1, act);
                }
            }
            Value::Array(a) => {
                for (i, x) in a.iter().enumerate().take(500) {
                    json_tree(ui, o, id.with(i), &i.to_string(), path, x, depth + 1, act);
                }
                if a.len() > 500 {
                    ui.label(RichText::new(crate::i18n::tf(format!("… và {} mục nữa", a.len() - 500))).color(p.fg3));
                }
            }
            _ => {}
        });
}

/// The members of a JSON object (or the items of an array) as trees, without a root row.
fn json_root(ui: &mut egui::Ui, o: &TreeOpts, id: egui::Id, v: &Value, act: &mut Option<TreeAct>) {
    // Tight rows: a document of twenty fields fits the pane.
    ui.spacing_mut().item_spacing.y = 2.0;
    ui.spacing_mut().interact_size.y = 20.0;
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                json_tree(ui, o, id.with(k), k, k, x, 0, act);
            }
        }
        Value::Array(a) => {
            for (i, x) in a.iter().enumerate().take(500) {
                json_tree(ui, o, id.with(i), &i.to_string(), "", x, 0, act);
            }
            // As inside the tree: the items past the 500 shown are counted, not dropped silently.
            if a.len() > 500 {
                ui.label(RichText::new(crate::i18n::tf(format!("… và {} mục nữa", a.len() - 500))).color(o.p.fg3));
            }
        }
        other => json_tree(ui, o, id, "", "", other, 0, act),
    }
}

/// A JSON answer in colours, filling the room left: it can be selected and copied, not edited.
///
/// With `find`, its matches are marked and the current one is scrolled to.
fn json_view(ui: &mut egui::Ui, p: &Palette, id: &str, text: &str, hl: &mut crate::syntax::Cache, mut find: Option<&mut Find>) {
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let mut go: Option<usize> = None;
    if let Some(f) = find.as_deref_mut().filter(|f| !f.hits.is_empty()) {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (f.cur, p.dark, p.fg.to_array(), font.size.to_bits()).hash(&mut h);
        let key = h.finish();
        if f.job.as_ref().map(|j| j.0) != Some(key) {
            f.job = Some((key, mark_hits(&hl.get(text, crate::syntax::Lang::Json, p.dark, p.fg, &font), &f.hits, f.cur)));
        }
        if std::mem::take(&mut f.go) {
            go = f.hits.get(f.cur).and_then(|r| text.get(..r.0)).map(|t| t.chars().count());
        }
    }
    let marked = find.as_deref().filter(|f| !f.hits.is_empty()).and_then(|f| f.job.as_ref()).map(|j| &j.1);
    let mut lay = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap: f32| {
        let mut job = match marked {
            Some(j) => j.clone(),
            None => hl.get(buf.as_str(), crate::syntax::Lang::Json, p.dark, p.fg, &font),
        };
        job.wrap.max_width = wrap;
        ui.fonts_mut(|f| f.layout_job(job))
    };
    let mut text = text;
    egui::ScrollArea::both().id_salt(id).auto_shrink(false).show(ui, |ui| {
        let out = egui::TextEdit::multiline(&mut text).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY).code_editor().layouter(&mut lay).show(ui);
        if let Some(at) = go {
            let r = out.galley.pos_from_cursor(egui::text::CCursor::new(at)).translate(out.galley_pos.to_vec2());
            ui.scroll_to_rect(r, Some(egui::Align::Center));
        }
    });
}

/// A coloured text with the matches of a search marked (byte ranges, in order), the current one
/// stronger: the sections are cut at their ends.
fn mark_hits(job: &egui::text::LayoutJob, hits: &[(usize, usize)], cur: usize) -> egui::text::LayoutJob {
    use egui::text::{ByteIndex, LayoutSection};
    let mut out = job.clone();
    out.sections = Vec::with_capacity(job.sections.len() + 2 * hits.len());
    let mut k = 0;
    for s in &job.sections {
        let (start, end) = (s.byte_range.start.0, s.byte_range.end.0);
        let mut at = start;
        let mut push = |a: usize, b: usize, hit: Option<usize>| {
            if a < b {
                let mut format = s.format.clone();
                if let Some(k) = hit {
                    format.color = Color32::BLACK;
                    format.background = if k == cur { Color32::from_rgb(0xff, 0x96, 0x32) } else { Color32::from_rgb(0xff, 0xd6, 0x4a) };
                }
                out.sections.push(LayoutSection { leading_space: if a == start { s.leading_space } else { 0.0 }, byte_range: ByteIndex(a)..ByteIndex(b), format, wrap_indent: s.wrap_indent });
            }
        };
        while let Some(&(a, b)) = hits.get(k).filter(|h| h.0 < end) {
            push(at, a.max(at), None);
            push(a.max(at), b.min(end), Some(k));
            at = b.min(end).max(at);
            // The rest of this match is in the next section.
            if b > end {
                break;
            }
            k += 1;
        }
        push(at, end, None);
    }
    out
}

/// The find box over a text answer: Enter / Shift+Enter step, Esc closes. The text is searched once
/// per change of the box or of the answer (`of`: which one).
fn find_bar(ui: &mut egui::Ui, p: &Palette, f: &mut Find, text: &str, of: (u64, usize)) {
    let t = crate::i18n::t;
    let mut step: Option<bool> = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        // The count, the arrows and the × keep their room.
        let w = (ui.available_width() - 200.0).clamp(80.0, 260.0);
        let r = ui.add(field(egui::TextEdit::singleline(&mut f.q).align(egui::Align2::LEFT_CENTER)).hint_text(t("Tìm trong kết quả…")).desired_width(w));
        if std::mem::take(&mut f.focus) {
            r.request_focus();
        }
        if r.lost_focus() {
            let (enter, esc, shift) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape), i.modifiers.shift));
            if enter {
                step = Some(shift);
                r.request_focus();
            } else if esc {
                f.open = false;
            }
        }
        let q = f.q.to_lowercase();
        if !f.key.as_ref().is_some_and(|k| (k.0, k.1) == of && k.2 == q) {
            f.hits = crate::apix::find_ranges(text, &q);
            f.key = Some((of.0, of.1, q));
            (f.cur, f.go, f.job, step) = (0, true, None, None);
        }
        let n = f.hits.len();
        if kit::icon_btn(ui, p, "chevron-left", t("Kết quả trước (Shift+Enter)")).clicked() {
            step = Some(true);
        }
        if kit::icon_btn(ui, p, "chevron-right", t("Kết quả kế (Enter)")).clicked() {
            step = Some(false);
        }
        if let (Some(back), true) = (step, n > 0) {
            f.cur = crate::apix::find_step(f.cur, n, back);
            f.go = true;
        }
        if kit::icon_btn(ui, p, "x", t("Đóng")).clicked() {
            f.open = false;
        }
        if !f.q.is_empty() {
            let label = if n == 0 { t("Không có kết quả").to_string() } else { format!("{} / {n}{}", f.cur + 1, if n >= crate::apix::FIND_CAP { "+" } else { "" }) };
            ui.label(RichText::new(label).size(12.0).color(if n > 0 { p.fg2 } else { health_color(p, "red") }));
        }
    });
    ui.add_space(2.0);
}

/// An object without one of its keys, the others in their order (`Map::remove` puts the last key
/// in the place of the removed one: a document's last field was shown first).
fn without(v: &Value, key: &str) -> Value {
    match v {
        Value::Object(o) => Value::Object(o.iter().filter(|(k, _)| *k != key).map(|(k, x)| (k.clone(), x.clone())).collect()),
        x => x.clone(),
    }
}

/// The right-click menu of a cell of Discover's table: filter on its value, copy it, the document.
fn cell_menu(ui: &mut egui::Ui, d: &Value, field: Option<(&str, &Value)>, filter: &mut Option<(String, Value, bool)>) {
    let t = crate::i18n::t;
    if let Some((f, v)) = field {
        // Lists and objects are not one value a query can match: their items are, in the document.
        if !matches!(v, Value::Null | Value::Object(_) | Value::Array(_)) {
            for (label, negate) in [(t("Lọc theo giá trị này"), false), (t("Loại trừ giá trị này"), true)] {
                if ui.button(label).clicked() {
                    *filter = Some((f.to_string(), v.clone(), negate));
                    ui.close();
                }
            }
            ui.separator();
        }
        if ui.button(t("Sao chép giá trị")).clicked() {
            ui.ctx().copy_text(match v {
                Value::String(s) => s.clone(),
                x => x.to_string(),
            });
            ui.close();
        }
    }
    if ui.button(t("Sao chép _id")).clicked() {
        ui.ctx().copy_text(val_text(&d["_id"]));
        ui.close();
    }
    if ui.button(t("Sao chép JSON")).clicked() {
        let src = without(d, "_id");
        ui.ctx().copy_text(serde_json::to_string_pretty(&src).unwrap_or_default());
        ui.close();
    }
}

/// The columns with `name` moved one place left (-1) or right (1); as they were at either end.
fn move_col(cols: &mut [String], name: &str, by: isize) {
    if let Some(i) = cols.iter().position(|c| c == name) {
        if let Some(j) = doc_step(i, cols.len(), by) {
            cols.swap(i, j);
        }
    }
}

/// Discover's popover of a field: its frequent values in the page's documents, each with its
/// share and the buttons that filter on it or leave it out.
fn values_menu(ui: &mut egui::Ui, p: &Palette, docs: &[Value], name: &str, filter: &mut Option<(String, Value, bool)>) {
    ui.set_width(300.0);
    let (list, with) = top_values(docs, name, 8);
    ui.add(egui::Label::new(RichText::new(name).monospace().strong()).truncate());
    ui.label(RichText::new(crate::i18n::tf(format!("Có trong {with} / {} document của trang này", docs.len()))).size(11.5).color(p.fg3));
    ui.add_space(4.0);
    for (v, n) in &list {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            // The value over a bar of its share, then the count and the two filters.
            let w = 300.0 - 24.0 * 2.0 - 44.0 - 4.0 * 3.0;
            let (r, resp) = ui.allocate_exact_size(egui::vec2(w, 22.0), egui::Sense::hover());
            let share = *n as f32 / with.max(1) as f32;
            ui.painter().rect_filled(r, 4.0, p.bg3);
            ui.painter().rect_filled(egui::Rect::from_min_size(r.min, egui::vec2(w * share.clamp(0.0, 1.0), 22.0)), 4.0, kit::accent_bg(p));
            let text = val_text(v);
            let text = if text.is_empty() { "\"\"".to_string() } else { text.replace('\n', " ") };
            let font = egui::FontId::monospace(12.0);
            // A long text is cut before it is measured.
            let shown = elide_font(ui, &clip(&text, 120), w - 12.0, &font);
            ui.painter().text(egui::pos2(r.left() + 6.0, r.center().y), egui::Align2::LEFT_CENTER, shown, font, p.fg);
            resp.on_hover_text(clip(&text, 600));
            let (c, cr) = ui.allocate_exact_size(egui::vec2(44.0, 22.0), egui::Sense::hover());
            ui.painter().text(egui::pos2(c.right() - 2.0, c.center().y), egui::Align2::RIGHT_CENTER, format!("{:.0}%", share * 100.0), egui::FontId::proportional(11.5), p.fg2);
            cr.on_hover_text(format!("{n} / {with}"));
            for (icon, tip, negate) in [("plus", crate::i18n::t("Lọc theo giá trị này"), false), ("minus", crate::i18n::t("Loại trừ giá trị này"), true)] {
                // An object is not a value a query can match.
                if !v.is_object() && kit::icon_btn(ui, p, icon, tip).clicked() {
                    *filter = Some((name.to_string(), v.clone(), negate));
                    ui.close();
                }
            }
        });
    }
}

impl Drop for EsView {
    /// A console edit not saved yet (the tab closed within the save delay, or the saved text could
    /// not be read so far) is kept.
    fn drop(&mut self) {
        if self.r_dirty.take().is_some() || (self.unread.text.is_some() && self.r_text != console_default()) {
            self.text_save();
        }
    }
}

impl EsView {
    pub fn new(ctx: &egui::Context, conn: &str) -> Self {
        let mut unread = Unread::default();
        let ConsoleSaved { text, hist, migrated } = console_load(conn);
        let r_hist = hist.map(|h| hist_adopt(conn, h, migrated)).unwrap_or_else(|e| {
            unread.hist = Some(e);
            vec![]
        });
        let r_text = text.unwrap_or_else(|e| {
            unread.text = Some(e);
            None
        });
        // Files of older versions may hold passwords: written again without them.
        let r_text = r_text.map(|t| {
            let clean = console_redact(&t);
            if clean != t {
                console_save(conn, &clean);
            }
            clean
        });
        let prefs = prefs_load(conn).unwrap_or_else(|e| {
            unread.prefs = Some(e);
            EsPrefs::default()
        });
        let s_saved = saved_load(conn).unwrap_or_else(|e| {
            unread.saved = Some(e);
            vec![]
        });
        if let Some(e) = unread.first() {
            kit::toast(ctx, kit::Kind::Error, crate::i18n::tf(format!("Không đọc được: {e}")));
        }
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
            idx_health: HealthF::All,
            selected: BTreeSet::new(),
            op: None,
            op_queue: Default::default(),
            op_group: 0,
            modal: None,
            note: None,
            note_stale: false,
            health_err: None,
            nodes_err: None,
            indices_err: None,
            op_back: vec![],
            refused: Default::default(),
            modal_err: None,
            modal_base: None,
            modal_ask: false,
            s_index: String::new(),
            s_query: String::new(),
            s_size: "50".into(),
            s_from: 0,
            s_req: None,
            s_sent: String::new(),
            s_docs_index: String::new(),
            s_res: None,
            s_json: false,
            s_pretty: None,
            s_docs: vec![],
            s_aggs: None,
            s_err: None,
            s_fields: vec![],
            s_fields_for: None,
            s_fields_stale: false,
            s_fields_req: None,
            s_after_map: false,
            s_time: None,
            s_range: 0,
            s_span: None,
            s_brush: None,
            s_same: false,
            s_tail: false,
            s_pick: String::new(),
            s_sort: None,
            s_cols: vec![],
            s_field_filter: String::new(),
            s_doc: None,
            s_doc_jump: false,
            map_req: None,
            set_req: None,
            doc_req: None,
            r_text: r_text.unwrap_or_else(console_default),
            r_cursor: 0,
            r_sel: (0, 0),
            r_tree: false,
            r_dirty: None,
            r_req: None,
            r_queue: Default::default(),
            r_runs: vec![],
            r_show: 0,
            r_line: Default::default(),
            r_hist,
            r_hist_filter: String::new(),
            r_hist_clear: false,
            s_pending_demo: false,
            demo: "",
            r_hl: Default::default(),
            r_res_hl: Default::default(),
            s_json_hl: Default::default(),
            idx_cols: (0.0, 0),
            node_cols: (0.0, 0),
            r_complete: Default::default(),
            r_words: vec![],
            r_words_for: None,
            r_words_req: None,
            r_words_cache: Default::default(),
            r_words_tried: Default::default(),
            r_words_wait: None,
            mg: Mg::Aliases,
            mg_loaded: None,
            mg_filter: String::new(),
            mg_data: None,
            mg_data2: None,
            mg_req: None,
            mg_req2: None,
            snap_repo: String::new(),
            snaps: None,
            snaps_req: None,
            shards: None,
            shards_req: None,
            explain: None,
            explain_req: None,
            s_qb_open: false,
            s_qb_rows: vec![QbRow::default()],
            s_qb_any: false,
            s_saved,
            s_save_name: String::new(),
            s_saved_del: None,
            auto_secs: prefs.auto_secs,
            auto_last: std::time::Instant::now(),
            health_at: None,
            s_hist_on: prefs.hist,
            s_hist_want: false,
            s_hist_req: None,
            s_hist: None,
            cmp_req: None,
            s_auto: 0,
            s_auto_last: std::time::Instant::now(),
            s_asked: None,
            s_time_open: None,
            s_paths: vec![],
            s_keys: vec![],
            op_bad: 0,
            unread,
            unread_at: std::time::Instant::now(),
            modal_held: None,
            s_from_text: String::new(),
            s_to_text: String::new(),
            s_typed_for: None,
            s_back: None,
            s_want: None,
            x_run: None,
            x_write: None,
            r_find: Find::default(),
            r_gen: 0,
        };
        v.reload(ctx);
        v
    }

    /// Reads again the saved parts that could not be read so far, and merges what was made in the
    /// view meanwhile into them.
    fn retry_load(&mut self) {
        self.unread_at = std::time::Instant::now();
        if self.unread.text.is_some() || self.unread.hist.is_some() {
            let ConsoleSaved { text, hist, migrated } = console_load(&self.conn);
            if let (true, Ok(old)) = (self.unread.hist.is_some(), hist) {
                self.unread.hist = None;
                let mine = std::mem::replace(&mut self.r_hist, hist_adopt(&self.conn, old, migrated));
                if !mine.is_empty() {
                    for h in &mine {
                        hist_push(&mut self.r_hist, &h.method, &h.path, &h.body, h.at);
                    }
                    history_save(&self.conn, &self.r_hist);
                }
            }
            if let (true, Ok(old)) = (self.unread.text.is_some(), text) {
                self.unread.text = None;
                if let Some(old) = old {
                    self.r_text = console_merge(&self.r_text, &console_redact(&old), &console_default());
                    if self.r_text != old {
                        self.r_dirty = Some(std::time::Instant::now());
                    }
                } else if self.r_text != console_default() {
                    self.r_dirty = Some(std::time::Instant::now());
                }
            }
        }
        if self.unread.saved.is_some() {
            if let Ok(old) = saved_load(&self.conn) {
                self.unread.saved = None;
                let mine = std::mem::replace(&mut self.s_saved, old);
                if !mine.is_empty() {
                    for s in mine {
                        saved_upsert(&mut self.s_saved, s);
                    }
                    let _ = saved_save(&self.conn, &self.s_saved);
                }
            }
        }
        if self.unread.prefs.is_some() {
            if let Ok(old) = prefs_load(&self.conn) {
                self.unread.prefs = None;
                let p = prefs_merge(&EsPrefs { auto_secs: self.auto_secs, hist: self.s_hist_on }, &old);
                (self.auto_secs, self.s_hist_on) = (p.auto_secs, p.hist);
                if p != old {
                    let _ = conn_write(prefs_path(), &self.conn, prefs_json(&p));
                }
            }
        }
    }

    /// Saves the console text, unless the saved one cannot be read (it would be lost).
    fn text_save(&mut self) {
        if self.unread.text.is_some() {
            self.retry_load();
        }
        if self.unread.text.is_none() {
            console_save(&self.conn, &self.r_text);
        }
        self.r_dirty = None;
    }

    /// Saves the console's history, under the same rule.
    fn hist_save(&mut self) {
        if self.unread.hist.is_some() {
            self.retry_load();
        }
        if self.unread.hist.is_none() {
            history_save(&self.conn, &self.r_hist);
        }
    }

    /// Test switch: start on a view (cluster, nodes, indices, search, rest, a section of manage) or
    /// in a state of one: `zoom` (a span picked on the histogram), `editor` (a refused request in its dialog), `doc` (a document open), `builder`, `json`, `run` (the console's requests
    /// run), `selected` (two indices ticked), `create` (the new index dialog), `mapping`, `settings`,
    /// `compare`, `delete` (the dialogs of the first indices; nothing is sent but GETs).
    pub fn set_view(&mut self, v: &str) {
        self.demo = match v {
            "doc" => "doc",
            "run" => "run",
            "selected" => "selected",
            "mapping" => "mapping",
            "settings" => "settings",
            "compare" => "compare",
            "delete" => "delete",
            _ => "",
        };
        self.s_json = v == "json";
        if v == "builder" {
            self.s_qb_open = true;
            self.s_qb_rows = vec![QbRow { field: "status".into(), value: "paid".into(), ..Default::default() }, QbRow { field: "total".into(), op: QbOp::Between, value: "100".into(), value2: "500".into() }];
        }
        if v == "zoom" {
            let now = chrono::Utc::now().timestamp_millis();
            self.s_span = Some((now - 93_600_000, now - 7_200_000));
        }
        if v == "editor" {
            self.modal = Some(Modal::Editor { title: "Template orders".into(), method: "PUT".into(), path: "/_index_template/orders".into(), body: "{\n  \"index_patterns\": [\"orders-*\"],\n  \"priority\": 500\n}".into() });
            self.modal_err = Some("HTTP 400 illegal_argument_exception: index template [orders] has index patterns [orders-*] matching patterns from existing templates [orders-old]".into());
            self.modal_base = Some(String::new());
            self.modal_ask = true;
        }
        if v == "held" {
            // With DEVSUITE_NATIVE_DB_ENV=prod: a write held until it is confirmed.
            let (method, path, body) = ("PUT".to_string(), "/_index_template/orders".to_string(), "{\n  \"index_patterns\": [\"orders-*\"]\n}".to_string());
            let m = Modal::Editor { title: "Template orders".into(), method: method.clone(), path: path.clone(), body: body.clone() };
            self.modal_held = modal_text(&m).map(|t| (("Template orders".into(), method, path, Some(body)), t));
            self.modal = Some(m);
        }
        if v == "find" && std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() {
            // The console's answer with a word looked for (its text is not saved in a screenshot run).
            self.r_text = "GET /_mapping\n".into();
            self.demo = "run";
            (self.r_find.open, self.r_find.q) = (true, "keyword".into());
        }
        if v == "create" {
            self.modal = Some(Modal::Create { name: String::new(), shards: "1".into(), replicas: "1".into(), mappings: String::new() });
        }
        self.view = match v {
            "doc" | "builder" | "json" | "zoom" => View::Search,
            "run" | "find" => View::Rest,
            "selected" | "create" | "mapping" | "settings" | "compare" | "delete" => View::Indices,
            "nodes" => View::Nodes,
            "indices" => View::Indices,
            "search" => View::Search,
            "rest" => View::Rest,
            "manage" | "templates" | "editor" | "held" | "ilm" | "snapshots" | "aliases" | "streams" => {
                self.mg = match v {
                    "templates" | "editor" | "held" => Mg::Templates,
                    "ilm" => Mg::Ilm,
                    "snapshots" => Mg::Snapshots,
                    "streams" => Mg::Streams,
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
        self.nodes_req = Some(es(ctx, &c, "GET", NODES_PATH, None));
        self.reload_indices(ctx);
        self.shards = None;
        self.shards_req = None;
        // Mappings may have changed: Discover reloads its fields on the next search.
        self.s_fields_stale = true;
        // The section of Manage shown loads again too, and an error that is over goes away.
        self.mg_loaded = None;
        self.snaps = None;
        self.snaps_req = None;
        if self.note.as_ref().is_some_and(|n| n.1) {
            self.note = None;
        }
        self.note_stale = false;
        // Discover: the page shown is searched again.
        if self.view == View::Search && self.s_res.is_some() {
            self.s_hist_want = self.s_hist_on;
            self.search_same(ctx);
        }
        self.auto_last = std::time::Instant::now();
    }

    /// The overview's auto refresh: health, stats and nodes again (read-only GETs), and the
    /// shards that are not started once the health is back.
    fn refresh_live(&mut self, ctx: &egui::Context) {
        let c = self.conn.clone();
        self.health_req = Some(es(ctx, &c, "GET", "/_cluster/health", None));
        self.stats_req = Some(es(ctx, &c, "GET", "/_cluster/stats", None));
        self.nodes_req = Some(es(ctx, &c, "GET", NODES_PATH, None));
        if self.shards_req.is_none() {
            self.shards = None;
        }
        // An error of an earlier round goes once this one is over without it.
        self.note_stale = self.note.is_some();
        self.auto_last = std::time::Instant::now();
    }

    fn reload_indices(&mut self, ctx: &egui::Context) {
        let c = self.conn.clone();
        self.indices_req = Some(es(ctx, &c, "GET", "/_cat/indices?bytes=b&expand_wildcards=all&h=health,status,index,uuid,pri,rep,docs.count,docs.deleted,store.size,pri.store.size,creation.date.string", None));
        self.aliases_req = Some(es(ctx, &c, "GET", "/_cat/aliases?h=alias,index", None));
    }

    fn poll(&mut self, ctx: &egui::Context) {
        self.export_poll(ctx);
        let mut failed = false;
        // The error of the call when its answer just came in and was one.
        let mut take = |req: &mut Option<Pending>, slot: &mut Option<Value>, note: &mut Option<(String, bool)>| -> Option<Option<String>> {
            let r = req.as_ref().and_then(Pending::poll)?;
            *req = None;
            match r {
                Ok(v) => {
                    *slot = Some(raw(&v));
                    Some(None)
                }
                Err(e) => {
                    failed = true;
                    *note = Some((e.clone(), true));
                    Some(Some(e))
                }
            }
        };
        take(&mut self.info_req, &mut self.info, &mut self.note);
        if let Some(e) = take(&mut self.health_req, &mut self.health, &mut self.note) {
            if e.is_none() {
                self.health_at = Some(chrono::Local::now());
            }
            self.health_err = e;
        }
        take(&mut self.stats_req, &mut self.stats, &mut self.note);
        if let Some(e) = take(&mut self.nodes_req, &mut self.nodes, &mut self.note) {
            self.nodes_err = e;
        }
        if let Some(e) = take(&mut self.indices_req, &mut self.indices, &mut self.note) {
            self.indices_err = e;
            if let Some(list) = &self.indices {
                prune_selected(&mut self.selected, list);
            }
        }
        take(&mut self.aliases_req, &mut self.aliases, &mut self.note);
        if failed {
            self.note_stale = false;
        } else if self.note_stale && self.health_req.is_none() && self.stats_req.is_none() && self.nodes_req.is_none() {
            self.note_stale = false;
            self.note = None;
        }
        let mut found = self.s_req.as_ref().and_then(Pending::poll);
        if found.is_some() {
            self.s_req = None;
            // The rows do not move under a document opened while the live tail was asking.
            if std::mem::take(&mut self.s_tail) && self.s_doc.is_some() {
                found = None;
            }
        }
        if let Some(r) = found {
            // The document open now, not the one open when the search was sent.
            let open = self.s_doc.take().filter(|_| std::mem::take(&mut self.s_same)).and_then(|i| self.s_docs.get(i)).map(|d| val_text(&d["_id"]));
            // …or the one asked for with this search, which is scrolled to.
            let want = self.s_want.take();
            let jump = want.is_some();
            let open = want.or(open);
            self.s_pretty = None;
            let mut back: Option<u64> = None;
            match r {
                Ok(v) => {
                    self.s_docs_index = self.s_sent.clone();
                    self.s_docs = hits_docs(&v["results"][0]);
                    self.s_paths = doc_paths(&self.s_docs);
                    self.s_keys = doc_keys(&self.s_docs);
                    // The same page again (F5, a document saved): the open document stays open.
                    if let Some(id) = open {
                        self.s_doc = self.s_docs.iter().position(|d| val_text(&d["_id"]) == id);
                        self.s_doc_jump = jump && self.s_doc.is_some();
                    }
                    // The page is past the end (its last documents were deleted): the last page there is.
                    let total = total_hits(v["results"][0]["message"].as_str().unwrap_or(""));
                    back = Some(last_page(total, self.page_step()) * self.page_step()).filter(|&f| self.s_docs.is_empty() && f < self.s_from);
                    if self.demo == "doc" {
                        self.demo = "";
                        self.s_doc = Some(0);
                    }
                    self.s_aggs = v["results"].as_array().and_then(|a| a.iter().find(|rs| rs["columns"][0]["name"] == "aggregations")).map(|rs| rs["rows"][0][0].clone());
                    self.s_err = None;
                    self.s_res = Some(v);
                }
                Err(e) => {
                    self.s_docs.clear();
                    self.s_paths.clear();
                    self.s_keys.clear();
                    self.s_aggs = None;
                    self.s_res = None;
                    self.s_err = Some(e);
                }
            }
            if let Some(from) = back {
                self.s_from = from;
                self.search(ctx);
            }
        }
        if let Some(r) = self.s_hist_req.as_ref().and_then(Pending::poll) {
            self.s_hist_req = None;
            self.s_hist = Some(r.map(|v| result_aggs(&v).map(|a| hist_buckets(&a)).unwrap_or_default()));
        }
        if let Some((a, b, r)) = self.cmp_req.as_ref().and_then(|(a, b, p)| p.poll().map(|r| (a.clone(), b.clone(), r))) {
            self.cmp_req = None;
            if let Some(Modal::Compare { a: ma, b: mb, rows, .. }) = &mut self.modal {
                // The sides may have been swapped while it loaded.
                if (*ma == a && *mb == b) || (*ma == b && *mb == a) {
                    *rows = Some(r.map(|v| compare_mappings(&raw(&v), ma, mb)));
                }
            }
        }
        if let Some((i, r)) = self.s_fields_req.as_ref().and_then(|(i, p)| p.poll().map(|r| (i.clone(), r))) {
            self.s_fields_req = None;
            // The same index again (F5): the time field and the sort chosen stay while they exist,
            // and a failed reload keeps the fields already known.
            let same = std::mem::take(&mut self.s_fields_stale) && self.s_fields_for.as_deref() == Some(i.as_str());
            // Without a mapping (no right, pattern without match) Discover still searches, untimed.
            match r {
                Ok(v) => self.s_fields = index_fields(&raw(&v)),
                Err(_) if same => {}
                Err(_) => self.s_fields.clear(),
            }
            self.s_fields_for = Some(i);
            let has = |f: &str| self.s_fields.iter().any(|x| x.path == f);
            if !same || self.s_time.as_deref().is_some_and(|f| !has(f)) {
                self.s_time = pick_time_field(&self.s_fields);
                self.s_sort = self.s_time.clone().map(|t| (t, true));
            }
            if !self.s_fields.is_empty() {
                self.s_cols.retain(|c| self.s_fields.iter().any(|f| f.path == *c));
            }
            if std::mem::take(&mut self.s_after_map) {
                self.search_send(ctx);
            }
        }
        if let Some((ix, r)) = self.map_req.as_ref().and_then(|(i, p)| p.poll().map(|r| (i.clone(), r))) {
            self.map_req = None;
            match r {
                Ok(v) => {
                    let v = raw(&v);
                    let rows = v.as_object().and_then(|o| o.values().next()).map(|x| mapping_tree(mapping_props(x))).unwrap_or_default();
                    self.show_modal(Modal::Mapping { index: ix, rows, json: serde_json::to_string_pretty(&v).unwrap_or_default(), show_json: false, filter: String::new() });
                }
                Err(e) => kit::toast(ctx, kit::Kind::Error, format!("{ix} · Mapping: {e}")),
            }
        }
        if let Some((ix, r)) = self.set_req.as_ref().and_then(|(i, p)| p.poll().map(|r| (i.clone(), r))) {
            self.set_req = None;
            match r {
                Ok(v) => {
                    let v = raw(&v);
                    let idx = v.as_object().and_then(|o| o.values().next()).cloned().unwrap_or(Value::Null);
                    let own = idx["settings"].clone();
                    let mut shown = serde_json::Map::new();
                    shown.insert(ix.clone(), json!({ "settings": own }));
                    self.show_modal(Modal::Settings {
                        index: ix.clone(),
                        rows: settings_tree(&own),
                        defaults: settings_tree(&idx["defaults"]),
                        json: serde_json::to_string_pretty(&Value::Object(shown)).unwrap_or_default(),
                        show_json: false,
                        show_defaults: false,
                        filter: String::new(),
                        edit: dynamic_settings(&own),
                    });
                }
                Err(e) => kit::toast(ctx, kit::Kind::Error, format!("{ix} · Settings: {e}")),
            }
        }
        if let Some((ix, id, r)) = self.doc_req.as_ref().and_then(|(i, d, p)| p.poll().map(|r| (i.clone(), d.clone(), r))) {
            self.doc_req = None;
            match r {
                Ok(v) => {
                    let v = raw(&v);
                    let seq = v["_seq_no"].as_u64().zip(v["_primary_term"].as_u64());
                    self.show_modal(Modal::DocEdit { index: ix, id, text: serde_json::to_string_pretty(&v["_source"]).unwrap_or_default(), seq, confirm: false, rounded_ok: false });
                }
                Err(e) => kit::toast(ctx, kit::Kind::Error, format!("{ix}/{id}: {e}")),
            }
        }
        if let Some(r) = self.r_req.as_ref().and_then(|x| x.0.poll().map(|r| (r, x.1))) {
            self.r_req = None;
            if let Some(run) = self.r_runs.last_mut() {
                run.ms = r.1.elapsed().as_millis();
                if let Ok(v) = &r.0 {
                    run.shown = raw(v);
                    run.pretty = serde_json::to_string_pretty(&run.shown).unwrap_or_default();
                }
                run.res = Some(r.0);
            }
            if !self.console_next(ctx) {
                // All done: show the first failure, if any.
                if let Some(i) = self.r_runs.iter().position(|r| matches!(r.res, Some(Err(_)))) {
                    self.r_show = i;
                }
            }
        }
        // Taken only once its answer is in (`take` before the check would drop a request in flight).
        let done = self.op.as_ref().and_then(|(_, p)| p.poll()).and_then(|r| self.op.take().map(|(s, _)| (s, r)));
        if let Some((step, r)) = done {
            let label = step.label;
            // More parts of the same bulk action: the reload waits for the last one.
            let more = self.op_queue.front().is_some_and(|s| s.group == step.group);
            let back = self.op_back.iter().position(|b| b.0 == step.group).map(|k| self.op_back.remove(k).1);
            match r {
                Ok(v) => {
                    // HTTP 200 does not mean it all worked: failed shards, version conflicts…
                    let problem = if step.show { None } else { op_problem(&raw(&v)) };
                    if let Some(why) = &problem {
                        kit::toast(ctx, kit::Kind::Error, format!("{label}: {why}"));
                        self.op_bad = step.group;
                    }
                    if step.show {
                        self.show_modal(json_modal(label, &raw(&v)));
                    } else if !more {
                        // Not when an earlier part of it had a problem.
                        if self.op_bad != step.group {
                            kit::toast(ctx, kit::Kind::Ok, format!("{label}: OK"));
                        }
                        self.mg_loaded = None;
                        self.snaps = None;
                        self.snaps_req = None;
                        self.reload_indices(ctx);
                        self.health_req = Some(es(ctx, &self.conn, "GET", "/_cluster/health", None));
                        // Documents may have changed (delete by query): search again.
                        if self.view == View::Search && self.s_res.is_some() {
                            self.search_same(ctx);
                        }
                    }
                }
                Err(e) if step.part.1 > 1 => {
                    // The parts after a failure are not sent; the ones before did their work.
                    let before = self.op_queue.len();
                    self.op_queue.retain(|s| s.group != step.group);
                    let left = before - self.op_queue.len();
                    let (k, n) = step.part;
                    kit::toast(ctx, kit::Kind::Error, crate::i18n::tf(format!("{label}: lô {k}/{n} lỗi, {left} lô sau không chạy: {e}")));
                    if k > 1 {
                        self.reload_indices(ctx);
                    }
                }
                // Refused: what was typed comes back, with the reason in the dialog.
                Err(e) => {
                    // Another dialog is open: this one waits for it, the reason is said now.
                    if back.is_none() || self.modal.is_some() {
                        kit::toast(ctx, kit::Kind::Error, format!("{label}: {e}"));
                    }
                    self.refused.extend(back.map(|m| (m, e)));
                }
            }
            self.op_next(ctx);
        }
    }

    /// Opens a dialog that just finished loading, unless another one was opened meanwhile and
    /// holds something typed.
    fn show_modal(&mut self, m: Modal) {
        if self.modal.is_none() || matches!(self.modal, Some(Modal::Json { .. } | Modal::Mapping { .. } | Modal::Settings { .. } | Modal::Compare { .. })) {
            self.modal = Some(m);
        }
    }

    /// Queues an index action; a bulk one whose path would be too long for one request is split
    /// into several, sent one after the other.
    fn run(&mut self, ctx: &egui::Context, label: impl Into<String>, method: &str, path: &str, body: Option<&str>, show: bool) {
        let label = label.into();
        self.op_group += 1;
        // Only body-less actions name indices in their path (refresh, close, delete…).
        let paths = if body.is_none() { split_index_path(path, PATH_MAX) } else { vec![path.to_string()] };
        let n = paths.len();
        for (k, path) in paths.into_iter().enumerate() {
            self.op_queue.push_back(OpStep { group: self.op_group, label: label.clone(), method: method.to_string(), path, body: body.map(str::to_string), show, part: (k + 1, n) });
        }
        if self.op.is_none() {
            self.op_next(ctx);
        }
    }

    /// `run` for a menu entry without a dialog of its own: asks first when it writes on a
    /// production connection.
    fn run_asked(&mut self, ctx: &egui::Context, label: String, method: &str, path: &str) {
        let req = ConsoleReq { first: 0, last: 0, method: method.into(), path: path.into(), body: String::new() };
        if console_write(&req) && crate::dbx::needs_confirm(&self.conn) {
            self.modal = Some(confirm_modal(format!("{method} {}", path.replace(',', "\n")), &label, method, path.to_string(), None));
        } else {
            self.run(ctx, label, method, path, None, false);
        }
    }

    /// Sends the next queued index action, if any.
    fn op_next(&mut self, ctx: &egui::Context) {
        if let Some(s) = self.op_queue.pop_front() {
            let req = es(ctx, &self.conn, &s.method, &s.path, s.body.as_deref());
            self.op = Some((s, req));
        }
    }

    fn busy(&self) -> bool {
        self.info_req.is_some()
            || self.health_req.is_some()
            // Slow statistics too: an auto refresh sent them again before they ever arrived.
            || self.stats_req.is_some()
            || self.aliases_req.is_some()
            || self.indices_req.is_some()
            || self.nodes_req.is_some()
            || self.op.is_some()
            || self.map_req.is_some()
            || self.set_req.is_some()
            || self.doc_req.is_some()
            || self.s_fields_req.is_some()
    }

    /// Runs console requests one after the other (each one's answer is kept, a failure does not
    /// stop the next ones) and adds them to the history.
    fn console_start(&mut self, ctx: &egui::Context, reqs: Vec<ConsoleReq>, confirmed: bool) {
        if reqs.is_empty() || self.r_req.is_some() {
            return;
        }
        // Deleting or rewriting data asks first, as the index menu does; on production every write.
        if !confirmed && (reqs.iter().any(console_danger) || (reqs.iter().any(console_write) && crate::dbx::needs_confirm(&self.conn))) {
            self.modal = Some(Modal::ConsoleConfirm { reqs });
            return;
        }
        let now = chrono::Utc::now().timestamp();
        for c in &reqs {
            hist_push(&mut self.r_hist, &c.method, &c.path, &c.body, now);
        }
        self.hist_save();
        self.text_save();
        self.r_runs.clear();
        self.r_gen += 1;
        self.r_show = 0;
        self.r_queue = reqs.into();
        self.console_next(ctx);
    }

    /// Sends the next queued console request; false when none is left.
    fn console_next(&mut self, ctx: &egui::Context) -> bool {
        let Some(c) = self.r_queue.pop_front() else { return false };
        self.r_show = self.r_runs.len();
        self.r_runs.push(ConsoleRun { label: format!("{} {}", c.method, c.path), res: None, ms: 0, shown: Value::Null, pretty: String::new() });
        self.r_req = Some((es(ctx, &self.conn, &c.method, &c.path, Some(&c.body)), std::time::Instant::now()));
        true
    }

    /// The index the documents shown came from when it is one concrete index (not a pattern, an
    /// alias or a data stream): documents can be edited there by id.
    fn concrete_index(&self) -> Option<String> {
        index_named(self.indices.as_ref(), &self.s_docs_index)
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) -> Option<EsAct> {
        self.poll(ctx);
        // Saved data that could not be read at first: tried again while the view is in use.
        if self.unread.first().is_some() && self.unread_at.elapsed().as_secs() >= 2 {
            self.retry_load();
        }
        // The console text is saved a moment after the last change, whichever view is shown
        // (Discover's "open in console" edits it from another view).
        if let Some(t) = self.r_dirty {
            if t.elapsed().as_secs_f32() > 1.5 {
                self.text_save();
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(1600));
            }
        }
        if self.busy() || self.s_req.is_some() || self.r_req.is_some() || self.s_hist_req.is_some() || self.cmp_req.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        let mut act = None;
        // Auto refresh of the overview and the node list (only while one of them is shown).
        // Paused while the window is minimised: nobody sees the numbers, and the cluster is not
        // asked. Restoring the window repaints, which picks the refresh up again.
        let live = matches!(self.view, View::Cluster | View::Nodes);
        let minimised = ctx.input(|i| i.viewport().minimized == Some(true));
        if live && self.auto_secs > 0 && !minimised {
            if auto_due(self.auto_last.elapsed(), self.auto_secs, self.busy()) {
                self.refresh_live(ctx);
            }
            let left = std::time::Duration::from_secs(self.auto_secs).saturating_sub(self.auto_last.elapsed());
            ctx.request_repaint_after(left.max(std::time::Duration::from_millis(250)));
        }
        // Discover's live tail: the first page searched again on its interval. Paused on a later
        // page, with a document open or a dialog shown (the rows would move under the reader),
        // and while minimised; nothing is scheduled while paused, so it costs no idle frames.
        // A failed round (a network error) does not end it: the next one is sent all the same.
        if self.view == View::Search && self.s_auto > 0 && !minimised && self.s_asked.is_some() {
            let paused = self.s_from > 0 || self.s_doc.is_some() || self.modal.is_some();
            if !paused {
                let busy = self.s_req.is_some() || self.s_fields_req.is_some() || self.s_hist_req.is_some();
                if tail_due(self.s_auto_last.elapsed(), self.s_auto, busy, paused) {
                    self.s_hist_want = self.s_hist_on;
                    (self.s_same, self.s_tail) = (true, true);
                    self.search_send(ctx);
                }
                let left = std::time::Duration::from_secs(self.s_auto).saturating_sub(self.s_auto_last.elapsed());
                ctx.request_repaint_after(left.max(std::time::Duration::from_millis(250)));
            }
        }
        // Ctrl+B opens / closes Discover's query builder.
        if self.view == View::Search && self.modal.is_none() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::B)) {
            self.s_qb_open = !self.s_qb_open;
        }
        // Header: cluster name, health, version, then the views.
        let cluster = self.info.as_ref().and_then(|i| i["cluster_name"].as_str()).or_else(|| self.health.as_ref().and_then(|h| h["cluster_name"].as_str())).unwrap_or("Elasticsearch").to_string();
        let name_font = egui::FontId::new(16.0, crate::theme::bold());
        // In a sliver of a pane (split view) the name gives way: the health was under the buttons.
        let name = elide_font(ui, &cluster, (ui.available_width() - 150.0).clamp(40.0, 200.0), &name_font);
        let name_w = ui.painter().layout_no_wrap(name.clone(), name_font.clone(), p.fg).size().x;
        // Narrow: the actions stay beside the name and the views get a row of their own (in one
        // row the actions would be drawn over the views). The same on every view, so the header
        // does not jump: the parts beside the name take about 920 points.
        let narrow = ui.available_width() < 920.0 + name_w;
        let rtl = egui::Layout::right_to_left(egui::Align::Center);
        let views = |this: &mut Self, ui: &mut egui::Ui| {
            let mut view = this.view;
            kit::tabs(ui, p, &mut view, &[(View::Cluster, crate::i18n::t("Tổng quan")), (View::Nodes, "Node"), (View::Indices, "Index"), (View::Search, crate::i18n::t("Tìm kiếm")), (View::Rest, "Console"), (View::Manage, crate::i18n::t("Quản lý"))]);
            this.view = view;
        };
        // As high as its buttons from the start: the name and the status sat above the line of the
        // tabs, being placed before the row had grown.
        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 32.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            let r = ui.label(RichText::new(name.as_str()).font(name_font));
            if name != cluster {
                r.on_hover_text(cluster.as_str());
            }
            if let Some(h) = self.health.as_ref().and_then(|h| h["status"].as_str()) {
                pill(ui, h, health_color(p, h));
            }
            if let Some(v) = self.info.as_ref().and_then(|i| i["version"]["number"].as_str()) {
                let dist = self.info.as_ref().and_then(|i| i["version"]["distribution"].as_str()).unwrap_or("Elasticsearch");
                // Not under the actions at the right (their widths with the spinner): a long
                // cluster name leaves no room for it, the overview has it too.
                let text = format!("{dist} {v}");
                let actions = if live { 250.0 } else { 110.0 };
                if !narrow || text_w(ui, &text) + actions < ui.available_width() {
                    ui.label(RichText::new(text).size(12.0).color(p.fg3));
                }
            }
            if !narrow {
                ui.add_space(12.0);
                views(self, ui);
            }
            ui.with_layout(rtl, |ui| self.header_actions(ui, p, ctx, live, narrow));
        });
        if narrow {
            ui.horizontal(|ui| views(self, ui));
        }
        // The error of the calls these views share; the others show their own. A view that could not
        // load at all has a card with it in its page.
        let own_card = match self.view {
            View::Cluster => self.health.is_none() && self.health_err.is_some(),
            View::Nodes => self.nodes.is_none() && self.nodes_err.is_some(),
            View::Indices => self.indices.is_none() && self.indices_err.is_some(),
            _ => true,
        };
        if let Some((m, e)) = self.note.clone().filter(|_| !own_card) {
            ui.horizontal(|ui| {
                if kit::icon_btn(ui, p, "x", crate::i18n::t("Đóng")).clicked() {
                    self.note = None;
                }
                // A long cluster error wraps instead of running past the edge.
                ui.add(egui::Label::new(RichText::new(m).size(12.0).color(if e { health_color(p, "red") } else { p.fg2 })).wrap());
            });
        }
        ui.add_space(6.0);
        match self.view {
            View::Cluster => self.cluster_ui(ui, p, ctx),
            View::Nodes => self.nodes_ui(ui, p),
            View::Indices => act = self.indices_ui(ui, p, ctx, &cluster),
            View::Search => self.search_ui(ui, p, ctx),
            View::Rest => self.rest_ui(ui, p, ctx),
            View::Manage => self.manage_ui(ui, p, ctx),
        }
        self.modal_ui(ctx, p);
        act
    }

    /// The header's actions, right to left: reload, shortcuts, the overview's auto refresh.
    fn header_actions(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, live: bool, narrow: bool) {
        let at = self.health_at.filter(|_| live).map(|at| crate::i18n::tf(format!("Cập nhật {}", at.format("%H:%M:%S"))));
        // Narrow: the time of the last update has no room, it goes to the button's tooltip.
        let tip = match &at {
            Some(at) if narrow => format!("{}\n{at}", crate::i18n::t("Làm mới (F5)")),
            _ => crate::i18n::t("Làm mới (F5)").to_string(),
        };
        if kit::btn(ui, p, "refresh", "").on_hover_text(tip).clicked() || ui.input(|i| i.key_pressed(egui::Key::F5)) {
            self.reload(ctx);
        }
        if ui.available_width() > 60.0 {
            kit::icon_btn(ui, p, "keyboard", crate::i18n::t("Phím tắt:\nF5 — tải lại\nCtrl+B — bộ dựng truy vấn (Tìm kiếm)\nEnter — tìm (ô index / truy vấn)\nCtrl+Enter — chạy request (Console)\nCtrl+F — tìm trong kết quả (Console)\nTab / Enter — chèn gợi ý · Esc — đóng gợi ý"));
        }
        if live {
            tall_combos(ui);
            let cur = AUTO_REFRESH.iter().find(|a| a.0 == self.auto_secs).map_or("", |a| a.1);
            let mut picked = false;
            let r = egui::ComboBox::from_id_salt("es-auto").width(96.0).selected_text(crate::i18n::t(cur)).show_ui(ui, |ui| {
                for &(secs, label) in AUTO_REFRESH {
                    if ui.selectable_label(self.auto_secs == secs, crate::i18n::t(label)).clicked() {
                        picked = self.auto_secs != secs;
                        self.auto_secs = secs;
                        self.auto_last = std::time::Instant::now();
                    }
                }
            });
            if picked {
                // Kept per connection for the next time this cluster is opened.
                self.prefs_save(ctx);
            }
            r.response.on_hover_text(crate::i18n::t("Tự làm mới sức khoẻ, thống kê và node (chỉ đọc, chỉ khi đang xem Tổng quan hoặc Node)"));
            crate::icons::show(ui, "timer", 14.0, if self.auto_secs > 0 { p.accent } else { p.fg3 });
            if let Some(at) = at.filter(|_| !narrow) {
                ui.label(RichText::new(at).size(11.5).color(p.fg3));
            }
        }
        if self.busy() {
            kit::spinner(ui, 14.0, p.accent).on_hover_text(crate::i18n::t("Đang tải…"));
        }
        // A bulk action sent in several requests: which one is running.
        if let Some((s, _)) = self.op.as_ref().filter(|(s, _)| s.part.1 > 1) {
            let (k, n) = s.part;
            ui.label(RichText::new(crate::i18n::tf(format!("Lô {k}/{n}"))).size(11.5).color(p.fg3)).on_hover_text(s.label.as_str());
        }
    }

    fn cluster_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        let h = self.health.clone().unwrap_or(Value::Null);
        let s = self.stats.clone().unwrap_or(Value::Null);
        let t = crate::i18n::t;
        let st = h["status"].as_str().unwrap_or("").to_string();
        let (active, reloc, init, unassigned) = (num(&h["active_shards"]), num(&h["relocating_shards"]), num(&h["initializing_shards"]), num(&h["unassigned_shards"]));
        // The shards that are not started, once the health shows some (a read-only _cat call).
        if init + reloc + unassigned > 0 && self.shards.is_none() && self.shards_req.is_none() {
            self.shards_req = Some(es(ctx, &self.conn, "GET", "/_cat/shards?h=index,shard,prirep,state,unassigned.reason,node&s=index,shard", None));
        }
        if let Some(r) = self.shards_req.as_ref().and_then(Pending::poll) {
            self.shards_req = None;
            self.shards = Some(r.map(|v| problem_shards(&raw(&v))));
        }
        if let Some(r) = self.explain_req.as_ref().and_then(Pending::poll) {
            self.explain_req = None;
            if let Some((_, slot)) = &mut self.explain {
                *slot = Some(r.map(|v| raw(&v)));
            }
        }
        // Nothing to show but the reason: the cards stayed on "…" and "loading" for ever.
        if let (None, Some(e)) = (&self.health, self.health_err.clone()) {
            if self.retry_card(ui, p, &e, self.health_req.is_some()) {
                self.reload(ctx);
            }
            ui.add_space(14.0);
            egui::ScrollArea::vertical().id_salt("es-cl-err").auto_shrink(false).show(ui, |ui| self.server_ui(ui, p));
            return;
        }
        let mut explain_click: Option<ShardRow> = None;
        // Both ways: in a narrow window the node grid scrolls sideways instead of being cut off.
        egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
            // The width of the page, read before anything wider than it (a table) is drawn.
            let page_w = ui.available_width();
            let narrow = page_w < 820.0;
            // Health: the status, what it means and the share of active shards.
            let hc = health_color(p, &st);
            egui::Frame::new().fill(hc.gamma_multiply(0.08)).stroke(Stroke::new(1.0, hc.gamma_multiply(0.45))).corner_radius(10).inner_margin(egui::Margin::symmetric(16, 12)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(t("SỨC KHOẺ CLUSTER")).size(11.0).family(crate::theme::semibold()).color(p.fg3));
                        // The dot beside the status, on its line.
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
                            ui.painter().circle_filled(r.center(), 6.0, hc);
                            ui.label(RichText::new(if st.is_empty() { "…".to_string() } else { st.to_uppercase() }).size(22.0).family(crate::theme::bold()).color(hc));
                        });
                    });
                    ui.add_space(12.0);
                    ui.vertical(|ui| {
                        ui.add_space(4.0);
                        ui.add(egui::Label::new(RichText::new(health_text(&st)).color(p.fg)).wrap());
                        if self.health.is_some() {
                            let pct = h["active_shards_percent_as_number"].as_f64().unwrap_or(0.0);
                            ui.label(RichText::new(crate::i18n::tf(format!("{pct:.1}% shard đang hoạt động · {} task đang chờ", num(&h["number_of_pending_tasks"])))).size(12.0).color(p.fg2));
                        }
                        // The usual reason on a small cluster, and what to do about it.
                        if st == "yellow" && unassigned > 0 && num(&h["number_of_data_nodes"]) == 1 {
                            ui.add(egui::Label::new(RichText::new(t("Cluster chỉ có 1 node dữ liệu nên replica không có chỗ để gán: thêm node, hoặc đặt số replica về 0 trong Settings của index.")).size(12.0).color(p.fg2)).wrap());
                        }
                    });
                });
            });
            ui.add_space(10.0);
            // The cards share the width: a wrapped row does not wrap frames, the last ones were cut off.
            // "…" until the numbers are in, not 0.
            let hn = |v: String| if self.health.is_some() { v } else { "…".into() };
            // "—" when they could not be read (no right to the statistics).
            let sn = |v: String| if self.stats.is_some() { v } else if self.stats_req.is_some() { "…".into() } else { "—".into() };
            let sub = |have: bool, v: String| if have { v } else { String::new() };
            let (hh, sh) = (self.health.is_some(), self.stats.is_some());
            let heap_used = num(&s["nodes"]["jvm"]["mem"]["heap_used_in_bytes"]);
            let heap_max = num(&s["nodes"]["jvm"]["mem"]["heap_max_in_bytes"]).max(1);
            let docs = num(&s["indices"]["docs"]["count"]);
            let bytes = num(&s["indices"]["store"]["size_in_bytes"]);
            let cards: [(&str, String, String); 5] = [
                (t("Node"), hn(num(&h["number_of_nodes"]).to_string()), sub(hh, crate::i18n::tf(format!("{} node dữ liệu", num(&h["number_of_data_nodes"]))))),
                (t("Số index"), sn(num(&s["indices"]["count"]).to_string()), sub(sh, crate::i18n::tf(format!("{} shard", num(&s["indices"]["shards"]["total"]))))),
                (t("Số document"), sn(group(docs)), sub(sh, crate::i18n::tf(format!("{} đã xoá", group(num(&s["indices"]["docs"]["deleted"])))))),
                (t("Dung lượng"), sn(size(bytes)), sub(sh && docs > 0, crate::i18n::tf(format!("~{} mỗi document", size(bytes / docs.max(1)))))),
                ("JVM heap", sn(format!("{:.0}%", heap_used as f64 * 100.0 / heap_max as f64)), sub(sh, format!("{} / {}", size(heap_used), size(heap_max)))),
            ];
            let (per, cw) = card_grid(page_w, cards.len(), 160.0);
            for row in cards.chunks(per) {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    // A last row with fewer cards is filled too.
                    let cw = if row.len() < per { card_grid(page_w, row.len(), 160.0).1 } else { cw };
                    for (title, value, sub) in row {
                        card(ui, p, cw, title, value, sub);
                    }
                });
                ui.add_space(5.0);
            }
            // Shard allocation: a bar of the states, then the shards that are not started.
            ui.add_space(14.0);
            ui.label(RichText::new(t("PHÂN BỔ SHARD")).size(11.0).family(crate::theme::semibold()).color(p.fg3));
            ui.add_space(4.0);
            let (green, yellow, red) = (health_color(p, "green"), health_color(p, "yellow"), health_color(p, "red"));
            let w = page_w.min(720.0);
            stacked_bar(ui, p, &[(active.saturating_sub(reloc), green), (reloc, p.accent), (init, yellow), (unassigned, red)], w);
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 16.0;
                for (label, n, c) in [
                    (t("Chính"), num(&h["active_primary_shards"]), p.fg2),
                    (t("Hoạt động"), active, green),
                    (t("Đang chuyển"), reloc, p.accent),
                    (t("Đang khởi tạo"), init, yellow),
                    (t("Chưa gán"), unassigned, red),
                ] {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        let (r, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                        ui.painter().circle_filled(r.center(), 4.0, c);
                        ui.label(RichText::new(label).size(12.0).color(p.fg2));
                        ui.label(RichText::new(n.to_string()).size(12.0).family(crate::theme::semibold()).color(if n > 0 && c != p.fg2 && c != green { c } else { p.fg }));
                    });
                }
            });
            if init + reloc + unassigned > 0 {
                ui.add_space(6.0);
                match &self.shards {
                    None => kit::skeleton(ui, p, 3),
                    Some(Err(e)) => error_card(ui, p, e),
                    Some(Ok(rows)) if rows.is_empty() => {
                        ui.label(RichText::new(t("Không còn shard nào chưa sẵn sàng (nhấn F5 để tải lại).")).size(12.0).color(p.fg3));
                    }
                    Some(Ok(rows)) => {
                        // Narrow: the shard and its kind in one column, the button as an icon.
                        let mut heads = vec![t("Index"), "Shard"];
                        if !narrow {
                            heads.push(t("Loại"));
                        }
                        heads.extend([t("Trạng thái"), t("Lý do"), ""]);
                        egui::Grid::new(("es-shards", narrow)).striped(true).num_columns(heads.len()).spacing([if narrow { 12.0 } else { 18.0 }, 6.0]).show(ui, |ui| {
                            for c in heads {
                                ui.label(RichText::new(c.to_uppercase()).size(11.0).family(crate::theme::semibold()).color(p.fg3));
                            }
                            ui.end_row();
                            let mono = egui::FontId::monospace(12.0);
                            for r in rows.iter().take(50) {
                                let shown = elide_font(ui, &r.index, if narrow { 140.0 } else { 320.0 }, &mono);
                                ui.label(RichText::new(shown).font(mono.clone())).on_hover_text(&r.index);
                                let kind = if r.primary { t("chính") } else { "replica" };
                                if narrow {
                                    ui.label(RichText::new(format!("{} · {kind}", r.shard)).size(12.0));
                                } else {
                                    ui.label(RichText::new(r.shard.to_string()).size(12.0));
                                    ui.label(RichText::new(kind).size(12.0));
                                }
                                pill(ui, &r.state, if r.state == "UNASSIGNED" { if r.primary { red } else { yellow } } else { p.accent });
                                let readable = unassigned_reason(&r.reason);
                                let why = if readable.is_empty() { r.reason.as_str() } else { readable };
                                let shown = if narrow { kit::elide(ui, why, 120.0, 12.0) } else { why.to_string() };
                                let lr = ui.label(RichText::new(shown.as_str()).size(12.0).color(p.fg2));
                                if !r.reason.is_empty() {
                                    lr.on_hover_text(if shown != why { format!("{why}\n{}", r.reason) } else { r.reason.clone() });
                                }
                                let busy = self.explain.as_ref().is_some_and(|(x, _)| x == r) && self.explain_req.is_some();
                                let tip = t("Hỏi cluster vì sao shard này chưa được gán (GET /_cluster/allocation/explain, chỉ đọc)");
                                ui.horizontal(|ui| {
                                    // The rows reach the edge of the page, as the cards above.
                                    ui.set_min_width(ui.available_width().max(0.0));
                                    if busy {
                                        kit::spinner(ui, 14.0, p.accent).on_hover_text(crate::i18n::t("Đang tải…"));
                                    } else if (if narrow { kit::icon_btn(ui, p, "help", tip) } else { kit::btn(ui, p, "", t("Giải thích")).on_hover_text(tip) }).clicked() {
                                        explain_click = Some(r.clone());
                                    }
                                });
                                ui.end_row();
                            }
                        });
                        if rows.len() > 50 {
                            ui.label(RichText::new(crate::i18n::tf(format!("… và {} shard nữa", rows.len() - 50))).size(12.0).color(p.fg3));
                        }
                    }
                }
                self.explain_ui(ui, p);
            }
            // Nodes: roles, heap, CPU and disk.
            let nodes = self.nodes.as_ref().and_then(Value::as_array).cloned().unwrap_or_default();
            if !nodes.is_empty() {
                ui.add_space(14.0);
                ui.label(RichText::new(t("NODE")).size(11.0).family(crate::theme::semibold()).color(p.fg3));
                ui.add_space(4.0);
                // The roles take the room left; narrow, they and the version are on the Node view.
                let name_w = if narrow { 150.0 } else { 200.0 };
                let bar_w = if narrow { ((page_w - name_w - 54.0) / 3.0).clamp(70.0, 130.0) } else { 130.0 };
                let roles_w = (page_w - 730.0).clamp(80.0, 330.0);
                let mut heads = vec![t("Tên")];
                if !narrow {
                    heads.push(t("Vai trò"));
                }
                heads.extend(["Heap", "CPU", t("Đĩa")]);
                if !narrow {
                    heads.push(t("Phiên bản"));
                }
                egui::Grid::new(("es-cl-nodes", narrow)).striped(true).num_columns(heads.len()).spacing([18.0, 6.0]).show(ui, |ui| {
                    for c in heads {
                        ui.label(RichText::new(c.to_uppercase()).size(11.0).family(crate::theme::semibold()).color(p.fg3));
                    }
                    ui.end_row();
                    for n in &nodes {
                        ui.horizontal(|ui| node_name(ui, p, n, name_w));
                        if !narrow {
                            node_roles(ui, p, n["node.role"].as_str().unwrap_or(""), roles_w);
                        }
                        for k in ["heap.percent", "cpu", "disk.used_percent"] {
                            meter(ui, p, node_pct(n, k), bar_w, true);
                        }
                        if !narrow {
                            ui.label(RichText::new(n["version"].as_str().unwrap_or("")).size(12.0).color(p.fg2));
                        }
                        ui.end_row();
                    }
                });
            }
            ui.add_space(14.0);
            self.server_ui(ui, p);
        });
        if let Some(r) = explain_click {
            self.explain_req = Some(es(ctx, &self.conn, "GET", "/_cluster/allocation/explain", Some(&explain_body(&r).to_string())));
            self.explain = Some((r, None));
        }
    }

    /// The error that kept a page from loading, with a button to try again (true when clicked).
    fn retry_card(&self, ui: &mut egui::Ui, p: &Palette, e: &str, busy: bool) -> bool {
        error_card(ui, p, e);
        ui.add_space(8.0);
        ui.add_enabled(!busy, |ui: &mut egui::Ui| kit::btn(ui, p, "refresh", crate::i18n::t("Thử lại"))).clicked()
    }

    /// What the cluster says about itself (GET /).
    fn server_ui(&self, ui: &mut egui::Ui, p: &Palette) {
        let t = crate::i18n::t;
        let Some(i) = &self.info else { return };
        ui.label(RichText::new(t("MÁY CHỦ")).size(11.0).family(crate::theme::semibold()).color(p.fg3));
        egui::Grid::new("es-info").num_columns(2).spacing([24.0, 6.0]).show(ui, |ui| {
            for (label, v) in [
                ("Cluster", i["cluster_name"].as_str().unwrap_or("")),
                ("Cluster UUID", i["cluster_uuid"].as_str().unwrap_or("")),
                ("Node", i["name"].as_str().unwrap_or("")),
                (t("Phiên bản"), i["version"]["number"].as_str().unwrap_or("")),
                ("Lucene", i["version"]["lucene_version"].as_str().unwrap_or("")),
                ("Build", i["version"]["build_type"].as_str().unwrap_or("")),
            ] {
                ui.label(RichText::new(label).color(p.fg2));
                ui.label(RichText::new(v).monospace());
                ui.end_row();
            }
        });
    }

    /// The allocation explanation of the shard clicked: decision, reason, the deciders that said no.
    fn explain_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let t = crate::i18n::t;
        let Some((shard, res)) = &self.explain else { return };
        let mut close = false;
        ui.add_space(8.0);
        egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(egui::Margin::symmetric(14, 10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(t("Giải thích phân bổ")).family(crate::theme::semibold()));
                ui.label(RichText::new(format!("{} [{}] {}", shard.index, shard.shard, if shard.primary { t("chính") } else { "replica" })).monospace().size(12.0).color(p.fg3));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if kit::icon_btn(ui, p, "x", t("Đóng")).clicked() {
                        close = true;
                    }
                    if let Some(Ok(v)) = res {
                        if kit::icon_btn(ui, p, "copy", t("Sao chép JSON")).clicked() {
                            ui.ctx().copy_text(serde_json::to_string_pretty(v).unwrap_or_default());
                        }
                    }
                });
            });
            ui.add_space(4.0);
            match res {
                None => {
                    kit::loading(ui, p, t("Đang hỏi cluster…"));
                    // Under a long shard table it opened out of sight.
                    ui.scroll_to_cursor(None);
                }
                Some(Err(e)) => error_card(ui, p, e),
                Some(Ok(v)) => {
                    let sum = explain_summary(v);
                    ui.horizontal_wrapped(|ui| {
                        if !sum.decision.is_empty() {
                            let c = match sum.decision.as_str() {
                                "yes" => health_color(p, "green"),
                                "throttled" | "awaiting_info" | "allocation_delayed" => health_color(p, "yellow"),
                                _ => health_color(p, "red"),
                            };
                            pill(ui, &sum.decision, c);
                        }
                        ui.add(egui::Label::new(RichText::new(&sum.explanation).color(p.fg)).wrap());
                    });
                    if !sum.unassigned.is_empty() {
                        ui.add_space(2.0);
                        ui.add(egui::Label::new(RichText::new(&sum.unassigned).size(12.0).color(p.fg2)).wrap());
                    }
                    if !sum.deciders.is_empty() {
                        ui.add_space(6.0);
                        ui.label(RichText::new(t("VÌ SAO KHÔNG GÁN ĐƯỢC")).size(11.0).family(crate::theme::semibold()).color(p.fg3));
                        for (text, nodes) in sum.deciders.iter().take(12) {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new("•").color(health_color(p, "red")));
                                ui.add(egui::Label::new(RichText::new(text).size(12.5).color(p.fg)).wrap());
                            });
                            ui.label(RichText::new(format!("    {}", nodes.join(", "))).size(11.5).color(p.fg3));
                        }
                    }
                }
            }
        });
        if close {
            self.explain = None;
            self.explain_req = None;
        }
    }

    fn nodes_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let t = crate::i18n::t;
        if self.nodes.is_none() && self.nodes_req.is_some() {
            kit::skeleton(ui, p, 4);
            return;
        }
        if let (None, Some(e)) = (&self.nodes, self.nodes_err.clone()) {
            if self.retry_card(ui, p, &e, false) {
                self.reload(ui.ctx());
            }
            return;
        }
        let nodes = self.nodes.as_ref().and_then(Value::as_array).cloned().unwrap_or_default();
        if nodes.is_empty() {
            kit::empty_state(ui, p, "server", t("Chưa có thông tin node"), t("Nhấn F5 để tải lại."), |_| {});
            return;
        }
        // The columns that fit, the name taking the room left; wider ones (dragged) scroll sideways.
        let w = ui.available_width();
        let cols = fit_cols(NODE_COLS, w);
        let relayout = self.node_cols != (w, cols.len());
        self.node_cols = (w, cols.len());
        egui::ScrollArea::horizontal().id_salt("es-nodes-h").show(ui, |ui| {
            let mut tb = TableBuilder::new(ui).id_salt("es-nodes").striped(true).resizable(true).cell_layout(egui::Layout::left_to_right(egui::Align::Center));
            for (k, cw) in &cols {
                tb = tb.column(if *k == "name" { Column::remainder().at_least(100.0).clip(true) } else { Column::initial(*cw).at_least(40.0).clip(true) });
            }
            if relayout {
                tb.reset();
            }
            tb.header(26.0, |mut h| {
                for (k, _) in &cols {
                    let c = match *k {
                        "name" => t("Tên"),
                        "ip" => "IP",
                        "roles" => t("Vai trò"),
                        "heap.percent" => "Heap",
                        "ram.percent" => "RAM",
                        "disk.used_percent" => t("Đĩa"),
                        "cpu" => "CPU",
                        "load_1m" => "Load 1m",
                        _ => t("Phiên bản"),
                    };
                    h.col(|ui| {
                        ui.add(egui::Label::new(RichText::new(c).family(crate::theme::semibold()).color(p.fg2)).truncate());
                    });
                }
            })
            .body(|body| {
                body.rows(30.0, nodes.len(), |mut row| {
                    let n = &nodes[row.index()];
                    let s = |k: &str| n[k].as_str().unwrap_or("");
                    for (k, _) in &cols {
                        row.col(|ui| {
                            let w = ui.available_width();
                            match *k {
                                "name" => node_name(ui, p, n, w),
                                "ip" => {
                                    ui.add(egui::Label::new(RichText::new(s("ip")).monospace().size(12.0)).truncate());
                                }
                                "roles" => node_roles(ui, p, s("node.role"), w),
                                "load_1m" => {
                                    ui.label(s("load_1m"));
                                }
                                "version" => {
                                    ui.label(RichText::new(s("version")).color(p.fg2));
                                }
                                k => meter(ui, p, node_pct(n, k), w.max(50.0), k != "ram.percent"),
                            }
                        });
                    }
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
        let all: Vec<Value> = self.indices.as_ref().and_then(Value::as_array).cloned().unwrap_or_default();
        let list = index_rows(&all, &self.idx_filter, self.show_hidden, self.idx_health, &aliases, &self.idx_sort);
        if self.demo == "selected" && !list.is_empty() {
            self.demo = "";
            self.selected = list.iter().take(2).filter_map(|i| i["index"].as_str().map(str::to_string)).collect();
        }
        if let ("mapping" | "settings" | "compare" | "delete", [a, b, ..]) = (self.demo, list.as_slice()) {
            let (a, b) = (a["index"].as_str().unwrap_or("").to_string(), b["index"].as_str().unwrap_or("").to_string());
            match std::mem::take(&mut self.demo) {
                "mapping" => self.map_req = Some((a.clone(), es(ctx, &self.conn, "GET", &format!("/{a}/_mapping"), None))),
                "settings" => self.set_req = Some((a.clone(), es(ctx, &self.conn, "GET", &format!("/{a}/_settings?include_defaults=true"), None))),
                "compare" => self.compare_start(ctx, &a, &b),
                _ => self.modal = Some(confirm_modal(crate::i18n::tf(format!("Xoá index {a} cùng mọi document của nó? Không hoàn tác được.")), crate::i18n::t("Xoá"), "DELETE", format!("/{a}"), Some(a))),
            }
        }
        // Narrow: the actions get a row of their own (in one row they would be drawn over the
        // filters). The totals take the room left beside the actions, cut with "…".
        let full = ui.available_width();
        let narrow = full < 960.0;
        let rtl = egui::Layout::right_to_left(egui::Align::Center);
        let filters = |this: &mut Self, ui: &mut egui::Ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            crate::icons::show(ui, "search", 14.0, p.fg3);
            ui.add(field(egui::TextEdit::singleline(&mut this.idx_filter).align(egui::Align2::LEFT_CENTER)).hint_text(crate::i18n::t("Lọc index hoặc alias…")).desired_width((full - 385.0).clamp(130.0, 240.0)));
            kit::seg(ui, p, &mut this.idx_health, &[(HealthF::All, crate::i18n::t("Tất cả")), (HealthF::Green, "green"), (HealthF::Yellow, "yellow"), (HealthF::Red, "red")]);
            ui.checkbox(&mut this.show_hidden, crate::i18n::t("Hiện index ẩn (.)"));
        };
        // What the shown indices hold together.
        let (docs, bytes) = index_totals(&list);
        let totals = format!("{} {}", crate::i18n::tf(format!("{} / {} index", list.len(), all.len())), crate::i18n::tf(format!("· {} document · {}", group(docs), size(bytes))));
        let actions = |this: &mut Self, ui: &mut egui::Ui| {
            ui.with_layout(rtl, |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                this.indices_actions(ui, p, ctx, &all, &list, &aliases);
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let tip = format!("{totals}\n{}", crate::i18n::t("Tổng của các index đang hiện (dung lượng gồm cả replica)"));
                    // Whole parts only: "44 358 632 d…" says nothing.
                    let short = crate::i18n::tf(format!("{} / {} index", list.len(), all.len()));
                    let fits = ui.painter().layout_no_wrap(totals.clone(), egui::FontId::proportional(12.0), p.fg3).size().x <= ui.available_width();
                    ui.add(egui::Label::new(RichText::new(if fits { totals.as_str() } else { short.as_str() }).size(12.0).color(p.fg3)).truncate()).on_hover_text(tip);
                });
            });
        };
        if narrow {
            ui.horizontal_wrapped(|ui| filters(self, ui));
            ui.horizontal(|ui| actions(self, ui));
        } else {
            ui.horizontal(|ui| {
                filters(self, ui);
                actions(self, ui);
            });
        }
        ui.add_space(4.0);
        if self.indices.is_none() && self.indices_req.is_some() {
            kit::skeleton(ui, p, 8);
            return act;
        }
        // Not read is not empty: "no index matches" under a 403 sent the reader to the filters.
        if let (None, Some(e)) = (&self.indices, self.indices_err.clone()) {
            if self.retry_card(ui, p, &e, false) {
                self.reload(ctx);
            }
            return act;
        }
        if all.is_empty() {
            kit::empty_state(ui, p, "database", crate::i18n::t("Cluster chưa có index nào"), crate::i18n::t("Tạo index đầu tiên bằng nút + Index mới."), |_| {});
            return act;
        }
        if list.is_empty() {
            let mut clear = false;
            kit::empty_state(ui, p, "search", crate::i18n::t("Không có index nào khớp"), crate::i18n::t("Đổi bộ lọc, chọn Tất cả hoặc hiện index ẩn."), |ui| {
                if !self.idx_filter.is_empty() || self.idx_health != HealthF::All {
                    clear = kit::btn(ui, p, "x", crate::i18n::t("Xoá bộ lọc")).clicked();
                }
            });
            if clear {
                self.idx_filter.clear();
                self.idx_health = HealthF::All;
            }
            return act;
        }
        let title = |k: &str| match k {
            "health" => crate::i18n::t("Sức khoẻ"),
            "index" => "Index",
            "status" => crate::i18n::t("Trạng thái"),
            "docs.count" => "Docs",
            "store.size" => crate::i18n::t("Dung lượng"),
            "pri" => "Pri",
            "rep" => "Rep",
            "creation.date.string" => crate::i18n::t("Ngày tạo"),
            "aliases" => "Alias",
            _ => "",
        };
        // The columns that fit: the actions at the end were past the right edge. The name takes
        // the room left; what is dropped is in its tooltip.
        let w = ui.available_width();
        let cols = fit_cols(IDX_COLS, w);
        let relayout = self.idx_cols != (w, cols.len());
        self.idx_cols = (w, cols.len());
        let right = egui::Layout::right_to_left(egui::Align::Center);
        let mut sort_click: Option<String> = None;
        let mut menu_run: Option<(String, String, String, Option<String>, bool)> = None;
        let mut open_index: Option<String> = None;
        let mut search_in: Option<String> = None;
        // The header's box selects (or clears) every index shown by the filters.
        let shown: Vec<String> = list.iter().filter_map(|i| i["index"].as_str().map(str::to_string)).collect();
        let picked = shown.iter().filter(|n| self.selected.contains(*n)).count();
        let mut select_all: Option<bool> = None;
        // Columns dragged wider than the page scroll sideways.
        egui::ScrollArea::horizontal().id_salt("es-indices-h").show(ui, |ui| {
        let mut tb = TableBuilder::new(ui).id_salt("es-indices").striped(true).resizable(true).cell_layout(egui::Layout::left_to_right(egui::Align::Center));
        for (k, cw) in &cols {
            tb = tb.column(match *k {
                "" | "menu" => Column::exact(*cw),
                "index" => Column::remainder().at_least(100.0).clip(true),
                _ => Column::initial(*cw).at_least(30.0).clip(true),
            });
        }
        if relayout {
            tb.reset();
        }
        tb.header(26.0, |mut h| {
                for &(k, _) in &cols {
                    h.col(|ui| {
                        if k.is_empty() {
                            let mut all_on = picked > 0 && picked == shown.len();
                            let tip = if all_on { crate::i18n::t("Bỏ chọn các index đang hiện") } else { crate::i18n::t("Chọn mọi index đang hiện") };
                            let r = ui.add(egui::Checkbox::new(&mut all_on, "").indeterminate(picked > 0 && picked < shown.len())).on_hover_text(tip);
                            if r.changed() {
                                select_all = Some(picked < shown.len());
                            }
                            return;
                        }
                        if k == "menu" {
                            return;
                        }
                        let arrow = if self.idx_sort.0 == k { if self.idx_sort.1 { " ▼" } else { " ▲" } } else { "" };
                        let head = egui::Label::new(RichText::new(format!("{}{arrow}", title(k))).family(crate::theme::semibold()).color(p.fg2)).truncate();
                        if k == "aliases" {
                            ui.add(head);
                            return;
                        }
                        // Numbers read from the right, under a header on the right.
                        let click = |ui: &mut egui::Ui| ui.add(head.sense(egui::Sense::click())).on_hover_text(crate::i18n::t("Nhấp: sắp xếp theo cột này")).on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
                        let hit = if matches!(k, "docs.count" | "store.size" | "pri" | "rep") { ui.with_layout(right, click).inner } else { click(ui) };
                        if hit {
                            sort_click = Some(k.to_string());
                        }
                    });
                }
            })
            .body(|body| {
                body.rows(30.0, list.len(), |mut row| {
                    let i = &list[row.index()];
                    let name = i["index"].as_str().unwrap_or("").to_string();
                    row.set_selected(self.selected.contains(&name));
                    let closed = i["status"].as_str() == Some("close");
                    // A closed index does not say what it holds: "—", not 0.
                    let known = |k: &str, text: String| if i[k].is_null() { "—".to_string() } else { text };
                    let status = i["status"].as_str().unwrap_or("");
                    let created = i["creation.date.string"].as_str().unwrap_or("");
                    for &(k, _) in &cols {
                    row.col(|ui| match k {
                    "" => {
                        let mut on = self.selected.contains(&name);
                        if ui.checkbox(&mut on, "").changed() {
                            if on {
                                self.selected.insert(name.clone());
                            } else {
                                self.selected.remove(&name);
                            }
                        }
                    }
                    "health" => {
                        let h = i["health"].as_str().unwrap_or("");
                        if !h.is_empty() {
                            pill(ui, h, health_color(p, h));
                        }
                    }
                    "index" => {
                        let r = ui.add(egui::Label::new(RichText::new(&name).family(crate::theme::semibold()).color(if closed { p.fg3 } else { p.accent })).truncate().sense(egui::Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand);
                        if r.clicked() {
                            search_in = Some(name.clone());
                        }
                        // The column cuts long names: the whole name is in the tooltip, with the columns left out.
                        let mut tip = format!("{name}\n{}", i["uuid"].as_str().unwrap_or(""));
                        for &(k, _, _) in IDX_COLS.iter().filter(|c| !cols.iter().any(|x| x.0 == c.0)) {
                            let v = match k {
                                "store.size" => known(k, size(num(&i[k]))),
                                "creation.date.string" => local_text(created),
                                "aliases" => aliases.get(&name).map(|a| a.join(", ")).unwrap_or_default(),
                                _ => i[k].as_str().unwrap_or("").to_string(),
                            };
                            if !v.is_empty() {
                                tip.push_str(&format!("\n{}: {v}", title(k)));
                            }
                        }
                        r.on_hover_text(crate::i18n::tf(format!("{tip}\nNhấp: tìm document")));
                    }
                    "status" => {
                        ui.label(RichText::new(status).color(if closed { health_color(p, "yellow") } else { p.fg2 }));
                    }
                    "docs.count" => {
                        ui.with_layout(right, |ui| ui.label(known(k, group(num(&i[k])))));
                    }
                    "store.size" => {
                        ui.with_layout(right, |ui| ui.label(known(k, size(num(&i[k])))));
                    }
                    "pri" | "rep" => {
                        ui.with_layout(right, |ui| ui.label(i[k].as_str().unwrap_or("")));
                    }
                    "creation.date.string" => {
                        let r = ui.add(egui::Label::new(RichText::new(local_text(created)).size(12.0).color(p.fg2)).truncate());
                        if !created.is_empty() {
                            r.on_hover_text(format!("{created} (UTC)"));
                        }
                    }
                    "aliases" => {
                        if let Some(a) = aliases.get(&name) {
                            // As many as fit, then "+N"; a single long one is cut with "…".
                            let room = ui.available_width();
                            let font = egui::FontId::proportional(11.0);
                            let names: Vec<String> = a.iter().map(|x| elide_font(ui, x, (room - if a.len() > 1 { 46.0 } else { 12.0 }).max(20.0), &font)).collect();
                            let widths: Vec<f32> = names.iter().map(|x| ui.painter().layout_no_wrap(x.clone(), font.clone(), p.fg2).size().x + 12.0).collect();
                            let n = tags_fit(&widths, 4.0, 30.0, room);
                            let r = ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                for x in names.iter().take(n) {
                                    tag(ui, p, x);
                                }
                                if names.len() > n {
                                    tag(ui, p, &format!("+{}", names.len() - n));
                                }
                            });
                            r.response.on_hover_text(a.join("\n"));
                        }
                    }
                    _ => {
                        let b = kit::icon_btn(ui, p, "chevron-down", crate::i18n::t("Thao tác"));
                        egui::Popup::menu(&b).show(|ui| {
                            ui.set_min_width(200.0);
                            if ui.button(crate::i18n::t("Tìm document")).clicked() {
                                search_in = Some(name.clone());
                                ui.close();
                            }
                            if ui.button(crate::i18n::t("Duyệt / sửa dạng bảng")).clicked() {
                                open_index = Some(name.clone());
                                ui.close();
                            }
                            ui.separator();
                            for (label, path) in [("Mapping", "_mapping"), ("Settings", "_settings"), (crate::i18n::t("Thống kê"), "_stats"), ("Segments", "_segments")] {
                                if ui.button(label).clicked() {
                                    menu_run = Some((format!("{name} · {label}"), "GET".into(), format!("/{name}/{path}"), None, true));
                                    ui.close();
                                }
                            }
                            ui.separator();
                            for (label, path) in [(crate::i18n::t("Refresh"), "_refresh"), ("Flush", "_flush"), (crate::i18n::t("Xoá cache"), "_cache/clear"), ("Force merge", "_forcemerge?max_num_segments=1")] {
                                let hit = ui.button(label).clicked();
                                if hit && path.starts_with("_forcemerge") {
                                    // Heavy on the disks and cannot be stopped: asked first.
                                    self.modal = Some(confirm_modal(crate::i18n::tf(format!("Force merge {name} về 1 segment? Thao tác này đọc / ghi đĩa nhiều, không dừng được giữa chừng và chỉ hợp với index không còn ghi.")), "Force merge", "POST", format!("/{name}/{path}"), None));
                                    ui.close();
                                } else if hit {
                                    menu_run = Some((format!("{label} {name}"), "POST".into(), format!("/{name}/{path}"), None, false));
                                    ui.close();
                                }
                            }
                            if ui.button(if closed { crate::i18n::t("Mở index") } else { crate::i18n::t("Đóng index…") }).clicked() {
                                if closed {
                                    menu_run = Some((format!("{} {name}", crate::i18n::t("Mở")), "POST".into(), format!("/{name}/_open"), None, false));
                                } else {
                                    self.modal = Some(confirm_modal(crate::i18n::tf(format!("Đóng index {name}? Index đã đóng không đọc / ghi được cho tới khi mở lại.")), crate::i18n::t("Đóng"), "POST", format!("/{name}/_close"), None));
                                }
                                ui.close();
                            }
                            if ui.button(crate::i18n::t("Thêm alias…")).clicked() {
                                self.modal = Some(Modal::Alias { index: name.clone(), alias: String::new() });
                                ui.close();
                            }
                            if ui.button(crate::i18n::t("Sao chép tên")).clicked() {
                                ui.ctx().copy_text(name.clone());
                                ui.close();
                            }
                            ui.separator();
                            if ui.button(RichText::new(crate::i18n::t("Xoá index…")).color(health_color(p, "red"))).clicked() {
                                self.modal = Some(confirm_modal(crate::i18n::tf(format!("Xoá index {name} cùng mọi document của nó? Không hoàn tác được.")), crate::i18n::t("Xoá"), "DELETE", format!("/{name}"), Some(name.clone())));
                                ui.close();
                            }
                        });
                    }
                    });
                    }
                });
            });
        });
        match select_all {
            Some(true) => self.selected.extend(shown.iter().cloned()),
            Some(false) => {
                for n in &shown {
                    self.selected.remove(n);
                }
            }
            None => {}
        }
        if let Some(k) = sort_click {
            self.idx_sort = if self.idx_sort.0 == k { (k, !self.idx_sort.1) } else { (k.clone(), matches!(k.as_str(), "docs.count" | "store.size" | "creation.date.string")) };
        }
        if let Some((label, m, path, body, show)) = menu_run {
            if let (Some(ix), true) = (path.strip_suffix("/_mapping"), show) {
                // The mapping opens as a field tree, the settings as a key tree.
                self.map_req = Some((ix.trim_start_matches('/').to_string(), es(ctx, &self.conn, "GET", &path, None)));
            } else if let (Some(ix), true) = (path.strip_suffix("/_settings"), show) {
                self.set_req = Some((ix.trim_start_matches('/').to_string(), es(ctx, &self.conn, "GET", &format!("{path}?include_defaults=true"), None)));
            } else if show || body.is_some() {
                self.run(ctx, label, &m, &path, body.as_deref(), show);
            } else {
                self.run_asked(ctx, label, &m, &path);
            }
        }
        if let Some(n) = open_index {
            act = Some(EsAct::OpenIndex(cluster.to_string(), n));
        }
        if let Some(n) = search_in {
            self.s_index = n;
            self.s_from = 0;
            self.view = View::Search;
            self.search_new(ctx);
        }
        act
    }

    /// The index list's actions, right to left: new index, copy the list, the selection's menu.
    fn indices_actions(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, all: &[Value], list: &[Value], aliases: &std::collections::HashMap<String, Vec<String>>) {
        if ui.add(kit::primary(crate::i18n::t("+ Index mới"), p).min_size(egui::vec2(0.0, 30.0))).clicked() {
            self.modal = Some(Modal::Create { name: String::new(), shards: "1".into(), replicas: "1".into(), mappings: String::new() });
        }
        if kit::icon_btn(ui, p, "copy", crate::i18n::t("Sao chép danh sách đang hiện (TSV, dán được vào Excel)")).clicked() {
            ui.ctx().copy_text(indices_tsv(list, aliases));
            kit::toast(ui.ctx(), kit::Kind::Info, crate::i18n::tf(format!("Đã sao chép {} index", list.len())));
        }
        let n = self.selected.len();
        if n > 0 {
            let sel = self.selected.iter().cloned().collect::<Vec<_>>().join(",");
            let (sd, sb) = index_totals(all.iter().filter(|i| i["index"].as_str().is_some_and(|x| self.selected.contains(x))));
            let b = kit::btn(ui, p, "chevron-down", &crate::i18n::tf(format!("{n} đã chọn")));
            let b = b.on_hover_text(crate::i18n::tf(format!("{} document · {}", group(sd), size(sb))));
            egui::Popup::menu(&b).show(|ui| {
                if ui.button(crate::i18n::t("Sao chép tên")).on_hover_text(crate::i18n::t("Tên các index đã chọn, mỗi tên một dòng")).clicked() {
                    ui.ctx().copy_text(self.selected.iter().cloned().collect::<Vec<_>>().join("\n"));
                    kit::toast(ui.ctx(), kit::Kind::Info, crate::i18n::t("Đã sao chép"));
                    ui.close();
                }
                ui.separator();
                if n == 2 {
                    let two: Vec<String> = self.selected.iter().cloned().collect();
                    if ui.button(crate::i18n::t("So sánh 2 index")).on_hover_text(crate::i18n::t("Số document, dung lượng và khác biệt mapping (chỉ đọc)")).clicked() {
                        self.compare_start(ctx, &two[0], &two[1]);
                        ui.close();
                    }
                    ui.separator();
                }
                // A closed index among the selection would fail the whole request: it is skipped.
                for (label, m, path) in [(crate::i18n::t("Refresh"), "POST", "_refresh?ignore_unavailable=true"), ("Flush", "POST", "_flush?ignore_unavailable=true"), (crate::i18n::t("Xoá cache"), "POST", "_cache/clear?ignore_unavailable=true"), ("Force merge", "POST", "_forcemerge?max_num_segments=1&ignore_unavailable=true"), (crate::i18n::t("Mở"), "POST", "_open"), (crate::i18n::t("Đóng"), "POST", "_close")] {
                    let b = ui.button(label);
                    let b = if path.contains("ignore_unavailable") { b.on_hover_text(crate::i18n::t("Index đang đóng được bỏ qua")) } else { b };
                    if b.clicked() {
                        if path.starts_with("_forcemerge") {
                            self.modal = Some(confirm_modal(crate::i18n::tf(format!("Force merge {n} index về 1 segment? Thao tác này đọc / ghi đĩa nhiều, không dừng được giữa chừng và chỉ hợp với index không còn ghi.\n\n{}", sel.replace(',', "\n"))), "Force merge", "POST", format!("/{sel}/{path}"), None));
                        } else if path == "_close" {
                            // Closed indices cannot be read or written: asked first.
                            self.modal = Some(confirm_modal(crate::i18n::tf(format!("Đóng {n} index? Index đã đóng không đọc / ghi được cho tới khi mở lại.\n\n{}", sel.replace(',', "\n"))), crate::i18n::t("Đóng"), "POST", format!("/{sel}/_close"), None));
                        } else {
                            self.run_asked(ctx, format!("{label} ({n})"), m, &format!("/{sel}/{path}"));
                        }
                        ui.close();
                    }
                }
                ui.separator();
                if ui.button(RichText::new(crate::i18n::tf(format!("Xoá {n} index…"))).color(health_color(p, "red"))).clicked() {
                    // Several indices at once: their count is typed to confirm.
                    self.modal = Some(confirm_modal(crate::i18n::tf(format!("Xoá các index này cùng mọi document của chúng? Không hoàn tác được.\n\n{}", sel.replace(',', "\n"))), crate::i18n::t("Xoá"), "DELETE", format!("/{sel}"), Some(n.to_string())));
                    ui.close();
                }
            });
            if kit::btn(ui, p, "x", "").on_hover_text(crate::i18n::t("Bỏ chọn")).clicked() {
                self.selected.clear();
            }
        }
    }

    fn search(&mut self, ctx: &egui::Context) {
        (self.s_same, self.s_tail) = (false, false);
        self.s_want = None;
        self.search_send(ctx);
    }

    fn search_send(&mut self, ctx: &egui::Context) {
        // Any search restarts the live tail's interval.
        self.s_auto_last = std::time::Instant::now();
        let idx = index_target(self.asked().0);
        // The index's fields first: they give the time field, the sort and the field list.
        if self.s_fields_stale || self.s_fields_for.as_deref() != Some(idx.as_str()) {
            if self.s_fields_req.as_ref().is_none_or(|(i, _)| *i != idx) {
                let path = if idx == "_all" { "/_mapping".to_string() } else { format!("/{idx}/_mapping") };
                self.s_fields_req = Some((idx.clone(), es(ctx, &self.conn, "GET", &path, None)));
            }
            self.s_after_map = true;
            // The answer of an older search would be shown as this one's until the fields are in.
            self.s_req = None;
            return;
        }
        // A saved search opened: the time field it was saved with, else the usual one.
        if let Some((_, want)) = self.s_time_open.take().filter(|(i, _)| *i == idx) {
            let time = time_field(&self.s_fields, &want);
            if let TimeSel::Field(f) = &want {
                if time.as_ref() != Some(f) {
                    kit::toast(ctx, kit::Kind::Info, crate::i18n::tf(format!("Trường thời gian đã lưu {f} không còn trong index này")));
                }
            }
            if time != self.s_time {
                self.s_sort = time.clone().map(|t| (t, true));
                self.s_time = time;
            }
        }
        match self.search_request() {
            Ok((idx, body)) => {
                self.s_req = Some(es(ctx, &self.conn, "POST", &format!("/{idx}/_search"), Some(&body.to_string())));
                self.s_sent = self.asked().0.trim().to_string();
                if std::mem::take(&mut self.s_hist_want) {
                    self.hist_fetch(ctx, &idx, &body);
                }
            }
            // A search still on its way was for another query: its answer is not this one's.
            Err(e) => {
                self.s_err = Some(e);
                (self.s_req, self.s_hist_req, self.s_hist_want) = (None, None, false);
            }
        }
    }

    /// The index, query and size of the last search asked for; before any, the boxes.
    fn asked(&self) -> (&str, &str, &str) {
        self.s_asked.as_ref().map_or((&self.s_index, &self.s_query, &self.s_size), |a| (&a.index, &a.query, &a.size))
    }

    /// The page shown, searched again (F5, after a change): the open document stays open.
    fn search_same(&mut self, ctx: &egui::Context) {
        (self.s_same, self.s_tail) = (true, false);
        self.search_send(ctx);
    }

    /// The hits one page steps by: the size a JSON body asks for, else the size box.
    fn page_step(&self) -> u64 {
        let (_, query, size) = self.asked();
        own_size(query).unwrap_or_else(|| size.trim().parse().unwrap_or(50)).max(1)
    }

    /// The date math of the chosen range; empty for all time and for an exact span.
    fn since(&self) -> &'static str {
        if self.s_span.is_some() { "" } else { RANGES.get(self.s_range).map_or("", |r| r.1) }
    }

    /// The index and the `_search` body of the page shown (time range, sort, page), as
    /// `search` sends it; also what Discover copies as cURL or opens in the console.
    fn search_request(&self) -> Result<(String, Value), String> {
        let (index, query, size) = self.asked();
        let idx = index_target(index);
        let size = page_size(self.s_from, size.trim().parse().unwrap_or(50));
        let since = Some(self.since()).filter(|s| !s.is_empty());
        let sort = self.s_sort.as_ref().map(|(f, d)| {
            let (f, ty) = sort_field(&self.s_fields, f);
            (f, *d, ty)
        });
        search_body(query, self.s_time.as_deref(), since, sort.as_ref().map(|(f, d, t)| (f.as_str(), *d, t.as_str())), self.s_from, size).map(|mut b| {
            if let (Some(t), Some(span)) = (&self.s_time, self.s_span) {
                add_span(&mut b, t, span);
            }
            (idx, b)
        })
    }

    /// A search the user asked for (button, Enter, an index, a filter, a time range): it also
    /// redraws the histogram and takes the boxes as they are now. Paging and sorting call `search`
    /// alone.
    fn search_new(&mut self, ctx: &egui::Context) {
        self.s_asked = Some(Asked { index: self.s_index.clone(), query: self.s_query.clone(), size: self.s_size.clone() });
        self.s_from = 0;
        self.s_hist_want = true;
        self.search(ctx);
    }

    /// Asks for the histogram of hits over time of a search body (read-only, size 0), when shown
    /// and the index has a time field.
    fn hist_fetch(&mut self, ctx: &egui::Context, idx: &str, body: &Value) {
        let Some(time) = self.s_time.clone().filter(|_| self.s_hist_on) else {
            self.s_hist = None;
            self.s_hist_req = None;
            return;
        };
        let since = self.since();
        self.s_hist_req = Some(es(ctx, &self.conn, "POST", &format!("/{idx}/_search"), Some(&hist_body(body, &time, since).to_string())));
    }

    /// The histogram of the current search, without searching again (the histogram turned on).
    fn hist_refresh(&mut self, ctx: &egui::Context) {
        let (index, query, _) = self.asked();
        let idx = index_target(index);
        let since = Some(self.since()).filter(|s| !s.is_empty());
        if let Ok(mut body) = search_body(query, self.s_time.as_deref(), since, None, 0, 0) {
            if let (Some(t), Some(span)) = (&self.s_time, self.s_span) {
                add_span(&mut body, t, span);
            }
            self.hist_fetch(ctx, &idx, &body);
        }
    }

    /// Opens the comparison of two indices and asks for both mappings in one read-only GET.
    fn compare_start(&mut self, ctx: &egui::Context, a: &str, b: &str) {
        self.cmp_req = Some((a.to_string(), b.to_string(), es(ctx, &self.conn, "GET", &format!("/{a},{b}/_mapping"), None)));
        self.modal = Some(Modal::Compare { a: a.to_string(), b: b.to_string(), rows: None, only_diff: true, filter: String::new() });
    }

    /// Saves the view preferences of this connection; a failure is a toast.
    fn prefs_save(&mut self, ctx: &egui::Context) {
        if self.unread.prefs.is_some() {
            self.retry_load();
        }
        let res = match &self.unread.prefs {
            Some(e) => Err(e.clone()),
            None => conn_write(prefs_path(), &self.conn, prefs_json(&EsPrefs { auto_secs: self.auto_secs, hist: self.s_hist_on })),
        };
        if let Err(e) = res {
            kit::toast(ctx, kit::Kind::Error, crate::i18n::tf(format!("Không ghi được tệp: {e}")));
        }
    }

    /// The histogram of hits over time: one bar per bucket, the count and time on hover.
    /// Dragging over bars (or clicking one) returns the span they cover.
    fn hist_ui(&mut self, ui: &mut egui::Ui, p: &Palette) -> Option<(i64, i64)> {
        let t = crate::i18n::t;
        let h = match &self.s_hist {
            None if self.s_hist_req.is_some() => {
                ui.horizontal(|ui| {
                    kit::spinner(ui, 14.0, p.accent).on_hover_text(crate::i18n::t("Đang tải…"));
                    ui.label(RichText::new(t("Đang vẽ biểu đồ theo thời gian…")).size(12.0).color(p.fg3));
                });
                return None;
            }
            None => return None,
            Some(Err(e)) => {
                let first = e.lines().next().unwrap_or("");
                ui.label(RichText::new(crate::i18n::tf(format!("Không vẽ được biểu đồ: {first}"))).size(12.0).color(health_color(p, "red"))).on_hover_text(e.as_str());
                return None;
            }
            Some(Ok(h)) => h.clone(),
        };
        let total: u64 = h.buckets.iter().map(|b| b.1).sum();
        // In a short window the histogram gives way to the documents.
        let short = ui.available_height() < 380.0;
        let span = match (h.buckets.first(), h.buckets.last()) {
            (Some(a), Some(b)) => b.0 - a.0,
            _ => 0,
        };
        ui.horizontal(|ui| {
            ui.label(RichText::new(t("THEO THỜI GIAN")).size(11.0).family(crate::theme::semibold()).color(p.fg3));
            let mut about = crate::i18n::tf(format!("{} document · {} cột", group(total), h.buckets.len()));
            let iv = hist_interval(self.since()).map_or(h.interval.as_str(), |x| x.1);
            if !iv.is_empty() {
                about.push_str(&format!(" · {}", crate::i18n::tf(format!("mỗi cột {iv}"))));
            }
            // A short window: the ends of the time axis here, not on a row of their own.
            if let (true, Some(a), Some(b)) = (short, h.buckets.first(), h.buckets.last()) {
                about.push_str(&format!(" · {} – {}", hist_time(a.0, span), hist_time(b.0, span)));
            }
            ui.add(egui::Label::new(RichText::new(about).size(11.5).color(p.fg3)).truncate());
            if self.s_hist_req.is_some() {
                kit::spinner(ui, 14.0, p.accent).on_hover_text(crate::i18n::t("Đang tải…"));
            }
        });
        if h.buckets.is_empty() {
            ui.label(RichText::new(t("Không có document nào trong khoảng thời gian này.")).size(12.0).color(p.fg3));
            ui.add_space(4.0);
            return None;
        }
        let w = ui.available_width();
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, if short { 32.0 } else { 64.0 }), egui::Sense::click_and_drag());
        let painter = ui.painter_at(rect.expand(1.0));
        painter.line_segment([rect.left_bottom(), rect.right_bottom()], Stroke::new(1.0, p.border));
        let max = h.buckets.iter().map(|b| b.1).max().unwrap_or(0).max(1) as f32;
        let n = h.buckets.len() as f32;
        let bw = rect.width() / n;
        let hover_i = resp.hover_pos().map(|pos| (((pos.x - rect.left()) / bw).floor().max(0.0) as usize).min(h.buckets.len() - 1));
        // Drag over bars, or click one, to look at that span only (Kibana's brush).
        let at = |x: f32| (((x - rect.left()) / bw).floor().max(0.0) as usize).min(h.buckets.len() - 1);
        let mut picked: Option<(i64, i64)> = None;
        if let (true, Some(pos)) = (resp.dragged(), resp.interact_pointer_pos()) {
            let i = at(pos.x);
            self.s_brush = Some((self.s_brush.map_or(i, |b| b.0), i));
        }
        if resp.drag_stopped() {
            picked = self.s_brush.take().and_then(|(a, b)| zoom_span(&h.buckets, a, b, self.s_span));
        } else if resp.clicked() {
            picked = hover_i.and_then(|i| zoom_span(&h.buckets, i, i, self.s_span));
        } else if !resp.dragged() {
            self.s_brush = None;
        }
        let brushed = self.s_brush.map(|(a, b)| (a.min(b), a.max(b)));
        if let Some((a, b)) = brushed {
            let band = egui::Rect::from_x_y_ranges(rect.left() + a as f32 * bw..=rect.left() + (b + 1) as f32 * bw, rect.y_range());
            painter.rect_filled(band, 2.0, kit::accent_bg(p));
        }
        for (i, (_, c)) in h.buckets.iter().enumerate() {
            if *c == 0 {
                continue;
            }
            let bh = (rect.height() - 2.0) * (*c as f32 / max);
            let x = rect.left() + i as f32 * bw;
            let bar = egui::Rect::from_min_max(egui::pos2(x + (bw * 0.12).min(2.0), rect.bottom() - bh.max(1.5)), egui::pos2(x + bw - (bw * 0.12).min(2.0), rect.bottom()));
            let col = if brushed.map_or(hover_i == Some(i), |(a, b)| (a..=b).contains(&i)) { p.accent } else { p.accent.gamma_multiply(0.6) };
            painter.rect_filled(bar, 2.0, col);
        }
        if let Some(i) = hover_i {
            let (ms, c) = h.buckets[i];
            let at = fmt_time(&json!(ms));
            let tip = format!("{}\n{}", at.trim_end_matches(".000"), crate::i18n::tf(format!("{c} document")));
            let tip = if h.buckets.len() > 1 { format!("{tip}\n{}", t("Nhấp hoặc kéo để chỉ xem khoảng này")) } else { tip };
            resp.on_hover_cursor(egui::CursorIcon::Crosshair).on_hover_text(tip);
        }
        if short {
            ui.add_space(2.0);
            return picked;
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new(hist_time(h.buckets[0].0, span)).size(10.5).color(p.fg3));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(hist_time(h.buckets[h.buckets.len() - 1].0, span)).size(10.5).color(p.fg3));
            });
        });
        ui.add_space(2.0);
        picked
    }

    fn search_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        if self.s_pending_demo {
            self.s_pending_demo = false;
            self.search_new(ctx);
        }
        let names: Vec<String> = self.indices.as_ref().and_then(Value::as_array).into_iter().flatten().filter_map(|i| i["index"].as_str()).filter(|n| !n.starts_with('.')).map(str::to_string).collect();
        let mut aliases: Vec<String> = self.alias_map().into_values().flatten().filter(|a| !a.starts_with('.')).collect();
        aliases.sort();
        aliases.dedup();
        let streams = data_streams(self.indices.as_ref().and_then(Value::as_array).into_iter().flatten().filter_map(|i| i["index"].as_str()));
        let mut go = false;
        // Wide: one row, the query box taking the room left. Narrow: the index and its tools, then
        // the query and its button on a row of their own.
        let narrow = ui.available_width() < NARROW;
        let gap = 6.0;
        // The index box, the index picker.
        let index_box = |this: &mut Self, ui: &mut egui::Ui, w: f32| -> bool {
            let mut go_now = false;
            // An index, an alias, a data stream or a pattern (logs-*, a,b).
            let r = ui.add(field(egui::TextEdit::singleline(&mut this.s_index).align(egui::Align2::LEFT_CENTER)).hint_text(crate::i18n::t("Mọi index · hoặc mẫu logs-*")).font(egui::TextStyle::Monospace).desired_width(w));
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                go_now = true;
            }
            let b = kit::icon_btn(ui, p, "chevron-down", crate::i18n::t("Chọn index"));
            if b.clicked() {
                this.s_pick.clear();
            }
            egui::Popup::menu(&b).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                ui.set_min_width(280.0);
                // Hundreds of daily indices: typed, not scrolled. Enter takes the first match.
                let r = ui.add(field(egui::TextEdit::singleline(&mut this.s_pick).align(egui::Align2::LEFT_CENTER)).hint_text(crate::i18n::t("Lọc index hoặc alias…")).desired_width(f32::INFINITY));
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if this.s_pick.is_empty() && ui.memory(|m| m.focused()).is_none() {
                    r.request_focus();
                }
                ui.add_space(4.0);
                let f = this.s_pick.trim().to_lowercase();
                let mut pick: Option<String> = None;
                egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                    if f.is_empty() && ui.selectable_label(this.s_index.is_empty(), crate::i18n::t("Mọi index")).clicked() {
                        pick = Some(String::new());
                    }
                    let mut any = f.is_empty();
                    for (title, list) in [("", &names), ("DATA STREAM", &streams), (crate::i18n::t("ALIAS"), &aliases)] {
                        let hits: Vec<&String> = list.iter().filter(|n| f.is_empty() || n.to_lowercase().contains(&f)).collect();
                        if hits.is_empty() {
                            continue;
                        }
                        if !title.is_empty() {
                            ui.separator();
                            ui.label(RichText::new(title).size(11.0).family(crate::theme::semibold()).color(p.fg3));
                        }
                        for n in hits {
                            if ui.selectable_label(this.s_index == **n, n.as_str()).clicked() || (enter && !any) {
                                pick = Some(n.clone());
                            }
                            any = true;
                        }
                    }
                    if !any {
                        ui.label(RichText::new(crate::i18n::t("Không có index nào khớp")).color(p.fg3));
                    }
                });
                if let Some(n) = pick {
                    this.s_index = n;
                    go_now = true;
                    ui.close();
                }
            });
            go_now
        };
        let query_box = |this: &mut Self, ui: &mut egui::Ui, w: f32| -> bool {
            let r = ui.add(field(egui::TextEdit::singleline(&mut this.s_query).align(egui::Align2::LEFT_CENTER)).hint_text(crate::i18n::t("Lucene: status:active AND price:>100   hoặc JSON: {\"match\": {\"name\": \"x\"}}")).font(egui::TextStyle::Monospace).desired_width(w));
            r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
        };
        // The builder, the saved searches, the page size.
        let extras = |this: &mut Self, ui: &mut egui::Ui| -> bool {
            if kit::icon_btn_on(ui, p, "sliders", crate::i18n::t("Bộ dựng truy vấn: trường / toán tử / giá trị → truy vấn bool (Ctrl+B)"), this.s_qb_open).clicked() {
                this.s_qb_open = !this.s_qb_open;
            }
            let go_now = this.saved_menu(ui, p);
            ui.label(RichText::new(crate::i18n::t("cỡ")).color(p.fg3)).on_hover_text(crate::i18n::t("Số document mỗi trang"));
            let r = ui.add(field(egui::TextEdit::singleline(&mut this.s_size).align(egui::Align2::LEFT_CENTER)).desired_width(52.0));
            go_now || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
        };
        let find = |ui: &mut egui::Ui| ui.add(kit::primary(crate::i18n::t("Tìm"), p)).clicked();
        // What those take beside the boxes (2 points to spare for rounding).
        let extras_w = 24.0 + 24.0 + text_w(ui, crate::i18n::t("cỡ")) + 52.0 + 3.0 * gap + 2.0;
        // As kit::primary measures itself; in the body font the row was 3 points too wide.
        let find_w = ui.painter().layout_no_wrap(crate::i18n::t("Tìm").to_string(), egui::FontId::new(13.0, crate::theme::semibold()), p.fg).size().x + 27.0;
        if narrow {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                let w = (ui.available_width() - extras_w - 24.0 - 2.0 * gap).max(120.0);
                go |= index_box(self, ui, w);
                go |= extras(self, ui);
            });
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                let w = (ui.available_width() - find_w - gap).max(120.0);
                go |= query_box(self, ui, w);
                go |= find(ui);
            });
        } else {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                go |= index_box(self, ui, 220.0);
                let w = (ui.available_width() - extras_w - find_w - 2.0 * gap).max(180.0);
                go |= query_box(self, ui, w);
                go |= extras(self, ui);
                go |= find(ui);
            });
        }
        if self.s_qb_open && self.builder_ui(ui, p) {
            go = true;
        }
        if go {
            self.search_new(ctx);
        }
        ui.add_space(4.0);
        // Time field and range (Discover's time picker), hits and pages.
        let msg = self.s_res.as_ref().and_then(|r| r["results"][0]["message"].as_str()).unwrap_or("").to_string();
        let total = total_hits(&msg);
        let size = self.page_step();
        // A body with "size": 0 (aggregations only) has no pages to turn.
        let paged = own_size(self.asked().1) != Some(0);
        let dates: Vec<String> = self.s_fields.iter().filter(|f| !f.multi && matches!(f.ty.as_str(), "date" | "date_nanos")).map(|f| f.path.clone()).collect();
        let mut again = false;
        let mut export: Option<bool> = None;
        let mut export_all: Option<bool> = None;
        // The page's request: opened in the console (false) or copied as cURL (true).
        let mut share: Option<bool> = None;
        // One row, or two: the view's tools, then the time, the hits and the pages (in one row the
        // pager was drawn over the number of hits).
        let one_row = ui.available_width() >= 1000.0;
        let mut tools = |this: &mut Self, ui: &mut egui::Ui| {
            // Table or JSON view of the answer, the column picker and the export of this page.
            kit::seg(ui, p, &mut this.s_json, &[(false, crate::i18n::t("Bảng")), (true, "JSON")]);
            if !this.s_json {
                this.columns_menu(ui, p);
            }
            let eb = kit::btn(ui, p, "download", crate::i18n::t("Xuất"));
            let eb = eb.on_hover_text(crate::i18n::t("Lưu document của trang này, hoặc của mọi trang, ra tệp"));
            egui::Popup::menu(&eb).show(|ui| {
                ui.set_min_width(220.0);
                let has = !this.s_docs.is_empty();
                if ui.add_enabled(has, egui::Button::new(crate::i18n::t("CSV (trang này)…"))).clicked() {
                    export = Some(false);
                    ui.close();
                }
                if ui.add_enabled(has, egui::Button::new(crate::i18n::t("JSON (trang này)…"))).clicked() {
                    export = Some(true);
                    ui.close();
                }
                ui.separator();
                let idle = has && this.x_run.is_none() && this.x_write.is_none();
                for (label, json) in [(crate::i18n::t("CSV (mọi kết quả, tối đa 10 000)…"), false), (crate::i18n::t("JSON (mọi kết quả, tối đa 10 000)…"), true)] {
                    let b = ui.add_enabled(idle, egui::Button::new(label));
                    if b.on_hover_text(crate::i18n::t("Tìm lại từng 1 000 document rồi mới ghi tệp. Document bị xoá trong lúc xuất có thể làm sót vài dòng.")).clicked() {
                        export_all = Some(json);
                        ui.close();
                    }
                }
            });
            let rb = kit::icon_btn(ui, p, "terminal", crate::i18n::t("Request của trang này: mở trong Console hoặc sao chép dạng cURL"));
            egui::Popup::menu(&rb).show(|ui| {
                ui.set_min_width(220.0);
                if ui.button(crate::i18n::t("Mở trong Console")).on_hover_text(crate::i18n::t("Thêm request _search này vào cuối Console (chưa chạy)")).clicked() {
                    share = Some(false);
                    ui.close();
                }
                if ui.button(crate::i18n::t("Sao chép dạng cURL")).clicked() {
                    share = Some(true);
                    ui.close();
                }
            });
        };
        let mut times = |this: &mut Self, ui: &mut egui::Ui| {
            if !dates.is_empty() {
                let none = crate::i18n::t("(không theo thời gian)");
                let r = egui::ComboBox::from_id_salt("es-s-time").width(if one_row { 150.0 } else { 130.0 }).truncate().selected_text(this.s_time.clone().unwrap_or_else(|| none.to_string())).show_ui(ui, |ui| {
                    if ui.selectable_label(this.s_time.is_none(), none).clicked() {
                        this.s_time = None;
                        this.s_sort = None;
                        this.s_time_open = None;
                        again = true;
                    }
                    for d in &dates {
                        if ui.selectable_label(this.s_time.as_ref() == Some(d), d).clicked() {
                            this.s_time = Some(d.clone());
                            this.s_sort = Some((d.clone(), true));
                            this.s_time_open = None;
                            again = true;
                        }
                    }
                });
                r.response.on_hover_text(crate::i18n::t("Trường thời gian: mới nhất trước, lọc theo khoảng thời gian"));
                if this.s_time.is_some() {
                    let cur = crate::i18n::t(RANGES.get(this.s_range).map_or("", |r| r.0));
                    // A span picked on the histogram: its ends, until a range is chosen again.
                    let span = this.s_span.map(span_text);
                    // The boxes start from the span shown, however it was picked.
                    if this.s_span != this.s_typed_for {
                        if let Some((a, b)) = this.s_span {
                            (this.s_from_text, this.s_to_text) = (typed_text(a), typed_text(b));
                        }
                        this.s_typed_for = this.s_span;
                    }
                    let combo = egui::ComboBox::from_id_salt("es-s-range").width(120.0).height(460.0).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
                    let rr = combo.truncate().selected_text(span.as_deref().unwrap_or(cur)).show_ui(ui, |ui| {
                        for (i, &(label, _)) in RANGES.iter().enumerate() {
                            if ui.selectable_label(this.s_span.is_none() && this.s_range == i, crate::i18n::t(label)).clicked() {
                                this.s_span = None;
                                this.s_range = i;
                                again = true;
                                ui.close();
                            }
                        }
                        ui.separator();
                        ui.label(RichText::new(crate::i18n::t("Khoảng tự gõ, theo giờ máy này")).size(12.0).color(p.fg3));
                        let mut enter = false;
                        egui::Grid::new("es-s-typed").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
                            for (label, text, hint) in [(crate::i18n::t("Từ"), &mut this.s_from_text, "2026-12-24 14:00"), (crate::i18n::t("Đến"), &mut this.s_to_text, crate::i18n::t("trống: không giới hạn"))] {
                                ui.label(label);
                                let r = ui.add(field(egui::TextEdit::singleline(text).align(egui::Align2::LEFT_CENTER)).hint_text(hint).desired_width(170.0));
                                enter |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                ui.end_row();
                            }
                        });
                        let typed = typed_span(&this.s_from_text, &this.s_to_text);
                        if let (Err(e), false) = (&typed, this.s_from_text.trim().is_empty() && this.s_to_text.trim().is_empty()) {
                            ui.label(RichText::new(*e).size(12.0).color(health_color(p, "red")));
                        }
                        let b = ui.add_enabled(typed.is_ok(), kit::primary(crate::i18n::t("Áp dụng"), p).min_size(egui::vec2(0.0, 30.0)));
                        let b = b.on_disabled_hover_text(typed.err().unwrap_or(""));
                        if let (true, Ok(s)) = (b.clicked() || enter, typed) {
                            this.s_span = Some(s);
                            this.s_typed_for = this.s_span;
                            this.s_range = 0;
                            again = true;
                            ui.close();
                        }
                    });
                    if let Some(s) = &span {
                        rr.response.on_hover_text(format!("{s}\n{}", crate::i18n::t("Khoảng tự chọn. Chọn một khoảng khác để bỏ.")));
                    }
                    let tip = crate::i18n::t("Biểu đồ số document theo thời gian (một request date_histogram chỉ đọc, gửi khi bạn tìm)");
                    if kit::icon_btn_on(ui, p, "activity", tip, this.s_hist_on).clicked() {
                        this.s_hist_on = !this.s_hist_on;
                        this.prefs_save(ctx);
                        if this.s_hist_on && this.s_res.is_some() {
                            this.hist_refresh(ctx);
                        } else if !this.s_hist_on {
                            this.s_hist = None;
                            this.s_hist_req = None;
                        }
                    }
                }
            }
        };
        let tail = |this: &mut Self, ui: &mut egui::Ui| {
            // Live tail: the first page searched again on an interval (read-only _search).
            let paused = this.s_from > 0 || this.s_doc.is_some();
            let tail_c = if this.s_auto == 0 { p.fg3 } else if paused { health_color(p, "yellow") } else { p.accent };
            crate::icons::show(ui, "timer", 14.0, tail_c);
            let cur = AUTO_REFRESH.iter().find(|a| a.0 == this.s_auto).map_or("", |a| a.1);
            let r = egui::ComboBox::from_id_salt("es-s-auto").width(84.0).selected_text(crate::i18n::t(cur)).show_ui(ui, |ui| {
                for &(secs, label) in AUTO_REFRESH {
                    if ui.selectable_label(this.s_auto == secs, crate::i18n::t(label)).clicked() {
                        this.s_auto = secs;
                        this.s_auto_last = std::time::Instant::now();
                    }
                }
            });
            let tip = if this.s_auto > 0 && paused {
                crate::i18n::t("Tự tìm lại đang tạm dừng: về trang đầu và đóng document đang mở để chạy tiếp.")
            } else {
                crate::i18n::t("Tự tìm lại trang đầu theo chu kỳ, như theo dõi log (chỉ đọc; tạm dừng ở trang sau hoặc khi mở một document)")
            };
            r.response.on_hover_text(tip);
        };
        // The pages at the right, the number of hits in the room left of them (cut with "…").
        let mut page_to: Option<u64> = None;
        // Which of the two: on two rows the number goes to the first, beside the pages it was cut
        // to "50…".
        let mut hits = |this: &mut Self, ui: &mut egui::Ui, pages: bool, count: bool| {
            let busy = this.s_req.is_some() || this.s_fields_req.is_some();
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if pages && total > 0 && paged {
                    page_to = pager(ui, p, this.s_from, size, total, this.s_req.is_some());
                }
                if !count {
                    return;
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    if busy {
                        kit::spinner(ui, 14.0, p.accent).on_hover_text(crate::i18n::t("Đang tải…"));
                    }
                    match hits_parts(&msg) {
                        Some((n, all, took)) => {
                            let text = crate::i18n::tf(format!("{} / {} kết quả", group(n), group(all)));
                            // No room for both numbers: the total alone, whole.
                            let fits = ui.painter().layout_no_wrap(text.clone(), egui::FontId::proportional(12.0), p.fg2).size().x <= ui.available_width();
                            let shown = if fits { text.clone() } else { group(all) };
                            ui.add(egui::Label::new(RichText::new(shown).size(12.0).color(p.fg2)).truncate()).on_hover_text(format!("{text} · {took}"));
                        }
                        None => {
                            ui.add(egui::Label::new(RichText::new(&msg).size(12.0).color(p.fg2)).truncate());
                        }
                    }
                });
            });
        };
        let row = |ui: &mut egui::Ui| {
            ui.spacing_mut().item_spacing.x = gap;
            tall_combos(ui);
        };
        if one_row {
            ui.horizontal(|ui| {
                row(ui);
                tools(self, ui);
                kit::tb_sep(ui, p);
                times(self, ui);
                tail(self, ui);
                hits(self, ui, true, true);
            });
        } else {
            ui.horizontal(|ui| {
                row(ui);
                tools(self, ui);
                kit::tb_sep(ui, p);
                tail(self, ui);
                hits(self, ui, false, true);
            });
            ui.horizontal(|ui| {
                row(ui);
                times(self, ui);
                hits(self, ui, true, false);
            });
        }
        if let Some(pg) = page_to {
            self.s_from = pg * size;
            self.search(ctx);
        }
        // Another time field or range is a new search.
        if again {
            self.search_new(ctx);
        }
        if let Some(json) = export {
            self.export_page(ctx, json);
        }
        if let Some(json) = export_all {
            self.export_all(ctx, json);
        }
        if let Some(curl) = share {
            self.share_search(ctx, curl);
        }
        // The export of every hit: how far it is, and a way out.
        let mut stop = false;
        if self.x_run.is_some() || self.x_write.is_some() {
            crate::tb_net::bar_row(ui, false, |ui| {
                kit::spinner(ui, 14.0, p.accent);
                let text = match &self.x_run {
                    Some(x) if x.total > 0 => crate::i18n::tf(format!("Đang xuất: {} / {} document", group(x.docs.len() as u64), group(x.total.min(RESULT_WINDOW)))),
                    Some(_) => crate::i18n::t("Đang xuất…").to_string(),
                    None => crate::i18n::t("Đang ghi tệp…").to_string(),
                };
                ui.label(RichText::new(text).size(12.0).color(p.fg2));
                stop = self.x_run.is_some() && kit::btn(ui, p, "stop", crate::i18n::t("Dừng")).on_hover_text(crate::i18n::t("Dừng xuất, không ghi tệp")).clicked();
            });
        }
        if stop {
            self.x_run = None;
            kit::toast(ctx, kit::Kind::Info, crate::i18n::t("Đã dừng xuất, không ghi tệp"));
        }
        // Looking around a document: which one, and the way back.
        let (mut back, mut stay) = (false, false);
        if let Some(b) = &self.s_back {
            crate::tb_net::bar_row(ui, false, |ui| {
                let was = if b.query.trim().is_empty() { b.index.clone() } else { format!("{}\n{}", b.index, clip(&b.query, 300)) };
                let r = kit::btn(ui, p, "chevron-left", crate::i18n::t("Về lần tìm trước"));
                back = if was.is_empty() { r } else { r.on_hover_text(was) }.clicked();
                stay = kit::icon_btn(ui, p, "x", crate::i18n::t("Ở lại đây, bỏ nút quay về")).clicked();
                if self.s_span == Some(b.around) {
                    ui.add(egui::Label::new(RichText::new(crate::i18n::tf(format!("Document quanh {}", b.at))).size(12.0).color(p.fg2)).truncate());
                }
            });
        }
        if back {
            self.search_back(ctx);
        } else if stay {
            self.s_back = None;
        }
        if let Some(e) = self.s_err.clone() {
            error_card(ui, p, &e);
            ui.add_space(6.0);
        }
        // With the builder open in a short window there is room for the documents only.
        let room = !self.s_qb_open || ui.available_height() > 200.0;
        if self.s_hist_on && self.s_time.is_some() && !self.s_json && self.s_err.is_none() && room {
            if let Some(span) = self.hist_ui(ui, p) {
                self.s_span = Some(span);
                self.s_range = 0;
                self.search_new(ctx);
            }
        }
        let Some(res) = self.s_res.as_ref() else {
            if self.s_err.is_none() {
                if self.s_req.is_some() || self.s_fields_req.is_some() {
                    // A slow cluster: how long it has been, and a way out.
                    let secs = self.s_auto_last.elapsed().as_secs();
                    kit::loading(ui, p, &waiting(crate::i18n::t("Đang tìm…"), secs));
                    if secs >= 3 {
                        ui.add_space(10.0);
                        let stop = ui.vertical_centered(|ui| kit::btn(ui, p, "x", crate::i18n::t("Ngừng chờ")).on_hover_text(crate::i18n::t("Bỏ câu trả lời của lần tìm này")).clicked()).inner;
                        if stop {
                            self.s_req = None;
                            self.s_fields_req = None;
                            self.s_hist_req = None;
                            self.s_after_map = false;
                        }
                    }
                } else {
                    kit::empty_state(ui, p, "search", crate::i18n::t("Chọn index rồi tìm"), crate::i18n::t("Để trống truy vấn để xem mọi document."), |_| {});
                }
            }
            return;
        };
        if self.s_json {
            let text = self.s_pretty.get_or_insert_with(|| serde_json::to_string_pretty(&raw(res)).unwrap_or_default());
            json_view(ui, p, "es-s-json", text, &mut self.s_json_hl, None);
            return;
        }
        // Fields | hits | the open document.
        // ↑ / ↓ step through the documents while one is open (not while typing in a field).
        if let Some(i) = self.s_doc.filter(|_| self.modal.is_none() && !ctx.memory(|m| m.focused().is_some())) {
            let (up, down) = ctx.input_mut(|k| (k.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp), k.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown)));
            let delta = if up { -1 } else if down { 1 } else { 0 };
            if let Some(to) = doc_step(i, self.s_docs.len(), delta).filter(|_| delta != 0) {
                self.s_doc = Some(to);
                self.s_doc_jump = true;
            }
        }
        let avail = ui.available_size();
        // Narrow: the open document takes the whole width, and the field list gives way first.
        let (show_fields, show_hits, show_doc) = discover_panes(avail.x, self.s_doc.is_some());
        let fw = if show_fields { 210.0_f32.min(avail.x * 0.25) } else { 0.0 };
        let dw = if !show_doc { 0.0 } else if show_hits { (avail.x * 0.36).clamp(300.0, 480.0) } else { avail.x };
        let seps = show_fields as u8 + (show_doc && show_hits) as u8;
        // A separator is 6 wide with the row's spacing on both sides.
        let sep_w = 6.0 + 2.0 * ui.spacing().item_spacing.x;
        let tw = (avail.x - fw - dw - sep_w * seps as f32).max(200.0_f32.min(avail.x));
        let top_down = egui::Layout::top_down(egui::Align::Min);
        ui.horizontal_top(|ui| {
            if show_fields {
                ui.allocate_ui_with_layout(egui::vec2(fw, avail.y), top_down, |ui| self.fields_ui(ui, p, ctx));
                ui.separator();
            }
            if show_hits {
                ui.allocate_ui_with_layout(egui::vec2(tw, avail.y), top_down, |ui| self.hits_ui(ui, p, ctx));
            }
            if let (true, Some(i)) = (show_doc, self.s_doc) {
                if show_hits {
                    ui.separator();
                }
                ui.allocate_ui_with_layout(egui::vec2(dw, avail.y), top_down, |ui| self.doc_ui(ui, p, ctx, i, show_hits));
            }
        });
    }

    /// The saved searches menu: save the current search under a name, open or delete one. True
    /// when a saved search was opened (it runs).
    fn saved_menu(&mut self, ui: &mut egui::Ui, p: &Palette) -> bool {
        let t = crate::i18n::t;
        let tip = if self.s_saved.is_empty() { t("Tìm kiếm đã lưu").to_string() } else { crate::i18n::tf(format!("Tìm kiếm đã lưu ({})", self.s_saved.len())) };
        let b = kit::icon_btn_on(ui, p, "star", &tip, !self.s_saved.is_empty());
        let mut open: Option<usize> = None;
        let mut changed = false;
        egui::Popup::menu(&b).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            ui.set_width(340.0);
            ui.label(RichText::new(t("TÌM KIẾM ĐÃ LƯU")).size(11.0).family(crate::theme::semibold()).color(p.fg3));
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                let r = ui.add(field(egui::TextEdit::singleline(&mut self.s_save_name).align(egui::Align2::LEFT_CENTER)).hint_text(t("Tên cho tìm kiếm này…")).desired_width(210.0));
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let name = self.s_save_name.trim().to_string();
                let exists = self.s_saved.iter().any(|s| s.name.to_lowercase() == name.to_lowercase());
                let label = if exists { t("Ghi đè") } else { t("Lưu") };
                let b = ui.add_enabled(!name.is_empty(), kit::primary(label, p).min_size(egui::vec2(0.0, 30.0)));
                let b = b.on_hover_text(t("Lưu index, truy vấn, khoảng thời gian, các cột và các điều kiện của bộ dựng truy vấn"));
                if !name.is_empty() && (b.clicked() || enter) {
                    let since = RANGES.get(self.s_range).map_or("", |r| r.1).to_string();
                    let qb = qb_kept(&self.s_qb_rows);
                    // The fields known may still be those of another index.
                    let idx = index_target(&self.s_index);
                    let time = match &self.s_time_open {
                        Some((i, t)) if *i == idx => t.clone(),
                        _ if self.s_fields_for.as_deref() == Some(idx.as_str()) => time_sel(&self.s_fields, self.s_time.as_deref()),
                        _ => TimeSel::Auto,
                    };
                    saved_upsert(&mut self.s_saved, SavedSearch { name: name.clone(), index: self.s_index.trim().to_string(), query: self.s_query.clone(), since, span: self.s_span, time, cols: self.s_cols.clone(), qb, qb_any: self.s_qb_any });
                    self.s_save_name.clear();
                    changed = true;
                }
            });
            ui.separator();
            if self.s_saved.is_empty() {
                ui.label(RichText::new(t("Chưa có tìm kiếm nào được lưu.")).color(p.fg3));
                return;
            }
            let mut del: Option<usize> = None;
            egui::ScrollArea::vertical().id_salt("es-saved").max_height(320.0).show(ui, |ui| {
                for (k, s) in self.s_saved.iter().enumerate() {
                    ui.horizontal(|ui| {
                        let idx = if s.index.is_empty() { t("Mọi index").to_string() } else { s.index.clone() };
                        let mut detail = format!("{idx}\n{}", if s.query.trim().is_empty() { "*" } else { s.query.as_str() });
                        if !s.qb.is_empty() {
                            detail.push_str(&format!("\n{}", crate::i18n::tf(format!("Bộ dựng: {} điều kiện ({})", s.qb.len(), if s.qb_any { "OR" } else { "AND" }))));
                        }
                        // The index (60), the delete button (its question is wider), the builder's badge.
                        let asking = self.s_saved_del == Some(k);
                        let del_w = if asking { text_w(ui, t("Xoá?")) + 32.0 } else { 24.0 };
                        let w = (ui.available_width() - 72.0 - del_w - if s.qb.is_empty() { 0.0 } else { 46.0 }).max(80.0);
                        let name = elide_font(ui, &s.name, w - 24.0, &egui::FontId::new(13.0, crate::theme::semibold()));
                        let r = ui.add_sized([w, 26.0], egui::Button::new(RichText::new(name).family(crate::theme::semibold())).frame(false));
                        if r.on_hover_text(detail).clicked() {
                            open = Some(k);
                            ui.close();
                        }
                        ui.label(RichText::new(kit::elide(ui, &idx, 60.0, 11.0)).size(11.0).color(p.fg3));
                        if !s.qb.is_empty() {
                            tag(ui, p, &format!("qb {}", s.qb.len())).on_hover_text(t("Có điều kiện của bộ dựng truy vấn"));
                        }
                        if self.s_saved_del == Some(k) {
                            if kit::danger_btn(ui, p, "", t("Xoá?")).clicked() {
                                del = Some(k);
                            }
                        } else if kit::icon_btn(ui, p, "trash", t("Xoá (nhấp lần nữa để xác nhận)")).clicked() {
                            self.s_saved_del = Some(k);
                        }
                    });
                }
            });
            if let Some(k) = del {
                self.s_saved.remove(k);
                self.s_saved_del = None;
                changed = true;
            }
        });
        if changed {
            if self.unread.saved.is_some() {
                self.retry_load();
            }
            let res = match &self.unread.saved {
                Some(e) => Err(e.clone()),
                None => saved_save(&self.conn, &self.s_saved),
            };
            match res {
                Ok(()) => kit::toast(ui.ctx(), kit::Kind::Ok, t("Đã lưu danh sách tìm kiếm")),
                Err(e) => kit::toast(ui.ctx(), kit::Kind::Error, crate::i18n::tf(format!("Không ghi được tệp: {e}"))),
            }
        }
        if let Some(k) = open {
            let s = self.s_saved[k].clone();
            self.s_index = s.index;
            self.s_time_open = Some((index_target(&self.s_index), s.time));
            self.s_query = s.query;
            self.s_range = range_index(&s.since);
            self.s_span = s.span;
            self.s_cols = s.cols;
            if !s.qb.is_empty() {
                // The builder comes back with the conditions it had (its query is in the query box).
                self.s_qb_rows = s.qb;
                self.s_qb_any = s.qb_any;
                self.s_qb_open = true;
            }
            self.s_saved_del = None;
            return true;
        }
        false
    }

    /// The query builder: rows of field / operator / value, the bool query they make shown before
    /// it is used. True when "apply" was clicked (the query box got the query: search).
    fn builder_ui(&mut self, ui: &mut egui::Ui, p: &Palette) -> bool {
        let t = crate::i18n::t;
        let fields: Vec<(String, String)> = self.s_fields.iter().filter(|f| !matches!(f.ty.as_str(), "object" | "nested")).map(|f| (f.path.clone(), f.ty.clone())).collect();
        let query = qb_query(&self.s_qb_rows, self.s_qb_any, &self.s_fields);
        let mut apply = false;
        let mut to_console = false;
        let mut remove: Option<usize> = None;
        let json_h = (ui.available_height() * 0.2).clamp(48.0, 160.0);
        // A short window: the query on one line, or the builder leaves no room for the results.
        let short = ui.available_height() < 460.0;
        ui.add_space(4.0);
        egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(t("BỘ DỰNG TRUY VẤN")).size(11.0).family(crate::theme::semibold()).color(p.fg3));
                kit::seg(ui, p, &mut self.s_qb_any, &[(false, t("Khớp tất cả (AND)")), (true, t("Khớp bất kỳ (OR)"))]);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if kit::icon_btn(ui, p, "x", t("Đóng (Ctrl+B)")).clicked() {
                        self.s_qb_open = false;
                    }
                    if kit::icon_btn(ui, p, "refresh", t("Xoá mọi điều kiện")).clicked() {
                        self.s_qb_rows = vec![QbRow::default()];
                    }
                });
            });
            if fields.is_empty() {
                ui.label(RichText::new(t("Chưa có danh sách trường: tìm một lần để nạp mapping của index (vẫn gõ tên trường được).")).size(12.0).color(p.fg3));
            }
            ui.add_space(4.0);
            let n = self.s_qb_rows.len();
            // The boxes share the row: field, operator, value(s), and at the end the type and the bin.
            let room = ui.available_width();
            let tags = room > 700.0;
            let fw = (room * 0.25).clamp(110.0, 190.0);
            let vw = (room - fw - 24.0 - 140.0 - 24.0 - 5.0 * 6.0 - if tags { 90.0 } else { 0.0 }).clamp(90.0, 260.0);
            // Two boxes and the dash between them are as wide as one box: the bins line up.
            let vw2 = (vw - text_w(ui, "–") - 12.0) / 2.0;
            for (k, row) in self.s_qb_rows.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    tall_combos(ui);
                    ui.add(field(egui::TextEdit::singleline(&mut row.field).align(egui::Align2::LEFT_CENTER)).id_salt(("es-qb-f", k)).hint_text(t("trường")).font(egui::TextStyle::Monospace).desired_width(fw));
                    let b = kit::icon_btn(ui, p, "chevron-down", t("Chọn trường"));
                    egui::Popup::menu(&b).show(|ui| {
                        ui.set_min_width(260.0);
                        let f = row.field.trim().to_lowercase();
                        egui::ScrollArea::vertical().id_salt(("es-qb-fl", k)).max_height(320.0).show(ui, |ui| {
                            let list: Vec<&(String, String)> = fields.iter().filter(|(n, _)| f.is_empty() || n.to_lowercase().contains(&f) || fields.iter().any(|x| x.0 == row.field)).collect();
                            if list.is_empty() {
                                ui.label(RichText::new(t("Không có trường nào khớp.")).color(p.fg3));
                            }
                            for (name, ty) in list {
                                let tc = type_color(ty, p);
                                if ui.selectable_label(row.field == *name, RichText::new(format!("{name}  ·  {ty}")).monospace().size(12.0).color(if row.field == *name { p.accent } else { tc })).clicked() {
                                    row.field = name.clone();
                                    ui.close();
                                }
                            }
                        });
                    });
                    egui::ComboBox::from_id_salt(("es-qb-op", k)).width(140.0).selected_text(row.op.label()).show_ui(ui, |ui| {
                        for op in QB_OPS {
                            ui.selectable_value(&mut row.op, op, op.label());
                        }
                    });
                    let ty = fields.iter().find(|x| x.0 == row.field.trim()).map(|x| x.1.as_str()).unwrap_or("");
                    let date = matches!(ty, "date" | "date_nanos");
                    let values_at = ui.cursor().left();
                    match row.op.arity() {
                        0 => {}
                        2 => {
                            ui.add(field(egui::TextEdit::singleline(&mut row.value).align(egui::Align2::LEFT_CENTER)).id_salt(("es-qb-v", k)).hint_text(if date { "now-7d" } else { t("từ") }).font(egui::TextStyle::Monospace).desired_width(vw2));
                            ui.label(RichText::new("–").color(p.fg3));
                            ui.add(field(egui::TextEdit::singleline(&mut row.value2).align(egui::Align2::LEFT_CENTER)).id_salt(("es-qb-v2", k)).hint_text(if date { "now" } else { t("đến") }).font(egui::TextStyle::Monospace).desired_width(vw2));
                        }
                        _ => {
                            let hint = match row.op {
                                QbOp::OneOf => t("a, b, c"),
                                QbOp::Wildcard => "abc*",
                                _ if date => "2024-01-31 / now-1d",
                                _ => t("giá trị"),
                            };
                            let r = ui.add(field(egui::TextEdit::singleline(&mut row.value).align(egui::Align2::LEFT_CENTER)).id_salt(("es-qb-v", k)).hint_text(hint).font(egui::TextStyle::Monospace).desired_width(vw));
                            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                apply = true;
                            }
                        }
                    }
                    // The bins stand in one column, whatever the number of value boxes.
                    ui.add_space((values_at + vw + 6.0 - ui.cursor().left()).max(0.0));
                    if n > 1 && kit::icon_btn(ui, p, "trash", t("Bỏ điều kiện")).clicked() {
                        remove = Some(k);
                    }
                    if tags && !ty.is_empty() {
                        tag(ui, p, ty);
                    }
                });
            }
            if kit::btn(ui, p, "plus", t("Điều kiện")).clicked() {
                self.s_qb_rows.push(QbRow::default());
            }
            if !short || query.is_err() {
                ui.add_space(6.0);
            }
            match &query {
                Ok(_) if short => {}
                Ok(q) => {
                    ui.label(RichText::new(t("Truy vấn sẽ gửi:")).size(12.0).color(p.fg2));
                    let text = serde_json::to_string_pretty(q).unwrap_or_default();
                    egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(8).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        // Short windows keep room for the results below.
                        egui::ScrollArea::vertical().id_salt("es-qb-json").max_height(json_h).show(ui, |ui| {
                            ui.add(egui::Label::new(RichText::new(text).monospace().size(12.0).color(p.fg)).selectable(true));
                        });
                    });
                }
                Err(e) => {
                    ui.label(RichText::new(e).size(12.0).color(health_color(p, "red")));
                }
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.add_enabled(query.is_ok(), kit::primary(t("Áp dụng & tìm"), p).min_size(egui::vec2(0.0, 30.0))).on_hover_text(t("Đặt truy vấn này vào ô tìm kiếm rồi tìm (Enter trong ô giá trị)")).clicked() {
                    apply = true;
                }
                if let Ok(q) = &query {
                    if kit::btn(ui, p, "copy", t("Sao chép JSON")).on_hover_text(serde_json::to_string_pretty(q).unwrap_or_default()).clicked() {
                        ui.ctx().copy_text(serde_json::to_string_pretty(&json!({ "query": q })).unwrap_or_default());
                        kit::toast(ui.ctx(), kit::Kind::Info, t("Đã sao chép"));
                    }
                    if kit::btn(ui, p, "terminal", t("Mở trong Console")).on_hover_text(t("Thêm request _search này vào cuối Console (chưa chạy)")).clicked() {
                        to_console = true;
                    }
                }
            });
        });
        if let Some(k) = remove {
            self.s_qb_rows.remove(k);
        }
        let Ok(q) = query else { return false };
        if to_console {
            let idx = if self.s_index.trim().is_empty() { "_search".to_string() } else { format!("{}/_search", index_target(&self.s_index)) };
            let body = serde_json::to_string_pretty(&json!({ "query": q, "size": 20 })).unwrap_or_default();
            if !self.r_text.ends_with('\n') {
                self.r_text.push('\n');
            }
            self.r_text.push_str(&format!("\nGET /{idx}\n{body}\n"));
            self.r_dirty = Some(std::time::Instant::now());
            self.view = View::Rest;
            return false;
        }
        if apply {
            self.s_query = serde_json::to_string(&q).unwrap_or_default();
            return true;
        }
        false
    }

    /// The fields that can be columns: the mapped ones, then those only seen in the documents.
    fn column_choices(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = self.s_fields.iter().filter(|f| !f.multi && !matches!(f.ty.as_str(), "object" | "nested")).map(|f| (f.path.clone(), f.ty.clone())).collect();
        let known: std::collections::HashSet<&str> = out.iter().map(|(n, _)| n.as_str()).collect();
        let more: Vec<(String, String)> = self.s_paths.iter().filter(|k| !known.contains(k.as_str())).map(|k| (k.clone(), String::new())).collect();
        out.extend(more);
        out
    }

    /// The column picker of the results table: tick the `_source` fields to show.
    fn columns_menu(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let label = if self.s_cols.is_empty() { crate::i18n::t("Cột").to_string() } else { crate::i18n::tf(format!("Cột ({})", self.s_cols.len())) };
        let b = kit::btn(ui, p, "list", &label).on_hover_text(crate::i18n::t("Chọn các trường _source hiện thành cột"));
        egui::Popup::menu(&b).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            let choices = self.column_choices();
            ui.set_min_width(280.0);
            ui.add(field(egui::TextEdit::singleline(&mut self.s_field_filter).align(egui::Align2::LEFT_CENTER)).hint_text(crate::i18n::t("Lọc trường…")).desired_width(f32::INFINITY));
            ui.horizontal(|ui| {
                if ui.small_button(crate::i18n::t("Bỏ chọn (cả document)")).clicked() {
                    self.s_cols.clear();
                }
                if ui.small_button(crate::i18n::t("Chọn 10 trường đầu")).clicked() {
                    self.s_cols = choices.iter().filter(|(n, _)| Some(n.as_str()) != self.s_time.as_deref()).take(10).map(|(n, _)| n.clone()).collect();
                }
            });
            ui.separator();
            let f = self.s_field_filter.to_lowercase();
            egui::ScrollArea::vertical().id_salt("es-colpick").max_height(380.0).show(ui, |ui| {
                if choices.is_empty() {
                    ui.label(RichText::new(crate::i18n::t("Chưa có trường nào: hãy tìm trước.")).color(p.fg3));
                }
                for (name, ty) in choices.iter().filter(|(n, _)| f.is_empty() || n.to_lowercase().contains(&f)) {
                    let mut on = self.s_cols.contains(name);
                    let text = if ty.is_empty() { name.clone() } else { format!("{name}  ·  {ty}") };
                    if ui.checkbox(&mut on, RichText::new(text).monospace().size(12.0)).changed() {
                        if on {
                            self.s_cols.push(name.clone());
                        } else {
                            self.s_cols.retain(|c| c != name);
                        }
                    }
                }
            });
        });
    }

    /// The request of the page shown, added to the end of the console (not run) or copied as cURL.
    fn share_search(&mut self, ctx: &egui::Context, curl: bool) {
        let (idx, body) = match self.search_request() {
            Ok(x) => x,
            Err(e) => {
                kit::toast(ctx, kit::Kind::Error, e);
                return;
            }
        };
        let path = format!("/{idx}/_search");
        let body = serde_json::to_string_pretty(&body).unwrap_or_default();
        if curl {
            ctx.copy_text(curl_text(&[ConsoleReq { first: 0, last: 0, method: "POST".into(), path, body }]));
            kit::toast(ctx, kit::Kind::Ok, crate::i18n::tf(format!("Đã sao chép {} request dạng cURL", 1)));
            return;
        }
        if !self.r_text.is_empty() && !self.r_text.ends_with('\n') {
            self.r_text.push('\n');
        }
        self.r_text.push_str(&format!("\nPOST {path}\n{body}\n"));
        self.r_dirty = Some(std::time::Instant::now());
        self.view = View::Rest;
    }

    /// Saves the documents of the page shown as CSV (the columns shown, or every field) or JSON.
    fn export_page(&mut self, ctx: &egui::Context, json: bool) {
        if self.s_docs.is_empty() {
            return;
        }
        // The index these documents came from, not what the box says since.
        let part = format!("-page{}", self.s_from / self.page_step() + 1);
        let Some(path) = export_file(&self.s_docs_index, &part, json) else { return };
        let text = export_text(&self.s_docs, json, self.s_time.as_deref(), &self.s_cols);
        match crate::theme::write_atomic(&path, &text) {
            Ok(()) => kit::toast(ctx, kit::Kind::Ok, crate::i18n::tf(format!("Đã xuất {} document ra {}", self.s_docs.len(), path.display()))),
            Err(e) => kit::toast(ctx, kit::Kind::Error, crate::i18n::tf(format!("Không ghi được tệp: {e}"))),
        }
    }

    /// Starts saving every hit of the search shown (the first 10 000). The file is written only
    /// once all of them are in: stopped or failed, an existing one stays as it was.
    fn export_all(&mut self, ctx: &egui::Context, json: bool) {
        let (idx, body) = match self.search_request() {
            Ok(x) => x,
            Err(e) => {
                kit::toast(ctx, kit::Kind::Error, e);
                return;
            }
        };
        let Some(path) = export_file(self.asked().0, "", json) else { return };
        // The same copy of each shard answers every page, so that equal sort values keep their order.
        let url = format!("/{idx}/_search?preference=devsuite_export");
        let req = es(ctx, &self.conn, "POST", &url, Some(&export_body(&body, 0).to_string()));
        self.x_run = Some(Export { path, json, url, body, time: self.s_time.clone(), cols: self.s_cols.clone(), docs: vec![], from: 0, total: 0, bytes: 0, req });
    }

    /// A page of the export is in: the next one is asked for, or the file written.
    fn export_poll(&mut self, ctx: &egui::Context) {
        if let Some((_, rx)) = &self.x_write {
            use std::sync::mpsc::TryRecvError;
            let done = match rx.try_recv() {
                Ok(r) => Some(r),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Err(crate::i18n::t("Tác vụ dừng mà không có kết quả").to_string())),
            };
            if let Some(r) = done {
                let text = self.x_write.take().map(|w| w.0).unwrap_or_default();
                match r {
                    Ok(()) => kit::toast(ctx, kit::Kind::Ok, text),
                    Err(e) => kit::toast(ctx, kit::Kind::Error, crate::i18n::tf(format!("Không ghi được tệp: {e}"))),
                }
            }
        }
        let Some(r) = self.x_run.as_ref().and_then(|x| x.req.poll()) else { return };
        let Some(mut x) = self.x_run.take() else { return };
        let v = match r {
            Ok(v) => v,
            Err(e) => {
                kit::toast(ctx, kit::Kind::Error, crate::i18n::tf(format!("Xuất dừng vì lỗi, chưa ghi tệp nào: {e}")));
                return;
            }
        };
        let rs = &v["results"][0];
        let page = hits_docs(rs);
        let got = page.len() as u64;
        x.total = total_hits(rs["message"].as_str().unwrap_or(""));
        x.bytes += rs["rows"].to_string().len();
        let twice = page_overlap(&x.docs, &page);
        x.docs.extend(page.into_iter().skip(twice));
        x.from += EXPORT_PAGE;
        let more = got == EXPORT_PAGE && x.from < x.total;
        if more && x.from < RESULT_WINDOW && x.bytes < EXPORT_BYTES {
            x.req = es(ctx, &self.conn, "POST", &x.url, Some(&export_body(&x.body, x.from).to_string()));
            self.x_run = Some(x);
            return;
        }
        let n = x.docs.len();
        // Not all of it: the message says so.
        let text = if more { crate::i18n::tf(format!("Chỉ xuất được {} document đầu trong {} ra {}", group(n as u64), group(x.total), x.path.display())) } else { crate::i18n::tf(format!("Đã xuất {n} document ra {}", x.path.display())) };
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        // Up to 100 MB of text: made and written away from the window's thread.
        std::thread::spawn(move || {
            let r = crate::theme::write_atomic(&x.path, &export_text(&x.docs, x.json, x.time.as_deref(), &x.cols));
            let _ = tx.send(r);
            ctx.request_repaint();
        });
        self.x_write = Some((text, rx));
    }

    /// Looks at the documents `mins` minutes around one (`ms`, its `id`), without the query; `open`
    /// keeps the document open.
    fn around(&mut self, ctx: &egui::Context, ms: i64, id: &str, mins: i64, open: bool) {
        let (index, query, size) = self.asked();
        let (index, query, size) = (index.to_string(), query.to_string(), size.to_string());
        let around = (ms - mins * 60_000, ms + mins * 60_000 + 1);
        let at = typed_text(ms);
        match &mut self.s_back {
            // Around one of the documents found around another: back goes to the first search.
            Some(b) => (b.around, b.at) = (around, at),
            None => self.s_back = Some(Back { index: index.clone(), query, size: size.clone(), from: self.s_from, range: self.s_range, span: self.s_span, time: self.s_time.clone(), sort: self.s_sort.clone(), id: id.to_string(), around, at }),
        }
        (self.s_index, self.s_size) = (index, size);
        self.s_query.clear();
        (self.s_span, self.s_range) = (Some(around), 0);
        self.s_sort = self.s_time.clone().map(|t| (t, true));
        self.search_new(ctx);
        self.s_want = open.then(|| id.to_string());
    }

    /// Back to the search `around` left: its page, with its document open.
    fn search_back(&mut self, ctx: &egui::Context) {
        let Some(b) = self.s_back.take() else { return };
        self.s_asked = Some(Asked { index: b.index.clone(), query: b.query.clone(), size: b.size.clone() });
        (self.s_index, self.s_query, self.s_size) = (b.index, b.query, b.size);
        (self.s_from, self.s_range, self.s_span) = (b.from, b.range, b.span);
        (self.s_time, self.s_sort) = (b.time, b.sort);
        self.s_hist_want = true;
        self.search(ctx);
        self.s_want = Some(b.id);
    }

    /// Discover's field list: tick a field to show it as a column.
    fn fields_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        let fields: Vec<(String, String)> = if self.s_fields.is_empty() {
            // No mapping (no right, or a pattern without match): the keys of the documents.
            self.s_keys.iter().map(|k| (k.clone(), String::new())).collect()
        } else {
            self.s_fields.iter().filter(|f| !f.multi && !matches!(f.ty.as_str(), "object" | "nested")).map(|f| (f.path.clone(), f.ty.clone())).collect()
        };
        ui.horizontal(|ui| {
            ui.label(RichText::new(crate::i18n::t("TRƯỜNG")).size(11.0).family(crate::theme::semibold()).color(p.fg3));
            ui.label(RichText::new(fields.len().to_string()).size(11.0).color(p.fg3));
            if !self.s_cols.is_empty() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button(crate::i18n::t("Bỏ chọn")).on_hover_text(crate::i18n::t("Hiện cả document")).clicked() {
                        self.s_cols.clear();
                    }
                });
            }
        });
        ui.add(field(egui::TextEdit::singleline(&mut self.s_field_filter).align(egui::Align2::LEFT_CENTER)).hint_text(crate::i18n::t("Lọc trường…")).desired_width(f32::INFINITY));
        ui.add_space(4.0);
        let f = self.s_field_filter.to_lowercase();
        let mut toggle: Option<String> = None;
        let mut filter: Option<(String, Value, bool)> = None;
        egui::ScrollArea::vertical().id_salt("es-fields").auto_shrink(false).show(ui, |ui| {
            for (name, ty) in fields.iter().filter(|(n, _)| f.is_empty() || n.to_lowercase().contains(&f)) {
                let on = self.s_cols.contains(name);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    let mut c = on;
                    if ui.checkbox(&mut c, "").changed() {
                        toggle = Some(name.clone());
                    }
                    type_chip(ui, p, ty);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // The field's frequent values, counted in the documents already here.
                        let b = kit::icon_btn(ui, p, "sort", crate::i18n::t("Giá trị phổ biến của trường này trong trang"));
                        egui::Popup::menu(&b).show(|ui| values_menu(ui, p, &self.s_docs, name, &mut filter));
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            let r = ui.add(egui::Label::new(RichText::new(name).monospace().size(12.0).color(if on { p.accent } else { p.fg })).truncate().sense(egui::Sense::click()));
                            if r.on_hover_text(if ty.is_empty() { name.clone() } else { format!("{name} · {ty}") }).clicked() {
                                toggle = Some(name.clone());
                            }
                        });
                    });
                });
            }
        });
        if let Some(n) = toggle {
            match self.s_cols.iter().position(|c| *c == n) {
                Some(i) => {
                    self.s_cols.remove(i);
                }
                None => self.s_cols.push(n),
            }
        }
        if let Some((f, v, negate)) = filter {
            self.filter_on(ctx, &f, &v, negate);
        }
    }

    /// Adds a filter on a value to the query and searches (a JSON query is left to its author).
    fn filter_on(&mut self, ctx: &egui::Context, f: &str, v: &Value, negate: bool) {
        if self.s_query.trim_start().starts_with('{') {
            kit::toast(ctx, kit::Kind::Info, crate::i18n::t("Truy vấn đang là JSON: hãy thêm điều kiện vào đó."));
        } else {
            self.s_query = add_filter(&self.s_query, f, v, negate);
            self.search_new(ctx);
        }
    }

    /// Discover's hits: the time column, then the chosen fields (or the whole document). A click
    /// on a row opens the document.
    fn hits_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        // Aggregations alone ("size": 0) take the page: "no document matches" under them was wrong.
        let alone = self.s_docs.is_empty() && self.s_aggs.is_some();
        let aggs_h = if alone { (ui.available_height() - 40.0).max(120.0) } else { 220.0 };
        if let Some(a) = &self.s_aggs {
            egui::CollapsingHeader::new(RichText::new(crate::i18n::t("Tổng hợp (aggregations)")).family(crate::theme::semibold())).id_salt("es-aggs").default_open(true).show(ui, |ui| {
                egui::ScrollArea::vertical().id_salt("es-aggs-s").max_height(aggs_h).show(ui, |ui| {
                    json_root(ui, &TreeOpts { p, open: 2, discover: false }, egui::Id::NULL.with("es-aggs"), a, &mut None);
                });
            });
        }
        if alone {
            return;
        }
        if self.s_docs.is_empty() {
            // What narrows the search, each with a button to drop it.
            let timed = self.s_time.is_some() && (self.s_span.is_some() || self.s_range > 0);
            let query = !self.s_query.trim().is_empty();
            let (mut all_time, mut no_query) = (false, false);
            kit::empty_state(ui, p, "search", crate::i18n::t("Không có document nào khớp."), "", |ui| {
                if timed || query {
                    kit::centered_row(ui, |ui| {
                        if timed && kit::btn(ui, p, "clock", crate::i18n::t("Mọi thời gian")).clicked() {
                            all_time = true;
                        }
                        if query && kit::btn(ui, p, "x", crate::i18n::t("Xoá truy vấn")).clicked() {
                            no_query = true;
                        }
                    });
                }
            });
            if all_time {
                self.s_span = None;
                self.s_range = 0;
            }
            if no_query {
                self.s_query.clear();
            }
            if all_time || no_query {
                self.search_new(ctx);
            }
            return;
        }
        let docs = std::mem::take(&mut self.s_docs);
        let time = self.s_time.clone();
        let cols = self.s_cols.clone();
        let sort = self.s_sort.clone();
        let sel = self.s_doc;
        // Columns: (field, title); the Document column has no field.
        let mut heads: Vec<(String, String)> = vec![];
        if let Some(t) = &time {
            heads.push((t.clone(), t.clone()));
        }
        if cols.is_empty() {
            heads.push((String::new(), crate::i18n::t("Document").to_string()));
        } else {
            heads.extend(cols.iter().map(|c| (c.clone(), c.clone())));
        }
        let mut sort_click: Option<String> = None;
        let mut open: Option<usize> = None;
        let mut filter: Option<(String, Value, bool)> = None;
        // A column moved left / right (-1, 1) or taken off (0).
        let mut col_act: Option<(String, isize)> = None;
        let mut tb = TableBuilder::new(ui).id_salt(("es-hits", heads.len(), time.is_some())).striped(true).resizable(true).sense(egui::Sense::click()).cell_layout(egui::Layout::left_to_right(egui::Align::Center));
        if let (true, Some(i)) = (std::mem::take(&mut self.s_doc_jump), sel) {
            tb = tb.scroll_to_row(i, None);
        }
        for i in 0..heads.len() {
            tb = tb.column(if i + 1 == heads.len() {
                Column::remainder().at_least(80.0).clip(true)
            } else if i == 0 && time.is_some() {
                Column::initial(185.0).at_least(60.0).clip(true)
            } else {
                Column::initial(170.0).at_least(40.0).clip(true)
            });
        }
        tb.header(26.0, |mut h| {
            for (f, label) in &heads {
                h.col(|ui| {
                    let arrow = match &sort {
                        Some((s, d)) if s == f => {
                            if *d { " ▼" } else { " ▲" }
                        }
                        _ => "",
                    };
                    let r = ui.add(egui::Label::new(RichText::new(format!("{label}{arrow}")).family(crate::theme::semibold()).color(p.fg2)).truncate().sense(egui::Sense::click()));
                    if f.is_empty() {
                        return;
                    }
                    let own = cols.iter().position(|c| c == f);
                    let tip = if own.is_some() { crate::i18n::t("Nhấp: sắp xếp theo cột này\nChuột phải: di chuyển hoặc bỏ cột") } else { crate::i18n::t("Nhấp: sắp xếp theo cột này") };
                    let r = r.on_hover_text(format!("{f}\n{tip}")).on_hover_cursor(egui::CursorIcon::PointingHand);
                    if r.clicked() {
                        sort_click = Some(f.clone());
                    }
                    if let Some(k) = own {
                        r.context_menu(|ui| {
                            for (text, by, can) in [(crate::i18n::t("Chuyển sang trái"), -1, k > 0), (crate::i18n::t("Chuyển sang phải"), 1, k + 1 < cols.len()), (crate::i18n::t("Bỏ cột"), 0, true)] {
                                if ui.add_enabled(can, egui::Button::new(text)).clicked() {
                                    col_act = Some((f.clone(), by));
                                    ui.close();
                                }
                            }
                        });
                    }
                });
            }
        })
        .body(|body| {
            body.rows(24.0, docs.len(), |mut row| {
                let i = row.index();
                let d = &docs[i];
                row.set_selected(sel == Some(i));
                if let Some(t) = &time {
                    let raw = doc_get(d, t).unwrap_or(&NULL);
                    let (_, cell) = row.col(|ui| {
                        let shown = time_cell(raw);
                        let r = ui.add(egui::Label::new(RichText::new(shown.as_str()).monospace().size(12.0)).truncate().selectable(false));
                        // Shown in local time: the date as it is stored.
                        if let Some(s) = raw.as_str().filter(|s| *s != shown) {
                            r.on_hover_text(s);
                        }
                    });
                    cell.context_menu(|ui| cell_menu(ui, d, Some((t, raw)), &mut filter));
                }
                if cols.is_empty() {
                    let (_, cell) = row.col(|ui| {
                        ui.add(egui::Label::new(doc_job(d, time.as_deref(), p)).truncate().selectable(false));
                    });
                    cell.context_menu(|ui| cell_menu(ui, d, None, &mut filter));
                } else {
                    for c in &cols {
                        let v = doc_value(d, c);
                        let v = v.as_deref().unwrap_or(&NULL);
                        let (_, cell) = row.col(|ui| {
                            ui.add(egui::Label::new(RichText::new(val_text(v)).monospace().size(12.0)).truncate().selectable(false));
                        });
                        cell.context_menu(|ui| cell_menu(ui, d, Some((c, v)), &mut filter));
                    }
                }
                if row.response().clicked() {
                    open = Some(i);
                }
            });
        });
        self.s_docs = docs;
        if let Some(f) = sort_click {
            let desc = match &self.s_sort {
                Some((s, d)) if *s == f => !*d,
                // A new sort: newest first on the time field, A→Z on the others.
                _ => Some(f.as_str()) == self.s_time.as_deref(),
            };
            self.s_sort = Some((f, desc));
            self.s_from = 0;
            self.search(ctx);
        }
        match col_act {
            Some((f, 0)) => self.s_cols.retain(|c| *c != f),
            Some((f, by)) => move_col(&mut self.s_cols, &f, by),
            None => {}
        }
        if let Some((f, v, negate)) = filter {
            self.filter_on(ctx, &f, &v, negate);
        }
        if let Some(i) = open {
            self.s_doc = if self.s_doc == Some(i) { None } else { Some(i) };
        }
    }

    /// The open document: its source as a tree (right-click a value to filter on it), copy, delete.
    fn doc_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, i: usize, beside: bool) {
        let Some(d) = self.s_docs.get(i) else {
            self.s_doc = None;
            return;
        };
        let id = d["_id"].as_str().map(str::to_string).unwrap_or_else(|| d["_id"].to_string());
        let src = without(d, "_id");
        let time = self.s_time.as_deref().and_then(|f| doc_value(d, f)).and_then(|v| doc_time_ms(&v));
        // Editing and deleting go by id: through an alias, a pattern or a data stream the same id may
        // be in several indices, and a delete took all of them.
        let edit_in = self.concrete_index();
        let mut close = false;
        let n = self.s_docs.len();
        let mut step: Option<usize> = None;
        ui.horizontal(|ui| {
            ui.label(RichText::new(crate::i18n::t("DOCUMENT")).size(11.0).family(crate::theme::semibold()).color(p.fg3));
            // Previous / next document of the page, as Kibana's document flyout.
            let prev = doc_step(i, n, -1);
            let next = doc_step(i, n, 1);
            if ui.add_enabled(prev.is_some(), |ui: &mut egui::Ui| kit::icon_btn(ui, p, "chevron-left", crate::i18n::t("Document trước (↑)"))).clicked() {
                step = prev;
            }
            ui.label(RichText::new(format!("{} / {n}", i + 1)).size(11.5).color(p.fg3));
            if ui.add_enabled(next.is_some(), |ui: &mut egui::Ui| kit::icon_btn(ui, p, "chevron-right", crate::i18n::t("Document sau (↓)"))).clicked() {
                step = next;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if kit::icon_btn(ui, p, "x", crate::i18n::t("Đóng")).clicked() {
                    close = true;
                }
                let bin = ui.add_enabled(edit_in.is_some(), |ui: &mut egui::Ui| kit::icon_btn(ui, p, "trash", crate::i18n::t("Xoá document…")));
                let bin = bin.on_disabled_hover_text(crate::i18n::t("Chỉ xoá được khi tìm trong một index cụ thể: qua mẫu, alias hay data stream, cùng một _id có thể nằm ở nhiều index."));
                if let (true, Some(idx)) = (bin.clicked(), &edit_in) {
                    self.modal = Some(Modal::ConfirmBody {
                        text: crate::i18n::tf(format!("Xoá document {id} khỏi {idx}? Không hoàn tác được.")),
                        label: crate::i18n::t("Xoá").to_string(),
                        what: crate::i18n::t("Xoá document").to_string(),
                        method: "POST".into(),
                        path: format!("/{idx}/_delete_by_query?refresh=true"),
                        body: json!({ "query": { "ids": { "values": [id] } } }).to_string(),
                    });
                }
                if kit::icon_btn(ui, p, "copy", crate::i18n::t("Sao chép JSON")).clicked() {
                    ui.ctx().copy_text(serde_json::to_string_pretty(&src).unwrap_or_default());
                    kit::toast(ctx, kit::Kind::Info, crate::i18n::t("Đã sao chép"));
                }
                if let Some(ix) = &edit_in {
                    if kit::icon_btn(ui, p, "terminal", crate::i18n::t("Sao chép request GET của document (dán vào Console)")).clicked() {
                        ui.ctx().copy_text(format!("GET /{ix}/_doc/{}", enc(&id)));
                        kit::toast(ctx, kit::Kind::Info, crate::i18n::t("Đã sao chép"));
                    }
                }
                // Saving by id needs the one index the document is in.
                match &edit_in {
                    Some(ix) => {
                        if self.doc_req.is_some() {
                            kit::spinner(ui, 14.0, p.accent).on_hover_text(crate::i18n::t("Đang tải…"));
                        } else if kit::icon_btn(ui, p, "edit", crate::i18n::t("Sửa document…")).clicked() {
                            self.doc_req = Some((ix.clone(), id.clone(), es(ctx, &self.conn, "GET", &format!("/{ix}/_doc/{}", enc(&id)), None)));
                        }
                    }
                    None => {
                        let (r, _) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), egui::Sense::hover());
                        crate::icons::paint(ui, egui::Rect::from_center_size(r.center(), egui::vec2(16.0, 16.0)), "edit", 16.0, p.fg3.gamma_multiply(0.5));
                        ui.interact(r, ui.scope_id().with("es-doc-noedit"), egui::Sense::hover()).on_hover_text(crate::i18n::t("Chỉ sửa được khi tìm trong một index cụ thể (không phải mẫu, alias hay data stream)."));
                    }
                }
            });
        });
        let mut near: Option<i64> = None;
        crate::tb_net::bar_row(ui, false, |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // What happened around it, whatever the query (only with a time to go by).
                if time.is_some() {
                    let b = kit::btn(ui, p, "clock", crate::i18n::t("Xung quanh")).on_hover_text(crate::i18n::t("Xem mọi document gần thời điểm này, bỏ truy vấn; có nút quay về lần tìm này"));
                    egui::Popup::menu(&b).show(|ui| {
                        for m in [1, 5, 30] {
                            if ui.button(crate::i18n::tf(format!("± {m} phút"))).clicked() {
                                near = Some(m);
                                ui.close();
                            }
                        }
                    });
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let r = ui.add(egui::Label::new(RichText::new(format!("_id: {id}")).monospace().size(12.0).color(p.fg2)).truncate().sense(egui::Sense::click()));
                    if r.on_hover_text(crate::i18n::t("Nhấp để sao chép _id")).clicked() {
                        ui.ctx().copy_text(id.clone());
                        kit::toast(ctx, kit::Kind::Info, crate::i18n::t("Đã sao chép _id"));
                    }
                });
            });
        });
        ui.separator();
        let mut act = None;
        egui::ScrollArea::vertical().id_salt(("es-doc", &id)).auto_shrink(false).show(ui, |ui| {
            json_root(ui, &TreeOpts { p, open: 2, discover: true }, egui::Id::NULL.with(("es-doc", &id)), &src, &mut act);
        });
        if let (Some(ms), Some(m)) = (time, near) {
            // Alone in a narrow window the document would hide the ones around it.
            self.around(ctx, ms, &id, m, beside);
        } else if close {
            self.s_doc = None;
        } else if let Some(to) = step {
            self.s_doc = Some(to);
            self.s_doc_jump = true;
        }
        match act {
            Some(TreeAct::Filter(f, v, negate)) => self.filter_on(ctx, &f, &v, negate),
            Some(TreeAct::Column(f)) => match self.s_cols.iter().position(|c| *c == f) {
                Some(k) => {
                    self.s_cols.remove(k);
                }
                None => self.s_cols.push(f),
            },
            None => {}
        }
    }

    /// The console (Kibana Dev Tools): several requests in one editor; Ctrl+Enter runs the
    /// requests the selection touches (or the one under the cursor) in order. The text and the
    /// history are kept per connection.
    fn rest_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        let id = egui::Id::NULL.with(("es-r-body", &self.conn));
        // Taken before the editor sees it, or the Enter would also add a line; only from the
        // console editor (Ctrl+Enter elsewhere belongs to that field, or to the other pane).
        let focused = ctx.memory(|m| m.has_focus(id));
        let mut send = focused && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter));
        // Kibana's editing keys: Ctrl+I formats, Ctrl+/ comments, Ctrl+↑/↓ jump between requests.
        let (mut fmt, toggle, jump) = if focused {
            ctx.input_mut(|i| {
                let up = i.consume_key(egui::Modifiers::COMMAND, egui::Key::ArrowUp);
                let down = i.consume_key(egui::Modifiers::COMMAND, egui::Key::ArrowDown);
                (i.consume_key(egui::Modifiers::COMMAND, egui::Key::I), i.consume_key(egui::Modifiers::COMMAND, egui::Key::Slash), if up { Some(false) } else if down { Some(true) } else { None })
            })
        } else {
            (false, false, None)
        };
        let mut curl = false;
        let mut scroll_to: Option<usize> = None;
        let mut send_all = false;
        let mut stop = false;
        let reqs = console_requests(&self.r_text);
        let cur = request_at(&reqs, line_of(&self.r_text, self.r_cursor)).cloned();
        let chosen = requests_in(&reqs, line_of(&self.r_text, self.r_sel.0), line_of(&self.r_text, self.r_sel.1));
        let running = self.r_req.is_some();
        let mut insert: Option<String> = None;
        let mut snippet: Option<&'static str> = None;
        let mut clear = false;
        // A history entry right-clicked: (its index, 0 run again / 1 copy as cURL / 2 remove).
        let mut hist_act: Option<(usize, u8)> = None;
        // Narrow: the last tools are icons, so that the toolbar stays on one row and the answer
        // under the editor keeps its height.
        let slim = ui.available_width() < 700.0;
        let mut bar = |this: &mut Self, ui: &mut egui::Ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let run_label = if chosen.len() > 1 { crate::i18n::tf(format!("Chạy {} request", chosen.len())) } else { crate::i18n::t("Chạy").to_string() };
            // While one runs a click did nothing: greyed, with the reason.
            let why = crate::i18n::t("Đang chạy request khác");
            if ui.add_enabled(!running, |ui: &mut egui::Ui| kit::btn(ui, p, "play", &run_label)).on_hover_text(crate::i18n::t("Chạy các request trong vùng chọn, theo thứ tự, hoặc request tại con trỏ (Ctrl+Enter)")).on_disabled_hover_text(why).clicked() {
                send = true;
            }
            if reqs.len() > 1 && ui.add_enabled(!running, |ui: &mut egui::Ui| kit::btn(ui, p, "", crate::i18n::t("Chạy tất cả"))).on_hover_text(crate::i18n::t("Chạy mọi request của console, từ trên xuống")).on_disabled_hover_text(why).clicked() {
                send_all = true;
            }
            if running && kit::btn(ui, p, "x", crate::i18n::t("Ngừng chờ")).on_hover_text(crate::i18n::t("Không chờ câu trả lời và không gửi các request còn lại (cluster vẫn chạy hết request đã gửi)")).clicked() {
                stop = true;
            }
            kit::tb_sep(ui, p);
            let ex = kit::btn(ui, p, "chevron-down", crate::i18n::t("Ví dụ"));
            egui::Popup::menu(&ex).show(|ui| {
                ui.set_min_width(300.0);
                for (m, path, body) in EXAMPLES {
                    let r = ui.button(RichText::new(format!("{m} {path}")).monospace());
                    let r = if body.is_empty() { r } else { r.on_hover_text(RichText::new(*body).monospace()) };
                    if r.clicked() {
                        insert = Some(req_text(m, path, body));
                        ui.close();
                    }
                }
            });
            let sb = kit::btn(ui, p, "chevron-down", crate::i18n::t("Đoạn mẫu"));
            let sb = sb.on_hover_text(crate::i18n::t("Chèn một đoạn query DSL tại con trỏ"));
            egui::Popup::menu(&sb).show(|ui| {
                ui.set_min_width(240.0);
                for (label, snip) in SNIPPETS {
                    if ui.button(RichText::new(*label).monospace()).on_hover_text(RichText::new(*snip).monospace()).clicked() {
                        snippet = Some(*snip);
                        ui.close();
                    }
                }
            });
            let hist_label = crate::i18n::tf(format!("Lịch sử ({})", this.r_hist.len()));
            let hb = kit::btn(ui, p, "history", if slim { "" } else { &hist_label }).on_hover_text(hist_label.as_str());
            egui::Popup::menu(&hb).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                ui.set_min_width(380.0);
                if this.r_hist.is_empty() {
                    ui.label(RichText::new(crate::i18n::t("Chưa chạy request nào.")).color(p.fg3));
                    return;
                }
                ui.add(field(egui::TextEdit::singleline(&mut this.r_hist_filter).align(egui::Align2::LEFT_CENTER)).hint_text(crate::i18n::t("Lọc lịch sử…")).desired_width(f32::INFINITY));
                ui.add_space(4.0);
                let f = this.r_hist_filter.trim().to_lowercase();
                let now = chrono::Utc::now().timestamp();
                let mut shown = 0usize;
                egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                    for (k, h) in this.r_hist.iter().enumerate().rev().filter(|(_, h)| f.is_empty() || format!("{} {} {}", h.method, h.path, h.body).to_lowercase().contains(&f)) {
                        shown += 1;
                        let mut job = egui::text::LayoutJob::default();
                        job.append(&format!("{} {}", h.method, h.path), 0.0, egui::text::TextFormat { font_id: egui::FontId::monospace(12.5), color: p.fg, ..Default::default() });
                        let age = hist_age(h.at, now);
                        if !age.is_empty() {
                            job.append(&format!("   {age}"), 0.0, egui::text::TextFormat { font_id: egui::FontId::proportional(11.0), color: p.fg3, ..Default::default() });
                        }
                        let r = ui.add(egui::Button::new(job).frame(false).truncate()).on_hover_text(RichText::new(req_text(&h.method, &h.path, &h.body)).monospace());
                        if r.clicked() {
                            insert = Some(req_text(&h.method, &h.path, &h.body));
                            ui.close();
                        }
                        r.context_menu(|ui| {
                            if ui.add_enabled(!running, egui::Button::new(crate::i18n::t("Chạy lại"))).on_disabled_hover_text(crate::i18n::t("Đang chạy request khác")).clicked() {
                                hist_act = Some((k, 0));
                                ui.close();
                            }
                            if ui.button(crate::i18n::t("Sao chép dạng cURL")).clicked() {
                                hist_act = Some((k, 1));
                                ui.close();
                            }
                            ui.separator();
                            if ui.button(crate::i18n::t("Xoá khỏi lịch sử")).clicked() {
                                hist_act = Some((k, 2));
                                ui.close();
                            }
                        });
                    }
                    if shown == 0 {
                        ui.label(RichText::new(crate::i18n::t("Không có request nào khớp.")).color(p.fg3));
                    }
                });
                ui.label(RichText::new(crate::i18n::t("Nhấp: chèn vào Console · chuột phải: chạy lại, cURL, xoá")).size(11.0).color(p.fg3));
                ui.separator();
                // The whole history goes at once: asked on a second click.
                if this.r_hist_clear {
                    ui.horizontal(|ui| {
                        if kit::danger_btn(ui, p, "trash", crate::i18n::tf(format!("Xoá {} request?", this.r_hist.len())).as_str()).clicked() {
                            clear = true;
                            this.r_hist_clear = false;
                        }
                        if kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked() {
                            this.r_hist_clear = false;
                        }
                    });
                } else if ui.button(crate::i18n::t("Xoá lịch sử")).clicked() {
                    this.r_hist_clear = true;
                }
            });
            if hb.clicked() {
                this.r_hist_clear = false;
            }
            kit::tb_sep(ui, p);
            if kit::btn(ui, p, "braces", if slim { "" } else { crate::i18n::t("Định dạng") }).on_hover_text(crate::i18n::t("Định dạng body JSON của các request được chọn, giữ thứ tự khoá (Ctrl+I)")).clicked() {
                fmt = true;
            }
            if ui.add_enabled(!chosen.is_empty(), |ui: &mut egui::Ui| kit::btn(ui, p, "terminal", if slim { "" } else { "cURL" })).on_hover_text(crate::i18n::t("Sao chép các request được chọn dạng lệnh cURL ($ES_URL là địa chỉ cluster)")).clicked() {
                curl = true;
            }
            kit::icon_btn(ui, p, "keyboard", crate::i18n::t("Phím tắt Console:\nCtrl+Enter — chạy request tại con trỏ / vùng chọn\nCtrl+I — định dạng body JSON\nCtrl+/ — bật / tắt chú thích các dòng\nCtrl+↑ / Ctrl+↓ — request trước / sau\nEnter — xuống dòng giữ thụt lề\nTab / Enter — chèn gợi ý · Esc — đóng gợi ý"));
            match chosen.as_slice() {
                [] => {}
                _ if slim => {}
                [c] => {
                    // A long path is cut at the edge; the whole of it is in the tooltip.
                    let line = format!("{} {}", c.method, c.path);
                    ui.add(egui::Label::new(RichText::new(&line).monospace().size(12.0).color(p.fg3)).truncate()).on_hover_text(format!("{}\n{line}", crate::i18n::t("Request tại con trỏ")));
                }
                many => {
                    let list = many.iter().map(|c| format!("{} {}", c.method, c.path)).collect::<Vec<_>>().join("\n");
                    ui.label(RichText::new(crate::i18n::tf(format!("{} request được chọn", many.len()))).size(12.0).color(p.fg3)).on_hover_text(RichText::new(list).monospace());
                }
            }
        };
        // Narrow: the toolbar wraps instead of cutting off its right end.
        if ui.available_width() < NARROW {
            ui.horizontal_wrapped(|ui| bar(self, ui));
        } else {
            ui.horizontal(|ui| bar(self, ui));
        }
        if stop {
            self.r_queue.clear();
            if let (Some((_, at)), Some(run)) = (self.r_req.take(), self.r_runs.last_mut()) {
                run.ms = at.elapsed().as_millis();
                run.res = Some(Err(crate::i18n::t("Đã ngừng chờ câu trả lời. Cluster có thể vẫn đang chạy request này (xem GET /_tasks).").to_string()));
            }
        }
        if clear {
            if self.unread.hist.is_some() {
                self.retry_load();
            }
            self.r_hist.clear();
            self.hist_save();
            if let Some(e) = &self.unread.hist {
                kit::toast(ctx, kit::Kind::Error, crate::i18n::tf(format!("Không đọc được: {e}")));
            }
        }
        if let Some((k, what)) = hist_act.filter(|(k, _)| *k < self.r_hist.len()) {
            let req = hist_req(&self.r_hist[k]);
            match what {
                // Through console_start: a request that deletes data still asks first.
                0 => self.console_start(ctx, vec![req], false),
                1 => {
                    ctx.copy_text(curl_text(&[req]));
                    kit::toast(ctx, kit::Kind::Ok, crate::i18n::tf(format!("Đã sao chép {} request dạng cURL", 1)));
                }
                _ => {
                    self.r_hist.remove(k);
                    self.hist_save();
                }
            }
        }
        if let Some(t) = insert {
            // Added at the end, with the cursor on it.
            let base = self.r_text.trim_end().to_string();
            let at = if base.is_empty() { 0 } else { base.chars().count() + 2 };
            self.r_text = if base.is_empty() { format!("{t}\n") } else { format!("{base}\n\n{t}\n") };
            self.r_cursor = at;
            self.r_sel = (at, at);
            set_cursor(ctx, id, at);
            self.r_dirty = Some(std::time::Instant::now());
        }
        if let Some(snip) = snippet {
            // At the cursor, indented like its line, the first placeholder selected.
            let (t, (a, b)) = insert_snippet(&self.r_text, self.r_cursor, snip);
            self.r_text = t;
            self.r_cursor = b;
            self.r_sel = (a, b);
            set_selection(ctx, id, a, b);
            self.r_dirty = Some(std::time::Instant::now());
        }
        if fmt {
            // From the last request up, so the lines of the ones above do not move.
            let (mut text, mut done, mut bad) = (self.r_text.clone(), 0usize, 0usize);
            for r in chosen.iter().rev().filter(|r| !r.body.is_empty()) {
                match format_request(&text, r) {
                    Some(t) => {
                        text = t;
                        done += 1;
                    }
                    None => bad += 1,
                }
            }
            if done > 0 && text != self.r_text {
                self.r_text = text;
                let at = chosen.first().map_or(0, |r| line_start(&self.r_text, r.first));
                self.r_cursor = at;
                self.r_sel = (at, at);
                set_cursor(ctx, id, at);
                self.r_dirty = Some(std::time::Instant::now());
            }
            if bad > 0 {
                kit::toast(ctx, kit::Kind::Error, crate::i18n::tf(format!("Không định dạng được {bad} request: body không phải JSON hợp lệ (hoặc có dòng chú thích bên trong)")));
            } else if done == 0 {
                kit::toast(ctx, kit::Kind::Info, crate::i18n::t("Request không có body để định dạng."));
            }
        }
        if toggle {
            let (s, e) = (self.r_sel.0.min(self.r_sel.1), self.r_sel.0.max(self.r_sel.1));
            let (la, lb) = comment_lines(&self.r_text, s, e);
            let old_end = line_end(&self.r_text, la);
            self.r_text = toggle_comment(&self.r_text, la, lb);
            let (a, b) = (line_start(&self.r_text, la), line_end(&self.r_text, lb));
            // A plain cursor stays where it was in its line's text (moved by the added / removed `# `).
            let (a, b) = if s == e {
                let c = (s + line_end(&self.r_text, la)).saturating_sub(old_end).max(a);
                (c, c)
            } else {
                (a, b)
            };
            self.r_cursor = b;
            self.r_sel = (a, b);
            set_selection(ctx, id, a, b);
            self.r_dirty = Some(std::time::Instant::now());
        }
        if let Some(down) = jump {
            if let Some(l) = request_jump(&reqs, line_of(&self.r_text, self.r_cursor), down) {
                let at = line_start(&self.r_text, l);
                self.r_cursor = at;
                self.r_sel = (at, at);
                set_cursor(ctx, id, at);
                scroll_to = Some(at);
            }
        }
        if curl {
            ctx.copy_text(curl_text(&chosen));
            kit::toast(ctx, kit::Kind::Ok, crate::i18n::tf(format!("Đã sao chép {} request dạng cURL", chosen.len())));
        }
        // Completion words: the DSL, plus the fields of the index named in the path.
        let index = cur.as_ref().map(|c| c.path.trim_start_matches('/').split(['/', '?']).next().unwrap_or("").to_string()).unwrap_or_default();
        let index = if index.starts_with('_') || index.is_empty() { String::new() } else { index };
        if let Some((i, r)) = self.r_words_req.as_ref().and_then(|(i, p)| p.poll().map(|r| (i.clone(), r))) {
            self.r_words_req = None;
            self.r_words_cache.insert(i, r.map(|v| mapping_fields(&raw(&v))).unwrap_or_default());
        }
        let names: Vec<String> = self.indices.as_ref().and_then(Value::as_array).into_iter().flatten().filter_map(|i| i["index"].as_str().map(str::to_string)).collect();
        // The mapping of an index loads only for a name of the index list, once, and after
        // MAPPING_IDLE without a change: never for each prefix typed (l, lo, log…).
        if self.r_words_wait.as_ref().is_none_or(|(i, _)| *i != index) {
            self.r_words_wait = Some((index.clone(), std::time::Instant::now()));
        }
        let idle = self.r_words_wait.as_ref().map_or(std::time::Duration::ZERO, |(_, t)| t.elapsed());
        if self.r_words_req.is_none() && mapping_fetch_due(&index, &names, &self.r_words_tried, MAPPING_IDLE) {
            if idle >= MAPPING_IDLE {
                self.r_words_tried.insert(index.clone());
                self.r_words_req = Some((index.clone(), es(ctx, &self.conn, "GET", &format!("/{index}/_mapping"), None)));
            } else {
                // Wakes up when the wait is over, even without input.
                ctx.request_repaint_after(MAPPING_IDLE - idle);
            }
        }
        // The words: the fields of the index when loaded, then the DSL.
        let key = if self.r_words_cache.contains_key(&index) { index.clone() } else { String::new() };
        if self.r_words.is_empty() || self.r_words_for.as_ref() != Some(&key) {
            let fields = self.r_words_cache.get(&key).cloned().unwrap_or_default();
            self.r_words = fields.into_iter().map(|f| (f, "column")).chain(DSL.iter().map(|k| (k.to_string(), "keyword"))).collect();
            self.r_words_for = Some(key);
        }
        if (send || send_all) && !running {
            self.console_start(ctx, if send_all { reqs.clone() } else { chosen.clone() }, false);
        }
        ui.add_space(4.0);
        if self.demo == "run" && !running {
            self.demo = "";
            self.console_start(ctx, reqs.clone(), false);
        }
        let avail = ui.available_size();
        let top_down = egui::Layout::top_down(egui::Align::Min);
        // Narrow: the answer goes under the editor instead of two columns too thin to read.
        let stack = avail.x < 720.0;
        let (w, h) = if stack { (avail.x, (avail.y * 0.55).max(160.0)) } else { ((avail.x - 12.0) / 2.0, avail.y) };
        let editor = |this: &mut Self, ui: &mut egui::Ui| {
            this.r_line.keys(ctx, id, &mut this.r_text);
            this.r_complete.keys(ctx, id, &mut this.r_text);
            // Enter keeps the indent of the line (one level more after { or [).
            if ctx.memory(|m| m.has_focus(id)) && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)) {
                let (a, b) = egui::TextEdit::load_state(ctx, id).and_then(|s| s.cursor.char_range()).map_or(this.r_sel, |r| (r.primary.index.into(), r.secondary.index.into()));
                let (t, c) = enter_indent(&this.r_text, a, b);
                this.r_text = t;
                set_cursor(ctx, id, c);
                this.r_cursor = c;
                this.r_sel = (c, c);
                this.r_dirty = Some(std::time::Instant::now());
            }
            // Methods, comments and JSON in colours; made again only when the text or theme changes.
            let font = egui::TextStyle::Monospace.resolve(ui.style());
            let mut hl = std::mem::take(&mut this.r_hl);
            let mut lay = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap: f32| {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                (p.dark, p.fg.to_array(), p.accent.to_array(), font.size.to_bits()).hash(&mut h);
                let key = h.finish();
                if hl.0 != key || hl.1.text != buf.as_str() || hl.1.sections.is_empty() {
                    hl = (key, console_job(buf.as_str(), p, &font));
                }
                let mut job = hl.1.clone();
                job.wrap.max_width = wrap;
                ui.fonts_mut(|f| f.layout_job(job))
            };
            let out = egui::ScrollArea::vertical()
                .id_salt("es-r-body")
                .auto_shrink(false)
                .show(ui, |ui| {
                    let out = egui::TextEdit::multiline(&mut this.r_text)
                        .id(id)
                        .font(egui::TextStyle::Monospace)
                        .hint_text("GET /_cat/indices?v")
                        .code_editor()
                        .min_size(egui::vec2(w, h - 8.0))
                        .desired_width(w)
                        .layouter(&mut lay)
                        .show(ui);
                    if let Some(at) = scroll_to {
                        // Ctrl+↑/↓ brings the request it jumped to into view.
                        let r = out.galley.pos_from_cursor(egui::text::CCursor::new(at)).translate(out.galley_pos.to_vec2());
                        ui.scroll_to_rect(r, Some(egui::Align::TOP));
                    }
                    if let Some(cr) = out.cursor_range {
                        this.r_cursor = cr.primary.index.into();
                        this.r_sel = (cr.primary.index.into(), cr.secondary.index.into());
                    }
                    // A bar in the left margin marks the requests Ctrl+Enter runs.
                    let reqs = console_requests(&this.r_text);
                    for c in requests_in(&reqs, line_of(&this.r_text, this.r_sel.0), line_of(&this.r_text, this.r_sel.1)) {
                        let top = out.galley.pos_from_cursor(egui::text::CCursor::new(line_start(&this.r_text, c.first))).min.y;
                        let bot = out.galley.pos_from_cursor(egui::text::CCursor::new(line_start(&this.r_text, c.last))).max.y;
                        let x = out.galley_pos.x - 3.0;
                        ui.painter().rect_filled(egui::Rect::from_x_y_ranges(x - 1.0..=x + 1.0, out.galley_pos.y + top..=out.galley_pos.y + bot), 1.0, p.accent);
                    }
                    out
                })
                .inner;
            this.r_hl = hl;
            if out.response.changed() {
                this.r_dirty = Some(std::time::Instant::now());
            }
            // The request line completes methods and paths; the body completes the DSL and fields.
            let ls = line_start(&this.r_text, line_of(&this.r_text, this.r_cursor));
            let before: String = this.r_text.chars().skip(ls).take(this.r_cursor.saturating_sub(ls)).collect();
            let words: &[(String, &'static str)] = if on_request_line(&before) { &[] } else { &this.r_words };
            this.r_complete.after(ui, p, &out, id, &mut this.r_text, &[], words);
            this.r_line.after(ui, p, &out, id, &mut this.r_text, &names);
        };
        if stack {
            ui.allocate_ui_with_layout(egui::vec2(w, h), top_down, |ui| editor(self, ui));
            ui.add_space(6.0);
            let rest = ui.available_height().max(120.0);
            ui.allocate_ui_with_layout(egui::vec2(w, rest), top_down, |ui| self.response_ui(ui, p));
        } else {
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(egui::vec2(w, h), top_down, |ui| editor(self, ui));
                ui.allocate_ui_with_layout(egui::vec2(w, h), top_down, |ui| self.response_ui(ui, p));
            });
        }
    }

    /// The console's answers: one tab per request of the last run, then the answer shown.
    fn response_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        // Rows are shown as a table, an error as a card: only the text of an answer is searched.
        let as_rows = |v: &Value| v["results"][0]["columns"].as_array().map_or(0, Vec::len) > 1 || v["results"][0]["message"].is_string();
        let can_find = matches!(self.r_runs.get(self.r_show).and_then(|r| r.res.as_ref()), Some(Ok(v)) if !as_rows(v));
        if can_find && self.modal.is_none() && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F)) {
            (self.r_find.open, self.r_find.focus, self.r_tree) = (true, true, false);
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new(crate::i18n::t("KẾT QUẢ")).size(11.0).family(crate::theme::semibold()).color(p.fg3));
            if self.r_req.is_some() {
                kit::spinner(ui, 14.0, p.accent).on_hover_text(crate::i18n::t("Đang tải…"));
            }
            let Some(run) = self.r_runs.get(self.r_show) else { return };
            let Some(r) = &run.res else { return };
            let (status, ok) = status_text(r);
            let pr = pill(ui, &status, health_color(p, if ok { "green" } else { "red" }));
            // Right of the label: the tree box and the copy button; the label is cut before them.
            let tail_w = 24.0 + if can_find { 32.0 } else { 0.0 } + if r.is_ok() { text_w(ui, crate::i18n::t("Dạng cây")) + 40.0 } else { 0.0 };
            if status == "2xx" {
                // The backend keeps the code of a success to itself (see ok_status).
                pr.on_hover_text(crate::i18n::t("Thành công. Backend chưa trả mã HTTP của câu trả lời thành công."));
            }
            ui.label(RichText::new(format!("{} ms", run.ms)).size(11.5).color(p.fg3));
            let font = egui::FontId::monospace(11.5);
            let shown = elide_font(ui, &clip(&run.label, 300), ui.available_width() - tail_w - 12.0, &font);
            ui.label(RichText::new(shown).font(font).color(p.fg3)).on_hover_text(&run.label);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if kit::icon_btn(ui, p, "copy", crate::i18n::t("Sao chép kết quả")).clicked() {
                    ui.ctx().copy_text(match r {
                        Ok(_) => run.pretty.clone(),
                        Err(e) => e.clone(),
                    });
                }
                if r.is_ok() {
                    ui.checkbox(&mut self.r_tree, crate::i18n::t("Dạng cây"));
                }
                if can_find {
                    let on = self.r_find.open && !self.r_tree;
                    if kit::icon_btn_on(ui, p, "search", crate::i18n::t("Tìm trong kết quả dạng văn bản (Ctrl+F)"), on).clicked() {
                        (self.r_find.open, self.r_find.focus) = (!on, !on);
                        self.r_tree &= on;
                    }
                }
            });
        });
        if self.r_runs.len() > 1 {
            // One chip per request, coloured by its outcome.
            let mut pick = None;
            egui::ScrollArea::horizontal().id_salt("es-r-runs").max_height(30.0).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for (i, run) in self.r_runs.iter().enumerate() {
                        let (status, c) = match &run.res {
                            None => ("…".to_string(), p.fg3),
                            Some(r) => {
                                let (s, ok) = status_text(r);
                                (s, health_color(p, if ok { "green" } else { "red" }))
                            }
                        };
                        let mut job = egui::text::LayoutJob::default();
                        job.append(&format!("{}. ", i + 1), 0.0, egui::text::TextFormat { font_id: egui::FontId::proportional(11.5), color: p.fg3, ..Default::default() });
                        job.append(&status, 0.0, egui::text::TextFormat { font_id: egui::FontId::new(11.5, crate::theme::semibold()), color: c, ..Default::default() });
                        job.append(&format!("  {}", run.label), 0.0, egui::text::TextFormat { font_id: egui::FontId::monospace(11.5), color: p.fg2, ..Default::default() });
                        if ui.add(egui::Button::selectable(i == self.r_show, job)).clicked() {
                            pick = Some(i);
                        }
                    }
                });
            });
            if let Some(i) = pick {
                self.r_show = i;
            }
            ui.add_space(2.0);
        }
        let Some(run) = self.r_runs.get(self.r_show) else {
            kit::empty_state(ui, p, "terminal", RichText::new(crate::i18n::t("Đặt con trỏ vào một request (hoặc chọn nhiều request) rồi nhấn Ctrl+Enter để xem kết quả.")).color(p.fg2), "", |_| {});
            return;
        };
        match &run.res {
            None => kit::loading(ui, p, &waiting(&run.label, self.r_req.as_ref().map_or(0, |x| x.1.elapsed().as_secs()))),
            Some(Ok(v)) => {
                let rs = &v["results"][0];
                if as_rows(v) {
                    if let Some(m) = rs["message"].as_str() {
                        let text = hits_parts(m).map_or_else(|| m.to_string(), |(n, all, took)| format!("{} · {took}", crate::i18n::tf(format!("{} / {} kết quả", group(n), group(all)))));
                        ui.label(RichText::new(text).size(12.0).color(p.fg2));
                    }
                    grid_ui(ui, p, rs, ("es-rest", "r"), &[], &mut GridOut::default(), None);
                } else if self.r_tree {
                    egui::ScrollArea::vertical().id_salt("es-r-tree").auto_shrink(false).show(ui, |ui| {
                        json_root(ui, &TreeOpts { p, open: 1, discover: false }, egui::Id::NULL.with(("es-r-tree", self.r_show)), &run.shown, &mut None);
                    });
                } else {
                    let f = &mut self.r_find;
                    if f.open {
                        find_bar(ui, p, f, &run.pretty, (self.r_gen, self.r_show));
                    }
                    let find = if f.open { Some(f) } else { None };
                    json_view(ui, p, "es-r-res", &run.pretty, &mut self.r_res_hl, find);
                }
            }
            Some(Err(e)) => error_card(ui, p, e),
        }
    }

    /// Manage: aliases, index templates, ILM policies and snapshots.
    fn manage_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        let before = self.mg;
        // Narrow: the filter and the actions get a row of their own, under the sections, and a
        // row's actions become one menu.
        let page_w = ui.available_width();
        let narrow = page_w < 700.0;
        let own_row = narrow;
        let rtl = egui::Layout::right_to_left(egui::Align::Center);
        ui.horizontal(|ui| {
            kit::tabs(ui, p, &mut self.mg, &[(Mg::Aliases, "Alias"), (Mg::Templates, "Template"), (Mg::Ilm, "ILM"), (Mg::Snapshots, "Snapshot"), (Mg::Streams, "Data stream")]);
            if !own_row {
                ui.with_layout(rtl, |ui| {
                    self.manage_actions(ui, p);
                    self.manage_filter(ui, 200.0);
                });
            }
        });
        if own_row {
            ui.horizontal(|ui| {
                self.manage_filter(ui, 180.0);
                ui.with_layout(rtl, |ui| self.manage_actions(ui, p));
            });
        }
        ui.add_space(6.0);
        if self.mg != before {
            self.mg_loaded = None;
            self.mg_filter.clear();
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
                Mg::Streams => es(ctx, &c, "GET", "/_data_stream", None),
            });
        }
        if let Some(r) = self.mg_req.as_ref().and_then(Pending::poll) {
            self.mg_req = None;
            self.mg_data = Some(r.map(|v| raw(&v)));
        }
        if let Some(r) = self.mg_req2.as_ref().and_then(Pending::poll) {
            self.mg_req2 = None;
            self.mg_data2 = Some(r.map(|v| raw(&v)));
        }
        if let Some(r) = self.snaps_req.as_ref().and_then(Pending::poll) {
            self.snaps_req = None;
            self.snaps = Some(r.map(|v| raw(&v)));
        }
        // Before 7.8 there are only the legacy templates: an error on the new kind hid them.
        // Any other error is shown, above the kind that did load.
        let tpl = self.mg == Mg::Templates;
        let mut errs: Vec<String> = vec![];
        if tpl {
            errs.extend([&self.mg_data, &self.mg_data2].into_iter().flatten().filter_map(|r| r.as_ref().err()).filter(|e| !not_there(e)).cloned());
        }
        let legacy = tpl && matches!(self.mg_data2, Some(Ok(_)));
        let data = match &self.mg_data {
            // Both kinds of templates, or "no template" showed while the second was on its way.
            _ if self.mg == Mg::Templates && self.mg_req2.is_some() => {
                kit::skeleton(ui, p, 5);
                return;
            }
            Some(Err(_)) if legacy => json!({}),
            None => {
                kit::skeleton(ui, p, 5);
                return;
            }
            Some(Err(e)) => {
                // Neither kind loaded: the real failure, not the "no such endpoint" of the other.
                let again = self.retry_card(ui, p, errs.first().unwrap_or(e), false);
                if self.mg == Mg::Ilm {
                    ui.label(RichText::new(crate::i18n::t("ILM có từ Elasticsearch 6.6 (OpenSearch dùng ISM: /_plugins/_ism).")).size(12.0).color(p.fg3));
                }
                if again {
                    self.mg_loaded = None;
                }
                return;
            }
            Some(Ok(v)) => v.clone(),
        };
        for e in &errs {
            error_card(ui, p, e);
            ui.add_space(6.0);
        }
        if !errs.is_empty() {
            if kit::btn(ui, p, "refresh", crate::i18n::t("Thử lại")).clicked() {
                self.mg_loaded = None;
            }
            ui.add_space(8.0);
        }
        let mut modal = None;
        let mut confirm: Option<(String, String, String, String, Option<String>)> = None;
        let mut search_in: Option<String> = None;
        let mut rollover: Option<String> = None;
        let head = |ui: &mut egui::Ui, cols: &[&str]| {
            for c in cols {
                ui.label(RichText::new(c.to_uppercase()).size(11.0).family(crate::theme::semibold()).color(p.fg3));
            }
            ui.end_row();
        };
        let t = crate::i18n::t;
        // The filter on names and what goes with them; a section with nothing left says so.
        let f = self.mg_filter.trim().to_lowercase();
        let hit = |texts: &[&str]| f.is_empty() || texts.iter().any(|x| x.to_lowercase().contains(&f));
        let none_left = |ui: &mut egui::Ui| kit::empty_state(ui, p, "search", crate::i18n::t("Không có mục nào khớp bộ lọc."), "", |_| {});
        let col = if narrow { 12.0 } else { 24.0 };
        // A name or a pattern list in monospace, cut so that the actions stay in view.
        let mono = |ui: &mut egui::Ui, text: &str, strong: bool, max: f32| {
            let font = egui::FontId::monospace(if strong { 13.0 } else { 12.0 });
            let shown = elide_font(ui, &clip(text, 400), max, &font);
            let rt = RichText::new(shown.as_str()).font(font);
            let r = ui.label(if strong { rt.strong() } else { rt });
            if shown != text {
                r.on_hover_text(text);
            }
        };
        // How wide a name may get: a third of the page at most.
        let name_w = (page_w / 3.0).clamp(150.0, 420.0);
        // Both ways: the wide grids (data streams, snapshots) scroll sideways in a narrow window.
        egui::ScrollArea::both().id_salt("es-mg").auto_shrink(false).show(ui, |ui| match self.mg {
            Mg::Aliases => {
                let mut rows: Vec<(String, String, bool, Value)> = vec![];
                for (index, v) in data.as_object().into_iter().flatten() {
                    for (alias, a) in v["aliases"].as_object().into_iter().flatten() {
                        rows.push((alias.clone(), index.clone(), a["is_write_index"].as_bool().unwrap_or(false), a.clone()));
                    }
                }
                rows.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
                if rows.is_empty() {
                    kit::empty_state(ui, p, "list", t("Chưa có alias. Tạo bằng nút + Alias mới, hoặc từ menu của một index."), "", |_| {});
                    return;
                }
                rows.retain(|r| hit(&[&r.0, &r.1]));
                if rows.is_empty() {
                    none_left(ui);
                    return;
                }
                egui::Grid::new("es-al").striped(true).num_columns(4).spacing([col, 6.0]).show(ui, |ui| {
                    head(ui, &["alias", "index", crate::i18n::t("ghi"), ""]);
                    for (alias, index, w, a) in &rows {
                        mono(ui, alias, true, name_w);
                        mono(ui, index, false, name_w);
                        ui.horizontal(|ui| {
                            if *w {
                                ui.label("✓");
                            }
                            // An alias with a filter shows only part of the index.
                            if let Some(q) = a.get("filter") {
                                tag(ui, p, "filter").on_hover_text(serde_json::to_string_pretty(q).unwrap_or_default());
                            }
                        });
                        match row_actions(ui, p, narrow, &[("JSON", true, "", false), (t("Gỡ"), true, "", true)]) {
                            Some(0) => modal = Some(json_modal(format!("{alias} → {index}"), a)),
                            Some(_) => {
                                let body = json!({ "actions": [ { "remove": { "index": index, "alias": alias } } ] }).to_string();
                                modal = Some(Modal::ConfirmBody { text: crate::i18n::tf(format!("Gỡ alias {alias} khỏi {index}? Document không bị xoá, nhưng ứng dụng đọc / ghi qua alias này sẽ không thấy index nữa.")), label: t("Gỡ").to_string(), what: format!("{} {alias}", t("Gỡ alias")), method: "POST".into(), path: "/_aliases".into(), body });
                            }
                            None => {}
                        }
                        ui.end_row();
                    }
                });
            }
            Mg::Templates => {
                let mut rows: Vec<(String, String, String, &'static str, Value)> = vec![];
                for tpl in data["index_templates"].as_array().into_iter().flatten() {
                    let it = &tpl["index_template"];
                    let pats = it["index_patterns"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")).unwrap_or_default();
                    rows.push((tpl["name"].as_str().unwrap_or("").to_string(), pats, it["priority"].to_string().replace("null", ""), "index", it.clone()));
                }
                for (name, it) in self.mg_data2.as_ref().and_then(|r| r.as_ref().ok()).and_then(Value::as_object).into_iter().flatten() {
                    let pats = it["index_patterns"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")).unwrap_or_default();
                    rows.push((name.clone(), pats, it["order"].to_string().replace("null", ""), "legacy", it.clone()));
                }
                // System templates (names starting with "." ) last.
                rows.sort_by_key(|r| (r.0.starts_with('.'), r.0.clone()));
                if rows.is_empty() {
                    // Not read is not "none".
                    if errs.is_empty() {
                        kit::empty_state(ui, p, "list", t("Chưa có template."), "", |_| {});
                    }
                    return;
                }
                rows.retain(|r| hit(&[&r.0, &r.1]));
                if rows.is_empty() {
                    none_left(ui);
                    return;
                }
                egui::Grid::new("es-tpl").striped(true).num_columns(5).spacing([col, 6.0]).show(ui, |ui| {
                    head(ui, &[crate::i18n::t("tên"), crate::i18n::t("mẫu"), crate::i18n::t("ưu tiên"), crate::i18n::t("loại"), ""]);
                    for (name, pats, prio, kind, v) in &rows {
                        mono(ui, name, true, name_w);
                        mono(ui, pats, false, name_w);
                        ui.label(prio.as_str());
                        ui.label(RichText::new(*kind).size(11.5).color(p.fg3));
                        let base = if *kind == "index" { "/_index_template" } else { "/_template" };
                        match row_actions(ui, p, narrow, &[("JSON", true, "", false), (t("Sửa"), true, "", false), (t("Xoá"), true, "", true)]) {
                            Some(0) => modal = Some(json_modal(name.clone(), v)),
                            Some(1) => {
                                let bare = v["composed_of"].as_array().is_none_or(Vec::is_empty);
                                let body = if bare { without(v, "composed_of") } else { v.clone() };
                                modal = Some(Modal::Editor { title: format!("Template {name}"), method: "PUT".into(), path: format!("{base}/{name}"), body: serde_json::to_string_pretty(&body).unwrap_or_default() });
                            }
                            Some(_) => confirm = Some((format!("{} {name}?", t("Xoá template")), t("Xoá").into(), "DELETE".into(), format!("{base}/{name}"), None)),
                            None => {}
                        }
                        ui.end_row();
                    }
                });
            }
            Mg::Ilm => {
                let mut rows: Vec<(&String, &Value)> = data.as_object().into_iter().flatten().collect();
                rows.sort_by_key(|r| (r.0.starts_with('.'), r.0.clone()));
                if rows.is_empty() {
                    kit::empty_state(ui, p, "timer", t("Chưa có policy."), "", |_| {});
                    return;
                }
                rows.retain(|r| hit(&[r.0]));
                if rows.is_empty() {
                    none_left(ui);
                    return;
                }
                egui::Grid::new("es-ilm").striped(true).num_columns(5).spacing([col, 6.0]).show(ui, |ui| {
                    head(ui, &["policy", crate::i18n::t("các pha"), crate::i18n::t("phiên bản"), "index", ""]);
                    for (name, v) in rows {
                        let phases = v["policy"]["phases"].as_object().map(phase_order).unwrap_or_default().join(" → ");
                        let used = v["in_use_by"]["indices"].as_array().map_or(0, Vec::len);
                        mono(ui, name, true, name_w);
                        ui.label(RichText::new(phases).size(12.0));
                        ui.label(v["version"].as_u64().map(|n| n.to_string()).unwrap_or_default());
                        ui.label(used.to_string());
                        match row_actions(ui, p, narrow, &[("JSON", true, "", false), (t("Sửa"), true, "", false), (t("Xoá"), used == 0, t("Policy đang được index dùng"), true)]) {
                            Some(0) => modal = Some(json_modal(name.clone(), v)),
                            Some(1) => {
                                let body = json!({ "policy": v["policy"] });
                                modal = Some(Modal::Editor { title: format!("ILM {name}"), method: "PUT".into(), path: format!("/_ilm/policy/{name}"), body: serde_json::to_string_pretty(&body).unwrap_or_default() });
                            }
                            Some(_) => confirm = Some((format!("{} {name}?", t("Xoá policy")), t("Xoá").into(), "DELETE".into(), format!("/_ilm/policy/{name}"), None)),
                            None => {}
                        }
                        ui.end_row();
                    }
                });
            }
            Mg::Streams => {
                let mut list: Vec<Value> = data["data_streams"].as_array().cloned().unwrap_or_default();
                // Hidden and system streams last.
                list.sort_by_key(|s| (s["hidden"].as_bool().unwrap_or(false) || s["system"].as_bool().unwrap_or(false), s["name"].as_str().unwrap_or("").to_string()));
                if list.is_empty() {
                    kit::empty_state(ui, p, "list", t("Chưa có data stream. Data stream được tạo khi ghi vào một tên khớp index template có \"data_stream\": {}."), "", |_| {});
                    return;
                }
                list.retain(|s| hit(&[s["name"].as_str().unwrap_or(""), s["template"].as_str().unwrap_or("")]));
                if list.is_empty() {
                    none_left(ui);
                    return;
                }
                // Narrow: without the generation and the time field (both are in the row's JSON).
                let mut heads = vec!["data stream", t("sức khoẻ"), "index"];
                if !narrow {
                    heads.push(t("thế hệ"));
                }
                heads.extend(["template", "ilm"]);
                if !narrow {
                    heads.push(t("trường thời gian"));
                }
                heads.push("");
                egui::Grid::new(("es-ds", narrow)).striped(true).num_columns(heads.len()).spacing([if narrow { 12.0 } else { 20.0 }, 6.0]).show(ui, |ui| {
                    head(ui, &heads);
                    for s in &list {
                        let name = s["name"].as_str().unwrap_or("");
                        let st = s["status"].as_str().unwrap_or("").to_lowercase();
                        mono(ui, name, true, name_w);
                        if st.is_empty() {
                            ui.label("");
                        } else {
                            pill(ui, &st, health_color(p, &st));
                        }
                        ui.label(s["indices"].as_array().map_or(0, Vec::len).to_string());
                        if !narrow {
                            ui.label(num(&s["generation"]).to_string());
                        }
                        let sub_w = if narrow { 90.0 } else { 160.0 };
                        mono(ui, s["template"].as_str().unwrap_or(""), false, sub_w);
                        mono(ui, s["ilm_policy"].as_str().unwrap_or(""), false, sub_w);
                        if !narrow {
                            mono(ui, s["timestamp_field"]["name"].as_str().unwrap_or(""), false, sub_w);
                        }
                        match row_actions(ui, p, narrow, &[("JSON", true, "", false), (t("Tìm"), true, "", false), (t("Rollover"), true, "", false), (t("Xoá"), true, "", true)]) {
                            Some(0) => modal = Some(json_modal(name.to_string(), s)),
                            Some(1) => search_in = Some(name.to_string()),
                            Some(2) => rollover = Some(name.to_string()),
                            // Its backing indices go with it: the name is typed to confirm.
                            Some(_) => confirm = Some((crate::i18n::tf(format!("Xoá data stream {name} cùng mọi backing index của nó?")), t("Xoá").into(), "DELETE".into(), format!("/_data_stream/{name}"), Some(name.to_string()))),
                            None => {}
                        }
                        ui.end_row();
                    }
                });
            }
            Mg::Snapshots => {
                let repos: Vec<(&String, &Value)> = data.as_object().into_iter().flatten().collect();
                if repos.is_empty() {
                    kit::empty_state(ui, p, "database", t("Chưa có repository. Tạo một repository (cần path.repo trong elasticsearch.yml với loại fs)."), "", |_| {});
                    return;
                }
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(crate::i18n::t("REPOSITORY")).size(11.0).family(crate::theme::semibold()).color(p.fg3));
                    for (name, v) in &repos {
                        let on = self.snap_repo == **name;
                        if ui.selectable_label(on, format!("{name}  ·  {}", v["type"].as_str().unwrap_or(""))).clicked() && !on {
                            self.snap_repo = (*name).clone();
                            self.snaps = None;
                            // The list of the other repository may still be on its way.
                            self.snaps_req = None;
                        }
                    }
                });
                if self.snap_repo.is_empty() || !repos.iter().any(|r| *r.0 == self.snap_repo) {
                    self.snap_repo = repos[0].0.clone();
                    self.snaps = None;
                    self.snaps_req = None;
                }
                if self.snaps.is_none() && self.snaps_req.is_none() {
                    self.snaps_req = Some(es(ctx, &self.conn, "GET", &format!("/_snapshot/{}/_all", self.snap_repo), None));
                }
                ui.add_space(6.0);
                match &self.snaps {
                    None => kit::skeleton(ui, p, 3),
                    Some(Err(e)) => {
                        if self.retry_card(ui, p, e, false) {
                            self.snaps = None;
                        }
                    }
                    Some(Ok(v)) => {
                        let mut list: Vec<Value> = v["snapshots"].as_array().cloned().unwrap_or_default();
                        list.reverse();
                        if list.is_empty() {
                            kit::empty_state(ui, p, "save", t("Repository chưa có snapshot."), "", |_| {});
                            return;
                        }
                        list.retain(|s| hit(&[s["snapshot"].as_str().unwrap_or(""), s["state"].as_str().unwrap_or("")]));
                        if list.is_empty() {
                            none_left(ui);
                            return;
                        }
                        egui::Grid::new("es-snap").striped(true).num_columns(6).spacing([col, 6.0]).show(ui, |ui| {
                            head(ui, &["snapshot", crate::i18n::t("trạng thái"), "index", crate::i18n::t("bắt đầu"), crate::i18n::t("thời lượng"), ""]);
                            for s in &list {
                                let name = s["snapshot"].as_str().unwrap_or("");
                                let state = s["state"].as_str().unwrap_or("");
                                mono(ui, name, true, if narrow { 130.0 } else { name_w });
                                pill(ui, state, match state {
                                    "SUCCESS" => health_color(p, "green"),
                                    "IN_PROGRESS" | "PARTIAL" => health_color(p, "yellow"),
                                    _ => health_color(p, "red"),
                                });
                                ui.label(s["indices"].as_array().map_or(0, Vec::len).to_string());
                                let at = s["start_time"].as_str().unwrap_or("");
                                let r = ui.label(RichText::new(local_text(at)).size(12.0));
                                if !at.is_empty() {
                                    r.on_hover_text(format!("{at} (UTC)"));
                                }
                                ui.label(if state == "IN_PROGRESS" { "…".to_string() } else { dur_text(s["duration_in_millis"].as_f64().unwrap_or(0.0)) });
                                match row_actions(ui, p, narrow, &[("JSON", true, "", false), (t("Khôi phục"), state != "IN_PROGRESS", t("Snapshot đang chạy"), false), (t("Xoá"), true, "", true)]) {
                                    Some(0) => modal = Some(json_modal(name.to_string(), s)),
                                    Some(1) => {
                                        let body = "{\n  \"indices\": \"*\",\n  \"ignore_unavailable\": true,\n  \"include_global_state\": false,\n  \"rename_pattern\": \"(.+)\",\n  \"rename_replacement\": \"restored-$1\"\n}";
                                        modal = Some(Modal::Editor { title: format!("{} {name}", t("Khôi phục")), method: "POST".into(), path: format!("/_snapshot/{}/{name}/_restore", self.snap_repo), body: body.into() });
                                    }
                                    Some(_) => confirm = Some((format!("{} {name}?", t("Xoá snapshot")), t("Xoá").into(), "DELETE".into(), format!("/_snapshot/{}/{name}", self.snap_repo), None)),
                                    None => {}
                                }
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
        if let Some((text, label, method, path, need)) = confirm {
            self.modal = Some(confirm_modal(text, &label, &method, path, need));
        }
        if let Some(n) = rollover {
            // A new write index that cannot be merged back: asked first.
            self.modal = Some(confirm_modal(crate::i18n::tf(format!("Rollover {n}? Cluster tạo ngay một index ghi mới cho data stream này.")), "Rollover", "POST", format!("/{n}/_rollover"), None));
        }
        if let Some(n) = search_in {
            self.s_index = n;
            self.s_from = 0;
            self.view = View::Search;
            self.search_new(ctx);
        }
    }

    /// The filter box of Manage: a cluster comes with dozens of its own templates and policies.
    fn manage_filter(&mut self, ui: &mut egui::Ui, w: f32) {
        ui.add(field(egui::TextEdit::singleline(&mut self.mg_filter).align(egui::Align2::LEFT_CENTER)).id_salt("es-mg-filter").hint_text(crate::i18n::t("Lọc theo tên…")).desired_width(w));
    }

    /// Manage's actions, right to left: the section's "new" editor, a snapshot. The header's
    /// reload (F5) reloads the section too.
    fn manage_actions(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let new = match self.mg {
            // Moving an alias from one index to another in one request is what aliases are for.
            Mg::Aliases => Some((crate::i18n::t("Alias mới"), "POST", "/_aliases", "{\n  \"actions\": [\n    { \"add\": { \"index\": \"my-index-v2\", \"alias\": \"my-alias\" } }\n  ]\n}")),
            Mg::Templates => Some((crate::i18n::t("Template mới"), "PUT", "/_index_template/my-template", "{\n  \"index_patterns\": [\"logs-*\"],\n  \"priority\": 100,\n  \"template\": {\n    \"settings\": { \"number_of_shards\": 1 },\n    \"mappings\": { \"properties\": { \"@timestamp\": { \"type\": \"date\" } } }\n  }\n}")),
            Mg::Ilm => Some((crate::i18n::t("Policy ILM mới"), "PUT", "/_ilm/policy/my-policy", "{\n  \"policy\": {\n    \"phases\": {\n      \"hot\": { \"actions\": { \"rollover\": { \"max_age\": \"7d\", \"max_size\": \"50gb\" } } },\n      \"delete\": { \"min_age\": \"30d\", \"actions\": { \"delete\": {} } }\n    }\n  }\n}")),
            Mg::Snapshots => Some((crate::i18n::t("Repository mới"), "PUT", "/_snapshot/my-repo", "{\n  \"type\": \"fs\",\n  \"settings\": { \"location\": \"my-repo\" }\n}")),
            Mg::Streams => None,
        };
        if let Some((title, m, path, body)) = new {
            if ui.add(kit::primary(format!("+ {title}"), p).min_size(egui::vec2(0.0, 30.0))).clicked() {
                self.modal = Some(Modal::Editor { title: title.to_string(), method: m.into(), path: path.into(), body: body.into() });
            }
        }
        if self.mg == Mg::Snapshots && !self.snap_repo.is_empty() && kit::btn(ui, p, "", crate::i18n::t("Tạo snapshot")).clicked() {
            let name = format!("snap-{}", chrono::Local::now().format("%Y%m%d-%H%M%S"));
            self.modal = Some(Modal::Editor {
                title: crate::i18n::t("Tạo snapshot").to_string(),
                method: "PUT".into(),
                path: format!("/_snapshot/{}/{name}?wait_for_completion=false", self.snap_repo),
                body: "{\n  \"indices\": \"*\",\n  \"ignore_unavailable\": true,\n  \"include_global_state\": false\n}".into(),
            });
        }
    }

    fn modal_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        if self.modal.is_none() {
            (self.modal_err, self.modal_base, self.modal_ask) = (None, None, false);
            if let Some((m, e)) = self.refused.pop_front() {
                self.modal = Some(m);
                self.modal_err = Some(e);
                // Nothing of it is saved anywhere: closing asks.
                self.modal_base = Some(String::new());
            }
        }
        let Some(mut m) = self.modal.take() else { return };
        // What was typed is compared with what the dialog opened with: a click beside it, or Esc,
        // threw a whole mapping or document away.
        if self.modal_base.is_none() {
            self.modal_base = modal_text(&m);
        }
        // A write on production asks: the dialogs without a second step hold theirs for one.
        let writes = matches!(m, Modal::Confirm { .. } | Modal::ConfirmBody { .. } | Modal::ConsoleConfirm { .. } | Modal::DocEdit { .. } | Modal::Editor { .. } | Modal::Create { .. } | Modal::Alias { .. });
        let guarded = writes && crate::dbx::needs_confirm(&self.conn);
        let prod = guarded && crate::dbx::env_of(&self.conn) == "prod";
        let run_label = if prod { crate::i18n::t("Chạy trên production") } else { crate::i18n::t("Vẫn chạy") };
        let mut held = self.modal_held.take().filter(|h| modal_text(&m).as_ref() == Some(&h.1));
        let mut held_go = false;
        let err = self.modal_err.clone();
        let mut ask = self.modal_ask;
        let mut close = false;
        let mut run: Option<(String, String, String, Option<String>)> = None;
        // Another modal that replaces this one (settings → their editor).
        let mut next: Option<Modal> = None;
        let mut console_go: Option<Vec<ConsoleReq>> = None;
        // A mapping field sent to Discover's query builder: (index, field).
        let mut to_builder: Option<(String, String)> = None;
        // The `_cat/indices` rows a comparison shows.
        let cmp_rows: Vec<Value> = if matches!(m, Modal::Compare { .. }) { self.indices.as_ref().and_then(Value::as_array).cloned().unwrap_or_default() } else { vec![] };
        // The dialogs' scrolling parts, shorter with an error or a question above them.
        let screen_h = ctx.content_rect().height() - if err.is_some() { 110.0 } else { 0.0 } - if ask { 38.0 } else { 0.0 } - if guarded { 32.0 } else { 0.0 } - if held.is_some() { 70.0 } else { 0.0 };
        let edge = if prod { Stroke::new(2.0, crate::dbx::env_color("prod").unwrap_or(kit::RED)) } else { Stroke::new(1.0, p.border) };
        let r = egui::Modal::new(egui::Id::NULL.with("es-modal")).frame(egui::Frame::new().fill(p.bg).stroke(edge).corner_radius(10).inner_margin(18)).show(ctx, |ui| {
            if guarded {
                // As wide as the dialog under it, which sets its own width only afterwards.
                ui.set_width(fit_width(modal_width(&m), ctx.content_rect().width()));
                prod_note(ui, p, prod);
            }
            if let Some(((_, method, path, _), _)) = &held {
                ui.add(egui::Label::new(RichText::new(format!("{method} {path}")).monospace().size(12.0)).wrap());
                ui.add_space(4.0);
                let mut back = false;
                ui.horizontal(|ui| {
                    held_go = kit::danger_btn(ui, p, "", run_label).clicked();
                    back = kit::btn(ui, p, "", crate::i18n::t("Sửa tiếp")).clicked();
                });
                ui.add_space(8.0);
                if back {
                    held = None;
                }
            }
            if ask {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(crate::i18n::t("Nội dung chưa gửi sẽ mất.")).color(health_color(p, "red")));
                    if kit::danger_btn(ui, p, "", crate::i18n::t("Bỏ thay đổi")).clicked() {
                        close = true;
                    }
                    if kit::btn(ui, p, "", crate::i18n::t("Sửa tiếp")).clicked() {
                        ask = false;
                    }
                });
                ui.add_space(8.0);
            }
            if let Some(e) = &err {
                // As wide as the dialog under it, which sets its own width only afterwards.
                ui.set_width(fit_width(modal_width(&m), ctx.content_rect().width()));
                error_card(ui, p, e);
                if e.contains("version_conflict") {
                    ui.label(RichText::new(crate::i18n::t("Document đã bị sửa từ lúc bạn mở: sao chép phần bạn sửa, đóng rồi mở lại để lấy bản mới.")).size(12.0).color(p.fg2));
                }
                ui.add_space(8.0);
            }
            match &mut m {
                Modal::Json { title, text, value, tree, open, gen } => {
                    ui.set_width(fit_width(720.0, ctx.content_rect().width()));
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(title.as_str()).family(crate::theme::semibold()).size(16.0));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let mut mode = *tree;
                            kit::seg(ui, p, &mut mode, &[(true, crate::i18n::t("Cây")), (false, "JSON")]);
                            *tree = mode;
                            if *tree {
                                // A new generation of ids makes every node take the new default.
                                if kit::icon_btn(ui, p, "collapse", crate::i18n::t("Thu gọn hết")).clicked() {
                                    *open = 1;
                                    *gen += 1;
                                }
                                if kit::icon_btn(ui, p, "chevron-down", crate::i18n::t("Mở hết")).clicked() {
                                    *open = usize::MAX;
                                    *gen += 1;
                                }
                            }
                        });
                    });
                    ui.add_space(8.0);
                    if *tree {
                        egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(8).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            egui::ScrollArea::vertical().id_salt("es-json-tree").max_height(fit_height(480.0, screen_h, 190.0)).auto_shrink([false, true]).show(ui, |ui| {
                                json_root(ui, &TreeOpts { p, open: *open, discover: false }, egui::Id::NULL.with(("es-json-modal", title.as_str(), *gen)), value, &mut None);
                            });
                        });
                        ui.label(RichText::new(crate::i18n::t("Chuột phải một giá trị để sao chép nó hoặc tên trường.")).size(11.5).color(p.fg3));
                    } else {
                        egui::ScrollArea::both().max_height(fit_height(480.0, screen_h, 190.0)).show(ui, |ui| {
                            ui.add(egui::TextEdit::multiline(text).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY).code_editor());
                        });
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if kit::btn(ui, p, "copy", crate::i18n::t("Sao chép JSON")).clicked() {
                            ui.ctx().copy_text(text.clone());
                            kit::toast(ui.ctx(), kit::Kind::Info, crate::i18n::t("Đã sao chép"));
                        }
                        if kit::btn(ui, p, "", crate::i18n::t("Đóng")).clicked() {
                            close = true;
                        }
                    });
                }
                Modal::Compare { a, b, rows, only_diff, filter } => {
                    ui.set_width(fit_width(780.0, ctx.content_rect().width()));
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(crate::i18n::t("So sánh index")).family(crate::theme::semibold()).size(16.0));
                        ui.label(RichText::new(crate::i18n::t("chỉ đọc")).size(11.5).color(p.fg3));
                    });
                    ui.add_space(8.0);
                    let ra = cmp_rows.iter().find(|r| r["index"].as_str() == Some(a.as_str()));
                    let rb = cmp_rows.iter().find(|r| r["index"].as_str() == Some(b.as_str()));
                    let diff_c = health_color(p, "yellow");
                    egui::Grid::new("es-cmp-stats").striped(true).num_columns(3).spacing([24.0, 5.0]).min_col_width(140.0).show(ui, |ui| {
                        ui.label("");
                        ui.label(RichText::new(a.as_str()).monospace().strong().color(health_color(p, "red")));
                        ui.label(RichText::new(b.as_str()).monospace().strong().color(health_color(p, "green")));
                        ui.end_row();
                        for (key, label) in CMP_STATS {
                            let val = |r: Option<&Value>| match r.and_then(|r| r[*key].as_str()) {
                                Some(at) if *key == "creation.date.string" => local_text(at),
                                _ => cmp_value(r, key),
                            };
                            let (x, y) = (val(ra), val(rb));
                            let c = if x != y { diff_c } else { p.fg };
                            ui.label(RichText::new(crate::i18n::t(label)).color(p.fg2));
                            ui.label(RichText::new(&x).monospace().color(c));
                            ui.label(RichText::new(&y).monospace().color(c));
                            ui.end_row();
                        }
                        if let Some(Ok(list)) = rows {
                            ui.label(RichText::new(crate::i18n::t("Số trường")).color(p.fg2));
                            let (na, nb) = (list.iter().filter(|r| r.a.is_some()).count(), list.iter().filter(|r| r.b.is_some()).count());
                            let c = if na != nb { diff_c } else { p.fg };
                            ui.label(RichText::new(na.to_string()).monospace().color(c));
                            ui.label(RichText::new(nb.to_string()).monospace().color(c));
                            ui.end_row();
                        }
                    });
                    ui.add_space(10.0);
                    match rows {
                        None => kit::loading(ui, p, crate::i18n::t("Đang đọc mapping…")),
                        Some(Err(e)) => error_card(ui, p, e),
                        Some(Ok(list)) => {
                            let (only_a, only_b, changed) = diff_counts(list);
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(crate::i18n::t("MAPPING")).size(11.0).family(crate::theme::semibold()).color(p.fg3));
                                ui.label(RichText::new(crate::i18n::tf(format!("{only_a} chỉ ở {a} · {only_b} chỉ ở {b} · {changed} khác kiểu"))).size(12.0).color(p.fg2));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    ui.checkbox(only_diff, crate::i18n::t("Chỉ khác biệt"));
                                    ui.add(field(egui::TextEdit::singleline(filter).align(egui::Align2::LEFT_CENTER)).hint_text(crate::i18n::t("Lọc trường…")).desired_width(170.0));
                                });
                            });
                            ui.add_space(4.0);
                            let f = filter.trim().to_lowercase();
                            let shown: Vec<&FieldDiff> = list.iter().filter(|r| (!*only_diff || !r.same()) && (f.is_empty() || r.path.to_lowercase().contains(&f))).collect();
                            if shown.is_empty() {
                                let msg = if *only_diff && f.is_empty() { crate::i18n::t("Hai mapping giống nhau.") } else { crate::i18n::t("Không có trường nào khớp.") };
                                ui.label(RichText::new(msg).color(p.fg3));
                            } else {
                                egui::ScrollArea::vertical().id_salt("es-cmp-diff").max_height(fit_height(340.0, screen_h, 480.0)).auto_shrink([false, true]).show(ui, |ui| {
                                    egui::Grid::new("es-cmp-map").striped(true).num_columns(4).spacing([16.0, 4.0]).show(ui, |ui| {
                                        for r in shown {
                                            let (mark, c) = match (&r.a, &r.b) {
                                                (Some(_), None) => ("−", health_color(p, "red")),
                                                (None, Some(_)) => ("+", health_color(p, "green")),
                                                (Some(x), Some(y)) if x != y => ("~", diff_c),
                                                _ => ("=", p.fg3),
                                            };
                                            ui.label(RichText::new(mark).monospace().strong().color(c));
                                            let lr = ui.add(egui::Label::new(RichText::new(&r.path).monospace().color(p.fg)).sense(egui::Sense::click()));
                                            if lr.on_hover_text(crate::i18n::t("Nhấp để sao chép")).clicked() {
                                                ui.ctx().copy_text(r.path.clone());
                                            }
                                            ui.label(RichText::new(r.a.as_deref().unwrap_or("—")).monospace().size(12.0).color(if r.a.is_some() { p.fg2 } else { p.fg3 }));
                                            ui.label(RichText::new(r.b.as_deref().unwrap_or("—")).monospace().size(12.0).color(if r.b.is_some() { p.fg2 } else { p.fg3 }));
                                            ui.end_row();
                                        }
                                    });
                                });
                            }
                        }
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if let Some(Ok(list)) = rows {
                            if kit::btn(ui, p, "copy", crate::i18n::t("Sao chép khác biệt")).on_hover_text(crate::i18n::t("- chỉ ở index đầu · + chỉ ở index sau · ~ khác kiểu")).clicked() {
                                ui.ctx().copy_text(diff_text(a, b, list));
                                kit::toast(ui.ctx(), kit::Kind::Info, crate::i18n::t("Đã sao chép"));
                            }
                        }
                        if kit::btn(ui, p, "swap", crate::i18n::t("Đổi chỗ")).clicked() {
                            std::mem::swap(a, b);
                            if let Some(Ok(list)) = rows {
                                for r in list.iter_mut() {
                                    std::mem::swap(&mut r.a, &mut r.b);
                                }
                            }
                        }
                        if kit::btn(ui, p, "", crate::i18n::t("Đóng")).clicked() {
                            close = true;
                        }
                    });
                }
                Modal::Create { name, shards, replicas, mappings } => {
                    ui.set_width(fit_width(520.0, ctx.content_rect().width()));
                    ui.label(RichText::new(crate::i18n::t("Index mới")).family(crate::theme::semibold()).size(16.0));
                    ui.add_space(8.0);
                    egui::Grid::new("es-create").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                        ui.label(crate::i18n::t("Tên"));
                        let r = ui.add(field(egui::TextEdit::singleline(name).align(egui::Align2::LEFT_CENTER)).hint_text(crate::i18n::t("chữ thường, không dấu cách")).desired_width(300.0));
                        if name.is_empty() && ui.memory(|m| m.focused()).is_none() {
                            r.request_focus();
                        }
                        ui.end_row();
                        ui.label(crate::i18n::t("Số shard"));
                        ui.add(field(egui::TextEdit::singleline(shards).align(egui::Align2::LEFT_CENTER)).desired_width(60.0));
                        ui.end_row();
                        ui.label(crate::i18n::t("Số replica"));
                        ui.add(field(egui::TextEdit::singleline(replicas).align(egui::Align2::LEFT_CENTER)).desired_width(60.0));
                        ui.end_row();
                    });
                    ui.label(RichText::new(crate::i18n::t("Mappings (JSON, không bắt buộc)")).size(12.0).color(p.fg3));
                    ui.add(egui::TextEdit::multiline(mappings).font(egui::TextStyle::Monospace).desired_rows(6).desired_width(f32::INFINITY).hint_text("{ \"properties\": { \"title\": { \"type\": \"text\" } } }"));
                    let body = create_body(shards, replicas, mappings);
                    let name_err = name_error(name.trim(), true);
                    // The name's problem once something is typed (an empty name only disables the button).
                    if let Some(e) = name_err.filter(|_| !name.trim().is_empty()) {
                        ui.label(RichText::new(e).size(12.0).color(health_color(p, "red")));
                    }
                    if let Err(e) = &body {
                        ui.label(RichText::new(e).size(12.0).color(health_color(p, "red")));
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let why = name_err.unwrap_or(crate::i18n::t("Sửa lỗi ở trên trước"));
                        let b = ui.add_enabled(name_err.is_none() && body.is_ok(), kit::primary(crate::i18n::t("Tạo"), p).min_size(egui::vec2(0.0, 30.0))).on_disabled_hover_text(why);
                        if let (true, Ok(body)) = (b.clicked(), &body) {
                            run = Some((crate::i18n::tf(format!("Tạo {}", name.trim())), "PUT".into(), format!("/{}", name.trim()), Some(body.to_string())));
                            close = true;
                        }
                        if kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked() {
                            close = true;
                        }
                    });
                }
                Modal::Confirm { text, label, method, path, need, typed } => {
                    ui.set_width(fit_width(460.0, ctx.content_rect().width()));
                    ui.label(RichText::new(crate::i18n::t("Xác nhận")).family(crate::theme::semibold()).size(16.0));
                    ui.add_space(6.0);
                    egui::ScrollArea::vertical().max_height(fit_height(260.0, screen_h, 250.0)).show(ui, |ui| {
                        ui.add(egui::Label::new(text.as_str()).wrap());
                    });
                    let mut enter = false;
                    if !need.is_empty() {
                        ui.add_space(8.0);
                        ui.label(RichText::new(crate::i18n::tf(format!("Gõ \"{need}\" để xác nhận:"))).size(12.5).color(p.fg2));
                        let r = ui.add(field(egui::TextEdit::singleline(typed).align(egui::Align2::LEFT_CENTER)).font(egui::TextStyle::Monospace).hint_text(need.as_str()).desired_width(f32::INFINITY));
                        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            enter = true;
                        }
                        // Focused when the dialog opens, without taking focus back afterwards.
                        if typed.is_empty() && ui.memory(|m| m.focused()).is_none() {
                            r.request_focus();
                        }
                    }
                    // After the field: what was typed this frame counts (Enter on the last letter).
                    let ok = confirm_ok(need, typed);
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        let b = ui.add_enabled(ok, |ui: &mut egui::Ui| kit::danger_btn(ui, p, "", label.as_str()));
                        let b = b.on_disabled_hover_text(crate::i18n::tf(format!("Gõ \"{need}\" để xác nhận:")));
                        if ok && (b.clicked() || enter) {
                            // A bulk path names every index: the toast shows its start.
                            run = Some((format!("{label} {}", clip(path, 60)), method.clone(), path.clone(), None));
                            close = true;
                        }
                        if kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked() {
                            close = true;
                        }
                    });
                }
                Modal::Editor { title, method, path, body } => {
                    ui.set_width(fit_width(680.0, ctx.content_rect().width()));
                    ui.label(RichText::new(title.as_str()).family(crate::theme::semibold()).size(16.0));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        egui::ComboBox::from_id_salt("es-ed-m").width(80.0).selected_text(method.as_str()).show_ui(ui, |ui| {
                            for m in ["PUT", "POST"] {
                                ui.selectable_value(method, m.to_string(), m);
                            }
                        });
                        ui.add(field(egui::TextEdit::singleline(path).align(egui::Align2::LEFT_CENTER)).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY));
                    });
                    egui::ScrollArea::vertical().max_height(fit_height(380.0, screen_h, 240.0)).show(ui, |ui| {
                        ui.add(egui::TextEdit::multiline(body).font(egui::TextStyle::Monospace).desired_rows(16).desired_width(f32::INFINITY).code_editor());
                    });
                    let valid = body.trim().is_empty() || serde_json::from_str::<Value>(body).is_ok();
                    if !valid {
                        ui.label(RichText::new(crate::i18n::t("JSON không hợp lệ")).size(12.0).color(health_color(p, "red")));
                    }
                    // A restore over indices, settings rewritten, an index removed by alias…: said plainly.
                    let path_t = path.trim();
                    let p_path = if path_t.starts_with('/') { path_t.to_string() } else { format!("/{path_t}") };
                    let danger = console_danger(&ConsoleReq { first: 0, last: 0, method: method.clone(), path: p_path, body: body.clone() });
                    if danger {
                        ui.add_space(4.0);
                        ui.label(RichText::new(crate::i18n::t("Request này ghi đè hoặc xoá dữ liệu: kiểm tra kỹ đường dẫn và body trước khi gửi.")).size(12.0).color(health_color(p, "red")));
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let can = valid && !path_t.is_empty();
                        let b = if danger { ui.add_enabled(can, |ui: &mut egui::Ui| kit::danger_btn(ui, p, "", crate::i18n::t("Gửi"))) } else { ui.add_enabled(can, kit::primary(crate::i18n::t("Gửi"), p).min_size(egui::vec2(0.0, 30.0))) };
                        if can && b.clicked() {
                            run = Some((title.clone(), method.clone(), path.trim().to_string(), Some(body.clone())));
                            close = true;
                        }
                        if kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked() {
                            close = true;
                        }
                    });
                }
                Modal::Mapping { index, rows, json, show_json, filter } => {
                    ui.set_width(fit_width(760.0, ctx.content_rect().width()));
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{index} · Mapping")).family(crate::theme::semibold()).size(16.0));
                        ui.label(RichText::new(crate::i18n::tf(format!("{} trường", rows.len()))).size(12.0).color(p.fg3));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let mut mode = *show_json;
                            kit::seg(ui, p, &mut mode, &[(false, crate::i18n::t("Cây")), (true, "JSON")]);
                            *show_json = mode;
                            if !*show_json {
                                ui.add(field(egui::TextEdit::singleline(filter).align(egui::Align2::LEFT_CENTER)).hint_text(crate::i18n::t("Lọc trường…")).desired_width(180.0));
                            }
                        });
                    });
                    ui.add_space(6.0);
                    if *show_json {
                        egui::ScrollArea::both().max_height(fit_height(480.0, screen_h, 190.0)).show(ui, |ui| {
                            ui.add(egui::TextEdit::multiline(json).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY).code_editor());
                        });
                    } else if rows.is_empty() {
                        ui.label(RichText::new(crate::i18n::t("Index chưa có trường nào.")).color(p.fg3));
                    } else {
                        let f = filter.to_lowercase();
                        egui::ScrollArea::vertical().max_height(fit_height(480.0, screen_h, 190.0)).auto_shrink([false, true]).show(ui, |ui| {
                            egui::Grid::new("es-map").striped(true).num_columns(3).spacing([18.0, 4.0]).show(ui, |ui| {
                                for r in rows.iter().filter(|r| f.is_empty() || r.path.to_lowercase().contains(&f)) {
                                    // Filtered: full paths; else names indented as a tree.
                                    let name = if f.is_empty() { r.path.rsplit('.').next().unwrap_or(&r.path) } else { r.path.as_str() };
                                    ui.horizontal(|ui| {
                                        ui.add_space(if f.is_empty() { r.depth as f32 * 16.0 } else { 0.0 });
                                        type_chip(ui, p, &r.ty);
                                        let lr = ui.add(egui::Label::new(RichText::new(name).monospace().color(if r.multi { p.fg2 } else { p.fg })).sense(egui::Sense::click()));
                                        let lr = lr.on_hover_text(crate::i18n::tf(format!("{}\nNhấp: sao chép đường dẫn · chuột phải: thêm", r.path)));
                                        if lr.clicked() {
                                            ui.ctx().copy_text(r.path.clone());
                                            kit::toast(ui.ctx(), kit::Kind::Info, crate::i18n::tf(format!("Đã sao chép {}", r.path)));
                                        }
                                        lr.context_menu(|ui| {
                                            if ui.button(crate::i18n::t("Sao chép đường dẫn")).clicked() {
                                                ui.ctx().copy_text(r.path.clone());
                                                ui.close();
                                            }
                                            if !r.ty.is_empty() && ui.button(crate::i18n::t("Sao chép kiểu")).clicked() {
                                                ui.ctx().copy_text(r.ty.clone());
                                                ui.close();
                                            }
                                            if !matches!(r.ty.as_str(), "object" | "nested") && ui.button(crate::i18n::t("Dùng trong bộ dựng truy vấn")).clicked() {
                                                to_builder = Some((index.clone(), r.path.clone()));
                                                ui.close();
                                            }
                                        });
                                    });
                                    ui.label(RichText::new(&r.ty).monospace().size(12.0).color(type_color(&r.ty, p)));
                                    ui.label(RichText::new(&r.extra).size(11.5).color(p.fg3));
                                    ui.end_row();
                                }
                            });
                        });
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if kit::btn(ui, p, "copy", crate::i18n::t("Sao chép JSON")).clicked() {
                            ui.ctx().copy_text(json.clone());
                        }
                        if kit::btn(ui, p, "", crate::i18n::t("Đóng")).clicked() {
                            close = true;
                        }
                    });
                }
                Modal::ConfirmBody { text, label, what, method, path, body } => {
                    ui.set_width(fit_width(460.0, ctx.content_rect().width()));
                    ui.label(RichText::new(crate::i18n::t("Xác nhận")).family(crate::theme::semibold()).size(16.0));
                    ui.add_space(6.0);
                    ui.label(text.as_str());
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if kit::danger_btn(ui, p, "", label.as_str()).clicked() {
                            run = Some((what.clone(), method.clone(), path.clone(), Some(body.clone())));
                            close = true;
                        }
                        if kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked() {
                            close = true;
                        }
                    });
                }
                Modal::Settings { index, rows, defaults, json, show_json, show_defaults, filter, edit } => {
                    ui.set_width(fit_width(760.0, ctx.content_rect().width()));
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{index} · Settings")).family(crate::theme::semibold()).size(16.0));
                        ui.label(RichText::new(crate::i18n::tf(format!("{} khoá", rows.iter().filter(|r| r.value.is_some()).count()))).size(12.0).color(p.fg3));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let mut mode = *show_json;
                            kit::seg(ui, p, &mut mode, &[(false, crate::i18n::t("Cây")), (true, "JSON")]);
                            *show_json = mode;
                            if !*show_json {
                                if !defaults.is_empty() {
                                    ui.checkbox(show_defaults, crate::i18n::t("Kèm mặc định"));
                                }
                                ui.add(field(egui::TextEdit::singleline(filter).align(egui::Align2::LEFT_CENTER)).hint_text(crate::i18n::t("Lọc khoá hoặc giá trị…")).desired_width(200.0));
                            }
                        });
                    });
                    ui.add_space(6.0);
                    if *show_json {
                        egui::ScrollArea::both().max_height(fit_height(480.0, screen_h, 190.0)).show(ui, |ui| {
                            ui.add(egui::TextEdit::multiline(json).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY).code_editor());
                        });
                    } else {
                        let own = settings_filter(rows, filter);
                        let defs = if *show_defaults { settings_filter(defaults, filter) } else { vec![] };
                        egui::ScrollArea::vertical().max_height(fit_height(480.0, screen_h, 190.0)).auto_shrink([false, true]).show(ui, |ui| {
                            if own.is_empty() && defs.is_empty() {
                                ui.label(RichText::new(crate::i18n::t("Không có khoá nào khớp.")).color(p.fg3));
                            }
                            for (title, list, dim) in [("", &own, false), ("DEFAULTS", &defs, true)] {
                                if list.is_empty() {
                                    continue;
                                }
                                if !title.is_empty() {
                                    ui.add_space(8.0);
                                    ui.label(RichText::new(crate::i18n::t("MẶC ĐỊNH")).size(11.0).family(crate::theme::semibold()).color(p.fg3));
                                }
                                egui::Grid::new(("es-set", title)).striped(true).num_columns(2).spacing([18.0, 4.0]).min_col_width(220.0).show(ui, |ui| {
                                    for r in list.iter() {
                                        let name = r.path.rsplit('.').next().unwrap_or(&r.path);
                                        ui.horizontal(|ui| {
                                            ui.add_space(r.depth as f32 * 16.0);
                                            let c = if r.value.is_none() { p.fg2 } else if dim { p.fg2 } else { p.fg };
                                            let t = RichText::new(name).monospace().color(c);
                                            let t = if r.value.is_none() { t.strong() } else { t };
                                            ui.label(t).on_hover_text(r.path.as_str());
                                        });
                                        match &r.value {
                                            Some(v) => {
                                                let lr = ui.add(egui::Label::new(RichText::new(v).monospace().size(12.0).color(if dim { p.fg3 } else { p.accent })).sense(egui::Sense::click()));
                                                if lr.on_hover_text(crate::i18n::t("Nhấp để sao chép")).clicked() {
                                                    ui.ctx().copy_text(v.clone());
                                                }
                                            }
                                            None => {
                                                ui.label("");
                                            }
                                        }
                                        ui.end_row();
                                    }
                                });
                            }
                        });
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if kit::btn(ui, p, "edit", crate::i18n::t("Sửa settings…")).on_hover_text(crate::i18n::t("Gửi PUT /index/_settings với các settings động (replicas, refresh_interval…)")).clicked() {
                            next = Some(Modal::Editor { title: format!("{index} · Settings"), method: "PUT".into(), path: format!("/{index}/_settings"), body: serde_json::to_string_pretty(edit).unwrap_or_default() });
                        }
                        if kit::btn(ui, p, "copy", crate::i18n::t("Sao chép JSON")).clicked() {
                            ui.ctx().copy_text(json.clone());
                        }
                        if kit::btn(ui, p, "", crate::i18n::t("Đóng")).clicked() {
                            close = true;
                        }
                    });
                }
                Modal::DocEdit { index, id, text, seq, confirm, rounded_ok } => {
                    ui.set_width(fit_width(720.0, ctx.content_rect().width()));
                    let parsed = parse_doc(text);
                    let path = doc_put_path(index, id, *seq);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(crate::i18n::t("Sửa document")).family(crate::theme::semibold()).size(16.0));
                        ui.label(RichText::new(format!("{index} / {id}")).monospace().size(12.0).color(p.fg3));
                    });
                    ui.add_space(8.0);
                    if *confirm {
                        // The request exactly as it is sent.
                        ui.label(RichText::new(crate::i18n::t("Request sẽ gửi (thay toàn bộ _source của document):")).color(p.fg2));
                        ui.add_space(4.0);
                        let mut shown = format!("PUT {path}\n{}", parsed.as_ref().map(|v| serde_json::to_string_pretty(v).unwrap_or_default()).unwrap_or_default());
                        egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(8).show(ui, |ui| {
                            egui::ScrollArea::vertical().max_height(fit_height(380.0, screen_h, 240.0)).show(ui, |ui| {
                                ui.add(egui::TextEdit::multiline(&mut shown).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY).interactive(false).frame(egui::Frame::NONE));
                            });
                        });
                        if seq.is_some() {
                            ui.label(RichText::new(crate::i18n::t("if_seq_no: nếu document đã bị sửa từ lúc mở, cluster từ chối (409) thay vì ghi đè.")).size(11.5).color(p.fg3));
                        }
                        // The whole source is sent: a number the 64-bit reading rounded would be saved so.
                        let doubt = parsed.as_ref().ok().and_then(|v| unsure_number(text, v));
                        if let Some(at) = &doubt {
                            ui.add_space(4.0);
                            ui.add(egui::Label::new(RichText::new(crate::i18n::tf(format!("Số ở trường {at} dài hơn mức giữ được chính xác, có thể đã bị làm tròn: lưu sẽ ghi số như hiện ở trên."))).size(12.0).color(health_color(p, "red"))).wrap());
                            ui.checkbox(rounded_ok, crate::i18n::t("Tôi đã kiểm tra, vẫn lưu"));
                        }
                        let can = doubt.is_none() || *rounded_ok;
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui.add_enabled(can, kit::primary(crate::i18n::t("Gửi"), p).min_size(egui::vec2(0.0, 30.0))).on_disabled_hover_text(crate::i18n::t("Xác nhận số có thể đã bị làm tròn trước")).clicked() {
                                if let Ok(v) = &parsed {
                                    run = Some((crate::i18n::tf(format!("Lưu document {id}")), "PUT".into(), path.clone(), Some(v.to_string())));
                                    close = true;
                                }
                            }
                            if kit::btn(ui, p, "chevron-left", crate::i18n::t("Quay lại")).clicked() {
                                *confirm = false;
                            }
                        });
                    } else {
                        egui::ScrollArea::vertical().max_height(fit_height(420.0, screen_h, 220.0)).show(ui, |ui| {
                            ui.add(egui::TextEdit::multiline(text).font(egui::TextStyle::Monospace).desired_rows(18).desired_width(f32::INFINITY).code_editor());
                        });
                        ui.add_space(4.0);
                        match &parsed {
                            Ok(_) => ui.label(RichText::new(crate::i18n::t("JSON hợp lệ")).size(12.0).color(health_color(p, "green"))),
                            Err(e) => ui.label(RichText::new(e).size(12.0).color(health_color(p, "red"))),
                        };
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui.add_enabled(parsed.is_ok(), kit::primary(crate::i18n::t("Lưu…"), p).min_size(egui::vec2(0.0, 30.0))).clicked() {
                                *confirm = true;
                                *rounded_ok = false;
                            }
                            if kit::btn(ui, p, "", crate::i18n::t("Định dạng")).clicked() {
                                if let Ok(v) = &parsed {
                                    *text = serde_json::to_string_pretty(v).unwrap_or_default();
                                }
                            }
                            if kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked() {
                                close = true;
                            }
                        });
                    }
                }
                Modal::ConsoleConfirm { reqs } => {
                    ui.set_width(fit_width(520.0, ctx.content_rect().width()));
                    ui.label(RichText::new(crate::i18n::t("Xác nhận")).family(crate::theme::semibold()).size(16.0));
                    ui.add_space(6.0);
                    let what = if reqs.iter().any(console_danger) { crate::i18n::t("Các request này xoá hoặc ghi đè dữ liệu. Chạy chúng?") } else { crate::i18n::t("Các request tô đỏ thay đổi dữ liệu hoặc cấu hình. Chạy tất cả?") };
                    ui.label(what);
                    ui.add_space(6.0);
                    egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(8).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        egui::ScrollArea::vertical().max_height(fit_height(240.0, screen_h, 240.0)).show(ui, |ui| {
                            for c in reqs.iter() {
                                let col = if console_danger(c) || (guarded && console_write(c)) { health_color(p, "red") } else { p.fg2 };
                                ui.label(RichText::new(format!("{} {}", c.method, c.path)).monospace().color(col));
                            }
                        });
                    });
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if kit::danger_btn(ui, p, "play", if guarded { run_label } else { crate::i18n::t("Chạy") }).clicked() {
                            console_go = Some(reqs.clone());
                            close = true;
                        }
                        if kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked() {
                            close = true;
                        }
                    });
                }
                Modal::Alias { index, alias } => {
                    ui.set_width(fit_width(420.0, ctx.content_rect().width()));
                    ui.label(RichText::new(crate::i18n::tf(format!("Thêm alias cho {index}"))).family(crate::theme::semibold()).size(16.0));
                    ui.add_space(6.0);
                    let r = ui.add(field(egui::TextEdit::singleline(alias).align(egui::Align2::LEFT_CENTER)).hint_text(crate::i18n::t("tên alias")).desired_width(f32::INFINITY));
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    // Ready to type when the dialog opens.
                    if alias.is_empty() && ui.memory(|m| m.focused()).is_none() {
                        r.request_focus();
                    }
                    let alias_err = name_error(alias.trim(), false);
                    if let Some(e) = alias_err.filter(|_| !alias.trim().is_empty()) {
                        ui.label(RichText::new(e).size(12.0).color(health_color(p, "red")));
                    }
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        let b = ui.add_enabled(alias_err.is_none(), kit::primary(crate::i18n::t("Thêm alias"), p).min_size(egui::vec2(0.0, 30.0)));
                        if b.on_disabled_hover_text(alias_err.unwrap_or("")).clicked() || (enter && alias_err.is_none()) {
                            let body = json!({ "actions": [ { "add": { "index": index, "alias": alias.trim() } } ] });
                            run = Some((format!("Alias {}", alias.trim()), "POST".into(), "/_aliases".into(), Some(body.to_string())));
                            close = true;
                        }
                        if kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked() {
                            close = true;
                        }
                    });
                }
            }
        });
        if held_go {
            run = held.take().map(|h| h.0);
            close = true;
        } else if guarded && matches!(m, Modal::Editor { .. } | Modal::Create { .. } | Modal::Alias { .. }) {
            let write = run.as_ref().is_some_and(|(_, method, path, _)| console_write(&ConsoleReq { first: 0, last: 0, method: method.clone(), path: path.clone(), body: String::new() }));
            if write {
                held = run.take().map(|r| (r, modal_text(&m).unwrap_or_default()));
                close = false;
            }
        }
        if r.should_close() {
            // Esc on the question goes back to the text.
            let edited = modal_text(&m).is_some_and(|t| self.modal_base.as_ref() != Some(&t));
            if held.is_some() {
                held = None;
            } else if ask {
                ask = false;
            } else if edited {
                ask = true;
            } else {
                close = true;
            }
        }
        let sent = run.is_some();
        if let Some((label, method, path, body)) = run {
            self.run(ctx, label, &method, &path, body.as_deref(), false);
        }
        if let Some(reqs) = console_go {
            self.console_start(ctx, reqs, true);
        }
        if let Some((ix, f)) = to_builder {
            self.s_qb_open = true;
            match self.s_qb_rows.last_mut().filter(|r| r.field.trim().is_empty()) {
                Some(r) => r.field = f,
                None => self.s_qb_rows.push(QbRow { field: f, ..Default::default() }),
            }
            self.view = View::Search;
            if self.s_index.trim() != ix {
                self.s_index = ix;
                self.s_from = 0;
                self.search_new(ctx);
            }
            close = true;
        }
        self.modal_ask = ask;
        self.modal_held = held.filter(|_| !close);
        if close || next.is_some() {
            (self.modal_err, self.modal_base, self.modal_ask) = (None, None, false);
        }
        if close && !self.refused.is_empty() {
            // The refused dialog that waited opens at once, not at the next mouse move.
            ctx.request_repaint();
        }
        if let Some(n) = next {
            self.modal = Some(n);
        } else if !close {
            self.modal = Some(m);
        } else if sent && modal_text(&m).is_some() {
            // Kept until the cluster accepts it.
            if let Modal::DocEdit { confirm, .. } = &mut m {
                *confirm = false;
            }
            self.op_back.push((self.op_group, m));
        }
    }
}

/// What was typed in a dialog that would be a loss to lose; None for the others.
fn modal_text(m: &Modal) -> Option<String> {
    match m {
        Modal::Create { name, shards, replicas, mappings } => Some(format!("{name}\n{shards}\n{replicas}\n{mappings}")),
        Modal::Editor { method, path, body, .. } => Some(format!("{method} {path}\n{body}")),
        Modal::DocEdit { text, .. } => Some(text.clone()),
        Modal::Alias { alias, .. } => Some(alias.clone()),
        _ => None,
    }
}

/// The width those dialogs ask for.
fn modal_width(m: &Modal) -> f32 {
    match m {
        Modal::Create { .. } => 520.0,
        Modal::Editor { .. } => 680.0,
        Modal::Alias { .. } => 420.0,
        Modal::Confirm { .. } | Modal::ConfirmBody { .. } => 460.0,
        Modal::ConsoleConfirm { .. } => 520.0,
        _ => 720.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn console_splits_requests() {
        let t = "# health\nGET _cluster/health\n\nPOST /logs/_search\n{\n  \"query\": { \"match_all\": {} }\n}\n\n// note\nget /_cat/indices?v\nDELETE /x";
        let r = console_requests(t);
        assert_eq!(r.len(), 4);
        assert_eq!((r[0].method.as_str(), r[0].path.as_str(), r[0].body.as_str(), r[0].first, r[0].last), ("GET", "/_cluster/health", "", 1, 1));
        assert_eq!((r[1].path.as_str(), r[1].first, r[1].last), ("/logs/_search", 3, 6));
        assert_eq!(r[1].body, "{\n  \"query\": { \"match_all\": {} }\n}");
        assert_eq!((r[2].method.as_str(), r[2].path.as_str(), r[2].first), ("GET", "/_cat/indices?v", 9));
        assert_eq!((r[3].method.as_str(), r[3].path.as_str(), r[3].first, r[3].last), ("DELETE", "/x", 10, 10));
        // Above the first request: the first one.
        assert_eq!(request_at(&r, 0).unwrap().path, "/_cluster/health");
        assert!(console_requests("{ \"a\": 1 }\n# only a comment").is_empty());
    }

    #[test]
    fn console_cursor_picks_request() {
        let t = "GET /a\n\nPOST /b\n{\n}\n";
        let r = console_requests(t);
        assert_eq!(request_at(&r, line_of(t, 0)).unwrap().path, "/a");
        assert_eq!(request_at(&r, 1).unwrap().path, "/a");
        assert_eq!(request_at(&r, line_of(t, t.chars().count())).unwrap().path, "/b");
        assert_eq!(request_at(&[], 0), None);
        assert_eq!(line_start(t, 2), 8);
        assert_eq!(line_of(t, 8), 2);
        assert_eq!(line_start("ăb\nc", 1), 3);
        assert_eq!(req_text("GET", "/x", "  "), "GET /x");
        assert_eq!(req_text("POST", "/x", "{}\n"), "POST /x\n{}");
    }

    #[test]
    fn cluster_errors_split() {
        let e = parse_error("HTTP 404 index_not_found_exception: no such index [logs]");
        assert_eq!(e, EsError { status: Some(404), kind: "index_not_found_exception".into(), reason: "no such index [logs]".into() });
        let e = parse_error("HTTP 401: unauthorized");
        assert_eq!((e.status, e.kind.as_str(), e.reason.as_str()), (Some(401), "", "unauthorized"));
        assert_eq!(parse_error("HTTP 400 parsing_exception: unknown query [mach]").kind, "parsing_exception");
        let e = parse_error("error sending request for url (http://localhost:9200/)");
        assert_eq!((e.status, e.reason.as_str()), (None, "error sending request for url (http://localhost:9200/)"));
        assert!(error_hint(&parse_error("HTTP 404 index_not_found_exception: no such index [x]")).is_some());
        assert!(error_hint(&parse_error("HTTP 401: x")).is_some());
        assert!(error_hint(&parse_error("error sending request for url (http://h:9200/)")).is_some());
        assert!(error_hint(&parse_error("HTTP 400 search_phase_execution_exception: Text fields are not optimised … set fielddata=true")).is_some());
        assert!(error_hint(&parse_error("HTTP 409 version_conflict_engine_exception: x")).is_none());
    }

    #[test]
    fn discover_bodies() {
        let b = search_body("", None, None, None, 0, 50).unwrap();
        assert_eq!(b["query"], json!({ "match_all": {} }));
        assert_eq!((b["from"].as_u64(), b["size"].as_u64(), b["track_total_hits"].as_bool()), (Some(0), Some(50), Some(true)));
        let b = search_body("status:active", None, None, None, 100, 50).unwrap();
        assert_eq!(b["query"]["query_string"]["query"], "status:active");
        assert_eq!(b["from"], 100);
        let b = search_body(r#"{"match": {"name": "x"}}"#, None, None, None, 0, 10).unwrap();
        assert_eq!(b["query"]["match"]["name"], "x");
        // A full body keeps its own size and sort.
        let b = search_body(r#"{"query": {"term": {"a": 1}}, "size": 5, "sort": ["b"]}"#, Some("@timestamp"), None, Some(("@timestamp", true, "date")), 0, 10).unwrap();
        assert_eq!((b["size"].as_u64(), b["sort"].clone()), (Some(5), json!(["b"])));
        let b = search_body("a:1", Some("@timestamp"), Some("now-15m"), Some(("@timestamp", true, "date")), 0, 10).unwrap();
        assert_eq!(b["query"]["bool"]["must"][0]["query_string"]["query"], "a:1");
        assert_eq!(b["query"]["bool"]["filter"][0]["range"]["@timestamp"]["gte"], "now-15m");
        assert_eq!(b["sort"], json!([{ "@timestamp": { "order": "desc", "unmapped_type": "date" } }]));
        let b = search_body("", None, None, Some(("title.keyword", false, "keyword")), 0, 10).unwrap();
        assert_eq!(b["sort"][0]["title.keyword"]["order"], "asc");
        // No time field: the range is left out.
        assert!(search_body("", None, Some("now-1h"), None, 0, 10).unwrap()["query"].get("bool").is_none());
        assert!(search_body("{ bad", None, None, None, 0, 10).is_err());
    }

    #[test]
    fn mapping_fields_and_time() {
        let m = json!({ "logs": { "mappings": { "properties": {
            "@timestamp": { "type": "date" },
            "message": { "type": "text", "fields": { "keyword": { "type": "keyword", "ignore_above": 256 } } },
            "user": { "properties": { "name": { "type": "keyword" }, "age": { "type": "integer", "index": false } } }
        } } } });
        let f = index_fields(&m);
        let paths: Vec<&str> = f.iter().map(|x| x.path.as_str()).collect();
        assert_eq!(paths, ["@timestamp", "message", "message.keyword", "user", "user.age", "user.name"]);
        assert_eq!(pick_time_field(&f).as_deref(), Some("@timestamp"));
        assert_eq!(sort_field(&f, "message"), ("message.keyword".to_string(), "keyword".to_string()));
        assert_eq!(sort_field(&f, "user.age"), ("user.age".to_string(), "integer".to_string()));
        let tree = mapping_tree(mapping_props(&m["logs"]));
        let user = tree.iter().find(|x| x.path == "user").unwrap();
        assert_eq!((user.depth, user.ty.as_str()), (0, "object"));
        let age = tree.iter().find(|x| x.path == "user.age").unwrap();
        assert_eq!((age.depth, age.extra.as_str()), (1, "index: false"));
        let kw = tree.iter().find(|x| x.path == "message.keyword").unwrap();
        assert!(kw.multi && kw.extra.contains("ignore_above: 256"));
        assert_eq!(pick_time_field(&index_fields(&json!({ "a": { "mappings": { "properties": { "created": { "type": "date" }, "n": { "type": "long" } } } } }))).as_deref(), Some("created"));
        assert_eq!(pick_time_field(&index_fields(&json!({ "a": { "mappings": {} } }))), None);
        // Elasticsearch 6: a type level above the properties.
        assert_eq!(mapping_props(&json!({ "mappings": { "_doc": { "properties": { "a": { "type": "long" } } } } }))["a"]["type"], "long");
    }

    #[test]
    fn filter_for_value() {
        assert_eq!(add_filter("", "status", &json!("active"), false), "status:\"active\"");
        assert_eq!(add_filter("a:1", "code", &json!(404), true), "a:1 AND NOT code:404");
        assert_eq!(add_filter("a:1 OR b:2", "msg", &json!("say \"hi\""), false), "(a:1 OR b:2) AND msg:\"say \\\"hi\\\"\"");
        assert_eq!(add_filter("*", "user.name", &Value::Null, false), "NOT _exists_:user.name");
        assert_eq!(add_filter("", "http-status", &json!(true), false), "http\\-status:true");
    }

    #[test]
    fn hits_rows_and_values() {
        let rs = json!({ "columns": [{ "name": "_id" }, { "name": "user" }, { "name": "n" }], "rows": [["1", { "name": "an" }, null], ["2", null, 5]] });
        let d = hits_docs(&rs);
        assert_eq!(d[0], json!({ "_id": "1", "user": { "name": "an" } }));
        assert_eq!(d[1], json!({ "_id": "2", "n": 5 }));
        assert_eq!(doc_get(&d[0], "user.name"), Some(&json!("an")));
        assert_eq!(doc_get(&json!({ "a.b": 1 }), "a.b"), Some(&json!(1)));
        assert_eq!(doc_get(&d[1], "user.name"), None);
        assert_eq!(fmt_time(&json!("2024-05-06T07:08:09.123Z")), "2024-05-06 07:08:09.123");
        assert_eq!(fmt_time(&Value::Null), "-");
        assert!(fmt_time(&json!(1714979289123u64)).starts_with("2024-05-"));
        assert_eq!(val_text(&json!("a\nb")), "a ⏎ b");
    }
    #[test]
    fn console_runs_selected_requests() {
        let t = "# c\nGET /a\n\nPOST /b\n{\n  \"x\": 1\n}\n\nGET /c\n";
        let r = console_requests(t);
        let paths = |v: Vec<ConsoleReq>| v.into_iter().map(|c| c.path).collect::<Vec<_>>();
        // No selection: the request at the cursor.
        assert_eq!(paths(requests_in(&r, 5, 5)), ["/b"]);
        // A selection from /a's line into /b's body: both, in order (reversed selection too).
        assert_eq!(paths(requests_in(&r, 1, 4)), ["/a", "/b"]);
        assert_eq!(paths(requests_in(&r, 4, 1)), ["/a", "/b"]);
        // The blank line after a request belongs to it.
        assert_eq!(paths(requests_in(&r, 2, 2)), ["/a"]);
        assert_eq!(paths(requests_in(&r, 0, 9)), ["/a", "/b", "/c"]);
        // Only the comment above the first: the first.
        assert_eq!(paths(requests_in(&r, 0, 0)), ["/a"]);
        assert!(requests_in(&[], 0, 3).is_empty());
    }

    #[test]
    fn console_enter_indents() {
        // After { : one level deeper, the } on its own line.
        let (t, c) = enter_indent("GET /x\n{}", 8, 8);
        assert_eq!(t, "GET /x\n{\n  \n}");
        assert_eq!(c, 11);
        // Keeps the indent of the line.
        let s = "{\n  \"a\": 1,";
        let n = s.chars().count();
        let (t, c) = enter_indent(s, n, n);
        assert_eq!(t, "{\n  \"a\": 1,\n  ");
        assert_eq!(c, n + 3);
        // Nested opener without a closer after it.
        let s = "{\n  \"q\": {";
        let n = s.chars().count();
        assert_eq!(enter_indent(s, n, n).0, "{\n  \"q\": {\n    ");
        // [ ] pair, and a selection replaced.
        assert_eq!(enter_indent("  [ ]", 3, 4).0, "  [\n    \n  ]");
        assert_eq!(enter_indent("abXYcd", 2, 4), ("ab\ncd".to_string(), 3));
        // Spaces after the cursor are dropped; non-ASCII counted in chars.
        assert_eq!(enter_indent("  \"ă\":  1", 6, 6), ("  \"ă\":\n  1".to_string(), 9));
    }

    #[test]
    fn console_line_completion() {
        assert!(on_request_line("GE"));
        assert!(on_request_line("get /_c"));
        assert!(!on_request_line("  \"query\""));
        assert!(!on_request_line("{"));
        assert!(!on_request_line("size"));
        assert!(!on_request_line("GETX /a"));
        assert_eq!(line_completions("po", &[]), ["POST "]);
        assert_eq!(line_completions("GET", &[]), Vec::<String>::new());
        let ix = vec!["logs".to_string(), "logs-2024".to_string(), ".kibana".to_string()];
        let c = line_completions("GET /_cat/in", &ix);
        assert_eq!(c, ["GET /_cat/indices?v&s=index"]);
        assert!(line_completions("get _clu", &ix).contains(&"GET /_cluster/health".to_string()));
        // Index names (hidden ones only after a dot), then the index's endpoints.
        assert_eq!(line_completions("GET /lo", &ix), ["GET /logs", "GET /logs-2024"]);
        assert_eq!(line_completions("GET /.k", &ix), ["GET /.kibana"]);
        let c = line_completions("POST /logs/_up", &ix);
        assert_eq!(c, ["POST /logs/_update/", "POST /logs/_update_by_query"]);
        assert!(line_completions("GET /logs/_mapping", &ix).is_empty());
        assert!(line_completions("GET ", &ix).len() <= 14);
    }

    #[test]
    fn console_status_codes() {
        let resp = |v: Value| json!({ "results": [{ "columns": [{ "name": "response", "type_name": "json" }], "rows": [[v]] }] });
        assert_eq!(ok_status(&resp(json!({ "status": 200 }))), Some(200));
        assert_eq!(ok_status(&resp(json!({ "status": "green", "x": 1 }))), None);
        assert_eq!(status_text(&Ok(resp(json!({ "acknowledged": true })))), ("2xx".to_string(), true));
        // A backend that gives the code on the result set.
        let mut v = resp(json!({ "result": "created" }));
        v["results"][0]["http_status"] = json!(201);
        assert_eq!(status_text(&Ok(v)), ("201".to_string(), true));
        assert_eq!(status_text(&Err("HTTP 409 version_conflict_engine_exception: x".into())), ("409".to_string(), false));
    }

    #[test]
    fn settings_as_tree() {
        let s = json!({ "index": { "number_of_shards": "1", "creation_date": "1714979289123", "analysis": { "analyzer": { "my": { "type": "custom", "filter": ["lowercase"] } } }, "routing": {} } });
        let rows = settings_tree(&s);
        let flat: Vec<(usize, &str, Option<&str>)> = rows.iter().map(|r| (r.depth, r.path.as_str(), r.value.as_deref())).collect();
        assert_eq!(
            flat,
            [
                (0, "index", None),
                (1, "index.analysis", None),
                (2, "index.analysis.analyzer", None),
                (3, "index.analysis.analyzer.my", None),
                (4, "index.analysis.analyzer.my.filter", Some("[\"lowercase\"]")),
                (4, "index.analysis.analyzer.my.type", Some("custom")),
                (1, "index.creation_date", Some("1714979289123")),
                (1, "index.number_of_shards", Some("1")),
                (1, "index.routing", Some("{}")),
            ]
        );
        // A filter keeps the matches and the groups above them.
        let f: Vec<String> = settings_filter(&rows, "custom").into_iter().map(|r| r.path).collect();
        assert_eq!(f, ["index", "index.analysis", "index.analysis.analyzer", "index.analysis.analyzer.my", "index.analysis.analyzer.my.type"]);
        assert_eq!(settings_filter(&rows, "SHARDS").len(), 2);
        assert_eq!(settings_filter(&rows, " ").len(), rows.len());
        assert_eq!(dynamic_settings(&s), json!({ "index": { "number_of_replicas": "1", "refresh_interval": "1s" } }));
        let s2 = json!({ "index": { "number_of_replicas": "2", "refresh_interval": "30s", "max_result_window": "50000" } });
        assert_eq!(dynamic_settings(&s2)["index"], json!({ "number_of_replicas": "2", "refresh_interval": "30s", "max_result_window": "50000" }));
    }

    #[test]
    fn document_edit() {
        assert_eq!(parse_doc("{ \"a\": 1 }").unwrap(), json!({ "a": 1 }));
        assert!(parse_doc("[1]").is_err());
        let e = parse_doc("{\n  \"a\": 1,\n}").unwrap_err();
        assert!(e.contains('3'), "{e}");
        assert_eq!(doc_put_path("logs", "a/b c", None), "/logs/_doc/a%2Fb%20c?refresh=true");
        assert_eq!(doc_put_path("logs", "1", Some((7, 2))), "/logs/_doc/1?refresh=true&if_seq_no=7&if_primary_term=2");
    }

    #[test]
    fn index_list_filters_and_sorts() {
        let all = vec![
            json!({ "index": "logs", "health": "green", "docs.count": "10", "store.size": "500", "creation.date.string": "2024-05-06T07:08:09.123Z" }),
            json!({ "index": "users", "health": "yellow", "docs.count": "300", "store.size": "90", "creation.date.string": "2023-01-02T03:04:05.000Z" }),
            json!({ "index": ".kibana", "health": "green", "docs.count": "5", "store.size": "10", "creation.date.string": "2025-01-01T00:00:00.000Z" }),
            json!({ "index": "broken", "health": "red", "docs.count": "0", "store.size": "0", "creation.date.string": "2024-12-01T00:00:00.000Z" }),
        ];
        let mut al = std::collections::HashMap::new();
        al.insert("users".to_string(), vec!["people".to_string()]);
        let names = |v: Vec<Value>| v.iter().map(|i| i["index"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        let by = |k: &str, d: bool| (k.to_string(), d);
        assert_eq!(names(index_rows(&all, "", false, HealthF::All, &al, &by("index", false))), ["broken", "logs", "users"]);
        assert_eq!(names(index_rows(&all, "", true, HealthF::Green, &al, &by("index", false))), [".kibana", "logs"]);
        assert_eq!(names(index_rows(&all, "", false, HealthF::Red, &al, &by("index", false))), ["broken"]);
        assert_eq!(names(index_rows(&all, "PEO", false, HealthF::All, &al, &by("index", false))), ["users"]);
        assert_eq!(names(index_rows(&all, "", false, HealthF::All, &al, &by("docs.count", true))), ["users", "logs", "broken"]);
        assert_eq!(names(index_rows(&all, "", false, HealthF::All, &al, &by("store.size", false))), ["broken", "users", "logs"]);
        assert_eq!(names(index_rows(&all, "", true, HealthF::All, &al, &by("creation.date.string", true))), [".kibana", "broken", "logs", "users"]);
        assert_eq!(created_text("2024-05-06T07:08:09.123Z"), "2024-05-06 07:08");
        assert_eq!(created_text(""), "");
    }

    #[test]
    fn health_colours_follow_theme() {
        let light = crate::theme::Palette { dark: false, ..crate::theme::PRESETS[0] };
        let dark = crate::theme::Palette { dark: true, ..light };
        for h in ["green", "yellow", "red", "purple"] {
            assert_ne!(health_color(&light, h), health_color(&dark, h));
        }
        assert_eq!(health_color(&light, "unknown"), light.fg3);
    }
    #[test]
    fn console_file_merge() {
        let h = vec![HistItem { method: "GET".into(), path: "/a".into(), body: String::new(), at: 5 }];
        // No file: a new one.
        let (out, ok) = conn_merge(None, "c1", hist_json(&h));
        assert!(ok);
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(hist_parse(&v["c1"]), h);
        // The other connections are kept.
        let (out, ok) = conn_merge(Some(&out), "c2", json!({ "text": "x" }));
        let v: Value = serde_json::from_str(&out).unwrap();
        assert!(ok && v["c1"][0]["path"] == "/a" && v["c2"]["text"] == "x");
        // A damaged file is reported, so the caller backs it up.
        assert!(!conn_merge(Some("{\"c1\": {\"text\": \"a"), "c2", json!(1)).1);
        assert!(!conn_merge(Some("[1]"), "c2", json!(1)).1);
        assert!(conn_merge(Some("  "), "c2", json!(1)).1);
    }

    #[test]
    fn conn_file_read_errors() {
        let path = std::path::Path::new("x.json");
        assert_eq!(conn_existing(Ok("{}".into()), path), Ok(Some("{}".into())));
        // No file yet: written fresh.
        assert_eq!(conn_existing(Err(std::io::Error::from(std::io::ErrorKind::NotFound)), path), Ok(None));
        // Locked, not UTF-8, no access: not treated as "no file".
        for k in [std::io::ErrorKind::PermissionDenied, std::io::ErrorKind::InvalidData, std::io::ErrorKind::Other] {
            assert!(conn_existing(Err(std::io::Error::from(k)), path).is_err());
        }
    }

    #[test]
    fn conn_file_write() {
        let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("devsuite-es-conn-test-{}-{ms}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("console.json");
        // New file, then a second connection: both entries kept.
        conn_write_to(&path, "c1", json!({ "text": "a" })).unwrap();
        conn_write_to(&path, "c2", json!({ "text": "b" })).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(v["c1"]["text"] == "a" && v["c2"]["text"] == "b");
        // A file that is not UTF-8 is a read error: left as it was, nothing written.
        std::fs::write(&path, [0xff, 0xfe, 0x00, 0x7b]).unwrap();
        assert!(conn_write_to(&path, "c1", json!(1)).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), vec![0xff, 0xfe, 0x00, 0x7b]);
        // A damaged file is kept aside before it is replaced.
        std::fs::write(&path, "{\"c2\": ").unwrap();
        conn_write_to(&path, "c1", json!(2)).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("console.json.bak")).unwrap(), "{\"c2\": ");
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["c1"], 2);
        // A path that is a folder cannot be read: an error, the folder untouched.
        let sub = dir.join("sub.json");
        std::fs::create_dir_all(&sub).unwrap();
        assert!(conn_write_to(&sub, "c1", json!(1)).is_err());
        assert!(sub.is_dir());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn console_history() {
        let mut h = vec![];
        hist_push(&mut h, "GET", "/a", "", 1);
        hist_push(&mut h, "POST", "/b/_search", "{}", 2);
        // The same request again moves to the end with the new time.
        hist_push(&mut h, "GET", "/a", "", 3);
        assert_eq!(h.iter().map(|x| (x.path.as_str(), x.at)).collect::<Vec<_>>(), [("/b/_search", 2), ("/a", 3)]);
        for i in 0..150 {
            hist_push(&mut h, "GET", &format!("/x{i}"), "", 10 + i);
        }
        assert_eq!(h.len(), HIST_MAX);
        assert_eq!(h.last().unwrap().path, "/x149");
        // Older entries without a time, and broken ones, are read too / skipped.
        let old = hist_parse(&json!([{ "method": "GET", "path": "/old", "body": "" }, { "method": "", "path": "/x" }, 3]));
        assert_eq!(old, [HistItem { method: "GET".into(), path: "/old".into(), body: String::new(), at: 0 }]);
        assert!(hist_parse(&Value::Null).is_empty());
        assert_eq!(hist_age(0, 100), "");
        assert!(!hist_age(100, 130).is_empty());
        assert!(hist_age(100, 100 + 7200).contains('2'));
    }

    #[test]
    fn console_snippets() {
        // Indented like the cursor's line, the first placeholder selected.
        let t = "GET /x/_search\n{\n  \n}";
        let at = 19;
        let (out, (a, b)) = insert_snippet(t, at, "{ \"term\": {\n  \"FIELD\": \"VALUE\"\n} }");
        assert_eq!(out, "GET /x/_search\n{\n  { \"term\": {\n    \"FIELD\": \"VALUE\"\n  } }\n}");
        let sel: String = out.chars().skip(a).take(b - a).collect();
        assert_eq!(sel, "FIELD");
        // No placeholder: the cursor after the snippet; non-ASCII counted in chars.
        let (out, (a, b)) = insert_snippet("ă", 1, "\"size\": 1");
        assert_eq!((out.as_str(), a, b), ("ă\"size\": 1", 10, 10));
        // VALUE before FIELD: the earlier one wins.
        let (_, (a, _)) = insert_snippet("", 0, "\"VALUE\" \"FIELD\"");
        assert_eq!(a, 1);
        for (_, s) in SNIPPETS {
            assert!(!s.is_empty());
        }
    }

    #[test]
    fn console_endpoint_and_dsl_words() {
        let ix = vec!["logs".to_string()];
        assert!(line_completions("GET /_co", &ix).contains(&"GET /_count".to_string()));
        assert!(line_completions("POST /_bu", &ix).contains(&"POST /_bulk".to_string()));
        assert!(line_completions("GET /_cat/al", &ix).contains(&"GET /_cat/allocation?v".to_string()));
        assert!(line_completions("POST /logs/_bu", &ix).contains(&"POST /logs/_bulk".to_string()));
        for w in ["query", "bool", "must", "filter", "match", "term", "range", "aggs", "size", "sort", "_source"] {
            assert!(DSL.contains(&w), "{w}");
        }
    }

    #[test]
    fn bulk_with_delete_needs_confirmation() {
        let r = |p: &str, b: &str| ConsoleReq { first: 0, last: 0, method: "POST".into(), path: p.into(), body: b.into() };
        assert!(console_danger(&r("/_bulk", "{ \"index\": { \"_index\": \"a\" } }\n{ \"x\": 1 }\n{ \"delete\": { \"_index\": \"a\", \"_id\": \"2\" } }")));
        assert!(!console_danger(&r("/a/_bulk", "{ \"index\": {} }\n{ \"x\": 1 }")));
    }

    #[test]
    fn cluster_shards_and_roles() {
        assert_eq!(role_names("dimr"), ["data", "ingest", "master", "remote_cluster_client"]);
        assert_eq!(role_names("-"), ["coordinating"]);
        assert!(role_names("").is_empty());
        assert_ne!(health_text("green"), health_text("red"));
        let rows = json!([
            { "index": "a", "shard": "0", "prirep": "p", "state": "STARTED", "unassigned.reason": null, "node": "n1" },
            { "index": "b", "shard": "1", "prirep": "r", "state": "UNASSIGNED", "unassigned.reason": "NODE_LEFT", "node": null },
            { "index": "a", "shard": "2", "prirep": "p", "state": "UNASSIGNED", "unassigned.reason": "INDEX_CREATED", "node": null },
            { "index": "c", "shard": "0", "prirep": "r", "state": "INITIALIZING", "unassigned.reason": "REPLICA_ADDED", "node": "n2" }
        ]);
        let s = problem_shards(&rows);
        assert_eq!(s.iter().map(|x| (x.index.as_str(), x.shard, x.primary, x.state.as_str())).collect::<Vec<_>>(), [("a", 2, true, "UNASSIGNED"), ("b", 1, false, "UNASSIGNED"), ("c", 0, false, "INITIALIZING")]);
        assert_eq!(s[1].reason, "NODE_LEFT");
        assert!(!unassigned_reason("NODE_LEFT").is_empty());
        assert_eq!(unassigned_reason("SOMETHING_NEW"), "");
        assert_eq!(explain_body(&s[1]), json!({ "index": "b", "shard": 1, "primary": false }));
    }

    #[test]
    fn allocation_explain_summary() {
        let v = json!({
            "index": "b", "shard": 1, "primary": false, "current_state": "unassigned",
            "unassigned_info": { "reason": "NODE_LEFT", "at": "2024-05-06T07:08:09.123Z", "details": "node_left [x]", "last_allocation_status": "no_attempt" },
            "can_allocate": "no",
            "allocate_explanation": "cannot allocate because allocation is not permitted to any of the nodes",
            "node_allocation_decisions": [
                { "node_name": "n1", "deciders": [ { "decider": "same_shard", "decision": "NO", "explanation": "a copy is already here" }, { "decider": "x", "decision": "YES", "explanation": "fine" } ] },
                { "node_name": "n2", "deciders": [ { "decider": "same_shard", "decision": "NO", "explanation": "a copy is already here" }, { "decider": "disk_threshold", "decision": "NO", "explanation": "disk full" } ] }
            ]
        });
        let s = explain_summary(&v);
        assert_eq!(s.decision, "no");
        assert!(s.explanation.starts_with("cannot allocate"));
        assert_eq!(s.unassigned, "NODE_LEFT · 2024-05-06 07:08:09 · node_left [x] · last_allocation_status: no_attempt");
        assert_eq!(s.deciders, [("same_shard: a copy is already here".to_string(), vec!["n1".to_string(), "n2".to_string()]), ("disk_threshold: disk full".to_string(), vec!["n2".to_string()])]);
        // An assigned shard: can it stay.
        let s = explain_summary(&json!({ "can_remain_on_current_node": "yes", "explanation": "ok" }));
        assert_eq!((s.decision.as_str(), s.explanation.as_str(), s.deciders.len()), ("yes", "ok", 0));
    }

    #[test]
    fn export_page_as_csv() {
        let docs = vec![
            json!({ "_id": "1", "user": { "name": "An, B" }, "n": 5, "tags": ["a", "b"] }),
            json!({ "_id": "2", "msg": "say \"hi\"\nbye", "n": null, "user": {} }),
        ];
        let mut paths = doc_paths(&docs);
        paths.sort();
        assert_eq!(paths, ["msg", "n", "tags", "user", "user.name"]);
        let cols = export_columns(&docs, None, &[]);
        assert_eq!(cols[0], "_id");
        let csv = page_csv(&docs, &["_id".to_string(), "user.name".to_string(), "n".to_string(), "tags".to_string(), "msg".to_string()]);
        let lines: Vec<&str> = csv.split("\r\n").collect();
        assert_eq!(lines[0], "_id,user.name,n,tags,msg");
        assert_eq!(lines[1], "1,\"An, B\",5,\"[\"\"a\"\",\"\"b\"\"]\",");
        assert!(csv.contains("2,,,,\"say \"\"hi\"\"\nbye\"\r\n"));
        // Chosen columns: _id, the time field, then the columns, without repeats.
        assert_eq!(export_columns(&docs, Some("@timestamp"), &["n".to_string(), "@timestamp".to_string()]), ["_id", "@timestamp", "n"]);
        assert_eq!(csv_cell(Some(&json!(" x"))), "\" x\"");
        assert_eq!(csv_cell(None), "");
    }

    #[test]
    fn console_dangerous_requests() {
        let r = |m: &str, p: &str| ConsoleReq { first: 0, last: 0, method: m.into(), path: p.into(), body: String::new() };
        assert!(console_danger(&r("DELETE", "/logs")));
        assert!(console_danger(&r("POST", "/logs/_delete_by_query")));
        assert!(console_danger(&r("POST", "/logs/_close")));
        assert!(!console_danger(&r("GET", "/logs/_search")));
        assert!(!console_danger(&r("PUT", "/logs/_doc/1")));
        // Settings rewritten (index or all indices), not read; cluster settings stay free.
        assert!(console_danger(&r("PUT", "/logs/_settings")));
        assert!(console_danger(&r("PUT", "/_settings?preserve_existing=true")));
        assert!(!console_danger(&r("GET", "/logs/_settings")));
        assert!(!console_danger(&r("PUT", "/_cluster/settings")));
        for p in ["/logs/_update_by_query", "/_reindex", "/logs/_shrink/small", "/logs/_split/big", "/logs/_clone/copy", "/_snapshot/repo/snap/_restore"] {
            assert!(console_danger(&r("POST", p)), "{p}");
        }
        assert!(!console_danger(&r("GET", "/_snapshot/repo/snap")));
        assert!(console_danger(&r("DELETE", "/_snapshot/repo/snap")));
    }

    #[test]
    fn writes_on_production_are_known() {
        let w = |m: &str, p: &str| console_write(&ConsoleReq { first: 0, last: 0, method: m.into(), path: p.into(), body: String::new() });
        for p in ["/orders/_doc/1", "/orders/_bulk", "/_bulk", "/orders/_update/1", "/_aliases", "/orders/_open", "/_cluster/reroute", "/_reindex", "/orders", "/", "/orders/_doc/_search", "/_search/../orders/_doc/1", "/_search/%2E%2E/orders/_doc/1", "/_cache/clear", "/_ingest/pipeline/x", "/orders/_SEARCH"] {
            assert!(w("POST", p), "{p}");
        }
        for p in ["/orders/_search?size=1", "/_search/scroll", "/_all/_search", "/a,b/_count", "/_msearch/template", "/_mget", "/orders/_explain/1", "/orders/_validate/query", "/orders/_pit?keep_alive=1m", "/_sql/translate", "/orders/_eql/search", "/_render/template", "/_cluster/allocation/explain", "/_ingest/pipeline/x/_simulate", "/orders/_refresh"] {
            assert!(!w("POST", p), "{p}");
        }
        assert!(w("PUT", "/_cluster/settings") && w("DELETE", "/orders") && w("PUT", "/orders/_search"));
        assert!(!w("GET", "/orders/_doc/1") && !w("HEAD", "/orders"));
    }

    #[test]
    fn typed_times_and_spans() {
        let z = chrono::FixedOffset::east_opt(7 * 3600).unwrap();
        let at = |s: &str, end: bool| typed_time(&z, s, end).and_then(chrono::DateTime::from_timestamp_millis).map(|d| d.format("%Y-%m-%d %H:%M:%S").to_string());
        assert_eq!(at(" 2026-12-24 14:00 ", false).as_deref(), Some("2026-12-24 07:00:00"));
        assert_eq!(at("2026-12-24T14:00:30", true).as_deref(), Some("2026-12-24 07:00:30"));
        // A day: from its start, up to the start of the next one.
        assert_eq!(at("2026-12-24", false).as_deref(), Some("2026-12-23 17:00:00"));
        assert_eq!(at("2026-12-24", true).as_deref(), Some("2026-12-24 17:00:00"));
        for bad in ["", "14:00", "2026-13-01", "2026-12-24 25:00", "26-12-24 14:00", "hôm qua"] {
            assert_eq!(at(bad, false), None, "{bad}");
        }
        let (a, b) = typed_span("2026-12-24 14:00", "2026-12-24 15:00").unwrap();
        assert_eq!(b - a, 3_600_000);
        assert_eq!(typed_span("2026-12-24 14:00", "").unwrap().1, OPEN);
        assert!(typed_span("2026-12-24 15:00", "2026-12-24 15:00").is_err());
        assert!(typed_span("", "2026-12-24").is_err());
        assert_eq!(typed_text(a), "2026-12-24 14:00");
        assert_eq!(typed_text(a + 5_000), "2026-12-24 14:00:05");
        assert_eq!(typed_text(OPEN), "");
    }

    #[test]
    fn document_times() {
        let ms = Some(1_766_000_000_000);
        for v in [json!(1_766_000_000_000_i64), json!(1_766_000_000), json!("1766000000000"), json!("2025-12-17T19:33:20Z"), json!("2025-12-18T02:33:20+07:00"), json!("2025-12-18T02:33:20.000+0700"), json!("2025-12-17T19:33:20"), json!("2025-12-17 19:33:20"), json!(["2025-12-17T19:33:20.000Z", "2020-01-01"])] {
            assert_eq!(doc_time_ms(&v), ms, "{v}");
        }
        assert_eq!(doc_time_ms(&json!("1970-01-02")), Some(86_400_000));
        for v in [json!("yesterday"), json!(null), json!([]), json!({ "a": 1 })] {
            assert_eq!(doc_time_ms(&v), None, "{v}");
        }
    }

    #[test]
    fn export_pages() {
        let b = export_body(&json!({ "query": { "match_all": {} }, "aggs": { "x": {} }, "size": 5, "from": 50 }), 2_000);
        assert_eq!(b, json!({ "query": { "match_all": {} }, "size": 1000, "from": 2000, "track_total_hits": true }));
        let d = |r: std::ops::Range<i32>| r.map(|i| json!({ "_id": i })).collect::<Vec<_>>();
        assert_eq!(page_overlap(&d(0..10), &d(10..20)), 0);
        assert_eq!(page_overlap(&d(0..10), &d(7..17)), 3);
        assert_eq!(page_overlap(&d(0..10), &d(0..10)), 10);
        assert_eq!(page_overlap(&[], &d(0..3)), 0);
        assert_eq!(export_text(&[json!({ "_id": "1", "a": "x,y" })], false, None, &[]), "\u{feff}_id,a\r\n1,\"x,y\"\r\n");
    }

    #[test]
    fn found_text_is_marked_across_colours() {
        use egui::text::{LayoutJob, TextFormat};
        let mut job = LayoutJob::default();
        job.append("abcd", 0.0, TextFormat { color: Color32::RED, ..Default::default() });
        job.append("efgh", 0.0, TextFormat { color: Color32::BLUE, ..Default::default() });
        let m = mark_hits(&job, &[(1, 2), (3, 6), (7, 8)], 1);
        assert_eq!(m.text, "abcdefgh");
        let got: Vec<(usize, usize, bool)> = m.sections.iter().map(|s| (s.byte_range.start.0, s.byte_range.end.0, s.format.background != Color32::TRANSPARENT)).collect();
        assert_eq!(got, [(0, 1, false), (1, 2, true), (2, 3, false), (3, 4, true), (4, 6, true), (6, 7, false), (7, 8, true)]);
        assert_eq!(m.sections[3].format.background, m.sections[4].format.background);
        assert_ne!(m.sections[1].format.background, m.sections[3].format.background);
    }

    #[test]
    fn aliases_remove_index_needs_confirmation() {
        let r = |b: &str| ConsoleReq { first: 0, last: 0, method: "POST".into(), path: "/_aliases".into(), body: b.into() };
        assert!(console_danger(&r(r#"{ "actions": [ { "add": { "index": "b", "alias": "a" } }, { "remove_index": { "index": "old" } } ] }"#)));
        assert!(!console_danger(&r(r#"{ "actions": [ { "add": { "index": "b", "alias": "a" } }, { "remove": { "index": "old", "alias": "a" } } ] }"#)));
        // A body that does not parse still counts when it names the action.
        assert!(console_danger(&r(r#"{ "actions": [ { "remove_index": { "index": "old" } }, ] }"#)));
    }

    #[test]
    fn mapping_fetch_only_for_known_index_once_after_idle() {
        use std::time::Duration;
        let names = vec!["logs-2024".to_string(), "users".to_string()];
        let mut tried = std::collections::HashSet::new();
        let idle = Duration::from_millis(500);
        // Prefixes typed on the way to an index name never load anything.
        for pre in ["l", "lo", "log", "logs", "logs-", "logs-202", "logs-*", ""] {
            assert!(!mapping_fetch_due(pre, &names, &tried, idle), "{pre}");
        }
        // The exact name loads, but only once typing has stopped.
        assert!(!mapping_fetch_due("logs-2024", &names, &tried, Duration::from_millis(100)));
        assert!(mapping_fetch_due("logs-2024", &names, &tried, idle));
        assert!(mapping_fetch_due("logs-2024", &names, &tried, MAPPING_IDLE));
        // Once asked for, never again on this connection.
        tried.insert("logs-2024".to_string());
        assert!(!mapping_fetch_due("logs-2024", &names, &tried, Duration::from_secs(60)));
        assert!(mapping_fetch_due("users", &names, &tried, idle));
        // Without a loaded index list nothing is fetched.
        assert!(!mapping_fetch_due("users", &[], &tried, idle));
    }

    fn qb_fields() -> Vec<MapField> {
        mapping_tree(&json!({
            "title": { "type": "text", "fields": { "keyword": { "type": "keyword" } } },
            "body": { "type": "text" },
            "status": { "type": "keyword" },
            "price": { "type": "double" },
            "count": { "type": "long" },
            "active": { "type": "boolean" },
            "@timestamp": { "type": "date" }
        }))
    }

    fn row(field: &str, op: QbOp, v: &str, v2: &str) -> QbRow {
        QbRow { field: field.into(), op, value: v.into(), value2: v2.into() }
    }

    #[test]
    fn query_builder_values_and_clauses() {
        assert_eq!(qb_value("42", "long"), Ok(json!(42)));
        assert_eq!(qb_value(" 1.5 ", "double"), Ok(json!(1.5)));
        assert_eq!(qb_value("10000000000000000001", "unsigned_long").unwrap().to_string(), "10000000000000000001");
        assert!(qb_value("abc", "integer").is_err());
        assert_eq!(qb_value("TRUE", "boolean"), Ok(json!(true)));
        assert!(qb_value("yes", "boolean").is_err());
        assert_eq!(qb_value("now-1d", "date"), Ok(json!("now-1d")));
        let f = qb_fields();
        // Exact matches on a text field use its keyword multi-field; without one, match_phrase.
        assert_eq!(qb_clause(&row("title", QbOp::Is, "Hello", ""), &f), Ok(Some((json!({ "term": { "title.keyword": "Hello" } }), false))));
        assert_eq!(qb_clause(&row("body", QbOp::IsNot, "x y", ""), &f), Ok(Some((json!({ "match_phrase": { "body": "x y" } }), true))));
        assert_eq!(qb_clause(&row("status", QbOp::OneOf, "a, b,,c", ""), &f), Ok(Some((json!({ "terms": { "status": ["a", "b", "c"] } }), false))));
        assert_eq!(qb_clause(&row("count", QbOp::OneOf, "1,2", ""), &f), Ok(Some((json!({ "terms": { "count": [1, 2] } }), false))));
        assert_eq!(qb_clause(&row("price", QbOp::Gte, "10", ""), &f), Ok(Some((json!({ "range": { "price": { "gte": 10 } } }), false))));
        assert_eq!(qb_clause(&row("@timestamp", QbOp::Between, "now-7d", "now", ), &f), Ok(Some((json!({ "range": { "@timestamp": { "gte": "now-7d", "lte": "now" } } }), false))));
        assert_eq!(qb_clause(&row("active", QbOp::Missing, "", ""), &f), Ok(Some((json!({ "exists": { "field": "active" } }), true))));
        assert_eq!(qb_clause(&row("body", QbOp::Match, "error", ""), &f), Ok(Some((json!({ "match": { "body": "error" } }), false))));
        assert_eq!(qb_clause(&row("title", QbOp::Prefix, "He", ""), &f), Ok(Some((json!({ "prefix": { "title.keyword": "He" } }), false))));
        // Unknown fields (no mapping loaded) are used as typed, values as text.
        assert_eq!(qb_clause(&row("x.y", QbOp::Is, "7", ""), &[]), Ok(Some((json!({ "term": { "x.y": "7" } }), false))));
        // Empty rows are skipped; missing values and bad numbers are errors.
        assert_eq!(qb_clause(&row(" ", QbOp::Is, "a", ""), &f), Ok(None));
        assert!(qb_clause(&row("status", QbOp::Is, " ", ""), &f).is_err());
        assert!(qb_clause(&row("price", QbOp::Between, "1", ""), &f).is_err());
        assert!(qb_clause(&row("price", QbOp::Lt, "cheap", ""), &f).is_err());
    }

    #[test]
    fn query_builder_combines_rows() {
        let f = qb_fields();
        assert_eq!(qb_query(&[QbRow::default()], false, &f), Ok(json!({ "match_all": {} })));
        // One positive condition stays bare.
        assert_eq!(qb_query(&[row("status", QbOp::Is, "a", "")], false, &f), Ok(json!({ "term": { "status": "a" } })));
        let rows = [row("status", QbOp::Is, "a", ""), row("price", QbOp::Lt, "5", ""), row("active", QbOp::IsNot, "false", "")];
        assert_eq!(
            qb_query(&rows, false, &f),
            Ok(json!({ "bool": { "must": [ { "term": { "status": "a" } }, { "range": { "price": { "lt": 5 } } } ], "must_not": [ { "term": { "active": false } } ] } }))
        );
        assert_eq!(
            qb_query(&rows, true, &f),
            Ok(json!({ "bool": { "should": [ { "term": { "status": "a" } }, { "range": { "price": { "lt": 5 } } }, { "bool": { "must_not": [ { "term": { "active": false } } ] } } ], "minimum_should_match": 1 } }))
        );
        // A lone negative still needs the bool.
        assert_eq!(qb_query(&[row("status", QbOp::Missing, "", "")], false, &f), Ok(json!({ "bool": { "must_not": [ { "exists": { "field": "status" } } ] } })));
        assert!(qb_query(&[row("price", QbOp::Gt, "", "")], false, &f).is_err());
        // The query goes into Discover's box as a query object, not a full body.
        let q = qb_query(&rows, false, &f).unwrap();
        let body = search_body(&q.to_string(), None, None, None, 0, 20).unwrap();
        assert_eq!(body["query"], q);
    }

    #[test]
    fn saved_searches_round_trip() {
        let mut list = vec![];
        let s = |name: &str, q: &str| SavedSearch { name: name.into(), index: "logs-*".into(), query: q.into(), since: "now-1h".into(), span: None, time: TimeSel::Auto, cols: vec!["message".into()], qb: vec![], qb_any: false };
        saved_upsert(&mut list, s(" Errors ", "level:error"));
        saved_upsert(&mut list, s("Slow", "took:>1000"));
        // The same name (case and spaces aside) replaces in place.
        saved_upsert(&mut list, s("errors", "level:(error OR fatal)"));
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "errors");
        assert_eq!(list[0].query, "level:(error OR fatal)");
        assert_eq!(saved_parse(&saved_json(&list)), list);
        // Entries without a name are dropped, missing keys are empty.
        assert_eq!(saved_parse(&json!([{ "name": "" }, { "name": "a" }])), vec![SavedSearch { name: "a".into(), index: String::new(), query: String::new(), since: String::new(), span: None, time: TimeSel::Auto, cols: vec![], qb: vec![], qb_any: false }]);
        assert!(saved_parse(&Value::Null).is_empty());
        assert_eq!(range_index("now-1h"), 2);
        assert_eq!(range_index(""), 0);
        assert_eq!(range_index("now-3w"), 0);
        // Saved per connection next to the other connections' entries.
        let (out, ok) = conn_merge(Some(r#"{"other":[{"name":"x"}]}"#), "c1", saved_json(&list));
        assert!(ok);
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(saved_parse(&v["c1"]), list);
        assert_eq!(saved_parse(&v["other"]).len(), 1);
    }

    #[test]
    fn auto_refresh_timing() {
        use std::time::Duration;
        assert!(!auto_due(Duration::from_secs(999), 0, false));
        assert!(!auto_due(Duration::from_secs(4), 5, false));
        assert!(auto_due(Duration::from_secs(5), 5, false));
        // Never while something is still loading.
        assert!(!auto_due(Duration::from_secs(60), 5, true));
        assert_eq!(AUTO_REFRESH[0].0, 0);
        assert!(AUTO_REFRESH.windows(2).all(|w| w[0].0 < w[1].0));
    }

    #[test]
    fn saved_search_keeps_builder_rows() {
        // Every operator survives its saved name.
        for op in QB_OPS {
            assert_eq!(QbOp::from_key(op.key()), Some(op));
        }
        assert_eq!(QbOp::from_key("nope"), None);
        let rows = vec![row("status", QbOp::OneOf, "a,b", ""), QbRow::default(), row("price", QbOp::Between, "1", "9")];
        let kept = qb_kept(&rows);
        assert_eq!(kept.len(), 2);
        let s = SavedSearch { name: "with builder".into(), index: "shop".into(), query: String::new(), since: String::new(), span: None, time: TimeSel::Auto, cols: vec![], qb: kept.clone(), qb_any: true };
        let back = saved_parse(&saved_json(std::slice::from_ref(&s)));
        assert_eq!(back, vec![s]);
        // Searches saved without builder rows stay as they were in the file.
        let plain = SavedSearch { name: "p".into(), index: String::new(), query: "x".into(), since: String::new(), span: None, time: TimeSel::Auto, cols: vec![], qb: vec![], qb_any: false };
        assert!(saved_json(&[plain])[0].get("qb").is_none());
        // Rows with an unknown operator or no field are dropped.
        assert_eq!(qb_rows_parse(&json!([{ "field": "a", "op": "zzz" }, { "field": "", "op": "is" }, { "field": "b", "op": "exists" }])), vec![row("b", QbOp::Exists, "", "")]);
    }

    #[test]
    fn preferences_round_trip() {
        assert_eq!(prefs_parse(&Value::Null), EsPrefs::default());
        let p = EsPrefs { auto_secs: 30, hist: false };
        assert_eq!(prefs_parse(&prefs_json(&p)), p);
        // An interval that is not offered is off.
        assert_eq!(prefs_parse(&json!({ "auto_secs": 7, "hist": true })).auto_secs, 0);
        let (out, ok) = conn_merge(Some(r#"{"other":{"auto_secs":5}}"#), "c1", prefs_json(&p));
        assert!(ok);
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(prefs_parse(&v["c1"]), p);
        assert_eq!(prefs_parse(&v["other"]).auto_secs, 5);
    }

    #[test]
    fn histogram_request_and_buckets() {
        let body = search_body("level:error", Some("@timestamp"), Some("now-1h"), Some(("@timestamp", true, "date")), 100, 50).unwrap();
        let h = hist_body(&body, "@timestamp", "now-1h");
        // The same query (with its time range), no hits, no sort or page.
        assert_eq!(h["query"], body["query"]);
        assert_eq!(h["size"], json!(0));
        assert!(h.get("sort").is_none() && h.get("from").is_none());
        assert_eq!(h["aggs"]["over_time"]["date_histogram"], json!({ "field": "@timestamp", "fixed_interval": "1m", "min_doc_count": 0 }));
        assert_eq!(hist_body(&body, "ts", "now-1y")["aggs"]["over_time"]["date_histogram"]["calendar_interval"], json!("1w"));
        // All time: automatic buckets.
        assert_eq!(hist_body(&json!({}), "ts", "")["aggs"]["over_time"], json!({ "auto_date_histogram": { "field": "ts", "buckets": 60 } }));
        assert_eq!(hist_body(&json!({}), "ts", "")["query"], json!({ "match_all": {} }));
        // Every range has an interval.
        assert!(RANGES.iter().filter(|r| !r.1.is_empty()).all(|r| hist_interval(r.1).is_some()));
        let aggs = json!({ "over_time": { "buckets": [ { "key": 1_700_000_000_000_i64, "doc_count": 3 }, { "key": 1_700_000_060_000_i64, "doc_count": 0 }, { "key_as_string": "x" } ], "interval": "1h" } });
        assert_eq!(hist_buckets(&aggs), Hist { buckets: vec![(1_700_000_000_000, 3), (1_700_000_060_000, 0)], interval: "1h".into() });
        assert_eq!(hist_buckets(&Value::Null), Hist::default());
        // The aggregations come as their own result set, or inside a raw answer.
        let rs = json!({ "results": [ { "columns": [ { "name": "_id" } ], "rows": [] }, { "columns": [ { "name": "aggregations" } ], "rows": [ [ aggs ] ] } ] });
        assert_eq!(result_aggs(&rs).map(|a| hist_buckets(&a).buckets.len()), Some(2));
        assert!(!hist_time(1_700_000_000_000, 3_600_000).is_empty());
        assert_eq!(hist_time(1_700_000_000_000, 400 * 86_400_000).len(), 10);
    }

    #[test]
    fn index_comparison() {
        let v = json!({
            "a": { "mappings": { "properties": { "title": { "type": "text" }, "price": { "type": "long" }, "old": { "type": "keyword" }, "at": { "type": "date", "format": "epoch_millis" } } } },
            "b": { "mappings": { "properties": { "title": { "type": "text" }, "price": { "type": "double" }, "new": { "type": "keyword" }, "at": { "type": "date" } } } }
        });
        let rows = compare_mappings(&v, "a", "b");
        let paths: Vec<&str> = rows.iter().map(|r| r.path.as_str()).collect();
        assert_eq!(paths, ["at", "new", "old", "price", "title"]);
        assert!(rows.iter().find(|r| r.path == "title").unwrap().same());
        assert_eq!(rows.iter().find(|r| r.path == "at").unwrap().a.as_deref(), Some("date (format: epoch_millis)"));
        // Only in a, only in b, changed (price's type, at's format).
        assert_eq!(diff_counts(&rows), (1, 1, 2));
        let text = diff_text("a", "b", &rows);
        assert!(text.starts_with("--- a\n+++ b\n"));
        assert!(text.contains("- old: keyword\n"));
        assert!(text.contains("+ new: keyword\n"));
        assert!(text.contains("~ price: long → double\n"));
        assert!(!text.contains("title"));
        // A missing index compares as empty.
        assert_eq!(diff_counts(&compare_mappings(&v, "a", "zzz")), (4, 0, 0));
        let cat = json!({ "index": "a", "health": "green", "docs.count": "1200", "store.size": "2048", "creation.date.string": "2024-01-02T03:04:05.000Z" });
        assert_eq!(cmp_value(Some(&cat), "docs.count"), "1200");
        assert_eq!(cmp_value(Some(&cat), "health"), "green");
        assert_eq!(cmp_value(Some(&cat), "creation.date.string"), "2024-01-02 03:04");
        assert_eq!(cmp_value(None, "health"), "-");
    }

    #[test]
    fn console_format_keeps_key_order() {
        assert_eq!(json_layout(r#"{"b":1,"a":[1,2],"e":{}}"#, true).unwrap(), "{\n  \"b\": 1,\n  \"a\": [\n    1,\n    2\n  ],\n  \"e\": {}\n}");
        assert_eq!(json_layout(r#"{ "a" : [ 1 , 2 ], "s": "x, {y}: [z]" }"#, false).unwrap(), r#"{"a":[1,2],"s":"x, {y}: [z]"}"#);
        assert_eq!(json_layout(r#"{"q":"a \"b\" c"}"#, false).unwrap(), r#"{"q":"a \"b\" c"}"#);
        assert_eq!(json_layout("{ ", true), None);
        // NDJSON (_bulk): one compact value per line.
        assert_eq!(format_body("{ \"index\": {} }\n\n{ \"x\": 1 }").unwrap(), "{\"index\":{}}\n{\"x\":1}");
        assert_eq!(format_body("{ \"x\": "), None);
        let t = "GET /a\n\nPOST /b\n{\"q\":1}\n\nGET /c";
        let r = console_requests(t);
        assert_eq!(format_request(t, &r[1]).unwrap(), "GET /a\n\nPOST /b\n{\n  \"q\": 1\n}\n\nGET /c");
        assert_eq!(format_request(t, &r[0]), None);
        // A comment inside the body would be lost: not formatted.
        let t = "POST /b\n{\n# keep\n\"q\": 1 }";
        assert_eq!(format_request(t, &console_requests(t)[0]), None);
    }

    #[test]
    fn console_comment_toggle() {
        let t = "GET /a\n  {\n\n  }";
        let c = toggle_comment(t, 0, 3);
        assert_eq!(c, "# GET /a\n  # {\n\n  # }");
        assert_eq!(toggle_comment(&c, 3, 0), t);
        assert_eq!(toggle_comment("// x\ny", 0, 0), "x\ny");
        // A commented request line is no request any more.
        assert!(console_requests(&c).is_empty());
        assert_eq!(toggle_comment("a", 0, 9), "# a");
        let t = "ab\ncd\nef";
        assert_eq!(comment_lines(t, 0, 3), (0, 0));
        assert_eq!(comment_lines(t, 0, 4), (0, 1));
        assert_eq!(comment_lines(t, 4, 4), (1, 1));
        assert_eq!((line_end(t, 0), line_end(t, 1), line_end(t, 2)), (2, 5, 8));
    }

    #[test]
    fn console_jump_and_curl() {
        let t = "GET /a\n\nGET /b\n{}\nGET /c";
        let r = console_requests(t);
        assert_eq!(request_jump(&r, 3, true), Some(4));
        assert_eq!(request_jump(&r, 3, false), Some(2));
        assert_eq!(request_jump(&r, 0, false), None);
        assert_eq!(request_jump(&r, 4, true), None);
        let t = "GET /a\nPOST /b\n{\"q\":\"it's\"}\nHEAD /x\nPOST /_bulk\n{\"index\":{}}\n{\"a\":1}";
        let c = curl_text(&console_requests(t));
        let parts: Vec<&str> = c.split("\n\n").collect();
        assert_eq!(parts[0], "curl -X GET \"$ES_URL/a\"");
        assert_eq!(parts[1], "curl -X POST \"$ES_URL/b\" -H 'Content-Type: application/json' -d '{\"q\":\"it'\\''s\"}'");
        assert_eq!(parts[2], "curl -I \"$ES_URL/x\"");
        assert!(parts[3].starts_with("curl -X POST \"$ES_URL/_bulk\" -H 'Content-Type: application/x-ndjson' --data-binary '{\"index\":{}}\n{\"a\":1}\n'"));
    }

    #[test]
    fn json_modal_starts_as_tree_for_objects() {
        match json_modal("t", &json!({ "a": 1 })) {
            Modal::Json { tree, open, text, .. } => {
                assert!(tree);
                assert_eq!(open, 2);
                assert!(text.contains("\"a\": 1"));
            }
            _ => panic!(),
        }
        assert!(matches!(json_modal("t", &json!({})), Modal::Json { tree: false, .. }));
        assert!(matches!(json_modal("t", &json!("x")), Modal::Json { tree: false, .. }));
    }

    #[test]
    fn paging_stays_in_result_window() {
        assert_eq!(page_size(0, 50), 50);
        // 30 per page: the last page asks for 10 hits, not 30 (9 990 + 30 > 10 000).
        assert_eq!(last_page(50_000, 30), 333);
        assert_eq!(page_size(333 * 30, 30), 10);
        assert_eq!(page_size(9_950, 50), 50);
        assert_eq!(page_size(10_000, 50), 1);
        assert_eq!(page_size(0, 0), 1);
        assert_eq!(last_page(0, 50), 0);
        assert_eq!(last_page(100, 50), 1);
        assert_eq!(last_page(101, 50), 2);
        assert_eq!(last_page(10, 0), 9);
        assert_eq!(total_hits("50 of 1234 rows"), 1234);
        assert_eq!(total_hits(""), 0);
        assert_eq!(total_hits("12 rows"), 0);
    }

    #[test]
    fn curl_quotes_special_paths() {
        let r = ConsoleReq { first: 0, last: 0, method: "GET".into(), path: "/a/_search?q=\"x\"$y`z\\".into(), body: String::new() };
        assert_eq!(curl_text(&[r]), "curl -X GET \"$ES_URL/a/_search?q=\\\"x\\\"\\$y\\`z\\\\\"");
        let h = HistItem { method: "POST".into(), path: "/i/_doc".into(), body: "{\"a\":1}".into(), at: 0 };
        assert_eq!(curl_text(&[hist_req(&h)]), "curl -X POST \"$ES_URL/i/_doc\" -H 'Content-Type: application/json' -d '{\"a\":1}'");
    }

    #[test]
    fn create_index_body_is_checked() {
        let b = create_body("2", "0", "").unwrap();
        assert_eq!(b, json!({ "settings": { "number_of_shards": 2, "number_of_replicas": 0 } }));
        let b = create_body(" 1 ", "1", "{ \"properties\": { \"t\": { \"type\": \"text\" } } }").unwrap();
        assert_eq!(b["mappings"]["properties"]["t"]["type"], "text");
        // Typed mappings that do not parse are an error, never dropped.
        assert!(create_body("1", "1", "{ \"properties\": ").is_err());
        assert!(create_body("1", "1", "[1]").is_err());
        assert!(create_body("0", "1", "").is_err());
        assert!(create_body("x", "1", "").is_err());
        assert!(create_body("1", "-1", "").is_err());
    }

    #[test]
    fn typed_confirmation() {
        assert!(confirm_ok("", ""));
        assert!(!confirm_ok("logs-1", ""));
        assert!(!confirm_ok("logs-1", "logs"));
        assert!(confirm_ok("logs-1", " logs-1 "));
        match confirm_modal("x".into(), "Xoá", "DELETE", "/a".into(), Some("a".into())) {
            Modal::Confirm { need, typed, method, .. } => assert_eq!((need.as_str(), typed.as_str(), method.as_str()), ("a", "", "DELETE")),
            _ => panic!(),
        }
    }

    #[test]
    fn filter_wraps_or_queries() {
        assert_eq!(add_filter("a:1 || b:2", "c", &json!(3), false), "(a:1 || b:2) AND c:3");
    }

    #[test]
    fn index_and_alias_names_are_checked() {
        assert_eq!(name_error("logs-2024.01", true), None);
        assert_eq!(name_error(".hidden", true), None);
        assert_eq!(name_error("nhật-ký", true), None);
        // `a/_doc` would index a document instead of creating an index.
        for bad in ["", "My", "a b", "a/_doc", "a?x", "a,b", "a*", "a#b", "a:b", "-a", "_a", "+a", ".", ".."] {
            assert!(name_error(bad, true).is_some(), "{bad}");
        }
        assert!(name_error(&"a".repeat(256), true).is_some());
        assert_eq!(name_error(&"a".repeat(255), true), None);
        // Aliases may have capitals, not the rest.
        assert_eq!(name_error("Current", false), None);
        assert!(name_error("cur rent", false).is_some());
        assert!(name_error("", false).is_some());
    }

    #[test]
    fn discover_target_drops_spaces() {
        assert_eq!(index_target(""), "_all");
        assert_eq!(index_target("  , "), "_all");
        assert_eq!(index_target(" logs "), "logs");
        assert_eq!(index_target("logs-*, metrics-* ,"), "logs-*,metrics-*");
    }

    #[test]
    fn selection_follows_index_list() {
        let mut sel: BTreeSet<String> = ["a", "gone", "b"].iter().map(|s| s.to_string()).collect();
        prune_selected(&mut sel, &json!([{ "index": "a" }, { "index": "b" }, { "index": "c" }]));
        assert_eq!(sel.into_iter().collect::<Vec<_>>(), ["a", "b"]);
        // No list (an error answer): the selection stays.
        let mut sel: BTreeSet<String> = ["a".to_string()].into();
        prune_selected(&mut sel, &Value::Null);
        assert_eq!(sel.len(), 1);
    }

    #[test]
    fn index_totals_and_grouping() {
        let rows = [json!({ "docs.count": "1200", "store.size": "2048" }), json!({ "docs.count": null, "store.size": "10" }), json!({ "docs.count": "5" })];
        assert_eq!(index_totals(&rows), (1205, 2058));
        assert_eq!(index_totals(std::iter::empty::<&Value>()), (0, 0));
        assert_eq!(group(0), "0");
        assert_eq!(group(999), "999");
        assert_eq!(group(1000), "1 000");
        assert_eq!(group(1234567), "1 234 567");
        assert_eq!(group(u64::MAX), "18 446 744 073 709 551 615");
    }

    #[test]
    fn live_tail_timing() {
        use std::time::Duration;
        assert!(tail_due(Duration::from_secs(10), 10, false, false));
        assert!(!tail_due(Duration::from_secs(9), 10, false, false));
        assert!(!tail_due(Duration::from_secs(99), 0, false, false));
        // Never over a request in flight, a later page or an open document.
        assert!(!tail_due(Duration::from_secs(99), 10, true, false));
        assert!(!tail_due(Duration::from_secs(99), 10, false, true));
    }

    #[test]
    fn float_epoch_times() {
        let a = fmt_time(&json!(1714979289123u64));
        assert_eq!(fmt_time(&json!(1714979289123.0f64)), a);
        assert_eq!(fmt_time(&json!(1.0e300)), "1e+300", "out of range: the number as written");
    }

    #[test]
    fn narrow_layout_helpers() {
        assert_eq!(fit_width(720.0, 1600.0), 720.0);
        assert_eq!(fit_width(720.0, 600.0), 520.0);
        assert_eq!(fit_width(720.0, 300.0), 280.0);
        assert_eq!(discover_panes(1200.0, true), (true, true, true));
        assert_eq!(discover_panes(1200.0, false), (true, true, false));
        assert_eq!(discover_panes(700.0, true), (false, false, true));
        assert_eq!(discover_panes(700.0, false), (true, true, false));
        assert_eq!(discover_panes(500.0, false), (false, true, false));
        assert_eq!(discover_panes(500.0, true), (false, false, true));
    }

    #[test]
    fn table_columns_fit_the_page() {
        let keys = |w: f32| fit_cols(IDX_COLS, w).into_iter().map(|c| c.0).collect::<Vec<_>>();
        // All eleven: 870 points and 9 each.
        assert_eq!(keys(970.0).len(), 11);
        assert_eq!(keys(1046.0).last(), Some(&"menu"));
        assert!(!keys(960.0).contains(&"rep") && keys(960.0).contains(&"pri"));
        // The minimum window keeps the name, the size and the actions.
        assert_eq!(keys(546.0), ["", "health", "index", "docs.count", "store.size", "menu"]);
        // Rank 0 stays whatever the width.
        assert_eq!(keys(10.0), ["", "health", "index", "docs.count", "menu"]);
        assert!(fit_cols(NODE_COLS, 546.0).iter().all(|c| !matches!(c.0, "version" | "load_1m" | "ip" | "roles")));
        assert_eq!(fit_cols(NODE_COLS, 1046.0).len(), 9);
    }

    #[test]
    fn cards_share_the_row() {
        assert_eq!(card_grid(1046.0, 5, 160.0), (5, 201.0));
        assert_eq!(card_grid(546.0, 5, 160.0), (3, 175.0));
        assert_eq!(card_grid(100.0, 5, 160.0), (1, 100.0));
        assert_eq!(card_grid(3000.0, 5, 160.0).0, 5);
    }

    #[test]
    fn tags_leave_room_for_the_rest() {
        assert_eq!(tags_fit(&[40.0, 40.0], 3.0, 30.0, 83.0), 2);
        assert_eq!(tags_fit(&[40.0, 40.0], 3.0, 30.0, 82.0), 1);
        assert_eq!(tags_fit(&[40.0, 40.0], 3.0, 30.0, 72.0), 0);
        assert_eq!(tags_fit(&[], 3.0, 30.0, 0.0), 0);
        assert_eq!(role_tags(&role_names("cdfhilmrstw")), ["master", "data", "ingest", "ml", "data_hot", "data_warm", "data_cold", "data_frozen"]);
    }

    #[test]
    fn hits_message_parts() {
        assert_eq!(hits_parts("50 of 184233 hits · took 12 ms"), Some((50, 184233, "12 ms".into())));
        assert_eq!(hits_parts("12 hits · took 3 ms"), None);
        assert_eq!(hits_parts(""), None);
    }

    #[test]
    fn frequent_values_of_a_field() {
        let docs = [json!({ "s": "a", "u": { "n": 1 } }), json!({ "s": "b" }), json!({ "s": ["b", "b", "c"] }), json!({ "s": null }), json!({})];
        assert_eq!(top_values(&docs, "s", 8), (vec![(json!("b"), 2), (json!("a"), 1), (json!("c"), 1)], 3));
        assert_eq!(top_values(&docs, "s", 1).0.len(), 1);
        assert_eq!(top_values(&docs, "u.n", 8), (vec![(json!(1), 1)], 1));
        assert_eq!(top_values(&docs, "none", 8), (vec![], 0));
    }

    #[test]
    fn filters_keep_the_meaning_of_the_query() {
        assert_eq!(add_filter("error timeout", "a", &json!(1), false), "(error timeout) AND a:1");
        assert_eq!(add_filter("a:1 NOT b:2", "c", &json!(3), false), "(a:1 NOT b:2) AND c:3");
        assert_eq!(add_filter("a:1 AND NOT b:2", "c", &json!(3), false), "a:1 AND NOT b:2 AND c:3");
        assert_eq!(add_filter("msg:\"two words\" AND n:[1 TO 5]", "c", &json!(3), false), "msg:\"two words\" AND n:[1 TO 5] AND c:3");
        assert_eq!(add_filter("NOT a:1", "c", &json!(3), true), "NOT a:1 AND NOT c:3");
        assert_eq!(add_filter("", "n", &json!(-5), false), "n:\"-5\"");
    }

    #[test]
    fn console_colours_keep_the_text() {
        let p = crate::theme::PRESETS[0];
        let font = egui::FontId::monospace(12.0);
        for text in ["", "\n", "# chú thích\nGET /_search\n{ \"a\": \"đ\" }\n\n  delete /x\n", "{ \"a\": 1 }\nPOST /a/_doc\n{}", "GET\nGET {", "PUT /ü\r\n{\r\n}"] {
            let j = console_job(text, &p, &font);
            assert_eq!(j.text, text);
            // The sections cover the text without a gap.
            let mut at = 0;
            for s in &j.sections {
                assert_eq!(s.byte_range.start.0, at, "{text:?}");
                at = s.byte_range.end.0;
            }
            assert_eq!(at, text.len(), "{text:?}");
            assert!(!j.sections.is_empty());
        }
        let j = console_job("DELETE /x\n", &p, &font);
        assert_eq!(j.sections[0].format.color, health_color(&p, "red"));
        assert_eq!(j.sections[0].byte_range.end.0, 6);
    }

    #[test]
    fn ilm_phases_in_order() {
        let v = json!({ "delete": {}, "hot": {}, "cold": {}, "warm": {} });
        assert_eq!(phase_order(v.as_object().unwrap()), ["hot", "warm", "cold", "delete"]);
    }

    #[test]
    fn doc_steps_stay_on_the_page() {
        assert_eq!(doc_step(0, 3, -1), None);
        assert_eq!(doc_step(0, 3, 1), Some(1));
        assert_eq!(doc_step(1, 3, -1), Some(0));
        assert_eq!(doc_step(2, 3, 1), None);
        assert_eq!(doc_step(0, 0, 1), None);
        assert_eq!(doc_step(4, 3, -1), None, "a row past the end (the page shrank) goes nowhere");
    }

    #[test]
    fn bulk_paths_fit_the_request_line() {
        assert_eq!(split_index_path("/a,b/_refresh", PATH_MAX), ["/a,b/_refresh"]);
        // One name, however long, is not split.
        let long = format!("/{}/_close", "x".repeat(50));
        assert_eq!(split_index_path(&long, 20), [long.clone()]);
        assert_eq!(split_index_path("/aa,bb,cc/_x", 9), ["/aa,bb/_x", "/cc/_x"]);
        assert_eq!(split_index_path("/aa,bb,cc?x=1", 8), ["/aa?x=1", "/bb?x=1", "/cc?x=1"]);
        assert_eq!(split_index_path("/a,b", 3), ["/a", "/b"]);
        // Non-ASCII names count as percent-encoded.
        assert_eq!(wire_len("aé"), 7);
        assert_eq!(split_index_path("/é,é", 6), ["/é", "/é"]);
        // 500 indices: three requests, each within the limit, every name once and in order.
        let names: Vec<String> = (0..500).map(|i| format!("logs-2024.01.{i:03}")).collect();
        let tail = "_forcemerge?max_num_segments=1&ignore_unavailable=true";
        let parts = split_index_path(&format!("/{}/{tail}", names.join(",")), PATH_MAX);
        assert_eq!(parts.len(), 3);
        let mut back: Vec<String> = vec![];
        for p in &parts {
            assert!(wire_len(p) <= PATH_MAX);
            let (list, t) = p[1..].split_once('/').unwrap();
            assert_eq!(t, tail);
            back.extend(list.split(',').map(str::to_string));
        }
        assert_eq!(back, names);
        assert_eq!(clip("abc", 3), "abc");
        assert_eq!(clip("ạbcdef", 3), "ạbc…");
    }

    #[test]
    fn answers_that_only_look_fine() {
        assert_eq!(op_problem(&json!({ "acknowledged": true })), None);
        assert_eq!(op_problem(&json!({ "_shards": { "total": 4, "successful": 2, "failed": 0 } })), None);
        assert_eq!(op_problem(&json!({ "total": 1, "deleted": 1, "version_conflicts": 0, "failures": [] })), None);
        assert_eq!(op_problem(&json!({ "status": 200 })), None);
        assert!(op_problem(&json!({ "total": 0, "deleted": 0, "failures": [] })).is_some());
        assert!(op_problem(&json!({ "total": 1, "deleted": 0, "version_conflicts": 1 })).is_some());
        assert!(op_problem(&json!({ "acknowledged": false })).is_some());
        assert!(op_problem(&json!({ "failures": [{ "cause": { "reason": "disk full" } }] })).unwrap().contains("disk full"));
        assert!(op_problem(&json!({ "_shards": { "total": 2, "failed": 1, "failures": [{ "reason": { "reason": "shard gone" } }] } })).unwrap().contains("shard gone"));
        assert!(op_problem(&json!({ "errors": true, "items": [{ "index": { "status": 201 } }, { "index": { "error": { "reason": "bad field" } } }] })).unwrap().contains("bad field"));
    }

    #[test]
    fn durations_are_readable() {
        assert_eq!(dur_text(4210.0), "4.2 s");
        assert_eq!(dur_text(734_500.0), "12m 15s");
        assert_eq!(dur_text(3_720_000.0), "1h 02m");
        assert_eq!(dur_text(0.0), "0.0 s");
        assert_eq!(waiting("x", 1), "x");
        assert_eq!(waiting("x", 12), "x  12 s");
    }

    #[test]
    fn streams_from_backing_indices() {
        let names = [".ds-logs-nginx-prod-2025.12.24-000007", ".ds-logs-nginx-prod-2025.12.25-000008", ".ds-old-000001", ".ds-.internal-2025.01.01-000001", "orders-2025.12", ".ds-", ".ds-x-abc"];
        assert_eq!(data_streams(names.into_iter()), ["logs-nginx-prod", "old"]);
    }

    #[test]
    fn values_inside_lists_of_objects() {
        let d = json!({ "items": [{ "sku": "a", "tags": ["x", "y"] }, { "qty": 2 }, { "sku": "b", "tags": "z" }], "user": { "name": "an" } });
        assert_eq!(doc_value(&d, "items.sku").as_deref(), Some(&json!(["a", "b"])));
        assert_eq!(doc_value(&d, "items.tags").as_deref(), Some(&json!(["x", "y", "z"])));
        assert_eq!(doc_value(&d, "items.none"), None);
        assert_eq!(doc_value(&d, "user.name").as_deref(), Some(&json!("an")));
        let (v, with) = top_values(&[d], "items.sku", 5);
        assert_eq!((v.len(), with), (2, 1));
    }

    #[test]
    fn time_column_is_local() {
        let want = chrono::DateTime::from_timestamp_millis(1714979289123).unwrap().with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S%.3f").to_string();
        assert_eq!(time_cell(&json!("2024-05-06T07:08:09.123Z")), want);
        assert_eq!(time_cell(&json!("2024-05-06T14:08:09.123+07:00")), want);
        // Not a full date: as it is written.
        assert_eq!(time_cell(&json!("2024-05-06")), "2024-05-06");
        assert_eq!(time_cell(&Value::Null), "-");
    }

    #[test]
    fn spans_from_the_histogram() {
        let b = [(100, 1), (200, 0), (300, 5)];
        assert_eq!(brush_span(&b, 0, 0), Some((100, 200)));
        assert_eq!(brush_span(&b, 2, 1), Some((200, 400)));
        assert_eq!(brush_span(&b, 0, 3), None);
        assert_eq!(brush_span(&b[..1], 0, 0), None);
        let mut q = search_body("a:1", Some("ts"), None, None, 0, 10).unwrap();
        add_span(&mut q, "ts", (100, 200));
        assert_eq!(q["query"]["bool"]["must"][0]["query_string"]["query"], "a:1");
        assert_eq!(q["query"]["bool"]["filter"][0]["range"]["ts"], json!({ "gte": 100, "lt": 200, "format": "epoch_millis" }));
    }

    #[test]
    fn page_size_of_a_json_body() {
        assert_eq!(own_size(r#"{"query": {"match_all": {}}, "size": 5}"#), Some(5));
        assert_eq!(own_size(r#"{"size": 0, "aggs": {}}"#), Some(0));
        assert_eq!(own_size(r#"{"term": {"size": 42}}"#), None);
        assert_eq!(own_size("size:5"), None);
        assert_eq!(own_size("{ \"size\": "), None);
    }

    #[test]
    fn delete_needs_one_real_index() {
        let list = json!([{ "index": "logs-1" }, { "index": "logs-2" }, { "index": "" }]);
        assert_eq!(index_named(Some(&list), " logs-1 ").as_deref(), Some("logs-1"));
        // An alias, a pattern, a list, everything, nothing.
        for n in ["logs", "logs-*", "logs-1,logs-2", "_all", ""] {
            assert_eq!(index_named(Some(&list), n), None, "{n}");
        }
        assert_eq!(index_named(None, "logs-1"), None);
    }

    #[test]
    fn zoom_to_the_last_bar_is_open() {
        let b = [(100, 1), (200, 0), (300, 5)];
        assert_eq!(zoom_span(&b, 0, 1, None), Some((100, 300)));
        assert_eq!(zoom_span(&b, 2, 1, None), Some((200, OPEN)));
        // Within a span: its own ends stay.
        assert_eq!(zoom_span(&b, 0, 2, Some((150, 380))), Some((150, 380)));
        assert_eq!(zoom_span(&b, 1, 1, Some((150, 380))), Some((200, 300)));
        assert_eq!(zoom_span(&b[..1], 0, 0, None), None);
        let mut q = json!({});
        add_span(&mut q, "ts", (200, OPEN));
        assert_eq!(q["query"]["bool"]["filter"][0]["range"]["ts"], json!({ "gte": 200, "format": "epoch_millis" }));
        assert!(span_text((200, OPEN)).starts_with('≥'));
    }

    #[test]
    fn own_size_stays_in_the_window() {
        let size = |q: &str, from: u64| search_body(q, None, None, None, from, 50).unwrap()["size"].as_u64();
        assert_eq!(size(r#"{"size": 30}"#, 9_990), Some(10));
        assert_eq!(size(r#"{"size": 30}"#, 60), Some(30));
        assert_eq!(size(r#"{"size": 0}"#, 0), Some(0));
        assert_eq!(size(r#"{"query": {"match_all": {}}}"#, 0), Some(50));
    }

    #[test]
    fn missing_endpoints_are_not_failures() {
        assert!(not_there("HTTP 400 invalid_index_name_exception: x"));
        assert!(not_there("HTTP 405: Incorrect HTTP method"));
        assert!(!not_there("HTTP 403 security_exception: no"));
        assert!(!not_there("error sending request"));
    }

    #[test]
    fn numbers_that_do_not_round_trip() {
        let at = |t: &str| unsure_number(t, &parse_doc(t).unwrap());
        assert_eq!(at(r#"{"a": 1, "b": -2.50, "c": 1e3, "d": 18446744073709551615, "e": 0.0, "f": "1234567890123456789012"}"#), None);
        assert_eq!(at(r#"{"a": 1, "big": 18446744073709551616}"#).as_deref(), Some("big"));
        assert_eq!(at(r#"{"x": {"pi": 3.14159265358979323846}}"#).as_deref(), Some("pi"));
        // Rounded when it was read: only the value is left to look at.
        assert_eq!(unsure_number("{}", &json!({ "o": { "ids": [1, 1.2345678901234568e22] } })).as_deref(), Some("o.ids.1"));
        assert_eq!(decimal("-0.0150e2"), decimal("1.5"));
        assert_ne!(decimal("10"), decimal("1"));
    }

    #[test]
    fn secrets_are_not_written() {
        for b in [r#"{"password": "x"}"#, r#"{"a": {"client_secret" : 1}}"#, r#"{"apiKey":"k"}"#, r#"{"refresh_token":"k""#] {
            assert!(has_secret_key(b), "{b}");
        }
        for b in [r#"{"tokenizer": "icu", "max_token_length": 5}"#, r#"{"q": "password: x"}"#, "::", ""] {
            assert!(!has_secret_key(b), "{b}");
        }
        assert!(secret_request("/_security/user/an?pretty", "{}"));
        assert!(!secret_request("/logs/_search", r#"{"size": 1}"#));
        let h = |path: &str, body: &str| HistItem { method: "PUT".into(), path: path.into(), body: body.into(), at: 1 };
        let v = hist_json(&[h("/_security/user/an", "{\"x\":1}"), h("/a", "{\"x\":1}")]);
        assert_eq!((v[0]["body"].as_str(), v[1]["body"].as_str()), (Some(""), Some("{\"x\":1}")));
        let text = "GET /a/_search\n{ \"size\": 1 }\n\nPUT /_security/user/an\n{\n  \"password\": \"hunter2\"\n}\n\n# \"password\": \"old\"\nGET /b\n";
        let clean = console_redact(text);
        assert!(!clean.contains("hunter2") && !clean.contains("old"), "{clean}");
        assert!(clean.starts_with("GET /a/_search\n{ \"size\": 1 }\n\nPUT /_security/user/an\n#") && clean.ends_with("GET /b\n"), "{clean}");
        assert_eq!(console_redact(&clean), clean);
        assert_eq!(console_redact("GET /a\n\n"), "GET /a\n\n");
        assert_eq!(console_redact("{\n\"password\": \"x\"\n}\nGET /a"), "{\n}\nGET /a");
    }

    #[test]
    fn secrets_in_json5_and_on_the_request_line() {
        for b in ["{ source: { remote: { username: \"u\", password: \"x\" } } }", "{'api_key': 1}", "{\n  password : 'x'}", "# password: x", "//password: x", "{a: \"b\" /* c */ secret: 1}", "{ \"a\": 1, client_secret: 2 }"] {
            assert!(has_secret_key(b), "{b}");
        }
        for b in ["{ q: 'password: x' }", "{ tokenizer: 1, size: 2 }", "{ \"url\": \"http://secret:9200\" }", "{ query: \"user AND password:x\" }"] {
            assert!(!has_secret_key(b), "{b}");
        }
        let h = |path: &str, body: &str| HistItem { method: "PUT".into(), path: path.into(), body: body.into(), at: 1 };
        let v = hist_json(&[h("/_security/user/bob {\"password\":\"x\"}", ""), h("/a {password:", "\"x\"}"), h("/_search?q=a b", "{}"), h("/<logs-{now/d}>/_doc", "{}")]);
        let at = |i: usize| (v[i]["path"].as_str().unwrap(), v[i]["body"].as_str().unwrap());
        assert_eq!((at(0), at(1)), (("/_security/user/bob", ""), ("/a", "")));
        // Nothing secret: kept whole.
        assert_eq!((at(2), at(3)), (("/_search?q=a b", "{}"), ("/<logs-{now/d}>/_doc", "{}")));
        let clean = console_redact("PUT /_security/user/bob {\"password\":\"Secret1\"}\nPOST /_reindex\n{ source: { remote: { password: \"Secret1\" } } }\nGET /b");
        assert!(!clean.contains("Secret1") && clean.starts_with("PUT /_security/user/bob\n#") && clean.contains("\nPOST /_reindex\n#") && clean.ends_with("\nGET /b"), "{clean}");
        assert_eq!(console_redact(&clean), clean);
    }

    #[test]
    fn unread_files_are_not_taken_for_empty() {
        let h = |p: &str| json!([{ "method": "GET", "path": p, "body": "", "at": 1 }]);
        assert_eq!(conn_entry(Some(r#"{"c": {"text": "x"}}"#), "c"), json!({ "text": "x" }));
        assert_eq!((conn_entry(None, "c"), conn_entry(Some("{\"c"), "c"), conn_entry(Some("{}"), "c")), (Value::Null, Value::Null, Value::Null));
        // Nothing saved yet.
        assert_eq!(console_saved(Ok(Value::Null), Ok(Value::Null)), ConsoleSaved { text: Ok(None), hist: Ok(vec![]), migrated: false });
        // Old versions: the history is in the console file.
        let old = json!({ "text": "t", "history": h("/a") });
        assert_eq!(console_saved(Ok(old.clone()), Ok(Value::Null)), ConsoleSaved { text: Ok(Some("t".into())), hist: Ok(hist_parse(&h("/a"))), migrated: true });
        assert_eq!(console_saved(Ok(old.clone()), Ok(h("/b"))), ConsoleSaved { text: Ok(Some("t".into())), hist: Ok(hist_parse(&h("/b"))), migrated: false });
        // The history file is locked: nothing moves, and the text beside the old history waits too.
        let e = || "locked".to_string();
        assert_eq!(console_saved(Ok(old), Err(e())), ConsoleSaved { text: Err(e()), hist: Err(e()), migrated: false });
        assert_eq!(console_saved(Ok(json!({ "text": "t" })), Err(e())), ConsoleSaved { text: Ok(Some("t".into())), hist: Err(e()), migrated: false });
        // The console file is locked: an old history may be in it.
        assert_eq!(console_saved(Err(e()), Ok(Value::Null)), ConsoleSaved { text: Err(e()), hist: Err(e()), migrated: false });
        assert_eq!(console_saved(Err(e()), Ok(h("/b"))), ConsoleSaved { text: Err(e()), hist: Ok(hist_parse(&h("/b"))), migrated: false });
    }

    #[test]
    fn late_reads_are_merged() {
        assert_eq!(console_merge("# hi\n", "GET /a\n", "# hi\n"), "GET /a\n");
        assert_eq!(console_merge("", "GET /a\n", "# hi\n"), "GET /a\n");
        assert_eq!(console_merge("GET /b\n", "GET /a\n", "# hi\n"), "GET /b\n\nGET /a\n");
        assert_eq!(console_merge("GET /b\n\nGET /a", "GET /a\n", "# hi\n"), "GET /b\n\nGET /a");
        let p = |auto_secs, hist| EsPrefs { auto_secs, hist };
        assert_eq!(prefs_merge(&p(0, true), &p(30, false)), p(30, false));
        assert_eq!(prefs_merge(&p(5, true), &p(30, false)), p(5, false));
    }

    #[test]
    fn saved_search_keeps_its_time_field() {
        let f = |path: &str, ty: &str| MapField { depth: 0, path: path.into(), ty: ty.into(), extra: String::new(), multi: false };
        let fields = [f("@timestamp", "date"), f("updated_at", "date"), f("name", "keyword")];
        let named = |n: &str| TimeSel::Field(n.into());
        assert_eq!(time_field(&fields, &named("updated_at")).as_deref(), Some("updated_at"));
        assert_eq!(time_field(&fields, &TimeSel::Untimed), None);
        // Not known, gone, or not a date any more: the usual one.
        for t in [TimeSel::Auto, named("gone"), named("name")] {
            assert_eq!(time_field(&fields, &t).as_deref(), Some("@timestamp"));
        }
        assert_eq!(time_sel(&fields, Some("updated_at")), named("updated_at"));
        assert_eq!(time_sel(&fields, None), TimeSel::Untimed);
        assert_eq!(time_sel(&fields[2..], None), TimeSel::Auto);
        let s = |time| SavedSearch { name: "n".into(), index: String::new(), query: String::new(), since: String::new(), span: None, time, cols: vec![], qb: vec![], qb_any: false };
        let list = vec![s(TimeSel::Auto), s(TimeSel::Untimed), s(named("updated_at"))];
        let v = saved_json(&list);
        assert_eq!(saved_parse(&v), list);
        assert!(v[0].get("time").is_none() && v[1].get("time") == Some(&Value::Null));
    }

    #[test]
    fn document_keys_once_each() {
        assert_eq!(doc_keys(&[json!({ "b": 1, "_id": "1" }), json!({ "a": { "x": 1 }, "b": 2 }), json!(3)]), ["_id", "a", "b"]);
    }

    #[test]
    fn saved_search_keeps_its_span() {
        let s = |span| SavedSearch { name: "n".into(), index: String::new(), query: String::new(), since: String::new(), span, time: TimeSel::Auto, cols: vec![], qb: vec![], qb_any: false };
        let list = vec![s(None), s(Some((5, 9))), s(Some((5, OPEN)))];
        assert_eq!(saved_parse(&saved_json(&list)), list);
        assert!(saved_json(&list)[0].get("span").is_none());
    }

    #[test]
    fn fields_keep_their_order() {
        let v: Value = serde_json::from_str(r#"{"_id": 1, "b": 2, "a": 3}"#).unwrap();
        assert_eq!(without(&v, "_id"), json!({ "b": 2, "a": 3 }));
        assert_eq!(without(&json!(3), "x"), json!(3));
    }

    #[test]
    fn columns_move_and_dialogs_fit() {
        let mut c: Vec<String> = ["a", "b", "c"].map(String::from).to_vec();
        move_col(&mut c, "a", 1);
        assert_eq!(c, ["b", "a", "c"]);
        move_col(&mut c, "b", -1);
        move_col(&mut c, "c", 1);
        move_col(&mut c, "none", 1);
        assert_eq!(c, ["b", "a", "c"]);
        assert_eq!(fit_height(480.0, 900.0, 190.0), 480.0);
        assert_eq!(fit_height(480.0, 600.0, 190.0), 410.0);
        assert_eq!(fit_height(480.0, 200.0, 190.0), 96.0);
        assert_eq!(dur_text(59_970.0), "1m 00s");
        assert_eq!(local_text("2024-05-06"), "2024-05-06");
        assert_eq!(local_text("2024-05-06T07:08:09.123Z"), time_cell(&json!("2024-05-06T07:08:09.123Z"))[..16]);
    }

    #[test]
    fn index_list_as_tsv() {
        let rows = vec![
            json!({ "health": "green", "status": "open", "index": "logs", "docs.count": "12", "store.size": "2048", "pri": "1", "rep": "0", "creation.date.string": "2024-01-02T03:04:05.000Z" }),
            json!({ "health": "red", "status": "close", "index": "old" }),
        ];
        let mut al = std::collections::HashMap::new();
        al.insert("logs".to_string(), vec!["a".to_string(), "b\tc".to_string()]);
        let t = indices_tsv(&rows, &al);
        assert_eq!(t, "health\tstatus\tindex\tdocs.count\tstore.size.bytes\tpri\trep\tcreation.date\taliases\ngreen\topen\tlogs\t12\t2048\t1\t0\t2024-01-02T03:04:05.000Z\ta,b c\nred\tclose\told\t0\t0\t\t\t\t\n");
        assert_eq!(indices_tsv(&[], &al).lines().count(), 1);
    }
}
