//! API client, native, laid out like Postman. Reads the Relay workspace (collections,
//! environments, globals) through Relay's own API with DevSuite's built-in session, sends requests
//! directly from Rust (reqwest), and writes changes back to Relay when you save (Ctrl+S).
//!
//! Requests: methods, {{variables}} (environment, collection, globals, {{$guid}} {{$timestamp}}
//! {{$isoTimestamp}} {{$randomInt}}) highlighted in the URL, :path variables, params / headers with
//! bulk edit, raw / JSON / urlencoded / form-data (text and files) / binary / GraphQL bodies, auth
//! none / inherit / bearer / basic / API key / OAuth 2.0 (client credentials, password), settings
//! (timeout, redirects, TLS check), no-code tests (assertions) and variables captured from the
//! response. Also: code snippets, a collection runner, a console, cookies, response search and
//! save, environment and globals editing, and collection tree actions.

use crate::kit;
use crate::i18n::{t as tr, tf};
use crate::backend::{self, Pending};
use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText, Stroke};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

/// Files the import dialog offers: everything apix::import_text reads.
const IMPORT_EXTS: &[&str] = &["json", "yaml", "yml", "http", "rest", "har", "env", "insomnia", "postman_collection", "postman_environment"];

const METHODS: [&str; 7] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];

/// The colour of a method label: a darker shade on light themes and a brighter one on dark
/// themes, then nudged toward the text colour if the background still needs it (4.5:1).
fn method_color(m: &str, p: &Palette) -> Color32 {
    let (light, dark) = match m {
        "GET" => (0x1a7f37, 0x3fb950),
        "POST" => (0x9a6700, 0xd29922),
        "PUT" => (0x0969da, 0x4c9aff),
        "PATCH" => (0x8250df, 0xa98bf5),
        "DELETE" => (0xcf222e, 0xff6b63),
        "WS" => (0x0b7a75, 0x2bc4bd),
        "SSE" => (0xbc4c00, 0xf0883e),
        _ => (0x59636e, 0x9198a1),
    };
    themed(light, dark, p)
}

/// The colour of an HTTP status: green 2xx, blue 3xx, amber 4xx, red 5xx, readable in every theme.
fn status_color(status: u64, p: &Palette) -> Color32 {
    let (light, dark) = match status {
        200..=299 => (0x1a7f37, 0x3fb950),
        300..=399 => (0x0969da, 0x4c9aff),
        400..=499 => (0x9a6700, 0xd29922),
        _ => (0xcf222e, 0xff6b63),
    };
    themed(light, dark, p)
}

/// The light or dark shade for the theme, kept at 4.5:1 on its background.
fn themed(light: u32, dark: u32, p: &Palette) -> Color32 {
    let c = if p.dark { dark } else { light };
    let c = Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8);
    crate::theme::readable(c, p.bg, p.fg, 4.5)
}

const RED: Color32 = Color32::from_rgb(0xcf, 0x22, 0x2e);
const GREEN: Color32 = Color32::from_rgb(0x2e, 0xa0, 0x43);
const AMBER: Color32 = Color32::from_rgb(0xd2, 0x99, 0x22);

#[derive(Clone, Copy, PartialEq)]
enum ReqTab {
    Params,
    Auth,
    Headers,
    Body,
    Tests,
    Vars,
    Settings,
}

#[derive(Clone, Copy, PartialEq)]
enum ResTab {
    Body,
    Cookies,
    Headers,
    Tests,
    Timing,
    Diff,
}

/// Bulk edit while it is open: (table id, text, the rows when it was opened).
type Bulk = Option<(String, String, Vec<Value>)>;

/// One assertion result: (label, passed, actual value).
type TestResult = (String, bool, String);

struct Tab {
    /// Request id in the workspace (None = a new request not saved yet).
    id: Option<String>,
    req: Value,
    dirty: bool,
    req_tab: ReqTab,
    res_tab: ResTab,
    /// 0 pretty, 1 raw.
    res_view: usize,
    find: String,
    sending: Option<Pending>,
    response: Option<Value>,
    error: Option<String>,
    tests: Vec<TestResult>,
    /// The Import cURL dialog text while it is open.
    curl_paste: Option<String>,
    /// Bulk edit open for this key/value table ("params", "headers", …).
    bulk: Bulk,
    /// Share of the height given to the request editor.
    split: f32,
    token_req: Option<Pending>,
    /// The request as it was when sent: its answer, tests and history belong to it, not to what
    /// has been typed since.
    sent: Option<Value>,
    /// The request as built when last sent, for the console.
    spec: Option<Value>,
    /// The response before the current one, for the diff.
    prev: Option<Value>,
    /// What the diff compares with: 0 = the previous response in this tab, then history entries.
    diff_with: usize,
    diff_cache: Option<(String, Vec<(crate::apix::Op, String)>)>,
    /// A live WebSocket / SSE session (realtime tabs).
    live: Option<crate::apix::Live>,
    live_filter: String,
    /// JSONPath filter over a JSON response ("$.data[*].id").
    jpath: String,
    /// The response body prepared for display (parsed once, not every frame).
    view: Option<crate::apix::BodyView>,
    /// Paths open in the response tree.
    tree_open: HashSet<String>,
    /// Stays the same while the tab is open (indices move when tabs close).
    uid: u64,
    /// The current Find match, and whether to scroll to it on the next frame.
    find_cur: usize,
    find_go: bool,
    /// An image response decoded for the Preview: (response key, texture, format, natural size).
    img: Option<(String, Result<(egui::TextureHandle, String, [u32; 2]), String>)>,
    /// The JSON body parsed once per response (key without the filter), shared by every view.
    parsed: Option<(String, Option<std::sync::Arc<Value>>)>,
    /// The filter and find text in use. On a big body they apply once typing pauses (or on
    /// Enter): `pending` is what was typed and when.
    applied: (String, String),
    pending: Option<((String, String), std::time::Instant)>,
    apply_now: bool,
    /// Filter over the response headers (name or value).
    res_hfilter: String,
    /// Cookies tab: false this response's cookies, true the jar built from the history.
    cookie_jar: bool,
    /// The jar: text filter, and whether to list only the cookies sent to this response's host.
    jar_find: String,
    jar_all_hosts: bool,
    /// Shown in its own window (see `Api::popups`) instead of in the tab bar.
    popped: bool,
    /// When the request on its way was sent, for the elapsed time shown while waiting.
    sent_at: Option<std::time::Instant>,
    /// Cancel stops the request on its way (its connection closes), not only the wait.
    stop: Option<std::sync::Arc<tokio::sync::Notify>>,
    /// Long lines of the Pretty / Raw response wrap at the panel's width.
    wrap: bool,
}

impl Tab {
    fn new(id: Option<String>, req: Value) -> Self {
        Self {
            id,
            req,
            dirty: false,
            req_tab: ReqTab::Params,
            res_tab: ResTab::Body,
            res_view: 0,
            find: String::new(),
            sending: None,
            response: None,
            error: None,
            tests: vec![],
            curl_paste: None,
            bulk: None,
            split: 0.42,
            token_req: None,
            sent: None,
            spec: None,
            prev: None,
            diff_with: 0,
            diff_cache: None,
            live: None,
            live_filter: String::new(),
            jpath: String::new(),
            view: None,
            tree_open: HashSet::new(),
            uid: {
                static UID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
                UID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            },
            find_cur: 0,
            find_go: false,
            img: None,
            parsed: None,
            applied: (String::new(), String::new()),
            pending: None,
            apply_now: false,
            res_hfilter: String::new(),
            cookie_jar: false,
            jar_find: String::new(),
            jar_all_hosts: false,
            popped: false,
            sent_at: None,
            stop: None,
            wrap: false,
        }
    }

    /// Stops the request on its way: its connection closes and its answer is dropped.
    fn cancel_send(&mut self) {
        if let Some(s) = self.stop.take() {
            s.notify_one();
        }
        self.sending = None;
        self.sent_at = None;
        self.sent = None;
        self.spec = None;
    }
}

/// How many closed tabs can be brought back.
const CLOSED_MAX: usize = 20;

/// A closed tab, for "Reopen closed tab" (kept in memory only: it may hold secrets).
struct ClosedTab {
    id: Option<String>,
    req: Value,
    dirty: bool,
}

/// A request as sent, for the console.
struct LogEntry {
    at: String,
    spec: Value,
    response: Result<Value, String>,
    open: bool,
}

struct RunRow {
    name: String,
    method: String,
    url: String,
    status: String,
    ms: u64,
    tests: Vec<TestResult>,
    error: bool,
    /// What was sent and answered; dropped for old rows of a long run (see `drop_old_details`).
    detail: Option<RunDetail>,
    open: bool,
}

/// One request of a run as sent, and its answer (or the error), both with long bodies cut.
struct RunDetail {
    spec: Value,
    response: Result<Value, String>,
}

/// Collection runner: sends a folder's requests one after another.
struct Runner {
    title: String,
    queue: Vec<(Option<String>, Value)>,
    next: usize,
    /// The request on its way: its answer to come, the request, and the request as built.
    pending: Option<(Pending, Value, Value)>,
    rows: Vec<RunRow>,
    stop: bool,
    started: std::time::Instant,
    elapsed: u128,
    /// Pause between two requests (ms), for APIs that rate-limit; kept for the next run.
    delay: u64,
    /// While pausing: when the next request may go.
    wait_until: Option<std::time::Instant>,
}

impl Runner {
    fn new(title: String, queue: Vec<(Option<String>, Value)>, delay: u64) -> Self {
        Self { title, queue, next: 0, pending: None, rows: vec![], stop: false, started: std::time::Instant::now(), elapsed: 0, delay, wait_until: None }
    }

    /// Requests are left to send, or one is on its way.
    fn unfinished(&self) -> bool {
        self.busy() || (!self.stop && self.next < self.queue.len())
    }

    /// A request on its way or a pause before the next one: the run is still going.
    fn busy(&self) -> bool {
        self.pending.is_some() || self.wait_until.is_some()
    }
}

enum Modal {
    Code { lang: usize },
    /// `close`: the tab closes once saved (Save in the close question).
    SaveAs { name: String, target: String, close: bool },
    Rename { id: String, name: String },
    NewFolder { parent: String, name: String },
    Delete { id: String, name: String },
    Import { text: String },
    /// Closing tabs with unsaved changes: Save / Don't save / Cancel.
    CloseTabs { uids: Vec<u64> },
    DeleteEnv { id: String, name: String },
    ClearHistory,
    /// "Move to…": `from` is the folder it is in now.
    MoveTo { id: String, name: String, from: String, target: String },
    /// Closing the settings of a collection or folder with unsaved changes.
    CloseNode { id: String, name: String },
}

/// The settings of a collection or folder while they are edited: a copy, which only Save writes
/// into the workspace.
struct NodeEdit {
    id: String,
    auth: Value,
    vars: Value,
    /// A new OAuth token on its way, as `Tab::token_req`.
    token: Option<Pending>,
    bulk: Bulk,
    mask: bool,
}

impl NodeEdit {
    fn new(node: &Value) -> Self {
        let (auth, vars) = node_settings(node);
        Self { id: node["id"].as_str().unwrap_or("").to_string(), auth, vars, token: None, bulk: None, mask: true }
    }

    /// Whether it differs from the workspace (`cols`: its collections).
    fn dirty(&self, cols: &[Value]) -> bool {
        find_node(cols, &self.id).is_some_and(|n| node_settings(n) != (self.auth.clone(), self.vars.clone()))
    }
}

/// Forgets the closed settings `id`, unless they are on their way to Relay: they would be lost if
/// that failed.
fn close_node_edit<'a>(edits: &mut Vec<NodeEdit>, id: &str, mut writes: impl Iterator<Item = &'a TreeWrite>) {
    if !writes.any(|w| w.id == id) {
        edits.retain(|e| e.id != id);
    }
}

enum TreeOp {
    Open(Value),
    Run(String),
    NewRequest(String),
    NewFolder(String),
    Rename(String, String),
    Duplicate(String),
    Delete(String, String),
    /// A collection or folder written out as a Postman v2.1 file.
    Export(String),
    /// Auth and variables of a collection or folder.
    Settings(String),
    MoveTo(String, String),
    /// One place up (-1) or down (1) among its neighbours.
    Shift(String, i32),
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
    /// Requests sent, newest last, kept on disk (native-api-history.json).
    history: Vec<crate::apix::Hist>,
    /// Test switches only: nothing is written to the Relay workspace.
    no_save: bool,
    /// Test switch: sends the demo request this many more times (timing / diff screens).
    demo_repeat: u32,
    /// Test switch: a message to send once the demo WebSocket is open.
    demo_ws: Option<String>,
    /// Relay's left rail: 0 collections, 1 environments, 2 history.
    nav: u8,
    /// The environment open in the editor ("" = globals).
    env_edit: Option<String>,
    /// Environments or globals changed and not saved yet.
    state_dirty: bool,
    console: bool,
    log: Vec<LogEntry>,
    runner: Option<Runner>,
    modal: Option<Modal>,
    /// Width of the Collections / Environments / History switch (the search boxes match it).
    nav_w: f32,
    /// History filter by result: 0 all, 1 2xx, 2 4xx, 3 5xx, 4 errors.
    hist_status: u8,
    /// Secret-looking values in the environment editor show as dots.
    env_mask: bool,
    /// A history entry (its time) picked as the first side of a comparison.
    hist_mark: Option<i64>,
    /// Day headings of the history list, worked out when the history (or the day) changes.
    hist_days: HistDays,
    /// Runner: show only the requests that failed.
    run_failed_only: bool,
    /// Why the workspace could not be loaded (shown with Retry instead of a spinner).
    load_err: Option<String>,
    /// The status line about it.
    load_msg: Option<String>,
    /// A save asked for while another was on its way: sent once that one is back, so two
    /// writes of the whole workspace never race (an older one landing last would undo the newer).
    save_again: bool,
    /// The tab (uid) a dialog is about (Save as, Code, the close question): while that tab is in
    /// its own window, the dialog shows there instead of in the main window.
    modal_tab: Option<u64>,
    /// A popped-out tab whose window should come to the front (opened again from the tree).
    focus_popup: Option<u64>,
    /// The console hides credentials (Authorization, cookies, secret query values) until asked.
    console_mask: bool,
    /// Tabs closed lately, newest last (Ctrl+Shift+T).
    closed: Vec<ClosedTab>,
    /// The runner is on screen. Opening a request puts it in the background (it goes on), and the
    /// status bar brings it back; before, the request opened behind it and nothing showed.
    run_view: bool,
    /// Variables set from responses and not written to Relay yet.
    captured: bool,
    /// The save on its way was not asked for by hand: only a failure is told.
    save_quiet: bool,
    /// The status line a failed save left, taken away by the next save that works.
    save_msg: Option<String>,
    /// Requests put into the workspace here by the save on its way: taken out again when it fails,
    /// so a later save does not write edits discarded meanwhile.
    flight: Vec<NodeWrite>,
    /// The same for the save waiting behind it (`save_again`).
    queued: Vec<NodeWrite>,
    /// What "Try again" writes after a failed save: (tab uid, folder of a new request).
    retry: Vec<(u64, Option<String>)>,
    /// The save on its way carries edits of the environment editor.
    env_writing: bool,
    /// "Save" in the close question: these tabs close when the save has worked.
    close_saved: Vec<u64>,
    /// The last save failed and can be tried again (not a read-only workspace).
    save_retry: bool,
    /// Bulk edit of the environment editor: (table id, text), as `Tab::bulk`.
    env_bulk: Bulk,
    /// Open tabs kept for the next start.
    keep: KeepTabs,
    /// In a pane too narrow for both (see SPLIT_MIN): the collection list is on screen, not the content.
    list_open: bool,
    /// Settings of collections and folders being edited, also those not on screen.
    node_edits: Vec<NodeEdit>,
    /// The one on screen.
    node_open: Option<String>,
    /// Moves and settings written by the save on its way, the one behind it, and those "Try
    /// again" writes: the same roles as `flight`, `queued` and `retry`.
    tree_flight: Vec<TreeWrite>,
    tree_queued: Vec<TreeWrite>,
    tree_retry: Vec<TreeWrite>,
}

/// Below this pane width (a split window) the list and the content take turns: beside the 280 px
/// list the content had under 150 px left.
const SPLIT_MIN: f32 = 680.0;

/// When the open tabs were last looked at, and what was written then (native-api-tabs.json).
#[derive(Default)]
struct KeepTabs {
    /// The tabs of the last run are back (or there were none): from here on the file is ours.
    ready: bool,
    checked: Option<std::time::Instant>,
    written: String,
    /// Saved requests that were open but cannot be shown while the workspace is not loaded: they
    /// stay in the file and open once it is.
    waiting: Vec<Value>,
}


async fn relay_call(method: reqwest::Method, path: &'static str, body: Option<Value>) -> Result<Value, String> {
    let (url, sid) = backend::relay_session().await?;
    let client = reqwest::Client::new();
    // Relay runs on this computer: one that does not answer is stuck, and a save waiting for it for
    // 15 minutes held back every other save.
    let mut rq = client.request(method, format!("{}{}", url.trim_end_matches('/'), path)).timeout(std::time::Duration::from_secs(60)).header("X-Relay", "1").header("Cookie", format!("relay_sid={sid}"));
    if let Some(b) = body {
        rq = rq.header("Content-Type", "application/json").body(b.to_string());
    }
    let r = rq.send().await.map_err(|e| e.to_string())?;
    let status = r.status();
    let text = r.text().await.map_err(|e| e.to_string())?;
    relay_answer(status, &text)
}

/// Relay's answer: its JSON, or what went wrong. A proxy's HTML error page (502, 504…) used to
/// read as "error decoding response body"; now the status says what happened.
fn relay_answer(status: reqwest::StatusCode, text: &str) -> Result<Value, String> {
    let v = serde_json::from_str::<Value>(text);
    if status.is_success() {
        return v.map_err(|e| format!("{status}: {e}"));
    }
    let v = v.unwrap_or(Value::Null);
    Err(v["error"].as_str().map(str::to_string).unwrap_or_else(|| {
        let t = text.trim();
        // An HTML page is noise in a status line; a short plain text answer is kept.
        if t.is_empty() || t.starts_with('<') { status.to_string() } else { format!("{status}: {}", short(t.lines().next().unwrap_or(""), 120)) }
    }))
}

fn new_id() -> String {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("{:x}{n:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos())
}

/// The day label of each history entry, so the list does not call day_label for every row
/// (and count every day again) on every frame.
#[derive(Default)]
struct HistDays {
    key: Option<(usize, i64, i64, chrono::NaiveDate, bool)>,
    labels: Vec<String>,
}

impl HistDays {
    fn update(&mut self, hist: &[crate::apix::Hist], now: i64) {
        // "Today" / "Yesterday" move at midnight and follow the language.
        let key = (hist.len(), hist.first().map_or(0, |h| h.at), hist.last().map_or(0, |h| h.at), chrono::Local::now().date_naive(), crate::i18n::english());
        if self.key == Some(key) {
            return;
        }
        self.key = Some(key);
        self.labels = hist.iter().map(|h| crate::apix::day_label(h.at, now)).collect();
    }
}

/// How many of the leading `rows` (indices into `labels`) share the first one's label: the
/// count shown on a day heading, of the entries the filter lets through.
fn day_run(labels: &[String], rows: &[usize]) -> usize {
    let label = |k: usize| labels.get(k).map_or("", String::as_str);
    let Some(&first) = rows.first() else { return 0 };
    rows.iter().take_while(|&&k| label(k) == label(first)).count()
}

fn blank_request(name: &str) -> Value {
    json!({ "type": "request", "name": name, "method": "GET", "url": "", "headers": [], "params": [], "pathVars": [],
            "body": { "mode": "none", "raw": "", "rawLang": "json", "formdata": [], "urlencoded": [], "graphql": { "query": "", "variables": "" } },
            "auth": { "type": "inherit" } })
}

impl Api {
    /// Goes on with work in progress while the page is not drawn.
    pub fn background(&mut self, ctx: &egui::Context) {
        self.poll(ctx);
    }

    /// Work that closing DevSuite would cut off (see `ToolHooks` in main.rs).
    pub fn busy(&self) -> Option<String> {
        if let Some(r) = self.runner.as_ref().filter(|r| r.unfinished()) {
            return Some(r.title.clone());
        }
        if self.save.is_some() || self.tabs.iter().any(|t| t.sending.is_some()) {
            return Some(tr("Đang chạy").to_string());
        }
        // Unlike the tabs, these are in no file until they are saved.
        self.unsaved_settings()
    }

    /// Settings of a collection or folder, or an environment, changed and not saved.
    fn unsaved_settings(&self) -> Option<String> {
        if self.state_dirty {
            return Some(tr("Môi trường có thay đổi chưa lưu").to_string());
        }
        let n = self.node_edits.iter().find(|e| e.dirty(self.cols())).and_then(|e| find_node(self.cols(), &e.id))?;
        Some(tf(format!("Chưa lưu thiết lập của \"{}\"", short(n["name"].as_str().unwrap_or(""), 24))))
    }

    /// Writes what is only in memory yet, now.
    pub fn flush(&mut self) {
        if !self.keep.ready || self.no_save {
            return;
        }
        let cols = self.state.as_ref().map(|s| s["collections"].as_array().map(Vec::as_slice).unwrap_or(&[]));
        // While a save is on its way its tabs look saved: the file keeps their edits until it is.
        let writing: Vec<&NodeWrite> = self.flight.iter().chain(&self.queued).collect();
        let mut keep = tabs_to_keep(&self.tabs, self.active, cols, &writing);
        if let Some(a) = keep["tabs"].as_array_mut() {
            a.extend(self.keep.waiting.iter().cloned());
        }
        let text = keep.to_string();
        if text != self.keep.written {
            crate::apix::save_tabs(&text);
            self.keep.written = text;
        }
    }

    pub fn new(ctx: &egui::Context) -> Self {
        let history = crate::apix::load_history();
        if let Some(m) = crate::apix::history_problem() {
            crate::kit::toast(ctx, crate::kit::Kind::Error, m);
        }
        Self {
            state: None,
            load: Some(backend::spawn(ctx, relay_call(reqwest::Method::GET, "/api/state", None))),
            save: None,
            status: None,
            tabs: vec![],
            active: 0,
            filter: String::new(),
            demo: std::env::var("DEVSUITE_NATIVE_API_SEND").ok(),
            history,
            no_save: std::env::vars().any(|(k, _)| k.starts_with("DEVSUITE_NATIVE_API_") || k == "DEVSUITE_NATIVE_SHOT"),
            demo_repeat: 0,
            demo_ws: None,
            nav: 0,
            env_edit: None,
            state_dirty: false,
            console: false,
            log: vec![],
            runner: None,
            modal: None,
            nav_w: f32::INFINITY,
            hist_status: 0,
            env_mask: true,
            hist_mark: None,
            hist_days: HistDays::default(),
            run_failed_only: false,
            load_err: None,
            load_msg: None,
            save_again: false,
            modal_tab: None,
            focus_popup: None,
            console_mask: true,
            closed: vec![],
            run_view: false,
            captured: false,
            save_quiet: false,
            save_msg: None,
            flight: vec![],
            queued: vec![],
            retry: vec![],
            env_writing: false,
            close_saved: vec![],
            save_retry: false,
            env_bulk: None,
            keep: KeepTabs::default(),
            list_open: false,
            node_edits: vec![],
            node_open: None,
            tree_flight: vec![],
            tree_queued: vec![],
            tree_retry: vec![],
        }
    }

    /// The request tabs come forward: the environment editor closes, the runner goes on behind.
    fn show_tabs(&mut self) {
        self.env_edit = None;
        self.node_open = None;
        self.run_view = false;
        self.list_open = false;
    }

    /// Shows an environment ("" = globals) in the editor.
    fn edit_env(&mut self, id: String) {
        self.env_bulk = None;
        self.env_edit = Some(id);
        self.node_open = None;
        self.list_open = false;
    }

    fn cols(&self) -> &[Value] {
        self.state.as_ref().and_then(|s| s["collections"].as_array()).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Shows the settings of a collection or folder; edits not saved yet are still there.
    fn open_node(&mut self, id: &str) {
        let Some(edit) = find_node(self.cols(), id).map(NodeEdit::new) else { return };
        let keep = self.node_edits.iter().find(|e| e.id == id).is_some_and(|e| e.token.is_some() || e.dirty(self.cols()));
        if !keep {
            self.node_edits.retain(|e| e.id != id);
            self.node_edits.push(edit);
        }
        self.node_open = Some(id.to_string());
        self.env_edit = None;
        self.list_open = false;
    }

    /// Writes the edited settings into the workspace and saves it.
    fn save_node(&mut self, ctx: &egui::Context, id: &str) {
        let Some(e) = self.node_edits.iter().find(|e| e.id == id) else { return };
        let hidden = masked_anywhere(&json!({ "auth": e.auth })).map(|x| x.1).or_else(|| e.vars.to_string().contains(crate::apix::MASK).then(|| tr("Biến").to_string()));
        if let Some(place) = hidden {
            self.status = Some((masked_save_text(&place), true));
            return;
        }
        let (auth, vars) = (e.auth.clone(), e.vars.clone());
        if e.dirty(self.cols()) {
            let Some(cols) = self.state.as_mut().and_then(|s| s.get_mut("collections")) else { return };
            let Some(n) = cols.as_array().and_then(|c| find_node(c, id)) else { return };
            let before = NodeState::Settings { auth: n["auth"].clone(), vars: n["variables"].clone() };
            // A folder has no variables: what an import left there stays as it is.
            let vars = if n["type"] == "collection" { vars } else { n["variables"].clone() };
            let w = TreeWrite { id: id.to_string(), before, after: NodeState::Settings { auth, vars } };
            if !w.after.apply(cols, id) {
                return;
            }
            self.tree_queued.push(w);
        }
        self.save_state(ctx);
    }

    /// Moves a request or folder in the tree (see `move_node`, `shift_node`) and saves.
    fn change_place(&mut self, ctx: &egui::Context, id: &str, change: impl FnOnce(&mut Value) -> bool) -> bool {
        let Some(cols) = self.state.as_mut().and_then(|s| s.get_mut("collections")) else { return false };
        let Some(before) = node_place(cols, id) else { return false };
        if !change(cols) {
            return false;
        }
        let Some(after) = node_place(cols, id) else { return false };
        self.tree_queued.push(TreeWrite { id: id.to_string(), before, after });
        self.save_state(ctx);
        true
    }

    fn move_to(&mut self, ctx: &egui::Context, id: &str, name: &str, target: &str) {
        if !self.change_place(ctx, id, |cols| move_node(cols, id, target)) {
            self.status = Some((tr("Không chuyển được: thư mục đích không còn, hoặc nằm trong chính thư mục đang chuyển").into(), true));
            return;
        }
        // Its new folders open, so it can be seen where it went.
        let mut path = vec![];
        path_to(self.cols(), id, &mut path);
        for n in path {
            let mut st = egui::collapsing_header::CollapsingState::load_with_default_open(ctx, tree_state_id(n["id"].as_str().unwrap_or("")), true);
            st.set_open(true);
            st.store(ctx);
        }
        kit::toast(ctx, kit::Kind::Info, tf(format!("Đã chuyển \"{}\". Auth kế thừa và biến của collection lấy theo nơi mới.", short(name, 40))));
    }

    /// Brings back the tabs open when DevSuite was last closed, before any tab opened since.
    fn restore_tabs(&mut self, ctx: &egui::Context) {
        let cols = self.state.as_ref().map(|s| s["collections"].clone()).unwrap_or(Value::Null);
        if std::mem::replace(&mut self.keep.ready, true) {
            self.join_workspace(cols.as_array().map(Vec::as_slice).unwrap_or(&[]));
            return;
        }
        let kept = crate::apix::load_tabs();
        let (back, active) = tabs_from_kept(&kept, cols.as_array().map(Vec::as_slice).unwrap_or(&[]));
        if back.is_empty() {
            return;
        }
        let n = back.len();
        let fresh = std::mem::take(&mut self.tabs);
        self.active = if fresh.is_empty() { active.min(n - 1) } else { n + self.active.min(fresh.len() - 1) };
        self.tabs = back.into_iter().map(|(id, req, dirty)| {
            let mut t = Tab::new(id, req);
            t.dirty = dirty;
            t
        }).collect();
        // A request opened while the workspace was loading stays, once.
        self.tabs.extend(fresh);
        ctx.request_repaint();
    }

    /// The workspace did not load: requests with edits still come back (they are whole in the
    /// file); the others wait for a Retry that works.
    fn restore_drafts(&mut self) {
        if std::mem::replace(&mut self.keep.ready, true) {
            return;
        }
        let (drafts, active, waiting) = drafts_from_kept(&crate::apix::load_tabs());
        self.keep.waiting = waiting;
        if drafts.is_empty() {
            return;
        }
        let fresh = std::mem::take(&mut self.tabs);
        self.active = if fresh.is_empty() { active } else { drafts.len() + self.active.min(fresh.len() - 1) };
        self.tabs = drafts.into_iter().map(|(id, req, dirty)| {
            let mut t = Tab::new(id, req);
            t.dirty = dirty;
            t
        }).collect();
        self.tabs.extend(fresh);
    }

    /// The workspace loaded after drafts were already back: they meet their saved requests again,
    /// and the tabs that waited for it open behind them.
    fn join_workspace(&mut self, cols: &[Value]) {
        for t in self.tabs.iter_mut().filter(|t| t.id.is_some()) {
            match t.id.as_deref().and_then(|id| find_node(cols, id)) {
                Some(n) => refill_masked(&mut t.req, n),
                None => {
                    t.id = None;
                    t.dirty = true;
                    if let Some(o) = t.req.as_object_mut() {
                        o.remove("id");
                    }
                }
            }
        }
        let waiting = std::mem::take(&mut self.keep.waiting);
        let (back, _) = tabs_from_kept(&json!({ "tabs": waiting }), cols);
        for (id, req, dirty) in back {
            if self.tabs.iter().any(|t| t.id == id) {
                continue;
            }
            let mut t = Tab::new(id, req);
            t.dirty = dirty;
            self.tabs.push(t);
        }
    }

    /// Writes the open tabs when they changed, at most about once a second (there is no hook for
    /// the app closing). Secrets are masked, as in the history.
    fn keep_tabs(&mut self, ctx: &egui::Context) {
        const EVERY: std::time::Duration = std::time::Duration::from_millis(1200);
        if !self.keep.ready || self.no_save {
            return;
        }
        // Something is being typed or clicked in this very frame: look again a little later.
        if ctx.input(|i| !i.events.is_empty()) {
            ctx.request_repaint_after(EVERY);
        }
        let now = std::time::Instant::now();
        if self.keep.checked.is_some_and(|at| now.duration_since(at) < EVERY) {
            return;
        }
        self.keep.checked = Some(now);
        self.flush();
    }

    /// Something is on its way that only `poll` moves on.
    fn work_pending(&self) -> bool {
        self.save.is_some() || self.captured || self.runner.as_ref().is_some_and(Runner::unfinished) || self.tabs.iter().any(|t| t.sending.is_some() || t.token_req.is_some()) || self.node_edits.iter().any(|e| e.token.is_some())
    }

    /// Asks Relay for the workspace again after a failed load.
    fn retry_load(&mut self, ctx: &egui::Context) {
        self.load_err = None;
        self.status = None;
        self.load = Some(backend::spawn(ctx, relay_call(reqwest::Method::GET, "/api/state", None)));
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(r) = self.load.as_ref().and_then(Pending::poll) {
            self.load = None;
            match r {
                Ok(v) => {
                    self.state = Some(v["state"].clone()).filter(|s| s.is_object()).or(Some(json!({ "collections": [], "environments": [], "globals": [] })));
                    self.restore_tabs(ctx);
                }
                Err(e) => {
                    self.load_err = Some(e.clone());
                    self.restore_drafts();
                    let e = relay_problem(&e).0;
                    let m = tf(format!("Không tải được workspace Relay: {e}"));
                    self.load_msg = Some(m.clone());
                    self.status = Some((m, true));
                }
            }
        }
        if let Some(r) = self.save.as_ref().and_then(Pending::poll) {
            self.save = None;
            let quiet = std::mem::take(&mut self.save_quiet);
            self.save_retry = r.is_err();
            let saved = r.as_ref().is_ok_and(|v| v["readOnly"].as_bool() != Some(true));
            let failed = match r {
                Ok(v) if v["readOnly"].as_bool() == Some(true) => Some(tr("Workspace Relay của bạn chỉ đọc: chưa lưu").to_string()).filter(|_| !quiet),
                Ok(_) => {
                    // A toast: a status line that came and went moved the whole page down and up.
                    if !quiet {
                        kit::toast(ctx, kit::Kind::Ok, tr("Đã lưu vào Relay"));
                    }
                    if self.save_msg.is_some() && self.status.as_ref().map(|s| &s.0) == self.save_msg.as_ref() {
                        self.status = None;
                    }
                    self.save_msg = None;
                    None
                }
                Err(e) => {
                    let e = relay_problem(&e).0;
                    Some(tf(format!("Chưa lưu: {e}")))
                }
            };
            if let Some(m) = failed {
                self.save_msg = Some(m.clone());
                self.status = Some((m, true));
            }
            if saved {
                self.flight.clear();
                self.retry.clear();
                self.tree_flight.clear();
                self.tree_retry.clear();
                // Settings saved and no longer on screen are done with.
                let cols = self.state.as_ref().and_then(|s| s["collections"].as_array()).map(Vec::as_slice).unwrap_or(&[]);
                let open = self.node_open.as_deref();
                self.node_edits.retain(|e| open == Some(e.id.as_str()) || e.token.is_some() || e.dirty(cols));
                if !self.save_again {
                    self.env_writing = false;
                }
                // Tabs saved again meanwhile wait for that save.
                let (tabs, queued) = (&self.tabs, &self.queued);
                let (wait, done): (Vec<u64>, Vec<u64>) = std::mem::take(&mut self.close_saved).into_iter().partition(|u| queued.iter().any(|w| w.uid == *u));
                let close: Vec<u64> = done.into_iter().filter(|u| tabs.iter().any(|t| t.uid == *u && !t.dirty)).collect();
                self.close_saved = wait;
                self.close_tabs(&close);
            } else if !self.save_again {
                // Not written: these edits exist only in their tabs, which stay open. (With a save
                // waiting, that one carries them and decides.)
                self.close_saved.clear();
                self.state_dirty |= std::mem::take(&mut self.env_writing);
                let undone = std::mem::take(&mut self.flight);
                let mut moved = std::mem::take(&mut self.tree_flight);
                if let Some(cols) = self.state.as_mut().and_then(|s| s.get_mut("collections")) {
                    // Newest first; settings then count as edited again in their editor.
                    for w in moved.iter().rev() {
                        w.before.apply(cols, &w.id);
                    }
                    undo_writes(cols, &undone);
                }
                self.tree_retry.append(&mut moved);
                for w in undone {
                    for t in self.tabs.iter_mut().filter(|t| t.id.as_deref() == Some(w.id.as_str())) {
                        t.dirty = true;
                        if w.before.is_none() {
                            t.id = None;
                            if let Some(o) = t.req.as_object_mut() {
                                o.remove("id");
                            }
                        }
                    }
                    self.retry.retain(|x| x.0 != w.uid);
                    self.retry.push((w.uid, w.parent));
                }
            }
            // Changes made while that save was on its way: write the workspace as it is now.
            if std::mem::take(&mut self.save_again) {
                self.save_state(ctx);
            }
        }
        for t in &mut self.tabs {
            if let Some(r) = t.sending.as_ref().and_then(Pending::poll) {
                t.sending = None;
                t.sent_at = None;
                t.stop = None;
                let sent = t.sent.take().unwrap_or_else(|| t.req.clone());
                let (st, ms) = match &r {
                    Ok(v) => (v["status"].to_string(), v["ms"].as_u64().unwrap_or(0)),
                    Err(_) => ("Error".to_string(), 0),
                };
                crate::apix::push_history(&mut self.history, crate::apix::Hist { at: crate::apix::now_ms(), req: sent.clone(), status: st, ms, resp: r.as_ref().ok().map(crate::apix::keep_response) });
                if !self.no_save {
                    crate::apix::save_history(&self.history);
                }
                // The console shows a few KB of each body: it keeps the trimmed copy the history
                // keeps, not 200 whole responses (one can be 50 MB).
                self.log.push(LogEntry { at: chrono::Local::now().format("%H:%M:%S").to_string(), spec: t.spec.take().unwrap_or(Value::Null), response: r.as_ref().map(crate::apix::keep_response).map_err(Clone::clone), open: false });
                if self.log.len() > 200 {
                    self.log.remove(0);
                }
                match r {
                    Ok(v) => {
                        t.tests = run_tests(&sent, &v);
                        if let Some(state) = self.state.as_mut() {
                            let set = apply_captures(state, &sent, &v);
                            if !set.is_empty() {
                                self.captured = true;
                                kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã đặt biến: {}", set.join(", "))));
                            }
                        }
                        if !t.tests.is_empty() && t.res_tab == ResTab::Body && t.tests.iter().any(|x| !x.1) {
                            t.res_tab = ResTab::Tests;
                        }
                        t.prev = t.response.take().or_else(|| t.prev.take());
                        t.diff_cache = None;
                        t.response = Some(v);
                        // A new body: the cached parse is keyed by time, status and length,
                        // which a quick local API can repeat with a different body.
                        t.view = None;
                        t.parsed = None;
                        t.img = None;
                        t.error = None;
                    }
                    Err(e) => {
                        t.response = None;
                        t.tests.clear();
                        t.error = Some(e);
                    }
                }
            }
            if let Some(r) = t.token_req.as_ref().and_then(Pending::poll) {
                t.token_req = None;
                t.dirty |= take_token(ctx, &mut t.req["auth"], r);
            }
        }
        for e in &mut self.node_edits {
            if let Some(r) = e.token.as_ref().and_then(Pending::poll) {
                e.token = None;
                take_token(ctx, &mut e.auth, r);
            }
        }
        self.runner_tick(ctx);
        // Variables set from a response are kept: they lived in memory only and a login token was
        // gone after a restart. Edits not saved yet in the environment editor go with their own
        // Save; a run writes once, at its end.
        if self.captured && !self.state_dirty && self.save.is_none() && !self.runner.as_ref().is_some_and(Runner::busy) {
            self.captured = false;
            if !self.no_save {
                self.save_state(ctx);
                self.save_quiet = true;
            }
        }
        self.keep_tabs(ctx);
        if self.demo_repeat > 0 && !self.tabs.is_empty() && self.tabs.iter().all(|t| t.sending.is_none()) && self.tabs.last().is_some_and(|t| t.response.is_some()) {
            self.demo_repeat -= 1;
            let n = self.tabs.len() - 1;
            self.send(ctx, n);
        }
        if let Some(msg) = self.demo_ws.clone() {
            if let Some(l) = self.tabs.last_mut().and_then(|t| t.live.as_mut()) {
                if l.state == crate::apix::LiveState::Open {
                    l.send(&msg);
                    l.send("plain text works too");
                    self.demo_ws = None;
                }
            }
        }
    }

    fn open(&mut self, req: &Value) {
        let id = req["id"].as_str().map(str::to_string);
        if let Some(i) = self.tabs.iter().position(|t| t.id.is_some() && t.id == id) {
            if self.tabs[i].popped {
                // Already in its own window: bring that window forward.
                self.focus_popup = Some(self.tabs[i].uid);
            } else {
                self.active = i;
                self.show_tabs();
            }
            return;
        }
        self.tabs.push(Tab::new(id, req.clone()));
        self.active = self.tabs.len() - 1;
        self.show_tabs();
    }

    /// Saved requests for the command palette: (id, name, "METHOD · Collection / Folder").
    pub fn palette_requests(&self) -> Vec<(String, String, String)> {
        fn walk(items: &[Value], path: &str, out: &mut Vec<(String, String, String)>) {
            for n in items {
                let name = n["name"].as_str().unwrap_or("").to_string();
                match n["type"].as_str().unwrap_or("request") {
                    "request" | "ws" => {
                        let method = if n["type"] == "ws" { "WS".to_string() } else { n["method"].as_str().unwrap_or("GET").to_uppercase() };
                        out.push((n["id"].as_str().unwrap_or("").to_string(), name, format!("{method} · {path}")));
                    }
                    _ => {
                        let sub = if path.is_empty() { name } else { format!("{path} / {name}") };
                        walk(n["items"].as_array().map(Vec::as_slice).unwrap_or(&[]), &sub, out);
                    }
                }
            }
        }
        let mut out = vec![];
        if let Some(c) = self.state.as_ref().and_then(|s| s["collections"].as_array()) {
            walk(c, "", &mut out);
        }
        out
    }

    /// Opens a saved request from the command palette.
    pub fn palette_open(&mut self, id: &str) {
        let node = self.state.as_ref().and_then(|s| s["collections"].as_array()).and_then(|c| find_node(c, id)).cloned();
        if let Some(n) = node {
            self.nav = 0;
            self.open(&n);
        }
    }

    fn new_live(&mut self) {
        let mut req = json!({ "type": "ws", "name": "WebSocket", "url": "wss://", "headers": [], "protocols": "", "message": "{\n  \"type\": \"ping\"\n}", "msgFormat": "json" });
        if let Some(r) = req.as_object_mut() {
            r.remove("id");
        }
        self.tabs.push(Tab::new(None, req));
        self.active = self.tabs.len() - 1;
        self.show_tabs();
    }

    /// Imports a cURL command, a Postman collection or environment, or an OpenAPI document.
    fn import_now(&mut self, ctx: &egui::Context, text: &str, file: &str) -> Result<String, String> {
        let text = text.trim();
        if is_curl_text(text) {
            // Read first: a command that cannot be read leaves no empty tab behind.
            let mut req = blank_request("Untitled Request");
            apply_curl(&mut req, text)?;
            self.new_request();
            if let Some(t) = self.tabs.last_mut() {
                t.req = req;
            }
            return Ok(tr("Đã nhập lệnh cURL vào một tab mới").into());
        }
        let got = crate::apix::import_text(text, file)?;
        let state = self.state.as_mut().ok_or(tr("Workspace Relay chưa tải xong"))?;
        let msg = match got {
            crate::apix::Imported::Collection(c) => {
                if !state["collections"].is_array() {
                    state["collections"] = json!([]);
                }
                let msg = tf(format!("Đã nhập \"{}\" ({} request)", c["name"].as_str().unwrap_or(""), count_requests(&c)));
                state["collections"].as_array_mut().unwrap().push(c);
                self.nav = 0;
                msg
            }
            crate::apix::Imported::Environment(e) => {
                if !state["environments"].is_array() {
                    state["environments"] = json!([]);
                }
                let msg = tf(format!("Đã nhập môi trường \"{}\"", e["name"].as_str().unwrap_or("")));
                state["environments"].as_array_mut().unwrap().push(e);
                msg
            }
            crate::apix::Imported::Globals(rows) => {
                if !state["globals"].is_array() {
                    state["globals"] = json!([]);
                }
                let n = rows.len();
                state["globals"].as_array_mut().unwrap().extend(rows);
                tf(format!("Đã nhập {n} biến global"))
            }
        };
        self.save_state(ctx);
        Ok(msg)
    }

    fn new_request(&mut self) {
        self.tabs.push(Tab::new(None, blank_request("Untitled Request")));
        self.active = self.tabs.len() - 1;
        self.show_tabs();
    }

    fn save_state(&mut self, ctx: &egui::Context) {
        if self.no_save {
            self.state_dirty = false;
            self.queued.clear();
            self.tree_queued.clear();
            let close = std::mem::take(&mut self.close_saved);
            self.close_tabs(&close);
            self.status = Some((tr("Chế độ thử: thay đổi không được lưu vào Relay").into(), false));
            return;
        }
        let Some(state) = self.state.as_ref() else { return };
        self.env_writing |= std::mem::take(&mut self.state_dirty);
        self.captured = false;
        self.save_quiet = false;
        if self.save.is_some() {
            // One write at a time; the next one carries everything changed meanwhile.
            self.save_again = true;
            return;
        }
        for w in std::mem::take(&mut self.queued) {
            note_write(&mut self.flight, w);
        }
        self.tree_flight.append(&mut self.tree_queued);
        // The status bar says "Đang lưu…" meanwhile.
        self.save = Some(backend::spawn(ctx, relay_call(reqwest::Method::PUT, "/api/state", Some(json!({ "state": state })))));
    }

    /// "Try again" after a failed save: the requests it carried go back into the workspace as they
    /// are now (a tab closed since was discarded), then the save is sent.
    fn retry_save(&mut self, ctx: &egui::Context) {
        let mut problem = None;
        if let Some(cols) = self.state.as_mut().and_then(|s| s.get_mut("collections")) {
            for w in std::mem::take(&mut self.tree_retry) {
                // One deleted since stays deleted.
                if w.after.apply(cols, &w.id) {
                    self.tree_queued.push(w);
                }
            }
        }
        for (uid, parent) in std::mem::take(&mut self.retry) {
            let Some(cols) = self.state.as_mut().and_then(|s| s.get_mut("collections")) else { break };
            let Some(t) = self.tabs.iter_mut().find(|t| t.uid == uid && t.dirty) else { continue };
            if let Some((tab, place)) = masked_anywhere(&t.req) {
                t.req_tab = tab;
                problem = Some(masked_save_text(&place));
                continue;
            }
            match (t.id.clone(), parent) {
                (Some(id), _) => {
                    if put_node(cols, uid, &id, &t.req, &mut self.queued) {
                        t.dirty = false;
                    } else {
                        problem = Some(tr("Request này không còn trong Relay").into());
                    }
                }
                (None, Some(parent)) => {
                    let mut req = t.req.clone();
                    req["id"] = json!(new_id());
                    if add_node(cols, uid, &parent, &req, &mut self.queued) {
                        t.id = req["id"].as_str().map(str::to_string);
                        t.req = req;
                        t.dirty = false;
                    } else {
                        problem = Some(tr("Thư mục đã chọn không còn trong Relay: chưa lưu").into());
                    }
                }
                (None, None) => problem = Some(tr("Request này không còn trong Relay").into()),
            }
        }
        self.save_state(ctx);
        if let Some(m) = problem {
            self.status = Some((m, true));
        }
    }

    /// Writes the tab's request into the workspace and saves; a new request asks where to go.
    fn save_tab(&mut self, ctx: &egui::Context, i: usize) {
        let Some(state) = self.state.as_mut() else {
            // Save did nothing at all here, without a word.
            self.status = Some((tr("Workspace Relay chưa tải xong").into(), true));
            return;
        };
        let t = &mut self.tabs[i];
        if let Some((tab, place)) = masked_anywhere(&t.req) {
            t.req_tab = tab;
            self.status = Some((masked_save_text(&place), true));
            return;
        }
        match &t.id {
            Some(id) => {
                if !put_node(state.get_mut("collections").unwrap_or(&mut Value::Null), t.uid, id, &t.req, &mut self.queued) {
                    // Deleted elsewhere: it is a new request now, so Save can ask where to put it
                    // (it used to stop here, with no way to save the edits).
                    t.id = None;
                    self.save_tab(ctx, i);
                    self.status = Some((tr("Request này không còn trong Relay").into(), true));
                    return;
                }
                t.dirty = false;
                self.save_state(ctx);
            }
            None => {
                let target = state["collections"].as_array().and_then(|c| c.first()).and_then(|c| c["id"].as_str()).unwrap_or("").to_string();
                if target.is_empty() {
                    self.status = Some((tr("Hãy tạo một collection trước").into(), true));
                    return;
                }
                self.modal_tab = Some(t.uid);
                self.modal = Some(Modal::SaveAs { name: t.req["name"].as_str().unwrap_or("Untitled Request").to_string(), target, close: false });
            }
        }
    }

    fn save_new_into(&mut self, ctx: &egui::Context, target: &str, name: &str, close: bool) {
        let i = self.modal_index();
        let Some(state) = self.state.as_mut() else { return };
        let Some(t) = self.tabs.get_mut(i) else { return };
        if let Some((tab, place)) = masked_anywhere(&t.req) {
            t.req_tab = tab;
            self.status = Some((masked_save_text(&place), true));
            return;
        }
        let id = new_id();
        let mut req = t.req.clone();
        req["id"] = json!(id);
        req["name"] = json!(name);
        // The folder may have gone (deleted meanwhile): say so, and leave the tab as it was.
        if !add_node(&mut state["collections"], t.uid, target, &req, &mut self.queued) {
            self.status = Some((tr("Thư mục đã chọn không còn trong Relay: chưa lưu").into(), true));
            return;
        }
        t.req = req;
        t.id = Some(id);
        t.dirty = false;
        let uid = t.uid;
        if close {
            self.close_saved.push(uid);
        }
        self.save_state(ctx);
    }

    /// Closes tabs; when some have unsaved changes, asks first (Save / Don't save / Cancel).
    fn request_close(&mut self, mut uids: Vec<u64>) {
        if self.save.is_some() {
            // Saved a moment ago and not confirmed by Relay yet: these close when it is.
            let (flight, queued, tabs) = (&self.flight, &self.queued, &self.tabs);
            let (wait, now): (Vec<u64>, Vec<u64>) = uids.into_iter().partition(|u| flight.iter().chain(queued).any(|w| w.uid == *u) && tabs.iter().any(|t| t.uid == *u && !t.dirty));
            self.close_saved.extend(wait);
            uids = now;
        }
        if self.tabs.iter().any(|t| t.dirty && uids.contains(&t.uid)) {
            // One tab: the question shows where that tab is (its own window or the main one).
            self.modal_tab = if let [one] = uids.as_slice() { Some(*one) } else { None };
            self.modal = Some(Modal::CloseTabs { uids });
        } else {
            self.close_tabs(&uids);
        }
    }

    fn close_tabs(&mut self, uids: &[u64]) {
        let gone: Vec<usize> = self.tabs.iter().enumerate().filter(|(_, t)| uids.contains(&t.uid)).map(|(i, _)| i).collect();
        self.active = active_after(self.tabs.len(), self.active, &gone);
        // A request still on its way is stopped (its connection closes), not left running.
        for t in self.tabs.iter_mut().filter(|t| uids.contains(&t.uid)) {
            t.cancel_send();
        }
        let (gone, kept): (Vec<Tab>, Vec<Tab>) = std::mem::take(&mut self.tabs).into_iter().partition(|t| uids.contains(&t.uid));
        self.tabs = kept;
        for t in gone {
            // An untouched empty tab is not worth coming back to.
            if t.req["url"].as_str().is_none_or(str::is_empty) && !t.dirty {
                continue;
            }
            self.closed.push(ClosedTab { id: t.id, req: t.req, dirty: t.dirty });
        }
        let over = self.closed.len().saturating_sub(CLOSED_MAX);
        self.closed.drain(..over);
    }

    /// Ctrl+Shift+T: the tab closed last comes back with its edits, also ones closed with
    /// "Don't save" (its response is in the history).
    fn reopen_closed(&mut self) {
        let Some(c) = self.closed.pop() else { return };
        // Saved request: gone from Relay meanwhile, it comes back as a new one; open in another
        // tab, that tab is shown and this copy of the edits is kept as a new request.
        let there = c.id.as_deref().is_some_and(|id| self.state.as_ref().and_then(|s| s["collections"].as_array()).is_some_and(|a| find_node(a, id).is_some()));
        if let Some(i) = self.tabs.iter().position(|t| c.id.is_some() && t.id == c.id) {
            if !c.dirty {
                if self.tabs[i].popped {
                    self.focus_popup = Some(self.tabs[i].uid);
                } else {
                    self.active = i;
                    self.show_tabs();
                }
                return;
            }
        }
        let taken = self.tabs.iter().any(|t| c.id.is_some() && t.id == c.id);
        let id = c.id.filter(|_| there && !taken);
        let mut req = c.req;
        if id.is_none() {
            if let Some(o) = req.as_object_mut() {
                o.remove("id");
            }
        }
        let mut t = Tab::new(id, req);
        t.dirty = c.dirty;
        self.tabs.push(t);
        self.active = self.tabs.len() - 1;
        self.show_tabs();
    }

    /// "Save" in the close question: saved requests are written back and close; a new request
    /// asks where to go (and closes once saved); tabs without changes just close.
    fn close_saving(&mut self, ctx: &egui::Context, uids: &[u64]) {
        let Some(state) = self.state.as_mut() else {
            self.status = Some((tr("Workspace Relay chưa tải: chưa lưu và chưa đóng gì").into(), true));
            return;
        };
        let mut close = vec![];
        let mut new_ones = vec![];
        let mut hidden: Option<String> = None;
        let mut wrote = false;
        let mut lost = vec![];
        for t in self.tabs.iter_mut().filter(|t| uids.contains(&t.uid)) {
            match (&t.id, t.dirty) {
                (_, false) => close.push(t.uid),
                // Stays open: saving would write "••••" over the real secret.
                (Some(_), true) if masked_anywhere(&t.req).is_some() => {
                    if let Some((tab, place)) = masked_anywhere(&t.req) {
                        t.req_tab = tab;
                        hidden = Some(masked_save_text(&format!("\"{}\" · {place}", short(t.req["name"].as_str().unwrap_or(""), 40))));
                    }
                }
                (Some(id), true) => {
                    if put_node(state.get_mut("collections").unwrap_or(&mut Value::Null), t.uid, id, &t.req, &mut self.queued) {
                        t.dirty = false;
                        wrote = true;
                        // Closes once Relay has it (see poll): a failed save lost the edits.
                        self.close_saved.push(t.uid);
                    } else {
                        lost.push(t.req["name"].as_str().unwrap_or("").to_string());
                    }
                }
                (None, true) => new_ones.push(t.uid),
            }
        }
        if wrote {
            self.save_state(ctx);
        }
        self.close_tabs(&close);
        if hidden.is_some() {
            self.status = hidden.map(|m| (m, true));
        }
        if !lost.is_empty() {
            self.status = Some((tf(format!("Không còn trong Relay, vẫn để mở: {}", lost.join(", "))), true));
        }
        if let Some(first) = new_ones.first() {
            if new_ones.len() > 1 {
                kit::toast(ctx, kit::Kind::Info, tf(format!("{} request mới vẫn mở: lưu từng cái bằng Ctrl+S", new_ones.len() - 1)));
            }
            if let Some(i) = self.tabs.iter().position(|t| t.uid == *first) {
                if !self.tabs[i].popped {
                    self.active = i;
                }
                // Save as shows where that tab is (save_tab notes it in modal_tab).
                self.save_tab(ctx, i);
                if let Some(Modal::SaveAs { close, .. }) = self.modal.as_mut() {
                    *close = true;
                }
            }
        }
    }

    fn send(&mut self, ctx: &egui::Context, i: usize) {
        let Some(t) = self.tabs.get_mut(i) else { return };
        if send_blocked(&t.req).is_some() {
            return;
        }
        let own = match &self.state {
            Some(state) => effective_auth(state, t.id.as_deref(), &t.req["auth"]),
            None => t.req["auth"].clone(),
        };
        if let Some((tab, place)) = masked_part(&t.req, &own) {
            // Secrets are not kept on disk: "••••" would go out and come back as a puzzling 401.
            t.req_tab = tab;
            kit::toast(ctx, kit::Kind::Error, masked_send_text(place));
            return;
        }
        // Without the Relay workspace (it failed to load) the request still goes, without
        // variables or inherited auth, as the tab already shows it.
        let (vars, auth) = match &self.state {
            Some(state) => (variables(state, t.id.as_deref()), effective_auth(state, t.id.as_deref(), &t.req["auth"])),
            None => (HashMap::new(), t.req["auth"].clone()),
        };
        let spec = build(&t.req, &vars, &auth);
        // A request still on its way (Enter pressed again) is stopped, not left running.
        t.cancel_send();
        t.error = None;
        t.sent = Some(t.req.clone());
        t.spec = Some(spec.clone());
        let stop = std::sync::Arc::new(tokio::sync::Notify::new());
        t.stop = Some(stop.clone());
        t.sent_at = Some(std::time::Instant::now());
        t.sending = Some(backend::spawn(ctx, send_request_stoppable(spec, Some(stop))));
    }

    fn start_run(&mut self, id: &str) {
        let Some(state) = &self.state else { return };
        let Some(node) = find_node(state["collections"].as_array().map(Vec::as_slice).unwrap_or(&[]), id) else { return };
        let mut queue = vec![];
        collect_requests(node, &mut queue);
        let delay = self.runner.as_ref().map_or(0, |r| r.delay);
        self.run_view = true;
        self.list_open = false;
        self.node_open = None;
        self.runner = Some(Runner::new(node["name"].as_str().unwrap_or("").to_string(), queue.into_iter().map(|r| (r["id"].as_str().map(str::to_string), r)).collect(), delay));
    }

    fn runner_tick(&mut self, ctx: &egui::Context) {
        let Some(run) = self.runner.as_mut() else { return };
        let Some(state) = self.state.as_mut() else { return };
        if let Some(r) = run.pending.as_ref().and_then(|(p, _, _)| p.poll()) {
            let (_, req, spec) = run.pending.take().unwrap();
            let name = req["name"].as_str().unwrap_or("").to_string();
            let method = req["method"].as_str().unwrap_or("GET").to_string();
            let detail = Some(RunDetail { spec: cut_spec(spec), response: r.as_ref().map(crate::apix::keep_response).map_err(Clone::clone) });
            match r {
                Ok(v) => {
                    let tests = run_tests(&req, &v);
                    if !apply_captures(state, &req, &v).is_empty() {
                        self.captured = true;
                    }
                    let status = v["status"].as_u64().unwrap_or(0);
                    run.rows.push(RunRow { name, method, url: v["url"].as_str().unwrap_or("").to_string(), status: format!("{status} {}", v["reason"].as_str().unwrap_or("")), ms: v["ms"].as_u64().unwrap_or(0), tests, error: status >= 400, detail, open: false });
                }
                Err(e) => run.rows.push(RunRow { name, method, url: req["url"].as_str().unwrap_or("").to_string(), status: e, ms: 0, tests: vec![], error: true, detail, open: false }),
            }
            drop_old_details(&mut run.rows);
            if run.delay > 0 && !run.stop && run.next < run.queue.len() {
                run.wait_until = Some(std::time::Instant::now() + std::time::Duration::from_millis(run.delay));
            }
        }
        if run.stop {
            run.wait_until = None;
        }
        let now = std::time::Instant::now();
        if run.wait_until.is_some_and(|at| now >= at) {
            run.wait_until = None;
        }
        if run.pending.is_none() && run.wait_until.is_none() && !run.stop && run.next < run.queue.len() {
            let (id, req) = run.queue[run.next].clone();
            run.next += 1;
            let vars = variables(state, id.as_deref());
            let auth = effective_auth(state, id.as_deref(), &req["auth"]);
            let spec = build(&req, &vars, &auth);
            run.pending = Some((backend::spawn(ctx, send_request(spec.clone())), req, spec));
        }
        if !run.busy() && (run.stop || run.next >= run.queue.len()) && run.elapsed == 0 {
            run.elapsed = run.started.elapsed().as_millis().max(1);
        }
        if let Some(at) = run.wait_until {
            // The pause ends without any input: wake up for it (and the elapsed label meanwhile).
            ctx.request_repaint_after(at.saturating_duration_since(now).min(std::time::Duration::from_millis(250)));
        } else if run.pending.is_some() {
            // Only the elapsed time label moves while waiting; polls wake the UI themselves.
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
    }

    fn tree_op(&mut self, ctx: &egui::Context, op: TreeOp) {
        match op {
            TreeOp::Open(r) => self.open(&r),
            TreeOp::Run(id) => {
                self.start_run(&id);
                self.env_edit = None;
            }
            TreeOp::NewRequest(parent) => {
                let Some(state) = self.state.as_mut() else { return };
                let mut req = blank_request("New Request");
                req["id"] = json!(new_id());
                if let Some(n) = find_node_mut(&mut state["collections"], &parent) {
                    if !n["items"].is_array() {
                        n["items"] = json!([]);
                    }
                    n["items"].as_array_mut().unwrap().push(req.clone());
                    n["open"] = json!(true);
                }
                self.open(&req);
                self.save_state(ctx);
            }
            TreeOp::NewFolder(parent) => self.modal = Some(Modal::NewFolder { parent, name: "New Folder".into() }),
            TreeOp::Rename(id, name) => self.modal = Some(Modal::Rename { id, name }),
            TreeOp::Delete(id, name) => self.modal = Some(Modal::Delete { id, name }),
            TreeOp::Settings(id) => self.open_node(&id),
            TreeOp::MoveTo(id, name) => {
                let place = self.state.as_ref().and_then(|s| node_place(&s["collections"], &id));
                if let Some(NodeState::Place { parent: Some(from), .. }) = place {
                    self.modal = Some(Modal::MoveTo { id, name, target: from.clone(), from });
                }
            }
            TreeOp::Shift(id, by) => {
                self.change_place(ctx, &id, |cols| shift_node(cols, &id, by));
            }
            TreeOp::Duplicate(id) => {
                let Some(state) = self.state.as_mut() else { return };
                if dup_node(&mut state["collections"], &id) {
                    self.save_state(ctx);
                }
            }
            TreeOp::Export(id) => {
                let Some(node) = self.state.as_ref().and_then(|s| find_node(s["collections"].as_array().map(Vec::as_slice).unwrap_or(&[]), &id)) else { return };
                let (pm, skipped) = crate::apix::export_postman(node);
                let name = node["name"].as_str().unwrap_or("").to_string();
                let Some(path) = rfd::FileDialog::new().set_title(crate::i18n::t("Xuất collection (Postman v2.1)")).set_file_name(crate::apix::export_file_name(&name)).add_filter("JSON", &["json"]).save_file() else { return };
                let text = serde_json::to_string_pretty(&pm).unwrap_or_default();
                match crate::theme::write_atomic(&path, &text) {
                    Ok(_) if skipped > 0 => kit::toast(ctx, kit::Kind::Info, crate::i18n::tf(format!("Đã xuất \"{name}\"; bỏ qua {skipped} phiên WebSocket / SSE (Postman v2.1 không có chỗ cho chúng)"))),
                    Ok(_) => kit::toast(ctx, kit::Kind::Ok, crate::i18n::tf(format!("Đã xuất \"{name}\" ra {}", path.display()))),
                    Err(e) => kit::toast(ctx, kit::Kind::Error, crate::i18n::tf(format!("Không xuất được: {e}"))),
                }
            }
        }
    }

    fn new_collection(&mut self, ctx: &egui::Context) {
        let Some(state) = self.state.as_mut() else { return };
        if !state["collections"].is_array() {
            state["collections"] = json!([]);
        }
        let id = new_id();
        state["collections"].as_array_mut().unwrap().push(json!({ "type": "collection", "id": id, "name": "New Collection", "items": [], "open": true, "variables": [], "auth": { "type": "none" } }));
        self.modal = Some(Modal::Rename { id, name: "New Collection".into() });
        self.save_state(ctx);
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        // Relay keeps its own look, as in the WebView app.
        let rp = crate::theme::relay(p);
        let p = &rp;
        *ui.visuals_mut() = crate::theme::visuals(p);
        ui.painter().rect_filled(ui.max_rect(), 0.0, p.bg);
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        if self.tabs.iter().any(|t| t.sending.is_some() || t.token_req.is_some()) || self.node_edits.iter().any(|e| e.token.is_some()) || self.load.is_some() || self.save.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        if self.state.is_some() {
            if let Some(url) = self.demo.take() {
                self.new_request();
                let t = self.tabs.last_mut().unwrap();
                t.req["url"] = json!(url);
                t.req["name"] = json!("Test request");
                sync_params_from_url(&mut t.req);
                // Test switch DEVSUITE_NATIVE_API_VIEW: tests / code / console / runner / runner-row.
                let view = std::env::var("DEVSUITE_NATIVE_API_VIEW").unwrap_or_default();
                if view == "tests" || view.starts_with("runner") {
                    t.req["assertions"] = json!([
                        { "enabled": true, "source": "status", "path": "", "op": "equals", "value": "200" },
                        { "enabled": true, "source": "time", "path": "", "op": "less than", "value": "1000" },
                        { "enabled": true, "source": "json", "path": "status", "op": "equals", "value": "green" },
                        { "enabled": true, "source": "header", "path": "content-type", "op": "contains", "value": "json" }
                    ]);
                    t.req["captures"] = json!([{ "enabled": true, "var": "clusterName", "source": "json", "path": "cluster_name" }]);
                    t.req_tab = ReqTab::Tests;
                }
                if view == "code" {
                    self.modal = Some(Modal::Code { lang: 0 });
                }
                if view == "console" {
                    self.console = true;
                }
                if view == "timing" || view == "diff" {
                    self.demo_repeat = 5;
                    t.res_tab = if view == "timing" { ResTab::Timing } else { ResTab::Diff };
                }
                if view == "history" {
                    self.nav = 2;
                }
                // Test switch: opens one part of the request or the response.
                match view.as_str() {
                    "auth" => {
                        t.req_tab = ReqTab::Auth;
                        t.req["auth"] = json!({ "type": "oauth2", "oauth2": { "grant": "client_credentials", "clientAuth": "header", "clientId": "demo" } });
                    }
                    "headers" => {
                        t.req_tab = ReqTab::Headers;
                        t.res_tab = ResTab::Headers;
                        t.req["headers"] = json!([{ "key": "X-Demo", "value": "1", "enabled": true }, { "key": "X-Off", "value": "{{none}}", "enabled": false }]);
                    }
                    "body" => {
                        t.req_tab = ReqTab::Body;
                        t.res_view = 2;
                        t.req["body"]["mode"] = json!("raw");
                        t.req["body"]["raw"] = json!("{\n  \"name\": \"demo\"\n}");
                    }
                    "vars" => {
                        t.req_tab = ReqTab::Vars;
                        t.req["captures"] = json!([{ "enabled": true, "var": "clusterName", "source": "json", "path": "cluster_name" }]);
                    }
                    "settings" => t.req_tab = ReqTab::Settings,
                    "cookies" | "jar" => {
                        t.res_tab = ResTab::Cookies;
                        t.cookie_jar = view == "jar";
                    }
                    "env" => {
                        if let Some(s) = self.state.as_mut() {
                            s["environments"] = json!([{ "id": "demo-env", "name": "Local demo environment with a long name", "values": [{ "key": "base", "value": "http://127.0.0.1", "enabled": true }, { "key": "token", "value": "sample", "enabled": true }, { "key": "base", "value": "http://localhost", "enabled": false }] }]);
                        }
                        self.nav = 1;
                        self.env_edit = Some("demo-env".into());
                    }
                    _ => {}
                }
                if view.starts_with("runner") {
                    let req = self.tabs.last().unwrap().req.clone();
                    // The server of the demo request, never one found on a well-known port.
                    let base = reqwest::Url::parse(req["url"].as_str().unwrap_or("")).map(|u| u.origin().ascii_serialization()).unwrap_or_default();
                    let mut reqs = vec![];
                    for (i, path) in ["/", "/_cluster/health", "/_cat/indices?format=json", "/_nodes/stats"].iter().enumerate() {
                        let mut r = req.clone();
                        r["name"] = json!(format!("Step {} {path}", i + 1));
                        r["url"] = json!(format!("{base}{path}"));
                        reqs.push((None, r));
                    }
                    self.runner = Some(Runner::new("Demo run".into(), reqs, 0));
                    self.run_view = true;
                } else {
                    let n = self.tabs.len() - 1;
                    self.send(&ctx, n);
                }
            }
        }
        if self.state.is_some() {
            if let Ok(path) = std::env::var("DEVSUITE_NATIVE_API_IMPORT") {
                // Test switch: imports a file in memory (never saved), shows the tree.
                std::env::remove_var("DEVSUITE_NATIVE_API_IMPORT");
                let name = std::path::Path::new(&path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| self.import_now(&ctx, &t, &name)) {
                    Ok(m) => {
                        kit::toast(&ctx, kit::Kind::Ok, m);
                        if let Some(a) = self.state.as_mut().and_then(|s| s["collections"].as_array_mut()) {
                            for c in a.iter_mut() {
                                c["open"] = json!(false);
                            }
                        }
                        if let Some(c) = self.state.as_mut().and_then(|s| s["collections"].as_array_mut()).and_then(|a| a.last_mut()) {
                            c["open"] = json!(true);
                            for it in c["items"].as_array_mut().into_iter().flatten().take(3) {
                                it["open"] = json!(true);
                            }
                            let first = c["items"].as_array().and_then(|a| a.first()).and_then(|f| f["items"].as_array().and_then(|x| x.get(1)).cloned());
                            if let Some(r) = first {
                                self.open(&r);
                            }
                        }
                    }
                    Err(e) => self.status = Some((e, true)),
                }
            }
            if let Ok(view) = std::env::var("DEVSUITE_NATIVE_API_LIVE") {
                // Test switch: ws | sse against local demo servers.
                std::env::remove_var("DEVSUITE_NATIVE_API_LIVE");
                let (ws, sse) = crate::apix::demo_servers();
                self.new_live();
                let t = self.tabs.last_mut().unwrap();
                if view == "sse" {
                    t.req["url"] = json!(format!("http://127.0.0.1:{sse}/events"));
                    t.req["name"] = json!("Price stream");
                } else {
                    t.req["url"] = json!(format!("ws://127.0.0.1:{ws}/echo"));
                    t.req["name"] = json!("Echo socket");
                    t.req["message"] = json!("{\n  \"type\": \"subscribe\",\n  \"channel\": \"orders\"\n}");
                    self.demo_ws = Some("{\"type\":\"subscribe\",\"channel\":\"orders\"}".into());
                }
                let url = t.req["url"].as_str().unwrap_or("").to_string();
                t.live = Some(crate::apix::Live::connect(&ctx, &url, vec![], ""));
            }
            if let (Ok(id), true) = (std::env::var("DEVSUITE_NATIVE_API_OPEN"), std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some()) {
                // Test switch: opens (and sends) a saved request of the made-up workspace by id.
                std::env::remove_var("DEVSUITE_NATIVE_API_OPEN");
                self.palette_open(&id);
                if !self.tabs.is_empty() {
                    let n = self.active;
                    self.send(&ctx, n);
                }
            }
            if std::env::var("DEVSUITE_NATIVE_API_VIEW").as_deref() == Ok("import") && self.modal.is_none() && self.tabs.is_empty() {
                self.modal = Some(Modal::Import { text: String::new() });
            }
            // Test switches: the settings of the first collection or its first folder, the Move
            // dialog of that folder, and the first row of the demo run open.
            if self.no_save {
                let view = std::env::var("DEVSUITE_NATIVE_API_VIEW").unwrap_or_default();
                let first = self.cols().first().map(|c| (c["id"].as_str().unwrap_or("").to_string(), c["items"][0]["id"].as_str().unwrap_or("").to_string(), c["items"][0]["name"].as_str().unwrap_or("").to_string()));
                match (view.as_str(), first) {
                    ("collection", Some((id, ..))) if self.node_open.is_none() => self.open_node(&id),
                    ("folder", Some((_, id, _))) if self.node_open.is_none() => self.open_node(&id),
                    ("move", Some((_, id, name))) if self.modal.is_none() => self.tree_op(&ctx, TreeOp::MoveTo(id, name)),
                    ("runner-row", _) => {
                        if let Some(r) = self.runner.as_mut().and_then(|r| r.rows.first_mut()) {
                            r.open = true;
                        }
                    }
                    _ => {}
                }
            }
        }
        // Relay's top bar and status bar.
        let mut import = false;
        let mut new = false;
        let pane_w = ui.available_width();
        let narrow = pane_w < SPLIT_MIN;
        // Icons without labels: with them the header alone needs about 780 px.
        let compact = pane_w < 780.0;
        egui::Panel::top("api-header").frame(egui::Frame::NONE).show(ui, |ui| {
            crate::kit::app_header(ui, p, "push", "Relay", Color32::from_rgb(0x7c, 0x5c, 0xff), |ui| {
                if narrow && kit::icon_btn_on(ui, p, "list", if self.list_open { tr("Ẩn danh sách, về lại nội dung") } else { tr("Hiện danh sách collection, môi trường và lịch sử") }, self.list_open).clicked() {
                    self.list_open = !self.list_open;
                }
                if compact {
                    new = crate::kit::flat_btn(ui, p, "plus", "").on_hover_text(tr("Request mới (Ctrl+T)")).clicked();
                    import = crate::kit::flat_btn(ui, p, "import", "").on_hover_text(tr("Nhập")).clicked();
                } else {
                    new = crate::kit::flat_btn(ui, p, "plus", tr("Request mới")).clicked();
                    import = crate::kit::flat_btn(ui, p, "import", tr("Nhập")).on_hover_text(tr("Collection hoặc môi trường Postman, OpenAPI / Swagger (JSON, YAML), cURL")).clicked();
                }
                if crate::kit::flat_btn(ui, p, "link", if compact { "" } else { "WebSocket / SSE" }).on_hover_text(tr("WebSocket / SSE mới")).clicked() {
                    self.new_live();
                }
                let env_w = if self.state.is_some() { env_combo_w(ui.available_width()) + 54.0 } else { 0.0 };
                // The list has the same search box: no second one in a narrow pane.
                if !narrow {
                let (lead, w) = header_search(ui.available_width(), env_w);
                ui.add_space(lead);
                let sr = ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text(tr("Tìm request…")).desired_width(w).min_size(egui::vec2(0.0, 30.0)).align(egui::Align2::LEFT_CENTER));
                if sr.changed() && self.nav == 1 {
                    // The environments are not searched: typing here did nothing one could see.
                    self.nav = 0;
                }
                }
                let env_w = (ui.available_width() - 54.0).clamp(110.0, 190.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(6.0);
                    self.env_picker(ui, p, env_w);
                });
            });
        });
        egui::Panel::bottom("api-status").frame(egui::Frame::new().fill(p.panel)).show(ui, |ui| {
            ui.horizontal(|ui| {
                let left = vec![if self.load.is_some() { tr("Đang tải…").to_string() } else if self.state.is_none() { tr("○ Chưa tải được workspace").to_string() } else { tr("● Sẵn sàng").to_string() }];
                let right = vec![tf(format!("{} đã gửi", self.history.len())), if self.save.is_some() { tr("Đang lưu…").into() } else if let Some(m) = self.unsaved_settings() { m } else { tr("Workspace Relay").into() }];
                let label = format!("▤ {}{}", tr("Console"), if self.log.is_empty() { String::new() } else { format!(" ({})", self.log.len()) });
                let font = egui::FontId::proportional(11.5);
                let tw = ui.fonts_mut(|f| f.layout_no_wrap(label.clone(), font.clone(), p.fg2).size().x);
                // The runner behind a request or an environment: how far it is, a click brings it back.
                let run = self.runner.as_ref().filter(|_| !self.run_view || self.env_edit.is_some() || self.node_open.is_some()).map(|r| format!("▶ Runner {} / {}", r.rows.len(), r.queue.len()));
                let run_w = run.as_ref().map_or(0.0, |l| ui.fonts_mut(|f| f.layout_no_wrap(l.clone(), font.clone(), p.fg2).size().x) + 16.0 + ui.spacing().item_spacing.x);
                // Room for the button as it is: with 100+ requests its count ran off the window.
                ui.scope(|ui| {
                    ui.set_width((ui.available_width() - tw - 16.0 - run_w - ui.spacing().item_spacing.x - 4.0).max(60.0));
                    crate::kit::status_bar(ui, p, &left, &right);
                });
                if let Some(l) = run {
                    let (rr, r) = ui.allocate_exact_size(egui::vec2(run_w - ui.spacing().item_spacing.x, 20.0), egui::Sense::click());
                    if r.hovered() {
                        ui.painter().rect_filled(rr, 4.0, p.bg3);
                    }
                    ui.painter().text(rr.center(), egui::Align2::CENTER_CENTER, l, font.clone(), p.accent);
                    if r.on_hover_text(tr("Quay lại Runner")).clicked() {
                        self.env_edit = None;
                        self.node_open = None;
                        self.run_view = true;
                        self.list_open = false;
                    }
                }
                let (cr, r) = ui.allocate_exact_size(egui::vec2(tw + 16.0, 20.0), egui::Sense::click());
                if self.console {
                    ui.painter().rect_filled(cr, 4.0, crate::kit::accent_bg(p));
                } else if r.hovered() {
                    ui.painter().rect_filled(cr, 4.0, p.bg3);
                }
                ui.painter().text(cr.center(), egui::Align2::CENTER_CENTER, label, font, if self.console { p.accent } else { p.fg2 });
                if r.on_hover_text(if self.console { tr("Ẩn console") } else { tr("Hiện console: các request như đã gửi, sau khi điền biến") }).clicked() {
                    self.console = !self.console;
                }
            });
        });
        if self.console {
            egui::Panel::bottom("api-console").resizable(true).default_size((ui.available_height() * 0.34).clamp(120.0, 220.0)).frame(egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).inner_margin(8)).show(ui, |ui| self.console_ui(ui, p));
        }
        // Ctrl+T also from the home page, the environment editor and the runner (it worked only
        // with a request tab on screen).
        if new || (self.modal.is_none() && ui.input(|i| i.modifiers.command && !i.modifiers.shift && !i.modifiers.alt && i.key_pressed(egui::Key::T))) {
            self.new_request();
        }
        if import {
            self.modal = Some(Modal::Import { text: String::new() });
        }
        if self.modal.is_none() && ui.input(|i| i.modifiers.command && i.modifiers.shift && i.key_pressed(egui::Key::T)) {
            self.reopen_closed();
        }
        // Live streams ask for frames only while this page was drawn lately (see apix::Live).
        crate::apix::mark_page_drawn(ctx.cumulative_frame_nr_for(egui::ViewportId::ROOT));
        for t in &mut self.tabs {
            if let Some(l) = t.live.as_mut() {
                l.poll();
            }
        }
        let mut ops = vec![];
        let side = egui::Frame::new().fill(p.bg).inner_margin(egui::Margin { left: 10, right: 8, top: 10, bottom: 6 });
        // As it was at the start of the frame: a click in the list may close it for the next one.
        let list_only = narrow && self.list_open;
        if list_only {
            egui::CentralPanel::default().frame(side).show(ui, |ui| {
                self.status_row(ui, p, self.nav != 2);
                self.side_ui(ui, p, &ctx, &mut ops);
            });
        } else if !narrow {
            // The content keeps 400 px, also when the list was dragged wide in a bigger window.
            egui::Panel::left("api-tree").resizable(true).default_size(280.0).max_size(pane_w - 400.0).frame(side).show(ui, |ui| self.side_ui(ui, p, &ctx, &mut ops));
        }
        for op in ops {
            self.tree_op(&ctx, op);
        }
        if !list_only {
            egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg)).show(ui, |ui| {
            self.status_row(ui, p, !narrow && self.nav != 2);
            if self.env_edit.is_some() {
                self.env_editor(ui, p, &ctx);
                return;
            }
            if self.node_open.is_some() {
                self.node_ui(ui, p, &ctx);
                return;
            }
            if self.runner.is_some() && self.run_view {
                self.runner_ui(ui, p);
                return;
            }
            if !self.tabs.iter().any(|t| !t.popped) {
                self.home_ui(ui, p);
                return;
            }
            self.fix_active();
            self.tabs_bar(ui, p);
            self.fix_active();
            if self.tabs.get(self.active).is_none_or(|t| t.popped) {
                return;
            }
            let i = self.active;
            self.tab_view(ui, p, &ctx, i);
            });
        }
        match self.modal_tab.and_then(|u| self.tabs.iter().find(|t| t.uid == u)) {
            // The dialog belongs to a tab in its own window: it shows there (see popups), and this
            // window waits so nothing here replaces it meanwhile.
            Some(t) if t.popped && self.modal.is_some() => {
                if modal_elsewhere(&ctx, p) {
                    ctx.send_viewport_cmd_to(popup_viewport(t.uid), egui::ViewportCommand::Focus);
                }
            }
            _ => self.modal_ui(&ctx, p),
        }
    }

    /// The list side: collections, environments or the history.
    fn side_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, ops: &mut Vec<TreeOp>) {
        // kit::seg_fill keeps the labels' own widths when one does not fit an equal share; the
        // search boxes below take the switch's real width so the two line up.
        self.nav_w = ui.scope(|ui| kit::seg_fill(ui, p, &mut self.nav, &[(0u8, tr("Collection")), (1, tr("Môi trường")), (2, tr("Lịch sử"))])).response.rect.width();
        ui.add_space(8.0);
        match self.nav {
            1 => self.envs_ui(ui, p),
            2 => self.history_ui(ui, p),
            _ => self.sidebar(ui, p, ctx, ops),
        }
    }

    /// The status line (saved, errors…) above the request, with a button to dismiss it.
    fn status_row(&mut self, ui: &mut egui::Ui, p: &Palette, list_shown: bool) {
        // The list beside it says why the workspace is not there, with Retry.
        if list_shown && self.load_err.is_some() && self.state.is_none() && self.status.as_ref().map(|s| &s.0) == self.load_msg.as_ref() {
            return;
        }
        if let Some((m, e)) = self.status.clone() {
            egui::Frame::new().inner_margin(egui::Margin::symmetric(10, 4)).show(ui, |ui| {
                // The buttons first, at the right; a long message (a whole network error) is cut
                // before them.
                ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 30.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if kit::icon_btn(ui, p, "x", tr("Ẩn thông báo")).clicked() {
                        self.status = None;
                    }
                    let load = self.load_err.is_some() && self.state.is_none() && self.load.is_none();
                    let save = self.save_retry && self.save.is_none() && self.save_msg.as_deref() == Some(m.as_str());
                    if (load || save) && kit::btn(ui, p, "refresh", tr("Thử lại")).clicked() {
                        let ctx = ui.ctx().clone();
                        if load {
                            self.retry_load(&ctx);
                        } else {
                            self.retry_save(&ctx);
                        }
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        if e {
                            crate::icons::show(ui, "alert", 14.0, kit::bad_text(p));
                        }
                        ui.add(egui::Label::new(RichText::new(&m).size(12.0).color(if e { kit::bad_text(p) } else { p.fg2 })).truncate()).on_hover_text(&m);
                    });
                });
            });
        }
    }

    /// Keeps `active` on a tab shown in the tab bar (not one in its own window).
    fn fix_active(&mut self) {
        let shown: Vec<bool> = self.tabs.iter().map(|t| !t.popped).collect();
        self.active = nearest_shown(&shown, self.active);
    }

    /// One request tab: the request editor and its response (or the live session), with the
    /// tab's keys (Ctrl+S, Ctrl+L) and what its buttons asked for. Drawn in the main window for
    /// the active tab, and in the tab's own window while it is popped out.
    fn tab_view(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, i: usize) {
        let (vars, auth, crumbs) = match &self.state {
            Some(s) => {
                let id = self.tabs[i].id.clone();
                let mut crumbs = vec![];
                if let (Some(id), Some(cols)) = (id.as_deref(), s["collections"].as_array()) {
                    let mut path = vec![];
                    if path_to(cols, id, &mut path) {
                        crumbs = path.iter().map(|n| n["name"].as_str().unwrap_or("").to_string()).collect();
                    }
                }
                (variables(s, id.as_deref()), effective_auth(s, id.as_deref(), &self.tabs[i].req["auth"]), crumbs)
            }
            None => (HashMap::new(), json!({ "type": "none" }), vec![]),
        };
        let spec = build(&self.tabs[i].req, &vars, &auth);
        let mut out = Out::default();
        let hist = &self.history;
        egui::Frame::new().inner_margin(egui::Margin { left: 14, right: 14, top: 10, bottom: 6 }).show(ui, |ui| {
            if self.tabs[i].req["type"] == "ws" {
                live_ui(ui, p, &mut self.tabs[i], &vars, &crumbs, &mut out);
            } else {
                request_ui(ui, p, &mut self.tabs[i], &vars, &spec, &crumbs, hist, &mut out);
            }
        });
        if ui.input(|x| x.modifiers.command && x.key_pressed(egui::Key::S)) {
            out.save = true;
        }
        let uid = self.tabs[i].uid;
        if self.modal.is_none() && ui.input(|x| x.modifiers.command && !x.modifiers.alt && !x.modifiers.shift && x.key_pressed(egui::Key::L)) && self.tabs[i].req["type"] != "ws" {
            ctx.memory_mut(|m| m.request_focus(url_box_id(uid)));
        }
        // Esc stops a request on its way, unless a dialog or menu is what Esc closes.
        if self.tabs[i].sending.is_some() && self.modal.is_none() && self.tabs[i].curl_paste.is_none() && !egui::Popup::is_any_open(ctx) && ui.input(|x| x.key_pressed(egui::Key::Escape)) {
            self.tabs[i].cancel_send();
        }
        if out.copy_filled {
            ctx.copy_text(gen_code(&spec, "cURL"));
            if uses_secret_vars(&self.tabs[i].req, &auth, &vars) {
                kit::toast(ctx, kit::Kind::Info, crate::i18n::t("Đã sao chép cURL với giá trị biến; lệnh có chứa giá trị của biến bí mật"));
            } else {
                kit::toast(ctx, kit::Kind::Ok, crate::i18n::t("Đã sao chép cURL với giá trị biến của môi trường đang dùng"));
            }
        }
        if out.send {
            self.send(ctx, i);
        }
        if out.code && self.modal.is_none() {
            self.modal = Some(Modal::Code { lang: 0 });
            self.modal_tab = Some(uid);
        }
        if let Some(lang) = out.copy_as {
            ctx.copy_text(copy_as(&self.tabs[i].req, &auth, lang));
            let label = COPY_AS.iter().find(|(_, l)| *l == lang).map_or(lang, |(n, _)| *n);
            kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã sao chép request dạng {label}")));
        }
        if out.save && self.modal.is_none() {
            // A save already on its way queues this one (see save_state).
            self.save_tab(ctx, i);
        }
        if out.popout {
            self.pop_out_tab(uid);
        }
    }

    /// Moves a tab into its own window; the tab bar moves on to a neighbour.
    fn pop_out_tab(&mut self, uid: u64) {
        if let Some(t) = self.tabs.iter_mut().find(|t| t.uid == uid) {
            t.popped = true;
            self.fix_active();
        }
    }

    /// Puts a popped-out tab back in the tab bar, with its edits and response, and selects it.
    fn pop_in_tab(&mut self, uid: u64) {
        if let Some(i) = self.tabs.iter().position(|t| t.uid == uid) {
            self.tabs[i].popped = false;
            self.active = i;
            self.show_tabs();
        }
    }

    /// Separate windows for the request tabs the user popped out (see kit::popup_window): each
    /// draws the same tab state as the main window would, with its own Send, keys and dialogs.
    /// Called by main.rs every frame, also while this tool is hidden or itself popped out.
    pub fn popups(&mut self, ctx: &egui::Context, p: &crate::theme::Palette) {
        let uids: Vec<u64> = self.tabs.iter().filter(|t| t.popped).map(|t| t.uid).collect();
        if uids.is_empty() {
            self.focus_popup = None;
            // Another tool is on screen: a run, a request or a save on its way still goes on.
            if self.work_pending() {
                self.poll(ctx);
            }
            return;
        }
        let rp = crate::theme::relay(p);
        let p = &rp;
        // The main page may be hidden: answers, tokens and saves still have to land.
        self.poll(ctx);
        if self.tabs.iter().any(|t| t.popped && (t.sending.is_some() || t.token_req.is_some())) || self.save.is_some() {
            // Popup windows are drawn within the main window's frame: waking it wakes them.
            ctx.request_repaint_after_for(std::time::Duration::from_millis(250), egui::ViewportId::ROOT);
        }
        // Live streams ask for frames while a window shows them (see apix::Live).
        crate::apix::mark_page_drawn(ctx.cumulative_frame_nr_for(egui::ViewportId::ROOT));
        for t in self.tabs.iter_mut().filter(|t| t.popped) {
            if let Some(l) = t.live.as_mut() {
                l.poll();
            }
        }
        if let Some(uid) = self.focus_popup.take() {
            ctx.send_viewport_cmd_to(popup_viewport(uid), egui::ViewportCommand::Focus);
        }
        for uid in uids {
            let Some(t) = self.tabs.iter().find(|t| t.uid == uid) else { continue };
            let title = popup_title(&t.req);
            let ev = kit::popup_window(ctx, p, popup_key(uid), "push", &title, |ui| {
                *ui.visuals_mut() = crate::theme::visuals(p);
                // The tab may have closed (Ctrl+W, deleted from the tree) earlier this frame.
                let Some(i) = self.tabs.iter().position(|t| t.uid == uid) else { return };
                let pctx = ui.ctx().clone();
                // A dialog open for another window: this one waits, so nothing here replaces it.
                if self.modal.is_some() && self.modal_tab != Some(uid) && modal_elsewhere(&pctx, p) {
                    let there = self.modal_tab.filter(|u| self.tabs.iter().any(|t| t.uid == *u && t.popped)).map_or(egui::ViewportId::ROOT, popup_viewport);
                    pctx.send_viewport_cmd_to(there, egui::ViewportCommand::Focus);
                }
                self.status_row(ui, p, false);
                self.tab_view(ui, p, &pctx, i);
                // Each window reads only its own keys, so Ctrl+W here closes this tab only.
                if self.modal.is_none() && ui.input(|x| x.modifiers.command && !x.modifiers.alt && !x.modifiers.shift && x.key_pressed(egui::Key::W)) {
                    self.request_close(vec![uid]);
                }
                if self.modal.is_some() && self.modal_tab == Some(uid) {
                    self.modal_ui(&pctx, p);
                }
            });
            if ev != kit::PopupEvent::Open {
                self.pop_in_tab(uid);
            }
        }
    }

    /// Postman's environment picker (top right) with a quick look at the variables.
    fn env_picker(&mut self, ui: &mut egui::Ui, p: &Palette, width: f32) {
        let Some(state) = self.state.as_mut() else { return };
        let eye = kit::icon_btn(ui, p, "eye", tr("Xem nhanh môi trường"));
        let envs: Vec<(String, String)> = state["environments"].as_array().map(|a| a.iter().map(|e| (e["id"].as_str().unwrap_or("").to_string(), e["name"].as_str().unwrap_or("").to_string())).collect()).unwrap_or_default();
        let cur = state["activeEnv"].as_str().map(str::to_string);
        let label = envs.iter().find(|(id, _)| Some(id) == cur.as_ref()).map(|(_, n)| n.clone()).unwrap_or_else(|| tr("Không dùng môi trường").into());
        let mut picked: Option<Value> = None;
        egui::ComboBox::from_id_salt("api-env").selected_text(RichText::new(label).size(12.5)).width(width).truncate().show_ui(ui, |ui| {
            if ui.selectable_label(cur.is_none(), tr("Không dùng môi trường")).clicked() {
                picked = Some(Value::Null);
            }
            for (id, name) in &envs {
                if ui.selectable_label(cur.as_deref() == Some(id), name).clicked() {
                    picked = Some(json!(id));
                }
            }
        });
        let mut edit = None;
        egui::Popup::from_toggle_button_response(&eye).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            ui.set_width(440.0);
            let env = state["environments"].as_array().and_then(|a| a.iter().find(|e| e["id"] == state["activeEnv"]));
            egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| for (title, rows, id) in [(env.map_or(tr("Không dùng môi trường").to_string(), |e| e["name"].as_str().unwrap_or("").to_string()), env.map(|e| e["values"].clone()).unwrap_or(json!([])), env.and_then(|e| e["id"].as_str()).map(str::to_string)), ("Globals".to_string(), state["globals"].clone(), Some(String::new()))] {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(title.clone()).family(crate::theme::semibold()));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if id.is_some() && ui.link(tr("Sửa")).clicked() {
                            edit = id.clone();
                        }
                    });
                });
                let rows = rows.as_array().cloned().unwrap_or_default();
                if rows.is_empty() {
                    ui.label(RichText::new(tr("Chưa có biến nào")).size(12.0).color(p.fg3));
                }
                egui::Grid::new(("eye", title.clone())).num_columns(2).striped(true).spacing([14.0, 4.0]).show(ui, |ui| {
                    for r in rows.iter().filter(|r| r["key"].as_str().is_some_and(|k| !k.is_empty())) {
                        ui.label(RichText::new(r["key"].as_str().unwrap_or("")).monospace().color(if r["enabled"].as_bool() == Some(false) { p.fg3 } else { p.fg }));
                        // Secrets stay hidden, as in the editor: this opens over a shared screen.
                        let v = value_text(&r["value"]);
                        let v = if r["value"].is_null() { String::new() } else if secret_row(r) { crate::apix::mask_secret(&v) } else { v };
                        ui.add(egui::Label::new(RichText::new(short(&v, 60)).monospace().color(p.fg2)).truncate()).on_hover_text(short(&v, 400));
                        ui.end_row();
                    }
                });
                ui.add_space(8.0);
            });
        });
        if let Some(id) = edit {
            self.edit_env(id);
        }
        if let Some(v) = picked {
            let ctx = ui.ctx().clone();
            self.set_active_env(&ctx, v);
        }
    }

    /// Picks the environment in use (Null: none). Relay keeps the choice, so it is saved right
    /// away (before, it was lost on restart); with environment edits not saved yet, it goes with
    /// that save instead of saving those edits behind the user's back.
    fn set_active_env(&mut self, ctx: &egui::Context, v: Value) {
        let Some(s) = self.state.as_mut() else { return };
        if s["activeEnv"] == v {
            return;
        }
        s["activeEnv"] = v;
        if !self.state_dirty {
            self.save_state(ctx);
        }
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, ops: &mut Vec<TreeOp>) {
        let n_req = self.state.as_ref().map_or(0, |s| s["collections"].as_array().map_or(0, |c| c.iter().map(count_requests).sum()));
        let n_col = self.state.as_ref().map_or(0, |s| s["collections"].as_array().map_or(0, Vec::len));
        let mut new_col = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("Collection")).family(crate::theme::bold()).size(14.0));
            // Not loaded: no count, "0" reads as an empty workspace.
            if self.state.is_some() {
                crate::kit::badge(ui, p, &n_col.to_string()).on_hover_text(tf(format!("{n_col} collection · {n_req} request")));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let b = kit::icon_btn(ui, p, "plus", tr("Tạo mới…"));
                egui::Popup::menu(&b).show(|ui| {
                    if ui.button(tr("Request mới")).clicked() {
                        self.new_request();
                        ui.close();
                    }
                    if ui.button(tr("WebSocket / SSE mới")).clicked() {
                        self.new_live();
                        ui.close();
                    }
                    if ui.add_enabled(self.state.is_some(), egui::Button::new(tr("Collection mới"))).on_disabled_hover_text(tr("Workspace Relay chưa tải xong")).clicked() {
                        new_col = true;
                        ui.close();
                    }
                    ui.separator();
                    if ui.button(tr("Nhập…")).clicked() {
                        self.modal = Some(Modal::Import { text: String::new() });
                        ui.close();
                    }
                });
            });
        });
        let search = ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text(tr("Tìm kiếm")).desired_width(self.nav_w).min_size(egui::vec2(0.0, 30.0)).align(egui::Align2::LEFT_CENTER));
        let search = search.on_hover_text(tr("Tìm theo tên, URL hoặc phương thức (GET, POST…). Esc để xoá"));
        if search.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.filter.clear();
        }
        ui.add_space(6.0);
        let mut retry = false;
        let mut clear_filter = false;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            if self.load.is_some() {
                kit::loading(ui, p, tr("Đang tải workspace Relay…"));
            } else if self.state.is_none() {
                load_error_ui(ui, p, self.load_err.as_deref());
                if kit::btn(ui, p, "refresh", tr("Thử lại")).clicked() {
                    retry = true;
                }
            }
            let f = self.filter.to_lowercase();
            let open_id = self.node_open.clone().or_else(|| self.tabs.get(self.active).and_then(|t| t.id.clone()));
            if let Some(cols) = self.state.as_ref().and_then(|s| s["collections"].as_array()) {
                for (i, c) in cols.iter().enumerate() {
                    tree(ui, p, c, &f, ops, 0, (i, cols.len()), open_id.as_deref());
                }
                if cols.is_empty() {
                    kit::empty_state(ui, p, "commits", RichText::new(tr("Chưa có collection nào")).family(crate::theme::semibold()), tr("Một collection gom các request của một dự án."), |ui| {
                        if kit::primary_btn(ui, p, "plus", tr("Collection mới")).clicked() {
                            new_col = true;
                        }
                    });
                } else if !f.is_empty() && !cols.iter().any(|c| node_matches(c, &f)) {
                    ui.add_space(8.0);
                    ui.label(RichText::new(tf(format!("Không có request nào khớp \"{}\"", self.filter.trim()))).size(12.5).color(p.fg2));
                    if kit::btn(ui, p, "x", tr("Xoá tìm kiếm")).clicked() {
                        clear_filter = true;
                    }
                }
            }
        });
        if retry {
            self.retry_load(ctx);
        }
        if clear_filter {
            self.filter.clear();
        }
        if new_col {
            self.new_collection(ctx);
        }
    }

    fn tabs_bar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        enum A {
            Close(usize),
            Others(usize),
            All,
            Right(usize),
            Saved,
            Dup(usize),
            PopOut(u64),
            Reopen,
        }
        let mut act = None;
        let mut add = false;
        // The active tab is brought into view when it changes (a new tab opened past the right
        // edge, Ctrl+Tab); not every frame, so the bar can still be scrolled by hand.
        let seen_id = egui::Id::NULL.with("api-tab-in-view");
        let now_on = self.tabs.get(self.active).map_or(0, |t| t.uid);
        let moved = ui.data(|d| d.get_temp::<u64>(seen_id)) != Some(now_on);
        egui::Frame::new().fill(p.bg2).inner_margin(egui::Margin { left: 6, right: 6, top: 5, bottom: 0 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::horizontal().id_salt("api-tabs").scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    // Tabs in their own window are not in the bar until they come back.
                    let closed_n = self.closed.len();
                    let saved_n = self.tabs.iter().filter(|t| !t.popped && !t.dirty).count();
                    let all: Vec<(u64, bool)> = self.tabs.iter().map(|t| (t.uid, t.popped)).collect();
                    for (i, t) in self.tabs.iter().enumerate().filter(|(_, t)| !t.popped) {
                        let right_n = tabs_right_of(&all, i).len();
                        let on = i == self.active;
                        let m = if t.req["type"] == "ws" { live_kind(t.req["url"].as_str().unwrap_or("")) } else { t.req["method"].as_str().unwrap_or("GET") };
                        let full = t.req["name"].as_str().unwrap_or("");
                        let name = full;
                        let name: String = if name.chars().count() > 26 { name.chars().take(25).chain(['…']).collect() } else { name.to_string() };
                        let mf = egui::FontId::new(10.5, crate::theme::bold());
                        let nf = egui::FontId::proportional(12.5);
                        let mw = ui.fonts_mut(|f| f.layout_no_wrap(m.to_string(), mf.clone(), p.fg).size().x);
                        let nw = ui.fonts_mut(|f| f.layout_no_wrap(name.clone(), nf.clone(), p.fg).size().x);
                        let (r, resp) = ui.allocate_exact_size(egui::vec2(mw + nw + 52.0, 32.0), egui::Sense::click());
                        if on && moved {
                            ui.scroll_to_rect(r, None);
                        }
                        let hov = resp.hovered();
                        if on {
                            ui.painter().rect_filled(r, egui::CornerRadius { nw: 7, ne: 7, sw: 0, se: 0 }, p.bg);
                            ui.painter().hline(r.x_range().shrink(1.0), r.top() + 1.0, Stroke::new(2.0, p.accent));
                        } else if hov {
                            ui.painter().rect_filled(r, egui::CornerRadius { nw: 7, ne: 7, sw: 0, se: 0 }, p.bg3);
                        }
                        ui.painter().text(egui::pos2(r.left() + 12.0, r.center().y), egui::Align2::LEFT_CENTER, m, mf, method_color(m, p));
                        ui.painter().text(egui::pos2(r.left() + 18.0 + mw, r.center().y), egui::Align2::LEFT_CENTER, &name, nf, if on { p.fg } else { p.fg2 });
                        let x = egui::Rect::from_center_size(egui::pos2(r.right() - 14.0, r.center().y), egui::vec2(16.0, 16.0));
                        let over_x = ui.input(|i| i.pointer.hover_pos()).is_some_and(|pos| x.contains(pos));
                        if hov || on {
                            if over_x {
                                ui.painter().rect_filled(x, 4.0, p.bg3);
                            }
                            crate::icons::paint(ui, x, "x", 12.0, if over_x { p.fg } else { p.fg3 });
                        } else if t.dirty {
                            ui.painter().circle_filled(x.center(), 3.5, p.accent);
                        }
                        if on && t.dirty && !over_x && !hov {
                            ui.painter().circle_filled(x.center(), 3.5, p.accent);
                        }
                        if resp.clicked() {
                            if over_x {
                                act = Some(A::Close(i));
                            } else {
                                self.active = i;
                            }
                        }
                        if resp.middle_clicked() {
                            act = Some(A::Close(i));
                        }
                        let url = t.req["url"].as_str().unwrap_or("");
                        // The bar cuts long names: the tooltip has the whole one.
                        let tip = if url.is_empty() { full.to_string() } else { format!("{full}\n{url}") };
                        resp.on_hover_text(tip).context_menu(|ui| {
                            if ui.button(tr("Nhân bản tab")).clicked() {
                                act = Some(A::Dup(i));
                                ui.close();
                            }
                            if ui.button(tr("Mở trong cửa sổ riêng")).clicked() {
                                act = Some(A::PopOut(t.uid));
                                ui.close();
                            }
                            if ui.button(tr("Đóng tab")).clicked() {
                                act = Some(A::Close(i));
                                ui.close();
                            }
                            if ui.button(tr("Đóng các tab khác")).clicked() {
                                act = Some(A::Others(i));
                                ui.close();
                            }
                            if ui.add_enabled(right_n > 0, egui::Button::new(crate::i18n::t("Đóng các tab bên phải"))).clicked() {
                                act = Some(A::Right(i));
                                ui.close();
                            }
                            if ui.add_enabled(saved_n > 0, egui::Button::new(crate::i18n::t("Đóng các tab không có thay đổi"))).on_hover_text(crate::i18n::t("Các tab có thay đổi chưa lưu vẫn mở")).clicked() {
                                act = Some(A::Saved);
                                ui.close();
                            }
                            if ui.button(tr("Đóng tất cả tab")).clicked() {
                                act = Some(A::All);
                                ui.close();
                            }
                            ui.separator();
                            if ui.add_enabled(closed_n > 0, egui::Button::new(tr("Mở lại tab vừa đóng")).shortcut_text("Ctrl+Shift+T")).clicked() {
                                act = Some(A::Reopen);
                                ui.close();
                            }
                        });
                    }
                    ui.add_space(4.0);
                    add = kit::icon_btn(ui, p, "plus", tr("Request mới (Ctrl+T)")).clicked();
                });
            });
        });
        if moved {
            ui.data_mut(|d| d.insert_temp(seen_id, now_on));
        }
        if add {
            self.new_request();
        }
        if ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::W)) && !self.tabs.is_empty() && self.modal.is_none() {
            act = Some(A::Close(self.active.min(self.tabs.len() - 1)));
        }
        if self.modal.is_none() && !self.tabs.is_empty() {
            // Ctrl+Tab / Ctrl+PageDown: next tab; with Shift / Ctrl+PageUp: previous. Ctrl+D: duplicate.
            let (next, prev, dup) = ui.input(|i| {
                let c = i.modifiers.command && !i.modifiers.alt;
                let tab = c && i.key_pressed(egui::Key::Tab);
                (c && ((tab && !i.modifiers.shift) || i.key_pressed(egui::Key::PageDown)), c && ((tab && i.modifiers.shift) || i.key_pressed(egui::Key::PageUp)), c && !i.modifiers.shift && i.key_pressed(egui::Key::D))
            });
            if next || prev {
                let shown: Vec<bool> = self.tabs.iter().map(|t| !t.popped).collect();
                self.active = cycle_shown(&shown, self.active, prev);
            }
            if dup {
                act = Some(A::Dup(self.active.min(self.tabs.len() - 1)));
            }
        }
        match act {
            Some(A::Close(i)) => self.request_close(vec![self.tabs[i].uid]),
            Some(A::Others(i)) => {
                let keep = self.tabs[i].uid;
                self.active = i;
                // The tabs in the bar: those in their own window stay open.
                self.request_close(self.tabs.iter().filter(|t| !t.popped).map(|t| t.uid).filter(|u| *u != keep).collect());
            }
            Some(A::All) => self.request_close(self.tabs.iter().filter(|t| !t.popped).map(|t| t.uid).collect()),
            Some(A::Right(i)) => {
                self.active = i;
                let all: Vec<(u64, bool)> = self.tabs.iter().map(|t| (t.uid, t.popped)).collect();
                self.request_close(tabs_right_of(&all, i));
            }
            // Tabs without changes close at once; nothing to ask about.
            Some(A::Saved) => {
                let uids: Vec<u64> = self.tabs.iter().filter(|t| !t.popped && !t.dirty).map(|t| t.uid).collect();
                self.close_tabs(&uids);
            }
            Some(A::PopOut(uid)) => self.pop_out_tab(uid),
            Some(A::Reopen) => self.reopen_closed(),
            Some(A::Dup(i)) => {
                let mut req = self.tabs[i].req.clone();
                // The copy is a request of its own, not linked to the saved one.
                if let Some(o) = req.as_object_mut() {
                    o.remove("id");
                }
                req["name"] = json!(format!("{} Copy", req["name"].as_str().unwrap_or("")));
                self.tabs.push(Tab::new(None, req));
                self.active = self.tabs.len() - 1;
            }
            None => {}
        }
    }

    /// Environments in Relay's rail: pick the active one, edit, add.
    fn envs_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let mut add = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("Môi trường")).family(crate::theme::bold()).size(14.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                add = kit::icon_btn(ui, p, "plus", tr("Môi trường mới")).clicked();
            });
        });
        ui.add_space(6.0);
        if self.state.is_none() {
            // A spinner only while loading: it repaints every frame.
            if self.load.is_some() {
                kit::loading(ui, p, tr("Đang tải workspace Relay…"));
            } else {
                load_error_ui(ui, p, self.load_err.as_deref());
                if kit::btn(ui, p, "refresh", tr("Thử lại")).clicked() {
                    let ctx = ui.ctx().clone();
                    self.retry_load(&ctx);
                }
            }
            return;
        }
        let Some(state) = self.state.as_mut() else { return };
        if add {
            if !state["environments"].is_array() {
                state["environments"] = json!([]);
            }
            let id = new_id();
            state["environments"].as_array_mut().unwrap().push(json!({ "id": id, "name": "New Environment", "values": [] }));
            self.env_edit = Some(id);
            self.node_open = None;
            self.list_open = false;
            self.state_dirty = true;
        }
        let envs: Vec<(String, String, usize)> = state["environments"].as_array().map(|a| a.iter().map(|e| (e["id"].as_str().unwrap_or("").to_string(), e["name"].as_str().unwrap_or("").to_string(), e["values"].as_array().map_or(0, Vec::len))).collect()).unwrap_or_default();
        let cur = state["activeEnv"].as_str().map(str::to_string);
        let mut pick: Option<Value> = None;
        let mut edit: Option<String> = None;
        let mut dup: Option<String> = None;
        let mut del: Option<(String, String)> = None;
        let globals_n = state["globals"].as_array().map_or(0, Vec::len);
        for (id, name, n) in std::iter::once(("\u{1}".to_string(), "Globals".to_string(), globals_n)).chain(envs) {
            let is_globals = id == "\u{1}";
            let on = !is_globals && cur.as_deref() == Some(id.as_str());
            let editing = self.env_edit.as_deref() == Some(if is_globals { "" } else { id.as_str() });
            let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 32.0), egui::Sense::click());
            if editing {
                ui.painter().rect_filled(r, 5.0, p.sel);
            } else if resp.hovered() {
                ui.painter().rect_filled(r, 5.0, p.bg3);
            }
            let icon = if is_globals { "external" } else if on { "check" } else { "remote" };
            crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(r.left() + 14.0, r.center().y), egui::vec2(14.0, 14.0)), icon, 14.0, if on { p.accent } else { p.fg3 });
            let shown = kit::elide(ui, &name, r.width() - 64.0, 13.0);
            ui.painter().text(egui::pos2(r.left() + 30.0, r.center().y), egui::Align2::LEFT_CENTER, &shown, egui::FontId::proportional(13.0), if on { p.accent } else { p.fg });
            ui.painter().text(egui::pos2(r.right() - 8.0, r.center().y), egui::Align2::RIGHT_CENTER, format!("{n}"), egui::FontId::proportional(11.0), p.fg3);
            if resp.clicked() {
                edit = Some(if is_globals { String::new() } else { id.clone() });
            }
            if !is_globals {
                let tip = tr("Bấm để sửa · chuột phải để dùng môi trường này");
                let tip = if shown != name { format!("{name}\n{tip}") } else { tip.to_string() };
                resp.on_hover_text(tip).context_menu(|ui| {
                    if ui.button(if on { tr("Ngừng dùng") } else { tr("Dùng môi trường này") }).clicked() {
                        pick = Some(if on { Value::Null } else { json!(id) });
                        ui.close();
                    }
                    if ui.button(tr("Sửa")).clicked() {
                        edit = Some(id.clone());
                        ui.close();
                    }
                    if ui.button(tr("Nhân bản")).clicked() {
                        dup = Some(id.clone());
                        ui.close();
                    }
                    ui.separator();
                    if ui.button(RichText::new(tr("Xoá")).color(kit::bad_text(p))).clicked() {
                        del = Some((id.clone(), name.clone()));
                        ui.close();
                    }
                });
            }
        }
        if let Some(e) = edit {
            self.edit_env(e);
        }
        if let Some(id) = dup {
            if let Some(new) = self.state.as_mut().and_then(|s| dup_env(&mut s["environments"], &id)) {
                // Opens in the editor, to rename it; saved with Save there.
                self.edit_env(new);
                self.state_dirty = true;
            }
        }
        if let Some((id, name)) = del {
            self.modal = Some(Modal::DeleteEnv { id, name });
        }
        if let Some(v) = pick {
            let ctx = ui.ctx().clone();
            self.set_active_env(&ctx, v);
        }
        ui.add_space(8.0);
        ui.label(RichText::new(tr("Môi trường đang dùng (chọn ở góc trên bên phải) điền các {{biến}}. Tests có thể đặt biến từ phản hồi.")).size(11.5).color(p.fg3));
    }

    /// Edits one environment's variables (or the globals) in the main area.
    fn env_editor(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        let id = self.env_edit.clone().unwrap_or_default();
        let mut close = false;
        let mut save = false;
        let mut delete = false;
        let mut activate = false;
        let dirty_before = self.state_dirty;
        let Some(state) = self.state.as_mut() else { return };
        let active = state["activeEnv"].as_str() == Some(id.as_str());
        let target: &mut Value = if id.is_empty() {
            &mut state["globals"]
        } else {
            match state["environments"].as_array_mut().and_then(|a| a.iter_mut().find(|e| e["id"] == id.as_str())) {
                Some(e) => e,
                None => {
                    self.env_edit = None;
                    return;
                }
            }
        };
        let mut changed = false;
        // A split pane: the buttons keep their icons, the words go to the tooltips.
        let compact = ui.available_width() < 560.0;
        egui::Frame::new().inner_margin(egui::Margin::symmetric(if compact { 12 } else { 20 }, 14)).show(ui, |ui| {
            row30(ui, |ui| {
                crate::icons::show(ui, if id.is_empty() { "external" } else { "remote" }, 18.0, p.accent);
                if id.is_empty() {
                    ui.label(RichText::new("Globals").family(crate::theme::bold()).size(18.0));
                } else {
                    let mut name = target["name"].as_str().unwrap_or("").to_string();
                    let te_w = {
                        // As wide as the name, up to the buttons: a long one was cut at 320 px with
                        // free space beside it.
                        let tw = ui.fonts_mut(|f| f.layout_no_wrap(name.clone(), egui::FontId::new(18.0, crate::theme::bold()), p.fg).size().x);
                        let taken = if compact { if active { 255.0 } else { 215.0 } } else if active { 340.0 } else { 420.0 };
                        (tw + 12.0).clamp(80.0, (ui.available_width() - taken).max(80.0))
                    };
                    let te = egui::TextEdit::singleline(&mut name).font(egui::FontId::new(18.0, crate::theme::bold())).frame(egui::Frame::NONE).align(egui::Align2::LEFT_CENTER).desired_width(te_w);
                    if cut_tip(ui.add(te), &name, egui::FontId::new(18.0, crate::theme::bold())).changed() {
                        target["name"] = json!(name);
                        changed = true;
                    }
                    if active {
                        kit::badge(ui, p, tr("đang dùng"));
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = kit::btn(ui, p, "x", if compact { "" } else { tr("Đóng") }).on_hover_text(tr("Đóng")).clicked();
                    save = kit::primary_btn(ui, p, "save", if dirty_before { tr("Lưu ●") } else { tr("Lưu") }).on_hover_text(if dirty_before { tr("Có thay đổi chưa lưu (Ctrl+S)") } else { "Ctrl+S" }).clicked();
                    if !id.is_empty() {
                        if !active {
                            activate = kit::btn(ui, p, "check", if compact { "" } else { tr("Dùng môi trường này") }).on_hover_text(tr("Dùng môi trường này")).clicked();
                        }
                        delete = kit::btn(ui, p, "trash", "").on_hover_text(tr("Xoá môi trường")).clicked();
                    }
                });
            });
            ui.add_space(4.0);
            ui.label(RichText::new(if id.is_empty() { tr("Các biến dùng được trong mọi request, dù đang dùng môi trường nào.") } else { tr("Các biến dùng dạng {{tên}} trong URL, header, body và auth khi môi trường này đang được dùng.") }).size(12.0).color(p.fg3));
            ui.add_space(10.0);
            let rows = if id.is_empty() { target } else { &mut target["values"] };
            let hidden = self.env_mask;
            env_toolbar(ui, p, rows, &mut self.env_mask);
            // Bulk text shows every value as it is: it closes when hiding is turned on, not when
            // a name typed in it ("token:") happens to look secret.
            if self.env_mask && !hidden {
                self.env_bulk = None;
            }
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                // The table's id carries the environment: another one opens as a table.
                if kv_table_ex(ui, p, rows, &format!("env-vars:{id}"), false, &mut self.env_bulk, (tr("Biến"), tr("Giá trị")), None, self.env_mask) {
                    changed = true;
                }
            });
        });
        if changed {
            self.state_dirty = true;
        }
        if save || ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::S)) {
            self.save_state(ctx);
        }
        if activate {
            self.set_active_env(ctx, json!(id));
        }
        if delete {
            let name = self.state.as_ref().and_then(|s| s["environments"].as_array()?.iter().find(|e| e["id"] == id.as_str())?["name"].as_str().map(str::to_string)).unwrap_or_default();
            self.modal = Some(Modal::DeleteEnv { id: id.clone(), name });
        }
        if close {
            self.env_edit = None;
            self.env_bulk = None;
        }
    }

    /// Edits the auth (and, of a collection, the variables) that the requests inside share.
    fn node_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        let id = self.node_open.clone().unwrap_or_default();
        let cols = self.state.as_ref().and_then(|s| s["collections"].as_array()).map(Vec::as_slice).unwrap_or(&[]);
        let (Some(node), Some(k)) = (find_node(cols, &id), self.node_edits.iter().position(|e| e.id == id)) else {
            // Deleted meanwhile.
            self.node_edits.retain(|e| e.id != id);
            self.node_open = None;
            return;
        };
        let name = node["name"].as_str().unwrap_or("").to_string();
        let coll = node["type"] == "collection";
        let dirty = self.node_edits[k].dirty(cols);
        let e = &mut self.node_edits[k];
        let vars = self.state.as_ref().map(|s| if coll { variables_with(s, &e.vars) } else { variables(s, Some(&id)) }).unwrap_or_default();
        let (mut close, mut save) = (false, false);
        let compact = ui.available_width() < 560.0;
        egui::Frame::new().inner_margin(egui::Margin::symmetric(if compact { 12 } else { 20 }, 14)).show(ui, |ui| {
            row30(ui, |ui| {
                crate::icons::show(ui, if coll { "commits" } else { "folder" }, 18.0, p.accent);
                let title = tf(format!("Thiết lập · {name}"));
                let shown = kit::elide(ui, &title, (ui.available_width() - if compact { 150.0 } else { 200.0 }).max(80.0), 19.0);
                let r = ui.label(RichText::new(&shown).family(crate::theme::bold()).size(18.0));
                if shown != title {
                    r.on_hover_text(&title);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = kit::btn(ui, p, "x", if compact { "" } else { tr("Đóng") }).on_hover_text(tr("Đóng")).clicked();
                    save = kit::primary_btn(ui, p, "save", if dirty { tr("Lưu ●") } else { tr("Lưu") }).on_hover_text(if dirty { tr("Có thay đổi chưa lưu (Ctrl+S)") } else { "Ctrl+S" }).clicked();
                });
            });
            ui.add_space(4.0);
            ui.label(RichText::new(tr("Các request bên trong chọn \"Kế thừa auth từ thư mục cha\" dùng auth này.")).size(12.0).color(p.fg3));
            ui.add_space(12.0);
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                // Another collection starts with its own fields, not the cursor of this one.
                ui.push_id(("node", &id), |ui| {
                    auth_ui(ui, p, &mut e.auth, &vars, &mut e.token, if coll { "collection" } else { "folder" });
                    if !coll {
                        return;
                    }
                    ui.add_space(18.0);
                    section_label(ui, p, tr("BIẾN CỦA COLLECTION"));
                    ui.label(RichText::new(tr("Dùng dạng {{tên}} trong mọi request của collection này. Biến cùng tên của môi trường đang dùng được ưu tiên.")).size(12.0).color(p.fg3));
                    let hidden = e.mask;
                    env_toolbar(ui, p, &e.vars, &mut e.mask);
                    // As in the environment editor: bulk text shows every value.
                    if e.mask && !hidden {
                        e.bulk = None;
                    }
                    kv_table_ex(ui, p, &mut e.vars, "node-vars", false, &mut e.bulk, (tr("Biến"), tr("Giá trị")), None, e.mask);
                });
            });
        });
        if self.modal.is_none() && (save || ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::S))) {
            self.save_node(ctx, &id);
        }
        if close {
            if self.node_edits.iter().any(|e| e.id == id && e.dirty(self.cols())) {
                self.modal = Some(Modal::CloseNode { id, name });
            } else {
                close_node_edit(&mut self.node_edits, &id, self.tree_flight.iter().chain(&self.tree_queued));
                self.node_open = None;
            }
        }
    }

    /// Requests sent in this session, newest first.
    fn history_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("Lịch sử")).family(crate::theme::bold()).size(14.0));
            crate::kit::badge(ui, p, &self.history.len().to_string());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !self.history.is_empty() && kit::icon_btn(ui, p, "trash", tr("Xoá lịch sử")).clicked() {
                    self.modal = Some(Modal::ClearHistory);
                }
            });
        });
        ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text(tr("Tìm URL, tên, phương thức hoặc mã trạng thái")).desired_width(self.nav_w).min_size(egui::vec2(0.0, 30.0)).align(egui::Align2::LEFT_CENTER));
        ui.add_space(6.0);
        if self.history.is_empty() {
            kit::empty_state(ui, p, "history", RichText::new(tr("Chưa gửi request nào")).family(crate::theme::semibold()), tr("Các request bạn gửi sẽ hiện ở đây, nhóm theo ngày."), |_| {});
            return;
        }
        {
            use crate::i18n::t;
            ui.scope(|ui| {
                ui.set_max_width(self.nav_w);
                kit::seg_fill(ui, p, &mut self.hist_status, &[(0u8, t("Tất cả")), (1, "2xx"), (2, "4xx"), (3, "5xx"), (4, t("Lỗi"))]);
            });
        }
        ui.add_space(6.0);
        let mut reopen = None;
        let mut resend = None;
        let mut remove = None;
        let mut mark: Option<Option<i64>> = None;
        let mut compare: Option<(i64, i64)> = None;
        let marked = self.hist_mark.filter(|m| self.history.iter().any(|h| h.at == *m && h.resp.is_some()));
        if let Some(m) = marked {
            use crate::i18n::t;
            egui::Frame::new().fill(p.accent.gamma_multiply(0.12)).corner_radius(6).inner_margin(egui::Margin::symmetric(8, 4)).show(ui, |ui| {
                ui.set_width(self.nav_w.min(ui.available_width()));
                ui.horizontal(|ui| {
                    crate::icons::show(ui, "compare", 13.0, p.accent);
                    ui.label(RichText::new(crate::i18n::tf(format!("Đã đánh dấu {} để so sánh", crate::apix::time_label(m)))).size(11.5).color(p.fg));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if kit::icon_btn(ui, p, "x", t("Bỏ đánh dấu")).clicked() {
                            mark = Some(None);
                        }
                    });
                });
                ui.label(RichText::new(t("Chuột phải một mục khác → So sánh với mục đã đánh dấu")).size(11.0).color(p.fg3));
            });
            ui.add_space(4.0);
        }
        let f = self.filter.to_lowercase();
        let now = crate::apix::now_ms();
        let class = self.hist_status;
        self.hist_days.update(&self.history, now);
        let days = &self.hist_days;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let rows: Vec<usize> = self.history.iter().enumerate().rev().filter(|(_, h)| {
                let url = h.req["url"].as_str().unwrap_or("");
                (f.is_empty() || url.to_lowercase().contains(&f) || h.req["name"].as_str().unwrap_or("").to_lowercase().contains(&f) || h.req["method"].as_str().unwrap_or("").eq_ignore_ascii_case(&f) || h.status.starts_with(&f)) && hist_status_match(&h.status, class)
            }).map(|(k, _)| k).collect();
            let shown = rows.len();
            let mut day = "";
            for (pos, &k) in rows.iter().enumerate() {
                let h = &self.history[k];
                let url = h.req["url"].as_str().unwrap_or("");
                let d = days.labels.get(k).map_or("", String::as_str);
                if d != day {
                    ui.add_space(if day.is_empty() { 0.0 } else { 6.0 });
                    // Entries of this day that the filter shows (not the whole day).
                    let n = day_run(&days.labels, &rows[pos..]);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(d).size(11.5).family(crate::theme::semibold()).color(p.fg2));
                        ui.label(RichText::new(n.to_string()).size(10.5).color(p.fg3));
                    });
                    day = d;
                }
                let live = h.req["type"] == "ws";
                let m = if live { live_kind(url) } else { h.req["method"].as_str().unwrap_or("GET") };
                let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 40.0), egui::Sense::click());
                if marked == Some(h.at) {
                    ui.painter().rect_stroke(r, 5.0, Stroke::new(1.0, p.accent), egui::StrokeKind::Inside);
                }
                if resp.hovered() {
                    ui.painter().rect_filled(r, 5.0, p.bg3);
                }
                ui.painter().text(egui::pos2(r.left() + 6.0, r.top() + 12.0), egui::Align2::LEFT_CENTER, m, egui::FontId::new(9.5, crate::theme::bold()), method_color(m, p));
                ui.painter().text(egui::pos2(r.left() + 46.0, r.top() + 12.0), egui::Align2::LEFT_CENTER, crate::apix::time_label(h.at), egui::FontId::proportional(10.5), p.fg3);
                let sc = h.status.parse::<u64>().map_or(kit::bad_text(p), |s| status_color(s, p));
                let st = if h.status == "Error" { tr("Lỗi") } else { h.status.as_str() };
                ui.painter().text(egui::pos2(r.right() - 6.0, r.top() + 12.0), egui::Align2::RIGHT_CENTER, format!("{st} · {} ms", h.ms), egui::FontId::proportional(11.0), sc);
                // Cut to the row width (a fixed 40 chars ran past a narrow list or wasted a wide one).
                let shown_url = if ui.is_rect_visible(r) { kit::elide(ui, url, r.width() - 12.0, 12.0) } else { String::new() };
                let cut = shown_url != url;
                ui.painter().text(egui::pos2(r.left() + 6.0, r.top() + 29.0), egui::Align2::LEFT_CENTER, shown_url, egui::FontId::proportional(12.0), p.fg2);
                let resp = if cut && !url.is_empty() { resp.on_hover_text(format!("{url}\n{}", tr("Mở trong tab mới cùng phản hồi của nó"))) } else { resp.on_hover_text(tr("Mở trong tab mới cùng phản hồi của nó")) };
                if resp.clicked() {
                    reopen = Some(k);
                }
                resp.context_menu(|ui| {
                    if ui.button(tr("Mở")).clicked() {
                        reopen = Some(k);
                        ui.close();
                    }
                    if !live && ui.button(crate::i18n::t("Gửi lại")).clicked() {
                        resend = Some(k);
                        ui.close();
                    }
                    if ui.button(tr("Sao chép URL")).clicked() {
                        ui.ctx().copy_text(h.req["url"].as_str().unwrap_or("").to_string());
                        ui.close();
                    }
                    if !live && h.resp.is_some() {
                        ui.separator();
                        match marked {
                            Some(m) if m != h.at => {
                                if ui.button(crate::i18n::t("So sánh với mục đã đánh dấu")).clicked() {
                                    compare = Some((m, h.at));
                                    ui.close();
                                }
                            }
                            Some(_) => {
                                if ui.button(crate::i18n::t("Bỏ đánh dấu")).clicked() {
                                    mark = Some(None);
                                    ui.close();
                                }
                            }
                            None => {}
                        }
                        if marked != Some(h.at) && ui.button(crate::i18n::t("Đánh dấu để so sánh")).clicked() {
                            mark = Some(Some(h.at));
                            ui.close();
                        }
                    }
                    if ui.button(RichText::new(tr("Xoá khỏi lịch sử")).color(kit::bad_text(p))).clicked() {
                        remove = Some(k);
                        ui.close();
                    }
                });
            }
            if shown == 0 {
                ui.label(RichText::new(crate::i18n::t("Không có request nào khớp bộ lọc")).color(p.fg3));
            }
        });
        if let Some(m) = mark {
            self.hist_mark = m;
        }
        if let Some((a, b)) = compare {
            self.compare_history(a, b);
        }
        if let Some(k) = remove {
            self.history.remove(k);
            if !self.no_save {
                crate::apix::save_history(&self.history);
            }
        }
        if let Some(k) = reopen {
            self.reopen_history(k);
        }
        if let Some(k) = resend {
            // The same request in a new tab, sent again with the current variables.
            self.reopen_history(k);
            if let Some(t) = self.tabs.last_mut() {
                t.response = None;
            }
            let n = self.tabs.len().saturating_sub(1);
            if !self.tabs.is_empty() && self.state.is_some() {
                let ctx = ui.ctx().clone();
                self.send(&ctx, n);
            }
        }
    }

    /// Two history entries side by side: the newer one opens in a tab, its Diff set against the
    /// older one's response.
    fn compare_history(&mut self, a: i64, b: i64) {
        let Some((newer, older)) = compare_pair(&self.history, a, b) else {
            return;
        };
        let old = self.history[older].resp.clone();
        self.reopen_history(newer);
        if let Some(t) = self.tabs.last_mut() {
            t.prev = old;
            t.diff_with = 0;
            t.diff_cache = None;
            t.res_tab = ResTab::Diff;
        }
        self.hist_mark = None;
    }

    /// A sent request in a new tab (not linked to the saved one), with the response it got.
    fn reopen_history(&mut self, k: usize) {
        let Some(h) = self.history.get(k) else { return };
        let (req, resp) = (h.req.clone(), h.resp.clone());
        // An entry from an earlier run came back with its secrets masked: those the saved request
        // still has are filled in again.
        let saved = req["id"].as_str().and_then(|id| self.state.as_ref().and_then(|s| s["collections"].as_array()).and_then(|c| find_node(c, id))).cloned();
        self.new_request();
        let mut refilled = false;
        if let Some(t) = self.tabs.last_mut() {
            t.req = req;
            if let Some(s) = saved {
                let hidden = t.req.clone();
                refill_masked(&mut t.req, &s);
                refilled = t.req != hidden;
            }
            if let Some(obj) = t.req.as_object_mut() {
                obj.remove("id");
            }
            t.response = resp;
        }
        if refilled {
            // The one sent then may have been another.
            self.status = Some((tr("Lịch sử không giữ giá trị bí mật: đã dùng giá trị trong request đã lưu, có thể khác lúc gửi.").into(), false));
        }
    }

    fn console_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("Console")).family(crate::theme::semibold()));
            if ui.available_width() > 460.0 {
                ui.label(RichText::new(tr("các request như đã gửi, sau khi điền biến")).size(11.5).color(p.fg3));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if kit::icon_btn(ui, p, "x", tr("Ẩn console")).clicked() {
                    self.console = false;
                }
                if ui.add_enabled(!self.log.is_empty(), |ui: &mut egui::Ui| kit::icon_btn(ui, p, "trash", tr("Xoá hết"))).clicked() {
                    self.log.clear();
                }
                let (icon, tip) = if self.console_mask { ("eye-off", tr("Đang ẩn giá trị bí mật (Authorization, cookie, khoá trong URL) · bấm để hiện")) } else { ("eye", tr("Đang hiện giá trị bí mật · bấm để ẩn")) };
                if kit::icon_btn_on(ui, p, icon, tip, !self.console_mask).clicked() {
                    self.console_mask = !self.console_mask;
                }
            });
        });
        ui.separator();
        let mask = self.console_mask;
        egui::ScrollArea::vertical().auto_shrink(false).stick_to_bottom(true).show(ui, |ui| {
            if self.log.is_empty() {
                kit::empty_state(ui, p, "push", RichText::new(tr("Chưa gửi gì")).family(crate::theme::semibold()), tr("Mỗi request bạn gửi hiện ở đây, đúng như đã gửi đi."), |_| {});
            }
            for (i, e) in self.log.iter_mut().enumerate() {
                let m = e.spec["method"].as_str().unwrap_or("").to_string();
                let r = ui.horizontal(|ui| {
                    // A click on the words opens the row too, instead of selecting them.
                    ui.style_mut().interaction.selectable_labels = false;
                    crate::icons::show(ui, if e.open { "chevron-down" } else { "chevron-right" }, 12.0, p.fg3);
                    ui.label(RichText::new(&e.at).monospace().size(11.5).color(p.fg3));
                    ui.label(RichText::new(&m).monospace().size(11.5).color(method_color(&m, p)));
                    let url = console_url(e.spec["url"].as_str().unwrap_or(""), mask);
                    // The result first, then the URL in the room left (a long URL took the whole
                    // row and the status was painted over its end).
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_space(6.0);
                        match &e.response {
                            Ok(v) => {
                                let s = v["status"].as_u64().unwrap_or(0);
                                ui.label(RichText::new(format!("{} ms", v["ms"])).size(11.5).color(p.fg3));
                                ui.label(RichText::new(s.to_string()).monospace().size(11.5).color(status_color(s, p)));
                            }
                            Err(_) => {
                                ui.label(RichText::new(tr("Lỗi")).size(11.5).color(kit::bad_text(p)));
                            }
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.add(egui::Label::new(RichText::new(&url).monospace().size(11.5)).truncate()).on_hover_text(&url);
                        });
                    });
                });
                if r.response.interact(egui::Sense::click()).clicked() {
                    e.open = !e.open;
                }
                if e.open {
                    egui::Frame::new().fill(p.bg).corner_radius(6).inner_margin(8).show(ui, |ui| {
                        ui.push_id(i, |ui| {
                            exchange_ui(ui, p, &e.spec, e.response.as_ref().map_err(String::as_str), mask);
                        });
                    });
                }
            }
        });
    }

    fn runner_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let mut close = false;
        let mut rerun = false;
        let mut rerun_failed = false;
        let mut open_req: Option<usize> = None;
        let Some(run) = self.runner.as_mut() else { return };
        let total = run.queue.len();
        let done = run.rows.len();
        let (pass, fail) = run.rows.iter().flat_map(|r| r.tests.iter()).fold((0, 0), |(a, b), t| if t.1 { (a + 1, b) } else { (a, b + 1) });
        let errors = run.rows.iter().filter(|r| r.error).count();
        // A split pane: icons for the lesser buttons, the totals on two rows.
        let compact = ui.available_width() < 560.0;
        egui::Frame::new().inner_margin(egui::Margin::symmetric(if compact { 12 } else { 20 }, 14)).show(ui, |ui| {
            row30(ui, |ui| {
                crate::icons::show(ui, "play", 18.0, p.accent);
                let title = format!("Runner · {}", run.title);
                // Cut before the buttons on the right (a long collection name ran under them).
                let shown = kit::elide(ui, &title, (ui.available_width() - if compact { 210.0 } else { 350.0 }).max(80.0), 19.0);
                let cut = shown != title;
                let tr_ = ui.label(RichText::new(shown).family(crate::theme::bold()).size(18.0));
                if cut {
                    tr_.on_hover_text(&title);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = kit::btn(ui, p, "x", if compact { "" } else { tr("Đóng") }).on_hover_text(tr("Đóng")).clicked();
                    if run.busy() && !run.stop {
                        if kit::btn(ui, p, "", tr("Dừng")).clicked() {
                            run.stop = true;
                        }
                    } else {
                        rerun = kit::primary_btn(ui, p, "play", tr("Chạy lại")).clicked();
                        if run.rows.iter().any(row_failed) {
                            rerun_failed = kit::btn(ui, p, "refresh", if compact { "" } else { crate::i18n::t("Chạy lại request lỗi") }).on_hover_text(crate::i18n::t("Chỉ gửi lại các request bị lỗi HTTP hoặc trượt test ở lần chạy này")).clicked();
                        }
                    }
                });
            });
            ui.add_space(8.0);
            let totals = [
                    ("Request", format!("{done} / {total}"), p.fg),
                    (tr("Đạt"), pass.to_string(), kit::ok_text(p)),
                    (tr("Trượt"), fail.to_string(), if fail > 0 { kit::bad_text(p) } else { p.fg }),
                    (tr("Lỗi HTTP"), errors.to_string(), if errors > 0 { kit::bad_text(p) } else { p.fg }),
                    (tr("Thời gian"), if run.elapsed > 0 { format!("{} ms", run.elapsed) } else { format!("{} ms", run.started.elapsed().as_millis()) }, p.fg),
            ];
            for line in totals.chunks(if compact { 3 } else { 5 }) {
                ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                for (label, value, c) in line.iter().cloned() {
                    egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(egui::Margin::symmetric(14, 8)).show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.label(RichText::new(label.to_uppercase()).size(10.5).color(p.fg3));
                            ui.label(RichText::new(value).size(18.0).family(crate::theme::bold()).color(c));
                        });
                    });
                }
                });
            }
            ui.add_space(6.0);
            {
                use crate::i18n::t;
                let ms: Vec<u64> = run.rows.iter().filter(|r| !r.error).map(|r| r.ms).collect();
                let failed_n = run.rows.iter().filter(|r| row_failed(r)).count();
                // Two rows when the times and the controls do not fit side by side.
                let two_rows = ui.available_width() < 860.0;
                let slow = run.rows.iter().filter(|r| !r.error).max_by_key(|r| r.ms).map(|r| r.name.clone());
                let stats = |ui: &mut egui::Ui| {
                    if let Some(st) = crate::apix::time_stats(&ms) {
                        for (k, v) in [("min", st.min), ("avg", st.avg), ("p95", st.p95), ("max", st.max)] {
                            ui.label(RichText::new(k).size(11.5).color(p.fg3));
                            ui.label(RichText::new(format!("{v} ms")).size(12.5).family(crate::theme::semibold()));
                            ui.add_space(6.0);
                        }
                        if let Some(slow) = &slow {
                            ui.label(RichText::new(t("chậm nhất")).size(11.5).color(p.fg3));
                            ui.add(egui::Label::new(RichText::new(short(slow, if two_rows { 40 } else { 18 })).size(12.5).family(crate::theme::semibold())).truncate()).on_hover_text(slow);
                        }
                    }
                };
                if two_rows && !ms.is_empty() {
                    ui.horizontal(|ui| stats(ui));
                }
                row30(ui, |ui| {
                    if !two_rows {
                        stats(ui);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let busy = run.busy();
                        if ui.add_enabled(!busy && !run.rows.is_empty(), |ui: &mut egui::Ui| kit::btn(ui, p, "copy", if compact { "" } else { t("Sao chép báo cáo") })).on_hover_text(t("Bảng Markdown: từng request, trạng thái, thời gian và test")).clicked() {
                            ui.ctx().copy_text(run_report(&run.title, &run.rows, run.elapsed));
                            kit::toast(ui.ctx(), kit::Kind::Ok, t("Đã sao chép báo cáo chạy"));
                        }
                        let label = crate::i18n::tf(format!("Chỉ lỗi ({failed_n})"));
                        kit::seg(ui, p, &mut self.run_failed_only, &[(false, t("Tất cả")), (true, label.as_str())]);
                        ui.add_space(8.0);
                        // Applies from the next request on, also during a run.
                        let tip = t("Nghỉ giữa hai request, cho API giới hạn số request mỗi giây");
                        ui.add(egui::DragValue::new(&mut run.delay).range(0..=60_000).speed(50).suffix(" ms")).on_hover_text(tip);
                        ui.label(RichText::new(t("Nghỉ")).size(11.5).color(p.fg3)).on_hover_text(tip);
                    });
                });
            }
            let frac = if total == 0 { 1.0 } else { done as f32 / total as f32 };
            ui.add(egui::ProgressBar::new(frac).desired_height(6.0).fill(if fail + errors > 0 { RED } else { GREEN }));
            ui.add_space(8.0);
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                let only_failed = self.run_failed_only;
                if only_failed && !run.rows.is_empty() && !run.rows.iter().any(row_failed) {
                    ui.label(RichText::new(tr("Không có request nào lỗi.")).color(kit::ok_text(p)));
                }
                for (i, r) in run.rows.iter_mut().enumerate() {
                    if only_failed && !row_failed(r) {
                        continue;
                    }
                    egui::Frame::new().fill(p.bg2).corner_radius(6).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let url = console_url(&r.url, self.console_mask);
                        let head = ui.horizontal(|ui| {
                            ui.style_mut().interaction.selectable_labels = false;
                            crate::icons::show(ui, if r.open { "chevron-down" } else { "chevron-right" }, 12.0, p.fg3);
                            ui.label(RichText::new(format!("{}", i + 1)).color(p.fg3));
                            left_label(ui, RichText::new(&r.method).size(11.0).family(crate::theme::bold()).color(method_color(&r.method, p)), 52.0, 18.0);
                            let room = ui.available_width();
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(RichText::new(format!("{} ms", r.ms)).size(12.0).color(p.fg3));
                                let st = if r.status == "Error" { tr("Lỗi") } else { r.status.as_str() };
                                // A network error is a sentence: cut in the row, whole on hover.
                                let shown = kit::elide(ui, st, room * 0.35, 12.0);
                                let sr = ui.label(RichText::new(&shown).size(12.0).color(if r.error { kit::bad_text(p) } else { kit::ok_text(p) }));
                                if shown != st {
                                    sr.on_hover_text(st);
                                }
                                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                    let name = kit::elide(ui, &r.name, ui.available_width() * 0.55, 13.5);
                                    let nr = ui.label(RichText::new(&name).family(crate::theme::semibold()));
                                    if name != r.name {
                                        nr.on_hover_text(&r.name);
                                    }
                                    ui.add(egui::Label::new(RichText::new(&url).size(12.0).color(p.fg3)).truncate()).on_hover_text(&url);
                                });
                            });
                        });
                        let head = head.response.interact(egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                        if head.clicked() {
                            r.open = !r.open;
                        }
                        head.context_menu(|ui| {
                            if ui.button(tr("Mở request")).clicked() {
                                open_req = Some(i);
                                ui.close();
                            }
                        });
                        ui.spacing_mut().interact_size.y = 20.0;
                        ui.spacing_mut().item_spacing.y = 2.0;
                        for t in &r.tests {
                            ui.horizontal(|ui| {
                                ui.add_space(30.0);
                                // One width for both words, so the names after them line up.
                                left_label(ui, RichText::new(if t.1 { "PASS" } else { "FAIL" }).size(10.5).family(crate::theme::bold()).color(if t.1 { kit::ok_text(p) } else { kit::bad_text(p) }), 30.0, 18.0);
                                ui.label(RichText::new(&t.0).size(12.0));
                                if !t.1 {
                                    ui.label(RichText::new(tf(format!("thực tế {}", t.2))).size(12.0).color(p.fg3));
                                }
                            });
                        }
                        if r.open {
                            ui.add_space(4.0);
                            egui::Frame::new().fill(p.bg).corner_radius(6).inner_margin(8).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.push_id(("run-row", i), |ui| {
                                    row30(ui, |ui| {
                                        if kit::btn(ui, p, "external", tr("Mở request")).clicked() {
                                            open_req = Some(i);
                                        }
                                        let mask = self.console_mask;
                                        let (icon, tip) = if mask { ("eye-off", tr("Đang ẩn giá trị bí mật (Authorization, cookie, khoá trong URL) · bấm để hiện")) } else { ("eye", tr("Đang hiện giá trị bí mật · bấm để ẩn")) };
                                        if kit::icon_btn_on(ui, p, icon, tip, !mask).clicked() {
                                            self.console_mask = !mask;
                                        }
                                    });
                                    ui.add_space(6.0);
                                    match &r.detail {
                                        Some(d) => exchange_ui(ui, p, &d.spec, d.response.as_ref().map_err(String::as_str), self.console_mask),
                                        None => {
                                            ui.label(RichText::new(tr("Lượt chạy dài: chi tiết của các dòng cũ không được giữ lại.")).color(p.fg3));
                                        }
                                    }
                                });
                            });
                        }
                    });
                    ui.add_space(4.0);
                }
                if run.pending.is_some() {
                    ui.horizontal(|ui| {
                        kit::spinner(ui, 14.0, p.accent);
                        ui.label(RichText::new(run.queue.get(run.next.saturating_sub(1)).map(|q| q.1["name"].as_str().unwrap_or("").to_string()).unwrap_or_default()).color(p.fg2));
                    });
                } else if let Some(at) = run.wait_until {
                    let left = at.saturating_duration_since(std::time::Instant::now()).as_millis();
                    ui.label(RichText::new(tf(format!("Nghỉ {left} ms trước request kế"))).size(12.0).color(p.fg3));
                }
                if total == 0 {
                    kit::empty_state(ui, p, "folder", RichText::new(tr("Thư mục này chưa có request nào")).family(crate::theme::semibold()), tr("Thêm request vào thư mục rồi chạy lại."), |_| {});
                }
            });
        });
        let picked = open_req.and_then(|i| run.queue.get(i).cloned());
        if rerun_failed {
            run.queue = failed_queue(&run.queue, &run.rows);
            rerun = true;
        }
        if rerun {
            // An answer still on its way (Stop pressed) would land as the new run's first row.
            run.pending = None;
            run.wait_until = None;
            run.rows.clear();
            run.next = 0;
            run.stop = false;
            run.started = std::time::Instant::now();
            run.elapsed = 0;
        }
        if close {
            self.runner = None;
            self.run_view = false;
        }
        if let Some((id, mut req)) = picked {
            // As it is in the workspace now; one deleted since opens as a new request.
            match id.as_deref().and_then(|id| find_node(self.cols(), id)).cloned() {
                Some(n) => req = n,
                None => {
                    if let Some(o) = req.as_object_mut() {
                        o.remove("id");
                    }
                }
            }
            self.open(&req);
        }
    }

    fn modal_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(mut m) = self.modal.take() else { return };
        let mut close = false;
        let mut save_into: Option<(String, String, bool)> = None;
        let mut rename: Option<(String, String)> = None;
        let mut folder: Option<(String, String)> = None;
        let mut delete: Option<String> = None;
        // Close question: Some(true) save, Some(false) don't save.
        let mut close_tabs: Option<(bool, Vec<u64>)> = None;
        let mut delete_env: Option<String> = None;
        let mut clear_history = false;
        let mut move_to: Option<(String, String, String)> = None;
        // Closing settings: Some(true) save, Some(false) don't save.
        let mut close_node: Option<(bool, String)> = None;
        let i = self.modal_index();
        let tab_names: HashMap<u64, (String, bool)> = self.tabs.iter().map(|t| (t.uid, (t.req["name"].as_str().unwrap_or("").to_string(), t.dirty))).collect();
        let hist_n = self.history.len();
        let env_vars = |id: &str| self.state.as_ref().and_then(|s| s["environments"].as_array()?.iter().find(|e| e["id"] == id)?["values"].as_array().map(Vec::len)).unwrap_or(0);
        let env_n = match &m {
            Modal::DeleteEnv { id, .. } => env_vars(id),
            _ => 0,
        };
        let spec = match (&self.state, self.tabs.get(i)) {
            (Some(s), Some(t)) => build(&t.req, &variables(s, t.id.as_deref()), &effective_auth(s, t.id.as_deref(), &t.req["auth"])),
            _ => Value::Null,
        };
        let moving = match &m {
            Modal::MoveTo { id, .. } => Some(id.as_str()),
            _ => None,
        };
        let folders: Vec<(String, String)> = self.state.as_ref().map(|s| {
            let mut out = vec![];
            for c in s["collections"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
                folder_list(c, "", moving, &mut out);
            }
            out
        }).unwrap_or_default();
        let mut import: Vec<(String, String)> = vec![];
        let r = egui::Modal::new(egui::Id::NULL.with("api-modal")).frame(egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18)).show(ctx, |ui| match &mut m {
            Modal::Import { text } => {
                ui.set_width(620.0_f32.min(ctx.content_rect().width() - 60.0));
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tr("Nhập")).family(crate::theme::semibold()).size(16.0));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if kit::icon_btn(ui, p, "x", tr("Đóng")).clicked() {
                            close = true;
                        }
                    });
                });
                ui.add_space(6.0);
                let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 96.0), egui::Sense::click());
                let hovering = ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
                ui.painter().rect(r, 10.0, if hovering || resp.hovered() { p.sel } else { p.bg2 }, Stroke::new(1.0, if hovering { p.accent } else { crate::theme::border2(p) }), egui::StrokeKind::Inside);
                crate::icons::paint(ui, egui::Rect::from_center_size(r.center() - egui::vec2(0.0, 22.0), egui::vec2(20.0, 20.0)), "import", 20.0, p.accent);
                ui.painter().text(r.center() + egui::vec2(0.0, 4.0), egui::Align2::CENTER_CENTER, tr("Thả tệp vào đây hoặc bấm để chọn"), egui::FontId::new(13.5, crate::theme::semibold()), p.fg);
                ui.painter().text(r.center() + egui::vec2(0.0, 26.0), egui::Align2::CENTER_CENTER, tr("Postman · OpenAPI / Swagger · Insomnia · HAR · .http / .rest · .env"), egui::FontId::proportional(11.5), p.fg3);
                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    if let Some(files) = rfd::FileDialog::new().set_title(tr("Nhập vào Relay")).add_filter(tr("Collection và đặc tả API"), IMPORT_EXTS).add_filter(tr("Mọi tệp"), &["*"]).pick_files() {
                        for path in files {
                            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                            match std::fs::read(&path) {
                                Ok(b) => import.push((String::from_utf8_lossy(&b).into_owned(), name)),
                                Err(e) => kit::toast(ui.ctx(), kit::Kind::Error, format!("{name}: {e}")),
                            }
                        }
                    }
                }
                for f in ui.ctx().input(|i| i.raw.dropped_files.clone()) {
                    let name = f.path().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let data = f.bytes();
                    match data {
                        Ok(b) => import.push((String::from_utf8_lossy(&b).into_owned(), name)),
                        Err(e) => kit::toast(ui.ctx(), kit::Kind::Error, format!("{name}: {e}")),
                    }
                }
                ui.add_space(10.0);
                ui.label(RichText::new(tr("Hoặc dán một lệnh cURL, hay nội dung JSON / YAML")).size(12.0).color(p.fg2));
                ui.add(egui::TextEdit::multiline(text).font(egui::TextStyle::Monospace).desired_rows(8).desired_width(f32::INFINITY).hint_text("curl https://api.example.com/users -H 'Authorization: Bearer …'"));
                ui.add_space(8.0);
                modal_buttons(ui, |ui| {
                    if ui.add_enabled(!text.trim().is_empty(), |ui: &mut egui::Ui| kit::primary_btn(ui, p, "import", tr("Nhập"))).clicked() {
                        import.push((std::mem::take(text), String::new()));
                    }
                    if kit::btn(ui, p, "", tr("Huỷ")).clicked() {
                        close = true;
                    }
                });
            }
            Modal::Code { lang } => {
                ui.set_width(820.0_f32.min(ctx.content_rect().width() - 60.0));
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tr("Đoạn code")).family(crate::theme::semibold()).size(16.0));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if kit::icon_btn(ui, p, "x", tr("Đóng")).clicked() {
                            close = true;
                        }
                    });
                });
                ui.add_space(8.0);
                let code = gen_code(&spec, LANGS[*lang]);
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(170.0);
                        ui.spacing_mut().item_spacing.y = 2.0;
                        for (k, l) in LANGS.iter().enumerate() {
                            if pick_row(ui, p, l, *lang == k).clicked() {
                                *lang = k;
                            }
                        }
                    });
                    ui.vertical(|ui| {
                        egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(10).show(ui, |ui| {
                            egui::ScrollArea::both().max_height(420.0).auto_shrink([false, true]).show(ui, |ui| {
                                ui.add(egui::Label::new(RichText::new(&code).monospace().size(12.5)).extend());
                            });
                        });
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if kit::primary_btn(ui, p, "copy", tr("Sao chép")).clicked() {
                                ui.ctx().copy_text(code.clone());
                                kit::toast(ui.ctx(), kit::Kind::Ok, tr("Đã sao chép đoạn code"));
                            }
                            ui.label(RichText::new(tr("Các biến được điền từ môi trường đang dùng.")).size(11.5).color(p.fg3));
                        });
                    });
                });
            }
            Modal::CloseTabs { uids } => {
                ui.set_width(440.0);
                let dirty: Vec<&str> = uids.iter().filter_map(|u| tab_names.get(u)).filter(|(_, d)| *d).map(|(n, _)| n.as_str()).collect();
                let title = match dirty.as_slice() {
                    [one] => tf(format!("Lưu thay đổi của \"{}\"?", short(one, 40))),
                    many => tf(format!("Lưu thay đổi của {} request?", many.len())),
                };
                ui.label(RichText::new(title).family(crate::theme::semibold()).size(16.0));
                ui.add_space(6.0);
                if dirty.len() > 1 {
                    for n in dirty.iter().take(6) {
                        ui.label(RichText::new(format!("•  {}", short(n, 60))).color(p.fg2));
                    }
                    if dirty.len() > 6 {
                        ui.label(RichText::new(tf(format!("…và {} request khác", dirty.len() - 6))).color(p.fg3));
                    }
                    ui.add_space(4.0);
                }
                ui.label(RichText::new(tr("Thay đổi sẽ mất nếu bạn đóng mà không lưu.")).color(p.fg2));
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if kit::primary_btn(ui, p, "save", tr("Lưu")).clicked() {
                            close_tabs = Some((true, uids.clone()));
                            close = true;
                        }
                        if kit::btn(ui, p, "", tr("Không lưu")).clicked() {
                            close_tabs = Some((false, uids.clone()));
                            close = true;
                        }
                        if kit::btn(ui, p, "", tr("Huỷ")).clicked() {
                            close = true;
                        }
                    });
                });
            }
            Modal::DeleteEnv { id, name } => {
                ui.set_width(420.0);
                ui.label(RichText::new(tr("Xoá môi trường")).family(crate::theme::semibold()).size(16.0));
                ui.add_space(6.0);
                ui.label(tf(format!("Xoá \"{}\" cùng {env_n} biến của nó khỏi Relay? Không thể hoàn tác.", short(name, 50))));
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if kit::danger_btn(ui, p, "trash", tr("Xoá")).clicked() {
                            delete_env = Some(id.clone());
                            close = true;
                        }
                        if kit::btn(ui, p, "", tr("Huỷ")).clicked() {
                            close = true;
                        }
                    });
                });
            }
            Modal::ClearHistory => {
                ui.set_width(420.0);
                ui.label(RichText::new(tr("Xoá lịch sử")).family(crate::theme::semibold()).size(16.0));
                ui.add_space(6.0);
                ui.label(tf(format!("Xoá cả {hist_n} request đã gửi và các phản hồi đã lưu khỏi lịch sử? Không thể hoàn tác.")));
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if kit::danger_btn(ui, p, "trash", tr("Xoá hết")).clicked() {
                            clear_history = true;
                            close = true;
                        }
                        if kit::btn(ui, p, "", tr("Huỷ")).clicked() {
                            close = true;
                        }
                    });
                });
            }
            Modal::SaveAs { name, target, close: close_after } => {
                ui.set_width(460.0);
                ui.label(RichText::new(tr("Lưu request")).family(crate::theme::semibold()).size(16.0));
                ui.add_space(8.0);
                ui.label(RichText::new(tr("Tên")).color(p.fg2));
                ui.add(egui::TextEdit::singleline(name).align(egui::Align2::LEFT_CENTER).desired_width(f32::INFINITY));
                ui.add_space(6.0);
                ui.label(RichText::new(tr("Lưu vào")).color(p.fg2));
                egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                    for (id, path) in &folders {
                        if pick_row(ui, p, path, target == id).clicked() {
                            *target = id.clone();
                        }
                    }
                });
                ui.add_space(8.0);
                modal_buttons(ui, |ui| {
                    // Enter saves, as in Rename and New folder (not while the name is empty).
                    let ok = !name.trim().is_empty();
                    if ui.add_enabled(ok, |ui: &mut egui::Ui| kit::primary_btn(ui, p, "save", tr("Lưu"))).clicked() || (ok && ui.input(|i| i.key_pressed(egui::Key::Enter))) {
                        save_into = Some((target.clone(), name.trim().to_string(), *close_after));
                        close = true;
                    }
                    if kit::btn(ui, p, "", tr("Huỷ")).clicked() {
                        close = true;
                    }
                });
            }
            Modal::MoveTo { id, name, from, target } => {
                ui.set_width(460.0);
                ui.label(RichText::new(tf(format!("Chuyển \"{}\" tới", short(name, 40)))).family(crate::theme::semibold()).size(16.0));
                ui.add_space(8.0);
                egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                    for (fid, path) in &folders {
                        let here = if fid == from { format!("{path}  ·  {}", tr("đang ở đây")) } else { path.clone() };
                        if pick_row(ui, p, &here, target == fid).clicked() {
                            *target = fid.clone();
                        }
                    }
                });
                ui.add_space(8.0);
                modal_buttons(ui, |ui| {
                    let ok = target != from;
                    if ui.add_enabled(ok, |ui: &mut egui::Ui| kit::primary_btn(ui, p, "", tr("Chuyển"))).on_disabled_hover_text(tr("Chọn một thư mục khác")).clicked() || (ok && ui.input(|i| i.key_pressed(egui::Key::Enter))) {
                        move_to = Some((id.clone(), name.clone(), target.clone()));
                        close = true;
                    }
                    if kit::btn(ui, p, "", tr("Huỷ")).clicked() {
                        close = true;
                    }
                });
            }
            Modal::CloseNode { id, name } => {
                ui.set_width(440.0);
                ui.label(RichText::new(tf(format!("Lưu thay đổi của \"{}\"?", short(name, 40)))).family(crate::theme::semibold()).size(16.0));
                ui.add_space(6.0);
                ui.label(RichText::new(tr("Thay đổi sẽ mất nếu bạn đóng mà không lưu.")).color(p.fg2));
                ui.add_space(12.0);
                modal_buttons(ui, |ui| {
                    if kit::primary_btn(ui, p, "save", tr("Lưu")).clicked() {
                        close_node = Some((true, id.clone()));
                    }
                    if kit::btn(ui, p, "", tr("Không lưu")).clicked() {
                        close_node = Some((false, id.clone()));
                    }
                    if kit::btn(ui, p, "", tr("Huỷ")).clicked() {
                        close = true;
                    }
                });
                close |= close_node.is_some();
            }
            Modal::Rename { id, name } => {
                ui.set_width(380.0);
                ui.label(RichText::new(tr("Đổi tên")).family(crate::theme::semibold()).size(16.0));
                ui.add_space(6.0);
                let r = ui.add(egui::TextEdit::singleline(name).align(egui::Align2::LEFT_CENTER).desired_width(f32::INFINITY));
                r.request_focus();
                ui.add_space(8.0);
                modal_buttons(ui, |ui| {
                    if kit::primary_btn(ui, p, "", tr("Đổi tên")).clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        rename = Some((id.clone(), name.trim().to_string()));
                        close = true;
                    }
                    if kit::btn(ui, p, "", tr("Huỷ")).clicked() {
                        close = true;
                    }
                });
            }
            Modal::NewFolder { parent, name } => {
                ui.set_width(380.0);
                ui.label(RichText::new(tr("Thư mục mới")).family(crate::theme::semibold()).size(16.0));
                ui.add_space(6.0);
                ui.add(egui::TextEdit::singleline(name).align(egui::Align2::LEFT_CENTER).desired_width(f32::INFINITY)).request_focus();
                ui.add_space(8.0);
                modal_buttons(ui, |ui| {
                    if kit::primary_btn(ui, p, "", tr("Tạo")).clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        folder = Some((parent.clone(), name.trim().to_string()));
                        close = true;
                    }
                    if kit::btn(ui, p, "", tr("Huỷ")).clicked() {
                        close = true;
                    }
                });
            }
            Modal::Delete { id, name } => {
                ui.set_width(400.0);
                ui.label(RichText::new(tr("Xoá")).family(crate::theme::semibold()).size(16.0));
                ui.add_space(6.0);
                ui.label(tf(format!("Xoá \"{name}\" và mọi thứ bên trong khỏi Relay?")));
                ui.add_space(10.0);
                modal_buttons(ui, |ui| {
                    if kit::danger_btn(ui, p, "trash", tr("Xoá")).clicked() {
                        delete = Some(id.clone());
                        close = true;
                    }
                    if kit::btn(ui, p, "", tr("Huỷ")).clicked() {
                        close = true;
                    }
                });
            }
        });
        if r.should_close() {
            close = true;
        }
        if !import.is_empty() {
            let mut msgs = vec![];
            let mut bad = false;
            for (text, name) in import {
                match self.import_now(ctx, &text, &name) {
                    Ok(m) => msgs.push(m),
                    Err(e) => {
                        bad = true;
                        msgs.push(if name.is_empty() { e } else { format!("{name}: {e}") });
                    }
                }
            }
            kit::toast(ctx, if bad { kit::Kind::Error } else { kit::Kind::Ok }, msgs.join(" · "));
            if !bad {
                close = true;
            }
        }
        if let Some((target, name, close_after)) = save_into {
            self.save_new_into(ctx, &target, &name, close_after);
        }
        match close_tabs {
            Some((true, uids)) => self.close_saving(ctx, &uids),
            Some((false, uids)) => self.close_tabs(&uids),
            None => {}
        }
        if let Some((id, name, target)) = move_to {
            self.move_to(ctx, &id, &name, &target);
        }
        match close_node {
            Some((true, id)) => {
                self.save_node(ctx, &id);
                // Still different: it was not written (the status line says why), so it stays open.
                if !self.node_edits.iter().any(|e| e.id == id && e.dirty(self.cols())) {
                    self.node_open = None;
                }
            }
            Some((false, id)) => {
                self.node_edits.retain(|e| e.id != id);
                self.node_open = None;
            }
            None => {}
        }
        if let Some(id) = delete_env {
            if let Some(s) = self.state.as_mut() {
                if let Some(a) = s["environments"].as_array_mut() {
                    a.retain(|e| e["id"] != id.as_str());
                }
                if s["activeEnv"] == id.as_str() {
                    s["activeEnv"] = Value::Null;
                }
            }
            if self.env_edit.as_deref() == Some(id.as_str()) {
                self.env_edit = None;
            }
            self.save_state(ctx);
        }
        if clear_history {
            self.history.clear();
            if !self.no_save {
                crate::apix::save_history(&self.history);
            }
        }
        if let Some((id, name)) = rename.filter(|(_, n)| !n.is_empty()) {
            if let Some(state) = self.state.as_mut() {
                if let Some(n) = find_node_mut(&mut state["collections"], &id) {
                    n["name"] = json!(name);
                }
            }
            for t in &mut self.tabs {
                if t.id.as_deref() == Some(id.as_str()) {
                    t.req["name"] = json!(name);
                }
            }
            self.save_state(ctx);
        }
        if let Some((parent, name)) = folder.filter(|(_, n)| !n.is_empty()) {
            if let Some(state) = self.state.as_mut() {
                if let Some(n) = find_node_mut(&mut state["collections"], &parent) {
                    if !n["items"].is_array() {
                        n["items"] = json!([]);
                    }
                    n["items"].as_array_mut().unwrap().push(json!({ "type": "folder", "id": new_id(), "name": name, "items": [], "auth": { "type": "inherit" } }));
                    n["open"] = json!(true);
                }
            }
            self.save_state(ctx);
        }
        if let Some(id) = delete {
            // Every request inside goes too: their tabs close, or, with unsaved edits, stay open
            // as new requests (Save then asks where), instead of pointing at nothing.
            let mut gone = HashSet::new();
            if let Some(n) = self.state.as_ref().and_then(|s| find_node(s["collections"].as_array().map(Vec::as_slice).unwrap_or(&[]), &id)) {
                subtree_ids(n, &mut gone);
            }
            gone.insert(id.clone());
            let (kept, close) = tabs_of_deleted(&self.tabs, &gone);
            for t in self.tabs.iter_mut().filter(|t| kept.contains(&t.uid)) {
                t.id = None;
            }
            if !kept.is_empty() {
                self.status = Some((tf(format!("{} tab có thay đổi chưa lưu vẫn mở dạng request mới", kept.len())), false));
            }
            self.close_tabs(&close);
            if let Some(state) = self.state.as_mut() {
                if let Some(a) = state["collections"].as_array_mut() {
                    let before = a.len();
                    a.retain(|c| c["id"] != id.as_str());
                    if a.len() == before {
                        remove_node(&mut state["collections"], &id);
                    }
                }
            }
            self.save_state(ctx);
        }
        if !close && self.modal.is_none() {
            self.modal = Some(m);
        }
        if self.modal.is_none() {
            self.modal_tab = None;
        }
    }

    /// The tab a dialog is about: the one it was opened for, else the active one.
    fn modal_index(&self) -> usize {
        self.modal_tab.and_then(|u| self.tabs.iter().position(|t| t.uid == u)).unwrap_or_else(|| self.active.min(self.tabs.len().saturating_sub(1)))
    }
}

/// A dialog's buttons at its bottom right, the main one last (added first), as in every dialog.
fn modal_buttons(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 30.0), egui::Layout::right_to_left(egui::Align::Center), add);
}

/// Sets a request header (the first row with that name, case ignored), or adds it.
fn set_header(headers: &mut Value, key: &str, value: &str) {
    if !headers.is_array() {
        *headers = json!([]);
    }
    let arr = headers.as_array_mut().unwrap();
    match arr.iter_mut().find(|h| h["key"].as_str().is_some_and(|k| k.trim().eq_ignore_ascii_case(key))) {
        Some(h) => {
            h["value"] = json!(value);
            h["enabled"] = json!(true);
        }
        None => arr.push(json!({ "key": key, "value": value, "description": "", "enabled": true })),
    }
}

/// The cookie jar: what every response in the history set, the latest value per domain, path
/// and name. Copy or add the Cookie header for this response's host.
fn jar_ui(ui: &mut egui::Ui, p: &Palette, t: &mut Tab, r: &Value, hist: &[crate::apix::Hist]) {
    use crate::i18n::{t as tr, tf};
    let url = r["url"].as_str().filter(|u| !u.is_empty()).or(t.req["url"].as_str()).unwrap_or("").to_string();
    let host = crate::apix::host_of(&url);
    let jar = crate::apix::cookie_jar(hist);
    let header = crate::apix::jar_header(&jar, &url);
    let f = t.jar_find.trim().to_lowercase();
    let rows: Vec<&crate::apix::JarCookie> = jar
        .iter()
        .filter(|c| t.jar_all_hosts || crate::apix::sent_to(c, &host))
        .filter(|c| f.is_empty() || c.name.to_lowercase().contains(&f) || c.domain.contains(&f) || c.value.to_lowercase().contains(&f))
        .collect();
    let mut add = false;
    let mut left = |ui: &mut egui::Ui| {
        crate::icons::show(ui, "filter", 13.0, p.fg3);
        ui.add(egui::TextEdit::singleline(&mut t.jar_find).align(egui::Align2::LEFT_CENTER).hint_text(tr("Lọc tên, domain hoặc giá trị")).desired_width((ui.available_width() - 210.0).clamp(80.0, 200.0)));
        ui.checkbox(&mut t.jar_all_hosts, tr("Mọi host"));
    };
    // In a narrow pane the buttons are icons: on a row of their own they pushed the cookies out of view.
    let one_row = ui.available_width() >= 700.0;
    row30(ui, |ui| {
        left(ui);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let has = !header.is_empty();
            let why = tr("Chưa có cookie nào cho host này");
            let (put, copy) = if one_row {
                (
                    ui.add_enabled(has, |ui: &mut egui::Ui| kit::btn(ui, p, "plus", tr("Thêm vào request"))).on_hover_text(tr("Đặt header Cookie của tab này bằng các cookie cho host này")).on_disabled_hover_text(why),
                    ui.add_enabled(has, |ui: &mut egui::Ui| kit::btn(ui, p, "copy", tr("Sao chép header Cookie"))).on_hover_text(&header).on_disabled_hover_text(why),
                )
            } else {
                (
                    ui.add_enabled(has, |ui: &mut egui::Ui| kit::icon_btn(ui, p, "plus", tr("Đặt header Cookie của tab này bằng các cookie cho host này"))).on_disabled_hover_text(why),
                    ui.add_enabled(has, |ui: &mut egui::Ui| kit::icon_btn(ui, p, "copy", tr("Sao chép header Cookie"))).on_disabled_hover_text(why),
                )
            };
            add = put.clicked();
            if copy.clicked() {
                ui.ctx().copy_text(format!("Cookie: {header}"));
                kit::toast(ui.ctx(), kit::Kind::Ok, tr("Đã sao chép header Cookie"));
            }
        });
    });
    if add {
        set_header(&mut t.req["headers"], "Cookie", &header);
        t.dirty = true;
        kit::toast(ui.ctx(), kit::Kind::Ok, tf(format!("Đã đặt header Cookie cho {host}")));
    }
    ui.label(RichText::new(tr("Chỉ đọc: DevSuite không tự gửi các cookie này; dùng nút trên để thêm chúng vào request.")).size(11.5).color(p.fg3));
    ui.add_space(4.0);
    if jar.is_empty() {
        kit::empty_state(ui, p, "lock", tr("Kho cookie trống"), tr("Cookie mà các phản hồi trong Lịch sử đặt (Set-Cookie) sẽ hiện ở đây."), |_| {});
        return;
    }
    if rows.is_empty() {
        ui.label(RichText::new(if t.jar_all_hosts || !f.is_empty() { tr("Không có cookie nào khớp bộ lọc").to_string() } else { tf(format!("Chưa có cookie nào cho {host}")) }).color(p.fg3));
        return;
    }
    let now = crate::apix::now_ms();
    egui::ScrollArea::both().id_salt("res-jar").auto_shrink(false).show(ui, |ui| {
        egui::Grid::new("res-jar-g").striped(true).num_columns(8).spacing([18.0, 6.0]).show(ui, |ui| {
            for h in ["Domain", "Name", "Value", "Path", "Expires", "HttpOnly", "Secure", tr("Đặt lúc")] {
                ui.label(RichText::new(h).color(p.fg3));
            }
            ui.end_row();
            for c in rows {
                ui.label(RichText::new(&c.domain).color(p.fg2));
                ui.label(RichText::new(&c.name).family(crate::theme::semibold()));
                let v = ui.add(egui::Label::new(RichText::new(short(&c.value, 48)).monospace()).sense(egui::Sense::click())).on_hover_text(tr("Bấm để sao chép giá trị"));
                if v.clicked() {
                    ui.ctx().copy_text(c.value.clone());
                    kit::toast(ui.ctx(), kit::Kind::Ok, tr("Đã sao chép giá trị"));
                }
                ui.label(RichText::new(&c.path).monospace());
                ui.label(RichText::new(&c.expires).monospace());
                ui.label(if c.http_only { "✓" } else { "" });
                ui.label(if c.secure { "✓" } else { "" });
                ui.label(RichText::new(format!("{} {}", crate::apix::day_label(c.at, now), crate::apix::time_label(c.at))).size(12.0).color(p.fg3));
                ui.end_row();
            }
        });
    });
}

/// The history indexes of two entries (by time), newer first; both need a kept response.
fn compare_pair(hist: &[crate::apix::Hist], a: i64, b: i64) -> Option<(usize, usize)> {
    let find = |at: i64| hist.iter().position(|h| h.at == at && h.resp.is_some());
    let (x, y) = (find(a)?, find(b)?);
    if x == y {
        return None;
    }
    Some(if hist[x].at >= hist[y].at { (x, y) } else { (y, x) })
}

/// The workspace did not load: what went wrong, in a line (Retry is added by the caller).
fn load_error_ui(ui: &mut egui::Ui, p: &Palette, err: Option<&str>) {
    ui.add(egui::Label::new(RichText::new(tr("Không tải được workspace Relay.")).color(kit::bad_text(p))).wrap());
    if let Some(e) = err {
        let (what, hint) = relay_problem(e);
        // The original message (it may name the log file) stays on hover.
        ui.add(egui::Label::new(RichText::new(short(&what, 200)).size(12.0).color(p.fg2)).wrap()).on_hover_text(e);
        if !hint.is_empty() {
            ui.add(egui::Label::new(RichText::new(hint).size(11.5).color(p.fg3)).wrap());
        }
        ui.add(egui::Label::new(RichText::new(tr("Vẫn gửi được request mới; chưa mở hay lưu được collection và môi trường.")).size(11.5).color(p.fg3)).wrap());
    }
    ui.add_space(4.0);
}

/// Why the Relay workspace is not there, in the UI's language, and what to do about it. The
/// service and the backend answer in English; any other text (Relay's own answer) stays as it is.
fn relay_problem(e: &str) -> (String, &'static str) {
    let has = |s: &str| e.contains(s);
    if has("executable not found") {
        (tr("Thiếu tệp relay-server.exe cạnh DevSuite.").into(), tr("Cài lại DevSuite, hoặc đặt relay-server.exe vào cùng thư mục với DevSuite rồi mở lại."))
    } else if has("did not start") {
        (tr("Dịch vụ Relay không khởi động được.").into(), tr("Bấm Thử lại; nếu vẫn lỗi, khởi động lại DevSuite. Trỏ chuột vào dòng trên để xem thông báo gốc."))
    } else if has("sign-in failed") {
        (tr("Không đăng nhập được vào dịch vụ Relay.").into(), tr("Khởi động lại DevSuite rồi thử lại."))
    } else if has("backend not started") {
        (tr("Phần nền của DevSuite chưa chạy.").into(), tr("Khởi động lại DevSuite rồi thử lại."))
    } else if has("UI was not embedded") {
        (tr("Bản DevSuite này được đóng gói thiếu Relay.").into(), tr("Cài lại DevSuite."))
    } else if has("error sending request") {
        (tr("Không kết nối được dịch vụ Relay.").into(), tr("Bấm Thử lại; nếu vẫn lỗi, khởi động lại DevSuite. Trỏ chuột vào dòng trên để xem thông báo gốc."))
    } else {
        (e.to_string(), "")
    }
}

/// The access token of an OAuth token answer: access_token, accessToken or token.
fn token_of(v: &Value) -> Option<String> {
    ["access_token", "accessToken", "token"].iter().find_map(|k| v[*k].as_str().filter(|s| !s.is_empty()).map(str::to_string))
}

/// The top-level keys of a token answer (never its values), for the error message.
fn token_answer_keys(v: &Value) -> String {
    match v.as_object() {
        Some(o) if !o.is_empty() => o.keys().take(12).cloned().collect::<Vec<_>>().join(", "),
        Some(_) => "{}".into(),
        None => crate::i18n::t("không phải JSON").into(),
    }
}

/// A runner row that failed: an HTTP / network error or a failing test.
fn row_failed(r: &RunRow) -> bool {
    r.error || r.tests.iter().any(|t| !t.1)
}

/// How many rows of a run keep what was sent and answered: the newest ones, and as many failed
/// ones before them.
const RUN_DETAILS: usize = 200;

/// Lets go of the bodies of old rows, one row at a time as the run goes on.
fn drop_old_details(rows: &mut [RunRow]) {
    let Some(i) = rows.len().checked_sub(RUN_DETAILS + 1) else { return };
    if !row_failed(&rows[i]) {
        rows[i].detail = None;
    } else if rows[..=i].iter().filter(|r| r.detail.is_some()).count() > RUN_DETAILS {
        if let Some(r) = rows[..=i].iter_mut().find(|r| r.detail.is_some()) {
            r.detail = None;
        }
    }
}

/// A request as sent, with a long body cut as `keep_response` cuts an answer's.
fn cut_spec(mut spec: Value) -> Value {
    const MAX: usize = 64 * 1024;
    if let Some(b) = spec["body"].as_str().filter(|b| b.len() > MAX) {
        spec["body"] = json!(format!("{}…", &b[..b.floor_char_boundary(MAX)]));
    }
    spec
}

/// The requests of a run that failed (HTTP / network error or a failing test), for "Run failed
/// again". Rows come back in queue order, one per request sent, so row k is queue[k].
fn failed_queue(queue: &[(Option<String>, Value)], rows: &[RunRow]) -> Vec<(Option<String>, Value)> {
    rows.iter().zip(queue).filter(|(r, _)| row_failed(r)).map(|(_, q)| q.clone()).collect()
}

/// The run as a Markdown report: totals, then one table row per request.
fn run_report(title: &str, rows: &[RunRow], elapsed: u128) -> String {
    let (pass, fail) = rows.iter().flat_map(|r| r.tests.iter()).fold((0, 0), |(a, b), t| if t.1 { (a + 1, b) } else { (a, b + 1) });
    let errors = rows.iter().filter(|r| r.error).count();
    let mut s = format!("## Runner: {title}\n\n{} requests · {pass} passed · {fail} failed · {errors} HTTP errors · {elapsed} ms\n", rows.len());
    let ms: Vec<u64> = rows.iter().filter(|r| !r.error).map(|r| r.ms).collect();
    if let Some(st) = crate::apix::time_stats(&ms) {
        s.push_str(&format!("min {} ms · avg {} ms · p95 {} ms · max {} ms\n", st.min, st.avg, st.p95, st.max));
    }
    s.push_str("\n| # | Method | Name | Status | Time | Tests |\n|---|---|---|---|---|---|\n");
    let cell = |x: &str| x.replace('|', "\\|").replace('\n', " ");
    for (i, r) in rows.iter().enumerate() {
        let failed: Vec<String> = r.tests.iter().filter(|t| !t.1).map(|t| format!("FAIL {} (got {})", cell(&t.0), cell(&t.2))).collect();
        let tests = if r.tests.is_empty() {
            "—".to_string()
        } else if failed.is_empty() {
            format!("{}/{} pass", r.tests.len(), r.tests.len())
        } else {
            failed.join("; ")
        };
        s.push_str(&format!("| {} | {} | {} | {} | {} ms | {} |\n", i + 1, r.method, cell(&r.name), cell(&r.status), r.ms, tests));
    }
    s
}

/// Above the environment table: how many variables, the secret mask switch, Copy as .env, and a
/// warning when a name is used twice (the later row wins when the request is sent).
fn env_toolbar(ui: &mut egui::Ui, p: &Palette, rows: &Value, mask: &mut bool) {
    use crate::i18n::{t, tf};
    let list = rows.as_array().map(Vec::as_slice).unwrap_or(&[]);
    let n = list.iter().filter(|r| r["key"].as_str().is_some_and(|k| !k.trim().is_empty())).count();
    let secrets = list.iter().filter(|r| secret_row(r)).count();
    ui.horizontal(|ui| {
        ui.set_min_height(30.0);
        ui.label(RichText::new(tf(format!("{n} biến · {secrets} bí mật"))).size(12.0).color(p.fg2));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if kit::btn(ui, p, "copy", t("Sao chép dạng .env")).on_hover_text(t("Các biến đang bật, mỗi dòng TÊN=giá trị")).clicked() {
                ui.ctx().copy_text(crate::apix::dotenv_text(rows));
                kit::toast(ui.ctx(), kit::Kind::Ok, t("Đã sao chép các biến dạng .env"));
            }
            let (icon, tip) = if *mask { ("eye", t("Hiện giá trị bí mật")) } else { ("eye-off", t("Ẩn giá trị bí mật")) };
            if kit::icon_btn_on(ui, p, icon, tip, !*mask).clicked() {
                *mask = !*mask;
            }
        });
    });
    let dup = crate::apix::duplicate_keys(rows);
    if !dup.is_empty() {
        egui::Frame::new().fill(AMBER.gamma_multiply(0.14)).stroke(Stroke::new(1.0, AMBER.gamma_multiply(0.5))).corner_radius(6).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                crate::icons::show(ui, "alert", 13.0, kit::warn_text(p));
                ui.label(RichText::new(tf(format!("Tên biến bị trùng: {}. Khi gửi, dòng bật cuối cùng được dùng.", dup.join(", ")))).size(12.0).color(p.fg));
            });
        });
    }
    ui.add_space(6.0);
}

/// At most `n` characters, with "…" when cut.
fn short(s: &str, n: usize) -> String {
    if s.chars().count() > n {
        s.chars().take(n.saturating_sub(1)).chain(['…']).collect()
    } else {
        s.to_string()
    }
}

/// The popup_window key of a popped-out request tab.
fn popup_key(uid: u64) -> (&'static str, u64) {
    ("api-tab", uid)
}

/// The window kit::popup_window opens for `popup_key(uid)`.
fn popup_viewport(uid: u64) -> egui::ViewportId {
    kit::popup_viewport_id(&popup_key(uid))
}

/// A popped-out tab's window title: "<METHOD> <name>" (WS or SSE for a live session).
fn popup_title(req: &Value) -> String {
    let m = if req["type"] == "ws" { live_kind(req["url"].as_str().unwrap_or("")).to_string() } else { req["method"].as_str().unwrap_or("GET").to_uppercase() };
    let name = req["name"].as_str().unwrap_or("").trim();
    if name.is_empty() { m } else { format!("{m} {name}") }
}

/// The tab the bar should show: `active` when it is shown, else the next shown one, else the
/// one before (`shown[i]` false = the tab is in its own window).
fn nearest_shown(shown: &[bool], active: usize) -> usize {
    let a = active.min(shown.len().saturating_sub(1));
    (a..shown.len()).find(|i| shown[*i]).or_else(|| (0..a).rev().find(|i| shown[*i])).unwrap_or(a)
}

/// "Close tabs to the right": the tabs after `i` in the bar, as (uid, in its own window) pairs;
/// those in their own window stay open.
fn tabs_right_of(tabs: &[(u64, bool)], i: usize) -> Vec<u64> {
    tabs.iter().skip(i + 1).filter(|(_, popped)| !popped).map(|(u, _)| *u).collect()
}

/// Ctrl+Tab over the tabs in the bar only (those in their own window are skipped).
fn cycle_shown(shown: &[bool], active: usize, back: bool) -> usize {
    let mut i = active;
    for _ in 0..shown.len() {
        i = cycle_tab(shown.len(), i, back);
        if shown[i] {
            return i;
        }
    }
    active
}

/// While a dialog waits in another window (a popped-out tab's, or the main one), this window
/// shows a small blocking note so nothing here can replace that dialog. True: "go there" clicked.
fn modal_elsewhere(ctx: &egui::Context, p: &Palette) -> bool {
    let mut go = false;
    egui::Modal::new(egui::Id::NULL.with("api-modal-elsewhere")).frame(egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18)).show(ctx, |ui| {
        ui.set_width(360.0);
        ui.label(RichText::new(tr("Một hộp thoại đang chờ ở cửa sổ khác")).family(crate::theme::semibold()).size(14.0));
        ui.add_space(10.0);
        go = kit::primary_btn(ui, p, "external", tr("Chuyển tới cửa sổ đó")).clicked();
    });
    go
}

/// The tab after (or before) the active one, wrapping round.
fn cycle_tab(len: usize, active: usize, back: bool) -> usize {
    if len == 0 {
        return 0;
    }
    let a = active.min(len - 1);
    if back { (a + len - 1) % len } else { (a + 1) % len }
}

/// The active tab's new index after the tabs at `gone` (ascending) close: the same tab if it
/// stays, else its nearest neighbour to the right, else to the left.
fn active_after(len: usize, active: usize, gone: &[usize]) -> usize {
    let left = len - gone.len().min(len);
    if left == 0 {
        return 0;
    }
    let active = active.min(len - 1);
    let keep = (active..len).chain((0..active).rev()).find(|i| !gone.contains(i)).unwrap_or(0);
    (keep - gone.iter().filter(|g| **g < keep).count()).min(left - 1)
}

/// One row of the collection tree with its menu, then (when open) what is inside it.
/// `pos`: its place among its neighbours and how many there are.
#[allow(clippy::too_many_arguments)]
fn tree(ui: &mut egui::Ui, p: &Palette, node: &Value, f: &str, ops: &mut Vec<TreeOp>, depth: usize, pos: (usize, usize), open_id: Option<&str>) {
    let kind = node["type"].as_str().unwrap_or("request");
    let indent = 4.0 + depth as f32 * 14.0;
    let w = ui.available_width();
    let id = node["id"].as_str().unwrap_or("").to_string();
    let name = node["name"].as_str().unwrap_or("").to_string();
    if kind == "request" || kind == "ws" {
        let url = node["url"].as_str().unwrap_or("");
        if !f.is_empty() && !node_matches(node, f) {
            return;
        }
        let m = if kind == "ws" { live_kind(url) } else { node["method"].as_str().unwrap_or("GET") };
        let (r, resp) = ui.allocate_exact_size(egui::vec2(w, 28.0), egui::Sense::click());
        let on = open_id == Some(id.as_str());
        if on {
            ui.painter().rect_filled(r, 5.0, p.sel);
        } else if resp.hovered() {
            ui.painter().rect_filled(r, 5.0, p.bg3);
        }
        let x = r.left() + indent + 18.0;
        ui.painter().text(egui::pos2(x + 16.0, r.center().y), egui::Align2::RIGHT_CENTER, short_method(m), egui::FontId::new(9.5, crate::theme::bold()), method_color(m, p));
        let shown = kit::elide(ui, &name, r.right() - (x + 22.0) - 6.0, 13.0);
        ui.painter().text(egui::pos2(x + 22.0, r.center().y), egui::Align2::LEFT_CENTER, &shown, egui::FontId::proportional(13.0), p.fg);
        let tip = if shown == name { url.to_string() } else { format!("{name}\n{url}") };
        let resp = resp.on_hover_text(tip);
        if resp.clicked() {
            ops.push(TreeOp::Open(node.clone()));
        }
        resp.context_menu(|ui| {
            if ui.button(tr("Mở")).clicked() {
                ops.push(TreeOp::Open(node.clone()));
                ui.close();
            }
            if ui.button(tr("Đổi tên")).clicked() {
                ops.push(TreeOp::Rename(id.clone(), name.clone()));
                ui.close();
            }
            if ui.button(tr("Nhân bản")).clicked() {
                ops.push(TreeOp::Duplicate(id.clone()));
                ui.close();
            }
            if ui.add_enabled(!url.is_empty(), egui::Button::new(crate::i18n::t("Sao chép URL"))).clicked() {
                ui.ctx().copy_text(url.to_string());
                kit::toast(ui.ctx(), kit::Kind::Ok, crate::i18n::t("Đã sao chép URL"));
                ui.close();
            }
            ui.separator();
            place_menu(ui, ops, &id, &name, pos, f.is_empty(), true);
            ui.separator();
            if ui.button(RichText::new(tr("Xoá")).color(kit::bad_text(p))).clicked() {
                ops.push(TreeOp::Delete(id.clone(), name.clone()));
                ui.close();
            }
        });
        return;
    }
    // While searching, a folder shows when its name or something inside it matches; a folder
    // whose own name matches shows everything inside it.
    let name_hit = !f.is_empty() && name.to_lowercase().contains(f);
    if !f.is_empty() && !name_hit && !node_matches(node, f) {
        return;
    }
    let child_f = if name_hit { "" } else { f };
    let cid = tree_state_id(&id);
    let default = depth == 0 && node["open"].as_bool().unwrap_or(false);
    let mut st = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), cid, default);
    let is_open = st.is_open() || !f.is_empty();
    let (r, resp) = ui.allocate_exact_size(egui::vec2(w, 30.0), egui::Sense::click());
    let hov = resp.hovered();
    if open_id == Some(id.as_str()) {
        ui.painter().rect_filled(r, 5.0, p.sel);
    } else if hov {
        ui.painter().rect_filled(r, 5.0, p.bg3);
    }
    let x = r.left() + indent;
    let cy = r.center().y;
    crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(x + 6.0, cy), egui::vec2(12.0, 12.0)), if is_open { "chevron-down" } else { "chevron-right" }, 12.0, p.fg3);
    let (icon, col) = if kind == "collection" { ("commits", p.accent) } else { ("folder", p.fg2) };
    crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(x + 24.0, cy), egui::vec2(15.0, 15.0)), icon, 15.0, col);
    let font = if kind == "collection" { egui::FontId::new(13.0, crate::theme::semibold()) } else { egui::FontId::proportional(13.0) };
    // Clear of the count / run button at the right end.
    let shown = kit::elide_with(&name, r.right() - (x + 38.0) - 32.0, |t| ui.fonts_mut(|f| f.layout_no_wrap(t.to_string(), font.clone(), p.fg).size().x));
    ui.painter().text(egui::pos2(x + 38.0, cy), egui::Align2::LEFT_CENTER, &shown, font, p.fg);
    // Hover: a run button; otherwise the request count.
    let run_r = egui::Rect::from_center_size(egui::pos2(r.right() - 14.0, cy), egui::vec2(20.0, 20.0));
    let over_run = hov && ui.input(|i| i.pointer.hover_pos()).is_some_and(|pos| run_r.contains(pos));
    if hov {
        if over_run {
            ui.painter().rect_filled(run_r, 4.0, p.bg2);
        }
        crate::icons::paint(ui, run_r, "play", 13.0, if over_run { p.accent } else { p.fg3 });
    } else if kind == "collection" {
        ui.painter().text(egui::pos2(r.right() - 10.0, cy), egui::Align2::RIGHT_CENTER, count_requests(node).to_string(), egui::FontId::proportional(11.0), p.fg3);
    }
    if resp.clicked() {
        if over_run {
            ops.push(TreeOp::Run(id.clone()));
        } else {
            st.toggle(ui);
        }
    }
    let resp = if over_run { resp.on_hover_text(tr("Chạy lần lượt mọi request")) } else if shown != name { resp.on_hover_text(&name) } else { resp };
    resp.context_menu(|ui| {
        if ui.button(tr("▶  Chạy thư mục")).clicked() {
            ops.push(TreeOp::Run(id.clone()));
            ui.close();
        }
        ui.separator();
        if ui.button(tr("Thêm request")).clicked() {
            ops.push(TreeOp::NewRequest(id.clone()));
            ui.close();
        }
        if ui.button(tr("Thêm thư mục")).clicked() {
            ops.push(TreeOp::NewFolder(id.clone()));
            ui.close();
        }
        ui.separator();
        if ui.button(tr("Thiết lập…")).on_hover_text(if kind == "collection" { tr("Auth và biến dùng chung cho mọi request bên trong") } else { tr("Auth dùng chung cho mọi request bên trong") }).clicked() {
            ops.push(TreeOp::Settings(id.clone()));
            ui.close();
        }
        if ui.button(tr("Đổi tên")).clicked() {
            ops.push(TreeOp::Rename(id.clone(), name.clone()));
            ui.close();
        }
        if ui.button(tr("Nhân bản")).clicked() {
            ops.push(TreeOp::Duplicate(id.clone()));
            ui.close();
        }
        if ui.button(crate::i18n::t("Xuất ra Postman v2.1…")).on_hover_text(crate::i18n::t("Một tệp JSON mà Postman, Insomnia, Bruno và Hoppscotch đều nhập được")).clicked() {
            ops.push(TreeOp::Export(id.clone()));
            ui.close();
        }
        ui.separator();
        place_menu(ui, ops, &id, &name, pos, f.is_empty(), kind != "collection");
        ui.separator();
        if ui.button(RichText::new(tr("Xoá")).color(kit::bad_text(p))).clicked() {
            ops.push(TreeOp::Delete(id.clone(), name.clone()));
            ui.close();
        }
    });
    st.store(ui.ctx());
    if is_open {
        let items = node["items"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        for (i, it) in items.iter().enumerate() {
            tree(ui, p, it, child_f, ops, depth + 1, (i, items.len()), open_id);
        }
    }
}

/// Where a folder of the tree keeps whether it is open.
fn tree_state_id(id: &str) -> egui::Id {
    egui::Id::NULL.with(("api-tree", id))
}

/// "Move to…", up and down in the menu of a tree row. While searching, neighbours are hidden and a
/// step would show nothing: up and down wait.
fn place_menu(ui: &mut egui::Ui, ops: &mut Vec<TreeOp>, id: &str, name: &str, pos: (usize, usize), all_shown: bool, can_leave: bool) {
    if can_leave && ui.button(tr("Chuyển tới…")).clicked() {
        ops.push(TreeOp::MoveTo(id.to_string(), name.to_string()));
        ui.close();
    }
    for (label, by, ok) in [(tr("Đưa lên"), -1, pos.0 > 0), (tr("Đưa xuống"), 1, pos.0 + 1 < pos.1)] {
        let r = ui.add_enabled(all_shown && ok, egui::Button::new(label));
        let r = if all_shown { r } else { r.on_disabled_hover_text(tr("Xoá tìm kiếm để đổi thứ tự")) };
        if r.clicked() {
            ops.push(TreeOp::Shift(id.to_string(), by));
            ui.close();
        }
    }
}

/// Whether a tree node matches the sidebar search (`f` already lower case): a request by name,
/// URL or method; a folder or collection by its name or anything inside it.
fn node_matches(node: &Value, f: &str) -> bool {
    if f.is_empty() {
        return true;
    }
    let has = |k: &str| node[k].as_str().is_some_and(|s| s.to_lowercase().contains(f));
    match node["type"].as_str().unwrap_or("request") {
        "request" | "ws" => has("name") || has("url") || node["method"].as_str().is_some_and(|m| m.eq_ignore_ascii_case(f.trim())),
        _ => has("name") || node["items"].as_array().is_some_and(|a| a.iter().any(|it| node_matches(it, f))),
    }
}

fn find_node<'a>(items: &'a [Value], id: &str) -> Option<&'a Value> {
    for it in items {
        if it["id"] == id {
            return Some(it);
        }
        if let Some(n) = it["items"].as_array().and_then(|c| find_node(c, id)) {
            return Some(n);
        }
    }
    None
}

fn find_node_mut<'a>(items: &'a mut Value, id: &str) -> Option<&'a mut Value> {
    let arr = items.as_array_mut()?;
    for it in arr.iter_mut() {
        if it["id"] == id {
            return Some(it);
        }
        if it["items"].is_array() {
            if let Some(n) = find_node_mut(&mut it["items"], id) {
                return Some(n);
            }
        }
    }
    None
}

fn remove_node(items: &mut Value, id: &str) -> bool {
    let Some(arr) = items.as_array_mut() else { return false };
    if let Some(i) = arr.iter().position(|x| x["id"] == id) {
        arr.remove(i);
        return true;
    }
    arr.iter_mut().any(|it| it.get_mut("items").is_some_and(|c| remove_node(c, id)))
}

/// What a move or a settings change replaced or put there, so it can be taken back or done again.
#[derive(Clone, Debug, PartialEq)]
enum NodeState {
    /// In this folder (None: among the collections), at this index.
    Place { parent: Option<String>, index: usize },
    /// Null: the node had no such field.
    Settings { auth: Value, vars: Value },
}

/// A change of the tree that Relay has not confirmed.
struct TreeWrite {
    id: String,
    before: NodeState,
    after: NodeState,
}

impl NodeState {
    /// Brings a node into this state; false (and nothing changed) when that is not possible now.
    fn apply(&self, cols: &mut Value, id: &str) -> bool {
        match self {
            NodeState::Place { parent, index } => place_node(cols, id, parent.as_deref(), *index),
            NodeState::Settings { auth, vars } => {
                let Some(o) = find_node_mut(cols, id).and_then(Value::as_object_mut) else { return false };
                for (k, v) in [("auth", auth), ("variables", vars)] {
                    if v.is_null() {
                        o.remove(k);
                    } else {
                        o.insert(k.into(), v.clone());
                    }
                }
                true
            }
        }
    }
}

/// The settings a collection or folder has, as the editor shows them: a collection has nothing
/// above it to inherit from, and only its variables are used.
fn node_settings(node: &Value) -> (Value, Value) {
    let coll = node["type"] == "collection";
    let mut auth = Some(&node["auth"]).filter(|a| a.is_object()).cloned().unwrap_or(json!({}));
    if !auth["type"].is_string() || (coll && auth["type"] == "inherit") {
        auth["type"] = json!(if coll { "none" } else { "inherit" });
    }
    (auth, Some(&node["variables"]).filter(|v| coll && v.is_array()).cloned().unwrap_or(json!([])))
}

/// Where a node is now, as a `NodeState::Place`.
fn node_place(cols: &Value, id: &str) -> Option<NodeState> {
    fn walk(items: &Value, parent: Option<&str>, id: &str) -> Option<NodeState> {
        for (index, it) in items.as_array()?.iter().enumerate() {
            if it["id"] == id {
                return Some(NodeState::Place { parent: parent.map(str::to_string), index });
            }
            if let Some(x) = walk(&it["items"], Some(it["id"].as_str().unwrap_or("")), id) {
                return Some(x);
            }
        }
        None
    }
    walk(cols, None, id)
}

/// Puts a node into a folder (None: among the collections) at an index counted without the node
/// itself; one past the end is the end. Refused, with nothing changed, when a part is gone, for a
/// collection inside another one or a request outside, and into the node itself or anything in it.
fn place_node(cols: &mut Value, id: &str, parent: Option<&str>, index: usize) -> bool {
    let Some(list) = cols.as_array() else { return false };
    let Some(node) = find_node(list, id) else { return false };
    if (node["type"] == "collection") != parent.is_none() {
        return false;
    }
    if let Some(to) = parent {
        let mut inside = HashSet::new();
        subtree_ids(node, &mut inside);
        if to == id || inside.contains(to) || !find_node(list, to).is_some_and(|n| n["type"] == "collection" || n["type"] == "folder") {
            return false;
        }
    }
    let node = node.clone();
    // Built aside: the workspace changes only when every step worked.
    let mut next = cols.clone();
    // An id used twice (a workspace edited by hand): which one is meant is not known.
    if !remove_node(&mut next, id) || next.as_array().is_some_and(|a| find_node(a, id).is_some()) {
        return false;
    }
    let list = match parent {
        None => Some(&mut next),
        Some(to) => find_node_mut(&mut next, to).map(|n| &mut n["items"]),
    };
    let Some(list) = list else { return false };
    if !list.is_array() {
        *list = json!([]);
    }
    let Some(a) = list.as_array_mut() else { return false };
    a.insert(index.min(a.len()), node);
    *cols = next;
    true
}

/// Moves a request or folder to the end of another folder; false when it is there already.
fn move_node(cols: &mut Value, id: &str, target: &str) -> bool {
    match node_place(cols, id) {
        Some(NodeState::Place { parent: Some(from), .. }) if from != target => place_node(cols, id, Some(target), usize::MAX),
        _ => false,
    }
}

/// Moves a node past `by` neighbours, up (negative) or down; false when there are not so many.
fn shift_node(cols: &mut Value, id: &str, by: i32) -> bool {
    let Some(NodeState::Place { parent, index }) = node_place(cols, id) else { return false };
    let n = match parent.as_deref() {
        None => cols.as_array().map_or(0, Vec::len),
        Some(f) => cols.as_array().and_then(|c| find_node(c, f)).and_then(|f| f["items"].as_array()).map_or(0, Vec::len),
    };
    match index.checked_add_signed(by as isize).filter(|to| by != 0 && *to < n) {
        Some(to) => place_node(cols, id, parent.as_deref(), to),
        None => false,
    }
}

/// Copies an environment (new id, "<name> Copy") right after itself; returns the copy's id.
fn dup_env(envs: &mut Value, id: &str) -> Option<String> {
    let arr = envs.as_array_mut()?;
    let i = arr.iter().position(|e| e["id"] == id)?;
    let mut c = arr[i].clone();
    let new = new_id();
    c["id"] = json!(new);
    c["name"] = json!(format!("{} Copy", c["name"].as_str().unwrap_or("")));
    arr.insert(i + 1, c);
    Some(new)
}

/// The ids of everything inside a node (not the node's own).
fn subtree_ids(node: &Value, out: &mut HashSet<String>) {
    for it in node["items"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
        if let Some(id) = it["id"].as_str() {
            out.insert(id.to_string());
        }
        subtree_ids(it, out);
    }
}

/// Tabs of deleted requests: (unsaved ones that stay open unlinked, saved ones that close).
fn tabs_of_deleted(tabs: &[Tab], gone: &HashSet<String>) -> (Vec<u64>, Vec<u64>) {
    let hit = tabs.iter().filter(|t| t.id.as_ref().is_some_and(|i| gone.contains(i)));
    let (kept, close): (Vec<&Tab>, Vec<&Tab>) = hit.partition(|t| t.dirty);
    (kept.iter().map(|t| t.uid).collect(), close.iter().map(|t| t.uid).collect())
}

fn fresh_ids(v: &mut Value) {
    if v.get("id").is_some() {
        v["id"] = json!(new_id());
    }
    if let Some(a) = v.get_mut("items").and_then(Value::as_array_mut) {
        for x in a {
            fresh_ids(x);
        }
    }
}

/// Copies a node (with new ids) right after itself.
fn dup_node(items: &mut Value, id: &str) -> bool {
    let Some(arr) = items.as_array_mut() else { return false };
    if let Some(i) = arr.iter().position(|x| x["id"] == id) {
        let mut c = arr[i].clone();
        fresh_ids(&mut c);
        c["name"] = json!(format!("{} Copy", c["name"].as_str().unwrap_or("")));
        arr.insert(i + 1, c);
        return true;
    }
    arr.iter_mut().any(|it| it.get_mut("items").is_some_and(|c| dup_node(c, id)))
}

fn collect_requests(node: &Value, out: &mut Vec<Value>) {
    if node["type"].as_str().unwrap_or("request") == "request" {
        out.push(node.clone());
        return;
    }
    for it in node["items"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
        collect_requests(it, out);
    }
}

/// Collections and folders as (id, "Collection / Folder") for "Save to" and "Move to", without the
/// folder `skip` and what is inside it.
fn folder_list(node: &Value, prefix: &str, skip: Option<&str>, out: &mut Vec<(String, String)>) {
    let kind = node["type"].as_str().unwrap_or("request");
    if (kind != "collection" && kind != "folder") || (skip.is_some() && node["id"].as_str() == skip) {
        return;
    }
    let path = if prefix.is_empty() { node["name"].as_str().unwrap_or("").to_string() } else { format!("{prefix} / {}", node["name"].as_str().unwrap_or("")) };
    out.push((node["id"].as_str().unwrap_or("").to_string(), path.clone()));
    for it in node["items"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
        folder_list(it, &path, skip, out);
    }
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

/// A tab's request put into the workspace here by a save Relay has not confirmed.
#[derive(Clone, Debug, PartialEq)]
struct NodeWrite {
    uid: u64,
    id: String,
    /// The request as it was (None: a new one, put into `parent`).
    before: Option<Value>,
    wrote: Value,
    parent: Option<String>,
}

/// Adds a write; of a request already listed the first state stays the one to go back to.
fn note_write(list: &mut Vec<NodeWrite>, w: NodeWrite) {
    match list.iter_mut().find(|x| x.id == w.id) {
        Some(x) => (x.uid, x.wrote) = (w.uid, w.wrote),
        None => list.push(w),
    }
}

/// Puts an edited request in the place of the saved one; false when that is gone.
fn put_node(cols: &mut Value, uid: u64, id: &str, req: &Value, list: &mut Vec<NodeWrite>) -> bool {
    let before = cols.as_array().and_then(|c| find_node(c, id)).cloned();
    if before.is_none() || !replace_node(cols, id, req) {
        return false;
    }
    note_write(list, NodeWrite { uid, id: id.to_string(), before, wrote: req.clone(), parent: None });
    true
}

/// Puts a new request (with its id) at the end of a folder; false when the folder is gone.
fn add_node(cols: &mut Value, uid: u64, parent: &str, req: &Value, list: &mut Vec<NodeWrite>) -> bool {
    let Some(p) = find_node_mut(cols, parent) else { return false };
    if !p["items"].is_array() {
        p["items"] = json!([]);
    }
    p["items"].as_array_mut().unwrap().push(req.clone());
    note_write(list, NodeWrite { uid, id: req["id"].as_str().unwrap_or("").to_string(), before: None, wrote: req.clone(), parent: Some(parent.to_string()) });
    true
}

/// Takes the writes of a failed save out of the workspace: edited requests as they were, new ones
/// gone. A request deleted since stays deleted, one renamed in the tree since keeps that name.
fn undo_writes(cols: &mut Value, list: &[NodeWrite]) {
    for w in list {
        let Some(b) = &w.before else {
            remove_node(cols, &w.id);
            continue;
        };
        if let Some(n) = find_node_mut(cols, &w.id) {
            let renamed = Some(n["name"].clone()).filter(|x| *x != w.wrote["name"]);
            *n = b.clone();
            if let Some(name) = renamed {
                n["name"] = name;
            }
        }
    }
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

/// Marks a variable as secret inside the variables map (Postman's `type: "secret"`). The mark
/// is a key no `{{name}}` can spell, so sending ignores it.
const SECRET_MARK: &str = "\u{1}secret:";

/// Adds one scope's variables. Inside the scope the last enabled row of a name wins (what the
/// duplicate-name warning says; before, the first one did); an earlier scope still wins over a
/// later one. Names are trimmed, as `{{ name }}` is.
fn add_kv(map: &mut HashMap<String, String>, rows: &Value) {
    let mut scope: Vec<(&str, String, bool)> = vec![];
    let mut at: HashMap<&str, usize> = HashMap::new();
    for r in rows.as_array().map(Vec::as_slice).unwrap_or(&[]) {
        if r["enabled"].as_bool() == Some(false) {
            continue;
        }
        let Some(k) = r["key"].as_str().map(str::trim).filter(|k| !k.is_empty()) else { continue };
        // An imported number or boolean is sent as written, not as an empty value.
        let v = match &r["value"] {
            Value::String(s) => s.clone(),
            Value::Null => String::new(),
            o => o.to_string(),
        };
        let secret = r["type"].as_str() == Some("secret");
        match at.get(k) {
            Some(&i) => scope[i] = (k, v, secret),
            None => {
                at.insert(k, scope.len());
                scope.push((k, v, secret));
            }
        }
    }
    for (k, v, secret) in scope {
        if map.contains_key(k) {
            continue;
        }
        map.insert(k.to_string(), v);
        if secret {
            map.insert(format!("{SECRET_MARK}{k}"), String::new());
        }
    }
}

/// Whether `{{name}}` is a secret variable (shown as •••• on screen).
fn is_secret_var(vars: &HashMap<String, String>, name: &str) -> bool {
    vars.contains_key(&format!("{SECRET_MARK}{name}"))
}

/// Whether a request (or its auth) uses a secret variable.
fn uses_secret_vars(req: &Value, auth: &Value, vars: &HashMap<String, String>) -> bool {
    used_vars(&req.to_string()).iter().chain(used_vars(&auth.to_string()).iter()).any(|n| is_secret_var(vars, n))
}

/// Variables for a request (or folder) of the workspace.
fn variables(state: &Value, id: Option<&str>) -> HashMap<String, String> {
    let mut path = vec![];
    if let (Some(id), Some(cols)) = (id, state["collections"].as_array()) {
        if !path_to(cols, id, &mut path) {
            path.clear();
        }
    }
    variables_with(state, path.first().map_or(&Value::Null, |c| &c["variables"]))
}

/// Variables in Relay's order: environment, collection (these rows), globals.
fn variables_with(state: &Value, collection: &Value) -> HashMap<String, String> {
    let mut m = HashMap::new();
    if let Some(env) = state["environments"].as_array().and_then(|a| a.iter().find(|e| e["id"] == state["activeEnv"])) {
        add_kv(&mut m, &env["values"]);
    }
    add_kv(&mut m, collection);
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

/// Fills the `{{variables}}` for sending. A value may use other variables: the text is filled
/// again until nothing changes (a few times at most, for one that refers to itself). Values used
/// to be filled only once more and in random order, so three levels sent "{{x}}" now and then.
fn resolve(s: &str, vars: &HashMap<String, String>) -> String {
    let mut cur = s.to_string();
    for _ in 0..6 {
        let mut out = String::with_capacity(cur.len());
        let mut at = 0;
        for (a, b, name) in crate::apix::var_spans(&cur) {
            out.push_str(&cur[at..a]);
            match dynamic_var(&name).or_else(|| vars.get(&name).cloned()) {
                Some(v) => out.push_str(&v),
                None => out.push_str(&cur[a..b]),
            }
            at = b;
        }
        out.push_str(&cur[at..]);
        if out == cur {
            break;
        }
        cur = out;
    }
    cur
}

/// Puts values in a URL's `:name` parts. A part counts only at the start of a segment and as a
/// whole name (`:id` used to replace the start of `:idx` too); the longest name wins.
fn fill_path(url: &str, vals: &[(&str, String)]) -> String {
    let mut out = String::with_capacity(url.len());
    let mut rest = url;
    while let Some(i) = rest.find(':') {
        let (head, tail) = rest.split_at(i);
        out.push_str(head);
        let after = &tail[1..];
        let starts = out.ends_with(['/', '?', '&']);
        let hit = vals.iter().filter(|(k, _)| starts && !k.is_empty() && after.strip_prefix(k).is_some_and(|r| !r.starts_with(|c: char| c.is_alphanumeric() || c == '_' || c == '-'))).max_by_key(|(k, _)| k.len());
        match hit {
            Some((k, v)) => {
                out.push_str(v);
                rest = &after[k.len()..];
            }
            None => {
                out.push(':');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// A random number. The clock alone repeated: Windows' clock ticks every 100 ns, so two
/// `{{$guid}}` in one body came out equal and `{{$randomInt}}` was always a multiple of 100.
/// Each call hashes a counter with fresh random keys (std's RandomState), no extra crate.
fn rand_u64() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(N.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
    h.finish()
}

/// A version 4 UUID (random, RFC 4122 variant).
fn uuid_v4() -> String {
    let mut b = [0u8; 16];
    b[..8].copy_from_slice(&rand_u64().to_le_bytes());
    b[8..].copy_from_slice(&rand_u64().to_le_bytes());
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

/// Postman's generated variables, a new value each time: None when `name` is not one of them.
fn dynamic_var(name: &str) -> Option<String> {
    const ALNUM: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    Some(match name {
        "$guid" | "$randomUUID" => uuid_v4(),
        "$timestamp" => now.as_secs().to_string(),
        "$isoTimestamp" => chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        // 0 to 1000, as in Postman.
        "$randomInt" => (rand_u64() % 1001).to_string(),
        "$randomAlphaNumeric" => (ALNUM[(rand_u64() % ALNUM.len() as u64) as usize] as char).to_string(),
        "$randomBoolean" => (rand_u64() & 1 == 1).to_string(),
        // example.com is reserved for examples: test mail never reaches a real person.
        "$randomEmail" => format!("user{}@example.com", rand_u64() % 1_000_000),
        _ => return None,
    })
}

/// The generated variables: shown as known (accent) in the editors; any other {{$name}} is sent as written.
const DYNAMIC_VARS: [&str; 8] = ["$guid", "$randomUUID", "$timestamp", "$isoTimestamp", "$randomInt", "$randomAlphaNumeric", "$randomBoolean", "$randomEmail"];

/// What the request view asks the tool to do.
#[derive(Default)]
struct Out {
    send: bool,
    save: bool,
    code: bool,
    /// "Copy as" picked: the `gen_code` language.
    copy_as: Option<&'static str>,
    /// "Copy as cURL" with the variables filled in from the active environment.
    copy_filled: bool,
    /// "Open in its own window" clicked.
    popout: bool,
}

/// The URL box's id, so Ctrl+L can focus it.
fn url_box_id(uid: u64) -> egui::Id {
    egui::Id::NULL.with(("api-url-box", uid))
}

/// `{{name}}` in a text: defined ones take the accent, unknown ones red.
fn var_job(s: &str, vars: &HashMap<String, String>, p: &Palette, font: egui::FontId) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let plain = egui::TextFormat { font_id: font.clone(), color: p.fg, ..Default::default() };
    let mut rest = s;
    while let Some(i) = rest.find("{{") {
        job.append(&rest[..i], 0.0, plain.clone());
        let after = &rest[i + 2..];
        let Some(j) = after.find("}}") else {
            job.append(&rest[i..], 0.0, plain.clone());
            rest = "";
            break;
        };
        let name = after[..j].trim();
        let known = DYNAMIC_VARS.contains(&name) || vars.contains_key(name);
        let c = if known { p.accent } else { kit::bad_text(p) };
        job.append(&rest[i..i + j + 4], 0.0, egui::TextFormat { font_id: font.clone(), color: c, background: c.gamma_multiply(0.14), ..Default::default() });
        rest = &after[j + 2..];
    }
    job.append(rest, 0.0, plain);
    job.wrap.max_width = f32::INFINITY;
    job
}

/// Lists a text's `{{variables}}` with their values while the pointer rests on it.
fn vars_hover(resp: egui::Response, s: &str, vars: &HashMap<String, String>, p: &Palette) -> egui::Response {
    let used = used_vars(s);
    if used.is_empty() {
        return resp;
    }
    resp.on_hover_ui(|ui| {
        for n in &used {
            var_line(ui, p, n, vars);
        }
    })
}

/// `{{name}}` and its value, or that nothing defines it.
fn var_line(ui: &mut egui::Ui, p: &Palette, n: &str, vars: &HashMap<String, String>) {
    let v = if DYNAMIC_VARS.contains(&n) {
        Some(tr("(tạo khi gửi)").to_string())
    } else if is_secret_var(vars, n) && vars.contains_key(n) {
        Some(crate::i18n::t("•••• (biến bí mật)").to_string())
    } else { vars.get(n).map(|v| if v.chars().count() > 200 { format!("{}…", v.chars().take(200).collect::<String>()) } else { v.clone() }) };
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("{{{{{n}}}}}")).monospace().color(if v.is_some() { p.accent } else { kit::bad_text(p) }));
        ui.label(RichText::new(v.unwrap_or_else(|| tr("chưa có trong môi trường đang dùng, collection hay globals").into())).monospace().color(p.fg2));
    });
}

/// Colors the `{{variables}}` of an already colored text (JSON body): defined ones take the
/// accent, unknown ones red.
fn with_vars(job: egui::text::LayoutJob, vars: &HashMap<String, String>, p: &Palette) -> egui::text::LayoutJob {
    let spans = crate::apix::var_spans(&job.text);
    if spans.is_empty() {
        return job;
    }
    let mut out = egui::text::LayoutJob::default();
    for sec in &job.sections {
        let (a, b) = (sec.byte_range.start.0, sec.byte_range.end.0);
        let mut at = a;
        for (s0, s1, name) in &spans {
            let (x, y) = ((*s0).max(a), (*s1).min(b));
            if x >= y {
                continue;
            }
            if at < x {
                out.append(&job.text[at..x], 0.0, sec.format.clone());
            }
            let c = if DYNAMIC_VARS.contains(&name.as_str()) || vars.contains_key(name) { p.accent } else { kit::bad_text(p) };
            out.append(&job.text[x..y], 0.0, egui::TextFormat { color: c, background: c.gamma_multiply(0.14), ..sec.format.clone() });
            at = y;
        }
        if at < b {
            out.append(&job.text[at..b], 0.0, sec.format.clone());
        }
    }
    out
}

fn used_vars(s: &str) -> Vec<String> {
    let mut out = vec![];
    let mut rest = s;
    while let Some(i) = rest.find("{{") {
        let after = &rest[i + 2..];
        let Some(j) = after.find("}}") else { break };
        let n = after[..j].trim().to_string();
        if !out.contains(&n) {
            out.push(n);
        }
        rest = &after[j + 2..];
    }
    out
}

/// Fills the `{{variables}}` that are defined (nested ones too); generated (`{{$guid}}`) and
/// unknown ones stay as written, so a preview does not change on every frame.
#[cfg(test)]
fn fill_known(s: &str, vars: &HashMap<String, String>) -> String {
    fill_known_with(s, vars, false)
}

/// `fill_known`; with `mask`, secret variables show as •••• instead of their value.
fn fill_known_with(s: &str, vars: &HashMap<String, String>, mask: bool) -> String {
    let mut cur = s.to_string();
    for _ in 0..4 {
        let mut out = String::with_capacity(cur.len());
        let mut changed = false;
        let mut rest = cur.as_str();
        while let Some(i) = rest.find("{{") {
            out.push_str(&rest[..i]);
            let after = &rest[i + 2..];
            let Some(j) = after.find("}}") else {
                out.push_str(&rest[i..]);
                rest = "";
                break;
            };
            let name = after[..j].trim();
            match vars.get(name).filter(|_| !name.starts_with('$')) {
                Some(_) if mask && is_secret_var(vars, name) => {
                    out.push_str(crate::apix::MASK);
                    changed = true;
                }
                Some(v) => {
                    out.push_str(v);
                    changed = true;
                }
                None => out.push_str(&rest[i..i + j + 4]),
            }
            rest = &after[j + 2..];
        }
        out.push_str(rest);
        cur = out;
        if !changed {
            break;
        }
    }
    cur
}

/// The URL with its variables and :path variables filled in, when that differs from what is typed.
fn url_preview(req: &Value, vars: &HashMap<String, String>) -> Option<String> {
    url_preview_with(req, vars, false)
}

/// The filled URL; with `mask`, secret variables show as ••••.
fn url_preview_with(req: &Value, vars: &HashMap<String, String>, mask: bool) -> Option<String> {
    let raw = req["url"].as_str().unwrap_or("");
    if !raw.contains("{{") && !raw.contains("/:") {
        return None;
    }
    let mut url = fill_known_with(raw, vars, mask);
    // A part without a value yet stays as ":name".
    let vals: Vec<(&str, String)> = req["pathVars"].as_array().map(Vec::as_slice).unwrap_or(&[]).iter().filter_map(|pv| Some((pv["key"].as_str()?, fill_known_with(pv["value"].as_str().filter(|v| !v.is_empty())?, vars, mask)))).collect();
    url = fill_path(&url, &vals);
    (url != raw).then_some(url)
}

/// Keyboard shortcuts of the API client (label, keys).
fn shortcuts() -> [(&'static str, &'static str); 11] {
    use crate::i18n::t;
    [
        (t("Gửi request"), "Ctrl+Enter"),
        (t("Huỷ request đang gửi"), "Esc"),
        (t("Lưu vào Relay"), "Ctrl+S"),
        (t("Tab request mới"), "Ctrl+T"),
        (t("Đóng tab"), "Ctrl+W"),
        (t("Mở lại tab vừa đóng"), "Ctrl+Shift+T"),
        (t("Nhân bản tab"), "Ctrl+D"),
        (t("Tab kế / tab trước"), "Ctrl+Tab / Ctrl+Shift+Tab"),
        (t("Tab kế / tab trước"), "Ctrl+PageDown / Ctrl+PageUp"),
        (t("Đến ô URL"), "Ctrl+L"),
        (t("Tìm trong response: kết quả kế / trước"), "F3 / Shift+F3"),
    ]
}

fn shortcuts_ui(ui: &mut egui::Ui, p: &Palette) {
    ui.label(RichText::new(crate::i18n::t("Phím tắt")).family(crate::theme::semibold()).size(13.0));
    ui.add_space(4.0);
    egui::Grid::new("api-shortcuts").num_columns(2).spacing([18.0, 5.0]).show(ui, |ui| {
        for (label, keys) in shortcuts() {
            ui.label(RichText::new(label).size(12.5).color(p.fg2));
            ui.label(RichText::new(keys).monospace().size(12.0).color(p.fg));
            ui.end_row();
        }
    });
}

/// `[name, value]` header pairs as "Name: value" lines; with `mask`, credentials show as ••••.
fn header_lines(headers: &Value, mask: bool) -> String {
    headers
        .as_array()
        .map(|a| {
            a.iter()
                .map(|h| {
                    let (k, v) = (h[0].as_str().unwrap_or(""), h[1].as_str().unwrap_or(""));
                    let v = if mask && (crate::apix::is_secret_header(k) || crate::apix::is_secret_key(k)) { crate::apix::mask_secret(v) } else { v.to_string() };
                    format!("{k}: {v}")
                })
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

/// A request as sent and its answer: headers and bodies, each with a copy button (console, runner).
fn exchange_ui(ui: &mut egui::Ui, p: &Palette, spec: &Value, response: Result<&Value, &str>, mask: bool) {
    let mut sections: Vec<(&str, String)> = vec![(tr("Header của request"), header_lines(&spec["headers"], mask))];
    let start = |v: &Value| v["body"].as_str().unwrap_or("").chars().take(4000).collect::<String>();
    let body = start(spec);
    if !body.is_empty() {
        sections.push((tr("Body của request"), body));
    }
    match response {
        Ok(v) => {
            sections.push((tr("Header của phản hồi"), header_lines(&v["headers"], mask)));
            sections.push((tr("Body của phản hồi"), start(v)));
        }
        Err(err) => sections.push((tr("Lỗi"), err.to_string())),
    }
    for (k, (t, s)) in sections.into_iter().filter(|x| !x.1.is_empty()).enumerate() {
        ui.horizontal(|ui| {
            ui.label(RichText::new(t).size(11.0).family(crate::theme::semibold()).color(p.fg3));
            // Copies what shows (credentials stay hidden while masked).
            if !s.is_empty() && ui.push_id(k, |ui| kit::icon_btn(ui, p, "copy", tr("Chép phần này"))).inner.clicked() {
                ui.ctx().copy_text(s.clone());
            }
        });
        ui.add(egui::Label::new(RichText::new(s).monospace().size(11.5)).wrap());
        ui.add_space(4.0);
    }
}

/// A URL for the console; with `mask`, a password before the host and secret query values hidden.
fn console_url(url: &str, mask: bool) -> String {
    if mask {
        crate::apix::mask_query(&crate::apix::mask_userinfo(url), "")
    } else {
        url.to_string()
    }
}

/// History filter by result: 0 all, 1 2xx, 2 4xx, 3 5xx, 4 errors (no HTTP status).
fn hist_status_match(status: &str, class: u8) -> bool {
    let code = status.trim().parse::<u64>().ok().filter(|c| (100..600).contains(c));
    match class {
        1 => code.is_some_and(|c| (200..300).contains(&c)),
        2 => code.is_some_and(|c| (400..500).contains(&c)),
        3 => code.is_some_and(|c| c >= 500),
        4 => code.is_none(),
        _ => true,
    }
}

/// Response headers whose name or value contains `filter` (any case).
fn filter_headers(r: &Value, filter: &str) -> Vec<(String, String)> {
    let f = filter.trim().to_lowercase();
    r["headers"]
        .as_array()
        .map(|a| a.iter().map(|h| (h[0].as_str().unwrap_or("").to_string(), h[1].as_str().unwrap_or("").to_string())).filter(|(k, v)| f.is_empty() || k.to_lowercase().contains(&f) || v.to_lowercase().contains(&f)).collect())
        .unwrap_or_default()
}

/// A Rust string literal (UTF-8 kept readable).
fn rust_str(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if c.is_control() => o.push_str(&format!("\\u{{{:x}}}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// "Collection / Folder /" before a request's name; long names are cut (full name on hover) so
/// a deep folder does not push the name and buttons out of the row.
fn crumbs_ui(ui: &mut egui::Ui, p: &Palette, crumbs: &[String]) {
    // A split pane has room for the name and the buttons only.
    if ui.available_width() < 440.0 {
        return;
    }
    // The name and the buttons keep their room: deep folders give way ("… / last").
    let room = ((ui.available_width() - 400.0) / 7.5).max(0.0) as usize;
    let shown = crumb_labels(crumbs, room);
    let cut = shown.as_slice() != crumbs;
    for c in &shown {
        let r = ui.label(RichText::new(c).size(13.0).color(p.fg3));
        if cut {
            r.on_hover_text(crumbs.join(" / "));
        }
        ui.label(RichText::new("/").size(13.0).color(p.fg3));
    }
}

/// The breadcrumb folders cut to about `room` characters: shorter names first, then only the
/// last folder after "…".
fn crumb_labels(crumbs: &[String], room: usize) -> Vec<String> {
    for n in [24, 16, 10] {
        let v: Vec<String> = crumbs.iter().map(|c| short(c, n)).collect();
        if v.iter().map(|c| c.chars().count() + 3).sum::<usize>() <= room {
            return v;
        }
    }
    match crumbs {
        [] => vec![],
        [one] => vec![short(one, 10)],
        [.., last] => vec!["…".into(), short(last, 10)],
    }
}

/// A row 30 px high from the start: everything in it is centred on the same line. A plain
/// `horizontal` starts at 26 px, so labels drawn before a 30 px button sat 2–4 px above it.
fn row30<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 30.0), egui::Layout::left_to_right(egui::Align::Center), add).inner
}

/// A label `w` wide with its text at the left (add_sized centres it, so a column of labels had
/// ragged edges on both sides), cut with "…".
fn left_label(ui: &mut egui::Ui, text: RichText, w: f32, h: f32) -> egui::Response {
    ui.allocate_ui_with_layout(egui::vec2(w, h), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_min_width(w);
        ui.add(egui::Label::new(text).truncate())
    })
    .inner
}

/// A small coloured tag painted at its own size: a Frame in a row stretches to the row height.
fn tag(ui: &mut egui::Ui, text: &str, size: f32, h: f32, color: Color32) -> egui::Response {
    let font = egui::FontId::new(size, crate::theme::semibold());
    let g = ui.fonts_mut(|f| f.layout_no_wrap(text.to_string(), font, color));
    let (r, resp) = ui.allocate_exact_size(egui::vec2(g.size().x + 12.0, h), egui::Sense::hover());
    ui.painter().rect_filled(r, 5.0, color.gamma_multiply(0.15));
    ui.painter().galley(r.center() - g.size() / 2.0, g, color);
    resp
}

/// One line of a pick list: text at the left, the picked one on the accent shade.
fn pick_row(ui: &mut egui::Ui, p: &Palette, text: &str, on: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 28.0), egui::Sense::click());
    if on {
        ui.painter().rect_filled(r, 6.0, crate::kit::accent_bg(p));
    } else if resp.hovered() || resp.has_focus() {
        ui.painter().rect_filled(r, 6.0, p.bg3);
    }
    let shown = kit::elide(ui, text, r.width() - 20.0, 13.0);
    ui.painter().text(egui::pos2(r.left() + 10.0, r.center().y), egui::Align2::LEFT_CENTER, &shown, egui::FontId::proportional(13.0), if on { p.accent } else { p.fg });
    if shown != text { resp.on_hover_text(text) } else { resp }
}

/// Width of the environment picker for the room right of the header's buttons.
fn env_combo_w(avail: f32) -> f32 {
    if avail < 520.0 { 140.0 } else { 190.0 }
}

/// The header's search box: (space before it, its width), clear of the `env_w` px picker.
fn header_search(avail: f32, env_w: f32) -> (f32, f32) {
    let w = (avail * 0.4).min(380.0).min(avail - env_w - 20.0).max(80.0);
    (((avail - w) / 2.0 - 220.0).min(avail - env_w - w - 12.0).max(8.0), w)
}

/// The left edge of each column of the key/value table (enable box, key, value, description,
/// delete) and, last, its right edge.
fn kv_columns(w: f32) -> [f32; 6] {
    let rest = w - 60.0;
    let kw = (rest * 0.3).max(110.0);
    let vw = (rest * 0.4).max(140.0);
    let dw = (rest - kw - vw).max(60.0);
    let d = 30.0 + kw + vw;
    [0.0, 30.0, 30.0 + kw, d, d + dw, d + dw + 30.0]
}

/// Columns of the Tests tab for `avail` px: (source, path, operator, expected).
fn test_columns(avail: f32) -> (f32, f32, f32, f32) {
    let src = (avail * 0.24).clamp(96.0, 184.0);
    let op = (avail * 0.18).clamp(84.0, 130.0);
    // The enable box, the delete button and five 8 px gaps.
    let rest = (avail - src - op - 24.0 - 24.0 - 40.0 - 8.0).max(120.0);
    (src, (rest * 0.52).min(340.0), op, (rest * 0.48).min(300.0))
}

/// Whether a line is too long to lay out on one row: such a body (minified JSON) wraps anyway,
/// as a row is drawn whole even when a small part of it shows.
fn has_huge_line(s: &str) -> bool {
    s.len() > 4000 && s.split('\n').any(|l| l.len() > 4000)
}

/// The method as the sidebar shows it, short enough for its column.
fn short_method(m: &str) -> &str {
    match m {
        "DELETE" => "DEL",
        "OPTIONS" => "OPT",
        m => m,
    }
}

/// The whole text on hover when a box is too narrow to show it.
fn cut_tip(r: egui::Response, text: &str, font: egui::FontId) -> egui::Response {
    let w = r.ctx.fonts_mut(|f| f.layout_no_wrap(text.to_string(), font, Color32::WHITE).size().x);
    if w > r.rect.width() { r.on_hover_text(text) } else { r }
}

/// How many leading tabs of these widths fit in `avail` px beside a 36 px "…" button (at least one),
/// or all of them when they fit without it.
fn tabs_shown(widths: &[f32], avail: f32) -> usize {
    if widths.iter().sum::<f32>() + 6.0 <= avail {
        return widths.len();
    }
    let mut left = avail - 6.0 - 36.0;
    widths.iter().take_while(|w| { left -= **w; left >= 0.0 }).count().max(1).min(widths.len())
}

/// kit::tabs in `avail` px: the tabs that do not fit are in a "…" menu, and the picked one always
/// shows. (A second row of tabs left a split pane no height for the response.)
fn tabs_fit<T: PartialEq + Copy>(ui: &mut egui::Ui, p: &Palette, value: &mut T, items: &[(T, &str)], avail: f32) {
    let font = egui::FontId::new(13.0, crate::theme::semibold());
    let widths: Vec<f32> = items.iter().map(|(_, l)| ui.fonts_mut(|f| f.layout_no_wrap(l.to_string(), font.clone(), p.fg).size().x) + 26.0).collect();
    let mut n = tabs_shown(&widths, avail);
    if n == items.len() {
        kit::tabs(ui, p, value, items);
        return;
    }
    let on = items.iter().position(|x| x.0 == *value).unwrap_or(0);
    // The picked tab takes the place of the last ones that fit.
    let mut shown: Vec<usize> = (0..n).collect();
    if on >= n {
        while n > 0 && widths[..n].iter().sum::<f32>() + widths[on] + 42.0 > avail {
            n -= 1;
        }
        shown.truncate(n);
        shown.push(on);
    }
    ui.allocate_ui_with_layout(egui::vec2(avail, 32.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        let part: Vec<(T, &str)> = shown.iter().map(|&i| items[i]).collect();
        kit::tabs(ui, p, value, &part);
        let more = kit::icon_btn(ui, p, "more", tr("Các tab khác"));
        egui::Popup::menu(&more).show(|ui| {
            for (i, (v, l)) in items.iter().enumerate() {
                if !shown.contains(&i) && ui.button(*l).clicked() {
                    *value = *v;
                    ui.close();
                }
            }
        });
    });
}

fn section_label(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.label(RichText::new(text).size(11.5).family(crate::theme::semibold()).color(p.fg3));
}

/// Editor + response for one tab.
fn request_ui(ui: &mut egui::Ui, p: &Palette, t: &mut Tab, vars: &HashMap<String, String>, spec: &Value, crumbs: &[String], hist: &[crate::apix::Hist], out: &mut Out) {
    let before = t.req.clone();
    // Title row: breadcrumb and name, then Save / code / cURL.
    row30(ui, |ui| {
        crumbs_ui(ui, p, crumbs);
        // "Save ●" says it too: a split pane keeps the room for the name.
        if crumbs.is_empty() && t.id.is_none() && ui.available_width() >= 440.0 {
            ui.label(RichText::new(tr("Chưa lưu")).size(13.0).color(p.fg3));
            ui.label(RichText::new("/").size(13.0).color(p.fg3));
        }
        let mut name = t.req["name"].as_str().unwrap_or("").to_string();
        // Room for Save and the five icon buttons on the right, so they never sit on the name.
        let nr = ui.add(egui::TextEdit::singleline(&mut name).font(egui::FontId::new(15.0, crate::theme::semibold())).frame(egui::Frame::NONE).align(egui::Align2::LEFT_CENTER).min_size(egui::vec2(0.0, 28.0)).desired_width((ui.available_width() - 270.0).max(60.0)));
        if cut_tip(nr, &name, egui::FontId::new(15.0, crate::theme::semibold())).changed() {
            t.req["name"] = json!(name);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let label = if t.dirty || t.id.is_none() { tr("Lưu ●") } else { tr("Lưu") };
            if kit::btn(ui, p, "save", label).on_hover_text(tr("Ctrl+S: lưu vào Relay")).clicked() {
                out.save = true;
            }
            if !t.popped && kit::icon_btn(ui, p, "external", tr("Mở trong cửa sổ riêng")).clicked() {
                out.popout = true;
            }
            if kit::icon_btn(ui, p, "brackets", tr("Đoạn code (cURL, fetch, Python, Go…)")).clicked() {
                out.code = true;
            }
            let copy = kit::icon_btn(ui, p, "copy", tr("Sao chép dạng cURL, fetch, Python hoặc PowerShell"));
            egui::Popup::menu(&copy).show(|ui| {
                ui.label(RichText::new(tr("Sao chép dạng")).size(11.5).color(p.fg3));
                for (label, lang) in COPY_AS {
                    if ui.button(label).clicked() {
                        out.copy_as = Some(lang);
                        ui.close();
                    }
                }
                ui.separator();
                ui.label(RichText::new(tr("Kèm auth của thư mục hoặc collection; các {{biến}} giữ nguyên")).size(11.0).color(p.fg3));
                ui.separator();
                if ui.button(crate::i18n::t("cURL (đã điền biến)")).on_hover_text(crate::i18n::t("Giá trị lấy từ môi trường đang dùng, collection và globals")).clicked() {
                    out.copy_filled = true;
                    ui.close();
                }
            });
            let keys = kit::icon_btn(ui, p, "keyboard", crate::i18n::t("Phím tắt"));
            egui::Popup::menu(&keys).show(|ui| shortcuts_ui(ui, p));
            if kit::icon_btn(ui, p, "import", tr("Nhập một lệnh curl (cũng có thể dán thẳng vào ô URL)")).clicked() {
                t.curl_paste = Some(String::new());
            }
        });
    });
    ui.add_space(6.0);
    // URL bar: method and URL in one box, then Send.
    ui.horizontal(|ui| {
        let send_w = if ui.available_width() < 440.0 { 76.0 } else { 104.0 };
        let bar_w = ui.available_width() - send_w - ui.spacing().item_spacing.x;
        egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, crate::theme::border2(p))).corner_radius(8).inner_margin(egui::Margin::symmetric(4, 1)).show(ui, |ui| {
            ui.set_width(bar_w - 10.0);
            ui.horizontal(|ui| {
                let m = t.req["method"].as_str().unwrap_or("GET").to_string();
                ui.scope(|ui| {
                    // No box of its own inside the bar's box; a shade on hover.
                    let w = &mut ui.visuals_mut().widgets;
                    for v in [&mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
                        v.bg_stroke = Stroke::NONE;
                    }
                    w.inactive.weak_bg_fill = Color32::TRANSPARENT;
                    w.inactive.bg_fill = Color32::TRANSPARENT;
                    egui::ComboBox::from_id_salt("method").selected_text(RichText::new(&m).family(crate::theme::bold()).color(method_color(&m, p))).width(92.0).show_ui(ui, |ui| {
                        for x in METHODS {
                            if ui.selectable_label(m == x, RichText::new(x).family(crate::theme::semibold()).color(method_color(x, p))).clicked() {
                                t.req["method"] = json!(x);
                            }
                        }
                    });
                });
                let (sep, _) = ui.allocate_exact_size(egui::vec2(9.0, 24.0), egui::Sense::hover());
                ui.painter().vline(sep.center().x, sep.y_range(), Stroke::new(1.0, p.border));
                let mut url = t.req["url"].as_str().unwrap_or("").to_string();
                let mut lay = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, _w: f32| {
                    let job = var_job(buf.as_str(), vars, p, egui::FontId::monospace(13.0));
                    ui.fonts_mut(|f| f.layout_job(job))
                };
                let r = ui.add(egui::TextEdit::singleline(&mut url).id(url_box_id(t.uid)).frame(egui::Frame::NONE).align(egui::Align2::LEFT_CENTER).min_size(egui::vec2(0.0, 26.0)).hint_text(tr("Nhập URL hoặc dán cURL")).desired_width(ui.available_width()).layouter(&mut lay));
                let r = vars_hover(r, &url, vars, p);
                if r.changed() {
                    // Only a pasted command is read as cURL: typing "curl h…" by hand used to be
                    // read at every key (the URL became "h"), and "curl " could not be typed at all.
                    let pasted = ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Paste(_))));
                    if pasted && is_curl_text(&url) {
                        match apply_curl(&mut t.req, &url) {
                            Ok(()) => kit::toast(ui.ctx(), kit::Kind::Ok, tr("Đã nhập lệnh curl")),
                            Err(e) => kit::toast(ui.ctx(), kit::Kind::Error, tf(format!("Không đọc được lệnh curl: {e}"))),
                        }
                    } else {
                        t.req["url"] = json!(url);
                        sync_params_from_url(&mut t.req);
                    }
                }
                if r.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    out.send = true;
                }
            });
        });
        // While a request is on its way the button stops it (as in Postman).
        if t.sending.is_some() {
            if ui.add(kit::primary(tr("Huỷ"), p).min_size(egui::vec2(send_w, 30.0))).on_hover_text(tr("Dừng request đang gửi (Esc)")).clicked() {
                t.cancel_send();
            }
        } else {
            let blocked = send_blocked(&t.req);
            let b = kit::primary(tr("Gửi"), p).min_size(egui::vec2(send_w, 30.0));
            let r = ui.add_enabled(blocked.is_none(), b).on_hover_text("Ctrl+Enter");
            if let Some(why) = blocked {
                r.clone().on_disabled_hover_text(why);
            }
            if r.clicked() {
                out.send = true;
            }
        }
    });
    curl_modal(ui, p, t);
    if let (Some(filled), Some(shown)) = (url_preview(&t.req, vars), url_preview_with(&t.req, vars, true)) {
        let secret = filled != shown;
        let r = ui.add(egui::Label::new(RichText::new(format!("→ {shown}")).monospace().size(11.5).color(p.fg3)).truncate().sense(egui::Sense::click()));
        if r.on_hover_text(crate::i18n::t("URL sau khi điền biến · bấm để sao chép")).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            ui.ctx().copy_text(filled);
            let msg = if secret { crate::i18n::t("Đã sao chép URL đã điền biến (gồm giá trị bí mật)") } else { crate::i18n::t("Đã sao chép URL đã điền biến") };
            kit::toast(ui.ctx(), kit::Kind::Ok, msg);
        }
    }
    let unknown = crate::apix::unresolved_vars(spec);
    if !unknown.is_empty() {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            crate::icons::show(ui, "alert", 12.0, kit::warn_text(p));
            ui.label(RichText::new(tf(format!("Chưa định nghĩa: {}", unknown.iter().map(|n| format!("{{{{{n}}}}}")).collect::<Vec<_>>().join(", ")))).monospace().size(12.0).color(kit::warn_text(p)));
            ui.label(RichText::new(tr("· gửi nguyên văn; hãy thêm chúng vào môi trường đang dùng, biến của collection hoặc globals")).size(11.5).color(p.fg3));
        });
    }
    if ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Enter)) && t.sending.is_none() {
        out.send = true;
    }
    ui.add_space(2.0);
    let total_h = ui.available_height();
    // Request tabs with counts.
    let count = |v: &Value| v.as_array().map(|a| a.iter().filter(|x| x["enabled"].as_bool() != Some(false) && x["key"].as_str().is_some_and(|s| !s.is_empty())).count()).unwrap_or(0);
    let (np, nh) = (count(&t.req["params"]), count(&t.req["headers"]));
    let auto_h = spec["headers"].as_array().map_or(0, |a| a.len().saturating_sub(nh)) + 1;
    let nt = t.req["assertions"].as_array().map_or(0, Vec::len);
    let nv = t.req["captures"].as_array().map_or(0, Vec::len);
    let body_mode = t.req["body"]["mode"].as_str().unwrap_or("none").to_string();
    let auth_ty = t.req["auth"]["type"].as_str().unwrap_or("inherit").to_string();
    let labels = [
        if np > 0 { format!("Params ({np})") } else { "Params".into() },
        if auth_ty == "none" || auth_ty == "inherit" { "Authorization".to_string() } else { "Authorization ●".to_string() },
        format!("Headers ({})", nh + auto_h),
        if body_mode == "none" { "Body".to_string() } else { "Body ●".to_string() },
        if nt > 0 { format!("Tests ({nt})") } else { "Tests".into() },
        if nv > 0 { tf(format!("Đặt biến ({nv})")) } else { tr("Đặt biến").into() },
        // The dot: there is a description to read.
        if t.req["description"].as_str().is_some_and(|d| !d.trim().is_empty()) { format!("{} ●", tr("Cài đặt")) } else { tr("Cài đặt").to_string() },
    ];
    ui.push_id("req-tabs", |ui| {
        tabs_fit(ui, p, &mut t.req_tab, &[(ReqTab::Params, &labels[0]), (ReqTab::Auth, &labels[1]), (ReqTab::Headers, &labels[2]), (ReqTab::Body, &labels[3]), (ReqTab::Tests, &labels[4]), (ReqTab::Vars, &labels[5]), (ReqTab::Settings, &labels[6])], ui.available_width());
    });
    let line_y = ui.cursor().top();
    ui.painter().hline(ui.max_rect().x_range(), line_y, Stroke::new(1.0, p.border));
    ui.add_space(8.0);
    // In a short window (or with the console open) the editor gives way, so the response's
    // status line stays in view.
    let req_h = (total_h * t.split).max(120.0_f32.min(total_h * 0.45));
    let w = ui.available_width();
    let mut token = t.token_req.take();
    ui.allocate_ui(egui::vec2(w, req_h), |ui| {
        egui::ScrollArea::vertical().id_salt("req-part").auto_shrink(false).show(ui, |ui| match t.req_tab {
            ReqTab::Params => {
                section_label(ui, p, "Query Params");
                if kv_table(ui, p, &mut t.req["params"], "params", false, &mut t.bulk, ("Key", "Value"), Some(vars)) {
                    sync_url_from_params(&mut t.req);
                }
                let url = t.req["url"].as_str().unwrap_or("").to_string();
                let path_keys: Vec<String> = url.split(['/', '?', '&']).filter_map(|s| s.strip_prefix(':')).filter(|s| !s.is_empty()).map(str::to_string).collect();
                if !path_keys.is_empty() {
                    ui.add_space(10.0);
                    section_label(ui, p, tr("Biến đường dẫn"));
                    let mut pv: Vec<Value> = t.req["pathVars"].as_array().cloned().unwrap_or_default();
                    pv.retain(|x| path_keys.iter().any(|k| x["key"] == k.as_str()));
                    for k in &path_keys {
                        if !pv.iter().any(|x| x["key"] == k.as_str()) {
                            pv.push(json!({ "key": k, "value": "", "enabled": true }));
                        }
                    }
                    let mut v = json!(pv);
                    let mut none = None;
                    kv_table(ui, p, &mut v, "pathvars", false, &mut none, ("Key", "Value"), Some(vars));
                    t.req["pathVars"] = v;
                }
            }
            ReqTab::Headers => {
                let auto: Vec<(String, String)> = spec["headers"].as_array().map(|a| a.iter().filter_map(|h| Some((h[0].as_str()?.to_string(), h[1].as_str()?.to_string()))).filter(|(k, _)| !t.req["headers"].as_array().is_some_and(|hs| hs.iter().any(|x| x["enabled"].as_bool() != Some(false) && x["key"].as_str().is_some_and(|y| y.eq_ignore_ascii_case(k))))).collect()).unwrap_or_default();
                egui::CollapsingHeader::new(RichText::new(tf(format!("{} header tự sinh", auto.len() + 1))).size(12.0).color(p.fg3)).id_salt("auto-h").show(ui, |ui| {
                    egui::Grid::new("auto-h-grid").num_columns(2).spacing([16.0, 3.0]).show(ui, |ui| {
                        for (k, v) in auto.iter().chain(std::iter::once(&("User-Agent".to_string(), "DevSuite".to_string()))) {
                            ui.label(RichText::new(k).monospace().color(p.fg2));
                            // Credentials never show here (an API key's header may have any name).
                            let secret = crate::apix::is_secret_header(k) || crate::apix::is_secret_key(k) || t.req["auth"]["apikey"]["key"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(k));
                            let v = if secret { crate::apix::mask_secret(v) } else { v.clone() };
                            ui.add(egui::Label::new(RichText::new(&v).monospace().color(p.fg3)).truncate()).on_hover_text(if secret { tr("Giá trị bí mật được ẩn") } else { v.as_str() });
                            ui.end_row();
                        }
                    });
                    ui.label(RichText::new(tr("Thêm từ Body, Authorization và trình gửi. Header bạn tự thêm cùng tên sẽ được dùng thay.")).size(11.5).color(p.fg3));
                });
                ui.add_space(4.0);
                kv_table(ui, p, &mut t.req["headers"], "headers", false, &mut t.bulk, ("Key", "Value"), Some(vars));
            }
            ReqTab::Body => body_ui(ui, p, &mut t.req["body"], &mut t.bulk, vars),
            ReqTab::Auth => auth_ui(ui, p, &mut t.req["auth"], vars, &mut token, "request"),
            ReqTab::Tests => tests_ui(ui, p, &mut t.req),
            ReqTab::Vars => captures_ui(ui, p, &mut t.req),
            ReqTab::Settings => settings_ui(ui, p, &mut t.req),
        });
    });
    if token.is_some() {
        t.token_req = token;
    }
    // Drag handle between request and response.
    let (hr, hresp) = ui.allocate_exact_size(egui::vec2(w, 10.0), egui::Sense::drag());
    let hot = hresp.hovered() || hresp.dragged();
    ui.painter().hline(hr.x_range(), hr.center().y, Stroke::new(1.0, if hot { p.accent } else { p.border }));
    ui.painter().rect_filled(egui::Rect::from_center_size(hr.center(), egui::vec2(36.0, 4.0)), 2.0, if hot { p.accent } else { p.border });
    if hot {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
    }
    if hresp.dragged() {
        t.split = (t.split + hresp.drag_delta().y / total_h.max(1.0)).clamp(0.12, 0.8);
    }
    // Opening a tab fills in empty lists and defaults: that is not an edit.
    if t.req != before && !same_req(&t.req, &before) {
        t.dirty = true;
    }
    // Response.
    if let Some(e) = t.error.clone() {
        error_ui(ui, p, t, &e, out);
        return;
    }
    if t.sending.is_some() {
        let waited = t.sent_at.map_or(0.0, |at| at.elapsed().as_secs_f64());
        let timeout = t.spec.as_ref().and_then(|s| s["timeout"].as_u64()).unwrap_or(60_000);
        let text = tf(format!("Đang gửi request… {}", wait_label(waited)));
        if ui.available_height() < 260.0 {
            // The whole card is about 190 px: in a short pane it pushed Cancel out of view.
            ui.add_space(10.0);
            kit::centered_row(ui, |ui| {
                kit::spinner(ui, 14.0, p.accent);
                ui.label(RichText::new(&text).color(p.fg2));
            });
            ui.add_space(4.0);
        } else {
            kit::loading(ui, p, &text);
        }
        ui.vertical_centered(|ui| {
            ui.label(RichText::new(tf(format!("Hết giờ chờ sau {} (tab Cài đặt)", wait_label(timeout as f64 / 1000.0)))).size(11.5).color(p.fg3));
            ui.add_space(8.0);
            if kit::btn(ui, p, "stop", tr("Huỷ")).on_hover_text("Esc").clicked() {
                t.cancel_send();
            }
        });
        return;
    }
    match t.response.take() {
        Some(r) => {
            response_ui(ui, p, t, &r, hist);
            t.response = Some(r);
        }
        None => {
            // In a short pane the picture goes first, not the sentence under it.
            let tall = ui.available_height() >= 150.0;
            ui.add_space(if tall { 24.0 } else { 8.0 });
            ui.vertical_centered(|ui| {
                if tall {
                    let (r, _) = ui.allocate_exact_size(egui::vec2(56.0, 56.0), egui::Sense::hover());
                    ui.painter().rect_filled(r, 14.0, p.bg2);
                    crate::icons::paint(ui, r, "push", 26.0, p.fg3);
                    ui.add_space(8.0);
                }
                ui.label(RichText::new(tr("Phản hồi")).family(crate::theme::semibold()).color(p.fg2));
                ui.label(RichText::new(tr("Nhập URL rồi bấm Gửi để nhận phản hồi")).size(12.0).color(p.fg3));
            });
        }
    }
}

fn curl_modal(ui: &mut egui::Ui, p: &Palette, t: &mut Tab) {
    if t.curl_paste.is_none() {
        return;
    }
    let mut close = false;
    let mut import = false;
    egui::Modal::new(egui::Id::NULL.with("curl-import"))
        .frame(egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18))
        .show(ui.ctx(), |ui| {
            ui.set_width(560.0);
            ui.label(RichText::new(tr("Nhập cURL")).family(crate::theme::semibold()).size(15.0));
            ui.label(RichText::new(tr("Dán một lệnh curl (kiểu bash, cmd hoặc PowerShell). Nó thay phương thức, URL, header, body và auth của tab này.")).size(12.0).color(p.fg2));
            ui.add_space(6.0);
            if let Some(text) = t.curl_paste.as_mut() {
                let r = ui.add(egui::TextEdit::multiline(text).font(egui::TextStyle::Monospace).desired_rows(8).desired_width(f32::INFINITY).hint_text("curl -X POST 'https://api.example.com/items' -H 'Content-Type: application/json' --data-raw '{\"a\":1}'"));
                if text.is_empty() {
                    r.request_focus();
                }
                // What Import would fill in, read as you type.
                if !text.trim().is_empty() {
                    let mut probe = t.req.clone();
                    ui.add_space(4.0);
                    match apply_curl(&mut probe, text) {
                        Ok(()) => {
                            ui.horizontal_wrapped(|ui| {
                                let m = probe["method"].as_str().unwrap_or("GET").to_string();
                                ui.label(RichText::new(&m).family(crate::theme::bold()).size(12.0).color(method_color(&m, p)));
                                ui.add(egui::Label::new(RichText::new(short(probe["url"].as_str().unwrap_or(""), 90)).monospace().size(12.0)).truncate());
                            });
                            ui.label(RichText::new(curl_summary(&probe)).size(11.5).color(p.fg3));
                        }
                        Err(e) => {
                            ui.label(RichText::new(tf(format!("Chưa đọc được: {e}"))).size(11.5).color(kit::warn_text(p)));
                        }
                    }
                }
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let ready = t.curl_paste.as_deref().is_some_and(|s| !s.trim().is_empty());
                    import = ui.add_enabled(ready, |ui: &mut egui::Ui| kit::primary_btn(ui, p, "import", tr("Nhập"))).clicked();
                    close = kit::btn(ui, p, "", tr("Huỷ")).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape));
                });
            });
        });
    if import {
        let text = t.curl_paste.take().unwrap_or_default();
        match apply_curl(&mut t.req, &text) {
            Ok(()) => kit::toast(ui.ctx(), kit::Kind::Ok, tr("Đã nhập lệnh curl")),
            Err(e) => {
                kit::toast(ui.ctx(), kit::Kind::Error, tf(format!("Không đọc được lệnh curl: {e}")));
                t.curl_paste = Some(text);
            }
        }
    } else if close {
        t.curl_paste = None;
    }
}

fn parse_cookies(r: &Value) -> Vec<Vec<String>> {
    let mut out = vec![];
    for h in r["headers"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
        if !h[0].as_str().unwrap_or("").eq_ignore_ascii_case("set-cookie") {
            continue;
        }
        let s = h[1].as_str().unwrap_or("");
        let mut parts = s.split(';').map(str::trim);
        let (name, value) = parts.next().and_then(|kv| kv.split_once('=')).unwrap_or((s, ""));
        let mut row = vec![name.to_string(), value.to_string(), String::new(), String::new(), String::new(), String::new(), String::new()];
        for a in parts {
            let (k, v) = a.split_once('=').unwrap_or((a, ""));
            match k.to_ascii_lowercase().as_str() {
                "domain" => row[2] = v.to_string(),
                "path" => row[3] = v.to_string(),
                "expires" | "max-age" => row[4] = if k.eq_ignore_ascii_case("max-age") { format!("{v} s") } else { v.to_string() },
                "httponly" => row[5] = "✓".into(),
                "secure" => row[6] = "✓".into(),
                _ => {}
            }
        }
        out.push(row);
    }
    out
}

fn response_ui(ui: &mut egui::Ui, p: &Palette, t: &mut Tab, r: &Value, hist: &[crate::apix::Hist]) {
    let status = r["status"].as_u64().unwrap_or(0);
    let c = status_color(status, p);
    let cookies = parse_cookies(r);
    let nh = r["headers"].as_array().map_or(0, Vec::len);
    let pass = t.tests.iter().filter(|x| x.1).count();
    let labels = [
        "Body".to_string(),
        if cookies.is_empty() { "Cookies".into() } else { format!("Cookies ({})", cookies.len()) },
        format!("Headers ({nh})"),
        if t.tests.is_empty() { tr("Kết quả test").into() } else { tf(format!("Kết quả test ({pass}/{})", t.tests.len())) },
        tr("Thời gian").to_string(),
        tr("So sánh").to_string(),
    ];
    let raw: &str = r["body"].as_str().unwrap_or("");
    let b64 = r["bodyB64"].as_str();
    let ct = r["headers"].as_array().and_then(|a| a.iter().find(|h| h[0].as_str().is_some_and(|k| k.eq_ignore_ascii_case("content-type")))).and_then(|h| h[1].as_str()).unwrap_or("").to_string();
    let (st_text, ms_text, size_text) = (format!("{status} {}", r["reason"].as_str().unwrap_or("")).trim_end().to_string(), format!("{} ms", r["ms"]), crate::onedrive::fmt_size(r["size"].as_u64().unwrap_or(0)));
    // The status, time and size keep their room; the tabs get what is left.
    let tabs_w = {
        let semi = egui::FontId::new(13.0, crate::theme::semibold());
        let body = egui::FontId::proportional(12.5);
        let tw = |s: &str, f: &egui::FontId| ui.fonts_mut(|x| x.layout_no_wrap(s.to_string(), f.clone(), p.fg).size().x);
        let meta = tw(&st_text, &semi) + 12.0 + tw(&ms_text, &body) + tw(&size_text, &body) + 2.0 * 24.0 + 6.0 + 7.0 * 6.0;
        ui.available_width() - meta - 6.0
    };
    let one_row = tabs_w >= 130.0;
    let tabs_w = if one_row { tabs_w } else { ui.available_width() };
    let mut tabs = |ui: &mut egui::Ui| {
        ui.push_id("res-tabs", |ui| {
            tabs_fit(ui, p, &mut t.res_tab, &[(ResTab::Body, &labels[0]), (ResTab::Cookies, &labels[1]), (ResTab::Headers, &labels[2]), (ResTab::Tests, &labels[3]), (ResTab::Timing, &labels[4]), (ResTab::Diff, &labels[5])], tabs_w);
        });
    };
    if !one_row {
        tabs(ui);
    }
    ui.horizontal(|ui| {
        if one_row {
            tabs(ui);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if kit::icon_btn(ui, p, "save", tr("Lưu phản hồi ra tệp")).clicked() {
                let (bytes, ext) = response_file(r, &ct);
                if let Some(path) = rfd::FileDialog::new().set_title(tr("Lưu phản hồi")).set_file_name(format!("response.{ext}")).save_file() {
                    match std::fs::write(&path, bytes) {
                        Ok(()) => kit::toast(ui.ctx(), kit::Kind::Ok, tf(format!("Đã lưu {}", path.display()))),
                        Err(e) => kit::toast(ui.ctx(), kit::Kind::Error, e.to_string()),
                    }
                }
            }
            if b64.is_none() && kit::icon_btn(ui, p, "copy", tr("Sao chép body")).clicked() {
                ui.ctx().copy_text(raw.to_string());
                kit::toast(ui.ctx(), kit::Kind::Ok, tr("Đã sao chép body của phản hồi"));
            }
            ui.add_space(6.0);
            // Plain facts in grey: green read as "good" also beside a 500.
            ui.label(RichText::new(&size_text).size(12.5).color(p.fg2));
            ui.label(RichText::new(&ms_text).size(12.5).color(p.fg2));
            tag(ui, &st_text, 13.0, 24.0, c).on_hover_text(r["url"].as_str().unwrap_or(""));
        });
    });
    if r["truncated"].as_bool() == Some(true) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            crate::icons::show(ui, "alert", 12.0, kit::warn_text(p));
            let full = r["fullSize"].as_u64().map(|n| tf(format!(" (cả body: {})", crate::onedrive::fmt_size(n)))).unwrap_or_default();
            ui.label(RichText::new(tf(format!("Phản hồi quá lớn: chỉ giữ {} đầu tiên{full}; phần còn lại không được tải", crate::onedrive::fmt_size(MAX_BODY as u64)))).size(12.0).color(kit::warn_text(p)));
        });
    }
    ui.add_space(4.0);
    match t.res_tab {
        ResTab::Body => {
            // A big body is filtered and searched once typing pauses, not on every key.
            let want = (t.jpath.trim().to_string(), t.find.to_lowercase());
            if want == t.applied {
                t.pending = None;
            } else if t.apply_now || raw.len() < BIG_BODY {
                t.applied = want;
                t.pending = None;
            } else {
                if t.pending.as_ref().is_none_or(|(w, _)| *w != want) {
                    t.pending = Some((want, std::time::Instant::now()));
                }
                let waited = t.pending.as_ref().map_or(std::time::Duration::ZERO, |(_, at)| at.elapsed());
                if waited >= TYPE_PAUSE {
                    t.applied = t.pending.take().map(|(w, _)| w).unwrap_or_default();
                } else {
                    ui.ctx().request_repaint_after(TYPE_PAUSE - waited);
                }
            }
            t.apply_now = false;
            // Parsed once per response; formatted once per response and filter, not every frame.
            let rkey = format!("{}|{}|{}", r["ms"], r["status"], raw.len() + b64.map_or(0, str::len));
            let key = format!("{rkey}|{}", t.applied.0);
            if t.view.as_ref().is_none_or(|v| v.key != key) {
                if t.parsed.as_ref().is_none_or(|(k, _)| *k != rkey) {
                    t.parsed = Some((rkey.clone(), if b64.is_some() { None } else { crate::apix::parse_json_body(raw) }));
                }
                let parsed = t.parsed.as_ref().and_then(|(_, j)| j.clone());
                let v = crate::apix::body_view_with(key.clone(), raw, &ct, &t.applied.0, parsed);
                t.tree_open = v.json.as_deref().map(crate::apix::default_open).unwrap_or_default();
                t.view = Some(v);
                t.find_cur = 0;
            }
            if let Some(b64) = b64 {
                image_ui(ui, p, t, &key, b64, &ct);
                return;
            }
            let find = t.applied.1.clone();
            let cut = raw.floor_char_boundary(2_000_000);
            if let Some(v) = t.view.as_mut().filter(|v| v.find != find) {
                v.find = find.clone();
                v.found = [0; 4];
                v.hits = Default::default();
                if !find.is_empty() {
                    v.hits[0] = crate::apix::find_ranges(&v.pretty, &find);
                    v.hits[1] = crate::apix::find_ranges(&raw[..cut], &find);
                    if let Some(h) = &v.html {
                        v.hits[3] = crate::apix::find_ranges(h, &find);
                    }
                    for k in [0, 1, 3] {
                        v.found[k] = v.hits[k].len();
                    }
                    if let Some(j) = &v.json {
                        // Matches deep in the tree open the containers on the way to them.
                        v.found[2] = crate::apix::json_hits(j, "$", &find, &mut t.tree_open);
                    }
                }
                t.find_cur = 0;
                t.find_go = true;
            }
            let (is_json, has_html, note) = t.view.as_ref().map_or((false, false, None), |v| (v.is_json, v.html.is_some(), v.note.clone()));
            // The views this body has: 0 Pretty, 1 Raw, 2 Tree (JSON), 3 Preview (HTML as text).
            let mut views: Vec<(usize, &str)> = vec![(0, "Pretty"), (1, "Raw")];
            if is_json {
                views.push((2, tr("Cây")));
            }
            if has_html {
                views.push((3, tr("Xem trước")));
            }
            if !views.iter().any(|v| v.0 == t.res_view) {
                t.res_view = 0;
            }
            let n = t.view.as_ref().map_or(0, |v| v.found[t.res_view.min(3)]);
            let mut pick = None;
            let mut step: Option<bool> = None;
            // Wraps in a narrow window instead of pushing the JSON filter out of sight.
            let (find_w, path_w) = if ui.available_width() < 660.0 { (116.0, 130.0) } else { (170.0, 190.0) };
            ui.horizontal_wrapped(|ui| {
                let names: Vec<&str> = views.iter().map(|v| v.1).collect();
                let sel = views.iter().position(|v| v.0 == t.res_view).unwrap_or(0);
                pick = kit::segmented(ui, p, "res-view", sel, &names).map(|k| views[k].0);
                if t.res_view <= 1 && kit::icon_btn_on(ui, p, "wrap", if t.wrap { tr("Bỏ ngắt dòng") } else { tr("Ngắt dòng dài theo bề rộng khung") }, t.wrap).clicked() {
                    t.wrap = !t.wrap;
                }
                ui.add_space(10.0);
                crate::icons::show(ui, "search", 13.0, p.fg3);
                let fr = ui.add(egui::TextEdit::singleline(&mut t.find).align(egui::Align2::LEFT_CENTER).hint_text(tr("Tìm trong phản hồi")).desired_width(find_w)).on_hover_text(tr("Enter / F3: kết quả kế · Shift+Enter / Shift+F3: kết quả trước"));
                if fr.changed() {
                    ui.ctx().request_repaint();
                }
                let (f3, shift) = ui.input(|i| (i.key_pressed(egui::Key::F3), i.modifiers.shift));
                if fr.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    // On a big body the first Enter applies the text typed; the next ones step.
                    if t.applied.1 == t.find.to_lowercase() {
                        step = Some(shift);
                    } else {
                        t.apply_now = true;
                    }
                    fr.request_focus();
                } else if f3 {
                    if t.find.is_empty() {
                        fr.request_focus();
                    } else {
                        step = Some(shift);
                    }
                }
                if !t.find.is_empty() {
                    let gap = ui.spacing().item_spacing.x;
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if kit::icon_btn(ui, p, "chevron-left", tr("Kết quả trước (Shift+Enter)")).clicked() {
                        step = Some(true);
                    }
                    if kit::icon_btn(ui, p, "chevron-right", tr("Kết quả kế (Enter)")).clicked() {
                        step = Some(false);
                    }
                    ui.add_space(4.0);
                    let label = match n {
                        0 => tr("Không có kết quả").to_string(),
                        _ => format!("{} / {}{}", t.find_cur.min(n - 1) + 1, n, if n >= crate::apix::FIND_CAP { "+" } else { "" }),
                    };
                    ui.label(RichText::new(label).size(12.0).color(if n > 0 { p.fg2 } else { kit::bad_text(p) }));
                    ui.spacing_mut().item_spacing.x = gap;
                }
                if is_json {
                    // The funnel goes to the next line with its box, not alone at the end of this one.
                    if ui.available_size_before_wrap().x < path_w + 40.0 {
                        ui.end_row();
                    } else {
                        ui.add_space(8.0);
                    }
                    crate::icons::show(ui, "filter", 13.0, p.fg3);
                    let fr = ui.add(egui::TextEdit::singleline(&mut t.jpath).align(egui::Align2::LEFT_CENTER).font(egui::TextStyle::Monospace).hint_text("$.data[*].id").desired_width(path_w)).on_hover_text(tr("Lọc JSON (dạng Pretty và Cây): $.items[0].name, $.items[*].id, $..id, $['a key']\nLát cắt: $.items[0:10] (10 phần tử đầu), $.items[-3:] (3 phần tử cuối)\nNhiều trường: $.items[*]['id','name']"));
                    if fr.changed() {
                        ui.ctx().request_repaint();
                    }
                    if fr.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        t.apply_now = true;
                    }
                    if t.pending.is_some() {
                        kit::spinner(ui, 14.0, p.accent);
                    }
                    if !t.jpath.is_empty() && kit::icon_btn(ui, p, "x", tr("Xoá bộ lọc")).clicked() {
                        t.jpath.clear();
                    }
                    if let Some(n) = &note {
                        ui.label(RichText::new(n).size(12.0).color(kit::bad_text(p)));
                    }
                }
                // Left out when the row has no room left for more than "…".
                // Painted: a right-aligned layout inside a wrapping row ran past the pane and took
                // the body and the Save button with it.
                let room = ui.available_rect_before_wrap();
                if !ct.is_empty() && room.width() > 150.0 {
                    let shown = kit::elide(ui, &ct, room.width() - 16.0, 11.5);
                    let y = room.top() + 15.0;
                    let at = ui.painter().text(egui::pos2(room.right(), y), egui::Align2::RIGHT_CENTER, &shown, egui::FontId::proportional(11.5), p.fg3);
                    if shown != ct {
                        ui.interact(at, ui.scope_id().with("res-ct"), egui::Sense::hover()).on_hover_text(&ct);
                    }
                }
            });
            if let Some(v) = pick {
                t.res_view = v;
                t.find_cur = 0;
                t.find_go = true;
            }
            if let Some(back) = step {
                let n = t.view.as_ref().map_or(0, |v| v.found[t.res_view.min(3)]);
                if n > 0 {
                    t.find_cur = crate::apix::find_step(t.find_cur, n, back);
                    t.find_go = true;
                }
            }
            let Some(view) = t.view.as_ref() else { return };
            if t.res_view == 2 {
                if let Some(j) = &view.json {
                    let mut pick = None;
                    let got = tree_ui(ui, p, j, &mut t.tree_open, view.base.as_deref(), &find, &mut pick, &mut t.find_cur, &mut t.find_go);
                    match pick {
                        Some(TreePick::Filter(f)) => t.jpath = f,
                        Some(TreePick::Check(row)) => {
                            if !t.req["assertions"].is_array() {
                                t.req["assertions"] = json!([]);
                            }
                            t.req["assertions"].as_array_mut().unwrap().push(row);
                            // Judged against this response at once, so it shows PASS straight away.
                            t.tests = run_tests(&t.req, r);
                            t.req_tab = ReqTab::Tests;
                            t.dirty = true;
                            kit::toast(ui.ctx(), kit::Kind::Ok, tr("Đã thêm kiểm tra vào tab Tests"));
                        }
                        Some(TreePick::Capture(row)) => {
                            if !t.req["captures"].is_array() {
                                t.req["captures"] = json!([]);
                            }
                            let name = row["var"].as_str().unwrap_or("").to_string();
                            t.req["captures"].as_array_mut().unwrap().push(row);
                            t.req_tab = ReqTab::Vars;
                            t.dirty = true;
                            kit::toast(ui.ctx(), kit::Kind::Ok, tf(format!("Phản hồi sau sẽ đặt biến \"{name}\"; đổi tên ở tab Đặt biến")));
                        }
                        None => {}
                    }
                    // Folding rows changes what can be stepped through.
                    if let Some(v) = t.view.as_mut().filter(|v| !v.find.is_empty() && v.found[2] != got) {
                        v.found[2] = got;
                        ui.ctx().request_repaint();
                    }
                }
                return;
            }
            let mut text: &str = match t.res_view {
                1 => &raw[..cut],
                3 => view.html.as_deref().unwrap_or(""),
                _ => &view.pretty,
            };
            if t.res_view == 1 && cut < raw.len() {
                ui.label(RichText::new(tr("Chỉ hiện tối đa 2 MB; Lưu sẽ giữ toàn bộ body.")).size(11.5).color(p.fg3));
            }
            if t.res_view == 3 {
                ui.label(RichText::new(tr("Chữ của trang, bỏ style, script và hình")).size(11.5).color(p.fg3));
            }
            let is_json = t.res_view == 0 && view.is_json;
            let hits: &[(usize, usize)] = &view.hits[t.res_view.min(3)];
            let cur = t.find_cur.min(hits.len().saturating_sub(1));
            let wrap_text = t.res_view == 3 || t.wrap;
            egui::Frame::new().fill(p.bg2).corner_radius(6).inner_margin(8).show(ui, |ui| {
                let huge = !wrap_text && has_huge_line(text);
                let sa = if wrap_text || huge { egui::ScrollArea::vertical() } else { egui::ScrollArea::both() };
                sa.id_salt(("res-body", t.res_view)).auto_shrink(false).show(ui, |ui| {
                    let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap: f32| {
                        let mut job = if !hits.is_empty() {
                            find_job(buf.as_str(), hits, cur, p)
                        } else if is_json {
                            json_job(buf.as_str(), p)
                        } else {
                            egui::text::LayoutJob::simple(buf.as_str().to_string(), egui::FontId::monospace(12.5), p.fg, wrap)
                        };
                        // The box passes the pane's width even inside a sideways scroll area: lines
                        // wrapped with "wrap" off too, and the button changed nothing.
                        job.wrap.max_width = if wrap_text || huge { wrap } else { f32::INFINITY };
                        ui.fonts_mut(|f| f.layout_job(job))
                    };
                    let out = egui::TextEdit::multiline(&mut text).font(egui::TextStyle::Monospace).desired_width(if wrap_text { ui.available_width() } else { f32::INFINITY }).frame(egui::Frame::NONE).layouter(&mut layouter).show(ui);
                    if t.find_go {
                        t.find_go = false;
                        if let Some(&(a, _)) = hits.get(cur) {
                            let ci = text[..a].chars().count();
                            let at = out.galley.pos_from_cursor(egui::text::CCursor::new(ci)).translate(out.galley_pos.to_vec2());
                            ui.scroll_to_rect(at.expand2(egui::vec2(60.0, 0.0)), Some(egui::Align::Center));
                        }
                    }
                });
            });
        }
        ResTab::Headers => {
            use crate::i18n::t as tr;
            let rows = filter_headers(r, &t.res_hfilter);
            ui.horizontal(|ui| {
                crate::icons::show(ui, "filter", 13.0, p.fg3);
                ui.add(egui::TextEdit::singleline(&mut t.res_hfilter).align(egui::Align2::LEFT_CENTER).hint_text(tr("Lọc header")).desired_width(220.0));
                if !t.res_hfilter.is_empty() && kit::icon_btn(ui, p, "x", tr("Xoá bộ lọc")).clicked() {
                    t.res_hfilter.clear();
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if kit::btn(ui, p, "copy", tr("Sao chép tất cả")).clicked() {
                        ui.ctx().copy_text(rows.iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>().join("\n"));
                        kit::toast(ui.ctx(), kit::Kind::Ok, tr("Đã sao chép các header"));
                    }
                });
            });
            ui.add_space(4.0);
            egui::ScrollArea::vertical().id_salt("res-headers").auto_shrink(false).show(ui, |ui| {
                // Names take what they need (at most 40 %), values wrap in the rest: a long value
                // pushed its copy button out of the pane.
                let avail = ui.available_width();
                let key_font = egui::FontId::new(13.0, crate::theme::semibold());
                let kw = rows.iter().map(|(k, _)| ui.fonts_mut(|f| f.layout_no_wrap(k.clone(), key_font.clone(), p.fg).size().x)).fold(40.0_f32, f32::max).min(avail * 0.4).ceil() + 2.0;
                let vw = (avail - kw - 24.0 - 2.0 * 16.0 - 12.0).max(80.0);
                egui::Grid::new("res-h").striped(true).num_columns(3).min_col_width(0.0).spacing([16.0, 6.0]).show(ui, |ui| {
                    ui.label(RichText::new("Key").color(p.fg3));
                    ui.label(RichText::new("Value").color(p.fg3));
                    ui.label("");
                    ui.end_row();
                    for (k, v) in &rows {
                        left_label(ui, RichText::new(k).size(13.0).family(crate::theme::semibold()), kw, 20.0).on_hover_text(k);
                        ui.vertical(|ui| {
                            ui.set_width(vw);
                            ui.add(egui::Label::new(RichText::new(v).monospace()).wrap());
                        });
                        if kit::icon_btn(ui, p, "copy", tr("Sao chép giá trị")).clicked() {
                            ui.ctx().copy_text(v.clone());
                            kit::toast(ui.ctx(), kit::Kind::Ok, tr("Đã sao chép giá trị"));
                        }
                        ui.end_row();
                    }
                });
                if rows.is_empty() && !t.res_hfilter.is_empty() {
                    ui.label(RichText::new(tr("Không có header nào khớp")).color(p.fg3));
                }
            });
        }
        ResTab::Cookies => {
            {
                let label = crate::i18n::tf(format!("Phản hồi này ({})", cookies.len()));
                ui.horizontal(|ui| {
                    kit::seg(ui, p, &mut t.cookie_jar, &[(false, label.as_str()), (true, crate::i18n::t("Kho cookie (lịch sử)"))]);
                });
                ui.add_space(4.0);
            }
            if t.cookie_jar {
                jar_ui(ui, p, t, r, hist);
                return;
            }
            if cookies.is_empty() {
                kit::empty_state(ui, p, "lock", RichText::new(tr("Không có cookie")).family(crate::theme::semibold()), tr("Phản hồi này không đặt cookie nào (Set-Cookie)."), |_| {});
                return;
            }
            egui::ScrollArea::both().id_salt("res-cookies").auto_shrink(false).show(ui, |ui| {
                egui::Grid::new("res-c").striped(true).num_columns(7).spacing([18.0, 6.0]).show(ui, |ui| {
                    if !cookies.is_empty() {
                        for h in ["Name", "Value", "Domain", "Path", "Expires", "HttpOnly", "Secure"] {
                            ui.label(RichText::new(h).color(p.fg3));
                        }
                        ui.end_row();
                    }
                    for c in &cookies {
                        for (i, v) in c.iter().enumerate() {
                            ui.label(if i == 0 { RichText::new(v).family(crate::theme::semibold()) } else { RichText::new(v).monospace() });
                        }
                        ui.end_row();
                    }
                });
            });
        }
        ResTab::Timing => timing_ui(ui, p, t, r, hist),
        ResTab::Diff => diff_ui(ui, p, t, r, hist),
        ResTab::Tests => {
            if t.tests.is_empty() {
                kit::empty_state(ui, p, "check", RichText::new(tr("Chưa có test nào")).family(crate::theme::semibold()), tr("Thêm kiểm tra ở tab Tests của request (mã trạng thái, thời gian, header, giá trị JSON…)."), |_| {});
                return;
            }
            egui::ScrollArea::vertical().id_salt("res-tests").auto_shrink(false).show(ui, |ui| {
                ui.spacing_mut().interact_size.y = 22.0;
                for (label, ok, actual) in &t.tests {
                    ui.horizontal_wrapped(|ui| {
                        // One width for both words, so the names after them line up.
                        ui.allocate_ui_with_layout(egui::vec2(42.0, 18.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.set_min_width(42.0);
                            tag(ui, if *ok { "PASS" } else { "FAIL" }, 11.0, 18.0, if *ok { kit::ok_text(p) } else { kit::bad_text(p) });
                        });
                        ui.label(label);
                        if !ok {
                            ui.label(RichText::new(tf(format!("thực tế: {actual}"))).monospace().size(12.0).color(p.fg3));
                        }
                    });
                }
            });
        }
    }
}

/// A send error in plain words: what failed and what to try, the raw message folded below.
fn error_ui(ui: &mut egui::Ui, p: &Palette, t: &mut Tab, e: &str, out: &mut Out) {
    use crate::apix::ErrKind;
    let kind = crate::apix::classify_error(e);
    let url = crate::apix::error_url(e).unwrap_or_default();
    let parsed = reqwest::Url::parse(&url).ok();
    let host = parsed.as_ref().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
    let addr = parsed.as_ref().and_then(|u| Some(format!("{}:{}", u.host_str()?, u.port_or_known_default()?))).unwrap_or_default();
    let timeout = t.req["settings"]["timeout"].as_u64().filter(|x| *x > 0).unwrap_or(60_000);
    let (title, hint) = crate::apix::error_help(kind, &host, &addr, timeout);
    let verify = t.req["settings"]["verifySsl"].as_bool() != Some(false);
    // Scrolls: in a small window the lower part (the details) was cut off.
    egui::ScrollArea::vertical().id_salt("res-error").auto_shrink([false, true]).show(ui, |ui| egui::Frame::new().fill(RED.gamma_multiply(0.08)).stroke(Stroke::new(1.0, RED.gamma_multiply(0.45))).corner_radius(8).inner_margin(14).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            crate::icons::show(ui, "alert", 16.0, kit::bad_text(p));
            ui.label(RichText::new(title).family(crate::theme::semibold()).size(14.0).color(kit::bad_text(p)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if kit::btn(ui, p, "refresh", tr("Thử lại")).on_hover_text("Ctrl+Enter").clicked() {
                    out.send = true;
                }
            });
        });
        ui.add_space(4.0);
        ui.add(egui::Label::new(RichText::new(hint).size(12.5)).wrap());
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if kind == ErrKind::Tls && verify && kit::btn(ui, p, "lock", tr("Tắt kiểm tra SSL")).on_hover_text(tr("Chỉ cho request này (tab Cài đặt). Chỉ dùng với máy chủ cục bộ hoặc máy chủ thử mà bạn tin.")).clicked() {
                if !t.req["settings"].is_object() {
                    t.req["settings"] = json!({});
                }
                t.req["settings"]["verifySsl"] = json!(false);
                t.dirty = true;
                kit::toast(ui.ctx(), kit::Kind::Ok, tr("Đã tắt kiểm tra chứng chỉ cho request này: hãy gửi lại"));
            }
            if matches!(kind, ErrKind::Timeout | ErrKind::Redirects | ErrKind::Tls) && kit::btn(ui, p, "settings", tr("Cài đặt request")).clicked() {
                t.req_tab = ReqTab::Settings;
            }
            if kit::btn(ui, p, "copy", tr("Sao chép lỗi")).clicked() {
                ui.ctx().copy_text(e.to_string());
                kit::toast(ui.ctx(), kit::Kind::Ok, tr("Đã sao chép lỗi"));
            }
        });
        ui.add_space(6.0);
        egui::CollapsingHeader::new(RichText::new(tr("Chi tiết")).size(12.0).color(p.fg3)).id_salt("err-details").show(ui, |ui| {
            if !url.is_empty() {
                ui.label(RichText::new(&url).monospace().size(12.0).color(p.fg2));
            }
            ui.add(egui::Label::new(RichText::new(e).monospace().size(12.0)).wrap());
        });
    }));
}

/// A tree row Find matches: its name, or its value when that is not a container.
fn row_hit(row: &crate::apix::TreeRow, find: &str) -> bool {
    !find.is_empty()
        && row.v.is_some_and(|v| {
            (!row.index && row.key.to_lowercase().contains(find))
                || match v {
                    Value::String(s) => s.to_lowercase().contains(find),
                    Value::Object(_) | Value::Array(_) => false,
                    o => o.to_string().contains(find),
                }
        })
}

/// What a right-click on a JSON tree row asked for.
enum TreePick {
    /// Filter the body by this path.
    Filter(String),
    /// Add this Tests row (see `check_row`).
    Check(Value),
    /// Add this "set variable" row (see `capture_from`).
    Capture(Value),
}

/// A Tests row for a value in the response: equal to it (text, number, true / false, null), or,
/// for an object or array, that it is there.
fn check_row(path: &str, v: &Value) -> Value {
    match v {
        Value::Object(_) | Value::Array(_) => json!({ "enabled": true, "source": "json", "path": path, "op": "exists", "value": "" }),
        o => json!({ "enabled": true, "source": "json", "path": path, "op": "equals", "value": value_text(o) }),
    }
}

/// A "set variable" row for a value in the response, named after its key ("value" for an array
/// item); characters a name should not have become "_".
fn capture_from(path: &str, key: &str, index: bool) -> Value {
    let name: String = if index { String::new() } else { key.chars().map(|c| if c.is_alphanumeric() || c == '_' { c } else { '_' }).collect() };
    let name = name.trim_matches('_');
    json!({ "enabled": true, "var": if name.is_empty() { "value" } else { name }, "source": "json", "path": path })
}

/// The JSON response as a tree: click a row to fold it; right-click to copy its value or path,
/// filter by it, or turn it into a check or a variable. Find marks the matching rows; `cur` is
/// the current one, scrolled to when `go`. Returns how many rows match.
#[allow(clippy::too_many_arguments)]
fn tree_ui(ui: &mut egui::Ui, p: &Palette, json: &Value, open: &mut HashSet<String>, base: Option<&str>, find: &str, pick: &mut Option<TreePick>, cur: &mut usize, go: &mut bool) -> usize {
    let mut expand = false;
    let mut collapse = false;
    ui.horizontal(|ui| {
        expand = kit::flat_btn(ui, p, "chevron-down", tr("Mở hết")).clicked();
        collapse = kit::flat_btn(ui, p, "collapse", tr("Thu gọn hết")).clicked();
        let hint = tr("Chuột phải một dòng để sao chép giá trị hay đường dẫn, hoặc lọc theo nó");
        ui.add(egui::Label::new(RichText::new(hint).size(11.5).color(p.fg3)).truncate()).on_hover_text(hint);
    });
    if expand {
        crate::apix::container_paths(json, "$", 20_000, open);
    }
    if collapse {
        open.clear();
    }
    let mut rows = vec![];
    if json.is_object() || json.is_array() {
        crate::apix::tree_rows(json, "$", 0, open, &mut rows);
    } else {
        rows.push(crate::apix::TreeRow { depth: 0, key: String::new(), index: false, path: "$".into(), v: Some(json) });
    }
    let [kc, sc, nc, lc] = json_colors(p);
    let font = egui::FontId::monospace(12.5);
    let fmt = |c: Color32| egui::TextFormat { font_id: font.clone(), color: c, ..Default::default() };
    let row_h = 20.0;
    let mut toggle: Option<String> = None;
    let hits: Vec<usize> = if find.is_empty() { vec![] } else { rows.iter().enumerate().filter(|(_, r)| row_hit(r, find)).map(|(i, _)| i).collect() };
    let cur_row = hits.get((*cur).min(hits.len().saturating_sub(1))).copied();
    egui::Frame::new().fill(p.bg2).corner_radius(6).inner_margin(6).show(ui, |ui| {
        if rows.is_empty() {
            ui.label(RichText::new(tr("Trống")).color(p.fg3));
        }
        let mut sa = egui::ScrollArea::vertical().id_salt("res-tree").auto_shrink(false);
        if std::mem::take(go) {
            if let Some(k) = cur_row {
                let step = row_h + ui.spacing().item_spacing.y;
                sa = sa.vertical_scroll_offset((k as f32 * step - ui.available_height() / 2.0).max(0.0));
            }
        }
        sa.show_rows(ui, row_h, rows.len(), |ui, range| {
            let w = ui.available_width();
            for (k, row) in rows[range.clone()].iter().enumerate().map(|(k, r)| (k + range.start, r)) {
                let (r, resp) = ui.allocate_exact_size(egui::vec2(w, row_h), egui::Sense::click());
                let container = row.v.is_some_and(|v| v.is_object() || v.is_array());
                if Some(k) == cur_row {
                    ui.painter().rect_filled(r, 3.0, HIT_CUR.gamma_multiply(0.55));
                } else if hits.binary_search(&k).is_ok() {
                    ui.painter().rect_filled(r, 3.0, HIT.gamma_multiply(0.35));
                } else if resp.hovered() {
                    ui.painter().rect_filled(r, 3.0, p.bg3);
                }
                let x = r.left() + 4.0 + row.depth as f32 * 16.0;
                if container {
                    crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(x + 6.0, r.center().y), egui::vec2(12.0, 12.0)), if open.contains(&row.path) { "chevron-down" } else { "chevron-right" }, 12.0, p.fg3);
                }
                let mut job = egui::text::LayoutJob::default();
                match row.v {
                    None => job.append(&row.key, 0.0, fmt(p.fg3)),
                    Some(v) => {
                        if !row.key.is_empty() {
                            job.append(&row.key, 0.0, fmt(if row.index { p.fg3 } else { kc }));
                            job.append(": ", 0.0, fmt(p.fg3));
                        }
                        match v {
                            Value::Object(o) => job.append(&format!("{{…}} {} {}", o.len(), if o.len() == 1 { "key" } else { "keys" }), 0.0, fmt(p.fg3)),
                            Value::Array(a) => job.append(&format!("[…] {} {}", a.len(), if a.len() == 1 { "item" } else { "items" }), 0.0, fmt(p.fg3)),
                            Value::String(s) => {
                                // One line per row: line breaks show as \n.
                                let short = s.chars().take(300).collect::<String>().replace('\n', "\\n").replace('\r', "\\r");
                                job.append(&format!("\"{short}{}\"", if s.chars().nth(300).is_some() { "…" } else { "" }), 0.0, fmt(sc));
                            }
                            Value::Number(n) => job.append(&n.to_string(), 0.0, fmt(nc)),
                            o => job.append(&o.to_string(), 0.0, fmt(lc)),
                        }
                    }
                }
                let galley = ui.fonts_mut(|f| f.layout_job(job));
                ui.painter().with_clip_rect(r).galley(egui::pos2(x + 16.0, r.center().y - galley.size().y / 2.0), galley, p.fg);
                let Some(v) = row.v else { continue };
                if resp.clicked() && container {
                    toggle = Some(row.path.clone());
                }
                let full = base.map(|b| format!("{b}{}", &row.path[1..]));
                let tip = match v {
                    Value::String(s) if s.chars().nth(80).is_some() => format!("{}\n\n{}", full.as_deref().unwrap_or(&row.path), s.chars().take(2000).collect::<String>()),
                    _ => full.clone().unwrap_or_else(|| row.path.clone()),
                };
                resp.on_hover_text(tip).context_menu(|ui| {
                    if ui.button(tr("Sao chép giá trị")).clicked() {
                        ui.ctx().copy_text(match v {
                            Value::String(s) => s.clone(),
                            o => serde_json::to_string_pretty(o).unwrap_or_default(),
                        });
                        ui.close();
                    }
                    if let Some(full) = &full {
                        if ui.button(tr("Sao chép đường dẫn")).clicked() {
                            ui.ctx().copy_text(full.clone());
                            ui.close();
                        }
                        if ui.button(tr("Lọc theo đường dẫn này")).clicked() {
                            *pick = Some(TreePick::Filter(full.clone()));
                            ui.close();
                        }
                        ui.separator();
                        let what = if v.is_object() || v.is_array() { tr("Kiểm tra rằng đường dẫn này có trong mọi phản hồi") } else { tr("Kiểm tra rằng giá trị ở đường dẫn này luôn bằng giá trị hiện tại") };
                        if ui.button(tr("Thêm kiểm tra cho giá trị này")).on_hover_text(what).clicked() {
                            *pick = Some(TreePick::Check(check_row(full, v)));
                            ui.close();
                        }
                        if ui.button(tr("Đặt biến từ giá trị này")).on_hover_text(tr("Sau mỗi phản hồi, chép giá trị ở đường dẫn này vào một biến của môi trường đang dùng")).clicked() {
                            *pick = Some(TreePick::Capture(capture_from(full, &row.key, row.index)));
                            ui.close();
                        }
                    }
                });
            }
        });
    });
    if let Some(path) = toggle {
        if !open.remove(&path) {
            open.insert(path);
        }
    }
    hits.len()
}

/// Bodies from this size are filtered and searched once typing pauses.
const BIG_BODY: usize = 1_000_000;
const TYPE_PAUSE: std::time::Duration = std::time::Duration::from_millis(350);

/// Find's yellow, and the orange of the current match.
const HIT: Color32 = Color32::from_rgb(0xff, 0xd6, 0x4a);
const HIT_CUR: Color32 = Color32::from_rgb(0xff, 0x96, 0x32);

/// Plain text with the Find matches (byte ranges of `s`) highlighted, the current one stronger.
fn find_job(s: &str, hits: &[(usize, usize)], cur: usize, p: &Palette) -> egui::text::LayoutJob {
    let font = egui::FontId::monospace(12.5);
    let mut job = egui::text::LayoutJob::default();
    let mut at = 0;
    for (k, &(a, b)) in hits.iter().enumerate() {
        // The ranges belong to this text; anything else (a stale frame) is left plain.
        if a < at || b > s.len() || !s.is_char_boundary(a) || !s.is_char_boundary(b) {
            break;
        }
        job.append(&s[at..a], 0.0, egui::TextFormat { font_id: font.clone(), color: p.fg, ..Default::default() });
        job.append(&s[a..b], 0.0, egui::TextFormat { font_id: font.clone(), color: Color32::BLACK, background: if k == cur { HIT_CUR } else { HIT }, ..Default::default() });
        at = b;
    }
    job.append(&s[at..], 0.0, egui::TextFormat { font_id: font, color: p.fg, ..Default::default() });
    job
}

/// What Save writes for a response, and the file extension its type suggests.
fn response_file(r: &Value, content_type: &str) -> (Vec<u8>, &'static str) {
    use base64::Engine;
    let ct = content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    if let Some(bytes) = r["bodyB64"].as_str().and_then(|b| base64::engine::general_purpose::STANDARD.decode(b).ok()) {
        let ext = match ct.as_str() {
            "image/jpeg" | "image/jpg" => "jpg",
            "image/gif" => "gif",
            "image/webp" => "webp",
            "image/bmp" => "bmp",
            "image/x-icon" | "image/vnd.microsoft.icon" => "ico",
            "image/png" => "png",
            _ => image::guess_format(&bytes).ok().and_then(|f| f.extensions_str().first().copied()).unwrap_or("bin"),
        };
        return (bytes, ext);
    }
    let raw = r["body"].as_str().unwrap_or("");
    let t = raw.trim_start();
    let ext = if ct.contains("json") || t.starts_with(['{', '[']) {
        "json"
    } else if ct.contains("html") {
        "html"
    } else if ct.contains("xml") || t.starts_with("<?xml") {
        "xml"
    } else if ct.contains("csv") {
        "csv"
    } else if t.starts_with('<') {
        "html"
    } else {
        "txt"
    };
    (raw.as_bytes().to_vec(), ext)
}

/// An image response: the picture, fitted to the space (never enlarged), its format and size.
fn image_ui(ui: &mut egui::Ui, p: &Palette, t: &mut Tab, key: &str, b64: &str, content_type: &str) {
    use base64::Engine;
    if t.img.as_ref().is_none_or(|(k, _)| k != key) {
        let got = base64::engine::general_purpose::STANDARD
            .decode(b64)
            .map_err(|e| e.to_string())
            .and_then(|b| crate::apix::decode_image(&b))
            .map(|(img, fmt, size)| (ui.ctx().load_texture(format!("api-img-{}", t.uid), img, egui::TextureOptions::LINEAR), fmt, size));
        t.img = Some((key.to_string(), got));
    }
    let Some((_, got)) = &t.img else { return };
    let bytes = (b64.len() / 4 * 3).saturating_sub(b64.bytes().rev().take_while(|c| *c == b'=').count());
    match got {
        Ok((tex, fmt, [w, h])) => {
            let avail = ui.available_size() - egui::vec2(16.0, 40.0);
            let size = tex.resolution_vec2();
            let scale = (avail.x / size.x).min(avail.y / size.y).clamp(0.01, 1.0);
            ui.horizontal(|ui| {
                crate::icons::show(ui, "file", 13.0, p.fg3);
                ui.label(RichText::new(format!("{fmt} · {w} × {h} px · {}", crate::onedrive::fmt_size(bytes as u64))).size(12.0).color(p.fg2));
                if scale < 0.999 {
                    ui.label(RichText::new(tf(format!("· hiển thị {:.0}%", scale * 100.0 * size.x / *w as f32))).size(12.0).color(p.fg3));
                }
            });
            ui.add_space(4.0);
            egui::Frame::new().fill(p.bg2).corner_radius(6).inner_margin(8).show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                ui.centered_and_justified(|ui| {
                    ui.add(egui::Image::from_texture((tex.id(), size * scale)));
                });
            });
        }
        Err(e) => {
            ui.add_space(20.0);
            kit::empty_state(ui, p, "file", tr("Không hiển thị được hình này"), &tf(format!("{} ({content_type}). Hãy lưu lại để mở bằng ứng dụng khác.", e.trim_end_matches('.'))), |_| {});
        }
    }
}

/// A row whose value is hidden: marked secret, or its name says so (token, password…).
fn secret_row(r: &Value) -> bool {
    r["type"].as_str() == Some("secret") || r["key"].as_str().is_some_and(crate::apix::is_secret_key)
}

/// The rows as bulk text: `key:value` a line, `//` in front of one that is off, a file as `key:@path`.
fn bulk_text(rows: &[Value]) -> String {
    rows.iter()
        .filter(|r| r["key"].as_str().is_some_and(|k| !k.trim().is_empty()))
        .map(|r| {
            let v = if r["type"] == "file" { format!("@{}", r["src"].as_str().unwrap_or("")) } else if r["value"].is_null() { String::new() } else { value_text(&r["value"]) };
            // A line per row: a value with line breaks is shown on one.
            format!("{}{}:{}", if r["enabled"].as_bool() == Some(false) { "//" } else { "" }, r["key"].as_str().unwrap_or("").trim(), v.replace(['\r', '\n'], " ").trim())
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Bulk text back to rows. What the text does not show (description, the secret mark, a file) stays
/// with the row of the same name, else, with as many lines as rows, the one at the same place (a
/// key being renamed). `old` is the rows as bulk edit was opened, not as of the last key typed.
fn bulk_rows(text: &str, old: &[Value]) -> Vec<Value> {
    // As bulk_text shows them.
    let old: Vec<&Value> = old.iter().filter(|r| r["key"].as_str().is_some_and(|k| !k.trim().is_empty())).collect();
    let lines: Vec<(bool, &str, &str)> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| {
            let (off, l) = match l.strip_prefix("//") {
                Some(x) => (true, x.trim_start()),
                None => (false, l),
            };
            let (k, v) = l.split_once(':').unwrap_or((l, ""));
            (off, k.trim(), v.trim())
        })
        .collect();
    let mut used = vec![false; old.len()];
    let mut from: Vec<Option<usize>> = lines
        .iter()
        .map(|(_, k, _)| {
            let i = (0..old.len()).find(|&i| !used[i] && old[i]["key"].as_str().map(str::trim) == Some(*k))?;
            used[i] = true;
            Some(i)
        })
        .collect();
    if lines.len() == old.len() {
        for (i, f) in from.iter_mut().enumerate() {
            if f.is_none() && !used[i] {
                *f = Some(i);
            }
        }
    }
    lines
        .into_iter()
        .zip(from)
        .map(|((off, k, v), from)| {
            let mut r = match from {
                Some(i) => old[i].clone(),
                None => json!({ "key": k, "value": "", "description": "" }),
            };
            r["key"] = json!(k);
            r["enabled"] = json!(!off);
            match v.strip_prefix('@') {
                Some(path) if r["type"] == "file" => r["src"] = json!(path),
                _ => {
                    if r["type"] == "file" {
                        r["type"] = json!("text");
                    }
                    // Only a value really changed is written: one with line breaks keeps them.
                    let now = if r["value"].is_null() { String::new() } else { value_text(&r["value"]) };
                    if now.replace(['\r', '\n'], " ").trim() != v {
                        r["value"] = json!(v);
                    }
                }
            }
            r
        })
        .collect()
}

/// The language of a raw body: as set, else JSON for an empty body or one that looks like it. The
/// box said JSON while a request without the setting went out as text/plain.
fn raw_lang(b: &Value) -> &str {
    let t = b["raw"].as_str().unwrap_or("").trim_start();
    b["rawLang"].as_str().unwrap_or(if t.is_empty() || t.starts_with(['{', '[']) { "json" } else { "text" })
}

/// Whether two versions of a request are the same but for what the editor fills in by itself:
/// empty lists and texts, default choices, and path variables without a value.
fn same_req(a: &Value, b: &Value) -> bool {
    fn settle(v: &Value, key: &str) -> Value {
        match v {
            Value::Object(o) => Value::Object(
                o.iter()
                    .map(|(k, x)| (k.clone(), settle(x, k)))
                    .filter(|(k, x)| {
                        let empty = x.is_null() || x.as_str() == Some("") || x.as_array().is_some_and(Vec::is_empty) || x.as_object().is_some_and(serde_json::Map::is_empty);
                        let default = matches!((key, k.as_str(), x.as_str()), ("body", "mode", Some("none")) | ("body", "rawLang", Some("json")) | ("auth", "type", Some("inherit")));
                        !empty && !default
                    })
                    .collect(),
            ),
            Value::Array(a) => Value::Array(a.iter().filter(|x| key != "pathVars" || x["value"].as_str().is_some_and(|s| !s.is_empty())).map(|x| settle(x, "")).collect()),
            o => o.clone(),
        }
    }
    settle(a, "") == settle(b, "")
}

/// Where a request still has a masked secret ("••••", from the history or the last run) that would
/// be sent: the tab to fix it in, and what to call it.
fn masked_part(req: &Value, auth: &Value) -> Option<(ReqTab, &'static str)> {
    let hit = |v: &Value| v.as_str().is_some_and(|s| s.contains(crate::apix::MASK));
    let on = |r: &&Value| r["enabled"].as_bool() != Some(false);
    let rows = |v: &Value| v.as_array().map(Vec::as_slice).unwrap_or(&[]).iter().filter(on).any(|r| hit(&r["value"]));
    if hit(&req["url"]) || rows(&req["pathVars"]) {
        return Some((ReqTab::Params, "URL"));
    }
    if rows(&req["headers"]) {
        return Some((ReqTab::Headers, "Header"));
    }
    let ty = auth["type"].as_str().unwrap_or("none");
    // The client secret only gets a token; what a request sends is the token itself.
    let sent = if ty == "oauth2" { hit(&auth["oauth2"]["accessToken"]) } else { auth[ty].as_object().is_some_and(|o| o.values().any(hit)) };
    if sent {
        return Some((ReqTab::Auth, "Authorization"));
    }
    let b = &req["body"];
    let in_body = match b["mode"].as_str().unwrap_or("none") {
        "urlencoded" => rows(&b["urlencoded"]),
        "formdata" => rows(&b["formdata"]),
        "raw" => hit(&b["raw"]),
        "graphql" => hit(&b["graphql"]["query"]) || hit(&b["graphql"]["variables"]),
        _ => false,
    };
    in_body.then_some((ReqTab::Body, "Body"))
}

/// Where a request holds a masked secret at all (rows that are off, body modes and auth types not
/// in use, a message), and what to call the place: saved, "••••" would replace the real one.
fn masked_anywhere(req: &Value) -> Option<(ReqTab, String)> {
    fn has(v: &Value) -> bool {
        match v {
            Value::String(s) => s.contains(crate::apix::MASK),
            Value::Array(a) => a.iter().any(has),
            Value::Object(o) => o.iter().any(|(k, x)| k != "description" && k != "name" && has(x)),
            _ => false,
        }
    }
    if ["url", "params", "pathVars"].iter().any(|k| has(&req[*k])) {
        return Some((ReqTab::Params, "URL".into()));
    }
    if has(&req["headers"]) {
        return Some((ReqTab::Headers, "Header".into()));
    }
    for (kind, v) in req["auth"].as_object().into_iter().flatten() {
        if has(v) {
            let label = AUTH_TYPES.iter().find(|x| x.0 == kind.as_str()).map_or(kind.as_str(), |x| x.1);
            return Some((ReqTab::Auth, format!("Authorization ({label})")));
        }
    }
    for (mode, v) in req["body"].as_object().into_iter().flatten() {
        if has(v) {
            let label = match mode.as_str() {
                "formdata" => "form-data",
                "urlencoded" => "x-www-form-urlencoded",
                "graphql" => "GraphQL",
                m => m,
            };
            return Some((ReqTab::Body, format!("Body ({label})")));
        }
    }
    if ["message", "protocols"].iter().any(|k| has(&req[*k])) {
        return Some((ReqTab::Body, tr("Tin nhắn").into()));
    }
    None
}

/// Puts the access token of a token answer into `auth` and says how it went; true when it did.
fn take_token(ctx: &egui::Context, auth: &mut Value, r: Result<Value, String>) -> bool {
    match r.map(|v| serde_json::from_str::<Value>(v["body"].as_str().unwrap_or("")).unwrap_or(Value::Null)) {
        Ok(v) if token_of(&v).is_some() => {
            if !auth["oauth2"].is_object() {
                auth["oauth2"] = json!({});
            }
            auth["oauth2"]["accessToken"] = json!(token_of(&v).unwrap_or_default());
            kit::toast(ctx, kit::Kind::Ok, tr("Đã lấy access token mới"));
            return true;
        }
        // Only the answer's keys: its values may be secrets.
        Ok(v) => kit::toast(ctx, kit::Kind::Error, crate::i18n::tf(format!("Không có access_token trong phản hồi (các khóa: {})", token_answer_keys(&v)))),
        Err(e) => kit::toast(ctx, kit::Kind::Error, tf(format!("Lấy token thất bại: {e}"))),
    }
    false
}

/// Why a request with a masked secret is not sent.
fn masked_send_text(place: &str) -> String {
    tf(format!("Chưa gửi: {place} còn giá trị đã ẩn (••••). DevSuite không lưu giá trị bí mật; hãy nhập lại."))
}

/// Why a WebSocket message is not sent: it still holds a masked secret, which would go out as "••••".
fn masked_message(text: &str) -> Option<String> {
    text.contains(crate::apix::MASK).then(|| masked_send_text(tr("Tin nhắn")))
}

/// Why a request with a masked secret is not saved.
fn masked_save_text(place: &str) -> String {
    tf(format!("Chưa lưu: {place} còn giá trị đã ẩn (••••), lưu sẽ ghi đè giá trị thật trong Relay. Hãy nhập lại giá trị đó rồi lưu."))
}

/// Stands in the kept tabs for a secret edited and not saved. It holds the mask, so Send and Save
/// stop on it, but never equals a masked value, so the saved secret is not put in its place.
const MASK_EDITED: &str = "••••*";

/// Marks, in a masked copy `hidden` of `plain`, the secrets that `refill_masked` would not bring
/// back as they are (`saved` None: the workspace is not loaded, nothing to compare with).
fn mark_edited(hidden: &mut Value, plain: &Value, saved: Option<&Value>) {
    fn walk(h: &mut Value, plain: &Value, back: &Value) {
        match h {
            Value::String(s) => {
                if s.contains(crate::apix::MASK) {
                    let (p, b) = (row_text(plain), row_text(back));
                    if p.contains(MASK_EDITED) || !same_text(&p, &b) {
                        // One already marked is not marked twice.
                        *s = s.replace(MASK_EDITED, crate::apix::MASK).replace(crate::apix::MASK, MASK_EDITED);
                    }
                }
            }
            Value::Object(o) => {
                for (k, x) in o {
                    walk(x, &plain[k.as_str()], &back[k.as_str()]);
                }
            }
            Value::Array(a) => {
                for (i, x) in a.iter_mut().enumerate() {
                    walk(x, &plain[i], &back[i]);
                }
            }
            _ => {}
        }
    }
    let mut back = hidden.clone();
    if let Some(s) = saved {
        refill_masked(&mut back, s);
    }
    walk(hidden, plain, &back);
}

/// The same text but for the layout that masking changes (JSON indents, "; " between cookies).
fn same_text(a: &str, b: &str) -> bool {
    if a.trim() == b.trim() {
        return true;
    }
    if let (Ok(x), Ok(y)) = (serde_json::from_str::<Value>(a), serde_json::from_str::<Value>(b)) {
        return x == y;
    }
    let norm = |s: &str| regex::Regex::new(r#""\s*:\s*""#).map(|re| re.replace_all(s.trim(), "\":\"").replace("; ", ";")).unwrap_or_default();
    let (x, y) = (norm(a), norm(b));
    !x.is_empty() && x == y
}

/// Puts the saved secrets back in the parts of an edited text that still hold their mask: query or
/// form fields and cookies by name, JSON values by path. None when nothing could be put back. A
/// URL whose address was edited stays masked: the secret may not be meant for the new one.
fn refill_text(cur: &str, masked: &str, plain: &str) -> Option<String> {
    let out = if cur.trim_start().starts_with('<') {
        refill_xml(cur, plain)
    } else if cur.trim_start().starts_with(['{', '[']) {
        match (serde_json::from_str::<Value>(cur), serde_json::from_str::<Value>(masked), serde_json::from_str::<Value>(plain)) {
            (Ok(mut c), Ok(m), Ok(p)) => {
                let before = c.clone();
                refill_json(&mut c, &m, &p);
                if c == before {
                    return None;
                }
                serde_json::to_string_pretty(&c).ok()?
            }
            _ => refill_json_like(cur, plain),
        }
    } else if cur.contains('?') || cur.contains("://") {
        let cut = |s: &str| -> Option<(String, String, String)> {
            let (s, frag) = s.split_once('#').map_or((s, String::new()), |(a, f)| (a, format!("#{f}")));
            let (base, q) = s.split_once('?')?;
            Some((base.to_string(), q.to_string(), frag))
        };
        let ((cb, cq, frag), (mb, mq, _), (pb, pq, _)) = (cut(cur)?, cut(masked)?, cut(plain)?);
        if cb != mb {
            return None;
        }
        format!("{pb}?{}{frag}", refill_pairs(&cq, &mq, &pq, "&"))
    } else if cur.contains('=') {
        refill_pairs(cur, masked, plain, if cur.contains(';') || plain.contains(';') { ";" } else { "&" })
    } else {
        return None;
    };
    (out != cur).then_some(out)
}

/// `a=1&b=2` (or cookies, split at ";"): masked fields filled from the saved field of that name.
fn refill_pairs(cur: &str, masked: &str, plain: &str, sep: &str) -> String {
    let split = |s: &str| -> Vec<String> { s.split(sep).map(|x| if sep == ";" { x.trim() } else { x }).filter(|x| sep != ";" || !x.is_empty()).map(str::to_string).collect() };
    let (c, m, p) = (split(cur), split(masked), split(plain));
    if m.len() != p.len() {
        return cur.to_string();
    }
    let name = |x: &str| x.split('=').next().unwrap_or("").to_string();
    let out: Vec<String> = c
        .iter()
        .enumerate()
        .map(|(i, x)| {
            // The same turn among fields of one name ("token=a&token=b").
            let turn = c[..i].iter().filter(|y| name(y) == name(x)).count();
            match (0..m.len()).filter(|&j| name(&m[j]) == name(x)).nth(turn) {
                Some(j) if x.contains(crate::apix::MASK) && m[j] == *x => p[j].clone(),
                _ => x.clone(),
            }
        })
        .collect();
    out.join(if sep == ";" { "; " } else { sep })
}

/// JSON values that are still the mask of the saved one get it back; an array only when it has as
/// many items as before (its items have no names to match by).
fn refill_json(c: &mut Value, masked: &Value, plain: &Value) {
    match c {
        Value::String(s) => {
            if s.contains(crate::apix::MASK) && masked.as_str() == Some(s.as_str()) {
                *c = plain.clone();
            }
        }
        Value::Object(o) => {
            for (k, x) in o {
                refill_json(x, &masked[k.as_str()], &plain[k.as_str()]);
            }
        }
        Value::Array(a) => {
            if masked.as_array().map(Vec::len) == Some(a.len()) {
                for (i, x) in a.iter_mut().enumerate() {
                    refill_json(x, &masked[i], &plain[i]);
                }
            }
        }
        _ => {}
    }
}

/// The same for text that is not valid JSON ({{variables}} without quotes): `"name": "••••"` takes
/// the saved value of that name, when both texts have the name as many times.
fn refill_json_like(cur: &str, plain: &str) -> String {
    let Ok(re) = regex::Regex::new(r#""((?:[^"\\]|\\.)*)"\s*:\s*"((?:[^"\\]|\\.)*)""#) else { return cur.to_string() };
    let saved: Vec<(&str, &str)> = re.captures_iter(plain).filter_map(|c| Some((c.get(1)?.as_str(), c.get(2)?.as_str()))).collect();
    let here: Vec<(&str, std::ops::Range<usize>)> = re.captures_iter(cur).filter_map(|c| Some((c.get(1)?.as_str(), c.get(2)?.range()))).collect();
    let mut out = String::with_capacity(cur.len());
    let mut at = 0;
    for (i, (key, span)) in here.iter().enumerate() {
        let olds: Vec<&str> = saved.iter().filter(|x| x.0 == *key).map(|x| x.1).collect();
        let turn = here[..i].iter().filter(|x| x.0 == *key).count();
        if &cur[span.clone()] == crate::apix::MASK && olds.len() == here.iter().filter(|x| x.0 == *key).count() {
            out.push_str(&cur[at..span.start]);
            out.push_str(olds[turn]);
            at = span.end;
        }
    }
    out.push_str(&cur[at..]);
    out
}

/// The same for XML: a masked element or attribute takes the saved value of that name.
fn refill_xml(cur: &str, plain: &str) -> String {
    let (saved, here) = (crate::apix::xml_secrets(plain), crate::apix::xml_secrets(cur));
    let mut out = String::with_capacity(cur.len());
    let mut at = 0;
    for (i, (key, span)) in here.iter().enumerate() {
        let olds: Vec<&str> = saved.iter().filter(|x| x.0 == *key).map(|x| &plain[x.1.clone()]).collect();
        let turn = here[..i].iter().filter(|x| x.0 == *key).count();
        let text = &cur[span.clone()];
        if olds.len() == here.iter().filter(|x| x.0 == *key).count() && text.contains(crate::apix::MASK) && crate::apix::mask_secret(olds[turn]) == text {
            out.push_str(&cur[at..span.start]);
            out.push_str(olds[turn]);
            at = span.end;
        }
    }
    out.push_str(&cur[at..]);
    out
}

/// Puts back the secrets the history file hides, from the saved request: only where the saved
/// value masks to exactly what is there, so an edited value is never replaced.
fn refill_masked(req: &mut Value, saved: &Value) {
    fn walk(v: &mut Value, masked: &Value, plain: &Value) {
        match v {
            Value::String(s) => {
                if s.contains(crate::apix::MASK) {
                    if masked.as_str() == Some(s.as_str()) {
                        *v = plain.clone();
                    } else if let (Some(m), Some(p)) = (masked.as_str(), plain.as_str()) {
                        if let Some(x) = refill_text(s, m, p) {
                            *v = json!(x);
                        }
                    }
                }
            }
            Value::Object(o) => {
                for (k, x) in o {
                    walk(x, &masked[k.as_str()], &plain[k.as_str()]);
                }
            }
            Value::Array(a) => {
                for (i, x) in a.iter_mut().enumerate() {
                    // The row of the same name, first at the same place.
                    let key = x["key"].clone();
                    let at = |j: usize| masked[j]["key"] == key;
                    let j = if key.is_null() || at(i) { i } else { (0..masked.as_array().map_or(0, Vec::len)).find(|&j| at(j)).unwrap_or(i) };
                    walk(x, &masked[j], &plain[j]);
                }
            }
            _ => {}
        }
    }
    let (masked, _) = crate::apix::redact_entry(saved, None);
    walk(req, &masked, saved);
}

/// The open tabs as written to native-api-tabs.json: a saved request without edits as its id
/// only; edits and new requests whole, secrets masked. A very big one keeps its id alone.
/// `cols`: the workspace's collections (None: not loaded), to tell a secret edited here from the
/// saved one: both would be written as "••••", and the old one came back in its place.
/// `writing`: requests put into the workspace by a save not confirmed yet; their tabs count as
/// edited, against the request as it was before.
fn tabs_to_keep(tabs: &[Tab], active: usize, cols: Option<&[Value]>, writing: &[&NodeWrite]) -> Value {
    const MAX: usize = 512 * 1024;
    let mut out = vec![];
    let mut on = 0;
    for (i, t) in tabs.iter().enumerate() {
        if t.id.is_none() && t.req["url"].as_str().is_none_or(str::is_empty) && !t.dirty {
            continue;
        }
        let mut e = json!({ "id": t.id });
        let write = writing.iter().find(|w| t.id.as_deref() == Some(w.id.as_str()));
        let dirty = t.dirty || write.is_some();
        if dirty || t.id.is_none() {
            let (mut req, _) = crate::apix::redact_entry(&t.req, None);
            if let Some(id) = t.id.as_deref() {
                mark_edited(&mut req, &t.req, write.and_then(|w| w.before.as_ref()).or_else(|| cols.and_then(|c| find_node(c, id))));
            }
            if req.to_string().len() <= MAX {
                e["req"] = req;
                e["dirty"] = json!(dirty);
            } else if t.id.is_none() {
                continue;
            }
        }
        if i <= active {
            on = out.len();
        }
        out.push(e);
    }
    json!({ "active": on, "tabs": out })
}

/// The kept tabs as (id, request, has edits) and the one to show. A saved request comes from the
/// workspace as it is now; one deleted since comes back only if it had edits, as a new request.
#[allow(clippy::type_complexity)]
fn tabs_from_kept(kept: &Value, cols: &[Value]) -> (Vec<(Option<String>, Value, bool)>, usize) {
    let want = kept["active"].as_u64().unwrap_or(0) as usize;
    let mut out = vec![];
    let mut on = 0;
    for (i, e) in kept["tabs"].as_array().map(Vec::as_slice).unwrap_or(&[]).iter().enumerate() {
        let id = e["id"].as_str();
        let node = id.and_then(|id| find_node(cols, id));
        let mut req = e["req"].clone();
        let tab = match (node, req.is_object()) {
            (Some(n), true) => {
                refill_masked(&mut req, n);
                (id.map(str::to_string), req, true)
            }
            (Some(n), false) => (id.map(str::to_string), n.clone(), false),
            (None, true) => {
                if let Some(o) = req.as_object_mut() {
                    o.remove("id");
                }
                (None, req, id.is_some() || e["dirty"] == true)
            }
            (None, false) => continue,
        };
        if i <= want {
            on = out.len();
        }
        out.push(tab);
    }
    (out, on)
}

/// What comes back while the workspace is not loaded: the kept requests with their content (id,
/// request, has edits), the one to show, and the entries that wait for the workspace.
#[allow(clippy::type_complexity)]
fn drafts_from_kept(kept: &Value) -> (Vec<(Option<String>, Value, bool)>, usize, Vec<Value>) {
    let want = kept["active"].as_u64().unwrap_or(0) as usize;
    let (mut out, mut waiting, mut on) = (vec![], vec![], 0);
    for (i, e) in kept["tabs"].as_array().map(Vec::as_slice).unwrap_or(&[]).iter().enumerate() {
        if !e["req"].is_object() {
            if e["id"].is_string() {
                waiting.push(e.clone());
            }
            continue;
        }
        if i <= want {
            on = out.len();
        }
        let id = e["id"].as_str().map(str::to_string);
        let dirty = id.is_some() || e["dirty"] == true;
        out.push((id, e["req"].clone(), dirty));
    }
    (out, on, waiting)
}

/// Postman's key/value table: enable box, key, value, description; typing in the last empty row
/// adds a row; "Bulk Edit" switches to `key:value` lines. With `vars`, {{variables}} in keys
/// and values are colored and show their value on hover. Returns true if changed.
#[allow(clippy::too_many_arguments)]
fn kv_table(ui: &mut egui::Ui, p: &Palette, rows: &mut Value, id: &str, files: bool, bulk: &mut Bulk, heads: (&str, &str), vars: Option<&HashMap<String, String>>) -> bool {
    kv_table_ex(ui, p, rows, id, files, bulk, heads, vars, false)
}

/// The key/value table; with `mask`, values whose key looks secret (token, password…) show as dots.
#[allow(clippy::too_many_arguments)]
fn kv_table_ex(ui: &mut egui::Ui, p: &Palette, rows: &mut Value, id: &str, files: bool, bulk: &mut Bulk, heads: (&str, &str), vars: Option<&HashMap<String, String>>, mask: bool) -> bool {
    if !rows.is_array() {
        *rows = json!([]);
    }
    let no_vars: HashMap<String, String> = HashMap::new();
    let vm = vars.unwrap_or(&no_vars);
    let mut changed = false;
    let in_bulk = bulk.as_ref().is_some_and(|b| b.0 == id);
    if in_bulk {
        if let Some((_, text, from)) = bulk.as_mut() {
            // The rows changed elsewhere (the URL box, a cURL import): the text follows.
            let list = rows.as_array().map(Vec::as_slice).unwrap_or(&[]);
            if bulk_text(&bulk_rows(text, from)) != bulk_text(list) {
                *text = bulk_text(list);
                *from = list.to_vec();
            }
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("Mỗi dòng một cặp key:value. Bắt đầu dòng bằng // để tắt nó.")).size(11.5).color(p.fg3));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.link(tr("Sửa dạng bảng")).clicked() {
                    *bulk = None;
                }
            });
        });
        if let Some((_, text, from)) = bulk.as_mut() {
            if ui.add(egui::TextEdit::multiline(text).font(egui::TextStyle::Monospace).desired_rows(8).desired_width(f32::INFINITY).code_editor()).changed() {
                *rows = json!(bulk_rows(text, from));
                changed = true;
            }
        }
        return changed;
    }
    let arr = rows.as_array_mut().unwrap();
    let w = ui.available_width();
    let xs = kv_columns(w);
    // One grid: no gap between the rows (each row's fields added the spacing a second time).
    let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.y, 0.0);
    let mut remove = None;
    let border = p.border;
    let (head, _) = ui.allocate_exact_size(egui::vec2(w, 28.0), egui::Sense::hover());
    ui.painter().rect(head, egui::CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 }, p.bg2, Stroke::new(1.0, border), egui::StrokeKind::Inside);
    for (i, t) in ["", heads.0, heads.1, tr("Mô tả")].iter().enumerate() {
        ui.painter().text(egui::pos2(head.left() + xs[i] + 8.0, head.center().y), egui::Align2::LEFT_CENTER, *t, egui::FontId::new(12.0, crate::theme::semibold()), p.fg2);
        if i > 0 {
            ui.painter().vline(head.left() + xs[i], head.y_range(), Stroke::new(1.0, border));
        }
    }
    // The names of path variables come from the URL: there is nothing to edit in bulk.
    if id != "pathvars" {
        let bulk_r = egui::Rect::from_min_size(egui::pos2(head.right() - 96.0, head.top()), egui::vec2(92.0, 28.0));
        let hidden = mask && arr.iter().any(secret_row);
        let br = ui.interact(bulk_r, ui.scope_id().with((id, "bulk")), egui::Sense::click());
        if hidden {
            br.on_hover_text(tr("Chữ ở đây hiện mọi giá trị: bấm con mắt để hiện giá trị bí mật trước"));
        } else if br.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            *bulk = Some((id.to_string(), bulk_text(arr), arr.clone()));
        }
        ui.painter().text(bulk_r.right_center() - egui::vec2(6.0, 0.0), egui::Align2::RIGHT_CENTER, tr("Sửa hàng loạt"), egui::FontId::proportional(11.5), if hidden { kit::disabled_fg(p) } else { p.accent });
    }
    let n = arr.len();
    let mut add_row: Option<Value> = None;
    for i in 0..=n {
        let phantom = i == n;
        let (row, _) = ui.allocate_exact_size(egui::vec2(w, 30.0), egui::Sense::hover());
        let hov = ui.rect_contains_pointer(row);
        if hov && !phantom {
            ui.painter().rect_filled(row, 0.0, p.bg2.gamma_multiply(0.6));
        }
        let last = i == n;
        // Up 1 px: shares the line above it instead of drawing a second one.
        let lined = egui::Rect::from_min_max(row.min - egui::vec2(0.0, 1.0), row.max);
        ui.painter().rect_stroke(lined, if last { egui::CornerRadius { nw: 0, ne: 0, sw: 6, se: 6 } } else { egui::CornerRadius::ZERO }, Stroke::new(1.0, border), egui::StrokeKind::Inside);
        for x in &xs[1..4] {
            ui.painter().vline(row.left() + x, row.y_range(), Stroke::new(1.0, border));
        }
        let cell = |k: usize| egui::Rect::from_min_max(egui::pos2(row.left() + xs[k], row.top()), egui::pos2(row.left() + xs[k + 1], row.bottom()));
        let mut blank = json!({ "key": "", "value": "", "description": "", "enabled": true });
        let r: &mut Value = if phantom { &mut blank } else { &mut arr[i] };
        let mut row_changed = false;
        ui.push_id((id, i), |ui| {
            if !phantom {
                let mut on = r["enabled"].as_bool() != Some(false);
                if ui.put(egui::Rect::from_center_size(cell(0).center(), egui::vec2(18.0, ui.spacing().interact_size.y)), egui::Checkbox::without_text(&mut on)).changed() {
                    r["enabled"] = json!(on);
                    row_changed = true;
                }
            }
            let is_file = files && r["type"].as_str() == Some("file");
            for (k, key, hint) in [(1usize, "key", heads.0), (2, "value", heads.1), (3, "description", tr("Mô tả"))] {
                // 8 px in, as the headings.
                let mut rect = cell(k).shrink2(egui::vec2(4.0, 2.0));
                rect.min.x += 4.0;
                if files && k == 1 {
                    // Text / File switch at the end of the key cell.
                    let sw = egui::Rect::from_min_size(egui::pos2(rect.right() - 40.0, rect.top()), egui::vec2(40.0, rect.height()));
                    rect.max.x -= 44.0;
                    let resp = ui.interact(sw, ui.scope_id().with("tf"), egui::Sense::click());
                    ui.painter().text(sw.center(), egui::Align2::CENTER_CENTER, if is_file { tr("Tệp ▾") } else { tr("Chữ ▾") }, egui::FontId::proportional(11.0), if resp.hovered() { p.accent } else { p.fg3 });
                    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        r["type"] = json!(if is_file { "text" } else { "file" });
                        row_changed = true;
                    }
                }
                if is_file && k == 2 {
                    let src = r["src"].as_str().unwrap_or("").to_string();
                    let label = if src.is_empty() { tr("Chọn tệp…").to_string() } else { std::path::Path::new(&src).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or(src.clone()) };
                    if ui.put(rect, egui::Button::new(RichText::new(label).size(12.0)).small()).on_hover_text(&src).clicked() {
                        if let Some(f) = rfd::FileDialog::new().pick_file() {
                            r["src"] = json!(f.to_string_lossy());
                            row_changed = true;
                        }
                    }
                    continue;
                }
                // A number or true / false (imported files have them) shows as text: the box was empty.
                let mut s = row_text(&r[key]);
                let font = if k == 3 { egui::TextStyle::Body } else { egui::TextStyle::Monospace };
                let hide = mask && k == 2 && secret_row(r);
                let has_var = k != 3 && !hide && vars.is_some() && s.contains("{{");
                let font_id = font.resolve(ui.style());
                let mut lay = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, _w: f32| ui.fonts_mut(|f| f.layout_job(var_job(buf.as_str(), vm, p, font_id.clone())));
                let mut te = egui::TextEdit::singleline(&mut s).frame(egui::Frame::NONE).align(egui::Align2::LEFT_CENTER).font(font);
                // Only the empty last row says what goes where: "Description" on every row read as text.
                if phantom {
                    te = te.hint_text(RichText::new(hint).color(p.fg3.gamma_multiply(0.7)));
                }
                if has_var {
                    te = te.layouter(&mut lay);
                }
                if hide {
                    te = te.password(true);
                }
                let resp = ui.put(rect, te);
                if resp.changed() {
                    r[key] = json!(s);
                    row_changed = true;
                }
                if has_var {
                    vars_hover(resp, &s, vm, p);
                }
            }
            if !phantom && hov {
                let del = egui::Rect::from_center_size(cell(4).center() - egui::vec2(0.0, 0.0), egui::vec2(20.0, 20.0));
                let resp = ui.interact(del, ui.scope_id().with("del"), egui::Sense::click());
                crate::icons::paint(ui, del, "trash", 13.0, if resp.hovered() { kit::bad_text(p) } else { p.fg3 });
                if resp.on_hover_text(tr("Xoá")).clicked() {
                    remove = Some(i);
                }
            }
        });
        if row_changed {
            changed = true;
            if phantom {
                add_row = Some(blank.clone());
            }
        }
    }
    ui.spacing_mut().item_spacing.y = gap;
    ui.add_space(gap);
    if let Some(r) = add_row {
        arr.push(r);
    }
    if let Some(i) = remove {
        arr.remove(i);
        changed = true;
    }
    changed
}

fn body_ui(ui: &mut egui::Ui, p: &Palette, b: &mut Value, bulk: &mut Bulk, vars: &HashMap<String, String>) {
    if !b.is_object() {
        *b = json!({ "mode": "none", "raw": "", "rawLang": "json", "urlencoded": [], "formdata": [], "graphql": { "query": "", "variables": "" } });
    }
    const MODES: [(&str, &str); 6] = [("none", "none"), ("formdata", "form-data"), ("urlencoded", "x-www-form-urlencoded"), ("raw", "raw"), ("binary", "binary"), ("graphql", "GraphQL")];
    let mode = b["mode"].as_str().unwrap_or("none").to_string();
    let idx = MODES.iter().position(|m| m.0 == mode).unwrap_or(0);
    // The language and Beautify go to the next line when the six modes take the whole row.
    ui.horizontal_wrapped(|ui| {
        let labels: Vec<&str> = MODES.iter().map(|m| m.1).collect();
        if ui.available_width() < 500.0 {
            // The six side by side are wider than a split pane.
            egui::ComboBox::from_id_salt("body-mode-pick").selected_text(labels[idx]).width(190.0).show_ui(ui, |ui| {
                for (k, l) in MODES {
                    if ui.selectable_label(mode == k, l).clicked() {
                        b["mode"] = json!(k);
                    }
                }
            });
        } else if let Some(i) = kit::segmented(ui, p, "body-mode", idx, &labels) {
            b["mode"] = json!(MODES[i].0);
        }
        if mode == "raw" {
            ui.add_space(8.0);
            let mut lang = raw_lang(b).to_string();
            let was = lang.clone();
            egui::ComboBox::from_id_salt("raw-lang").selected_text(RichText::new(lang.to_uppercase()).color(p.accent)).width(110.0).show_ui(ui, |ui| {
                for l in ["json", "text", "javascript", "html", "xml"] {
                    ui.selectable_value(&mut lang, l.to_string(), l.to_uppercase());
                }
            });
            if lang != was {
                b["rawLang"] = json!(lang);
            }
            if (lang == "json" || lang == "xml") && kit::btn(ui, p, "", tr("Định dạng đẹp")).on_hover_text(tr("Thụt lề body; thứ tự khoá và các {{biến}} giữ nguyên")).clicked() {
                let src = b["raw"].as_str().unwrap_or("");
                let done = if lang == "json" { crate::apix::pretty_json(src, false) } else { crate::apix::pretty_xml(src) };
                match done {
                    Some(x) => b["raw"] = json!(x),
                    None => kit::toast(ui.ctx(), kit::Kind::Error, tf(format!("Không định dạng được: {} không hợp lệ (ngoặc, dấu nháy hoặc thẻ không khớp)", lang.to_uppercase()))),
                }
            }
        }
    });
    ui.add_space(6.0);
    match mode.as_str() {
        "raw" => {
            let lang = raw_lang(b).to_string();
            let mut s = b["raw"].as_str().unwrap_or("").to_string();
            if lang == "json" && !s.trim().is_empty() {
                // {{variables}} may stand for numbers: check the JSON with them replaced.
                let probe = regex::Regex::new(r"\{\{[^}]*\}\}").map(|re| re.replace_all(&s, "0").into_owned()).unwrap_or_else(|_| s.clone());
                if let Err(e) = serde_json::from_str::<Value>(&probe) {
                    ui.label(RichText::new(tf(format!("⚠ JSON không hợp lệ: {e}"))).size(12.0).color(kit::bad_text(p)));
                }
            }
            let is_json = lang == "json";
            let mut lay = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap: f32| {
                let job = if is_json { json_job(buf.as_str(), p) } else { egui::text::LayoutJob::simple(buf.as_str().to_string(), egui::FontId::monospace(12.5), p.fg, wrap) };
                let mut job = with_vars(job, vars, p);
                job.wrap.max_width = wrap;
                ui.fonts_mut(|f| f.layout_job(job))
            };
            egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(8).show(ui, |ui| {
                let o = egui::TextEdit::multiline(&mut s).font(egui::TextStyle::Monospace).code_editor().frame(egui::Frame::NONE).desired_rows(10).desired_width(f32::INFINITY).layouter(&mut lay).show(ui);
                if o.response.changed() {
                    b["raw"] = json!(s);
                }
                // The value of the {{variable}} under the pointer.
                if let Some(pos) = o.response.hover_pos() {
                    let ci = o.galley.cursor_from_pos(pos - o.galley_pos).index.0;
                    let bi = s.char_indices().nth(ci).map_or(s.len(), |(i, _)| i);
                    if let Some((_, _, name)) = crate::apix::var_spans(&s).into_iter().find(|(a, e, _)| bi >= *a && bi < *e) {
                        o.response.response.clone().on_hover_ui_at_pointer(|ui| var_line(ui, p, &name, vars));
                    }
                }
            });
        }
        "urlencoded" => {
            kv_table(ui, p, &mut b["urlencoded"], "urlenc", false, bulk, ("Key", "Value"), Some(vars));
        }
        "formdata" => {
            kv_table(ui, p, &mut b["formdata"], "formdata", true, bulk, ("Key", "Value"), Some(vars));
        }
        "binary" => {
            let path = b["file"].as_str().unwrap_or("").to_string();
            ui.horizontal(|ui| {
                if kit::btn(ui, p, "file", if path.is_empty() { tr("Chọn tệp") } else { tr("Đổi tệp") }).clicked() {
                    if let Some(f) = rfd::FileDialog::new().pick_file() {
                        b["file"] = json!(f.to_string_lossy());
                    }
                }
                if path.is_empty() {
                    ui.label(RichText::new(tr("Nội dung tệp được gửi làm body.")).color(p.fg3));
                } else {
                    let size = std::fs::metadata(&path).map(|m| crate::onedrive::fmt_size(m.len())).unwrap_or_else(|_| tr("không tìm thấy").into());
                    // The size first, at the right: a long path pushed it out of the pane.
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(size).color(p.fg3));
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.add(egui::Label::new(RichText::new(&path).monospace()).truncate()).on_hover_text(&path);
                        });
                    });
                }
            });
        }
        "graphql" => {
            ui.columns(2, |cols| {
                for (i, (k, rows)) in [("query", 12), ("variables", 12)].into_iter().enumerate() {
                    let ui = &mut cols[i];
                    section_label(ui, p, if k == "query" { "QUERY" } else { tr("BIẾN GRAPHQL") });
                    let mut s = b["graphql"][k].as_str().unwrap_or("").to_string();
                    if ui.add(egui::TextEdit::multiline(&mut s).font(egui::TextStyle::Monospace).code_editor().desired_rows(rows).desired_width(f32::INFINITY)).changed() {
                        b["graphql"][k] = json!(s);
                    }
                    // Variables that do not read as JSON are sent as {} (see build): say so.
                    if k == "variables" {
                        if let Some(e) = graphql_vars_problem(&s) {
                            ui.label(RichText::new(tf(format!("⚠ JSON không hợp lệ: {e}"))).size(12.0).color(kit::bad_text(p)));
                        }
                    }
                }
            });
        }
        _ => {
            ui.add_space(10.0);
            ui.vertical_centered(|ui| ui.label(RichText::new(tr("Request này không có body")).color(p.fg3)));
        }
    }
}

/// Why GraphQL variables would not be sent: they do not read as JSON ({{variables}} counted
/// as numbers). None for empty text or valid JSON.
fn graphql_vars_problem(s: &str) -> Option<String> {
    if s.trim().is_empty() {
        return None;
    }
    let probe = regex::Regex::new(r"\{\{[^}]*\}\}").map(|re| re.replace_all(s, "0").into_owned()).unwrap_or_else(|_| s.to_string());
    serde_json::from_str::<Value>(&probe).err().map(|e| e.to_string())
}

const AUTH_TYPES: [(&str, &str, &str); 6] = [
    ("inherit", "Kế thừa auth từ thư mục cha", "Dùng auth của thư mục hoặc collection chứa request này."),
    ("none", "Không dùng auth", "Request này không dùng xác thực nào."),
    ("bearer", "Bearer Token", "Gửi Authorization: Bearer <token>."),
    ("basic", "Basic Auth", "Gửi tên đăng nhập và mật khẩu, mã hoá base64."),
    ("apikey", "API Key", "Gửi một cặp key/value trong header hoặc query string."),
    ("oauth2", "OAuth 2.0", "Lấy access token từ một token URL, rồi gửi nó dạng Bearer token."),
];

/// The auth form. `of`: whose auth it is: "request", "folder" or "collection" (which has nothing
/// to inherit from).
fn auth_ui(ui: &mut egui::Ui, p: &Palette, a: &mut Value, vars: &HashMap<String, String>, token: &mut Option<Pending>, of: &str) {
    let request = of == "request";
    if !a.is_object() {
        *a = json!({ "type": "inherit" });
    }
    let ty = a["type"].as_str().unwrap_or("inherit").to_string();
    // A narrow pane keeps room for the fields.
    // Narrower still (a split pane), the fields go under the type.
    let stack = ui.available_width() < 480.0;
    let left_w = if stack { ui.available_width() } else if ui.available_width() < 640.0 { 170.0 } else { 250.0 };
    let body = |ui: &mut egui::Ui| {
        ui.vertical(|ui| {
            ui.set_width(left_w);
            section_label(ui, p, tr("KIỂU AUTH"));
            let cur = AUTH_TYPES.iter().find(|x| x.0 == ty).copied().unwrap_or(AUTH_TYPES[0]);
            egui::ComboBox::from_id_salt("auth-type").selected_text(tr(cur.1)).width(left_w - 12.0).truncate().show_ui(ui, |ui| {
                for (k, l, _) in AUTH_TYPES.into_iter().filter(|x| of != "collection" || x.0 != "inherit") {
                    if ui.selectable_label(ty == k, tr(l)).clicked() {
                        a["type"] = json!(k);
                    }
                }
            });
            ui.add_space(6.0);
            let help = match cur.0 {
                "inherit" if !request => tr("Dùng auth của thư mục cha hoặc collection."),
                "none" if !request => tr("Các request kế thừa không gửi auth nào."),
                _ => tr(cur.2),
            };
            ui.label(RichText::new(help).size(12.0).color(p.fg3));
            ui.add_space(4.0);
            ui.label(RichText::new(tr("Giá trị có thể dùng {{biến}}.")).size(11.5).color(p.fg3));
        });
        if stack {
            ui.add_space(10.0);
        } else {
            ui.add_space(16.0);
            let (sep, _) = ui.allocate_exact_size(egui::vec2(1.0, 120.0), egui::Sense::hover());
            ui.painter().vline(sep.center().x, sep.y_range(), Stroke::new(1.0, p.border));
            ui.add_space(16.0);
        }
        ui.vertical(|ui| {
            match ty.as_str() {
                "bearer" => auth_field(ui, p, a, ["bearer", "token"], "Token", true),
                "basic" => {
                    auth_field(ui, p, a, ["basic", "username"], tr("Tên đăng nhập"), false);
                    auth_field(ui, p, a, ["basic", "password"], tr("Mật khẩu"), true);
                }
                "apikey" => {
                    auth_field(ui, p, a, ["apikey", "key"], "Key", false);
                    auth_field(ui, p, a, ["apikey", "value"], "Value", true);
                    let cur = a["apikey"]["in"].as_str().unwrap_or("header").to_string();
                    if let Some(k) = radio_row(ui, p, tr("Thêm vào"), &cur, [("header", "Header"), ("query", "Query Params")]) {
                        if !a["apikey"].is_object() {
                            a["apikey"] = json!({});
                        }
                        a["apikey"]["in"] = json!(k);
                    }
                }
                "oauth2" => {
                    if !a["oauth2"].is_object() {
                        a["oauth2"] = json!({ "grant": "client_credentials", "clientAuth": "header" });
                    }
                    ui.horizontal(|ui| {
                        left_label(ui, RichText::new(tr("Kiểu cấp quyền")).color(p.fg2), 120.0, 26.0);
                        let g = a["oauth2"]["grant"].as_str().unwrap_or("client_credentials").to_string();
                        egui::ComboBox::from_id_salt("oa-grant").selected_text(if g == "password" { "Password Credentials" } else { "Client Credentials" }).width(ui.available_width().clamp(100.0, 220.0)).truncate().show_ui(ui, |ui| {
                            if ui.selectable_label(g != "password", "Client Credentials").clicked() {
                                a["oauth2"]["grant"] = json!("client_credentials");
                            }
                            if ui.selectable_label(g == "password", "Password Credentials").clicked() {
                                a["oauth2"]["grant"] = json!("password");
                            }
                        });
                    });
                    auth_field(ui, p, a, ["oauth2", "accessTokenUrl"], "Access Token URL", false);
                    auth_field(ui, p, a, ["oauth2", "clientId"], "Client ID", false);
                    auth_field(ui, p, a, ["oauth2", "clientSecret"], "Client Secret", true);
                    auth_field(ui, p, a, ["oauth2", "scope"], "Scope", false);
                    if a["oauth2"]["grant"] == "password" {
                        auth_field(ui, p, a, ["oauth2", "username"], tr("Tên đăng nhập"), false);
                        auth_field(ui, p, a, ["oauth2", "password"], tr("Mật khẩu"), true);
                    }
                    let cur = a["oauth2"]["clientAuth"].as_str().unwrap_or("header").to_string();
                    if let Some(k) = radio_row(ui, p, "Client auth", &cur, [("header", tr("Header Basic auth")), ("body", tr("Trong body"))]) {
                        a["oauth2"]["clientAuth"] = json!(k);
                    }
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        let busy = token.is_some();
                        if ui.add_enabled(!busy, |ui: &mut egui::Ui| kit::primary_btn(ui, p, "", if busy { tr("Đang lấy token…") } else { tr("Lấy access token mới") })).clicked() {
                            let o = &a["oauth2"];
                            let r = |k: &str| resolve(o[k].as_str().unwrap_or(""), vars);
                            let mut used = vec!["accessTokenUrl", "clientId", "clientSecret", "scope"];
                            if o["grant"] == "password" {
                                used.extend(["username", "password"]);
                            }
                            if used.iter().any(|k| r(k).contains(crate::apix::MASK)) {
                                kit::toast(ui.ctx(), kit::Kind::Error, masked_send_text("OAuth 2.0"));
                                return;
                            }
                            let mut form = vec![("grant_type".to_string(), if o["grant"] == "password" { "password".to_string() } else { "client_credentials".to_string() })];
                            if !r("scope").is_empty() {
                                form.push(("scope".into(), r("scope")));
                            }
                            if o["grant"] == "password" {
                                form.push(("username".into(), r("username")));
                                form.push(("password".into(), r("password")));
                            }
                            let mut headers = vec![json!(["Content-Type", "application/x-www-form-urlencoded"]), json!(["Accept", "application/json"])];
                            if o["clientAuth"] == "body" {
                                form.push(("client_id".into(), r("clientId")));
                                form.push(("client_secret".into(), r("clientSecret")));
                            } else {
                                use base64::Engine;
                                headers.push(json!(["Authorization", format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{}:{}", r("clientId"), r("clientSecret"))))]));
                            }
                            let body = form.iter().map(|(k, v)| format!("{}={}", enc(k), enc(v))).collect::<Vec<_>>().join("&");
                            let spec = json!({ "method": "POST", "url": r("accessTokenUrl"), "headers": headers, "body": body, "timeout": 30000, "follow": true, "verify": true });
                            *token = Some(backend::spawn(ui.ctx(), send_request(spec)));
                        }
                        if busy {
                            kit::spinner(ui, 14.0, p.accent);
                        }
                    });
                    auth_field(ui, p, a, ["oauth2", "accessToken"], tr("Token hiện tại"), true);
                }
                "inherit" | "none" => {
                    ui.add_space(20.0);
                    ui.label(RichText::new(if ty == "none" && !request { tr("Chọn một kiểu auth để dùng chung cho mọi request bên trong.") } else if ty == "none" { tr("Request này không gửi auth nào.") } else { tr("Auth lấy từ thư mục cha hoặc collection.") }).color(p.fg3));
                }
                _ => {}
            }
        });
    };
    if stack {
        ui.vertical(body);
    } else {
        ui.horizontal_top(body);
    }
}

/// Two choices behind a label, one under the other when the pane is too narrow for both (side by
/// side they widened the whole page past its right edge). Returns the one clicked.
fn radio_row(ui: &mut egui::Ui, p: &Palette, label: &str, cur: &str, choices: [(&'static str, &str); 2]) -> Option<&'static str> {
    let mut picked = None;
    ui.horizontal_top(|ui| {
        left_label(ui, RichText::new(label).color(p.fg2), 120.0, 26.0);
        let narrow = ui.available_width() < 270.0;
        let mut add = |ui: &mut egui::Ui| {
            for (k, l) in choices {
                if ui.radio(cur == k, l).clicked() {
                    picked = Some(k);
                }
            }
        };
        if narrow {
            ui.vertical(|ui| add(ui));
        } else {
            add(ui);
        }
    });
    picked
}

fn auth_field(ui: &mut egui::Ui, p: &Palette, a: &mut Value, path: [&str; 2], label: &str, secret: bool) {
    ui.horizontal(|ui| {
        left_label(ui, RichText::new(label).color(p.fg2), 120.0, 26.0);
        let mut s = a[path[0]][path[1]].as_str().unwrap_or("").to_string();
        if ui.add(egui::TextEdit::singleline(&mut s).align(egui::Align2::LEFT_CENTER).password(secret).font(egui::TextStyle::Monospace).desired_width(ui.available_width().clamp(80.0, 380.0))).changed() {
            if !a[path[0]].is_object() {
                a[path[0]] = json!({});
            }
            a[path[0]][path[1]] = json!(s);
        }
    });
}

fn settings_ui(ui: &mut egui::Ui, p: &Palette, req: &mut Value) {
    if !req["settings"].is_object() {
        req["settings"] = json!({});
    }
    let s = &mut req["settings"];
    let row = |ui: &mut egui::Ui, title: &str, help: &str, add: &mut dyn FnMut(&mut egui::Ui)| {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                // The switches stay near their texts in a wide window.
                ui.set_width((ui.available_width() - 180.0).clamp(240.0, 460.0));
                ui.label(RichText::new(title).family(crate::theme::semibold()));
                ui.label(RichText::new(help).size(12.0).color(p.fg3));
            });
            add(ui);
        });
        ui.add_space(8.0);
    };
    let mut follow = s["followRedirects"].as_bool() != Some(false);
    row(ui, tr("Tự động theo chuyển hướng"), tr("Theo các phản hồi HTTP 3xx như chuyển hướng (tối đa 10 lần)."), &mut |ui| {
        ui.checkbox(&mut follow, "");
    });
    let mut verify = s["verifySsl"].as_bool() != Some(false);
    row(ui, tr("Kiểm tra chứng chỉ SSL"), tr("Tắt đi với máy chủ cục bộ dùng chứng chỉ tự ký."), &mut |ui| {
        ui.checkbox(&mut verify, "");
    });
    let mut timeout = s["timeout"].as_u64().unwrap_or(0);
    row(ui, tr("Thời gian chờ request"), tr("Tính bằng mili giây; 0 dùng mặc định (60 s)."), &mut |ui| {
        ui.add(egui::DragValue::new(&mut timeout).range(0..=600_000).speed(100).suffix(" ms"));
    });
    if follow != (s["followRedirects"].as_bool() != Some(false)) {
        s["followRedirects"] = json!(follow);
    }
    if verify != (s["verifySsl"].as_bool() != Some(false)) {
        s["verifySsl"] = json!(verify);
    }
    if timeout != s["timeout"].as_u64().unwrap_or(0) {
        s["timeout"] = json!(timeout);
    }
    ui.label(RichText::new(tr("Mô tả")).family(crate::theme::semibold()));
    let mut text = req["description"].as_str().unwrap_or("").to_string();
    let w = ui.available_width().min(640.0);
    if ui.add(egui::TextEdit::multiline(&mut text).hint_text(tr("Ghi chú cho request này (đi theo khi xuất ra Postman)")).desired_rows(3).desired_width(w)).changed() {
        req["description"] = json!(text);
    }
}

const SOURCES: [(&str, &str); 6] = [("status", "Status code"), ("time", "Response time (ms)"), ("size", "Size (bytes)"), ("header", "Header"), ("json", "JSON value"), ("body", "Body text")];
/// The test sources as the Tests tab shows them (the names in `SOURCES` stay in the test labels).
fn source_ui(k: &str) -> &'static str {
    match k {
        "time" => tr("Thời gian phản hồi (ms)"),
        "size" => tr("Kích thước (byte)"),
        "header" => "Header",
        "json" => tr("Giá trị JSON"),
        "body" => tr("Chữ trong body"),
        _ => tr("Mã trạng thái"),
    }
}
const OPS: [&str; 9] = ["equals", "not equals", "contains", "not contains", "greater than", "less than", "exists", "not exists", "matches regex"];

fn tests_ui(ui: &mut egui::Ui, p: &Palette, req: &mut Value) {
    if !req["assertions"].is_array() {
        req["assertions"] = json!([]);
    }
    ui.label(RichText::new(tr("Các kiểm tra chạy với mọi phản hồi; kết quả hiện ở Kết quả test và trong Runner.")).size(12.0).color(p.fg3));
    ui.horizontal_wrapped(|ui| {
        section_label(ui, p, tr("THÊM NHANH"));
        for (label, row) in [
            (tr("Status là 200"), json!({ "source": "status", "op": "equals", "value": "200" })),
            ("Status < 400", json!({ "source": "status", "op": "less than", "value": "400" })),
            (tr("Thời gian < 1000 ms"), json!({ "source": "time", "op": "less than", "value": "1000" })),
            (tr("Body là JSON"), json!({ "source": "header", "path": "content-type", "op": "contains", "value": "json" })),
            (tr("Có trường JSON"), json!({ "source": "json", "path": "data.id", "op": "exists", "value": "" })),
        ] {
            if ui.add(egui::Button::new(RichText::new(format!("+ {label}")).size(12.0)).corner_radius(10)).clicked() {
                let mut r = row;
                r["enabled"] = json!(true);
                if r.get("path").is_none() {
                    r["path"] = json!("");
                }
                req["assertions"].as_array_mut().unwrap().push(r);
            }
        }
    });
    ui.add_space(6.0);
    let arr = req["assertions"].as_array_mut().unwrap();
    let mut remove = None;
    let (src_w, path_w, op_w, val_w) = test_columns(ui.available_width());
    egui::Grid::new("tests-grid").num_columns(6).min_col_width(18.0).spacing([8.0, 6.0]).show(ui, |ui| {
        for (h, w) in [("", 18.0), (tr("Kiểm tra"), src_w), (tr("Header / đường dẫn JSON"), path_w), (tr("Phép so"), op_w), (tr("Mong đợi"), val_w), ("", 18.0)] {
            head_label(ui, p, h, w);
        }
        ui.end_row();
        for (i, r) in arr.iter_mut().enumerate() {
            ui.push_id(i, |ui| {
                let mut on = r["enabled"].as_bool() != Some(false);
                if ui.checkbox(&mut on, "").changed() {
                    r["enabled"] = json!(on);
                }
            });
            let src = r["source"].as_str().unwrap_or("status").to_string();
            egui::ComboBox::from_id_salt(("t-src", i)).selected_text(source_ui(&src)).width(src_w).truncate().show_ui(ui, |ui| {
                for (k, _) in SOURCES {
                    if ui.selectable_label(src == k, source_ui(k)).clicked() {
                        r["source"] = json!(k);
                    }
                }
            });
            let mut path = r["path"].as_str().unwrap_or("").to_string();
            let needs_path = src == "header" || src == "json";
            if ui.add_enabled_ui(needs_path, |ui| ui.add_sized([path_w, 26.0], egui::TextEdit::singleline(&mut path).align(egui::Align2::LEFT_CENTER).font(egui::TextStyle::Monospace).hint_text(if src == "json" { "data.items[0].id" } else if src == "header" { "content-type" } else { "" }))).inner.changed() {
                r["path"] = json!(path);
            }
            let op = r["op"].as_str().unwrap_or("equals").to_string();
            egui::ComboBox::from_id_salt(("t-op", i)).selected_text(&op).width(op_w).truncate().show_ui(ui, |ui| {
                for o in OPS {
                    if ui.selectable_label(op == o, o).clicked() {
                        r["op"] = json!(o);
                    }
                }
            });
            let mut v = r["value"].as_str().unwrap_or("").to_string();
            if ui.add_enabled_ui(op != "exists" && op != "not exists", |ui| ui.add_sized([val_w, 26.0], egui::TextEdit::singleline(&mut v).align(egui::Align2::LEFT_CENTER).font(egui::TextStyle::Monospace))).inner.changed() {
                r["value"] = json!(v);
            }
            if kit::icon_btn(ui, p, "trash", tr("Bỏ")).clicked() {
                remove = Some(i);
            }
            ui.end_row();
        }
    });
    if let Some(i) = remove {
        arr.remove(i);
    }
    if kit::btn(ui, p, "plus", tr("Thêm kiểm tra")).clicked() {
        arr.push(json!({ "enabled": true, "source": "status", "path": "", "op": "equals", "value": "200" }));
    }
    ui.add_space(6.0);
    ui.label(RichText::new(tr("Đường dẫn JSON: tên nối bằng dấu chấm và [chỉ số], vd. data.items[0].name hoặc $.token. Số được so như số.")).size(11.5).color(p.fg3));
}

/// A column heading cut to its column (full text on hover), so it never widens the column.
fn head_label(ui: &mut egui::Ui, p: &Palette, text: &str, w: f32) {
    let shown = kit::elide(ui, text, w, 12.0);
    let r = ui.label(RichText::new(&shown).size(12.0).color(p.fg3));
    if shown != text {
        r.on_hover_text(text);
    }
}

fn captures_ui(ui: &mut egui::Ui, p: &Palette, req: &mut Value) {
    if !req["captures"].is_array() {
        req["captures"] = json!([]);
    }
    ui.label(RichText::new(tr("Sau mỗi phản hồi, chép giá trị vào biến của môi trường đang dùng (hoặc Globals khi không dùng môi trường nào) — vd. token đăng nhập cho các request sau.")).size(12.0).color(p.fg3));
    ui.add_space(6.0);
    let arr = req["captures"].as_array_mut().unwrap();
    let mut remove = None;
    // The columns share the pane: the delete buttons were out of a narrow one.
    let room = (ui.available_width() - 24.0 - 24.0 - 4.0 * 8.0 - 8.0).max(240.0);
    let (var_w, src_w, path_w) = ((room * 0.3).min(200.0), (room * 0.27).min(140.0), (room * 0.43).min(340.0));
    egui::Grid::new("cap-grid").num_columns(5).min_col_width(18.0).spacing([8.0, 6.0]).show(ui, |ui| {
        for (h, w) in [("", 18.0), (tr("Biến"), var_w), (tr("Lấy từ"), src_w), (tr("Đường dẫn JSON / tên header"), path_w), ("", 18.0)] {
            head_label(ui, p, h, w);
        }
        ui.end_row();
        for (i, r) in arr.iter_mut().enumerate() {
            ui.push_id(i, |ui| {
                let mut on = r["enabled"].as_bool() != Some(false);
                if ui.checkbox(&mut on, "").changed() {
                    r["enabled"] = json!(on);
                }
            });
            let mut var = r["var"].as_str().unwrap_or("").to_string();
            // Sized: in a narrow pane the grid shrank the box to a few pixels.
            if ui.add_sized([var_w, 26.0], egui::TextEdit::singleline(&mut var).align(egui::Align2::LEFT_CENTER).font(egui::TextStyle::Monospace).hint_text("token")).changed() {
                r["var"] = json!(var);
            }
            let src = r["source"].as_str().unwrap_or("json").to_string();
            egui::ComboBox::from_id_salt(("c-src", i)).selected_text(match src.as_str() { "header" => "Header", "status" => tr("Mã trạng thái"), "body" => tr("Toàn bộ body"), _ => tr("Giá trị JSON") }).width(src_w).truncate().show_ui(ui, |ui| {
                for (k, l) in [("json", tr("Giá trị JSON")), ("header", "Header"), ("status", tr("Mã trạng thái")), ("body", tr("Toàn bộ body"))] {
                    if ui.selectable_label(src == k, l).clicked() {
                        r["source"] = json!(k);
                    }
                }
            });
            let mut path = r["path"].as_str().unwrap_or("").to_string();
            if ui.add_enabled_ui(src == "json" || src == "header", |ui| ui.add_sized([path_w, 26.0], egui::TextEdit::singleline(&mut path).align(egui::Align2::LEFT_CENTER).font(egui::TextStyle::Monospace).hint_text("data.access_token"))).inner.changed() {
                r["path"] = json!(path);
            }
            if kit::icon_btn(ui, p, "trash", tr("Bỏ")).clicked() {
                remove = Some(i);
            }
            ui.end_row();
        }
    });
    if let Some(i) = remove {
        arr.remove(i);
    }
    if kit::btn(ui, p, "plus", tr("Thêm biến")).clicked() {
        arr.push(json!({ "enabled": true, "var": "", "source": "json", "path": "" }));
    }
}

/// `a.b[0].c` (an optional `$.` in front) inside a JSON value.
fn json_path<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    let path = path.trim().trim_start_matches('$').trim_start_matches('.');
    let mut cur = v;
    if path.is_empty() {
        return Some(cur);
    }
    for part in path.split('.') {
        let (name, rest) = match part.find('[') {
            Some(i) => (&part[..i], &part[i..]),
            None => (part, ""),
        };
        if !name.is_empty() {
            cur = cur.get(name)?;
        }
        for idx in rest.split('[').skip(1) {
            let n: usize = idx.strip_suffix(']')?.trim().parse().ok()?;
            cur = cur.get(n)?;
        }
    }
    Some(cur)
}

/// A table row's field as text: empty for null (an imported file may hold numbers).
fn row_text(v: &Value) -> String {
    if v.is_null() { String::new() } else { value_text(v) }
}

/// A JSON value as plain text (a string without its quotes).
fn value_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// A JSON value at a path: a plain path ("data.items[0].id") first; else full JSONPath
/// ("$..id", "items[*].name", "items[-1]", "['a.b']"). Several matches read as a JSON array.
fn json_value(v: &Value, path: &str) -> Option<String> {
    // "$..id" read as a plain path lost its dots and gave the top level's id only.
    let plain = !path.contains("..") && !path.contains('*');
    if let Some(x) = json_path(v, path).filter(|_| plain) {
        return Some(value_text(x));
    }
    let (found, _) = crate::apix::json_query_capped(v, path, 1_000, crate::apix::QUERY_NODES).ok()?;
    match found.len() {
        0 => None,
        1 => Some(value_text(&found[0])),
        _ => Some(Value::Array(found).to_string()),
    }
}

/// The value a check or capture reads from the response (None = not there).
#[cfg(test)]
fn response_value(source: &str, path: &str, resp: &Value) -> Option<String> {
    response_value_in(source, path, resp, &mut None)
}

/// `response_value` with the JSON body parsed once for all the checks of a response.
fn response_value_in(source: &str, path: &str, resp: &Value, parsed: &mut Option<Option<Value>>) -> Option<String> {
    match source {
        "status" => Some(resp["status"].as_u64().unwrap_or(0).to_string()),
        "time" => Some(resp["ms"].as_u64().unwrap_or(0).to_string()),
        "size" => Some(resp["size"].as_u64().unwrap_or(0).to_string()),
        "header" => resp["headers"].as_array().and_then(|a| a.iter().find(|h| h[0].as_str().is_some_and(|k| k.eq_ignore_ascii_case(path.trim())))).and_then(|h| h[1].as_str()).map(str::to_string),
        "json" => parsed.get_or_insert_with(|| serde_json::from_str::<Value>(resp["body"].as_str().unwrap_or("")).ok()).as_ref().and_then(|v| json_value(v, path)),
        _ => Some(resp["body"].as_str().unwrap_or("").to_string()),
    }
}

fn run_tests(req: &Value, resp: &Value) -> Vec<TestResult> {
    let mut out = vec![];
    let mut parsed = None;
    for a in req["assertions"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
        if a["enabled"].as_bool() == Some(false) {
            continue;
        }
        let src = a["source"].as_str().unwrap_or("status");
        let path = a["path"].as_str().unwrap_or("");
        let op = a["op"].as_str().unwrap_or("equals");
        let want = a["value"].as_str().unwrap_or("");
        let got = response_value_in(src, path, resp, &mut parsed);
        let num = |s: &str| s.trim().parse::<f64>().ok();
        // "200" equals "200.0": numbers compare as numbers, both ways.
        let same = |g: &str| g == want || matches!((num(g), num(want)), (Some(x), Some(y)) if x == y);
        let ok = match (op, &got) {
            ("exists", g) => g.is_some(),
            ("not exists", g) => g.is_none(),
            (_, None) => false,
            ("equals", Some(g)) => same(g),
            ("not equals", Some(g)) => !same(g),
            ("contains", Some(g)) => g.contains(want),
            ("not contains", Some(g)) => !g.contains(want),
            ("greater than", Some(g)) => matches!((num(g), num(want)), (Some(x), Some(y)) if x > y),
            ("less than", Some(g)) => matches!((num(g), num(want)), (Some(x), Some(y)) if x < y),
            ("matches regex", Some(g)) => regex::Regex::new(want).is_ok_and(|re| re.is_match(g)),
            _ => false,
        };
        let name = SOURCES.iter().find(|s| s.0 == src).map_or(src, |s| s.1);
        let label = match op {
            "exists" | "not exists" => format!("{name} {path} {op}"),
            _ if path.is_empty() => format!("{name} {op} {want}"),
            _ => format!("{name} {path} {op} {want}"),
        };
        let actual = got.map(|g| if g.chars().count() > 120 { format!("{}…", g.chars().take(120).collect::<String>()) } else { g }).unwrap_or_else(|| "(missing)".into());
        out.push((label, ok, actual));
    }
    out
}

/// Copies response values into the active environment (or globals). Returns the names set.
fn apply_captures(state: &mut Value, req: &Value, resp: &Value) -> Vec<String> {
    let mut set = vec![];
    let mut parsed = None;
    for c in req["captures"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
        let var = c["var"].as_str().unwrap_or("").trim().to_string();
        if c["enabled"].as_bool() == Some(false) || var.is_empty() {
            continue;
        }
        let Some(v) = response_value_in(c["source"].as_str().unwrap_or("json"), c["path"].as_str().unwrap_or(""), resp, &mut parsed) else { continue };
        let active = state["activeEnv"].clone();
        let rows: &mut Value = match state["environments"].as_array_mut().and_then(|a| a.iter_mut().find(|e| e["id"] == active && !active.is_null())) {
            Some(env) => &mut env["values"],
            None => &mut state["globals"],
        };
        if !rows.is_array() {
            *rows = json!([]);
        }
        let arr = rows.as_array_mut().unwrap();
        match capture_row(arr, &var) {
            Some(i) => {
                arr[i]["value"] = json!(v);
                arr[i]["enabled"] = json!(true);
            }
            None => arr.push(json!({ "key": var, "value": v, "enabled": true })),
        }
        set.push(var);
    }
    set
}

/// The row a captured value goes to: the one sending uses (the last enabled row of that name,
/// see add_kv), else the last disabled one; None adds a row.
fn capture_row(rows: &[Value], var: &str) -> Option<usize> {
    let named = |r: &Value| r["key"].as_str().map(str::trim) == Some(var);
    rows.iter().rposition(|r| named(r) && r["enabled"].as_bool() != Some(false)).or_else(|| rows.iter().rposition(named))
}

const LANGS: [&str; 9] =["cURL", "JavaScript – fetch", "Node.js – axios", "Python – requests", "Go – net/http", "PowerShell", "HTTPie", "C# – HttpClient", "Rust – reqwest"];

/// A code snippet that sends the built request.
fn gen_code(spec: &Value, lang: &str) -> String {
    let method = spec["method"].as_str().unwrap_or("GET");
    // An address starting with "-" would be read as an option of curl or HTTPie.
    let url = spec["url"].as_str().unwrap_or("");
    let url = &if url.starts_with('-') { format!("http://{url}") } else { url.to_string() };
    // An imported collection may hold any text here: bare in a command only when it is a word.
    let plain_method = !method.is_empty() && method.chars().all(|c| c.is_ascii_alphabetic());
    let headers: Vec<(String, String)> = spec["headers"].as_array().map(|a| a.iter().map(|h| (h[0].as_str().unwrap_or("").to_string(), h[1].as_str().unwrap_or("").to_string())).collect()).unwrap_or_default();
    let multipart = spec["multipart"].as_array().cloned().unwrap_or_default();
    let body = spec["body"].as_str().unwrap_or("");
    let file = spec["file"].as_str().unwrap_or("");
    let headers_nomp: Vec<&(String, String)> = headers.iter().filter(|(k, _)| !(multipart.len() > 0 && k.eq_ignore_ascii_case("content-type"))).collect();
    let sq = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
    let dq = |s: &str| serde_json::to_string(s).unwrap_or_default();
    // Basic auth from "Copy as" (variables kept): the snippet encodes it.
    let file_name = |f: &str| std::path::Path::new(f).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let basic: Option<String> = spec["basic"].as_array().map(|b| format!("{}:{}", b[0].as_str().unwrap_or(""), b[1].as_str().unwrap_or("")));
    match lang {
        "cURL" => {
            let mut o = format!("curl --location --request {} {}", if plain_method { method.to_string() } else { sq(method) }, sq(url));
            // curl reads [ ] and { } in an address as ranges and lists ({{variables}} are filled in first).
            let mut at = 0;
            let mut bare = String::new();
            for (a, b, _) in crate::apix::var_spans(url) {
                bare.push_str(&url[at..a]);
                at = b;
            }
            bare.push_str(&url[at..]);
            if bare.contains(['[', ']', '{', '}']) {
                o.push_str(" --globoff");
            }
            for (k, v) in &headers_nomp {
                o.push_str(&format!(" \\\n  --header {}", sq(&format!("{k}: {v}"))));
            }
            if let Some(b) = &basic {
                o.push_str(&format!(" \\\n  --user {}", sq(b)));
            }
            for m in &multipart {
                let k = m["key"].as_str().unwrap_or("");
                match m["file"].as_str() {
                    Some(f) => o.push_str(&format!(" \\\n  --form {}", sq(&format!("{k}=@\"{}\"", f.replace('\\', "\\\\").replace('"', "\\\""))))),
                    None => {
                        // With --form a value starting with @ or < would send a local file, and one
                        // with quotes or ";type=" would be read as more than a text.
                        let v = m["value"].as_str().unwrap_or("");
                        o.push_str(&format!(" \\\n  {} {}", if v.starts_with(['@', '<', '"']) || v.contains(';') { "--form-string" } else { "--form" }, sq(&format!("{k}={v}"))));
                    }
                }
            }
            if !file.is_empty() {
                o.push_str(&format!(" \\\n  --data-binary {}", sq(&format!("@{file}"))));
            } else if !body.is_empty() && multipart.is_empty() {
                o.push_str(&format!(" \\\n  --data-raw {}", sq(body)));
            }
            o
        }
        "JavaScript – fetch" => {
            let mut o = String::from("const headers = new Headers();\n");
            for (k, v) in &headers_nomp {
                o.push_str(&format!("headers.append({}, {});\n", dq(k), dq(v)));
            }
            if let Some(b) = &basic {
                o.push_str(&format!("headers.append(\"Authorization\", \"Basic \" + btoa({}));\n", dq(b)));
            }
            let mut body_line = String::new();
            if !multipart.is_empty() {
                o.push_str("\nconst body = new FormData();\n");
                for m in &multipart {
                    match m["file"].as_str() {
                        Some(f) => o.push_str(&format!("body.append({}, fileInput.files[0], {});\n", dq(m["key"].as_str().unwrap_or("")), dq(f))),
                        None => o.push_str(&format!("body.append({}, {});\n", dq(m["key"].as_str().unwrap_or("")), dq(m["value"].as_str().unwrap_or("")))),
                    }
                }
                body_line = "  body,\n".into();
            } else if !file.is_empty() {
                o.push_str("\n// The file to send, picked in an <input type=\"file\">\nconst body = fileInput.files[0];\n");
                body_line = "  body,\n".into();
            } else if !body.is_empty() {
                o.push_str(&format!("\nconst body = {};\n", dq(body)));
                body_line = "  body,\n".into();
            }
            o.push_str(&format!("\nconst response = await fetch({}, {{\n  method: {},\n  headers,\n{body_line}  redirect: \"follow\",\n}});\nconsole.log(await response.text());", dq(url), dq(method)));
            o
        }
        "Node.js – axios" => {
            let mut o = String::from("const axios = require('axios');\n\n");
            let data = if !multipart.is_empty() {
                o.push_str("const FormData = require('form-data');\nconst fs = require('fs');\nconst data = new FormData();\n");
                for m in &multipart {
                    match m["file"].as_str() {
                        Some(f) => o.push_str(&format!("data.append({}, fs.createReadStream({}));\n", dq(m["key"].as_str().unwrap_or("")), dq(f))),
                        None => o.push_str(&format!("data.append({}, {});\n", dq(m["key"].as_str().unwrap_or("")), dq(m["value"].as_str().unwrap_or("")))),
                    }
                }
                o.push('\n');
                "  data,\n".to_string()
            } else if !file.is_empty() {
                o.push_str("const fs = require('fs');\n\n");
                format!("  data: fs.createReadStream({}),\n", dq(file))
            } else if !body.is_empty() {
                format!("  data: {},\n", dq(body))
            } else {
                String::new()
            };
            o.push_str(&format!("const response = await axios.request({{\n  method: {},\n  url: {},\n  headers: {{\n", dq(&method.to_lowercase()), dq(url)));
            for (k, v) in &headers_nomp {
                o.push_str(&format!("    {}: {},\n", dq(k), dq(v)));
            }
            if !multipart.is_empty() {
                o.push_str("    ...data.getHeaders(),\n");
            }
            o.push_str("  },\n");
            if let Some((u, pw)) = basic.as_deref().and_then(|b| b.split_once(':')) {
                o.push_str(&format!("  auth: {{ username: {}, password: {} }},\n", dq(u), dq(pw)));
            }
            o.push_str(&format!("{data}}});\nconsole.log(JSON.stringify(response.data));"));
            o
        }
        "Python – requests" => {
            let mut o = format!("import requests\n\nurl = {}\nheaders = {{\n", dq(url));
            for (k, v) in &headers_nomp {
                o.push_str(&format!("    {}: {},\n", dq(k), dq(v)));
            }
            o.push_str("}\n");
            let mut args = String::from("headers=headers");
            if let Some((u, pw)) = basic.as_deref().and_then(|b| b.split_once(':')) {
                args.push_str(&format!(", auth=({}, {})", dq(u), dq(pw)));
            }
            if !multipart.is_empty() {
                // One list: a dict keeps only the last part of a name. (None, text) is a text part, so
                // the body is multipart without a file too.
                o.push_str("files = [\n");
                for m in &multipart {
                    let k = dq(m["key"].as_str().unwrap_or(""));
                    match m["file"].as_str() {
                        Some(f) => o.push_str(&format!("    ({k}, open({}, \"rb\")),\n", dq(f))),
                        None => o.push_str(&format!("    ({k}, (None, {})),\n", dq(m["value"].as_str().unwrap_or("")))),
                    }
                }
                o.push_str("]\n");
                args.push_str(", files=files");
            } else if !file.is_empty() {
                o.push_str(&format!("data = open({}, \"rb\")\n", dq(file)));
                args.push_str(", data=data");
            } else if !body.is_empty() {
                o.push_str(&format!("payload = {}\n", dq(body)));
                args.push_str(", data=payload");
            }
            o.push_str(&format!("\nresponse = requests.request({}, url, {args})\nprint(response.status_code)\nprint(response.text)", dq(method)));
            o
        }
        "Go – net/http" => {
            let form = !multipart.is_empty();
            let part_file = multipart.iter().any(|m| m["file"].is_string());
            let imports: Vec<&str> = [(form || !file.is_empty(), "bytes"), (true, "fmt"), (true, "io"), (form, "mime/multipart"), (true, "net/http"), (part_file || (!form && !file.is_empty()), "os"), (!form && file.is_empty(), "strings")].iter().filter(|x| x.0).map(|x| x.1).collect();
            let mut o = String::from("package main\n\nimport (\n");
            for x in imports {
                o.push_str(&format!("  \"{x}\"\n"));
            }
            o.push_str(")\n\nfunc main() {\n");
            let check = |pad: &str| format!("{pad}if err != nil {{\n{pad}  panic(err)\n{pad}}}\n");
            if form {
                o.push_str("  payload := &bytes.Buffer{}\n  writer := multipart.NewWriter(payload)\n");
                for m in &multipart {
                    let k = dq(m["key"].as_str().unwrap_or(""));
                    match m["file"].as_str() {
                        Some(f) => o.push_str(&format!("  {{\n    data, err := os.ReadFile({})\n{}    part, err := writer.CreateFormFile({k}, {})\n{}    part.Write(data)\n  }}\n", dq(f), check("    "), dq(&file_name(f)), check("    "))),
                        None => o.push_str(&format!("  writer.WriteField({k}, {})\n", dq(m["value"].as_str().unwrap_or("")))),
                    }
                }
                o.push_str("  writer.Close()\n");
            } else if !file.is_empty() {
                o.push_str(&format!("  data, err := os.ReadFile({})\n{}  payload := bytes.NewReader(data)\n", dq(file), check("  ")));
            } else {
                o.push_str(&format!("  payload := strings.NewReader({})\n", dq(body)));
            }
            o.push_str(&format!("  req, err := http.NewRequest({}, {}, payload)\n{}", dq(method), dq(url), check("  ")));
            for (k, v) in &headers_nomp {
                o.push_str(&format!("  req.Header.Add({}, {})\n", dq(k), dq(v)));
            }
            if form {
                o.push_str("  req.Header.Set(\"Content-Type\", writer.FormDataContentType())\n");
            }
            if let Some((u, pw)) = basic.as_deref().and_then(|b| b.split_once(':')) {
                o.push_str(&format!("  req.SetBasicAuth({}, {})\n", dq(u), dq(pw)));
            }
            o.push_str("\n  res, err := http.DefaultClient.Do(req)\n  if err != nil {\n    panic(err)\n  }\n  defer res.Body.Close()\n  body, _ := io.ReadAll(res.Body)\n  fmt.Println(res.Status)\n  fmt.Println(string(body))\n}");
            o
        }
        "PowerShell" => {
            // PowerShell ends a '…' string at curly quotes too; any of them doubled is one of it.
            let psq = |s: &str| {
                let mut o = String::from("'");
                for c in s.chars() {
                    if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}') {
                        o.push(c);
                    }
                    o.push(c);
                }
                o.push('\'');
                o
            };
            let method = if plain_method { method.to_string() } else { psq(method) };
            let mut o = String::from("$headers = @{\n");
            for (k, v) in headers_nomp.iter().filter(|(k, _)| !k.eq_ignore_ascii_case("content-type")) {
                o.push_str(&format!("    {} = {}\n", psq(k), psq(v)));
            }
            if let Some(b) = &basic {
                o.push_str(&format!("    'Authorization' = 'Basic ' + [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes({}))\n", psq(b)));
            }
            o.push_str("}\n");
            let ct = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-type")).map(|(_, v)| v.clone());
            let mut args = format!("-Uri {} -Method {method} -Headers $headers", psq(url));
            if !multipart.is_empty() {
                o.push_str("$form = @{\n");
                // Parts of one name go into a list: the same key twice is an error.
                let mut parts: Vec<(&str, Vec<String>)> = vec![];
                for m in &multipart {
                    let k = m["key"].as_str().unwrap_or("");
                    let v = match m["file"].as_str() {
                        Some(f) => format!("(Get-Item {})", psq(f)),
                        None => psq(m["value"].as_str().unwrap_or("")),
                    };
                    match parts.iter_mut().find(|x| x.0 == k) {
                        Some(x) => x.1.push(v),
                        None => parts.push((k, vec![v])),
                    }
                }
                for (k, v) in parts {
                    let v = if let [one] = v.as_slice() { one.clone() } else { format!("@({})", v.join(", ")) };
                    o.push_str(&format!("    {} = {v}\n", psq(k)));
                }
                o.push_str("}\n");
                args.push_str(" -Form $form");
            } else if !file.is_empty() {
                args.push_str(&format!(" -InFile {}", psq(file)));
            } else if !body.is_empty() {
                // Not a here-string: a body line starting with '@ would end it and run what follows.
                o.push_str(&format!("$body = {}\n", psq(body)));
                args.push_str(" -Body $body");
            }
            if let (Some(ct), true) = (ct, multipart.is_empty()) {
                args.push_str(&format!(" -ContentType {}", psq(&ct)));
            }
            o.push_str(&format!("\n$response = Invoke-RestMethod {args}\n$response | ConvertTo-Json -Depth 10"));
            o
        }
        "HTTPie" => {
            // HTTPie reads "name:=…", "name=@file"… as other kinds of item: such characters in a
            // name, or first in a value, are escaped. --form without a file would send urlencoded.
            let key = |s: &str| s.chars().flat_map(|c| if ":=@;".contains(c) { vec!['\\', c] } else { vec![c] }).collect::<String>();
            let val = |s: &str| if s.starts_with([':', '=', '@', ';']) { format!("\\{s}") } else { s.to_string() };
            let method = if plain_method { method.to_string() } else { sq(method) };
            let mut o = String::new();
            if !body.is_empty() && multipart.is_empty() && file.is_empty() {
                o.push_str(&format!("printf %s {} | ", sq(body)));
            }
            o.push_str(&format!("http {}{}{method} {}", basic.as_ref().map(|b| format!("--auth {} ", sq(b))).unwrap_or_default(), if multipart.is_empty() { "" } else { "--multipart " }, sq(url)));
            for (k, v) in &headers_nomp {
                o.push_str(&format!(" \\\n  {}", sq(&format!("{}:{}", key(k), val(v)))));
            }
            for m in &multipart {
                match m["file"].as_str() {
                    Some(f) => o.push_str(&format!(" \\\n  {}", sq(&format!("{}@{f}", key(m["key"].as_str().unwrap_or("")))))),
                    None => o.push_str(&format!(" \\\n  {}", sq(&format!("{}={}", key(m["key"].as_str().unwrap_or("")), val(m["value"].as_str().unwrap_or("")))))),
                }
            }
            if !file.is_empty() {
                o.push_str(&format!(" < {}", sq(file)));
            }
            o
        }
        "Rust – reqwest" => {
            let mut o = String::from("// Cargo.toml: reqwest = { version = \"0.12\", features = [\"multipart\"] }, tokio = { version = \"1\", features = [\"full\"] }\n\n#[tokio::main]\nasync fn main() -> Result<(), Box<dyn std::error::Error>> {\n    let client = reqwest::Client::new();\n");
            if !multipart.is_empty() {
                o.push_str("    let form = reqwest::multipart::Form::new()");
                for m in &multipart {
                    let k = rust_str(m["key"].as_str().unwrap_or(""));
                    match m["file"].as_str() {
                        Some(f) => {
                            let name = std::path::Path::new(f).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                            o.push_str(&format!("\n        .part({k}, reqwest::multipart::Part::bytes(std::fs::read({})?).file_name({}))", rust_str(f), rust_str(&name)));
                        }
                        None => o.push_str(&format!("\n        .text({k}, {})", rust_str(m["value"].as_str().unwrap_or("")))),
                    }
                }
                o.push_str(";\n");
            }
            let m = if METHODS.contains(&method) { format!("reqwest::Method::{method}") } else { format!("reqwest::Method::from_bytes({}.as_bytes())?", rust_str(method)) };
            o.push_str(&format!("    let response = client\n        .request({m}, {})\n", rust_str(url)));
            for (k, v) in &headers_nomp {
                o.push_str(&format!("        .header({}, {})\n", rust_str(k), rust_str(v)));
            }
            if let Some((u, pw)) = basic.as_deref().and_then(|b| b.split_once(':')) {
                o.push_str(&format!("        .basic_auth({}, Some({}))\n", rust_str(u), rust_str(pw)));
            }
            if !multipart.is_empty() {
                o.push_str("        .multipart(form)\n");
            } else if !file.is_empty() {
                o.push_str(&format!("        .body(std::fs::read({})?)\n", rust_str(file)));
            } else if !body.is_empty() {
                o.push_str(&format!("        .body({})\n", rust_str(body)));
            }
            o.push_str("        .send()\n        .await?;\n    println!(\"{}\", response.status());\n    println!(\"{}\", response.text().await?);\n    Ok(())\n}");
            o
        }
        _ => {
            let mut o = String::from("using var client = new HttpClient();\n");
            o.push_str(&format!("var request = new HttpRequestMessage(new HttpMethod({}), {});\n", dq(method), dq(url)));
            let ct = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-type")).map(|(_, v)| v.clone()).unwrap_or_else(|| "text/plain".into());
            for (k, v) in headers.iter().filter(|(k, _)| !k.eq_ignore_ascii_case("content-type")) {
                o.push_str(&format!("request.Headers.TryAddWithoutValidation({}, {});\n", dq(k), dq(v)));
            }
            if let Some(b) = &basic {
                o.push_str(&format!("request.Headers.Authorization = new System.Net.Http.Headers.AuthenticationHeaderValue(\"Basic\", Convert.ToBase64String(System.Text.Encoding.UTF8.GetBytes({})));\n", dq(b)));
            }
            if !multipart.is_empty() {
                o.push_str("var form = new MultipartFormDataContent();\n");
                for m in &multipart {
                    let k = dq(m["key"].as_str().unwrap_or(""));
                    match m["file"].as_str() {
                        Some(f) => o.push_str(&format!("form.Add(new ByteArrayContent(File.ReadAllBytes({})), {k}, {});\n", dq(f), dq(&file_name(f)))),
                        None => o.push_str(&format!("form.Add(new StringContent({}), {k});\n", dq(m["value"].as_str().unwrap_or("")))),
                    }
                }
                o.push_str("request.Content = form;\n");
            } else if !file.is_empty() {
                o.push_str(&format!("request.Content = new ByteArrayContent(File.ReadAllBytes({}));\nrequest.Content.Headers.TryAddWithoutValidation(\"Content-Type\", {});\n", dq(file), dq(&ct)));
            } else if !body.is_empty() {
                let media = ct.split(';').next().unwrap_or("text/plain").trim().to_string();
                o.push_str(&format!("request.Content = new StringContent({}, System.Text.Encoding.UTF8, {});\n", dq(body), dq(&media)));
            }
            o.push_str("var response = await client.SendAsync(request);\nConsole.WriteLine((int)response.StatusCode);\nConsole.WriteLine(await response.Content.ReadAsStringAsync());");
            o
        }
    }
}

/// Everything needed to send: method, final URL, headers and the body (text, multipart parts or a file).
fn build(req: &Value, vars: &HashMap<String, String>, auth: &Value) -> Value {
    build_with(req, vars, auth, false)
}

/// `template`: for "Copy as": {{variables}} stay as written (none generated), and Basic auth
/// stays a user name and password (`spec["basic"]`) for the snippet to encode.
fn build_with(req: &Value, vars: &HashMap<String, String>, auth: &Value, template: bool) -> Value {
    let r = |s: &str| if template { s.to_string() } else { resolve(s, vars) };
    let enc = |s: &str| if template { enc_keep_vars(s) } else { enc(s) };
    let mut basic = None;
    let mut url = r(req["url"].as_str().unwrap_or(""));
    let vals: Vec<(&str, String)> = req["pathVars"].as_array().map(Vec::as_slice).unwrap_or(&[]).iter().filter_map(|pv| Some((pv["key"].as_str()?, r(&row_text(&pv["value"]))))).collect();
    url = fill_path(&url, &vals);
    if !url.contains("://") && !url.is_empty() && !(template && url.starts_with("{{")) {
        url = format!("http://{url}");
    }
    let mut headers: Vec<(String, String)> = req["headers"]
        .as_array()
        .map(|a| a.iter().filter(|h| h["enabled"].as_bool() != Some(false) && h["key"].as_str().is_some_and(|k| !k.trim().is_empty())).map(|h| (r(h["key"].as_str().unwrap()).trim().to_string(), r(&row_text(&h["value"])))).collect())
        .unwrap_or_default();
    let has = |hs: &Vec<(String, String)>, k: &str| hs.iter().any(|(x, _)| x.eq_ignore_ascii_case(k));
    match auth["type"].as_str().unwrap_or("none") {
        _ if has(&headers, "authorization") => {}
        "bearer" => headers.push(("Authorization".into(), format!("Bearer {}", r(auth["bearer"]["token"].as_str().or(auth["token"].as_str()).unwrap_or(""))))),
        "oauth2" => {
            let tok = r(auth["oauth2"]["accessToken"].as_str().unwrap_or(""));
            if !tok.is_empty() {
                headers.push(("Authorization".into(), format!("Bearer {tok}")));
            }
        }
        "basic" => {
            use base64::Engine;
            let u = r(auth["basic"]["username"].as_str().or(auth["username"].as_str()).unwrap_or(""));
            let pw = r(auth["basic"]["password"].as_str().or(auth["password"].as_str()).unwrap_or(""));
            if template {
                basic = Some(json!([u, pw]));
            } else {
                headers.push(("Authorization".into(), format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{u}:{pw}")))));
            }
        }
        "apikey" => {
            let k = r(auth["apikey"]["key"].as_str().unwrap_or(""));
            let v = r(auth["apikey"]["value"].as_str().unwrap_or(""));
            if auth["apikey"]["in"].as_str() == Some("query") && !k.is_empty() {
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
    let mut extra = serde_json::Map::new();
    match b["mode"].as_str().unwrap_or("none") {
        "raw" => {
            body = r(b["raw"].as_str().unwrap_or(""));
            if !has(&headers, "content-type") {
                let ct = match raw_lang(b) {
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
                .map(|a| a.iter().filter(|x| x["enabled"].as_bool() != Some(false) && x["key"].as_str().is_some_and(|k| !k.is_empty())).map(|x| format!("{}={}", enc(&r(x["key"].as_str().unwrap())), enc(&r(&row_text(&x["value"]))))).collect::<Vec<_>>().join("&"))
                .unwrap_or_default();
            if !has(&headers, "content-type") {
                headers.push(("Content-Type".into(), "application/x-www-form-urlencoded".into()));
            }
        }
        "formdata" => {
            let boundary = format!("----DevSuite{}", &uuid_v4().replace('-', "")[..16]);
            let mut parts = vec![];
            for x in b["formdata"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
                if x["enabled"].as_bool() == Some(false) {
                    continue;
                }
                if let Some(k) = x["key"].as_str().filter(|k| !k.is_empty()) {
                    if x["type"].as_str() == Some("file") {
                        if let Some(src) = x["src"].as_str().filter(|s| !s.is_empty()) {
                            parts.push(json!({ "key": r(k), "file": src }));
                        }
                    } else {
                        parts.push(json!({ "key": r(k), "value": r(&row_text(&x["value"])) }));
                    }
                }
            }
            headers.retain(|(k, _)| !k.eq_ignore_ascii_case("content-type"));
            headers.push(("Content-Type".into(), format!("multipart/form-data; boundary={boundary}")));
            extra.insert("multipart".into(), json!(parts));
            extra.insert("boundary".into(), json!(boundary));
        }
        "binary" => {
            if let Some(f) = b["file"].as_str().filter(|f| !f.is_empty()) {
                extra.insert("file".into(), json!(f));
                if !has(&headers, "content-type") {
                    headers.push(("Content-Type".into(), "application/octet-stream".into()));
                }
            }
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
    let mut spec = json!({ "method": req["method"].as_str().unwrap_or("GET"), "url": url, "headers": headers, "body": body, "timeout": timeout,
            "follow": req["settings"]["followRedirects"].as_bool() != Some(false), "verify": req["settings"]["verifySsl"].as_bool() != Some(false) });
    for (k, v) in extra {
        spec[k] = v;
    }
    if let Some(b) = basic {
        spec["basic"] = b;
    }
    spec
}

/// Like `enc`, but {{variables}} stay as written.
fn enc_keep_vars(s: &str) -> String {
    let mut out = String::new();
    let mut at = 0;
    for (a, b, _) in crate::apix::var_spans(s) {
        out.push_str(&enc(&s[at..a]));
        out.push_str(&s[a..b]);
        at = b;
    }
    out.push_str(&enc(&s[at..]));
    out
}

/// Languages offered by "Copy as" (labels and `gen_code` names).
const COPY_AS: [(&str, &str); 5] = [("cURL", "cURL"), ("fetch (JavaScript)", "JavaScript – fetch"), ("Python requests", "Python – requests"), ("PowerShell Invoke-RestMethod", "PowerShell"), ("Rust reqwest", "Rust – reqwest")];

/// The request as code to paste elsewhere, with the auth that applies to it (its own or the
/// folder's / collection's); {{variables}} stay as written.
fn copy_as(req: &Value, auth: &Value, lang: &str) -> String {
    gen_code(&build_with(req, &HashMap::new(), auth, true), lang)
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

/// A multipart field or file name inside its quotes, escaped as browsers do.
fn part_name(s: &str) -> String {
    s.replace('"', "%22").replace('\r', "%0D").replace('\n', "%0A")
}

/// A file part's type from its name: servers that check it refused an image sent as octet-stream.
fn file_mime(name: &str) -> &'static str {
    match name.rsplit_once('.').map(|x| x.1.to_ascii_lowercase()).as_deref().unwrap_or("") {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "json" => "application/json",
        "xml" => "application/xml",
        "csv" => "text/csv",
        "txt" | "log" => "text/plain",
        "html" | "htm" => "text/html",
        "zip" => "application/zip",
        "mp4" => "video/mp4",
        "mp3" => "audio/mpeg",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        _ => "application/octet-stream",
    }
}

/// The body bytes: text, a file, or multipart parts (files read from disk).
fn body_bytes(spec: &Value) -> Result<Vec<u8>, String> {
    if let Some(parts) = spec["multipart"].as_array() {
        let boundary = spec["boundary"].as_str().unwrap_or("----DevSuite");
        let mut out: Vec<u8> = vec![];
        for p in parts {
            let key = part_name(p["key"].as_str().unwrap_or(""));
            out.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
            match p["file"].as_str() {
                Some(f) => {
                    let name = std::path::Path::new(f).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    out.extend_from_slice(format!("Content-Disposition: form-data; name=\"{key}\"; filename=\"{}\"\r\nContent-Type: {}\r\n\r\n", part_name(&name), file_mime(&name)).as_bytes());
                    out.extend(std::fs::read(f).map_err(|e| format!("{f}: {e}"))?);
                    out.extend_from_slice(b"\r\n");
                }
                None => out.extend_from_slice(format!("Content-Disposition: form-data; name=\"{key}\"\r\n\r\n{}\r\n", p["value"].as_str().unwrap_or("")).as_bytes()),
            }
        }
        out.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
        return Ok(out);
    }
    if let Some(f) = spec["file"].as_str() {
        return std::fs::read(f).map_err(|e| format!("{f}: {e}"));
    }
    Ok(spec["body"].as_str().unwrap_or("").as_bytes().to_vec())
}

/// Why Send cannot go yet (shown on the disabled button), or None.
fn send_blocked(req: &Value) -> Option<&'static str> {
    req["url"].as_str().unwrap_or("").trim().is_empty().then(|| tr("Nhập URL trước"))
}

/// A wait in seconds as "0.4 s", "12 s" or "2 min 05 s".
fn wait_label(secs: f64) -> String {
    let secs = if secs.is_finite() { secs.max(0.0) } else { 0.0 };
    if secs < 10.0 {
        format!("{secs:.1} s")
    } else if secs < 60.0 {
        format!("{} s", secs as u64)
    } else {
        let s = secs as u64;
        format!("{} min {:02} s", s / 60, s % 60)
    }
}

/// The most of a response body kept in memory (Postman's default limit too); the rest is not read.
const MAX_BODY: usize = 50 * 1024 * 1024;

/// The length of `b` without a UTF-8 character cut short at its very end (at most 3 bytes go).
fn utf8_whole_len(b: &[u8]) -> usize {
    match std::str::from_utf8(b) {
        Err(e) if e.error_len().is_none() => e.valid_up_to(),
        _ => b.len(),
    }
}

/// Adds a body chunk to `buf` without going past `max` bytes; true when the chunk did not fit.
fn push_capped(buf: &mut Vec<u8>, chunk: &[u8], max: usize) -> bool {
    let room = max.saturating_sub(buf.len());
    buf.extend_from_slice(&chunk[..chunk.len().min(room)]);
    chunk.len() > room
}

/// A header reqwest would refuse, in plain words, instead of its "builder error".
fn header_problem(name: &str, value: &str) -> Option<String> {
    if reqwest::header::HeaderName::from_bytes(name.as_bytes()).is_err() {
        return Some(tf(format!("Tên header không hợp lệ: \"{}\" (chỉ chữ, số và - _ không dấu, không khoảng trắng)", short(name, 60))));
    }
    // Bytes, not from_str: that one refuses "Việt" too, which goes out as UTF-8 (as curl does).
    if reqwest::header::HeaderValue::from_bytes(value.as_bytes()).is_err() {
        return Some(tf(format!("Giá trị của header \"{name}\" không hợp lệ (có xuống dòng hoặc ký tự điều khiển)")));
    }
    None
}

/// Runs `fut` until it ends or `stop` is notified (None then); dropping it closes its connection.
async fn until_stopped<T>(fut: impl std::future::Future<Output = T>, stop: &tokio::sync::Notify) -> Option<T> {
    use std::future::Future;
    use std::task::Poll;
    let mut fut = std::pin::pin!(fut);
    let mut stopped = std::pin::pin!(stop.notified());
    std::future::poll_fn(|cx| {
        if let Poll::Ready(v) = fut.as_mut().poll(cx) {
            return Poll::Ready(Some(v));
        }
        if stopped.as_mut().poll(cx).is_ready() {
            return Poll::Ready(None);
        }
        Poll::Pending
    })
    .await
}

async fn send_request(spec: Value) -> Result<Value, String> {
    send_request_stoppable(spec, None).await
}

/// `send_request` that ends early when `stop` is notified (Cancel).
async fn send_request_stoppable(spec: Value, stop: Option<std::sync::Arc<tokio::sync::Notify>>) -> Result<Value, String> {
    match stop {
        Some(s) => until_stopped(send_request_now(spec), &s).await.unwrap_or_else(|| Err(tr("Đã huỷ request").to_string())),
        None => send_request_now(spec).await,
    }
}

async fn send_request_now(spec: Value) -> Result<Value, String> {
    for h in spec["headers"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
        if let Some(e) = header_problem(h[0].as_str().unwrap_or(""), h[1].as_str().unwrap_or("")) {
            return Err(e);
        }
    }
    let client = reqwest::Client::builder()
        .redirect(if spec["follow"].as_bool() == Some(false) { reqwest::redirect::Policy::none() } else { reqwest::redirect::Policy::limited(10) })
        .timeout(std::time::Duration::from_millis(spec["timeout"].as_u64().unwrap_or(60_000)))
        .danger_accept_invalid_certs(spec["verify"].as_bool() == Some(false))
        .user_agent("DevSuite")
        .build()
        .map_err(|e| e.to_string())?;
    let method = reqwest::Method::from_bytes(spec["method"].as_str().unwrap_or("GET").as_bytes()).map_err(|e| e.to_string())?;
    let mut rq = client.request(method, spec["url"].as_str().unwrap_or(""));
    for h in spec["headers"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
        rq = rq.header(h[0].as_str().unwrap_or(""), h[1].as_str().unwrap_or("").as_bytes());
    }
    let body = body_bytes(&spec)?;
    if !body.is_empty() {
        rq = rq.body(body);
    }
    let dns = crate::apix::dns_ms(spec["url"].as_str().unwrap_or("")).await;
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
    let wait = start.elapsed().as_secs_f64() * 1000.0;
    let status = r.status();
    let url = r.url().to_string();
    let headers: Vec<(String, String)> = r.headers().iter().map(|(k, v)| (k.to_string(), String::from_utf8_lossy(v.as_bytes()).into_owned())).collect();
    let declared = r.content_length();
    let mut r = r;
    let mut bytes: Vec<u8> = Vec::with_capacity(declared.map_or(0, |n| (n as usize).min(MAX_BODY)));
    let mut truncated = false;
    while let Some(chunk) = r.chunk().await.map_err(|e| e.to_string())? {
        if push_capped(&mut bytes, &chunk, MAX_BODY) {
            truncated = true;
            break;
        }
    }
    let total = start.elapsed().as_secs_f64() * 1000.0;
    let ms = total as u64;
    // An image keeps its bytes (base64) for the Preview and Save; its text would be noise.
    let ct = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-type")).map_or("", |(_, v)| v.as_str());
    let image = crate::apix::is_image(ct, &bytes);
    if truncated && !image {
        // The cut may fall inside a character: drop its first bytes rather than show "�".
        bytes.truncate(utf8_whole_len(&bytes));
    }
    let mut out = json!({ "status": status.as_u16(), "reason": status.canonical_reason().unwrap_or(""), "url": url, "headers": headers,
               "body": if image { String::new() } else { String::from_utf8_lossy(&bytes).into_owned() }, "size": bytes.len(), "ms": ms,
               "timing": { "dns": dns, "wait": wait, "download": (total - wait).max(0.0) } });
    if image && !truncated {
        use base64::Engine;
        out["bodyB64"] = json!(base64::engine::general_purpose::STANDARD.encode(&bytes));
    }
    if truncated {
        out["truncated"] = json!(true);
        if let Some(n) = declared {
            out["fullSize"] = json!(n);
        }
    }
    Ok(out)
}

/// JSON colors: keys, strings, numbers, literals.
fn json_colors(p: &Palette) -> [Color32; 4] {
    if p.dark {
        [Color32::from_rgb(0x9c, 0xdc, 0xfe), Color32::from_rgb(0xce, 0x91, 0x78), Color32::from_rgb(0xb5, 0xce, 0xa8), Color32::from_rgb(0x56, 0x9c, 0xd6)]
    } else {
        [Color32::from_rgb(0x04, 0x51, 0xa5), Color32::from_rgb(0xa3, 0x15, 0x15), Color32::from_rgb(0x09, 0x86, 0x58), Color32::from_rgb(0x00, 0x00, 0xff)]
    }
}

/// JSON with colored keys, strings, numbers and literals.
fn json_job(s: &str, p: &Palette) -> egui::text::LayoutJob {
    let font = egui::FontId::monospace(12.5);
    let [key, string, number, lit] = json_colors(p);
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

/// The params table after the URL changed (rows keep their descriptions and places).
fn sync_params_from_url(req: &mut Value) {
    let old = req["params"].as_array().cloned().unwrap_or_default();
    req["params"] = json!(crate::apix::merge_query_params(&old, req["url"].as_str().unwrap_or("")));
}

/// The URL after the params table changed (the #fragment stays).
fn sync_url_from_params(req: &mut Value) {
    let params = req["params"].as_array().cloned().unwrap_or_default();
    req["url"] = json!(crate::apix::url_with_params(req["url"].as_str().unwrap_or(""), &params));
}

// ---------- cURL ----------

/// Text copied as "cURL (cmd)" from a browser, where every quote is `^"` and every special
/// character has a caret: without them. Other text is left alone; a regex may well have `[^"]`,
/// so it counts only when the very first quote has the caret.
fn cmd_unescape(s: &str) -> String {
    if !s.find(['"', '\'']).is_some_and(|i| s[..i].ends_with('^')) {
        return s.to_string();
    }
    let s = s.replace("^\r\n", " ").replace("^\n", " ");
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        match c {
            '^' => out.extend(it.next()),
            c => out.push(c),
        }
    }
    out
}

/// The text of a bash `$'…'` word up to its closing quote: \n, \t, \xHH, \uXXXX, octal. A
/// browser's "Copy as cURL (bash)" writes every accent and "!" this way.
fn ansi_c(it: &mut std::iter::Peekable<std::str::Chars>) -> String {
    let mut units: Vec<u16> = vec![];
    let mut out: Vec<u8> = vec![];
    // \u escapes come as UTF-16: a pair makes one character.
    let flush = |units: &mut Vec<u16>, out: &mut Vec<u8>| {
        out.extend_from_slice(String::from_utf16_lossy(units).as_bytes());
        units.clear();
    };
    let digits = |it: &mut std::iter::Peekable<std::str::Chars>, max: usize, radix: u32| {
        let mut n: Option<u32> = None;
        for _ in 0..max {
            let Some(d) = it.peek().and_then(|c| c.to_digit(radix)) else { break };
            n = Some(n.unwrap_or(0).wrapping_mul(radix).wrapping_add(d));
            it.next();
        }
        n
    };
    let push = |c: char, out: &mut Vec<u8>| out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
    while let Some(c) = it.next() {
        if c == '\\' && it.peek() == Some(&'u') {
            it.next();
            match digits(it, 4, 16) {
                Some(n) => units.push(n as u16),
                None => {
                    flush(&mut units, &mut out);
                    out.extend_from_slice(b"\\u");
                }
            }
            continue;
        }
        flush(&mut units, &mut out);
        match c {
            '\'' => return String::from_utf8_lossy(&out).into_owned(),
            '\\' => match it.peek().copied() {
                // \xHH and \NNN are bytes: several make one accented letter.
                Some('x') => {
                    it.next();
                    match digits(it, 2, 16) {
                        Some(n) => out.push(n as u8),
                        None => out.extend_from_slice(b"\\x"),
                    }
                }
                Some('U') => {
                    it.next();
                    match digits(it, 8, 16).and_then(char::from_u32) {
                        Some(c) => push(c, &mut out),
                        None => out.extend_from_slice(b"\\U"),
                    }
                }
                Some('0'..='7') => out.push(digits(it, 3, 8).unwrap_or(0) as u8),
                Some(e) => {
                    it.next();
                    match e {
                        'n' => out.push(b'\n'),
                        't' => out.push(b'\t'),
                        'r' => out.push(b'\r'),
                        'a' => out.push(7),
                        'b' => out.push(8),
                        'e' | 'E' => out.push(27),
                        'f' => out.push(12),
                        'v' => out.push(11),
                        o => push(o, &mut out),
                    }
                }
                None => {}
            },
            c => push(c, &mut out),
        }
    }
    flush(&mut units, &mut out);
    String::from_utf8_lossy(&out).into_owned()
}

/// A form value as typed: `%20` and `+` decoded (sending encodes again, so `a%20b` went out as
/// `a%2520b`). Kept as it is when it does not decode to text.
fn form_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |k: usize| b.get(k).and_then(|c| (*c as char).to_digit(16));
        match (b[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
            (b'+', ..) => out.push(b' '),
            (c, ..) => out.push(c),
        }
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

/// Splits a shell command line into words: single and double quotes, backslash escapes and
/// line continuations (`\`, `^` from cmd and the PowerShell backtick).
fn shell_words(s: &str) -> Vec<String> {
    let s = &cmd_unescape(s);
    let s = s.replace("\\\r\n", " ").replace("\\\n", " ").replace("^\r\n", " ").replace("^\n", " ").replace("`\r\n", " ").replace("`\n", " ");
    let mut out = vec![];
    let mut cur = String::new();
    let mut has = false;
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            // Bash's $'…' quoting, with backslash escapes.
            '$' if it.peek() == Some(&'\'') => {
                it.next();
                has = true;
                cur.push_str(&ansi_c(&mut it));
            }
            '\'' => {
                has = true;
                for c in it.by_ref() {
                    if c == '\'' {
                        break;
                    }
                    cur.push(c);
                }
            }
            '"' => {
                has = true;
                while let Some(c) = it.next() {
                    match c {
                        '"' => break,
                        '\\' if matches!(it.peek(), Some('"' | '\\' | '$' | '`')) => cur.push(it.next().unwrap()),
                        _ => cur.push(c),
                    }
                }
            }
            '\\' => {
                if let Some(n) = it.next() {
                    cur.push(n);
                    has = true;
                }
            }
            c if c.is_whitespace() => {
                if has {
                    out.push(std::mem::take(&mut cur));
                    has = false;
                }
            }
            c => {
                cur.push(c);
                has = true;
            }
        }
    }
    if has {
        out.push(cur);
    }
    out
}

/// One line about an imported request: headers, body, auth and settings.
fn curl_summary(req: &Value) -> String {
    let mut parts = vec![format!("{} header", req["headers"].as_array().map_or(0, Vec::len))];
    let body = &req["body"];
    match body["mode"].as_str().unwrap_or("none") {
        "raw" => parts.push(format!("body raw ({})", raw_lang(body))),
        "urlencoded" => parts.push(format!("body urlencoded ({})", body["urlencoded"].as_array().map_or(0, Vec::len))),
        "formdata" => parts.push(format!("body form-data ({})", body["formdata"].as_array().map_or(0, Vec::len))),
        "binary" => parts.push(format!("body binary ({})", body["file"].as_str().unwrap_or(""))),
        _ => {}
    }
    match req["auth"]["type"].as_str() {
        Some("basic") => parts.push("auth Basic".into()),
        Some("bearer") => parts.push("auth Bearer".into()),
        _ => {}
    }
    let st = &req["settings"];
    if st["verifySsl"].as_bool() == Some(false) {
        parts.push(crate::i18n::t("bỏ kiểm tra SSL").into());
    }
    if let Some(ms) = st["timeout"].as_u64().filter(|x| *x > 0) {
        parts.push(format!("timeout {ms} ms"));
    }
    parts.join(" · ")
}

/// Whether pasted text is a curl command ("curl …" or "curl.exe …", any case). Safe on any
/// text: it never cuts inside a character.
fn is_curl_text(text: &str) -> bool {
    let t = text.trim_start();
    let first = t.split_whitespace().next().unwrap_or("");
    let rest = t[first.len()..].trim();
    !rest.is_empty() && (first.eq_ignore_ascii_case("curl") || first.eq_ignore_ascii_case("curl.exe"))
}

/// One curl word of several short options cut after its first letter: ("-X", "POST") for a letter
/// with a value, else the rest as options again ("-s", "-kL").
fn short_option(word: &str) -> Option<(String, String)> {
    let mut it = word.strip_prefix('-')?.chars();
    let c = it.next().filter(|c| *c != '-')?;
    let rest = it.as_str();
    if rest.is_empty() {
        return None;
    }
    let value = "AbcCdDeEFHKmoPQrtTuUwxXyYz".contains(c);
    Some((format!("-{c}"), if value { rest.to_string() } else { format!("-{rest}") }))
}

/// The path of `-F name=@path;type=…`; in quotes it may hold ";" and has `\\` and `\"` escaped.
fn form_path(s: &str) -> String {
    let Some(q) = s.strip_prefix('"') else { return s.split(';').next().unwrap_or(s).to_string() };
    let mut out = String::new();
    let mut it = q.chars();
    while let Some(c) = it.next() {
        match c {
            '"' => break,
            '\\' => match it.next() {
                Some(e @ ('"' | '\\')) => out.push(e),
                Some(e) => out.extend(['\\', e]),
                None => out.push('\\'),
            },
            c => out.push(c),
        }
    }
    out
}

/// Where `curl -T file` sends to: a URL without a file name at its end gets the name of the file.
fn upload_url(url: &str, file: &str) -> String {
    if url.contains(['?', '#']) {
        return url.to_string();
    }
    let host = url.find("://").map_or(0, |i| i + 3);
    let slash = match url[host..].rfind('/') {
        Some(i) if host + i + 1 == url.len() => "",
        Some(_) => return url.to_string(),
        None => "/",
    };
    format!("{url}{slash}{}", enc(file.rsplit(['/', '\\']).next().unwrap_or(file)))
}

/// Fills a request from a `curl …` command (method, URL, headers, body, basic auth).
fn apply_curl(req: &mut Value, cmd: &str) -> Result<(), String> {
    let mut w = shell_words(cmd.trim());
    if !w.first().is_some_and(|x| x.eq_ignore_ascii_case("curl") || x.eq_ignore_ascii_case("curl.exe")) {
        return Err(tr("không phải lệnh curl").into());
    }
    let (mut method, mut url, mut headers, mut data, mut user) = (None::<String>, None::<String>, vec![], vec![], None::<String>);
    // -F fields (text, may name a file) and the files of -d @file.
    let mut form: Vec<(String, bool)> = vec![];
    let mut files: Vec<String> = vec![];
    // -T: the file that is the whole body of a PUT.
    let mut upload: Option<String> = None;
    let mut mixed = false;
    let mut get = false;
    let mut head = false;
    // --data-urlencode pairs, kept unencoded; --url-query parts.
    let mut durl: Vec<(String, String)> = vec![];
    let mut uquery: Vec<String> = vec![];
    let mut bearer: Option<String> = None;
    let (mut insecure, mut follow, mut timeout) = (false, false, None::<u64>);
    let mut i = 1;
    while i < w.len() {
        // Short options in one word (-sX POST, -XPOST, -kL): a letter with a value takes the rest
        // of the word, any other stands alone. Done here, so a value is never split.
        if let Some((first, rest)) = short_option(&w[i]) {
            w[i] = first;
            w.insert(i + 1, rest);
        }
        let a = w[i].clone();
        let mut val = || {
            i += 1;
            w.get(i).cloned().unwrap_or_default()
        };
        match a.as_str() {
            "-X" | "--request" => method = Some(val().to_uppercase()),
            "-H" | "--header" => headers.push(val()),
            "-d" | "--data" | "--data-raw" | "--data-binary" | "--data-ascii" | "--json" => {
                if a == "--json" {
                    headers.push("Content-Type: application/json".into());
                }
                let v = val();
                match v.strip_prefix('@') {
                    Some(path) if a != "--data-raw" => files.push(path.to_string()),
                    _ => data.push(v),
                }
            }
            "--data-urlencode" => {
                let v = val();
                // name=content encodes the content; =content and content encode it all.
                match v.split_once('=') {
                    Some((k, c)) if !k.is_empty() => durl.push((k.to_string(), c.to_string())),
                    Some((_, c)) => durl.push((String::new(), c.to_string())),
                    // name@file
                    None if v.contains('@') => mixed = true,
                    None => durl.push((String::new(), v)),
                }
            }
            "-T" | "--upload-file" => {
                // A second one belongs to a second URL; "-" and "." read stdin.
                mixed |= upload.is_some();
                upload = Some(val()).filter(|f| !f.is_empty());
                mixed |= matches!(upload.as_deref(), Some("-" | "."));
            }
            "--url-query" => uquery.push(val()),
            "--oauth2-bearer" => bearer = Some(val()),
            "-I" | "--head" => head = true,
            "-k" | "--insecure" => insecure = true,
            "-L" | "--location" => follow = true,
            "-m" | "--max-time" => timeout = val().trim().parse::<f64>().ok().map(|s| (s * 1000.0).round() as u64),
            "-F" | "--form" => form.push((val(), true)),
            "--form-string" => form.push((val(), false)),
            "-u" | "--user" => user = Some(val()),
            "-G" | "--get" => get = true,
            "--url" => url = Some(val()),
            "-A" | "--user-agent" => headers.push(format!("User-Agent: {}", val())),
            "-e" | "--referer" => headers.push(format!("Referer: {}", val())),
            "-b" | "--cookie" => headers.push(format!("Cookie: {}", val())),
            // Options with a value this import does not use: the value is skipped, so it is not
            // taken for the URL (`curl --max-redirs 5 https://…` read "5" as the URL).
            "-o" | "--output" | "--connect-timeout" | "-w" | "--write-out" | "--retry" | "-x" | "--proxy" | "--max-redirs" | "--cacert" | "--capath" | "-E" | "--cert" | "--cert-type" | "--key" | "--key-type" | "--pass" | "-c" | "--cookie-jar" | "-D" | "--dump-header" | "--resolve" | "--connect-to" | "--interface" | "--limit-rate" | "-r" | "--range" | "--retry-delay" | "--retry-max-time" | "-U" | "--proxy-user" | "-K" | "--config" | "--trace" | "--trace-ascii" | "--stderr" | "-y" | "--speed-time" | "-Y" | "--speed-limit" | "--keepalive-time" | "--expect100-timeout" | "--happy-eyeballs-timeout-ms" | "--dns-servers" | "--noproxy" | "--proxy-header" | "--ciphers" | "--tls-max" | "--aws-sigv4" | "--unix-socket" | "--abstract-unix-socket" | "-C" | "--continue-at" | "-P" | "--ftp-port" | "-Q" | "--quote" | "-t" | "--telnet-option" | "-z" | "--time-cond" | "--proto" | "--proto-default" | "--proto-redir" | "--output-dir" | "--max-filesize" | "--netrc-file" | "--doh-url" | "--pinnedpubkey" | "--request-target" | "--etag-save" | "--etag-compare" | "--tls13-ciphers" | "--curves" | "--socks4" | "--socks4a" | "--socks5" | "--socks5-hostname" | "--preproxy" | "--crlfile" | "--local-port" => {
                val();
            }
            s if s.starts_with('-') => {}
            s => {
                if url.is_none() {
                    url = Some(s.to_string());
                }
            }
        }
        i += 1;
    }
    let mut url = url.ok_or_else(|| tr("lệnh không có URL").to_string())?;
    // A file is a body only on its own; its text cannot be put into a form, a query or beside other data.
    let file = files.pop();
    mixed |= upload.is_some() && (file.is_some() || !data.is_empty() || !durl.is_empty() || !form.is_empty());
    mixed |= !files.is_empty() || file.as_deref() == Some("-") || (file.is_some() && (get || !data.is_empty() || !durl.is_empty() || !form.is_empty()));
    mixed |= form.iter().any(|(f, read)| *read && f.split_once('=').is_some_and(|(_, v)| v.starts_with('<')));
    if mixed {
        return Err(tr("chưa nhập được lệnh lấy một phần dữ liệu từ tệp hoặc stdin; chỉ nhận một tệp làm cả body (--data-binary @tệp, -T tệp) hoặc tệp trong form (-F tên=@tệp)").into());
    }
    if let Some(f) = &upload {
        url = upload_url(&url, f);
    }
    let enc_pair = |(k, v): &(String, String)| if k.is_empty() { enc(v) } else { format!("{k}={}", enc(v)) };
    if !uquery.is_empty() {
        let q: Vec<String> = uquery.iter().map(|x| x.split_once('=').map_or_else(|| enc(x), |(k, v)| format!("{k}={}", enc(v)))).collect();
        url = format!("{url}{}{}", if url.contains('?') { "&" } else { "?" }, q.join("&"));
    }
    if get && (!data.is_empty() || !durl.is_empty()) {
        let q: Vec<String> = data.drain(..).chain(durl.drain(..).map(|p| enc_pair(&p))).collect();
        url = format!("{url}{}{}", if url.contains('?') { "&" } else { "?" }, q.join("&"));
    }
    let method = method.unwrap_or_else(|| {
        if head {
            "HEAD".into()
        } else if upload.is_some() {
            "PUT".into()
        } else if file.is_some() || !data.is_empty() || !form.is_empty() || !durl.is_empty() {
            "POST".into()
        } else {
            "GET".into()
        }
    });
    req["method"] = json!(method);
    req["url"] = json!(url);
    let mut ctype = String::new();
    if file.is_some() && !headers.iter().any(|h| h.split_once(':').is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case("content-type"))) {
        // What curl sends for -d and --data-binary.
        headers.push("Content-Type: application/x-www-form-urlencoded".into());
    }
    let hs: Vec<Value> = headers
        .iter()
        .filter_map(|h| h.split_once(':'))
        .map(|(k, v)| {
            if k.trim().eq_ignore_ascii_case("content-type") {
                ctype = v.trim().to_lowercase();
            }
            json!({ "key": k.trim(), "value": v.trim(), "enabled": true })
        })
        .collect();
    req["headers"] = json!(hs);
    let mut body = json!({ "mode": "none", "raw": "", "rawLang": "json", "urlencoded": [], "formdata": [], "graphql": { "query": "", "variables": "" } });
    if !form.is_empty() {
        body["mode"] = json!("formdata");
        body["formdata"] = json!(form
            .iter()
            .filter_map(|(f, read)| f.split_once('=').map(|(k, v)| (k, v, v.strip_prefix('@').filter(|_| *read))))
            .map(|(k, v, path)| match path {
                // -F file=@path;type=image/png: a file part.
                Some(path) => json!({ "key": k, "type": "file", "src": form_path(path), "value": "", "enabled": true }),
                None => json!({ "key": k, "value": v, "enabled": true }),
            })
            .collect::<Vec<_>>());
    } else if let Some(f) = upload.or(file) {
        body["mode"] = json!("binary");
        body["file"] = json!(f);
    } else if !data.is_empty() || !durl.is_empty() {
        let joined = data.join("&");
        let looks_form = ctype.is_empty() && !joined.trim_start().starts_with(['{', '[', '<']) && (joined.contains('=') || joined.is_empty());
        let named = durl.iter().all(|p| !p.0.is_empty());
        if ctype.contains("x-www-form-urlencoded") || (looks_form && named) {
            body["mode"] = json!("urlencoded");
            let mut rows: Vec<Value> = joined
                .split('&')
                .filter(|x| !x.is_empty())
                .map(|kv| {
                    let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
                    json!({ "key": form_decode(k), "value": form_decode(v), "enabled": true })
                })
                .collect();
            // --data-urlencode values stay as typed: sending encodes them.
            rows.extend(durl.iter().map(|(k, v)| json!({ "key": k, "value": v, "enabled": true })));
            body["urlencoded"] = json!(rows);
        } else {
            let joined = data.iter().cloned().chain(durl.iter().map(enc_pair)).collect::<Vec<_>>().join("&");
            body["mode"] = json!("raw");
            body["raw"] = json!(joined);
            let lang = if ctype.contains("xml") {
                "xml"
            } else if ctype.contains("json") || joined.trim_start().starts_with(['{', '[']) {
                "json"
            } else {
                "text"
            };
            body["rawLang"] = json!(lang);
        }
    }
    req["body"] = body;
    if let Some(u) = user {
        let (name, pass) = u.split_once(':').unwrap_or((&u, ""));
        req["auth"] = json!({ "type": "basic", "basic": { "username": name, "password": pass } });
    } else if let Some(tok) = bearer {
        req["auth"] = json!({ "type": "bearer", "bearer": { "token": tok } });
    }
    if insecure || follow || timeout.is_some() {
        if !req["settings"].is_object() {
            req["settings"] = json!({});
        }
        if insecure {
            req["settings"]["verifySsl"] = json!(false);
        }
        if follow {
            req["settings"]["followRedirects"] = json!(true);
        }
        if let Some(ms) = timeout {
            req["settings"]["timeout"] = json!(ms);
        }
    }
    req["params"] = json!([]);
    sync_params_from_url(req);
    Ok(())
}

#[cfg(test)]
mod curl_tests {
    use super::*;

    #[test]
    fn parses_and_prints_curl() {
        let mut req = json!({ "name": "x" });
        apply_curl(&mut req, "curl 'https://api.example.com/items?page=2' \\\n  -H 'Authorization: Bearer abc' -H \"Content-Type: application/json\" --data-raw '{\"a\":1}'").unwrap();
        assert_eq!(req["method"], "POST");
        assert_eq!(req["url"], "https://api.example.com/items?page=2");
        assert_eq!(req["headers"].as_array().unwrap().len(), 2);
        assert_eq!(req["body"]["mode"], "raw");
        assert_eq!(req["body"]["raw"], "{\"a\":1}");
        let c = copy_as(&req, &req["auth"], "cURL");
        assert!(c.contains("curl --location --request POST 'https://api.example.com/items?page=2'"), "{c}");
        assert!(c.contains("--data-raw '{\"a\":1}'"));
        // What Copy as cURL writes reads back the same.
        let mut back = json!({});
        apply_curl(&mut back, &c).unwrap();
        assert_eq!((&back["method"], &back["url"], &back["body"]["raw"]), (&req["method"], &req["url"], &req["body"]["raw"]));
        assert_eq!(back["headers"], req["headers"]);
        let mut r2 = json!({});
        apply_curl(&mut r2, "curl -u bob:pw -d a=1 -d b=2 https://x.test/f").unwrap();
        assert_eq!(r2["body"]["mode"], "urlencoded");
        assert_eq!(r2["auth"]["basic"]["username"], "bob");
        assert_eq!(r2["method"], "POST");
    }

    fn workspace() -> Value {
        json!({ "collections": [{ "type": "collection", "id": "c", "name": "Shop", "auth": { "type": "bearer", "bearer": { "token": "{{tok}}" } }, "items": [
            { "type": "folder", "id": "f", "name": "Keys", "auth": { "type": "apikey", "apikey": { "key": "api_key", "value": "{{key}}", "in": "query" } }, "items": [
                { "type": "request", "id": "r1", "name": "List", "method": "GET", "url": "{{base}}/items?q=a b", "headers": [], "auth": { "type": "inherit" }, "body": { "mode": "none" } }
            ] },
            { "type": "folder", "id": "g", "name": "Plain", "auth": { "type": "inherit" }, "items": [
                { "type": "request", "id": "r2", "name": "Add", "method": "POST", "url": "https://shop.test/items", "headers": [{ "key": "X-Trace", "value": "it's {{$guid}}", "enabled": true }],
                  "auth": { "type": "inherit" }, "body": { "mode": "raw", "rawLang": "json", "raw": "{\"name\":\"{{item}}\"}" } }
            ] }
        ] }] })
    }

    fn node(state: &Value, id: &str) -> Value {
        find_node(state["collections"].as_array().unwrap(), id).unwrap().clone()
    }

    #[test]
    fn copy_as_uses_inherited_auth() {
        let st = workspace();
        // API key in the query, from the folder; {{variables}} kept, the rest encoded.
        let r1 = node(&st, "r1");
        let auth = effective_auth(&st, Some("r1"), &r1["auth"]);
        let c = copy_as(&r1, &auth, "cURL");
        assert!(c.starts_with("curl --location --request GET '{{base}}/items?q=a b&api_key={{key}}'"), "{c}");
        // Bearer from the collection.
        let r2 = node(&st, "r2");
        let auth = effective_auth(&st, Some("r2"), &r2["auth"]);
        let c = copy_as(&r2, &auth, "cURL");
        assert!(c.contains("--header 'Authorization: Bearer {{tok}}'"), "{c}");
        assert!(c.contains("--header 'X-Trace: it'\\''s {{$guid}}'"), "dynamic variables are not generated: {c}");
        assert!(c.contains("--header 'Content-Type: application/json'"));
        assert!(c.contains("--data-raw '{\"name\":\"{{item}}\"}'"));
        // A request's own auth wins over the folder's.
        let own = json!({ "type": "bearer", "bearer": { "token": "mine" } });
        assert!(copy_as(&r1, &effective_auth(&st, Some("r1"), &own), "cURL").contains("Bearer mine"));
        // A new tab (not in a collection) has no inherited auth.
        assert!(!copy_as(&r2, &effective_auth(&st, None, &r2["auth"]), "cURL").contains("Authorization"));
    }

    #[test]
    fn copy_as_languages() {
        let st = workspace();
        let r2 = node(&st, "r2");
        let auth = effective_auth(&st, Some("r2"), &r2["auth"]);
        let js = copy_as(&r2, &auth, "JavaScript – fetch");
        assert!(js.contains("headers.append(\"Authorization\", \"Bearer {{tok}}\");"), "{js}");
        assert!(js.contains("const body = \"{\\\"name\\\":\\\"{{item}}\\\"}\";"), "{js}");
        assert!(js.contains("await fetch(\"https://shop.test/items\", {\n  method: \"POST\","));
        let py = copy_as(&r2, &auth, "Python – requests");
        assert!(py.starts_with("import requests\n\nurl = \"https://shop.test/items\""), "{py}");
        assert!(py.contains("    \"Authorization\": \"Bearer {{tok}}\",\n"));
        assert!(py.contains("requests.request(\"POST\", url, headers=headers, data=payload)"));
        let ps = copy_as(&r2, &auth, "PowerShell");
        assert!(ps.contains("    'X-Trace' = 'it''s {{$guid}}'\n"), "{ps}");
        assert!(ps.contains("Invoke-RestMethod -Uri 'https://shop.test/items' -Method POST -Headers $headers -Body $body -ContentType 'application/json'"), "{ps}");
        assert!(ps.contains("$body = '{\"name\":\"{{item}}\"}'\n"), "{ps}");
        // Basic auth stays a user and password, encoded by the snippet.
        let basic = json!({ "type": "basic", "basic": { "username": "{{user}}", "password": "p:w" } });
        assert!(copy_as(&r2, &basic, "cURL").contains("--user '{{user}}:p:w'"));
        assert!(copy_as(&r2, &basic, "JavaScript – fetch").contains("btoa(\"{{user}}:p:w\")"));
        assert!(copy_as(&r2, &basic, "Python – requests").contains("auth=(\"{{user}}\", \"p:w\")"));
        assert!(copy_as(&r2, &basic, "PowerShell").contains("[Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes('{{user}}:p:w'))"));
        // Sending still encodes Basic auth itself.
        let sent = build(&r2, &HashMap::from([("user".to_string(), "bob".to_string())]), &basic);
        assert!(sent["basic"].is_null());
        assert!(sent["headers"].as_array().unwrap().iter().any(|h| h[0] == "Authorization" && h[1].as_str().unwrap().starts_with("Basic ")));
        // Every language listed in the menu has a generator.
        for (_, lang) in COPY_AS {
            assert!(LANGS.contains(&lang));
        }
        assert_eq!(enc_keep_vars("a b{{x y}}&"), "a%20b{{x y}}%26");
    }

    #[test]
    fn rust_reqwest_snippet() {
        let st = workspace();
        let r2 = node(&st, "r2");
        let auth = effective_auth(&st, Some("r2"), &r2["auth"]);
        let rs = copy_as(&r2, &auth, "Rust – reqwest");
        assert!(rs.contains("#[tokio::main]"), "{rs}");
        assert!(rs.contains(".request(reqwest::Method::POST, \"https://shop.test/items\")"), "{rs}");
        assert!(rs.contains(".header(\"Authorization\", \"Bearer {{tok}}\")"), "{rs}");
        assert!(rs.contains(".header(\"X-Trace\", \"it's {{$guid}}\")"), "{rs}");
        assert!(rs.contains(".body(\"{\\\"name\\\":\\\"{{item}}\\\"}\")"), "{rs}");
        assert!(rs.trim_end().ends_with("Ok(())\n}"));
        // Basic auth, a custom method, multipart parts and a file body.
        let basic = json!({ "type": "basic", "basic": { "username": "bob", "password": "p:w" } });
        assert!(copy_as(&r2, &basic, "Rust – reqwest").contains(".basic_auth(\"bob\", Some(\"p:w\"))"));
        let mp = gen_code(&json!({ "method": "PURGE", "url": "https://x.test/u", "headers": [["Content-Type", "multipart/form-data; boundary=b"]],
                                   "multipart": [{ "key": "a", "value": "1" }, { "key": "f", "file": "C:\\tmp\\pic.png" }] }), "Rust – reqwest");
        assert!(mp.contains("reqwest::Method::from_bytes(\"PURGE\".as_bytes())?"), "{mp}");
        assert!(mp.contains(".text(\"a\", \"1\")"), "{mp}");
        assert!(mp.contains(".part(\"f\", reqwest::multipart::Part::bytes(std::fs::read(\"C:\\\\tmp\\\\pic.png\")?)"), "{mp}");
        assert!(mp.contains(".multipart(form)") && !mp.contains("Content-Type"), "{mp}");
        let bin = gen_code(&json!({ "method": "PUT", "url": "u", "headers": [], "file": "/d/a.bin" }), "Rust – reqwest");
        assert!(bin.contains(".body(std::fs::read(\"/d/a.bin\")?)"), "{bin}");
        assert_eq!(rust_str("a\"b\\c\nđ\u{1}"), "\"a\\\"b\\\\c\\nđ\\u{1}\"");
    }

    #[test]
    fn filled_variables_preview() {
        let vars = HashMap::from([("base".to_string(), "https://{{host}}/v1".to_string()), ("host".to_string(), "api.test".to_string()), ("id".to_string(), "42".to_string())]);
        // Nested variables are filled; generated and unknown ones stay as written.
        assert_eq!(fill_known("{{base}}/items/{{ id }}?t={{$timestamp}}&x={{nope}}", &vars), "https://api.test/v1/items/42?t={{$timestamp}}&x={{nope}}");
        assert_eq!(fill_known("no vars {{open", &vars), "no vars {{open");
        // A variable that refers to itself stops.
        let loopy = HashMap::from([("a".to_string(), "{{a}}".to_string())]);
        assert_eq!(fill_known("{{a}}", &loopy), "{{a}}");
        let req = json!({ "url": "{{base}}/users/:user", "pathVars": [{ "key": "user", "value": "{{id}}" }] });
        assert_eq!(url_preview(&req, &vars).as_deref(), Some("https://api.test/v1/users/42"));
        assert_eq!(url_preview(&json!({ "url": "https://plain.test/a" }), &vars), None);
        assert_eq!(url_preview(&json!({ "url": "{{missing}}/a" }), &vars), None);
        // The filled cURL resolves values (what "cURL (đã điền biến)" copies).
        let r = json!({ "method": "GET", "url": "{{base}}/x", "headers": [{ "key": "X-Id", "value": "{{id}}" }], "auth": { "type": "none" }, "body": { "mode": "none" } });
        let c = gen_code(&build(&r, &vars, &r["auth"]), "cURL");
        assert!(c.contains("'https://api.test/v1/x'") && c.contains("'X-Id: 42'"), "{c}");
    }

    #[test]
    fn history_day_headings() {
        let labels: Vec<String> = ["a", "a", "b", "b", "b", "c"].iter().map(|s| s.to_string()).collect();
        assert_eq!(day_run(&labels, &[5, 4, 3, 2, 1, 0]), 1);
        assert_eq!(day_run(&labels, &[4, 3, 2, 1, 0]), 3);
        assert_eq!(day_run(&labels, &[4, 2, 0]), 2, "filtered out rows are not counted");
        assert_eq!(day_run(&labels, &[]), 0);
        assert_eq!(day_run(&labels, &[9, 8, 0]), 2, "rows past the labels read as one blank day");
        let now = crate::apix::now_ms();
        let mk = |at| crate::apix::Hist { at, req: json!({}), status: "200".into(), ms: 1, resp: None };
        let mut hist = vec![mk(now - 1000), mk(now)];
        let mut d = HistDays::default();
        d.update(&hist, now);
        assert_eq!(d.labels.len(), 2);
        assert_eq!(d.labels[1], crate::apix::day_label(now, now));
        // The same history is not worked out again.
        d.labels[0] = "stale".into();
        d.update(&hist, now);
        assert_eq!(d.labels[0], "stale");
        hist.push(mk(now));
        d.update(&hist, now);
        assert_eq!(d.labels.len(), 3);
        assert_ne!(d.labels[0], "stale");
    }

    #[test]
    fn history_filter_and_tab_cycle() {
        assert!(hist_status_match("200", 1) && !hist_status_match("200", 2));
        assert!(hist_status_match("404", 2) && hist_status_match("503", 3));
        assert!(hist_status_match("Error", 4) && !hist_status_match("500", 4));
        assert!(hist_status_match("Error", 0) && hist_status_match("301", 0) && !hist_status_match("301", 1));
        assert_eq!(cycle_tab(3, 2, false), 0);
        assert_eq!(cycle_tab(3, 0, true), 2);
        assert_eq!(cycle_tab(3, 9, false), 0);
        assert_eq!(cycle_tab(0, 0, true), 0);
        let r = json!({ "headers": [["Content-Type", "application/json"], ["X-Request-Id", "abc"], ["Cache-Control", "no-cache"]] });
        assert_eq!(filter_headers(&r, "").len(), 3);
        assert_eq!(filter_headers(&r, " JSON "), vec![("Content-Type".to_string(), "application/json".to_string())]);
        assert_eq!(filter_headers(&r, "request").len(), 1);
        assert!(shortcuts().iter().any(|(_, k)| *k == "Ctrl+Enter"));
    }

    #[test]
    fn curl_short_options_in_one_word() {
        let read = |c: &str| {
            let mut r = blank_request("x");
            apply_curl(&mut r, c).unwrap();
            r
        };
        let r = read("curl -sX POST https://h/a -d '{\"a\":1}'");
        assert_eq!((&r["method"], &r["url"], &r["body"]["raw"]), (&json!("POST"), &json!("https://h/a"), &json!("{\"a\":1}")));
        assert_eq!(read("curl -sSLo out.json https://h/a")["url"], "https://h/a");
        let r = read("curl -sH 'A: b' -kL https://h/a");
        assert_eq!((&r["url"], &r["headers"][0]["key"], &r["settings"]["verifySsl"], &r["settings"]["followRedirects"]), (&json!("https://h/a"), &json!("A"), &json!(false), &json!(true)));
        assert_eq!(read("curl -sI https://h/a")["method"], "HEAD");
        assert_eq!(read("curl -sG https://h/a -d q=1")["url"], "https://h/a?q=1");
        // A value that starts with "-" is left whole.
        assert_eq!(read("curl https://h/a -H 'Content-Type: text/plain' -d '-sX'")["body"]["raw"], "-sX");
        assert_eq!(short_option("-é1"), Some(("-é".to_string(), "-1".to_string())));
        assert_eq!((short_option("-"), short_option("-s"), short_option("--url"), short_option("x")), (None, None, None, None));
    }

    #[test]
    fn curl_file_bodies() {
        let mut r = blank_request("x");
        apply_curl(&mut r, "curl -X PUT https://h/a -H 'Content-Type: application/json' --data-binary @payload.json").unwrap();
        assert_eq!((&r["method"], &r["body"]["mode"], &r["body"]["file"], &r["headers"]), (&json!("PUT"), &json!("binary"), &json!("payload.json"), &json!([{ "key": "Content-Type", "value": "application/json", "enabled": true }])));
        let mut r = blank_request("x");
        apply_curl(&mut r, "curl https://h/a -d @f").unwrap();
        assert_eq!((&r["method"], &r["headers"][0]["value"]), (&json!("POST"), &json!("application/x-www-form-urlencoded")));
        let mut r = blank_request("x");
        apply_curl(&mut r, "curl https://h/a -H 'Content-Type: text/plain' --data-raw @f").unwrap();
        assert_eq!((&r["body"]["mode"], &r["body"]["raw"]), (&json!("raw"), &json!("@f")));
        // --form-string never names a file.
        apply_curl(&mut r, "curl https://h/a --form-string 'user=@john' -F 'pic=@\"C:\\\\a;b.png\";type=image/png'").unwrap();
        assert_eq!(r["body"]["formdata"][0], json!({ "key": "user", "value": "@john", "enabled": true }));
        assert_eq!((&r["body"]["formdata"][1]["type"], &r["body"]["formdata"][1]["src"]), (&json!("file"), &json!("C:\\a;b.png")));
        // Relay's own cURL reads back the same.
        let spec = json!({ "method": "POST", "url": "https://h/a", "headers": [], "multipart": [{ "key": "t", "value": "@x" }, { "key": "u", "value": "1;type=a" }, { "key": "f", "file": "C:\\t\\a.png" }] });
        apply_curl(&mut r, &gen_code(&spec, "cURL")).unwrap();
        let f = &r["body"]["formdata"];
        assert_eq!((&f[0]["value"], &f[1]["value"], &f[2]["src"]), (&json!("@x"), &json!("1;type=a"), &json!("C:\\t\\a.png")));
        // Only part of the data from a file: an error, and the request stays as it was.
        let before = r.clone();
        for c in ["-d a=1 -d @f", "-d @a -d @b", "-G -d @f", "-d @-", "--data-urlencode q@f", "-F 'a=<f'"] {
            assert!(apply_curl(&mut r, &format!("curl https://h/b {c}")).is_err(), "{c}");
        }
        assert_eq!(r, before);
    }

    #[test]
    fn snippets_send_files_and_forms() {
        let form = json!({ "method": "POST", "url": "https://h/a", "headers": [["Content-Type", "multipart/form-data; boundary=zz"]],
                           "multipart": [{ "key": "a", "value": "1" }, { "key": "f", "file": "/d/x.png" }, { "key": "f", "file": "/d/y.png" }] });
        let go = gen_code(&form, "Go – net/http");
        assert!(go.contains("writer.WriteField(\"a\", \"1\")") && go.contains("os.ReadFile(\"/d/y.png\")") && go.contains("writer.CreateFormFile(\"f\", \"y.png\")"), "{go}");
        assert!(go.contains("writer.FormDataContentType()") && !go.contains("boundary=") && !go.contains("\"strings\""), "{go}");
        let cs = gen_code(&form, "C# – HttpClient");
        assert!(cs.contains("form.Add(new StringContent(\"1\"), \"a\");") && cs.contains("File.ReadAllBytes(\"/d/x.png\")), \"f\", \"x.png\");") && cs.contains("request.Content = form;"), "{cs}");
        let py = gen_code(&form, "Python – requests");
        assert!(py.contains("files = [\n    (\"a\", (None, \"1\")),\n    (\"f\", open(\"/d/x.png\", \"rb\")),\n    (\"f\", open(\"/d/y.png\", \"rb\")),\n]\n"), "{py}");
        assert!(py.contains("headers=headers, files=files)"), "{py}");
        let ps = gen_code(&form, "PowerShell");
        assert!(ps.contains("    'f' = @((Get-Item '/d/x.png'), (Get-Item '/d/y.png'))\n") && ps.contains("    'a' = '1'\n"), "{ps}");
        let bin = json!({ "method": "PUT", "url": "https://h/a", "headers": [["Content-Type", "image/png"]], "file": "/d/x.png" });
        let go = gen_code(&bin, "Go – net/http");
        assert!(go.contains("  data, err := os.ReadFile(\"/d/x.png\")\n") && go.contains("payload := bytes.NewReader(data)") && !go.contains("mime/multipart"), "{go}");
        let cs = gen_code(&bin, "C# – HttpClient");
        assert!(cs.contains("new ByteArrayContent(File.ReadAllBytes(\"/d/x.png\"))") && cs.contains("TryAddWithoutValidation(\"Content-Type\", \"image/png\")"), "{cs}");
        let js = gen_code(&bin, "JavaScript – fetch");
        assert!(js.contains("const body = fileInput.files[0];") && js.contains("  body,\n"), "{js}");
        let ax = gen_code(&bin, "Node.js – axios");
        assert!(ax.contains("const fs = require('fs');") && ax.contains("  data: fs.createReadStream(\"/d/x.png\"),\n"), "{ax}");
        // Text bodies are as before.
        let go = gen_code(&json!({ "method": "POST", "url": "u", "headers": [], "body": "x" }), "Go – net/http");
        assert!(go.contains("import (\n  \"fmt\"\n  \"io\"\n  \"net/http\"\n  \"strings\"\n)") && go.contains("strings.NewReader(\"x\")"), "{go}");
    }

    #[test]
    fn curl_addresses_with_brackets() {
        let c = |u: &str| gen_code(&json!({ "method": "GET", "url": u, "headers": [["A", "b"]] }), "cURL");
        assert!(c("https://h/a?filter[name]=x").starts_with("curl --location --request GET 'https://h/a?filter[name]=x' --globoff \\\n"));
        assert!(c("https://h/{{id}}?f={a,b}").contains("--globoff"));
        assert!(!c("https://h/{{id}}?q=1").contains("--globoff"));
    }

    #[test]
    fn save_response_extension() {
        use base64::Engine;
        let text = |body: &str, ct: &str| response_file(&json!({ "body": body }), ct);
        assert_eq!(text("{\"a\":1}", ""), (b"{\"a\":1}".to_vec(), "json"));
        assert_eq!(text("<p>x</p>", "text/html; charset=utf-8").1, "html");
        assert_eq!(text("<?xml version=\"1.0\"?><a/>", "").1, "xml");
        assert_eq!(text("a,b", "text/csv").1, "csv");
        assert_eq!(text("plain", "").1, "txt");
        let r = json!({ "body": "", "bodyB64": base64::engine::general_purpose::STANDARD.encode([1u8, 2, 3]) });
        assert_eq!(response_file(&r, "image/jpeg"), (vec![1, 2, 3], "jpg"));
        assert_eq!(response_file(&r, "image/x-unknown").1, "bin");
    }

    #[test]
    fn curl_import_more_options() {
        // Glued short options, HEAD, insecure, follow, timeout, bearer.
        let mut r = json!({});
        apply_curl(&mut r, "curl -XPUT -H'Accept: text/plain' -k -L -m 2.5 --oauth2-bearer T0K https://x.test/a").unwrap();
        assert_eq!(r["method"], "PUT");
        assert_eq!(r["headers"][0]["key"], "Accept");
        assert_eq!(r["settings"]["verifySsl"], false);
        assert_eq!(r["settings"]["followRedirects"], true);
        assert_eq!(r["settings"]["timeout"], 2500);
        assert_eq!(r["auth"]["bearer"]["token"], "T0K");
        let s = curl_summary(&r);
        assert!(s.contains("auth Bearer") && s.contains("timeout 2500 ms"), "{s}");
        let mut h = json!({});
        apply_curl(&mut h, "curl -I https://x.test").unwrap();
        assert_eq!(h["method"], "HEAD");
        // --data-urlencode: rows keep the typed value; with -G it is encoded into the URL.
        let mut u = json!({});
        apply_curl(&mut u, "curl https://x.test/f --data-urlencode 'q=a b&c' -d x=1").unwrap();
        assert_eq!(u["method"], "POST");
        assert_eq!(u["body"]["mode"], "urlencoded");
        let rows = u["body"]["urlencoded"].as_array().unwrap();
        assert_eq!((&rows[0]["key"], &rows[1]["key"], &rows[1]["value"]), (&json!("x"), &json!("q"), &json!("a b&c")));
        let mut g = json!({});
        apply_curl(&mut g, "curl -G https://x.test/s --data-urlencode 'q=a b' --url-query 'p=1 2'").unwrap();
        assert_eq!(g["method"], "GET");
        assert_eq!(g["url"], "https://x.test/s?p=1%202&q=a%20b");
        // $'…' quoting, and a file part.
        let mut f = json!({});
        apply_curl(&mut f, "curl https://x.test/up -F 'pic=@C:/tmp/a.png;type=image/png' -F name=x -H $'X-A: it\\'s\\tok'").unwrap();
        assert_eq!(f["body"]["mode"], "formdata");
        let parts = f["body"]["formdata"].as_array().unwrap();
        assert_eq!((&parts[0]["type"], &parts[0]["src"]), (&json!("file"), &json!("C:/tmp/a.png")));
        assert_eq!(parts[1]["value"], "x");
        assert_eq!(f["headers"][0]["value"], "it's\tok");
    }

    #[test]
    fn env_runner_cookie_helpers() {
        let mut hs = json!([{ "key": "cookie", "value": "old", "enabled": false }]);
        set_header(&mut hs, "Cookie", "a=1");
        assert_eq!(hs, json!([{ "key": "cookie", "value": "a=1", "enabled": true }]));
        set_header(&mut hs, "X-New", "v");
        assert_eq!(hs.as_array().unwrap().len(), 2);
        let mut none = Value::Null;
        set_header(&mut none, "A", "b");
        assert_eq!(none[0]["key"], "A");
        let row = |name: &str, ms: u64, error: bool, tests: Vec<TestResult>| RunRow { name: name.into(), method: "GET".into(), url: "u".into(), status: if error { "Error".into() } else { "200".into() }, ms, tests, error, detail: None, open: false };
        let rows = vec![row("List | all", 30, false, vec![("status 200".into(), true, "200".into())]), row("Bad", 0, true, vec![]), row("Slow", 90, false, vec![("time < 50".into(), false, "90".into())])];
        assert!(!row_failed(&rows[0]) && row_failed(&rows[1]) && row_failed(&rows[2]));
        let rep = run_report("Shop", &rows, 140);
        assert!(rep.starts_with("## Runner: Shop\n\n3 requests · 1 passed · 1 failed · 1 HTTP errors · 140 ms\n"), "{rep}");
        assert!(rep.contains("min 30 ms · avg 60 ms · p95 90 ms · max 90 ms"), "{rep}");
        assert!(rep.contains("| 1 | GET | List \\| all | 200 | 30 ms | 1/1 pass |"), "{rep}");
        assert!(rep.contains("| 3 | GET | Slow | 200 | 90 ms | FAIL time < 50 (got 90) |"), "{rep}");
        // Comparing two history entries: newer first, both need a response.
        let h = |at: i64, resp: bool| crate::apix::Hist { at, req: json!({}), status: "200".into(), ms: 1, resp: resp.then(|| json!({})) };
        let hist = vec![h(10, true), h(20, false), h(30, true)];
        assert_eq!(compare_pair(&hist, 10, 30), Some((2, 0)));
        assert_eq!(compare_pair(&hist, 30, 10), Some((2, 0)));
        assert_eq!(compare_pair(&hist, 10, 20), None);
        assert_eq!(compare_pair(&hist, 10, 10), None);
    }

    #[test]
    fn secret_variables_and_token_answers() {
        let st = json!({ "activeEnv": "e", "environments": [{ "id": "e", "values": [
            { "key": "tok", "value": "s3cr3t", "type": "secret", "enabled": true },
            { "key": "host", "value": "api.test", "enabled": true }] }],
            "globals": [{ "key": "tok", "value": "global", "enabled": true }, { "key": "g", "value": "x", "type": "secret" }] });
        let vars = variables(&st, None);
        assert_eq!(vars.get("tok").map(String::as_str), Some("s3cr3t"));
        assert!(is_secret_var(&vars, "tok") && is_secret_var(&vars, "g") && !is_secret_var(&vars, "host"));
        let req = json!({ "url": "https://{{host}}/a?k={{tok}}" });
        assert_eq!(url_preview(&req, &vars).as_deref(), Some("https://api.test/a?k=s3cr3t"));
        assert_eq!(url_preview_with(&req, &vars, true).as_deref(), Some("https://api.test/a?k=••••"));
        assert!(uses_secret_vars(&req, &json!({}), &vars));
        assert!(!uses_secret_vars(&json!({ "url": "{{host}}" }), &json!({}), &vars));
        assert!(uses_secret_vars(&json!({ "url": "{{host}}" }), &json!({ "bearer": { "token": "{{g}}" } }), &vars));
        // The mark never resolves as a variable when sending.
        assert_eq!(resolve("{{host}}", &vars), "api.test");
        assert_eq!(token_of(&json!({ "access_token": "a" })).as_deref(), Some("a"));
        assert_eq!(token_of(&json!({ "accessToken": "b" })).as_deref(), Some("b"));
        assert_eq!(token_of(&json!({ "token": "c", "access_token": "" })).as_deref(), Some("c"));
        assert_eq!(token_of(&json!({ "error": "invalid_client" })), None);
        let keys = token_answer_keys(&json!({ "error": "invalid_client", "error_description": "secret stuff" }));
        assert_eq!(keys, "error, error_description");
        assert!(!keys.contains("secret stuff"));
        assert_eq!(token_answer_keys(&Value::Null), "không phải JSON");
    }

    #[test]
    fn closing_tabs_keeps_the_active_one() {
        // Same tab stays active, moved left by the tabs closed before it.
        assert_eq!(active_after(5, 3, &[0, 1]), 1);
        // Closed: its right neighbour, else its left one.
        assert_eq!(active_after(5, 2, &[2]), 2);
        assert_eq!(active_after(5, 4, &[4]), 3);
        assert_eq!(active_after(5, 1, &[0, 1, 2]), 0);
        assert_eq!(active_after(3, 0, &[0, 1, 2]), 0);
        assert_eq!(active_after(4, 3, &[0, 1, 2]), 0);
        assert_eq!(active_after(4, 9, &[]), 3);
        assert_eq!(short("abcdef", 4), "abc…");
        assert_eq!(short("abc", 4), "abc");
    }

    #[test]
    fn curl_text_is_recognised_in_any_case() {
        assert!(is_curl_text("curl https://x"));
        assert!(is_curl_text("  CURL.exe -X POST https://x"));
        assert!(!is_curl_text("curl"));
        assert!(!is_curl_text("curly https://x"));
        assert!(!is_curl_text("ćurl https://x"));
        assert!(!is_curl_text("{\"info\":{}}"));
        let mut req = blank_request("x");
        apply_curl(&mut req, "CURL -XPOST https://h/a").unwrap();
        assert_eq!(req["method"], "POST");
        assert_eq!(req["url"], "https://h/a");
        assert!(apply_curl(&mut blank_request("x"), "wget https://h").is_err());
    }

    #[test]
    fn checks_read_json_paths_and_compare_numbers() {
        let resp = json!({ "status": 200, "body": r#"{"items":[{"id":1,"n":"a"},{"id":2,"n":"b"}],"a.b":"dot","total":3}"# });
        assert_eq!(response_value("json", "items[0].id", &resp).as_deref(), Some("1"));
        assert_eq!(response_value("json", "$.items[-1].n", &resp).as_deref(), Some("b"));
        assert_eq!(response_value("json", "items[*].id", &resp).as_deref(), Some("[1,2]"));
        assert_eq!(response_value("json", "$['a.b']", &resp).as_deref(), Some("dot"));
        assert_eq!(response_value("json", "missing.x", &resp), None);
        assert_eq!(response_value("json", "items[[", &resp), None);
        let check = |op: &str, src: &str, path: &str, want: &str| run_tests(&json!({ "assertions": [{ "source": src, "path": path, "op": op, "value": want }] }), &resp)[0].1;
        assert!(check("equals", "status", "", "200.0"));
        assert!(!check("not equals", "status", "", "200.0"), "not equals agrees with equals on numbers");
        assert!(check("not equals", "status", "", "201"));
        assert!(check("equals", "json", "$..id", "[1,2]"));
        assert!(check("greater than", "json", "total", "2"));
        assert!(!check("matches regex", "json", "total", "(["), "a bad regex fails the check, no panic");
    }

    #[test]
    fn sidebar_search_matches() {
        let col = json!({ "type": "collection", "name": "Shop", "items": [
            { "type": "folder", "name": "Users", "items": [{ "type": "request", "name": "List", "method": "GET", "url": "{{base}}/users" }] },
            { "type": "folder", "name": "Empty", "items": [] },
            { "type": "request", "name": "Create order", "method": "POST", "url": "/orders" },
        ] });
        assert!(node_matches(&col, ""));
        assert!(node_matches(&col, "users"));
        assert!(node_matches(&col["items"][0], "list"));
        assert!(!node_matches(&col["items"][1], "list"), "an empty folder is hidden while searching");
        assert!(node_matches(&col["items"][2], "post"));
        assert!(!node_matches(&col["items"][0], "post"));
        assert!(node_matches(&col, "shop"));
        assert!(!node_matches(&col, "zzz"));
    }
}

fn count_requests(n: &Value) -> usize {
    match n["type"].as_str().unwrap_or("request") {
        "request" | "ws" => 1,
        _ => n["items"].as_array().map_or(0, |i| i.iter().map(count_requests).sum()),
    }
}

impl Api {
    /// Relay's home: a greeting banner, counts, recent requests and quick actions.
    fn home_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        // Not loaded (yet): "—", not 0, which reads as an empty workspace.
        let loaded = self.state.is_some();
        let (n_col, n_req, n_env) = self.state.as_ref().map_or((0, 0, 0), |s| {
            let cols = s["collections"].as_array();
            (cols.map_or(0, Vec::len), cols.map_or(0, |c| c.iter().map(count_requests).sum()), s["environments"].as_array().map_or(0, Vec::len))
        });
        let mut new = false;
        let mut import = false;
        let mut reopen: Option<usize> = None;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let side: i8 = if ui.available_width() < 560.0 { 14 } else { 40 };
            egui::Frame::new().inner_margin(egui::Margin { left: side, right: side, top: side.min(30), bottom: 20 }).show(ui, |ui| {
                let w = ui.available_width().min(940.0);
                ui.set_max_width(w);
                // Banner
                // A split pane: no picture, so the text starts at the edge and has the whole width.
                let slim = w < 480.0;
                let text_x = if slim { 18.0 } else { 112.0 };
                let (r, _) = ui.allocate_exact_size(egui::vec2(w, 150.0), egui::Sense::hover());
                let (c1, c2) = (Color32::from_rgb(0x7c, 0x5c, 0xff), Color32::from_rgb(0xe8, 0x5d, 0xa8));
                // The anti-aliased rounded rect underneath, the gradient as a fan over the same
                // rounded outline, so the corners stay round.
                ui.painter().add(egui::epaint::RectShape::filled(r, 14.0, c1));
                ui.painter().add(egui::Shape::mesh(rounded_gradient(r.shrink(0.5), 13.5, c1, c2)));
                // The decorative disc, clipped to the banner (it sits clear of the round corners).
                ui.painter().with_clip_rect(r).circle_filled(egui::pos2(r.right() - 120.0, r.top() + 40.0), 110.0, Color32::from_white_alpha(18));
                if !slim {
                    let icon = egui::Rect::from_min_size(r.left_top() + egui::vec2(28.0, 44.0), egui::vec2(62.0, 62.0));
                    ui.painter().rect_filled(icon, 12.0, Color32::from_white_alpha(45));
                    crate::icons::paint(ui, icon, "push", 30.0, Color32::WHITE);
                }
                let hour = chrono::Local::now().format("%H").to_string().parse::<u32>().unwrap_or(12);
                let greet = if hour < 12 { tr("Chào buổi sáng") } else if hour < 18 { tr("Chào buổi chiều") } else { tr("Chào buổi tối") };
                // In a narrow window the lines are cut at the banner's edge (with "…"), not
                // painted past it onto the page.
                let text_w = (r.width() - text_x - 16.0).max(40.0);
                let title_f = egui::FontId::new(if slim { 20.0 } else { 24.0 }, crate::theme::bold());
                let title = kit::elide_with(&format!("{greet}, DevSuite"), text_w, |t| ui.fonts_mut(|f| f.layout_no_wrap(t.to_string(), title_f.clone(), Color32::WHITE).size().x));
                // The slim banner has room for the line on two rows.
                let mut job = egui::text::LayoutJob::simple(tr("Gửi request HTTP, WebSocket và SSE; nhập Postman, OpenAPI hoặc cURL.").to_string(), egui::FontId::proportional(13.0), Color32::WHITE, text_w);
                job.wrap.max_rows = if slim { 2 } else { 1 };
                let tagline = ui.fonts_mut(|f| f.layout_job(job));
                let banner = ui.painter().with_clip_rect(r);
                banner.text(r.left_top() + egui::vec2(text_x, if slim { 30.0 } else { 46.0 }), egui::Align2::LEFT_CENTER, title, title_f, Color32::WHITE);
                banner.galley(r.left_top() + egui::vec2(text_x, if slim { 67.0 } else { 74.0 } - tagline.size().y / 2.0), tagline, Color32::WHITE);
                let mut b = ui.new_child(egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(r.left_top() + egui::vec2(text_x, if slim { 100.0 } else { 94.0 }), egui::vec2(text_w, 32.0))));
                b.horizontal(|ui| {
                    new = ui.add(egui::Button::new(RichText::new(tr("+  Request mới")).family(crate::theme::semibold()).color(c1)).fill(Color32::WHITE).min_size(egui::vec2(0.0, 30.0))).clicked();
                    // Outlined in white on a darker veil, readable on both ends of the gradient.
                    import = ui.add(egui::Button::new(RichText::new(tr("Nhập")).family(crate::theme::semibold()).color(Color32::WHITE)).fill(Color32::from_black_alpha(46)).stroke(egui::Stroke::new(1.5, Color32::WHITE)).min_size(egui::vec2(0.0, 30.0))).clicked();
                });
                ui.add_space(16.0);
                // Counts: the number over its label, four in a row, two by two in a narrow window.
                let count = |n: usize| if loaded { n.to_string() } else { "—".to_string() };
                let counts = [(count(n_col), tr("Collection"), "commits"), (count(n_req), "Request", "push"), (count(n_env), tr("Môi trường"), "remote"), (self.history.len().to_string(), tr("Đã gửi"), "history")];
                let per = if w < 560.0 { 2 } else { 4 };
                let cw = ((w - 12.0 * (per as f32 - 1.0)) / per as f32).floor();
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(12.0, 12.0);
                    for line in counts.chunks(per) {
                        ui.horizontal(|ui| {
                            for (n, label, icon) in line {
                                let (c, _) = ui.allocate_exact_size(egui::vec2(cw, 76.0), egui::Sense::hover());
                                ui.painter().rect(c, 10.0, p.bg, Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
                                ui.painter().text(egui::pos2(c.left() + 16.0, c.top() + 28.0), egui::Align2::LEFT_CENTER, n, egui::FontId::new(24.0, crate::theme::bold()), p.fg);
                                crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(c.left() + 23.0, c.top() + 56.0), egui::vec2(14.0, 14.0)), icon, 14.0, p.accent);
                                let label = kit::elide(ui, label, cw - 52.0, 12.0);
                                ui.painter().text(egui::pos2(c.left() + 36.0, c.top() + 56.0), egui::Align2::LEFT_CENTER, label, egui::FontId::proportional(12.0), p.fg2);
                            }
                        });
                    }
                });
                ui.add_space(12.0);
                let panel = || egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(14);
                // `want`: the taller panel's height, so both end on the same line. Each draws and
                // gives its own height.
                let mut recent = |ui: &mut egui::Ui, want: f32| -> f32 {
                    panel().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            crate::icons::show(ui, "history", 15.0, p.fg2);
                            ui.label(RichText::new(tr("Request gần đây")).family(crate::theme::semibold()));
                        });
                        ui.separator();
                        if self.history.is_empty() {
                            ui.add_space(18.0);
                            ui.vertical_centered(|ui| ui.label(RichText::new(tr("Các request bạn gửi sẽ hiện ở đây.")).color(p.fg3)));
                            ui.add_space(18.0);
                        }
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for (k, h) in self.history.iter().enumerate().rev().take(8) {
                            let (req, st) = (&h.req, &h.status);
                            let url = req["url"].as_str().unwrap_or("");
                            let m = if req["type"] == "ws" { live_kind(url) } else { req["method"].as_str().unwrap_or("GET") };
                            let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), egui::Sense::click());
                            if resp.hovered() || resp.has_focus() {
                                ui.painter().rect_filled(r.expand2(egui::vec2(6.0, 0.0)), 6.0, p.bg2);
                            }
                            let y = r.center().y;
                            ui.painter().text(egui::pos2(r.left(), y), egui::Align2::LEFT_CENTER, m, egui::FontId::new(11.0, crate::theme::semibold()), method_color(m, p));
                            // Time and status from the right; the URL gets what is left (it took the
                            // whole row and they were painted over its end).
                            let t = ui.painter().text(egui::pos2(r.right(), y), egui::Align2::RIGHT_CENTER, format!("{} ms", h.ms), egui::FontId::proportional(11.5), p.fg3);
                            let sc = st.parse::<u64>().map_or(kit::bad_text(p), |s| status_color(s, p));
                            let s = ui.painter().text(egui::pos2(t.left() - 8.0, y), egui::Align2::RIGHT_CENTER, if st == "Error" { tr("Lỗi") } else { st.as_str() }, egui::FontId::proportional(11.5), sc);
                            let x = r.left() + 56.0;
                            let shown = kit::elide(ui, url, s.left() - 10.0 - x, 12.5);
                            ui.painter().text(egui::pos2(x, y), egui::Align2::LEFT_CENTER, shown, egui::FontId::proportional(12.5), p.fg);
                            let tip = tr("Mở trong tab mới cùng phản hồi của nó");
                            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(if url.is_empty() { tip.to_string() } else { format!("{url}\n{tip}") }).clicked() {
                                reopen = Some(k);
                            }
                        }
                        let h = ui.min_rect().height();
                        // Not set_min_height: that adds below what is drawn, so the panels grew.
                        let bottom = ui.min_rect().top() + want;
                        ui.expand_to_include_y(bottom.max(ui.min_rect().bottom()));
                        h
                    })
                    .inner
                };
                let mut quick = |ui: &mut egui::Ui, want: f32| -> f32 {
                    panel().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            crate::icons::show(ui, "command", 15.0, p.fg2);
                            ui.label(RichText::new(tr("Thao tác nhanh")).family(crate::theme::semibold()));
                        });
                        ui.separator();
                        for (icon, title, desc, act) in [("plus", tr("Request mới"), tr("Mở một tab request trống"), 0), ("import", tr("Nhập"), tr("Postman, OpenAPI / Swagger (JSON, YAML) hoặc một lệnh curl"), 1), ("copy", tr("Sao chép dạng code"), tr("Trong tab request, nút sao chép cạnh Lưu: cURL, fetch, Python, PowerShell"), 2)] {
                            let r = ui.horizontal_top(|ui| {
                                let (ir, _) = ui.allocate_exact_size(egui::vec2(32.0, 32.0), egui::Sense::hover());
                                ui.painter().rect_filled(ir, 8.0, crate::kit::accent_bg(p));
                                crate::icons::paint(ui, ir, icon, 16.0, p.accent);
                                ui.add_space(4.0);
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 1.0;
                                    ui.add(egui::Label::new(RichText::new(title).family(crate::theme::semibold())).selectable(false));
                                    ui.add(egui::Label::new(RichText::new(desc).size(11.5).color(p.fg3)).selectable(false).wrap());
                                });
                            });
                            let click = if act < 2 { r.response.interact(egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand) } else { r.response };
                            if click.clicked() {
                                match act {
                                    0 => new = true,
                                    1 => import = true,
                                    _ => {}
                                }
                            }
                            ui.add_space(6.0);
                        }
                        let h = ui.min_rect().height();
                        let bottom = ui.min_rect().top() + want;
                        ui.expand_to_include_y(bottom.max(ui.min_rect().bottom()));
                        h
                    })
                    .inner
                };
                if w < 640.0 {
                    // Side by side they ran past the right edge of a narrow window.
                    recent(ui, 0.0);
                    ui.add_space(7.0);
                    quick(ui, 0.0);
                } else {
                    let hid = egui::Id::NULL.with("api-home-panels-h");
                    let want = ui.ctx().data(|d| d.get_temp::<f32>(hid)).unwrap_or(0.0);
                    let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.x, 12.0);
                    let tallest = ui.columns(2, |cols| {
                        cols.iter_mut().for_each(|c| c.spacing_mut().item_spacing.x = gap);
                        recent(&mut cols[0], want).max(quick(&mut cols[1], want))
                    });
                    ui.spacing_mut().item_spacing.x = gap;
                    if (tallest - want).abs() > 0.5 {
                        ui.ctx().data_mut(|d| d.insert_temp(hid, tallest));
                        ui.ctx().request_repaint();
                    }
                }
            });
        });
        if new {
            self.new_request();
        }
        if import {
            self.modal = Some(Modal::Import { text: String::new() });
        }
        if let Some(k) = reopen {
            self.reopen_history(k);
        }
    }
}

/// A left-to-right gradient filling a rounded rectangle (a fan over its outline).
fn rounded_gradient(r: egui::Rect, radius: f32, c1: Color32, c2: Color32) -> egui::Mesh {
    let mut mesh = egui::Mesh::default();
    let col = |x: f32| crate::kit::mix(c1, c2, ((x - r.left()) / r.width().max(1.0)).clamp(0.0, 1.0));
    mesh.colored_vertex(r.center(), col(r.center().x));
    let rad = radius.min(r.width() / 2.0).min(r.height() / 2.0);
    // Corners clockwise from the bottom right (screen y points down).
    let corners = [(r.right() - rad, r.bottom() - rad, 0.0f32), (r.left() + rad, r.bottom() - rad, 90.0), (r.left() + rad, r.top() + rad, 180.0), (r.right() - rad, r.top() + rad, 270.0)];
    const STEPS: u32 = 8;
    for (cx, cy, start) in corners {
        for k in 0..=STEPS {
            let a = (start + 90.0 * k as f32 / STEPS as f32).to_radians();
            let pt = egui::pos2(cx + rad * a.cos(), cy + rad * a.sin());
            mesh.colored_vertex(pt, col(pt.x));
        }
    }
    let n = 4 * (STEPS + 1);
    for i in 1..n {
        mesh.add_triangle(0, i, i + 1);
    }
    mesh.add_triangle(0, n, 1);
    mesh
}

/// "WS" for ws:// and wss:// URLs, "SSE" for http(s) event streams.
fn live_kind(url: &str) -> &'static str {
    let u = url.trim_start().to_ascii_lowercase();
    if u.starts_with("http://") || u.starts_with("https://") {
        "SSE"
    } else {
        "WS"
    }
}

/// A realtime tab: WebSocket (send and receive) or Server-Sent Events (receive).
fn live_ui(ui: &mut egui::Ui, p: &Palette, t: &mut Tab, vars: &HashMap<String, String>, crumbs: &[String], out: &mut Out) {
    let before = t.req.clone();
    let url_raw = t.req["url"].as_str().unwrap_or("").to_string();
    let kind = live_kind(&url_raw);
    let sse = kind == "SSE";
    let state = t.live.as_ref().map(|l| l.state);
    let connected = state.is_some_and(|s| s != crate::apix::LiveState::Closed);
    row30(ui, |ui| {
        crumbs_ui(ui, p, crumbs);
        let mut name = t.req["name"].as_str().unwrap_or("").to_string();
        let nr = ui.add(egui::TextEdit::singleline(&mut name).font(egui::FontId::new(15.0, crate::theme::semibold())).frame(egui::Frame::NONE).align(egui::Align2::LEFT_CENTER).min_size(egui::vec2(0.0, 28.0)).desired_width((ui.available_width() - 270.0).max(60.0)));
        if cut_tip(nr, &name, egui::FontId::new(15.0, crate::theme::semibold())).changed() {
            t.req["name"] = json!(name);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let label = if t.dirty || t.id.is_none() { tr("Lưu ●") } else { tr("Lưu") };
            if kit::btn(ui, p, "save", label).on_hover_text(tr("Ctrl+S: lưu vào Relay")).clicked() {
                out.save = true;
            }
            if !t.popped && kit::icon_btn(ui, p, "external", tr("Mở trong cửa sổ riêng")).clicked() {
                out.popout = true;
            }
            ui.label(RichText::new(if sse { "Server-Sent Events" } else { "WebSocket" }).size(12.0).color(method_color(kind, p)));
        });
    });
    ui.add_space(6.0);
    let mut go = false;
    // The button first, at the right edge, then the URL box in all the room left.
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 30.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let b = if connected { kit::danger_btn(ui, p, "", tr("Ngắt kết nối")) } else { kit::primary_btn(ui, p, "", tr("Kết nối")) };
        if b.clicked() {
            if connected {
                if let Some(l) = t.live.as_mut() {
                    l.close();
                }
            } else {
                go = true;
            }
        }
        egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, crate::theme::border2(p))).corner_radius(8).inner_margin(egui::Margin::symmetric(8, 1)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.label(RichText::new(kind).family(crate::theme::bold()).size(12.0).color(method_color(kind, p)));
                let mut url = url_raw.clone();
                let r = ui.add(egui::TextEdit::singleline(&mut url).frame(egui::Frame::NONE).align(egui::Align2::LEFT_CENTER).min_size(egui::vec2(0.0, 26.0)).font(egui::FontId::monospace(13.0)).hint_text(tr("wss://example.com/socket  hoặc  https://example.com/events")).desired_width(f32::INFINITY));
                if r.changed() {
                    t.req["url"] = json!(url);
                }
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !connected {
                    go = true;
                }
            });
        });
    });
    if go {
        let url = resolve(t.req["url"].as_str().unwrap_or("").trim(), vars);
        let headers: Vec<(String, String)> = t.req["headers"].as_array().map(Vec::as_slice).unwrap_or(&[]).iter().filter(|h| h["enabled"].as_bool() != Some(false) && h["key"].as_str().is_some_and(|k| !k.is_empty())).map(|h| (resolve(h["key"].as_str().unwrap_or(""), vars), resolve(h["value"].as_str().unwrap_or(""), vars))).collect();
        let protocols = resolve(t.req["protocols"].as_str().unwrap_or(""), vars);
        let place = if url.contains(crate::apix::MASK) { Some("URL") } else if headers.iter().any(|(_, v)| v.contains(crate::apix::MASK)) { Some("Header") } else if protocols.contains(crate::apix::MASK) { Some("Subprotocols") } else { None };
        match place {
            Some(w) => kit::toast(ui.ctx(), kit::Kind::Error, masked_send_text(w)),
            None => t.live = Some(crate::apix::Live::connect(ui.ctx(), &url, headers, &protocols)),
        }
    }
    ui.add_space(4.0);
    // Status line.
    ui.horizontal(|ui| {
        let (txt, c) = match state {
            Some(crate::apix::LiveState::Connecting) => (tr("Đang kết nối…"), kit::warn_text(p)),
            Some(crate::apix::LiveState::Open) => (tr("Đã kết nối"), kit::ok_text(p)),
            _ => (tr("Chưa kết nối"), p.fg3),
        };
        let (r, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
        ui.painter().circle_filled(r.center(), 4.0, c);
        ui.label(RichText::new(txt).size(12.0).color(c));
        if let Some(l) = &t.live {
            let (n_in, n_out) = (l.log.iter().filter(|m| m.kind == 1).count(), l.log.iter().filter(|m| m.kind == 2).count());
            let txt = if sse { tf(format!("· đã nhận {n_in}")) } else { tf(format!("· đã nhận {n_in} · đã gửi {n_out}")) };
            ui.label(RichText::new(txt).size(12.0).color(p.fg3));
        }
    });
    ui.add_space(6.0);
    // Message composer (WebSocket) and headers.
    let sel = if t.req_tab == ReqTab::Headers { 1 } else { 0 };
    let nh = t.req["headers"].as_array().map_or(0, |a| a.iter().filter(|h| h["key"].as_str().is_some_and(|k| !k.is_empty())).count());
    let heads = [if sse { tr("Thông tin").to_string() } else { tr("Tin nhắn").to_string() }, if nh > 0 { format!("Headers ({nh})") } else { "Headers".to_string() }];
    if let Some(k) = kit::segmented(ui, p, "live-tab", sel, &[&heads[0], &heads[1]]) {
        t.req_tab = if k == 1 { ReqTab::Headers } else { ReqTab::Body };
    }
    ui.add_space(4.0);
    if t.req_tab == ReqTab::Headers {
        let mut rows = t.req["headers"].take();
        if !rows.is_array() {
            rows = json!([]);
        }
        kv_table(ui, p, &mut rows, "live-h", false, &mut t.bulk, ("Key", "Value"), Some(vars));
        t.req["headers"] = rows;
        if !sse {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Subprotocols").color(p.fg2));
                let mut pr = t.req["protocols"].as_str().unwrap_or("").to_string();
                if ui.add(egui::TextEdit::singleline(&mut pr).align(egui::Align2::LEFT_CENTER).hint_text(tr("vd. graphql-ws, mqtt")).desired_width(320.0)).changed() {
                    t.req["protocols"] = json!(pr);
                }
            });
        }
        ui.label(RichText::new(tr("Header được gửi kèm lúc bắt tay; các {{biến}} được điền từ môi trường đang dùng.")).size(11.5).color(p.fg3));
    } else if sse {
        ui.label(RichText::new(tr("Server-Sent Events chỉ nhận: kết nối, rồi mỗi sự kiện hiện ở dưới kèm tên sự kiện. Dùng Headers để gửi token.")).size(12.0).color(p.fg2));
    } else {
        let mut msg = t.req["message"].as_str().unwrap_or("").to_string();
        let fmt = t.req["msgFormat"].as_str().unwrap_or("json").to_string();
        let mut send = false;
        ui.horizontal_top(|ui| {
            let w = ui.available_width() - 130.0;
            egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(6).show(ui, |ui| {
                ui.set_width(w);
                // As tall as the three controls beside it.
                ui.set_min_height(80.0);
                egui::ScrollArea::vertical().id_salt("live-msg").max_height(130.0).show(ui, |ui| {
                    let is_json = fmt == "json";
                    let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap: f32| {
                        let mut job = if is_json { json_job(buf.as_str(), p) } else { egui::text::LayoutJob::simple(buf.as_str().to_string(), egui::FontId::monospace(12.5), p.fg, wrap) };
                        job.wrap.max_width = wrap;
                        ui.fonts_mut(|f| f.layout_job(job))
                    };
                    let r = ui.add(egui::TextEdit::multiline(&mut msg).font(egui::TextStyle::Monospace).desired_rows(5).desired_width(f32::INFINITY).frame(egui::Frame::NONE).layouter(&mut layouter));
                    if r.has_focus() && ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Enter)) {
                        send = true;
                    }
                });
            });
            ui.vertical(|ui| {
                let open = state == Some(crate::apix::LiveState::Open);
                if ui.add_enabled_ui(open, |ui| ui.add_sized([110.0, 30.0], kit::primary(tr("Gửi"), p))).inner.on_hover_text("Ctrl+Enter").on_disabled_hover_text(tr("Hãy kết nối trước")).clicked() {
                    send = true;
                }
                egui::ComboBox::from_id_salt("live-fmt").width(110.0).selected_text(if fmt == "json" { "JSON" } else { tr("Chữ") }).show_ui(ui, |ui| {
                    if ui.selectable_label(fmt == "json", "JSON").clicked() {
                        t.req["msgFormat"] = json!("json");
                    }
                    if ui.selectable_label(fmt != "json", tr("Chữ")).clicked() {
                        t.req["msgFormat"] = json!("text");
                    }
                });
                if fmt == "json" && ui.add_sized([110.0, 26.0], egui::Button::new(tr("Định dạng"))).clicked() {
                    if let Some(x) = crate::apix::pretty_json(&msg, false) {
                        msg = x;
                    }
                }
            });
        });
        if t.req["message"].as_str() != Some(msg.as_str()) {
            t.req["message"] = json!(msg);
        }
        if send {
            let text = resolve(&msg, vars);
            if let Some(why) = masked_message(&text) {
                kit::toast(ui.ctx(), kit::Kind::Error, why);
            } else if fmt == "json" && serde_json::from_str::<Value>(&text).is_err() {
                kit::toast(ui.ctx(), kit::Kind::Error, tr("Tin nhắn không phải JSON hợp lệ (đổi định dạng sang Chữ để gửi nguyên văn)"));
            } else if let Some(l) = t.live.as_mut() {
                if !l.send(&text) {
                    kit::toast(ui.ctx(), kit::Kind::Error, tr("Chưa kết nối"));
                }
            }
        }
    }
    if t.req != before {
        t.dirty = true;
    }
    ui.add_space(8.0);
    // Message log.
    ui.horizontal(|ui| {
        ui.label(RichText::new(tr("Tin nhắn")).family(crate::theme::semibold()));
        ui.add(egui::TextEdit::singleline(&mut t.live_filter).align(egui::Align2::LEFT_CENTER).hint_text(tr("Lọc")).desired_width(200.0));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if let Some(l) = t.live.as_mut() {
                if kit::icon_btn(ui, p, "trash", tr("Xoá tin nhắn")).clicked() {
                    l.log.clear();
                }
                if kit::icon_btn(ui, p, "copy", tr("Sao chép mọi tin nhắn")).clicked() {
                    let all: Vec<String> = l.log.iter().map(|m| format!("{} {} {}", crate::apix::time_label(m.at), ["·", "↓", "↑", "!"][m.kind as usize], m.text)).collect();
                    ui.ctx().copy_text(all.join("\n"));
                }
            }
        });
    });
    ui.add_space(4.0);
    egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(6).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.set_min_height(ui.available_height() - 4.0);
        let Some(l) = t.live.as_mut() else {
            kit::empty_state(ui, p, "link", RichText::new(tr("Chưa kết nối")).family(crate::theme::semibold()), if sse { tr("Kết nối để bắt đầu nhận sự kiện") } else { tr("Kết nối rồi gửi tin nhắn; phản hồi hiện ở đây") }, |_| {});
            return;
        };
        let f = t.live_filter.to_lowercase();
        egui::ScrollArea::vertical().id_salt("live-log").auto_shrink(false).stick_to_bottom(true).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            // Log lines, not form rows: closer together.
            ui.spacing_mut().interact_size.y = 22.0;
            for m in l.log.iter_mut() {
                if !f.is_empty() && !m.text.to_lowercase().contains(&f) && !m.tag.to_lowercase().contains(&f) {
                    continue;
                }
                let (arrow, c) = match m.kind {
                    1 => ("↓", kit::ok_text(p)),
                    2 => ("↑", p.accent),
                    3 => ("!", kit::bad_text(p)),
                    _ => ("•", p.fg3),
                };
                let one: String = m.text.lines().next().unwrap_or("").chars().take(220).collect();
                // The hover shade goes under the row (it was painted over the text and dimmed it).
                let shade = ui.painter().add(egui::Shape::Noop);
                let resp = ui.horizontal(|ui| {
                    ui.add_sized([12.0, 18.0], egui::Label::new(RichText::new(arrow).size(13.0).family(crate::theme::bold()).color(c)));
                    ui.label(RichText::new(crate::apix::time_label(m.at)).size(11.0).monospace().color(p.fg3));
                    if !m.tag.is_empty() {
                        tag(ui, &m.tag, 10.5, 17.0, method_color("SSE", p));
                    }
                    let col = if m.kind == 0 { p.fg2 } else if m.kind == 3 { kit::bad_text(p) } else { p.fg };
                    ui.add(egui::Label::new(RichText::new(one).monospace().size(12.0).color(col)).truncate());
                });
                let row = resp.response.interact(egui::Sense::click());
                if row.hovered() {
                    ui.painter().set(shade, egui::epaint::RectShape::filled(row.rect, 3.0, p.bg3));
                }
                if row.clicked() && (m.kind == 1 || m.kind == 2) {
                    m.open = !m.open;
                }
                if m.open {
                    let pretty = serde_json::from_str::<Value>(&m.text).ok().and_then(|v| serde_json::to_string_pretty(&v).ok()).unwrap_or_else(|| m.text.clone());
                    egui::Frame::new().fill(p.bg).corner_radius(4).inner_margin(egui::Margin { left: 26, right: 6, top: 4, bottom: 4 }).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_top(|ui| {
                            let job = if pretty.trim_start().starts_with(['{', '[']) { json_job(&pretty, p) } else { egui::text::LayoutJob::simple(pretty.clone(), egui::FontId::monospace(12.5), p.fg, ui.available_width() - 30.0) };
                            ui.add(egui::Label::new(job).selectable(true));
                            if kit::icon_btn(ui, p, "copy", tr("Sao chép")).clicked() {
                                ui.ctx().copy_text(m.text.clone());
                            }
                        });
                    });
                }
            }
        });
    });
    if ui.input(|x| x.modifiers.command && x.key_pressed(egui::Key::S)) {
        out.save = true;
    }
}

/// A label of the time axis: one decimal on a short axis (1 ms read "1, 0, 0").
fn axis_label(v: f32, max: f32) -> String {
    if max < 10.0 && v.fract() != 0.0 { format!("{v:.1}") } else { format!("{v:.0}") }
}

/// How long each part of the request took, and this request's times across the history.
fn timing_ui(ui: &mut egui::Ui, p: &Palette, t: &Tab, r: &Value, hist: &[crate::apix::Hist]) {
    let tm = &r["timing"];
    let total = r["ms"].as_f64().unwrap_or(0.0);
    egui::ScrollArea::vertical().id_salt("res-timing").auto_shrink(false).show(ui, |ui| {
        if tm.is_object() {
            let dns = tm["dns"].as_f64();
            let wait = tm["wait"].as_f64().unwrap_or(total);
            let dl = tm["download"].as_f64().unwrap_or(0.0);
            let rows: Vec<(&str, &str, Option<f64>, Color32)> = vec![
                (tr("Tra DNS"), tr("Tra ngay trước khi gửi request"), dns, Color32::from_rgb(0x0e, 0x9f, 0x9a)),
                (tr("Chờ (TTFB)"), tr("Kết nối, TLS và phần việc của máy chủ, tới khi có header phản hồi"), Some(wait), Color32::from_rgb(0xd2, 0x99, 0x22)),
                (tr("Tải nội dung"), tr("Đọc body của phản hồi"), Some(dl), Color32::from_rgb(0x2f, 0x6f, 0xe4)),
            ];
            let span = rows.iter().filter_map(|x| x.2).sum::<f64>().max(1.0);
            ui.label(RichText::new(tf(format!("Tổng {total:.0} ms"))).family(crate::theme::semibold()).size(14.0));
            ui.add_space(6.0);
            let mut x0 = 0.0;
            for (label, help, v, c) in rows {
                ui.horizontal(|ui| {
                    left_label(ui, RichText::new(label).size(12.5), 110.0, 20.0).on_hover_text(help);
                    let w = (ui.available_width() - 90.0).max(100.0);
                    let (rr, _) = ui.allocate_exact_size(egui::vec2(w, 14.0), egui::Sense::hover());
                    ui.painter().rect_filled(rr, 3.0, p.bg2);
                    match v {
                        Some(v) => {
                            let a = rr.left() + (x0 / span * w as f64) as f32;
                            let b = (a + (v / span * w as f64) as f32).max(a + 2.0);
                            ui.painter().rect_filled(egui::Rect::from_min_max(egui::pos2(a, rr.top()), egui::pos2(b.min(rr.right()), rr.bottom())), 3.0, c);
                            x0 += v;
                            ui.label(RichText::new(format!("{v:.1} ms")).size(12.0).monospace());
                        }
                        None => {
                            ui.label(RichText::new("—").color(p.fg3));
                        }
                    }
                });
            }
            ui.add_space(2.0);
            ui.label(RichText::new(tr("Thời gian DNS đo bằng một lần tra riêng ngay trước khi gửi; khi hệ thống đã nhớ tên này thì gần bằng 0.")).size(11.0).color(p.fg3));
        } else {
            ui.label(RichText::new(tf(format!("Tổng {total:.0} ms (gửi lại để xem chi tiết)"))).color(p.fg2));
        }
        ui.add_space(14.0);
        // This request across the history.
        let runs: Vec<&crate::apix::Hist> = {
            let mut v: Vec<&crate::apix::Hist> = hist.iter().filter(|h| crate::apix::same_request(&h.req, &t.req)).collect();
            let n = v.len();
            v.drain(..n.saturating_sub(60));
            v
        };
        ui.label(RichText::new(tr("Request này qua thời gian")).family(crate::theme::semibold()).size(14.0));
        if runs.len() < 2 {
            ui.label(RichText::new(tr("Gửi thêm vài lần để xem biểu đồ thời gian phản hồi.")).size(12.0).color(p.fg3));
            return;
        }
        let mut ms: Vec<u64> = runs.iter().map(|h| h.ms).collect();
        ms.sort_unstable();
        let avg = ms.iter().sum::<u64>() as f64 / ms.len() as f64;
        let p95 = ms[((ms.len() as f64 * 0.95).ceil() as usize).saturating_sub(1).min(ms.len() - 1)];
        ui.horizontal(|ui| {
            for (k, v) in [(tr("lần chạy"), ms.len().to_string()), ("min", format!("{} ms", ms[0])), ("avg", format!("{avg:.0} ms")), ("p95", format!("{p95} ms")), ("max", format!("{} ms", ms[ms.len() - 1]))] {
                ui.label(RichText::new(k).size(11.5).color(p.fg3));
                ui.label(RichText::new(v).size(12.5).family(crate::theme::semibold()));
                ui.add_space(8.0);
            }
        });
        ui.add_space(4.0);
        let h = 140.0;
        let (rr, chart) = ui.allocate_exact_size(egui::vec2(ui.available_width(), h + 18.0), egui::Sense::hover());
        let plot = egui::Rect::from_min_max(egui::pos2(rr.left() + 40.0, rr.top()), egui::pos2(rr.right(), rr.top() + h));
        let max = (*ms.last().unwrap()).max(1) as f32;
        let painter = ui.painter();
        for frac in [0.0f32, 0.5, 1.0] {
            let y = plot.bottom() - frac * h;
            painter.hline(plot.x_range(), y, Stroke::new(1.0, p.border.gamma_multiply(0.6)));
            painter.text(egui::pos2(plot.left() - 6.0, y), egui::Align2::RIGHT_CENTER, axis_label(max * frac, max), egui::FontId::proportional(10.0), p.fg3);
        }
        let avg_y = plot.bottom() - avg as f32 / max * h;
        painter.hline(plot.x_range(), avg_y, Stroke::new(1.0, p.accent.gamma_multiply(0.7)));
        painter.text(egui::pos2(plot.right(), avg_y - 2.0), egui::Align2::RIGHT_BOTTOM, "avg", egui::FontId::proportional(10.0), p.accent);
        let n = runs.len() as f32;
        let slot = plot.width() / n;
        let bw = (slot * 0.7).clamp(2.0, 26.0);
        let hover = ui.input(|i| i.pointer.hover_pos());
        let mut tip = None;
        for (k, run) in runs.iter().enumerate() {
            let cx = plot.left() + slot * (k as f32 + 0.5);
            let bh = (run.ms as f32 / max * h).max(1.5);
            let bar = egui::Rect::from_min_max(egui::pos2(cx - bw / 2.0, plot.bottom() - bh), egui::pos2(cx + bw / 2.0, plot.bottom()));
            let ok = run.status.starts_with('2');
            let hot = hover.is_some_and(|hp| hp.x >= cx - slot / 2.0 && hp.x < cx + slot / 2.0 && hp.y >= plot.top() && hp.y <= plot.bottom());
            let c = if ok { GREEN } else { RED };
            ui.painter().rect_filled(bar, 2.0, if hot { c } else { c.gamma_multiply(0.75) });
            if hot {
                tip = Some(format!("{} · {}\n{} · {} ms", crate::apix::day_label(run.at, crate::apix::now_ms()), crate::apix::time_label(run.at), run.status, run.ms));
            }
        }
        ui.painter().text(egui::pos2(plot.left(), rr.bottom()), egui::Align2::LEFT_BOTTOM, tr("cũ hơn"), egui::FontId::proportional(10.0), p.fg3);
        ui.painter().text(egui::pos2(plot.right(), rr.bottom()), egui::Align2::RIGHT_BOTTOM, tr("mới nhất"), egui::FontId::proportional(10.0), p.fg3);
        if let Some(tip) = tip {
            chart.on_hover_text_at_pointer(tip);
        }
    });
}

/// Line diff of this response against an earlier one (this tab's previous, or the history).
fn diff_ui(ui: &mut egui::Ui, p: &Palette, t: &mut Tab, r: &Value, hist: &[crate::apix::Hist]) {
    let now = crate::apix::now_ms();
    let mut choices: Vec<(String, Value)> = vec![];
    if let Some(prev) = &t.prev {
        choices.push((tf(format!("Phản hồi trước trong tab này · {} · {} ms", prev["status"], prev["ms"])), prev.clone()));
    }
    let kept = crate::apix::keep_response(r);
    for h in hist.iter().rev().filter(|h| crate::apix::same_request(&h.req, &t.req)) {
        let Some(resp) = &h.resp else { continue };
        if *resp == kept || t.prev.as_ref().is_some_and(|x| crate::apix::keep_response(x) == *resp) {
            continue;
        }
        choices.push((format!("{} {} · {} · {} ms", crate::apix::day_label(h.at, now), crate::apix::time_label(h.at), h.status, h.ms), resp.clone()));
        if choices.len() >= 40 {
            break;
        }
    }
    if choices.is_empty() {
        kit::empty_state(ui, p, "compare", RichText::new(tr("Chưa có gì để so sánh")).family(crate::theme::semibold()), tr("Gửi lại request này (hoặc mở nó từ Lịch sử); thay đổi giữa hai phản hồi sẽ hiện ở đây."), |_| {});
        return;
    }
    t.diff_with = t.diff_with.min(choices.len() - 1);
    ui.horizontal(|ui| {
        ui.label(RichText::new(tr("So với")).color(p.fg2));
        egui::ComboBox::from_id_salt("diff-with").width(ui.available_width().clamp(120.0, 360.0)).truncate().selected_text(&choices[t.diff_with].0).show_ui(ui, |ui| {
            for (k, (label, _)) in choices.iter().enumerate() {
                if ui.selectable_label(t.diff_with == k, label).clicked() {
                    t.diff_with = k;
                }
            }
        });
    });
    let old = &choices[t.diff_with].1;
    let key = format!("{}|{}|{}|{}|{}", t.diff_with, old["ms"], old["body"].as_str().map_or(0, str::len), r["ms"], r["body"].as_str().map_or(0, str::len));
    if t.diff_cache.as_ref().is_none_or(|(k, _)| *k != key) {
        let (a, b) = crate::apix::diff_pair(old, r);
        let lines = crate::apix::diff_lines(&a, &b).into_iter().map(|(o, l)| (o, l.to_string())).collect();
        t.diff_cache = Some((key, lines));
    }
    let lines = &t.diff_cache.as_ref().unwrap().1;
    use crate::apix::Op;
    let adds = lines.iter().filter(|x| x.0 == Op::Add).count();
    let dels = lines.iter().filter(|x| x.0 == Op::Del).count();
    if adds + dels == 0 {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            crate::icons::show(ui, "check", 14.0, kit::ok_text(p));
            ui.label(RichText::new(tr("Hai phản hồi giống nhau.")).color(p.fg2));
        });
        // Then it holds only for that part. (With changes, the compared text itself says so.)
        if crate::apix::diff_cut(old, r) {
            ui.label(RichText::new(tr("Chỉ so sánh 64 KB đầu của nội dung")).size(11.5).color(p.fg3));
        }
        return;
    }
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("+{adds}")).family(crate::theme::semibold()).color(kit::ok_text(p)));
        ui.label(RichText::new(format!("−{dels}")).family(crate::theme::semibold()).color(kit::bad_text(p)));
        ui.label(RichText::new(tr("dòng · khoá JSON được sắp xếp trước, nên chỉ hiện thay đổi thật")).size(11.5).color(p.fg3));
    });
    ui.add_space(4.0);
    // Changed lines with 3 lines of context; long unchanged runs fold.
    let near: Vec<bool> = {
        let mut v = vec![false; lines.len()];
        for (k, (o, _)) in lines.iter().enumerate() {
            if *o != Op::Same {
                for x in k.saturating_sub(3)..(k + 4).min(lines.len()) {
                    v[x] = true;
                }
            }
        }
        v
    };
    let font = egui::FontId::monospace(12.0);
    egui::Frame::new().fill(p.bg2).corner_radius(6).inner_margin(6).show(ui, |ui| {
        // Rows as wide as the longest line shown, so the horizontal scroll reaches its end (a
        // fixed width cut long lines off with no way to see the rest).
        let cw = ui.fonts_mut(|f| f.glyph_width(&font, '0'));
        let longest = lines.iter().zip(&near).filter(|(_, n)| **n).take(6000).map(|((_, l), _)| l.chars().count()).max().unwrap_or(0);
        egui::ScrollArea::both().id_salt("res-diff").auto_shrink(false).show(ui, |ui| {
            let w = ui.available_width().max(600.0).max(28.0 + longest as f32 * cw);
            let mut k = 0;
            let mut shown = 0;
            while k < lines.len() && shown < 6000 {
                if !near[k] {
                    let start = k;
                    while k < lines.len() && !near[k] {
                        k += 1;
                    }
                    ui.label(RichText::new(tf(format!("    ··· {} dòng không đổi", k - start))).size(11.0).color(p.fg3));
                    continue;
                }
                let (o, l) = &lines[k];
                let (sign, bg, fg) = match o {
                    Op::Add => ("+", GREEN.gamma_multiply(0.16), p.fg),
                    Op::Del => ("−", RED.gamma_multiply(0.16), p.fg),
                    Op::Same => (" ", Color32::TRANSPARENT, p.fg2),
                };
                let (rr, _) = ui.allocate_exact_size(egui::vec2(w, 17.0), egui::Sense::hover());
                if bg != Color32::TRANSPARENT {
                    ui.painter().rect_filled(rr, 0.0, bg);
                }
                ui.painter().text(egui::pos2(rr.left() + 4.0, rr.center().y), egui::Align2::LEFT_CENTER, sign, font.clone(), if *o == Op::Add { kit::ok_text(p) } else if *o == Op::Del { kit::bad_text(p) } else { p.fg3 });
                ui.painter().text(egui::pos2(rr.left() + 20.0, rr.center().y), egui::Align2::LEFT_CENTER, l, font.clone(), fg);
                k += 1;
                shown += 1;
            }
        });
    });
}

#[cfg(test)]
mod color_tests {
    use super::*;

    /// Method and status labels keep 4.5:1 on the page background of every built-in theme.
    #[test]
    fn method_and_status_colors_are_readable_in_every_theme() {
        for p in crate::theme::PRESETS {
            for m in ["GET", "POST", "PUT", "PATCH", "DELETE", "WS", "SSE", "HEAD"] {
                let c = crate::theme::contrast(method_color(m, p), p.bg);
                assert!(c >= 4.5, "{m} on {}: {c:.2}", p.id);
            }
            for s in [200, 301, 404, 500] {
                let c = crate::theme::contrast(status_color(s, p), p.bg);
                assert!(c >= 4.5, "{s} on {}: {c:.2}", p.id);
            }
        }
    }
}

#[cfg(test)]
mod popup_tests {
    use super::*;

    #[test]
    fn active_tab_skips_popped_out_ones() {
        // Tabs 1 and 2 are in their own windows.
        let shown = [true, false, false, true];
        assert_eq!(nearest_shown(&shown, 0), 0);
        assert_eq!(nearest_shown(&shown, 1), 3);
        assert_eq!(nearest_shown(&shown, 2), 3);
        assert_eq!(nearest_shown(&[true, true, false], 2), 1);
        assert_eq!(nearest_shown(&[true, false], 9), 0);
        // None shown, or no tabs: nothing better than where it was (clamped).
        assert_eq!(nearest_shown(&[false, false], 1), 1);
        assert_eq!(nearest_shown(&[], 3), 0);
    }

    #[test]
    fn ctrl_tab_cycles_over_the_bar_only() {
        let shown = [true, false, true, false];
        assert_eq!(cycle_shown(&shown, 0, false), 2);
        assert_eq!(cycle_shown(&shown, 2, false), 0);
        assert_eq!(cycle_shown(&shown, 0, true), 2);
        assert_eq!(cycle_shown(&[true], 0, false), 0);
        assert_eq!(cycle_shown(&[false, false], 0, false), 0);
    }

    #[test]
    fn popup_titles_and_window_ids() {
        assert_eq!(popup_title(&json!({ "type": "request", "method": "post", "name": " Create user " })), "POST Create user");
        assert_eq!(popup_title(&json!({ "type": "request", "name": "" })), "GET");
        assert_eq!(popup_title(&json!({ "type": "ws", "url": "wss://x/socket", "name": "Echo" })), "WS Echo");
        assert_ne!(popup_viewport(1), popup_viewport(2));
        assert_eq!(popup_viewport(7), kit::popup_viewport_id(&("api-tab", 7u64)));
    }
}

#[cfg(test)]
mod pass9_tests {
    use super::*;

    #[test]
    fn generated_variables_differ_every_time() {
        let ids: HashSet<String> = (0..300).map(|_| uuid_v4()).collect();
        assert_eq!(ids.len(), 300, "two {{$guid}} in one tick came out equal");
        for u in ids.iter().take(20) {
            let b = u.as_bytes();
            assert_eq!(u.len(), 36, "{u}");
            assert_eq!((b[8], b[13], b[14], b[18], b[23]), (b'-', b'-', b'4', b'-', b'-'), "{u}");
            assert!(matches!(b[19], b'8' | b'9' | b'a' | b'b'), "{u}");
        }
        let ints: Vec<u64> = (0..300).map(|_| dynamic_var("$randomInt").unwrap().parse().unwrap()).collect();
        assert!(ints.iter().all(|n| *n <= 1000));
        assert!(ints.iter().any(|n| n % 100 != 0), "only multiples of 100: {ints:?}");
        let s = resolve("{{$guid}} {{ $guid }}", &HashMap::new());
        let (a, b) = s.split_once(' ').unwrap();
        assert_ne!(a, b);
        assert!(matches!(dynamic_var("$randomBoolean").as_deref(), Some("true" | "false")));
        let c = dynamic_var("$randomAlphaNumeric").unwrap();
        assert!(c.len() == 1 && c.chars().all(|x| x.is_ascii_alphanumeric()), "{c}");
        assert!(dynamic_var("$randomEmail").unwrap().ends_with("@example.com"));
        assert_eq!(dynamic_var("$nope"), None);
        assert_eq!(dynamic_var("plain"), None);
        // An unknown generated name is sent as written; a variable still wins over nothing.
        assert_eq!(resolve("{{$nope}}", &HashMap::new()), "{{$nope}}");
        assert_eq!(resolve("{{x}}", &HashMap::from([("x".to_string(), "1".to_string())])), "1");
        for n in DYNAMIC_VARS {
            assert!(dynamic_var(n).is_some(), "{n}");
        }
    }

    #[test]
    fn deleting_a_folder_handles_the_tabs_inside() {
        let ws = json!({ "collections": [{ "type": "collection", "id": "c", "items": [
            { "type": "folder", "id": "f", "items": [{ "type": "request", "id": "r1" }, { "type": "folder", "id": "f2", "items": [{ "type": "request", "id": "r2" }] }] },
            { "type": "request", "id": "r3" }] }] });
        let f = find_node(ws["collections"].as_array().unwrap(), "f").unwrap();
        let mut gone = HashSet::new();
        subtree_ids(f, &mut gone);
        assert_eq!(gone, HashSet::from(["r1".to_string(), "f2".to_string(), "r2".to_string()]));
        gone.insert("f".into());
        let mut dirty = Tab::new(Some("r1".into()), json!({}));
        dirty.dirty = true;
        let clean = Tab::new(Some("r2".into()), json!({}));
        let other = Tab::new(Some("r3".into()), json!({}));
        let new = Tab::new(None, json!({}));
        let (d, c) = (dirty.uid, clean.uid);
        let (kept, close) = tabs_of_deleted(&[dirty, clean, other, new], &gone);
        assert_eq!((kept, close), (vec![d], vec![c]));
    }

    #[test]
    fn environment_copy_tabs_to_the_right_and_failed_runs() {
        let mut envs = json!([{ "id": "a", "name": "Dev", "values": [{ "key": "k", "value": "v" }] }, { "id": "b", "name": "Prod" }]);
        let id = dup_env(&mut envs, "a").unwrap();
        assert_eq!(envs[1]["id"], id.as_str());
        assert_eq!((&envs[1]["name"], &envs[1]["values"]), (&json!("Dev Copy"), &envs[0]["values"]));
        assert_eq!(envs[2]["id"], "b");
        assert_ne!(id, "a");
        assert_eq!(dup_env(&mut envs, "zz"), None);
        assert_eq!(dup_env(&mut Value::Null, "a"), None);
        // Tab 2 is in its own window: it stays.
        let tabs = [(10, false), (11, false), (12, true), (13, false)];
        assert_eq!(tabs_right_of(&tabs, 0), vec![11, 13]);
        assert_eq!(tabs_right_of(&tabs, 3), Vec::<u64>::new());
        assert_eq!(tabs_right_of(&tabs, 9), Vec::<u64>::new());
        let row = |error: bool, pass: bool| RunRow { name: "n".into(), method: "GET".into(), url: "u".into(), status: "200".into(), ms: 1, tests: vec![("t".into(), pass, "x".into())], error, detail: None, open: false };
        let queue: Vec<(Option<String>, Value)> = (0..4).map(|k| (Some(format!("r{k}")), json!({ "k": k }))).collect();
        // Stopped after three: the fourth never ran and is not "failed".
        let rows = vec![row(false, true), row(true, true), row(false, false)];
        let again = failed_queue(&queue, &rows);
        assert_eq!(again.iter().map(|q| q.0.clone().unwrap()).collect::<Vec<_>>(), ["r1", "r2"]);
    }
}

#[cfg(test)]
mod send_tests {
    use super::*;

    #[test]
    fn body_is_capped_without_losing_the_part_that_fits() {
        let mut buf = vec![];
        assert!(!push_capped(&mut buf, b"abc", 5));
        assert!(push_capped(&mut buf, b"defg", 5));
        assert_eq!(buf, b"abcde");
        // Full already: nothing more is added.
        assert!(push_capped(&mut buf, b"x", 5));
        assert_eq!(buf.len(), 5);
        assert!(!push_capped(&mut buf, b"", 5));
    }

    #[test]
    fn bad_headers_are_named_before_sending() {
        assert!(header_problem("X-Trace-Id", "abc 123").is_none());
        assert!(header_problem("Accept", "").is_none());
        assert!(header_problem("Bad Name", "v").is_some());
        assert!(header_problem("", "v").is_some());
        assert!(header_problem("Tên", "v").is_some());
        assert!(header_problem("X-A", "line\nbreak").is_some());
    }

    #[test]
    fn send_needs_a_url_and_waits_read_well() {
        assert!(send_blocked(&json!({ "url": "  " })).is_some());
        assert!(send_blocked(&json!({})).is_some());
        assert!(send_blocked(&json!({ "url": "localhost:9200" })).is_none());
        assert_eq!(wait_label(0.42), "0.4 s");
        assert_eq!(wait_label(12.9), "12 s");
        assert_eq!(wait_label(125.0), "2 min 05 s");
        assert_eq!(wait_label(f64::NAN), "0.0 s");
        assert_eq!(wait_label(-3.0), "0.0 s");
    }

    #[test]
    fn console_hides_credentials_until_asked() {
        let h = json!([["Authorization", "Bearer abc.def"], ["Accept", "*/*"], ["X-My-Api-Key", "k123"]]);
        let masked = header_lines(&h, true);
        assert!(!masked.contains("abc.def") && !masked.contains("k123"), "{masked}");
        assert!(masked.contains("Accept: */*") && masked.contains("Bearer "));
        assert!(header_lines(&h, false).contains("Bearer abc.def"));
        assert_eq!(header_lines(&Value::Null, true), "");
        let url = "https://user:pw@api.test/x?token=s3cret&page=2";
        let shown = console_url(url, true);
        assert!(!shown.contains("s3cret") && !shown.contains(":pw@") && shown.contains("page=2"), "{shown}");
        assert_eq!(console_url(url, false), url);
    }

    #[test]
    fn cancel_stops_the_wait_and_clears_the_tab() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        let stop = tokio::sync::Notify::new();
        // A future that never ends comes back as None once stopped (notified before or during).
        stop.notify_one();
        assert_eq!(rt.block_on(until_stopped(std::future::pending::<u8>(), &stop)), None);
        assert_eq!(rt.block_on(until_stopped(async { 7u8 }, &stop)), Some(7));
        let mut t = Tab::new(None, blank_request("x"));
        let n = std::sync::Arc::new(tokio::sync::Notify::new());
        t.stop = Some(n.clone());
        t.sent_at = Some(std::time::Instant::now());
        t.spec = Some(json!({}));
        t.cancel_send();
        assert!(t.stop.is_none() && t.sent_at.is_none() && t.spec.is_none() && t.sending.is_none());
        // The stop reached the request's future.
        assert_eq!(rt.block_on(until_stopped(std::future::pending::<u8>(), &n)), None);
        assert!(shortcuts().iter().any(|(_, k)| *k == "Esc"));
    }
}

#[cfg(test)]
mod pass10_tests {
    use super::*;

    #[test]
    fn relay_errors_say_what_happened() {
        let st = |n: u16| reqwest::StatusCode::from_u16(n).unwrap();
        assert_eq!(relay_answer(st(200), r#"{"state":{}}"#).unwrap()["state"], json!({}));
        assert!(relay_answer(st(200), "<html>").unwrap_err().starts_with("200 OK: "));
        // A proxy's HTML page: the status only, not a JSON decoding error.
        assert_eq!(relay_answer(st(502), "<html><body>Bad gateway</body></html>").unwrap_err(), "502 Bad Gateway");
        assert_eq!(relay_answer(st(400), r#"{"error":"bad state"}"#).unwrap_err(), "bad state");
        assert_eq!(relay_answer(st(503), "maintenance\nback soon").unwrap_err(), "503 Service Unavailable: maintenance");
        assert_eq!(relay_answer(st(401), "").unwrap_err(), "401 Unauthorized");
    }

    #[test]
    fn the_last_enabled_row_of_a_name_wins_and_captures_go_there() {
        let mut st = json!({ "activeEnv": "e", "environments": [{ "id": "e", "values": [
            { "key": "a", "value": "1", "enabled": true },
            { "key": "a ", "value": "2", "enabled": true },
            { "key": "a", "value": "3", "enabled": false },
            { "key": "n", "value": 5 },
            { "key": "f", "value": false }] }],
            "globals": [{ "key": "a", "value": "g" }, { "key": "b", "value": "x" }] });
        let vars = variables(&st, None);
        assert_eq!(vars.get("a").map(String::as_str), Some("2"), "what the duplicate warning promises");
        assert_eq!(vars.get("n").map(String::as_str), Some("5"));
        assert_eq!(vars.get("f").map(String::as_str), Some("false"));
        assert_eq!(vars.get("b").map(String::as_str), Some("x"));
        let rows = st["environments"][0]["values"].as_array().unwrap().clone();
        assert_eq!(capture_row(&rows, "a"), Some(1));
        assert_eq!(capture_row(&rows[2..], "a"), Some(0), "only a disabled row: that one");
        assert_eq!(capture_row(&rows, "zz"), None);
        // A captured value lands in the row sending reads.
        let req = json!({ "captures": [{ "enabled": true, "var": "a", "source": "json", "path": "tok" }] });
        let resp = json!({ "status": 200, "body": "{\"tok\":\"T\"}" });
        assert_eq!(apply_captures(&mut st, &req, &resp), vec!["a".to_string()]);
        assert_eq!(variables(&st, None).get("a").map(String::as_str), Some("T"));
        assert_eq!(st["environments"][0]["values"][0]["value"], "1");
    }

    #[test]
    fn recursive_paths_are_not_read_as_plain_ones() {
        let resp = json!({ "status": 200, "body": r#"{"id":9,"items":[{"id":1}]}"# });
        assert_eq!(response_value("json", "id", &resp).as_deref(), Some("9"));
        let all = response_value("json", "$..id", &resp).unwrap();
        assert!(all.starts_with('[') && all.contains('9') && all.contains('1'), "{all}");
    }

    #[test]
    fn curl_options_with_values_do_not_become_the_url() {
        let mut r = blank_request("x");
        apply_curl(&mut r, "curl --max-redirs 5 --cacert ca.pem -c jar.txt --compressed https://x.test/a").unwrap();
        assert_eq!((&r["method"], &r["url"]), (&json!("GET"), &json!("https://x.test/a")));
        assert!(graphql_vars_problem("").is_none());
        assert!(graphql_vars_problem("{\"id\": {{id}}, \"q\": \"{{q}}\"}").is_none());
        assert!(graphql_vars_problem("{bad").is_some());
    }

    #[test]
    fn tree_rows_become_checks_and_variables() {
        let body = json!({ "data": { "id": 7, "name": "Ân", "tags": ["a"], "ok": true, "n": null }, "a b": 1 });
        let resp = json!({ "status": 200, "body": body.to_string() });
        let paths = ["$.data.id", "$.data.name", "$.data.tags", "$.data.ok", "$.data.n", "$['a b']"];
        let values = [json!(7), json!("Ân"), json!(["a"]), json!(true), Value::Null, json!(1)];
        let req = json!({ "assertions": paths.iter().zip(&values).map(|(p, v)| check_row(p, v)).collect::<Vec<_>>() });
        let got = run_tests(&req, &resp);
        assert_eq!(got.len(), 6);
        assert!(got.iter().all(|t| t.1), "{got:?}");
        assert_eq!(check_row("$.data.tags", &json!([]))["op"], "exists");
        assert_eq!(check_row("$.data.id", &json!(7))["value"], "7");
        assert_eq!(capture_from("$.data.access_token", "access_token", false)["var"], "access_token");
        assert_eq!(capture_from("$['x-y']", "x-y", false)["var"], "x_y");
        assert_eq!(capture_from("$[0]", "0", true)["var"], "value");
        assert_eq!(capture_from("$['--']", "--", false)["var"], "value");
        assert_eq!(capture_from("$.a", "a", false)["path"], "$.a");
    }

    #[test]
    fn runner_pause_keeps_the_run_busy() {
        let mut run = Runner::new("r".into(), vec![], 250);
        assert!(!run.busy() && run.delay == 250 && run.next == 0 && run.rows.is_empty());
        run.wait_until = Some(std::time::Instant::now());
        assert!(run.busy());
    }
}

#[cfg(test)]
mod send_tests2 {
    use super::*;

    #[test]
    fn a_cut_body_drops_only_a_half_character() {
        let s = "Xin chào Việt".as_bytes();
        assert_eq!(utf8_whole_len(s), s.len());
        // "ệ" is 3 bytes: cut after its first byte or two, those go.
        let at = "Xin chào Vi".len();
        assert_eq!(utf8_whole_len(&s[..at + 1]), at);
        assert_eq!(utf8_whole_len(&s[..at + 2]), at);
        assert_eq!(utf8_whole_len(&s[..at + 3]), at + 3);
        // Bad bytes in the middle are not a cut: nothing goes.
        assert_eq!(utf8_whole_len(b"a\xffb"), 3);
        assert_eq!(utf8_whole_len(b""), 0);
    }

    #[test]
    fn header_names_lose_stray_spaces() {
        let req = json!({ "method": "GET", "url": "http://x.test", "headers": [
            { "key": " X-Trace ", "value": "1" }, { "key": "   ", "value": "dropped" }, { "key": "Accept", "value": "*/*" } ] });
        let spec = build(&req, &HashMap::new(), &Value::Null);
        let names: Vec<&str> = spec["headers"].as_array().unwrap().iter().filter_map(|h| h[0].as_str()).collect();
        assert!(names.contains(&"X-Trace") && names.contains(&"Accept"), "{names:?}");
        assert!(!names.iter().any(|n| n.trim().is_empty() || n.trim() != *n), "{names:?}");
    }
}

#[cfg(test)]
mod pass12_tests {
    use super::*;

    #[test]
    fn kv_columns_cover_the_delete_cell() {
        // The sixth edge was missing: pointing at a row read past the array (a crash).
        for w in [200.0, 528.0, 1028.0] {
            let xs = kv_columns(w);
            assert_eq!(xs.len(), 6);
            assert!(xs.windows(2).all(|x| x[1] > x[0]), "{xs:?}");
        }
        let xs = kv_columns(1028.0);
        assert!((xs[5] - 1028.0).abs() < 0.01 && (xs[5] - xs[4] - 30.0).abs() < 0.01, "{xs:?}");
    }

    #[test]
    fn narrow_panes_keep_their_controls() {
        // The header: search clear of the picker, also in the smallest window.
        for avail in [391.0, 500.0, 900.0, 1400.0] {
            let env = env_combo_w(avail) + 54.0;
            let (lead, w) = header_search(avail, env);
            assert!(lead >= 8.0 && w >= 80.0 && lead + w + env <= avail, "{avail}: {lead} {w}");
        }
        for avail in [500.0, 528.0, 1028.0] {
            let (a, b, c, d) = test_columns(avail);
            assert!(a + b + c + d + 24.0 + 24.0 + 40.0 <= avail, "{avail}: {a} {b} {c} {d}");
        }
    }

    #[test]
    fn breadcrumbs_give_way() {
        let c: Vec<String> = ["Shop API", "Đơn hàng và giao hàng", "Nội bộ"].map(String::from).to_vec();
        assert_eq!(crumb_labels(&c, 100), c);
        assert_eq!(crumb_labels(&c, 5), vec!["…".to_string(), "Nội bộ".to_string()]);
        assert_eq!(crumb_labels(&c[1..2], 5), vec!["Đơn hàng …".to_string()]);
        assert!(crumb_labels(&[], 0).is_empty());
    }

    #[test]
    fn only_huge_lines_force_wrapping() {
        assert!(!has_huge_line(&"short line\n".repeat(1000)));
        assert!(has_huge_line(&format!("a\n{}", "x".repeat(4001))));
        assert_eq!((short_method("DELETE"), short_method("OPTIONS"), short_method("GET")), ("DEL", "OPT", "GET"));
    }
}

#[cfg(test)]
mod pass13_tests {
    use super::*;

    fn map(rows: &[(&str, &str)]) -> HashMap<String, String> {
        rows.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn nested_variables_fill_the_same_way_every_time() {
        let vars = map(&[("url", "{{ base }}/v1"), ("base", "{{scheme}}://{{host}}"), ("scheme", "https"), ("host", "api.test"), ("loop", "{{loop}}")]);
        for _ in 0..20 {
            assert_eq!(resolve("{{url}}/items", &vars), "https://api.test/v1/items");
        }
        assert_eq!(resolve("{{loop}} {{nope}} {{open", &vars), "{{loop}} {{nope}} {{open");
        // A generated variable inside a value is generated.
        assert_eq!(resolve("{{id}}", &map(&[("id", "{{$guid}}")])).len(), 36);
    }

    #[test]
    fn path_variables_match_whole_names() {
        let v = |k: &'static str, x: &str| (k, x.to_string());
        assert_eq!(fill_path("http://h:8080/a/:id/b/:idx?q=:id", &[v("id", "7"), v("idx", "9"), v("8080", "no")]), "http://h:8080/a/7/b/9?q=:id");
        assert_eq!(fill_path("/x/:id.json", &[v("id", "7")]), "/x/7.json");
        assert_eq!(fill_path("/x/:id.json", &[v("id", "7"), v("id.json", "whole")]), "/x/whole");
        // A value is not read again.
        assert_eq!(fill_path("/:a/:b", &[v("a", ":b"), v("b", "2")]), "/:b/2");
        assert_eq!(fill_path("/:none", &[v("", "x")]), "/:none");
    }

    #[test]
    fn opening_a_tab_is_not_an_edit() {
        let saved = json!({ "name": "A", "url": "http://h/:id", "body": { "mode": "none" } });
        let filled = json!({ "name": "A", "url": "http://h/:id", "params": [], "assertions": [], "settings": {}, "auth": { "type": "inherit" },
            "pathVars": [{ "key": "id", "value": "", "enabled": true }], "body": { "mode": "none", "raw": "", "rawLang": "json", "graphql": { "query": "" } } });
        assert!(same_req(&saved, &filled) && same_req(&filled, &saved));
        let mut edited = filled.clone();
        edited["pathVars"][0]["value"] = json!("7");
        assert!(!same_req(&saved, &edited));
        let mut other = filled.clone();
        other["body"]["rawLang"] = json!("xml");
        assert!(!same_req(&saved, &other));
        let mut row = filled;
        row["params"] = json!([{ "key": "", "value": "", "enabled": true }]);
        assert!(!same_req(&saved, &row), "an added row is an edit");
    }

    #[test]
    fn bulk_edit_keeps_what_it_does_not_show() {
        let old = json!([
            { "key": "tok", "value": "a:b", "type": "secret", "description": "login", "enabled": true },
            { "key": "pic", "type": "file", "src": "C:/a.png", "value": "", "enabled": false },
            { "key": "n", "value": 5 },
            { "key": "lines", "value": "1\n2" }]);
        let old = old.as_array().unwrap();
        let text = bulk_text(old);
        assert_eq!(text, "tok:a:b\n//pic:@C:/a.png\nn:5\nlines:1 2");
        let same = bulk_rows(&text, old);
        assert_eq!(bulk_text(&same), text);
        assert_eq!((&same[0]["type"], &same[0]["description"]), (&json!("secret"), &json!("login")));
        assert_eq!((&same[1]["src"], &same[1]["enabled"]), (&json!("C:/a.png"), &json!(false)));
        assert_eq!((&same[2]["value"], &same[3]["value"]), (&json!(5), &json!("1\n2")));
        let got = bulk_rows("//tok: new\nadded", old);
        assert_eq!(got.len(), 2);
        assert_eq!((&got[0]["value"], &got[0]["type"], &got[0]["enabled"]), (&json!("new"), &json!("secret"), &json!(false)));
        assert_eq!(got[1], json!({ "key": "added", "value": "", "description": "", "enabled": true }));
        assert_eq!(bulk_rows("pic:x", old)[0]["type"], "text");
    }

    #[test]
    fn hidden_secrets_come_back_or_stop_the_send() {
        let saved = json!({ "id": "r", "url": "https://h/a?token=T0K&page=1", "headers": [{ "key": "Accept", "value": "*/*" }, { "key": "X-Api-Key", "value": "k1" }],
            "auth": { "type": "bearer", "bearer": { "token": "abc" } }, "body": { "mode": "none" } });
        let (hidden, _) = crate::apix::redact_entry(&saved, None);
        assert!(!hidden.to_string().contains("T0K") && !hidden.to_string().contains("abc"));
        assert_eq!(masked_part(&hidden, &hidden["auth"]).map(|m| m.1), Some("URL"));
        let mut back = hidden.clone();
        refill_masked(&mut back, &saved);
        // Hiding leaves empty fields behind; they do not count.
        assert!(same_req(&back, &saved), "{back}");
        assert!(masked_part(&back, &back["auth"]).is_none());
        // An address edited since then is not the saved one: it stays as it is, the rest comes back.
        let mut edited = hidden;
        edited["url"] = json!("https://h/other?token=••••");
        edited["headers"].as_array_mut().unwrap().remove(0);
        refill_masked(&mut edited, &saved);
        assert_eq!(edited["url"], "https://h/other?token=••••");
        assert_eq!(edited["headers"][0]["value"], "k1");
        assert_eq!(edited["auth"]["bearer"]["token"], "abc");
        // A row that is off, or the auth of a type not in use, does not stop anything.
        let off = json!({ "url": "https://h", "headers": [{ "key": "Cookie", "value": "••••", "enabled": false }], "auth": { "type": "none", "bearer": { "token": "••••" } } });
        assert!(masked_part(&off, &off["auth"]).is_none());
    }

    #[test]
    fn open_tabs_survive_a_restart() {
        let cols = json!([{ "type": "collection", "id": "c", "items": [
            { "type": "request", "id": "a", "name": "A", "url": "https://h/a", "auth": { "type": "bearer", "bearer": { "token": "s3cret" } } },
            { "type": "request", "id": "b", "name": "B", "url": "https://h/b" }] }]);
        let cols = cols.as_array().unwrap();
        let clean = Tab::new(Some("b".into()), find_node(cols, "b").unwrap().clone());
        let mut edited = Tab::new(Some("a".into()), find_node(cols, "a").unwrap().clone());
        edited.req["url"] = json!("https://h/a2");
        edited.dirty = true;
        let empty = Tab::new(None, blank_request("x"));
        let mut gone = Tab::new(Some("zz".into()), json!({ "id": "zz", "url": "https://h/z" }));
        gone.dirty = true;
        let kept = tabs_to_keep(&[clean, empty, edited, gone], 2, Some(cols), &[]);
        assert_eq!(kept["tabs"].as_array().unwrap().len(), 3, "an untouched empty tab is not kept");
        assert!(!kept.to_string().contains("s3cret"));
        assert_eq!(kept["tabs"][0], json!({ "id": "b" }));
        assert_eq!(kept["active"], 1);
        let (back, on) = tabs_from_kept(&kept, cols);
        assert_eq!((back.len(), on), (3, 1));
        assert_eq!((back[0].0.as_deref(), back[0].2), (Some("b"), false));
        assert_eq!((&back[1].1["url"], &back[1].1["auth"]["bearer"]["token"], back[1].2), (&json!("https://h/a2"), &json!("s3cret"), true));
        assert!(back[2].0.is_none() && back[2].2 && back[2].1.get("id").is_none());
        assert_eq!(tabs_from_kept(&Value::Null, cols).0.len(), 0);
    }

    #[test]
    fn a_save_on_its_way_keeps_the_drafts() {
        let old = json!({ "type": "request", "id": "a", "name": "A", "url": "https://h/a", "auth": { "type": "bearer", "bearer": { "token": "OLD" } } });
        let mut new = old.clone();
        new["url"] = json!("https://h/a2");
        // Saved a moment ago: the workspace holds the edit already, the tab looks clean.
        let mut cols = json!([{ "type": "collection", "id": "c", "items": [old] }]);
        let mut writes = vec![];
        assert!(put_node(&mut cols, 1, "a", &new, &mut writes));
        let keep = |req: &Value, cols: &Value, writes: &[NodeWrite]| tabs_to_keep(&[Tab::new(Some("a".into()), req.clone())], 0, cols.as_array().map(Vec::as_slice), &writes.iter().collect::<Vec<_>>());
        let kept = keep(&new, &cols, &writes);
        assert_eq!((&kept["tabs"][0]["dirty"], &kept["tabs"][0]["req"]["url"]), (&json!(true), &json!("https://h/a2")));
        assert_eq!(kept["tabs"][0]["req"]["auth"]["bearer"]["token"], crate::apix::MASK);
        assert_eq!(keep(&new, &cols, &[])["tabs"][0], json!({ "id": "a" }));
        // A secret changed by that save does not pass for the old one.
        new["auth"]["bearer"]["token"] = json!("NEW");
        assert!(put_node(&mut cols, 1, "a", &new, &mut writes));
        let kept = keep(&new, &cols, &writes);
        assert_eq!(kept["tabs"][0]["req"]["auth"]["bearer"]["token"], MASK_EDITED);
        assert!(!kept.to_string().contains("NEW"));
    }

    /// Collection A with folder f (r1, folder g with r2) and r3; collection B, empty.
    fn two_collections() -> Value {
        let rq = |id: &str| json!({ "type": "request", "id": id, "name": id });
        json!([
            { "type": "collection", "id": "A", "variables": [{ "key": "v", "value": "a" }], "items": [
                { "type": "folder", "id": "f", "items": [rq("r1"), { "type": "folder", "id": "g", "items": [rq("r2")] }] }, rq("r3")] },
            { "type": "collection", "id": "B" }])
    }

    #[test]
    fn requests_and_folders_move() {
        let start = two_collections();
        let mut c = start.clone();
        let at = |c: &Value, id: &str| match node_place(c, id) {
            Some(NodeState::Place { parent, index }) => (parent.unwrap_or_default(), index),
            _ => panic!("{id} is gone"),
        };
        assert!(move_node(&mut c, "r1", "B"));
        assert_eq!((at(&c, "r1"), at(&c, "g")), (("B".to_string(), 0), ("f".to_string(), 0)));
        // A folder takes everything inside with it.
        assert!(move_node(&mut c, "f", "B"));
        assert_eq!((at(&c, "f"), at(&c, "r2"), at(&c, "r3")), (("B".to_string(), 1), ("g".to_string(), 0), ("A".to_string(), 0)));
        // Never into itself or a child, a request, nothing, or where it is; a collection stays out.
        let before = c.clone();
        for (id, to) in [("f", "f"), ("f", "g"), ("g", "r3"), ("r3", "zz"), ("zz", "A"), ("r3", "A"), ("A", "B")] {
            assert!(!move_node(&mut c, id, to), "{id} {to}");
        }
        assert!(!place_node(&mut c, "r3", None, 0) && !place_node(&mut c, "A", Some("g"), 0));
        assert_eq!(c, before);
        let mut twice = json!([{ "type": "collection", "id": "A", "items": [{ "id": "x" }, { "id": "x", "n": 2 }] }, { "type": "collection", "id": "B", "items": [] }]);
        assert!(!move_node(&mut twice, "x", "B"));
    }

    #[test]
    fn settings_closed_while_they_are_saved_outlive_a_failure() {
        let mut cols = json!([{ "type": "collection", "id": "A", "name": "Shop", "auth": { "type": "none" }, "variables": [], "items": [] }]);
        let auth = json!({ "type": "bearer", "token": "t" });
        let mut e = NodeEdit::new(&cols[0]);
        e.auth = auth.clone();
        let w = TreeWrite { id: "A".into(), before: NodeState::Settings { auth: cols[0]["auth"].clone(), vars: json!([]) }, after: NodeState::Settings { auth, vars: json!([]) } };
        assert!(w.after.apply(&mut cols, "A"));
        let mut edits = vec![e];
        assert!(!edits[0].dirty(cols.as_array().unwrap()));
        close_node_edit(&mut edits, "A", std::iter::once(&w));
        // The save failed: the workspace goes back, and the edit counts as unsaved again.
        assert!(w.before.apply(&mut cols, "A"));
        assert!(edits.len() == 1 && edits[0].dirty(cols.as_array().unwrap()));
        close_node_edit(&mut edits, "A", std::iter::empty());
        assert!(edits.is_empty());
    }

    #[test]
    fn nodes_shift_among_their_neighbours() {
        let mut c = two_collections();
        let ids = |v: &Value| v.as_array().unwrap().iter().map(|x| x["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert!(shift_node(&mut c, "r3", -1));
        assert_eq!(ids(&c[0]["items"]), ["r3", "f"]);
        assert!(!shift_node(&mut c, "r3", -1) && !shift_node(&mut c, "f", 1) && !shift_node(&mut c, "r2", 1) && !shift_node(&mut c, "zz", 1) && !shift_node(&mut c, "f", 0));
        assert!(shift_node(&mut c, "A", 1));
        assert_eq!(ids(&c), ["B", "A"]);
        assert!(shift_node(&mut c, "r3", 1) && shift_node(&mut c, "A", -1));
        assert_eq!(c, two_collections());
    }

    #[test]
    fn a_failed_save_takes_tree_changes_back() {
        let start = two_collections();
        let mut c = start.clone();
        let mut writes: Vec<TreeWrite> = vec![];
        for (id, to) in [("r1", "B"), ("f", "B"), ("r3", "g")] {
            let before = node_place(&c, id).unwrap();
            assert!(move_node(&mut c, id, to));
            let after = node_place(&c, id).unwrap();
            writes.push(TreeWrite { id: id.into(), before, after });
        }
        let auth = json!({ "type": "bearer", "bearer": { "token": "T" } });
        let set = TreeWrite { id: "A".into(), before: NodeState::Settings { auth: Value::Null, vars: start[0]["variables"].clone() }, after: NodeState::Settings { auth: auth.clone(), vars: json!([]) } };
        assert!(set.after.apply(&mut c, "A"));
        writes.push(set);
        assert_eq!((&c[0]["auth"], &c[0]["variables"]), (&auth, &json!([])));
        let done = c.clone();
        for w in writes.iter().rev() {
            assert!(w.before.apply(&mut c, &w.id));
        }
        // The empty list B got stays: it means the same as none.
        assert_eq!(c[1]["items"], json!([]));
        c[1].as_object_mut().unwrap().remove("items");
        assert_eq!(c, start);
        // "Try again" does them all once more.
        for w in &writes {
            assert!(w.after.apply(&mut c, &w.id));
        }
        assert_eq!(c, done);
    }

    #[test]
    fn settings_of_a_collection_and_a_folder() {
        let c = two_collections();
        let cols = c.as_array().unwrap();
        // Shown as they work: nothing above a collection to inherit from.
        assert_eq!(node_settings(&cols[0]), (json!({ "type": "none" }), json!([{ "key": "v", "value": "a" }])));
        assert_eq!(node_settings(&json!({ "type": "collection", "auth": { "type": "inherit" } })).0["type"], "none");
        assert_eq!(node_settings(&cols[0]["items"][0]), (json!({ "type": "inherit" }), json!([])));
        let mut e = NodeEdit::new(&cols[0]);
        assert!(!e.dirty(cols), "opening is not an edit");
        e.vars[0]["value"] = json!("b");
        assert!(e.dirty(cols) && !e.dirty(&[]));
        // The variables typed there, before they are saved; the environment still wins.
        let st = json!({ "collections": c, "environments": [{ "id": "e", "values": [{ "key": "x", "value": "env" }] }], "activeEnv": "e", "globals": [{ "key": "v", "value": "g" }] });
        assert_eq!(variables_with(&st, &e.vars)["v"], "b");
        assert_eq!((variables(&st, Some("r2"))["v"].as_str(), variables(&st, None)["v"].as_str()), ("a", "g"));
    }

    #[test]
    fn the_move_list_leaves_the_folder_itself_out() {
        let c = two_collections();
        let list = |skip: Option<&str>| {
            let mut out = vec![];
            for x in c.as_array().unwrap() {
                folder_list(x, "", skip, &mut out);
            }
            out.into_iter().map(|x| x.0).collect::<Vec<_>>()
        };
        assert_eq!(list(None), ["A", "f", "g", "B"]);
        assert_eq!(list(Some("f")), ["A", "B"]);
    }

    #[test]
    fn a_long_run_keeps_the_details_that_matter() {
        let mut rows: Vec<RunRow> = vec![];
        for i in 0..RUN_DETAILS + 10 {
            rows.push(RunRow { name: i.to_string(), method: "GET".into(), url: "u".into(), status: "200".into(), ms: 1, tests: vec![], error: i == 3, detail: Some(RunDetail { spec: Value::Null, response: Ok(Value::Null) }), open: false });
            drop_old_details(&mut rows);
        }
        let kept: Vec<usize> = (0..rows.len()).filter(|&i| rows[i].detail.is_some()).collect();
        assert_eq!((kept.len(), kept[0], kept[1]), (RUN_DETAILS + 1, 3, 10));
        let long = cut_spec(json!({ "body": "é".repeat(40_000) }));
        assert!(long["body"].as_str().unwrap().len() <= 64 * 1024 + 3);
        assert_eq!(cut_spec(json!({ "url": "u", "body": "x" })), json!({ "url": "u", "body": "x" }));
    }

    #[test]
    fn curl_uploads_a_file() {
        let read = |c: &str| {
            let mut r = blank_request("x");
            apply_curl(&mut r, c).map(|_| r)
        };
        let r = read("curl -T report.csv https://x.test/up").unwrap();
        assert_eq!((&r["method"], &r["url"], &r["body"]["mode"], &r["body"]["file"], &r["headers"]), (&json!("PUT"), &json!("https://x.test/up"), &json!("binary"), &json!("report.csv"), &json!([])));
        // A URL that ends in "/" (or has no path) gets the file's name.
        assert_eq!(read("curl --upload-file 'C:\\t\\my file.csv' https://x.test/up/").unwrap()["url"], "https://x.test/up/my%20file.csv");
        assert_eq!(read("curl -X POST https://x.test -Ta/b.txt").map(|r| (r["method"].clone(), r["url"].clone())), Ok((json!("POST"), json!("https://x.test/b.txt"))));
        assert_eq!(upload_url("https://x.test/up/?a=/", "f"), "https://x.test/up/?a=/");
        for c in ["-T -", "-T .", "-T a -T b", "-T a -d x=1", "-T a -F b=1"] {
            assert!(read(&format!("curl {c} https://x.test/")).is_err(), "{c}");
        }
    }

    #[test]
    fn xml_secrets_come_back_by_name() {
        let m = crate::apix::MASK;
        let plain = "<a xmlns=\"http://x?y\"><Password>p1</Password><n>1</n><Password>p2</Password></a>";
        let cur = format!("<a xmlns=\"http://x?y\"><Password>{m}</Password><n>2</n><Password>{m}</Password></a>");
        let masked = cur.replace("<n>2", "<n>1");
        assert_eq!(refill_text(&cur, &masked, plain).as_deref(), Some("<a xmlns=\"http://x?y\"><Password>p1</Password><n>2</n><Password>p2</Password></a>"));
        // One taken out: which one is not known, so both stay hidden.
        assert_eq!(refill_text(&format!("<a><Password>{m}</Password></a>"), &masked, plain), None);
    }

    #[test]
    fn httpie_sends_text_fields_as_multipart() {
        let h = gen_code(&json!({ "method": "POST", "url": "http://h", "headers": [], "multipart": [{ "key": "a", "value": "1" }] }), "HTTPie");
        assert!(h.starts_with("http --multipart POST ") && h.contains("a=1"), "{h}");
    }

    #[test]
    fn saved_secrets_return_part_by_part() {
        let (m, e) = (crate::apix::MASK, MASK_EDITED);
        // One field of the query edited: the others get their secret back.
        assert_eq!(refill_text(&format!("https://h/a?token={m}&page=2"), &format!("https://h/a?token={m}&page=1"), "https://h/a?token=T0K&page=1").as_deref(), Some("https://h/a?token=T0K&page=2"));
        assert_eq!(refill_text(&format!("https://h/b?token={m}"), &format!("https://h/a?token={m}"), "https://h/a?token=T0K"), None);
        assert_eq!(refill_text(&format!("https://h/a?token={e}"), &format!("https://h/a?token={m}"), "https://h/a?token=T0K"), None);
        assert_eq!(refill_text(&format!("a={m}; b=2"), &format!("a={m}; b={m}"), "a=1;b=9").as_deref(), Some("a=1; b=2"));
        // JSON by path, also a body whose {{variable}} has no quotes.
        let got = refill_text(&format!("{{\"n\":2,\"password\":\"{m}\"}}"), &format!("{{\"n\":1,\"password\":\"{m}\"}}"), "{\"n\":1,\"password\":\"p\"}").unwrap();
        assert_eq!(serde_json::from_str::<Value>(&got).unwrap(), json!({ "n": 2, "password": "p" }));
        assert_eq!(refill_text(&format!("{{\"n\": {{{{x}}}}, \"password\": \"{m}\"}}"), "{", "{\"n\": {{y}}, \"password\":\"p\"}").as_deref(), Some("{\"n\": {{x}}, \"password\": \"p\"}"));
    }

    #[test]
    fn an_edited_secret_is_not_replaced_by_the_saved_one() {
        let saved = json!({ "type": "request", "id": "a", "url": "https://h/a?token=A&page=1", "auth": { "type": "bearer", "bearer": { "token": "A" } } });
        let cols = [saved.clone()];
        let keep = |change: &dyn Fn(&mut Value), cols: Option<&[Value]>| {
            let mut t = Tab::new(Some("a".into()), saved.clone());
            change(&mut t.req);
            t.dirty = true;
            let kept = tabs_to_keep(&[t], 0, cols, &[]);
            tabs_from_kept(&kept, &[saved.clone()]).0.remove(0).1
        };
        // Only the page changed: everything comes back, ready to save.
        let page = keep(&|r| r["url"] = json!("https://h/a?token=A&page=2"), Some(&cols));
        assert_eq!((&page["url"], &page["auth"]["bearer"]["token"]), (&json!("https://h/a?token=A&page=2"), &json!("A")));
        assert!(masked_anywhere(&page).is_none());
        // The token itself changed to B: neither A nor B, and Save stops.
        let tok = keep(&|r| r["auth"]["bearer"]["token"] = json!("B"), Some(&cols));
        assert_eq!((&tok["auth"]["bearer"]["token"], &tok["url"]), (&json!(MASK_EDITED), &saved["url"]));
        assert!(masked_anywhere(&tok).is_some_and(|x| x.1.starts_with("Authorization")));
        // Kept once more, the mark stays.
        let again = keep(&|r| r["auth"]["bearer"]["token"] = json!(MASK_EDITED), Some(&cols));
        assert_eq!(again["auth"]["bearer"]["token"], MASK_EDITED);
        // Without the workspace there is nothing to compare with.
        let blind = keep(&|r| r["auth"]["bearer"]["token"] = json!("B"), None);
        assert_eq!(blind["auth"]["bearer"]["token"], MASK_EDITED);
    }

    #[test]
    fn a_failed_save_leaves_the_workspace_as_it_was() {
        let a = |url: &str| json!({ "type": "request", "id": "a", "name": "A", "url": url });
        let start = json!([{ "type": "collection", "id": "c", "name": "C", "items": [a("1")] }]);
        let new = json!({ "type": "request", "id": "n", "name": "N", "url": "n" });
        // An edit and a new request, then the save fails.
        let (mut cols, mut flight) = (start.clone(), vec![]);
        assert!(put_node(&mut cols, 1, "a", &a("2"), &mut flight) && add_node(&mut cols, 2, "c", &new, &mut flight));
        assert_eq!(cols[0]["items"], json!([a("2"), new]));
        // One saved again behind it: a success of the first leaves the second's own way back.
        let mut queued = vec![];
        assert!(put_node(&mut cols, 1, "a", &a("3"), &mut queued));
        let mut second = cols.clone();
        undo_writes(&mut second, &queued);
        assert_eq!(second[0]["items"], json!([a("2"), new]));
        // Both failed: back to the start, the new one is gone.
        for w in queued {
            note_write(&mut flight, w);
        }
        assert_eq!(flight.len(), 2);
        let mut renamed = cols.clone();
        undo_writes(&mut cols, &flight);
        assert_eq!(cols, start);
        // Renamed in the tree meanwhile: that name stays; deleted: it stays deleted.
        find_node_mut(&mut renamed, "a").unwrap()["name"] = json!("Z");
        undo_writes(&mut renamed, &flight);
        assert_eq!(renamed[0]["items"], json!([{ "type": "request", "id": "a", "name": "Z", "url": "1" }]));
        let mut empty = json!([]);
        undo_writes(&mut empty, &flight);
        assert_eq!(empty, json!([]));
        assert!(!put_node(&mut empty, 1, "a", &a("2"), &mut flight) && !add_node(&mut empty, 2, "c", &new, &mut flight));
        assert_eq!(flight.len(), 2);
    }

    #[test]
    fn an_edited_secret_is_marked_once() {
        // However many restarts it goes through.
        let plain = json!({ "note": MASK_EDITED });
        let mut hidden = plain.clone();
        mark_edited(&mut hidden, &plain, None);
        assert_eq!(hidden, plain);
    }

    #[test]
    fn save_stops_on_any_masked_part() {
        let m = crate::apix::MASK;
        let place = |v: Value| masked_anywhere(&v).map(|x| x.1);
        assert_eq!(place(json!({ "url": "u", "headers": [{ "key": "Cookie", "value": m, "enabled": false }] })).as_deref(), Some("Header"));
        assert_eq!(place(json!({ "auth": { "type": "none", "oauth2": { "clientSecret": m } } })).as_deref(), Some("Authorization (OAuth 2.0)"));
        assert_eq!(place(json!({ "body": { "mode": "none", "formdata": [{ "key": "pw", "value": m }] } })).as_deref(), Some("Body (form-data)"));
        assert!(place(json!({ "message": format!("a {m}") })).is_some());
        // A GraphQL query is not sent with a masked argument either.
        let gql = json!({ "url": "u", "body": { "mode": "graphql", "graphql": { "query": format!("{{ a(password: \"{m}\") }}"), "variables": "" } } });
        assert_eq!(masked_part(&gql, &Value::Null).map(|x| x.1), Some("Body"));
        assert_eq!(place(gql).as_deref(), Some("Body (GraphQL)"));
        // Nor is such a WebSocket message sent, also with the mark of an edited secret.
        assert!(masked_message(&format!("{{\"token\":\"{m}\"}}")).is_some() && masked_message(MASK_EDITED).is_some());
        assert_eq!(masked_message("{\"token\":\"abc\"} •••"), None);
        assert_eq!(place(json!({ "url": "u", "name": m, "params": [{ "key": "a", "value": "b", "description": m }] })), None);
    }

    #[test]
    fn renaming_a_key_in_bulk_keeps_its_row() {
        let old = json!([{ "key": "", "value": "" }, { "key": "tok", "value": "1", "type": "secret", "description": "d" }, { "key": "pic", "type": "file", "src": "C:/a.png" }]);
        let old = old.as_array().unwrap();
        let got = bulk_rows("token:1\nphoto:@C:/a.png", old);
        assert_eq!((&got[0]["key"], &got[0]["type"], &got[0]["description"]), (&json!("token"), &json!("secret"), &json!("d")));
        assert_eq!((&got[1]["key"], &got[1]["type"], &got[1]["src"]), (&json!("photo"), &json!("file"), &json!("C:/a.png")));
        // Lines swapped: by name first.
        assert_eq!(bulk_rows("pic:@C:/a.png\ntok:1", old)[1]["type"], "secret");
    }

    #[test]
    fn snippets_cannot_run_what_an_import_holds() {
        let spec = json!({ "method": "GET; calc", "url": "-Kx://h", "headers": [["X", "@/etc/passwd"]], "body": "a\n'@\ncalc\n’;calc" });
        let ps = gen_code(&spec, "PowerShell");
        assert!(ps.contains("$body = 'a\n''@\ncalc\n’’;calc'\n"), "{ps}");
        assert!(ps.contains("-Uri 'http://-Kx://h' -Method 'GET; calc' "), "{ps}");
        assert!(gen_code(&spec, "cURL").starts_with("curl --location --request 'GET; calc' 'http://-Kx://h'"));
        let h = gen_code(&spec, "HTTPie");
        assert!(h.contains("http 'GET; calc' 'http://-Kx://h'") && h.contains("'X:\\@/etc/passwd'"), "{h}");
        let form = json!({ "method": "POST", "url": "http://h", "headers": [], "multipart": [{ "key": "a", "value": "@/etc/passwd" }, { "key": "b", "value": "1" }] });
        let c = gen_code(&form, "cURL");
        assert!(c.contains("--form-string 'a=@/etc/passwd'") && c.contains("--form 'b=1'"), "{c}");
    }

    #[test]
    fn tabs_that_do_not_fit_and_axis_labels() {
        assert_eq!(tabs_shown(&[50.0, 50.0, 50.0], 156.0), 3);
        assert_eq!(tabs_shown(&[50.0, 50.0, 50.0], 155.0), 2);
        assert_eq!(tabs_shown(&[50.0, 50.0, 50.0], 40.0), 1);
        assert_eq!(tabs_shown(&[], 40.0), 0);
        assert_eq!((axis_label(0.5, 1.0), axis_label(1.0, 1.0), axis_label(12.4, 24.8)), ("0.5".to_string(), "1".to_string(), "12".to_string()));
    }

    #[test]
    fn imported_numbers_are_sent_as_text() {
        let mut req = blank_request("x");
        req["url"] = json!("http://h/:id");
        req["pathVars"] = json!([{ "key": "id", "value": 7 }]);
        req["headers"] = json!([{ "key": "X-Page", "value": 2 }, { "key": "X-None", "value": null }]);
        let spec = build(&req, &HashMap::new(), &json!({ "type": "none" }));
        assert_eq!(spec["url"], "http://h/7");
        assert_eq!(spec["headers"], json!([["X-Page", "2"], ["X-None", ""]]));
    }

    #[test]
    fn drafts_come_back_without_the_workspace() {
        let kept = json!({ "active": 2, "tabs": [{ "id": "b" }, { "id": "a", "req": { "url": "https://h/a2" }, "dirty": true }, { "id": null, "req": { "url": "https://h/n" }, "dirty": false }, { "id": null }] });
        let (drafts, on, waiting) = drafts_from_kept(&kept);
        assert_eq!(drafts, vec![(Some("a".to_string()), json!({ "url": "https://h/a2" }), true), (None, json!({ "url": "https://h/n" }), false)]);
        assert_eq!(on, 1);
        assert_eq!(waiting, vec![json!({ "id": "b" })], "a saved request waits for the workspace");
        assert_eq!(drafts_from_kept(&Value::Null), (vec![], 0, vec![]));
    }

    #[test]
    fn browser_curl_commands_read_right() {
        // Chrome, bash: accents and "!" as \u escapes.
        let mut r = blank_request("x");
        apply_curl(&mut r, r#"curl 'https://h/a' --data-raw $'{\"t\":\"Vi\u1ec7t\u0021 \xe1\xbb\x87 \ud83d\ude00 it\'s\"}'"#).unwrap();
        assert_eq!(r["body"]["raw"], "{\"t\":\"Việt! ệ 😀 it's\"}");
        // Chrome, cmd: a caret before every special character.
        let mut c = blank_request("x");
        apply_curl(&mut c, "curl ^\"https://h/a?x=1^&y=2^\" ^\n  -H ^\"accept: */*^\" ^\n  --data-raw ^\"^{^\\^\"a^\\^\":1^}^\"").unwrap();
        assert_eq!(c["url"], "https://h/a?x=1&y=2");
        assert_eq!(c["headers"][0]["value"], "*/*");
        assert_eq!(c["body"]["raw"], "{\"a\":1}");
        // A caret inside a normal command stays.
        assert_eq!(shell_words("curl -d '[^\"]'"), vec!["curl", "-d", "[^\"]"]);
        // Encoded form values are shown decoded and go out encoded once.
        let mut f = blank_request("x");
        apply_curl(&mut f, "curl https://h/f -d 'q=a%20b+c&p=100%'").unwrap();
        assert_eq!((&f["body"]["urlencoded"][0]["value"], &f["body"]["urlencoded"][1]["value"]), (&json!("a b c"), &json!("100%")));
        assert_eq!(build(&f, &HashMap::new(), &Value::Null)["body"], "q=a%20b%20c&p=100%25");
        assert_eq!(form_decode("%ff"), "%ff");
    }

    #[test]
    fn parts_headers_and_raw_bodies() {
        assert_eq!(part_name("a\"b\r\n"), "a%22b%0D%0A");
        assert_eq!((file_mime("x.PNG"), file_mime("noext")), ("image/png", "application/octet-stream"));
        assert!(header_problem("X-Name", "Việt").is_none());
        assert_eq!((raw_lang(&json!({})), raw_lang(&json!({ "raw": " {}" })), raw_lang(&json!({ "raw": "hi" })), raw_lang(&json!({ "raw": "{}", "rawLang": "text" }))), ("json", "json", "text", "text"));
        assert!(relay_problem("relay-server executable not found next to DevSuite").0.contains("relay-server.exe"));
        assert_eq!(relay_problem("bad state"), ("bad state".to_string(), ""));
    }
}
