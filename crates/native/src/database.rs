//! Database, native: the Strata engine (MySQL, PostgreSQL, SQLite, MongoDB, Redis, Elasticsearch)
//! with saved connections, a database/object tree, table data (filter, sort, pages), structure
//! and DDL, and SQL query tabs with result grids. Same connection profiles as the Strata app.

use crate::kit;
use crate::backend::{self, Pending};
use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText};
use egui_extras::{Column, TableBuilder};
use serde_json::{json, Value};
use std::collections::HashMap;

const KINDS: [&str; 6] = ["mysql", "postgres", "sqlite", "mongodb", "redis", "elasticsearch"];

pub(crate) fn enc(s: &str) -> String {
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

/// The short engine name shown before a connection, like Strata's coloured badges.
fn kind_abbr(kind: &str) -> &'static str {
    match kind {
        "mysql" | "mariadb" => "My",
        "postgres" => "Pg",
        "sqlite" => "Lite",
        "mongodb" => "Mg",
        "redis" => "Rd",
        "elasticsearch" | "opensearch" => "Es",
        "mssql" | "sqlserver" => "Ms",
        _ => "Db",
    }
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
        /// Rows per page (one of `PAGE_SIZES`).
        page_size: u64,
        filter: String,
        sort: Vec<(String, bool)>,
        data: Option<Value>,
        data_req: Option<Pending>,
        structure: Option<Value>,
        structure_req: Option<Pending>,
        ddl: Option<String>,
        ddl_req: Option<Pending>,
    },
    /// Elasticvue-style cluster view of an Elasticsearch connection.
    Elastic(Box<crate::elastic::EsView>),
    Query {
        db: Option<String>,
        sql: String,
        results: Option<Value>,
        req: Option<Pending>,
        result_idx: usize,
        x: Box<QueryX>,
    },
    /// ER diagram of a database (drawn with the Mermaid renderer).
    Er(Box<ErView>),
    /// Schema comparison of two databases.
    Compare(Box<CompareView>),
}

/// Extras of a query tab: completion, EXPLAIN plan.
#[derive(Default)]
struct QueryX {
    /// The list of databases next to the Database box.
    dbs: DbPick,
    complete: crate::dbx::Complete,
    /// Tables with columns of the database the completion is for.
    schema: Option<(String, Vec<Value>)>,
    schema_req: Option<(String, Pending)>,
    words: Vec<(String, &'static str)>,
    plan: Option<Result<crate::dbx::PlanNode, String>>,
    plan_req: Option<Pending>,
    /// What the last run sent: (char offset in the editor, text), to place its error.
    ran: Option<(usize, String)>,
    /// The database `ran` went to, and whether it was one statement on its own: only then can it be
    /// read again with another row limit.
    ran_db: Option<String>,
    ran_alone: bool,
    /// Most rows a query brings back; 0: `ROW_LIMIT`.
    limit: u64,
    /// Find and replace over the editor.
    bar: Option<FindBar>,
    /// The text of `ran` may write: found out once when it is sent, a dump takes long to read.
    ran_write: bool,
    /// The table the result shown reads (for copied INSERTs), with the result it is of:
    /// (result index, generation).
    table: Option<((usize, u64), String)>,
    /// Char index in the editor where the last error points.
    err_at: Option<usize>,
    /// History popup: search text, and every connection instead of this one.
    hist_q: String,
    hist_all: bool,
    /// Sort and filter of the result grid, done here (not by a new query).
    sort: Vec<(String, bool)>,
    find: String,
    /// Results generation (bumped on each run) and the sorted / filtered set it was made from:
    /// ((result index, sort, filter, generation), set).
    gen: u64,
    view: Option<ResultView>,
    /// A script running statement by statement: (statements, `/execute` path, body without the query).
    batch: Option<(crate::dbx::Batch, String, Value)>,
    /// A script sent whole, to stay on one connection (see `session_stmt`): its statements.
    block: Option<Vec<String>>,
    /// The statement that stopped the last script: (its number, how many, its text).
    failed: Option<(usize, usize, String)>,
    /// Name box of the saved queries popup.
    save_name: String,
    /// The saved query whose delete button was clicked, waiting for the second click.
    saved_del: Option<String>,
    /// When the running statement was sent (egui time), for the elapsed time.
    started: Option<f64>,
    /// The text of the last run as the history has it, and when it was sent (egui time), to note
    /// its time and row count there.
    hist: Option<(String, f64)>,
    /// Colours of the editor's text.
    hl: crate::syntax::Cache,
}

type ResultView = ((usize, Vec<(String, bool)>, String, u64), Value);

/// Rows a query brings back unless another limit is chosen, and the limits offered (the last is
/// the most the engine gives).
const ROW_LIMIT: u64 = 5000;
const ROW_LIMITS: [u64; 4] = [1000, ROW_LIMIT, 50_000, 200_000];

impl QueryX {
    fn row_limit(&self) -> u64 {
        if self.limit == 0 { ROW_LIMIT } else { self.limit }
    }
}

/// Find and replace in the query editor (Ctrl+F / Ctrl+H while typing in it).
#[derive(Default)]
struct FindBar {
    q: String,
    to: String,
    case: bool,
    /// The replace box is shown too.
    replace: bool,
    /// Where the matches start (chars), the one shown, and what they were found for: (text, q, case).
    hits: Vec<usize>,
    cur: usize,
    of: Option<(String, String, bool)>,
    /// The match shown is the first one from here on.
    from: usize,
    /// Give the find box the keyboard; scroll to the match shown.
    focus: bool,
    go: bool,
}

/// What the find bar asks for.
#[derive(Clone, Copy, PartialEq)]
enum FindAct {
    Close,
    Replace,
    All,
}

impl FindBar {
    /// Finds again when the text or the search changed.
    fn refresh(&mut self, sql: &str) {
        if self.of.as_ref().is_some_and(|(t, q, c)| t == sql && *q == self.q && *c == self.case) {
            return;
        }
        // Typing in the editor must not scroll it to a match.
        self.go |= self.of.as_ref().is_none_or(|(_, q, c)| *q != self.q || *c != self.case);
        self.hits = crate::dbx::text_hits(sql, &self.q, self.case);
        self.cur = self.hits.iter().position(|h| *h >= self.from).unwrap_or(0);
        self.of = Some((sql.to_string(), self.q.clone(), self.case));
    }

    fn step(&mut self, back: bool) {
        let n = self.hits.len();
        if n > 0 {
            self.cur = (self.cur + if back { n - 1 } else { 1 }) % n;
            self.from = self.hits[self.cur];
            self.go = true;
        }
    }

    /// The text with the match shown, or every match, replaced; how many were. The next match is
    /// then the first after the new text.
    fn replaced(&mut self, sql: &str, all: bool) -> Option<(String, usize)> {
        let at = *self.hits.get(self.cur)?;
        let hits = if all { self.hits.clone() } else { vec![at] };
        if !all {
            self.from = at + self.to.chars().count();
            self.go = true;
        }
        Some((crate::dbx::replace_hits(sql, &hits, self.q.chars().count(), &self.to), hits.len()))
    }

    fn ui(&mut self, ui: &mut egui::Ui, p: &Palette, sql: &str, (find_id, to_id): (egui::Id, egui::Id)) -> Option<FindAct> {
        self.refresh(sql);
        let mut act = None;
        let (enter, esc, shift) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape), i.modifiers.shift));
        tool_row(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let r = ui.add(form_field(&mut self.q).desired_width(180.0).id(find_id).hint_text(crate::i18n::t("Tìm")));
            if std::mem::take(&mut self.focus) {
                r.request_focus();
            }
            if r.changed() {
                self.refresh(sql);
            }
            if r.lost_focus() && enter {
                self.step(shift);
                r.request_focus();
            }
            if r.lost_focus() && esc {
                act = Some(FindAct::Close);
            }
            if !self.q.is_empty() {
                let n = self.hits.len();
                let text = if n == 0 { crate::i18n::t("Không có kết quả").to_string() } else { format!("{} / {n}", self.cur + 1) };
                ui.label(RichText::new(text).size(12.0).color(if n == 0 { kit::warn_text(p) } else { p.fg2 }));
            }
            if kit::icon_btn(ui, p, "chevron-up", crate::i18n::t("Kết quả trước (Shift+Enter)")).clicked() {
                self.step(true);
            }
            if kit::icon_btn(ui, p, "chevron-down", crate::i18n::t("Kết quả tiếp (Enter)")).clicked() {
                self.step(false);
            }
            if ui.add(egui::Button::selectable(self.case, RichText::new("Aa").size(12.0)).min_size(egui::vec2(30.0, 30.0)).corner_radius(6)).on_hover_text(crate::i18n::t("Phân biệt hoa/thường")).clicked() {
                self.case = !self.case;
            }
            if self.replace {
                let r = ui.add(form_field(&mut self.to).desired_width(180.0).id(to_id).hint_text(crate::i18n::t("Thay thế")));
                let has = !self.hits.is_empty();
                if r.lost_focus() && enter {
                    act = has.then_some(FindAct::Replace);
                    r.request_focus();
                }
                if r.lost_focus() && esc {
                    act = Some(FindAct::Close);
                }
                for (a, label) in [(FindAct::Replace, "Thay"), (FindAct::All, "Thay tất cả")] {
                    let label = crate::i18n::t(label);
                    if gated(ui, has, label, |ui| kit::btn(ui, p, "", label)).clicked() && has {
                        act = Some(a);
                    }
                }
            } else if kit::icon_btn(ui, p, "swap", crate::i18n::t("Thay thế (Ctrl+H)")).clicked() {
                self.replace = true;
            }
            if kit::icon_btn(ui, p, "close", crate::i18n::t("Đóng (Esc)")).clicked() {
                act = Some(FindAct::Close);
            }
        });
        // The case button, or an Enter that came with a change.
        self.refresh(sql);
        act
    }
}

/// Puts another text in the editor as one undo step: egui notes a state only after a second without
/// changes, so the text before and the one after are both noted here, and Ctrl+Z takes back exactly
/// this. The cursor goes to char `at`.
fn edit_sql(ctx: &egui::Context, id: egui::Id, sql: &mut String, new: String, at: usize) {
    let one = |k: usize| egui::text::CCursorRange::one(egui::text::CCursor::new(k));
    let mut st = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    let before = (st.cursor.char_range().unwrap_or_else(|| one(at)), std::mem::replace(sql, new));
    let after = (one(at), sql.clone());
    let mut undo = st.undoer();
    undo.add_undo(&before);
    // Feeding the new state drops the redos, which add_undo alone keeps.
    undo.feed_state(ctx.input(|i| i.time), &after);
    undo.add_undo(&after);
    st.set_undoer(undo);
    st.cursor.set_char_range(Some(after.0));
    st.store(ctx, id);
}

/// The first `n` words of a statement in lower case, after its leading comments (the text of a MySQL
/// `/*!40101 … */` counts: the server runs it).
fn lead_words(sql: &str, n: usize) -> Vec<String> {
    let mut t = sql.trim_start();
    loop {
        t = if let Some(x) = t.strip_prefix("/*!") {
            x.trim_start_matches(|c: char| c.is_ascii_digit())
        } else if let Some(x) = t.strip_prefix("/*") {
            x.split_once("*/").map_or("", |p| p.1)
        } else if t.starts_with("--") || t.starts_with('#') {
            t.split_once(['\n', '\r']).map_or("", |p| p.1)
        } else {
            break;
        }
        .trim_start();
    }
    t.split(|c: char| !c.is_alphanumeric() && c != '_').filter(|w| !w.is_empty()).take(n).map(str::to_lowercase).collect()
}

/// The statement makes, ends or reads something that lives in one connection: a transaction, a
/// setting, a temporary table, a variable, the last id. The engine takes a connection from its pool
/// for every run, so such a statement and the ones around it must be sent together: sent one by one,
/// the DELETE of `BEGIN; DELETE …; ROLLBACK` could run on another connection and stay.
fn session_stmt(st: &str, engine: &str) -> bool {
    const FIRST: [&str; 24] = [
        "begin", "savepoint", "release", "commit", "rollback", "end", "abort", "set", "reset", "use", "pragma", "lock", "unlock", "attach", "detach", "prepare", "execute", "deallocate", "declare", "fetch", "close", "discard", "xa", "handler",
    ];
    const READS: [&str; 11] = ["last_insert_id(", "last_insert_rowid(", "currval(", "lastval(", "row_count(", "found_rows(", "changes(", "get_lock(", "advisory_lock(", "set_config(", "into temp"];
    let w = lead_words(st, 6);
    let is = |k: usize, x: &str| w.get(k).is_some_and(|w| w == x);
    let Some(first) = w.first().map(String::as_str) else { return false };
    if FIRST.contains(&first) || first == "start" && is(1, "transaction") {
        return true;
    }
    if first == "create" && w.iter().any(|x| x == "temp" || x == "temporary") {
        return true;
    }
    let low = st.to_lowercase();
    if READS.iter().any(|k| low.contains(k)) {
        return true;
    }
    // MySQL variables: `@total`, not the `@` of an address or of 'user'@'host'.
    let c: Vec<char> = low.chars().collect();
    let word = |c: char| c.is_alphanumeric() || c == '_';
    is_mysql(engine) && (0..c.len()).any(|i| c[i] == '@' && c.get(i + 1).is_some_and(|x| word(*x)) && (i == 0 || !(word(c[i - 1]) || matches!(c[i - 1], '\'' | '"' | '`' | '@' | '.' | '-'))))
}

/// What these statements leave behind in their connection, which goes back to the pool: (a
/// transaction that is still open, MySQL's autocommit switched off).
fn tx_left(stmts: &[String], engine: &str) -> (bool, bool) {
    static AUTO: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let auto = AUTO.get_or_init(|| regex::Regex::new(r"(?i)(?:^|\W)autocommit\s*:?=\s*(0|off|false)?").unwrap());
    let (mut open, mut off) = (false, false);
    // SQLite: a SAVEPOINT outside a transaction begins one, until that name is released.
    let mut outer: Option<String> = None;
    for st in stmts {
        let w = lead_words(st, 4);
        let is = |k: usize, x: &str| w.get(k).is_some_and(|w| w == x);
        let has = |x: &str| w.iter().any(|w| w == x);
        if is(0, "begin") && !is(1, "not") || is(0, "start") && is(1, "transaction") || is(0, "xa") && (is(1, "start") || is(1, "begin")) {
            (open, outer) = (true, None);
        } else if (is(0, "commit") || is(0, "end") || is(0, "abort") || is(0, "rollback")) && !has("to") && !has("prepared") {
            // `COMMIT AND CHAIN` begins the next one at once.
            (open, outer) = (has("chain") && !has("no"), None);
        } else if is(0, "xa") && (is(1, "prepare") || is(1, "commit") || is(1, "rollback")) || is(0, "prepare") && is(1, "transaction") {
            open = false;
        } else if engine == "sqlite" && is(0, "savepoint") && !open {
            (open, outer) = (true, w.get(1).cloned());
        } else if engine == "sqlite" && is(0, "release") && outer.is_some() && w.last() == outer.as_ref() {
            (open, outer) = (false, None);
        } else if let Some(m) = auto.captures(st).filter(|_| is_mysql(engine) && is(0, "set") && !is(1, "global")) {
            // Switching it on commits.
            off = m.get(1).is_some();
            open &= off;
        } else if off && crate::dbx::is_write(st, engine) {
            open = true;
        }
    }
    (open, off)
}

/// A transaction these statements begin is still open after the last one. Such a run is refused: its
/// connection goes back to the pool as it is, and what uses it next (saving a cell of a table)
/// commits the transaction.
fn leaves_open(stmts: &[String], engine: &str) -> bool {
    tx_left(stmts, engine).0
}

/// Sends a run. A script sent whole (`block`) that fails halfway may leave a transaction open, and
/// `SET autocommit = 0` would go on in later runs: the connections are then closed, by the job
/// itself, so it also happens when the tab is gone. A failure of the script comes back as `_err`
/// (see `run_result`).
fn send_run(ctx: &egui::Context, conn: &str, engine: &str, block: Option<&[String]>, path: &str, body: Value) -> Pending {
    let one = [body["query"].as_str().unwrap_or("").to_string()];
    let off = is_sql(engine) && tx_left(block.unwrap_or(&one), engine).1;
    if block.is_none() && !off {
        return backend::post(ctx, path, body);
    }
    let (path, close) = (path.to_string(), format!("strata:/connections/{}/close", enc(conn)));
    backend::spawn(ctx, async move {
        let r = backend::call_async("POST", &path, Some(body)).await;
        if r.is_err() || off {
            // Before the answer: nothing may run on that connection in between. The pool is taken
            // away at once, but closing waits for other queries on it: not for long here.
            let job = backend::spawn_task(async move {
                let _ = backend::call_async("POST", &close, Some(json!({}))).await;
            });
            let _ = tokio::time::timeout(std::time::Duration::from_secs(5), job).await;
        }
        Ok(r.unwrap_or_else(|e| json!({ "_err": e })))
    })
}

/// The answer of `send_run`, and whether an error is the script's own (not a missing answer, after
/// which nobody knows how far it got).
fn run_result(r: Result<Value, String>) -> (Result<Value, String>, bool) {
    match r {
        Ok(v) if v["_err"].is_string() => (Err(v["_err"].as_str().unwrap_or("").to_string()), true),
        r => (r, false),
    }
}

/// What became of a script sent whole that stopped at an error.
fn block_note(engine: &str, stmts: &[String]) -> &'static str {
    let tx = stmts.iter().any(|st| {
        let w = lead_words(st, 2);
        w.first().is_some_and(|f| matches!(f.as_str(), "begin" | "commit" | "end" | "abort" | "rollback" | "xa" | "savepoint") || f == "start" && w.get(1).is_some_and(|x| x == "transaction"))
    });
    if tx || tx_left(stmts, engine).1 {
        "Script dừng ở lỗi: giao dịch còn mở đã bị huỷ, nhưng phần đã COMMIT hoặc chạy ngoài giao dịch vẫn được ghi"
    } else if engine.starts_with("postgres") {
        // Sent as one text without BEGIN, it is one transaction there.
        "Script dừng ở lỗi: PostgreSQL đã huỷ mọi thay đổi của script"
    } else {
        "Script dừng ở lỗi: các câu trước câu lỗi đã chạy và được ghi, đừng chạy lại chúng"
    }
}

/// The script `q` (at char `base` of the editor) as one text for one `/execute`: its statements
/// ended by `;` and at the same offsets, so an error still points to its place. What is between them
/// (comments, DELIMITER lines, which only clients know) becomes spaces.
fn one_script(base: usize, q: &str, stmts: &[(usize, String)]) -> String {
    let mut out: Vec<char> = q.chars().map(|c| if c == '\n' { '\n' } else { ' ' }).collect();
    let at: Vec<(usize, usize)> = stmts.iter().map(|(off, st)| (off - base, off - base + st.chars().count())).collect();
    for (k, ((a, b), (_, st))) in at.iter().zip(stmts).enumerate() {
        for (x, c) in out[*a..*b].iter_mut().zip(st.chars()) {
            *x = c;
        }
        if let Some((next, _)) = at.get(k + 1) {
            // On a line of its own when there is room: the statement may end with a `--` comment.
            if next - b > 1 {
                out[*b] = '\n';
                out[b + 1] = ';';
            } else if next - b == 1 {
                out[*b] = ';';
            }
        }
    }
    out.into_iter().collect()
}

/// Tags the results of a script sent whole with their statements, as `Batch::take` does. Only when
/// there is one each: a procedure call can return several, and then which is whose is not known.
fn tag_block(resp: &mut Value, stmts: &[String]) {
    if let Some(sets) = resp.get_mut("results").and_then(Value::as_array_mut).filter(|s| s.len() == stmts.len()) {
        for (k, (set, st)) in sets.iter_mut().zip(stmts).enumerate() {
            set["_sql"] = json!(st);
            set["_n"] = json!(k + 1);
        }
    }
}

/// Starts a script run statement by statement (the old results go, the new ones come in one by one).
fn batch_start(ctx: &egui::Context, x: &mut QueryX, engine: &str, results: &mut Option<Value>) -> Option<Pending> {
    *results = None;
    x.failed = None;
    batch_next(ctx, x, engine)
}

/// Sends the current statement of the running script; `None` when it is done.
fn batch_next(ctx: &egui::Context, x: &mut QueryX, engine: &str) -> Option<Pending> {
    let (b, path, body) = x.batch.as_ref()?;
    let (off, st) = b.current()?.clone();
    let mut body = body.clone();
    body["query"] = json!(st);
    let pend = backend::post(ctx, path, body);
    // Its errors point into the editor from where it starts.
    x.ran_write = crate::dbx::is_write(&st, engine);
    x.ran = Some((off, st));
    Some(pend)
}

/// The rows of a result set as the grid shows them: those with a cell containing `find`, sorted.
fn view_rows(cols: &[String], set: &Value, sort: &[(String, bool)], find: &str) -> Vec<Value> {
    let mut rows = set["rows"].as_array().cloned().unwrap_or_default();
    let f = find.trim().to_lowercase();
    if !f.is_empty() {
        rows.retain(|r| r.as_array().is_some_and(|a| a.iter().any(|v| cell_text(v).to_lowercase().contains(&f))));
    }
    crate::dbx::sort_rows(cols, &mut rows, sort);
    rows
}

/// Writes a result to a file chosen in a save dialog, in a copy format.
#[allow(clippy::too_many_arguments)]
fn export_result(ctx: &egui::Context, fmt: crate::dbx::CopyAs, ext: &str, engine: &str, table: &str, cols: &[String], types: &[String], rows: &[Value]) {
    let stem = table.rsplit('.').next().filter(|s| !s.is_empty()).unwrap_or("result").to_string();
    // Test switch DEVSUITE_NATIVE_EXPORT_TO=<folder>: skip the dialog.
    let file = match std::env::var_os("DEVSUITE_NATIVE_EXPORT_TO") {
        Some(dir) => std::path::PathBuf::from(dir).join(format!("{stem}.{ext}")),
        None => match rfd::FileDialog::new().set_title(crate::i18n::t("Xuất kết quả")).set_file_name(format!("{stem}.{ext}")).add_filter(ext.to_uppercase(), &[ext]).save_file() {
            Some(f) => f,
            None => return,
        },
    };
    let text = if fmt == crate::dbx::CopyAs::Insert {
        let mut cells: Vec<Vec<Value>> = rows.iter().map(|r| r.as_array().cloned().unwrap_or_default()).collect();
        let lits = take_bins(engine, types, &mut cells);
        let cells: Vec<Value> = cells.into_iter().map(Value::Array).collect();
        put_bins(&crate::dbx::export_text(fmt, engine, table, cols, &cells), &lits)
    } else {
        crate::dbx::export_text(fmt, engine, table, cols, rows)
    };
    match std::fs::write(&file, text) {
        Ok(()) => kit::toast(ctx, kit::Kind::Ok, crate::i18n::tf(format!("Đã xuất {} dòng vào {}", rows.len(), file.display()))),
        Err(e) => kit::toast(ctx, kit::Kind::Error, format!("{}: {e}", crate::i18n::t("Không ghi được file"))),
    }
}

/// Error text: the themed red that keeps 4.5:1 on the page in every theme.
fn err_col(p: &Palette) -> Color32 {
    kit::bad_text(p)
}

/// A statement held until the user confirms it: a write on a production connection, or a risky
/// statement (UPDATE / DELETE without WHERE, DROP, TRUNCATE) anywhere.
struct Guard {
    what: String,
    kind: &'static str,
    path: String,
    body: Value,
    prod: bool,
    /// (reason, statement) for each risky statement.
    danger: Vec<(&'static str, String)>,
}

struct ErView {
    conn: String,
    db: String,
    req: Option<Pending>,
    all: Vec<Value>,
    filter: String,
    shown: usize,
    tables: usize,
    text: String,
    tex: Option<(egui::TextureHandle, egui::Vec2)>,
    /// The image was drawn for this (dark, zoom).
    drawn: Option<(bool, u32)>,
    zoom: f32,
    /// Fit the next drawing to the width of the view.
    fit: bool,
    error: Option<String>,
}

struct CompareView {
    /// The database lists next to the source and target boxes.
    src_dbs: DbPick,
    dst_dbs: DbPick,
    src: (String, String),
    dst: (String, String),
    src_req: Option<Pending>,
    dst_req: Option<Pending>,
    src_tables: Option<Vec<Value>>,
    dst_tables: Option<Vec<Value>>,
    diffs: Vec<crate::dbx::Diff>,
    sql: String,
    error: Option<String>,
    /// (source, target) of the last comparison: its results and SQL belong to that pair only.
    ran: Option<((String, String), (String, String))>,
}

struct Tab {
    conn: String,
    /// The connection's engine (mysql, postgres…), for quoting in the filter builder.
    engine: String,
    /// Navicat-style filter and sort builders of a table's Data view.
    nav: NavUi,
    title: String,
    kind: TabKind,
    error: Option<String>,
    /// Pending edits of a table's rows.
    edit: Edit,
    /// An export / save running, and the last message.
    job: Option<(&'static str, Pending)>,
    note: Option<(String, bool)>,
    /// A write waiting for confirmation (production connections).
    guard: Option<Guard>,
    /// Shown in its own window (see `Database::popups`): the window's number, part of its key.
    popped: Option<u64>,
}

/// One condition of the filter builder (Navicat's Filter Wizard): `[x] AND column operator value`.
#[derive(Clone, Default)]
pub(crate) struct Cond {
    on: bool,
    /// Joined to the previous condition with OR instead of AND.
    or: bool,
    col: String,
    op: usize,
    a: String,
    b: String,
}

/// Operators of the filter builder: (label, a Vietnamese source text for `i18n::t`, how many values it takes).
const OPS: &[(&str, u8)] = &[
    ("=", 1),
    ("<>", 1),
    ("<", 1),
    ("<=", 1),
    (">", 1),
    (">=", 1),
    ("chứa", 1),
    ("không chứa", 1),
    ("bắt đầu bằng", 1),
    ("kết thúc bằng", 1),
    ("là null", 0),
    ("không null", 0),
    ("rỗng", 0),
    ("không rỗng", 0),
    ("nằm giữa", 2),
    ("không nằm giữa", 2),
    ("trong danh sách", 1),
    ("không trong danh sách", 1),
];

#[derive(Default)]
struct NavUi {
    show_filter: bool,
    show_sort: bool,
    /// Edit the WHERE clause as SQL instead of the builder.
    raw: bool,
    /// The clause being typed there, until Apply; `None`: the one applied. Paging and exporting use
    /// the applied one (they took half-typed text).
    draft: Option<String>,
    /// The clause applied was typed as SQL: `conds` do not hold it.
    typed: bool,
    conds: Vec<Cond>,
    /// Sort rows being edited (applied with Apply).
    sorts: Vec<(String, bool)>,
    /// Colours of the DDL shown.
    ddl_hl: crate::syntax::Cache,
}

fn is_sql(engine: &str) -> bool {
    matches!(engine, "mysql" | "mariadb" | "postgres" | "sqlite" | "mssql" | "sqlserver" | "")
}

fn quote_ident(engine: &str, name: &str) -> String {
    match engine {
        "mysql" | "mariadb" => format!("`{}`", name.replace('`', "``")),
        "mssql" | "sqlserver" => format!("[{}]", name.replace(']', "]]")),
        _ => format!("\"{}\"", name.replace('"', "\"\"")),
    }
}

/// Column names quoted for `engine`, comma-separated (empty names left out).
fn ident_list(engine: &str, names: &[&str]) -> String {
    names.iter().filter(|n| !n.is_empty()).map(|n| quote_ident(engine, n)).collect::<Vec<_>>().join(", ")
}

/// A plain decimal number as SQL reads it: digits with an optional sign, point and exponent, and
/// finite. Not `nan` / `inf` / `infinity`, which Rust parses but SQL would read as a column name.
fn is_plain_number(t: &str) -> bool {
    !t.is_empty() && t.chars().all(|c| c.is_ascii_digit() || matches!(c, '+' | '-' | '.' | 'e' | 'E')) && t.chars().any(|c| c.is_ascii_digit()) && t.parse::<f64>().is_ok_and(f64::is_finite)
}

/// A literal: numbers as they are, everything else quoted. A leading zero ("007", a code) stays
/// text, as does anything that is not a plain number.
fn quote_val(v: &str) -> String {
    let t = v.trim();
    let unsigned = t.trim_start_matches(['+', '-']);
    if is_plain_number(t) && (!unsigned.starts_with('0') || unsigned == "0" || unsigned.starts_with("0.")) {
        t.to_string()
    } else {
        format!("'{}'", v.replace('\'', "''"))
    }
}

fn is_mysql(engine: &str) -> bool {
    matches!(engine, "mysql" | "mariadb")
}

/// `quote_val` for `engine`: MySQL reads a backslash in a string as an escape, so it is doubled
/// there (C:\temp would otherwise become C:<tab>emp).
fn quote_lit(engine: &str, v: &str) -> String {
    let q = quote_val(v);
    if is_mysql(engine) { q.replace('\\', "\\\\") } else { q }
}

/// A LIKE pattern matching `v` literally between `pre` and `post` wildcards. `%`, `_` (and `[` on
/// SQL Server) in the value are escaped with `!`, which no engine treats specially in a string;
/// a backslash also gets the ESCAPE clause, as MySQL and PostgreSQL would read it as their
/// default LIKE escape.
fn like(engine: &str, v: &str, pre: &str, post: &str) -> String {
    let mssql = matches!(engine, "mssql" | "sqlserver");
    let special = |c: char| matches!(c, '%' | '_' | '!') || mssql && c == '[';
    let esc = v.chars().any(|c| special(c) || c == '\\');
    let mut body = String::from(pre);
    for c in v.chars() {
        if esc && special(c) {
            body.push('!');
        }
        body.push(c);
    }
    body.push_str(post);
    let mut lit = body.replace('\'', "''");
    if is_mysql(engine) {
        lit = lit.replace('\\', "\\\\");
    }
    if esc { format!("'{lit}' ESCAPE '!'") } else { format!("'{lit}'") }
}

/// The WHERE clause `old` narrowed by `new`.
fn and_filter(old: &str, new: &str) -> String {
    // A comment at its end would swallow the bracket.
    let nl = if old.contains("--") || old.contains('#') { "\n" } else { "" };
    format!("({}{nl}) AND {new}", old.trim())
}

/// The WHERE clause for the enabled conditions.
fn build_where(engine: &str, conds: &[Cond]) -> String {
    let mut out = String::new();
    let q = |v: &str| quote_lit(engine, v);
    for c in conds.iter().filter(|c| c.on && !c.col.is_empty()) {
        let col = quote_ident(engine, &c.col);
        let list = || c.a.split(',').map(|x| q(x.trim())).collect::<Vec<_>>().join(", ");
        let e = match c.op {
            0 => format!("{col} = {}", q(&c.a)),
            1 => format!("{col} <> {}", q(&c.a)),
            2 => format!("{col} < {}", q(&c.a)),
            3 => format!("{col} <= {}", q(&c.a)),
            4 => format!("{col} > {}", q(&c.a)),
            5 => format!("{col} >= {}", q(&c.a)),
            6 => format!("{col} LIKE {}", like(engine, &c.a, "%", "%")),
            7 => format!("{col} NOT LIKE {}", like(engine, &c.a, "%", "%")),
            8 => format!("{col} LIKE {}", like(engine, &c.a, "", "%")),
            9 => format!("{col} LIKE {}", like(engine, &c.a, "%", "")),
            10 => format!("{col} IS NULL"),
            11 => format!("{col} IS NOT NULL"),
            12 => format!("{col} = ''"),
            13 => format!("{col} <> ''"),
            14 => format!("{col} BETWEEN {} AND {}", q(&c.a), q(&c.b)),
            15 => format!("{col} NOT BETWEEN {} AND {}", q(&c.a), q(&c.b)),
            16 => format!("{col} IN ({})", list()),
            _ => format!("{col} NOT IN ({})", list()),
        };
        if !out.is_empty() {
            out.push_str(if c.or { " OR " } else { " AND " });
        }
        out.push_str(&e);
    }
    out
}

/// What the grid asks for: sort by a column (shift = add to the sort), or a quick filter.
#[derive(Default)]
pub(crate) struct GridOut {
    sort: Option<(String, bool, bool)>,
    /// The sort was picked in the header's menu: set as it is (a header click cycles instead).
    sort_as_is: bool,
    filter: Option<Cond>,
    /// Set by the caller: the foreign keys whose rows can be opened from their cells.
    fks: Vec<FkLink>,
    /// Open the row that a foreign key points to: (row, index in `fks`).
    goto: Option<(usize, usize)>,
}

/// Unsaved changes in a table's Data view.
#[derive(Default)]
pub(crate) struct Edit {
    /// (row, column) -> new value, for rows loaded from the table.
    cells: HashMap<(usize, usize), Value>,
    deletes: std::collections::BTreeSet<usize>,
    /// New rows; `None` = leave the column to its default.
    inserts: Vec<Vec<Option<Value>>>,
    /// The cell being typed in: (row, column, text, focus requested).
    editing: Option<(usize, usize, String, bool)>,
    preview: Option<Vec<String>>,
    /// A row was just added: the grid scrolls to it and selects it (it is below the last row).
    added: bool,
    /// A save wrote only some of the changes, and which is not known: the rows shown may no longer
    /// be what the table holds, so an edit is kept even when it equals the value shown.
    partial: bool,
}

/// A foreign key of the table shown, to open the row it points to.
#[derive(Clone, PartialEq, Debug)]
struct FkLink {
    cols: Vec<String>,
    schema: Option<String>,
    table: String,
    refs: Vec<String>,
}

/// A table to open on the row a foreign key points to.
struct RefOpen {
    db: String,
    schema: Option<String>,
    table: String,
    /// The key there: (column, value).
    key: Vec<(String, Value)>,
}

/// The foreign keys of a `/describe` answer that name the columns they point to (SQLite leaves
/// them out of `REFERENCES t`: which column that is cannot be told from here).
fn fk_links(structure: &Value) -> Vec<FkLink> {
    let names = |v: &Value| -> Vec<String> { v.as_array().into_iter().flatten().filter_map(|c| c.as_str().filter(|c| !c.is_empty()).map(str::to_string)).collect() };
    structure["foreign_keys"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|f| FkLink { cols: names(&f["columns"]), schema: f["ref_schema"].as_str().filter(|s| !s.is_empty()).map(str::to_string), table: f["ref_table"].as_str().unwrap_or("").to_string(), refs: names(&f["ref_columns"]) })
        .filter(|f| !f.table.is_empty() && !f.cols.is_empty() && f.cols.len() == f.refs.len())
        .collect()
}

/// The bytes of a cell as the engine shows binary data it cannot read as text: "0x" and lower-case
/// hex. (hex digits, whether they are all of them: past 2048 bytes it writes "0x…… (5000 bytes)").
fn hex_cell(s: &str) -> Option<(&str, bool)> {
    let h = s.strip_prefix("0x")?;
    let end = h.find(|c: char| !matches!(c, '0'..='9' | 'a'..='f')).unwrap_or(h.len());
    let (hex, rest) = h.split_at(end);
    let cut = rest.starts_with("… (") && rest.ends_with(" bytes)");
    (hex.len() % 2 == 0 && (rest.is_empty() || cut)).then_some((hex, !cut))
}

/// The value stands for bytes, not for the text shown: written back as it is, the column would hold
/// the letters "0x…" (and only the first 2048 bytes of them). Text columns may hold such a text for
/// real (a hash, an address), except the cut form, which only the engine writes.
fn is_bin(ty: &str, v: &Value) -> bool {
    let Some((_, whole)) = v.as_str().and_then(hex_cell) else { return false };
    let t = ty.to_lowercase();
    // No type name, or a store without column types (MongoDB, Elasticsearch): taken as text.
    let text = t.is_empty() || ["char", "text", "clob", "string", "enum", "json", "bson", "keyword", "name", "uuid", "xml"].iter().any(|k| t.contains(k)) || t == "set";
    !whole || !text
}

/// Bytes shown by `is_bin` as an SQL literal of `engine`; NULL with a comment when only the first
/// ones are here.
fn bin_literal(engine: &str, s: &str) -> String {
    match hex_cell(s) {
        Some((h, true)) => match engine {
            "mssql" | "sqlserver" => format!("0x{h}"),
            e if e.starts_with("postgres") => format!("'\\x{h}'::bytea"),
            _ => format!("X'{h}'"),
        },
        _ => format!("NULL /* {} */", s.rsplit_once('…').map_or("binary", |p| p.1.trim())),
    }
}

/// Before rows are written as SQL by `dbx::copy_as`, which quotes texts: their binary cells become
/// marks, and `put_bins` puts the literals returned here in the place of the marks.
fn take_bins(engine: &str, types: &[String], rows: &mut [Vec<Value>]) -> Vec<String> {
    let mut lits: Vec<String> = vec![];
    // The same bytes get the same mark, so an IN list still holds each value once.
    let mut seen: HashMap<String, usize> = HashMap::new();
    for r in rows {
        for (v, ty) in r.iter_mut().zip(types) {
            if !is_bin(ty, v) {
                continue;
            }
            let s = cell_text(v);
            let k = *seen.entry(s).or_insert_with_key(|s| {
                lits.push(bin_literal(engine, s));
                lits.len() - 1
            });
            *v = Value::String(format!("\u{1}{k}\u{1}"));
        }
    }
    lits
}

/// See `take_bins`.
fn put_bins(text: &str, lits: &[String]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find("'\u{1}") {
        let tail = &rest[i + 2..];
        match tail.split_once("\u{1}'").and_then(|(k, t)| Some((lits.get(k.parse::<usize>().ok()?)?, t))) {
            Some((lit, t)) => {
                out.push_str(&rest[..i]);
                out.push_str(lit);
                rest = t;
            }
            None => {
                out.push_str(&rest[..i + 2]);
                rest = tail;
            }
        }
    }
    out + rest
}

/// A loaded row as the values of a new one, and how many binary cells were left to their default
/// (only a text for them is here, see `is_bin`).
fn dup_row(vals: Vec<Value>, types: &[String]) -> (Vec<Option<Value>>, usize) {
    let mut left = 0;
    let mut out: Vec<Option<Value>> = vals
        .into_iter()
        .zip(types)
        .map(|(v, ty)| {
            let bin = is_bin(ty, &v);
            left += usize::from(bin);
            (!bin).then_some(v)
        })
        .collect();
    out.resize(types.len(), None);
    (out, left)
}

/// Puts a value in a cell of the pending edits: a new row's cell, or a loaded one (no edit is
/// kept when it is the loaded value again).
fn put_cell(e: &mut Edit, rows: &[Value], r: usize, c: usize, v: Value) {
    match r.checked_sub(rows.len()) {
        Some(k) => {
            if let Some(x) = e.inserts.get_mut(k).and_then(|row| row.get_mut(c)) {
                *x = Some(v);
            }
        }
        None => {
            if rows[r][c] == v && !e.partial {
                e.cells.remove(&(r, c));
            } else {
                e.cells.insert((r, c), v);
            }
        }
    }
}

/// What the text typed in a cell showing `shown` makes of it. `None` when it was not changed:
/// opening a NULL cell and leaving it must not turn it into '' (nor "12.50" into 12.5).
fn typed_value(text: &str, ty: &str, shown: &Value, loaded: &Value) -> Option<Value> {
    (text != cell_text(shown)).then(|| parse_val(text, ty, Some(loaded)))
}

/// Ends the typing in a cell, keeping what was typed as a pending edit. Returns whether it was
/// dropped instead: binary data typed as text (see `is_bin`), which the user must be told.
#[must_use]
fn commit_typing(e: &mut Edit, rs: &Value) -> bool {
    let Some((r, c, text, _)) = e.editing.take() else { return false };
    let no_rows = vec![];
    let rows = rs["rows"].as_array().unwrap_or(&no_rows);
    let ty = rs["columns"][c]["type_name"].as_str().unwrap_or("");
    let shown = shown_value(rows, Some(e), r, c);
    let loaded = rows.get(r).map_or(Value::Null, |x| x[c].clone());
    match typed_value(&text, ty, &shown, &loaded) {
        Some(v) if is_bin(ty, &v) => return true,
        Some(v) => put_cell(e, rows, r, c, v),
        None => {}
    }
    false
}

/// Says that a typed value was not taken because it is binary data.
fn bin_toast(ctx: &egui::Context) {
    kit::toast(ctx, kit::Kind::Info, crate::i18n::t("Không ghi được dữ liệu nhị phân từ bảng: dùng câu lệnh SQL"));
}

/// Pastes cells copied from a spreadsheet or a grid at the selection (`bounds`: first row, last
/// row, first column, last column). One value fills the whole selection; more go down and right
/// from its first cell, adding new rows past the last one. An empty cell is NULL in a loaded row
/// and the default in a new one. Nothing is written until Save. Returns (cells filled, rows
/// added, cells that cannot be edited).
fn paste_cells(e: &mut Edit, rows: &[Value], types: &[String], bounds: (usize, usize, usize, usize), keyed: bool, text: &str) -> (usize, usize, usize) {
    paste_rows(e, rows, types, bounds, keyed, &crate::dbx::paste_grid(text))
}

/// The text of the one cell copied last in a grid, when that is what is pasted: with a line break or
/// a tab in it, it would be read as several cells. The clipboard may have changed its line ends.
fn same_cell(copied: Option<String>, pasted: &str) -> Option<String> {
    copied.filter(|c| c.replace("\r\n", "\n") == pasted.replace("\r\n", "\n"))
}

/// `paste_cells` for cells already read. Binary cells are left alone, and "0x…" copied from one is
/// not written as a text (see `is_bin`).
fn paste_rows(e: &mut Edit, rows: &[Value], types: &[String], (r0, r1, c0, c1): (usize, usize, usize, usize), keyed: bool, grid: &[Vec<String>]) -> (usize, usize, usize) {
    let one = matches!(grid, [r] if r.len() == 1);
    let (mut done, mut added, mut skipped) = (0, 0, 0);
    for dr in 0..if one { r1 - r0 + 1 } else { grid.len() } {
        let r = r0 + dr;
        if r >= rows.len() + e.inserts.len() {
            e.inserts.push(vec![None; types.len()]);
            added += 1;
        }
        let can = r >= rows.len() || keyed && !e.deletes.contains(&r);
        let width = if one { c1 - c0 + 1 } else { grid[dr].len() };
        for (dc, c) in (c0..types.len()).take(width).enumerate() {
            let t = if one { &grid[0][0] } else { &grid[dr][dc] };
            if !can {
                skipped += 1;
                continue;
            }
            if t.is_empty() && r >= rows.len() {
                continue;
            }
            let loaded = rows.get(r).map_or(Value::Null, |x| x[c].clone());
            let v = if t.is_empty() {
                Value::Null
            } else if *t == cell_text(&loaded) {
                loaded
            } else {
                parse_val(t, &types[c], Some(&loaded))
            };
            if is_bin(&types[c], &v) || is_bin(&types[c], &rows.get(r).map_or(Value::Null, |x| x[c].clone())) {
                skipped += 1;
                continue;
            }
            put_cell(e, rows, r, c, v);
            done += 1;
        }
    }
    (done, added, skipped)
}

/// How much of a cell the grid lays out: a cell holding megabytes made every frame slow.
const CELL_SHOWN: usize = 300;

/// A cell's text on one line, cut to `CELL_SHOWN` characters.
fn cell_preview(s: &str) -> String {
    let mut out = String::new();
    for (k, c) in s.chars().enumerate() {
        if k >= CELL_SHOWN {
            out.push('…');
            break;
        }
        match c {
            '\n' => out.push_str(" ⏎ "),
            '\r' => {}
            '\t' => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

/// The colouring of an engine's query text.
fn query_lang(engine: &str) -> crate::syntax::Lang {
    if is_sql(engine) {
        crate::syntax::Lang::Sql
    } else if engine.starts_with("mongo") {
        crate::syntax::Lang::JavaScript
    } else {
        crate::syntax::Lang::Plain
    }
}

/// A coloured, wrapped layout of a query for a TextEdit's layouter.
fn query_layout(ui: &egui::Ui, p: &Palette, hl: &mut crate::syntax::Cache, text: &str, lang: crate::syntax::Lang, wrap: f32) -> std::sync::Arc<egui::Galley> {
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let mut job = hl.get(text, lang, p.dark, p.fg, &font);
    job.wrap.max_width = wrap;
    ui.fonts_mut(|f| f.layout_job(job))
}

impl Edit {
    fn count(&self) -> usize {
        let rows: std::collections::BTreeSet<usize> = self.cells.keys().map(|k| k.0).filter(|r| !self.deletes.contains(r)).collect();
        rows.len() + self.deletes.len() + self.inserts.len()
    }
    fn clear(&mut self) {
        *self = Edit::default();
    }
    /// What closing the tab would lose: the changes, or at least the cell still being typed in
    /// (not a change yet: Ctrl+W while typing would drop it without a word).
    fn unsaved(&self) -> usize {
        self.count().max(usize::from(self.editing.is_some()))
    }
}

/// Primary key columns: from the data page, else from the table structure.
fn pk_of(data: Option<&Value>, structure: Option<&Value>) -> Vec<String> {
    let from = |v: Option<&Value>| -> Vec<String> { v.and_then(|d| d["primary_key"].as_array()).map(|a| a.iter().filter_map(|k| k.as_str().map(str::to_string)).collect()).unwrap_or_default() };
    let pk = from(data);
    if !pk.is_empty() {
        return pk;
    }
    structure
        .and_then(|s| s["columns"].as_array())
        .map(|a| a.iter().filter(|c| c["primary_key"].as_bool().unwrap_or(false)).filter_map(|c| c["name"].as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

/// A key column of the page holds bytes (see `is_bin`): `WHERE id = '0x…'` matches no row.
fn bin_pk(pk: &[String], rs: &Value) -> bool {
    let cols = rs["columns"].as_array().map(Vec::as_slice).unwrap_or_default();
    let keys: Vec<(usize, &str)> = cols.iter().enumerate().filter(|(_, c)| pk.iter().any(|k| c["name"] == k.as_str())).map(|(i, c)| (i, c["type_name"].as_str().unwrap_or(""))).collect();
    rs["rows"].as_array().into_iter().flatten().any(|r| keys.iter().any(|(i, ty)| is_bin(ty, &r[*i])))
}

/// The key only when the page shows every column of it. With a part missing, an UPDATE or DELETE
/// would match on the rest alone and change other rows too: then rows are not editable.
fn usable_pk(pk: Vec<String>, data: Option<&Value>) -> Vec<String> {
    let cols = data.and_then(|d| d["result"]["columns"].as_array());
    let shown = |k: &String| cols.is_some_and(|a| a.iter().any(|c| c["name"] == k.as_str()));
    if pk.iter().all(shown) { pk } else { vec![] }
}

fn cell_text(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Significant digits of a plain number: leading zeros and, after a point, trailing zeros do not
/// count; the exponent is left out.
fn sig_digits(t: &str) -> usize {
    let m = t.split(['e', 'E']).next().unwrap_or("");
    let mut d: String = m.chars().filter(|c| c.is_ascii_digit() || *c == '.').collect();
    if d.contains('.') {
        d = d.trim_end_matches('0').to_string();
    }
    d.chars().filter(char::is_ascii_digit).skip_while(|c| *c == '0').count()
}

/// Typed text back to a JSON value, guided by the column type and the old value.
fn parse_val(text: &str, ty: &str, old: Option<&Value>) -> Value {
    let t = ty.to_lowercase();
    let numeric = ["int", "serial", "numeric", "decimal", "float", "double", "real", "number", "money"].iter().any(|k| t.contains(k)) || matches!(old, Some(Value::Number(_)));
    if numeric {
        let tt = text.trim();
        // A number cleared: no engine reads '' as one.
        if tt.is_empty() {
            return Value::Null;
        }
        if let Ok(i) = tt.parse::<i64>() {
            return json!(i);
        }
        // BIGINT UNSIGNED above i64.
        if let Ok(u) = tt.parse::<u64>() {
            return json!(u);
        }
        // More digits than a float keeps (a wide DECIMAL): sent as typed rather than rounded.
        if is_plain_number(tt) && sig_digits(tt) > 15 {
            return Value::String(tt.to_string());
        }
        if let Some(n) = tt.parse::<f64>().ok().and_then(serde_json::Number::from_f64) {
            return Value::Number(n);
        }
    }
    if t.contains("bool") || matches!(old, Some(Value::Bool(_))) {
        match text.trim().to_lowercase().as_str() {
            "true" | "1" | "t" | "yes" => return json!(true),
            "false" | "0" | "f" | "no" => return json!(false),
            _ => {}
        }
    }
    Value::String(text.to_string())
}

/// The change list the engine applies (`/changes`): updates and deletes keyed by the primary key.
fn build_changes(rs: &Value, pk: &[String], e: &Edit) -> Vec<Value> {
    let cols: Vec<String> = rs["columns"].as_array().map(|a| a.iter().map(|c| c["name"].as_str().unwrap_or("").to_string()).collect()).unwrap_or_default();
    let rows = rs["rows"].as_array().cloned().unwrap_or_default();
    let key = |r: usize| -> serde_json::Map<String, Value> { pk.iter().filter_map(|k| cols.iter().position(|c| c == k).map(|i| (k.clone(), rows[r][i].clone()))).collect() };
    let mut out = vec![];
    let mut by_row: std::collections::BTreeMap<usize, serde_json::Map<String, Value>> = Default::default();
    for ((r, c), v) in &e.cells {
        // An edit of a column the page no longer has is left out rather than panicking.
        if let Some(name) = cols.get(*c).filter(|_| !e.deletes.contains(r) && *r < rows.len()) {
            by_row.entry(*r).or_default().insert(name.clone(), v.clone());
        }
    }
    for (r, values) in by_row {
        out.push(json!({ "op": "update", "key": key(r), "values": values }));
    }
    for r in &e.deletes {
        if *r < rows.len() {
            out.push(json!({ "op": "delete", "key": key(*r) }));
        }
    }
    for row in &e.inserts {
        let values: serde_json::Map<String, Value> = row.iter().enumerate().filter_map(|(i, v)| Some((cols.get(i)?.clone(), v.clone()?))).collect();
        out.push(json!({ "op": "insert", "values": values }));
    }
    out
}

/// Under this width the tree and a table do not fit side by side.
const NARROW: f32 = 560.0;

/// Rows per page of a table's Data view.
const PAGE_SIZES: [u64; 4] = [100, 200, 500, 1000];

const EXPORTS: [(&str, &str, &str); 6] = [("CSV", "csv", "csv"), ("JSON", "json", "json"), ("SQL INSERT", "sql", "sql"), ("Excel", "xlsx", "xlsx"), ("Markdown", "md", "md"), ("TSV", "tsv", "tsv")];

/// Asks where to save, then fetches the export and writes it there.
fn start_export(ctx: &egui::Context, name: &str, ext: &str, method: &'static str, path: String, body: Option<Value>) -> Option<Pending> {
    // Test switch DEVSUITE_NATIVE_EXPORT_TO=<folder>: skip the dialog.
    let file = match std::env::var_os("DEVSUITE_NATIVE_EXPORT_TO") {
        Some(dir) => std::path::PathBuf::from(dir).join(format!("{name}.{ext}")),
        None => rfd::FileDialog::new().set_title(crate::i18n::t("Xuất dữ liệu")).set_file_name(format!("{name}.{ext}")).add_filter(ext.to_uppercase(), &[ext]).save_file()?,
    };
    Some(backend::spawn(ctx, async move {
        let bytes = backend::call_raw(method, &path, body).await?;
        std::fs::write(&file, &bytes).map_err(|e| crate::i18n::tf(format!("Không ghi được {}: {e}", file.display())))?;
        Ok(json!({ "path": file.display().to_string(), "bytes": bytes.len() }))
    }))
}

/// Sends a write; on a production connection (or any, while the environments cannot be read) it
/// waits in `guard` until the user confirms.
#[allow(clippy::too_many_arguments)]
fn post_write(ctx: &egui::Context, conn: &str, job: &mut Option<(&'static str, Pending)>, guard: &mut Option<Guard>, kind: &'static str, path: String, body: Value, what: String) {
    if crate::dbx::needs_confirm(conn) {
        let prod = crate::dbx::env_of(conn) == "prod";
        *guard = Some(Guard { what, kind, path, body, prod, danger: vec![] });
    } else {
        *job = Some((kind, backend::post(ctx, &path, body)));
    }
}

/// The confirmation of a held write. Returns the write to send, if confirmed.
fn guard_ui(ctx: &egui::Context, p: &Palette, g: &Guard) -> Option<bool> {
    // The production red of the environment pill (white text sits on it).
    let red = crate::dbx::env_color("prod").unwrap_or(kit::RED);
    let mut answer = None;
    let m = egui::Modal::new(egui::Id::NULL.with("db-guard")).frame(egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(2.0, if g.prod { red } else { kit::AMBER })).corner_radius(10).inner_margin(18)).show(ctx, |ui| {
        ui.set_width(modal_w(ctx, 520.0));
        if g.prod {
            ui.horizontal(|ui| {
                ui.label(RichText::new("PRODUCTION").family(crate::theme::bold()).color(Color32::WHITE).background_color(red));
                ui.label(RichText::new(crate::i18n::t("Lệnh này thay đổi dữ liệu trên kết nối production")).family(crate::theme::semibold()));
            });
            ui.add_space(8.0);
        }
        // native-db-env.json could not be read: every write is held, production or not.
        if let Some(e) = crate::dbx::env_error().filter(|_| !g.prod) {
            ui.add(egui::Label::new(RichText::new(crate::i18n::t("Không đọc được danh sách môi trường của kết nối, nên mọi lệnh ghi đều cần xác nhận.")).color(kit::warn_text(p))).wrap()).on_hover_text(e);
            ui.add_space(6.0);
        }
        if g.danger.is_empty() {
            egui::Frame::new().fill(p.bg2).corner_radius(6).inner_margin(8).show(ui, |ui| {
                egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(&g.what).monospace().size(12.0)).wrap());
                });
            });
        } else {
            // Only the risky statements, each with why it is risky.
            ui.label(RichText::new(crate::i18n::t("Chạy lệnh này? Không thể hoàn tác.")).family(crate::theme::semibold()).size(15.0));
            ui.add_space(6.0);
            egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                for (why, st) in &g.danger {
                    ui.label(RichText::new(format!("⚠ {}", crate::i18n::t(why))).family(crate::theme::semibold()).color(kit::warn_text(p)));
                    egui::Frame::new().fill(p.bg2).corner_radius(6).inner_margin(8).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let short: String = st.lines().take(6).collect::<Vec<_>>().join("\n");
                        let more = if st.lines().count() > 6 { "\n…" } else { "" };
                        ui.add(egui::Label::new(RichText::new(format!("{short}{more}")).monospace().size(12.0)).wrap());
                    });
                    ui.add_space(6.0);
                }
            });
        }
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            let label = if g.prod { crate::i18n::t("Chạy trên production") } else { crate::i18n::t("Vẫn chạy") };
            if kit::danger_btn(ui, p, "", label).clicked() {
                answer = Some(true);
            }
            if kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked() {
                answer = Some(false);
            }
        });
    });
    if m.should_close() && answer.is_none() {
        answer = Some(false);
    }
    answer
}

fn job_poll(t: &mut Tab) -> Option<(&'static str, Value)> {
    let (kind, r) = t.job.as_ref().and_then(|(k, p)| p.poll().map(|r| (*k, r)))?;
    t.job = None;
    match r {
        Ok(v) => {
            if kind == "export" {
                t.note = Some((crate::i18n::tf(format!("Đã xuất {} byte vào {}", v["bytes"], v["path"].as_str().unwrap_or(""))), false));
            }
            Some((kind, v))
        }
        Err(e) => {
            t.note = Some((e, true));
            None
        }
    }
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
    /// The SSH tunnel (the profile's `ssh`); `ssh_secret` is the password, or the key's passphrase.
    ssh: bool,
    ssh_host: String,
    ssh_port: String,
    ssh_user: String,
    ssh_key: bool,
    ssh_key_path: String,
    ssh_secret: String,
    group: String,
    /// dev / staging / prod (kept by DevSuite, per connection id).
    env: String,
    /// The last test: (message, failed).
    test: Option<(String, bool)>,
    /// What the form held when it was opened (`form_state`), to tell whether anything was typed.
    start: Value,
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
    /// Dumps running without a tab; a toast says when each is written.
    bg: Vec<Pending>,
    /// The tree search as last drawn (a change opens the nodes holding a match).
    tree_q: String,
    /// Scripts being made for the editor.
    scripts: Vec<ScriptReq>,
    /// A connection to delete once confirmed: (id, name).
    confirm_del: Option<(String, String)>,
    /// The query tabs of last time were reopened (they are saved only after that).
    restored: bool,
    /// The query buffers as last written to `native-db-tabs.json`, and when they were last checked.
    buf_last: Option<Vec<crate::dbx::Buffer>>,
    buf_at: f64,
    /// `native-db-tabs.json` could not be read or parsed: it is kept as it is and not written in
    /// this run.
    buf_keep: bool,
    /// The problems reading native-db-env.json / native-db-saved.json were shown.
    store_warned: bool,
    /// Numbers the windows of popped-out tabs.
    pop_seq: u64,
    /// Query tabs closed in this run, newest last, for Ctrl+Shift+T.
    closed: Vec<crate::dbx::Buffer>,
    /// A tab with unsaved row edits whose close waits for a confirmation.
    close_ask: Option<usize>,
    /// Saved connections being deleted: (name, request). A failure says so and reloads the list,
    /// where the connection shows again.
    del_reqs: Vec<(String, Pending)>,
    /// The environment of the connection being saved, set when its profile is written (kept here
    /// so that leaving the form while it saves does not lose it).
    save_env: Option<String>,
    /// The tree shown or hidden by hand; `None`: beside the tabs when there is room for both.
    tree: Option<bool>,
}

/// The query tabs are written every 1.5 s only while Database is shown: write the last edits when
/// the view goes (the app closes, or the tool is closed).
impl Drop for Database {
    fn drop(&mut self) {
        self.flush_buffers();
    }
}

impl Database {
    /// Work that closing DevSuite would cut off or lose, unsaved row edits included (see
    /// `ToolHooks` in main.rs).
    pub fn busy(&self) -> Option<String> {
        let v: Vec<&str> = self.tabs.iter().filter(|t| keeps_open(t)).map(|t| t.title.as_str()).collect();
        (!v.is_empty()).then(|| v.join(", "))
    }

    /// Takes in the answers and sends a script's next statement while nothing here is drawn
    /// (another tool shown, DevSuite locked or minimised). Draws nothing.
    pub fn background(&mut self, ctx: &egui::Context) {
        self.poll(ctx);
    }

    /// Separate windows for pieces of this tool that the user popped out (see kit::popup_window).
    /// Called by main.rs every frame, also while this tool is hidden or itself popped out.
    ///
    /// Query and table tabs can be popped out: each is drawn in its own window with the same tab
    /// state and the same drawing as in the main view, and stays in the strip dimmed with a ↗.
    /// It goes back into the strip when its window is closed or sent back; closing the tab (or
    /// deleting its connection) closes the window, since a window is drawn only for a tab that
    /// is still here.
    pub fn popups(&mut self, ctx: &egui::Context, p: &crate::theme::Palette) {
        let popped = self.tabs.iter().any(|t| t.popped.is_some());
        if !popped && !self.tabs.iter().any(|t| matches!(&t.kind, TabKind::Query { req: Some(_), .. })) {
            return;
        }
        // The main view may be hidden: the answers to the popped tabs' requests come in here too,
        // and a script goes on to its next statement (it paused while another tool was shown).
        self.poll(ctx);
        if !popped {
            return;
        }
        let sp = crate::theme::strata(p);
        let p = &sp;
        let conns = self.sql_conns();
        let mut outs = vec![];
        for i in 0..self.tabs.len() {
            let Some(n) = self.tabs[i].popped else { continue };
            let cname = self.conn(&self.tabs[i].conn).and_then(|c| c["name"].as_str()).unwrap_or("").to_string();
            let title = popup_title(&self.tabs[i].title, &cname);
            let icon = if matches!(self.tabs[i].kind, TabKind::Query { .. }) { "file" } else { "table" };
            let tab = &mut self.tabs[i];
            let mut out = TabOut::default();
            let ev = kit::popup_window(ctx, p, ("db-tab", n), icon, &title, |ui| {
                // Input, focus and dialogs here are this window's own: Ctrl+Enter and the other
                // editor and grid keys act on this tab only, and its confirmations open here.
                *ui.visuals_mut() = crate::theme::visuals(p);
                let c = ui.ctx().clone();
                out = tab_body(ui, p, &c, tab, &conns);
            });
            if ev != kit::PopupEvent::Open {
                tab.popped = None;
                self.active = i;
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            }
            outs.push(out);
        }
        for o in outs {
            self.apply_tab_out(ctx, o);
        }
        self.save_buffers(ctx.input(|i| i.time));
    }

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
            bg: vec![],
            tree_q: String::new(),
            scripts: vec![],
            confirm_del: None,
            restored: false,
            buf_last: None,
            buf_at: 0.0,
            buf_keep: false,
            store_warned: false,
            pop_seq: 0,
            closed: vec![],
            close_ask: None,
            del_reqs: vec![],
            save_env: None,
            tree: None,
        }
    }

    /// Opens the connection form. One that holds typed changes, or is being saved (its answer
    /// closes the form shown), is never replaced: it says so instead.
    fn start_form(&mut self, ctx: &egui::Context, mut f: Form) {
        if self.form_req.as_ref().is_some_and(|(save, _)| *save) {
            kit::toast(ctx, kit::Kind::Info, crate::i18n::t("Đang chờ server trả lời"));
            return;
        }
        if self.form.as_ref().is_some_and(|f| form_state(f) != f.start) {
            kit::toast(ctx, kit::Kind::Info, crate::i18n::t("Form kết nối còn nội dung chưa lưu: Lưu hoặc Huỷ trước"));
            return;
        }
        // A test of the form before this one must not answer in this one.
        self.form_req = None;
        f.start = form_state(&f);
        self.form = Some(f);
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
        self.open_table_at(ctx, conn, db, o, None);
    }

    /// Opens the table a foreign key points to, filtered to the row it means.
    fn open_ref(&mut self, ctx: &egui::Context, conn: &str, r: RefOpen) {
        let engine = self.conn(conn).and_then(|c| c["kind"].as_str()).unwrap_or("").to_string();
        // MySQL's "schema" of a referenced table is its database.
        let (db, schema) = match r.schema {
            Some(s) if is_mysql(&engine) => (s, None),
            s => (r.db, s),
        };
        let conds: Vec<Cond> = r.key.iter().map(|(c, v)| Cond { on: true, col: c.clone(), a: cell_text(v), ..Default::default() }).collect();
        // Literals by the value's own type: a text key "42" is not compared as a number.
        let filter = r.key.iter().map(|(c, v)| format!("{} = {}", quote_ident(&engine, c), crate::dbx::sql_literal(&engine, v))).collect::<Vec<_>>().join(" AND ");
        self.open_table_at(ctx, conn, &db, &json!({ "name": r.table, "schema": schema }), Some((conds, filter)));
    }

    /// `at`: the filter to open it with, as builder conditions and as their WHERE clause.
    fn open_table_at(&mut self, ctx: &egui::Context, conn: &str, db: &str, o: &Value, at: Option<(Vec<Cond>, String)>) {
        let name = o["name"].as_str().unwrap_or("").to_string();
        let schema = o["schema"].as_str().map(str::to_string);
        if let Some(i) = self.tabs.iter().position(|t| t.conn == conn && matches!(&t.kind, TabKind::Table { db: d, name: n, schema: s, .. } if d == db && *n == name && *s == schema)) {
            self.active = i;
            let Some((conds, w)) = at else { return };
            let t = &mut self.tabs[i];
            if t.edit.unsaved() > 0 || t.job.is_some() || t.guard.is_some() {
                kit::toast(ctx, kit::Kind::Info, crate::i18n::t("Còn thay đổi chưa lưu: Lưu hoặc Bỏ thay đổi trước khi lọc hay sắp xếp"));
                return;
            }
            t.nav.raw = false;
            t.nav.typed = false;
            t.nav.draft = None;
            t.nav.show_filter = true;
            t.nav.conds = conds;
            if let TabKind::Table { view, page, filter, .. } = &mut t.kind {
                *view = TableView::Data;
                *page = 0;
                *filter = w;
            }
            load_data(ctx, t);
            return;
        }
        let engine = self.conn(conn).and_then(|c| c["kind"].as_str()).unwrap_or("").to_string();
        let mut t = Tab {
            conn: conn.to_string(),
            engine,
            nav: NavUi::default(),
            title: name.clone(),
            kind: TabKind::Table {
                db: db.to_string(),
                schema,
                name,
                view: TableView::Data,
                page: 0,
                page_size: 200,
                filter: String::new(),
                sort: Vec::new(),
                data: None,
                data_req: None,
                structure: None,
                structure_req: None,
                ddl: None,
                ddl_req: None,
            },
            error: None,
            edit: Edit::default(),
            job: None,
            note: None,
            guard: None,
            popped: None,
        };
        // Test switch DEVSUITE_NATIVE_DB_FILTER=<column>: opens the filter and sort builders with a sample condition.
        if let Ok(c) = std::env::var("DEVSUITE_NATIVE_DB_FILTER") {
            t.nav.show_filter = true;
            t.nav.show_sort = true;
            t.nav.conds.push(Cond { on: true, col: c.clone(), op: 6, a: "Lê".into(), ..Default::default() });
            t.nav.conds.push(Cond { on: true, or: true, col: c.clone(), op: 10, ..Default::default() });
            t.nav.sorts.push((c, true));
        }
        if let Some((conds, w)) = at {
            t.nav.show_filter = true;
            t.nav.conds = conds;
            if let TabKind::Table { filter, .. } = &mut t.kind {
                *filter = w;
            }
        }
        load_data(ctx, &mut t);
        // The primary key comes from the table's structure; load it now so rows can be edited.
        if let TabKind::Table { db, schema, name, structure_req, .. } = &mut t.kind {
            let q = format!("db={}&schema={}&name={}", enc(db), enc(schema.as_deref().unwrap_or("")), enc(name));
            *structure_req = Some(backend::get(ctx, &format!("strata:/connections/{}/describe?{q}", enc(conn))));
        }
        self.tabs.push(t);
        self.active = self.tabs.len() - 1;
    }

    /// Opens (or focuses) the cluster view of an Elasticsearch connection.
    fn open_cluster(&mut self, ctx: &egui::Context, conn: &str) {
        if let Some(i) = self.tabs.iter().position(|t| t.conn == conn && matches!(t.kind, TabKind::Elastic(_))) {
            self.active = i;
            return;
        }
        let name = self.conn(conn).and_then(|c| c["name"].as_str()).unwrap_or("Elasticsearch").to_string();
        let engine = self.conn(conn).and_then(|c| c["kind"].as_str()).unwrap_or("").to_string();
        self.tabs.push(Tab {
            conn: conn.to_string(),
            engine,
            nav: NavUi::default(),
            title: name,
            kind: TabKind::Elastic(Box::new(crate::elastic::EsView::new(ctx, conn))),
            error: None,
            edit: Edit::default(),
            job: None,
            note: None,
            guard: None,
            popped: None,
        });
        self.active = self.tabs.len() - 1;
    }

    fn new_query(&mut self, conn: &str, db: Option<String>) {
        let n = self.tabs.iter().filter(|t| matches!(t.kind, TabKind::Query { .. })).count() + 1;
        let cname = self.conn(conn).and_then(|c| c["name"].as_str()).unwrap_or("").to_string();
        let engine = self.conn(conn).and_then(|c| c["kind"].as_str()).unwrap_or("").to_string();
        self.tabs.push(Tab {
            conn: conn.to_string(),
            engine,
            nav: NavUi::default(),
            title: crate::i18n::tf(format!("Truy vấn {n} · {cname}")),
            kind: TabKind::Query { db, sql: String::new(), results: None, req: None, result_idx: 0, x: Box::default() },
            error: None,
            edit: Edit::default(),
            job: None,
            note: None,
            guard: None,
            popped: None,
        });
        self.active = self.tabs.len() - 1;
    }

    /// A new query tab on the active tab's connection and database (Ctrl+T, + in the strip).
    fn new_query_here(&mut self) {
        let Some(t) = self.tabs.get(self.active.min(self.tabs.len().saturating_sub(1))) else { return };
        let db = match &t.kind {
            TabKind::Query { db, .. } => db.clone(),
            TabKind::Table { db, .. } => Some(db.clone()),
            _ => None,
        };
        let conn = t.conn.clone();
        self.new_query(&conn, db);
    }

    /// The query tabs to keep between sessions: connection, database, title and text.
    fn buffers(&self) -> Vec<crate::dbx::Buffer> {
        self.tabs
            .iter()
            .filter_map(|t| match &t.kind {
                TabKind::Query { db, sql, .. } => Some(crate::dbx::Buffer { conn: t.conn.clone(), db: db.clone(), title: t.title.clone(), sql: sql.clone() }),
                _ => None,
            })
            .collect()
    }

    /// Reopens the query tabs of last time (their text only: nothing runs).
    fn restore_buffers(&mut self) {
        self.restored = true;
        let known: Vec<String> = self.conns.iter().filter_map(|c| c["id"].as_str().map(str::to_string)).collect();
        // Nothing is read while a test screenshot is taken. A file that cannot be read or parsed
        // is kept (copied aside when broken) and never replaced in this run.
        if !crate::dbx::can_write() {
            return;
        }
        let keep = std::sync::atomic::AtomicBool::new(false);
        let v: Value = load_kept(&buffers_path(), &keep);
        self.buf_keep = keep.into_inner();
        let list = crate::dbx::buffers_parse(&v, &known);
        let n = list.len();
        for b in list {
            self.open_sql(&b.conn, b.db, b.sql);
            if let Some(t) = self.tabs.last_mut().filter(|_| !b.title.trim().is_empty()) {
                t.title = b.title;
            }
        }
        if n > 0 {
            self.active = self.tabs.len() - 1;
        }
    }

    /// Writes the query buffers when they changed (checked every 1.5 s).
    fn save_buffers(&mut self, now: f64) {
        if !self.restored || now - self.buf_at < 1.5 {
            return;
        }
        self.buf_at = now;
        self.flush_buffers();
    }

    /// Writes the query buffers now if they changed since the last write (and the ones of last
    /// time were reopened first, so they are never replaced by an empty list).
    pub fn flush_buffers(&mut self) {
        if !self.restored || self.buf_keep {
            return;
        }
        let mut cur = self.buffers();
        for b in &mut cur {
            b.sql = mask_sql_secrets(&b.sql);
        }
        if self.buf_last.as_ref() != Some(&cur) {
            crate::dbx::buffers_store(&cur);
            self.buf_last = Some(cur);
        }
    }

    /// Connections for the command palette: (id, name, kind, group).
    pub fn palette_conns(&self) -> Vec<(String, String, String, String)> {
        self.conns
            .iter()
            .map(|c| {
                let s = |k: &str| c[k].as_str().unwrap_or("").to_string();
                (s("id"), s("name"), s("kind"), s("group"))
            })
            .collect()
    }

    /// Opens a connection from the command palette: the cluster view for Elasticsearch, a query
    /// tab otherwise, and loads its databases in the tree.
    pub fn palette_open(&mut self, ctx: &egui::Context, id: &str) {
        let kind = self.conn(id).and_then(|c| c["kind"].as_str()).unwrap_or("").to_string();
        if matches!(kind.as_str(), "elasticsearch" | "opensearch") {
            self.open_cluster(ctx, id);
        } else {
            self.new_query(id, None);
        }
        if !self.nodes.contains_key(id) {
            self.load_dbs(ctx, id);
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        self.bg.retain(|p| match p.poll() {
            Some(Ok(v)) => {
                kit::toast(ctx, kit::Kind::Ok, format!("{} {}", crate::i18n::t("Đã dump vào"), v["path"].as_str().unwrap_or("")));
                false
            }
            Some(Err(e)) => {
                kit::toast(ctx, kit::Kind::Error, e);
                false
            }
            None => true,
        });
        let mut reload = false;
        self.del_reqs.retain(|(name, p)| match p.poll() {
            Some(Ok(_)) => false,
            Some(Err(e)) => {
                kit::toast(ctx, kit::Kind::Error, crate::i18n::tf(format!("Không xoá được kết nối “{name}”: {e}")));
                reload = true;
                false
            }
            None => true,
        });
        if reload && self.conns_req.is_none() {
            self.conns_req = Some(backend::get(ctx, "strata:/connections"));
        }
        let (ready, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut self.scripts).into_iter().map(|s| {
            let r = s.req.poll();
            (s, r)
        }).partition(|(_, r)| r.is_some());
        self.scripts = waiting.into_iter().map(|(s, _)| s).collect();
        for (s, r) in ready {
            match r {
                Some(Ok(v)) => {
                    let text = script_text(s.kind, &s.engine, s.schema.as_deref(), &s.name, &v);
                    if text.trim().is_empty() {
                        kit::toast(ctx, kit::Kind::Info, crate::i18n::t("Không lấy được DDL của bảng này"));
                    } else {
                        self.open_sql(&s.conn, Some(s.db.clone()), text);
                    }
                }
                Some(Err(e)) => kit::toast(ctx, kit::Kind::Error, e),
                None => {}
            }
        }
        if let Some(r) = self.conns_req.as_ref().and_then(Pending::poll) {
            self.conns_req = None;
            match r {
                Ok(v) => {
                    // Read again after a failure: the old message would stay over the list.
                    self.error = None;
                    self.conns = v.as_array().cloned().unwrap_or_default();
                    if !self.restored {
                        self.restore_buffers();
                    }
                    let first = self.conns.first().and_then(|c| c["id"].as_str()).map(str::to_string);
                    // Test switch DEVSUITE_NATIVE_ES=<view>: opens the cluster view of the first Elasticsearch connection.
                    if let Ok(view) = std::env::var("DEVSUITE_NATIVE_ES") {
                        if let Some(id) = self.conns.iter().find(|c| c["kind"] == "elasticsearch").and_then(|c| c["id"].as_str()).map(str::to_string) {
                            self.open_cluster(ctx, &id);
                            if let Some(TabKind::Elastic(v)) = self.tabs.last_mut().map(|t| &mut t.kind) {
                                v.set_view(&view);
                            }
                        }
                    }
                    // Test switches DEVSUITE_NATIVE_DB_ER=<db> (ER diagram) and DEVSUITE_NATIVE_DB_EXPLAIN=<db>;<sql>
                    // (plan of <sql>), on the first SQL connection.
                    let sql_conn = self.conns.iter().find(|c| is_sql(c["kind"].as_str().unwrap_or(""))).and_then(|c| c["id"].as_str()).map(str::to_string);
                    if let (Ok(db), Some(id)) = (std::env::var("DEVSUITE_NATIVE_DB_ER"), sql_conn.clone()) {
                        self.load_dbs(ctx, &id);
                        self.open_er(ctx, &id, &db);
                    }
                    if let (Ok(spec), Some(id)) = (std::env::var("DEVSUITE_NATIVE_DB_EXPLAIN"), sql_conn) {
                        if let Some((db, q)) = spec.split_once(';') {
                            self.load_dbs(ctx, &id);
                            self.new_query(&id, Some(db.to_string()));
                            let engine = self.tabs.last().map(|t| t.engine.clone()).unwrap_or_default();
                            if let (Some(TabKind::Query { sql, x, .. }), Some(e)) = (self.tabs.last_mut().map(|t| &mut t.kind), crate::dbx::explain_sql(&engine, q)) {
                                *sql = crate::dbx::format_sql(q, &engine);
                                x.plan_req = Some(backend::post(ctx, &format!("strata:/connections/{}/execute", enc(&id)), json!({ "db": db, "query": e })));
                            }
                        }
                    }
                    // Test switch DEVSUITE_NATIVE_DB_VIEW=form|compare|find: the form of the first connection (a new one
                    // when there is none), or the schema comparison on it.
                    match std::env::var("DEVSUITE_NATIVE_DB_VIEW").as_deref() {
                        Ok("form") => {
                            let f = self.conns.first().map_or_else(blank_form, form_from);
                            self.start_form(ctx, f);
                        }
                        Ok("compare") => {
                            if let Some(id) = &first {
                                self.open_compare(id, "main");
                            }
                        }
                        // A query tab with the find bar open; nothing is sent.
                        Ok("find") => {
                            if let Some(id) = &first {
                                self.open_sql(id, None, "SELECT id, city\nFROM customers\nWHERE city = 'Huế'\n  AND points > 10\nORDER BY city;".into());
                                if let Some(TabKind::Query { x, .. }) = self.tabs.last_mut().map(|t| &mut t.kind) {
                                    x.bar = Some(FindBar { q: "city".into(), replace: true, focus: true, ..Default::default() });
                                }
                            }
                        }
                        _ => {}
                    }
                    if let (Some(demo), Some(id)) = (self.demo.take(), first) {
                        let (target, sql) = match demo.split_once(';') {
                            Some((a, b)) => (a.to_string(), Some(b.to_string())),
                            None => (demo.clone(), None),
                        };
                        if let Some((db, table)) = target.split_once('/') {
                            self.load_dbs(ctx, &id);
                            self.load_objects(ctx, &id, db);
                            self.open_table(ctx, &id, db, &json!({ "name": table }));
                            // Test switch DEVSUITE_NATIVE_DB_VIEW=structure|ddl (with DEVSUITE_NATIVE_DB_OPEN): that view of the table.
                            let want = std::env::var("DEVSUITE_NATIVE_DB_VIEW").unwrap_or_default();
                            if let Some(TabKind::Table { view, ddl_req, .. }) = self.tabs.last_mut().map(|t| &mut t.kind) {
                                match want.as_str() {
                                    "structure" => *view = TableView::Structure,
                                    "ddl" => {
                                        *view = TableView::Ddl;
                                        *ddl_req = Some(backend::get(ctx, &format!("strata:/connections/{}/ddl?db={}&schema=&name={}", enc(&id), enc(db), enc(table))));
                                    }
                                    _ => {}
                                }
                            }
                            if let Some(q) = sql {
                                self.new_query(&id, Some(db.to_string()));
                                let engine = self.tabs.last().map(|t| t.engine.clone()).unwrap_or_default();
                                if let Some(TabKind::Query { sql, req, x, .. }) = self.tabs.last_mut().map(|t| &mut t.kind) {
                                    *sql = q.clone();
                                    // As a real run, so its error is placed.
                                    x.ran_write = crate::dbx::is_write(&q, &engine);
                                    x.ran = Some((0, q.clone()));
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
            let mut again = false;
            match &mut t.kind {
                TabKind::Table { page, page_size, data, data_req, structure, structure_req, ddl, ddl_req, .. } => {
                    if let Some(r) = data_req.as_ref().and_then(Pending::poll) {
                        *data_req = None;
                        match r {
                            Ok(mut v) => {
                                // Rows deleted (here or elsewhere) can leave this page past the last one: go there.
                                let n = v["result"]["rows"].as_array().map_or(0, Vec::len);
                                if let Some(l) = page_back(*page, *page_size, n, v["total"].as_u64()) {
                                    *page = l;
                                    again = true;
                                }
                                v["_page"] = json!([*page, *page_size]);
                                *data = Some(v);
                            }
                            Err(e) => {
                                err = Some(e);
                                shown_page(data.as_ref(), page, page_size);
                            }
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
                TabKind::Query { results, req, result_idx, x, .. } => {
                    if let Some(r) = req.as_ref().and_then(Pending::poll) {
                        *req = None;
                        let (r, known) = run_result(r);
                        match r {
                            Ok(mut v) => {
                                x.err_at = None;
                                x.gen += 1;
                                if let Some((b, ..)) = x.batch.as_mut() {
                                    // A script: this statement's tab now, then the next statement.
                                    b.take(&v);
                                    *results = Some(b.results());
                                    *result_idx = b.sets.len().saturating_sub(1);
                                    if b.done() {
                                        if let Some((q, _)) = x.hist.take() {
                                            let (ms, rows) = crate::dbx::run_stats(&b.results());
                                            history_record(&t.conn, &q, ms, rows, None);
                                        }
                                        x.batch = None;
                                    } else {
                                        *req = batch_next(ctx, x, &t.engine);
                                    }
                                } else {
                                    let block = x.block.take();
                                    if let Some(stmts) = &block {
                                        tag_block(&mut v, stmts);
                                    }
                                    if let Some((_, q)) = &x.ran {
                                        crate::dbx::tag_sets(&mut v, q);
                                    }
                                    if let Some((q, _)) = x.hist.take() {
                                        let (ms, rows) = crate::dbx::run_stats(&v);
                                        history_record(&t.conn, &q, ms, rows, None);
                                    }
                                    *result_idx = block.map_or(0, |_| v["results"].as_array().map_or(0, |a| a.len().saturating_sub(1)));
                                    *results = Some(v);
                                }
                            }
                            Err(e) => {
                                // A script sent whole stopped halfway (`send_run` closed its connection).
                                if let Some(stmts) = x.block.take() {
                                    t.note = known.then(|| (crate::i18n::t(block_note(&t.engine, &stmts)).to_string(), true));
                                }
                                // A script stops at the first error; the results so far stay.
                                if let Some((b, ..)) = x.batch.take() {
                                    if let Some((_, st)) = b.current() {
                                        x.failed = Some((b.next + 1, b.stmts.len(), st.clone()));
                                    }
                                }
                                if let Some((q, at)) = x.hist.take() {
                                    let ms = ((ctx.input(|i| i.time) - at).max(0.0) * 1000.0).round() as u64;
                                    history_record(&t.conn, &q, ms, 0, Some(&e));
                                }
                                // Mark where the error points, in editor coordinates.
                                x.err_at = x.ran.as_ref().and_then(|(base, q)| crate::dbx::error_pos(q, &e).map(|k| base + k));
                                err = Some(e);
                            }
                        }
                    }
                }
                // Poll their own requests while drawn.
                TabKind::Elastic(_) | TabKind::Er(_) | TabKind::Compare(_) => {}
            }
            if again {
                load_data(ctx, t);
            }
            if let Some(e) = err {
                t.error = Some(e);
            }
        }
        if let Some((save, r)) = self.form_req.as_ref().and_then(|(s, p)| p.poll().map(|r| (*s, r))) {
            self.form_req = None;
            match (save, r) {
                (true, Ok(v)) => {
                    let id = v["id"].as_str().map(str::to_string).or_else(|| self.form.as_ref().and_then(|f| f.raw["id"].as_str().map(str::to_string)));
                    let env = self.save_env.take().or_else(|| self.form.as_ref().map(|f| f.env.clone()));
                    if let (Some(id), Some(env)) = (id, env) {
                        if let Err(e) = crate::dbx::set_env(&id, &env) {
                            kit::toast(ctx, kit::Kind::Error, e);
                        }
                    }
                    self.form = None;
                    self.conns_req = Some(backend::get(ctx, "strata:/connections"));
                }
                (false, Ok(v)) => {
                    if let Some(f) = self.form.as_mut() {
                        f.test = Some((crate::i18n::tf(format!("Đã kết nối: {} ({} ms)", v["server"]["version"].as_str().unwrap_or(""), v["elapsed_ms"])), false));
                    }
                }
                (save, Err(e)) => {
                    if save {
                        self.save_env = None;
                    }
                    match self.form.as_mut() {
                        Some(f) => f.test = Some((crate::i18n::tf(format!("Lỗi kết nối: {e}")), true)),
                        // The form was left while it saved: the failure would go unseen.
                        None if save => kit::toast(ctx, kit::Kind::Error, crate::i18n::tf(format!("Không lưu được kết nối: {e}"))),
                        None => {}
                    }
                }
            }
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        // Strata keeps its own look, as in the WebView app.
        let sp = crate::theme::strata(p);
        let p = &sp;
        *ui.visuals_mut() = crate::theme::visuals(p);
        ui.painter().rect_filled(ui.max_rect(), 0.0, p.bg);
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        let shown_tab = (self.tabs.len(), self.active);
        // Strata's top bar: product name, + Connection, New query, search.
        let first = self.conns.first().and_then(|c| c["id"].as_str()).map(str::to_string);
        let mut new_conn = false;
        let mut new_query = false;
        // A narrow pane (split view) has no room for the tree beside a table: hidden there, and
        // opened over the tabs until something is picked in it.
        let narrow = ui.available_width() < NARROW;
        let mut tree_on = self.tree.unwrap_or(!narrow);
        let mut flip = ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::B));
        // The active tab's connection, with its environment colour, at the right of the header.
        let active_conn = self.tabs.get(self.active).map(|t| (self.conn(&t.conn).and_then(|c| c["name"].as_str()).unwrap_or("").to_string(), crate::dbx::env_of(&t.conn)));
        egui::Panel::top("db-header").frame(egui::Frame::NONE).show(ui, |ui| {
            kit::app_header(ui, p, "database", "Strata DB Studio", Color32::from_rgb(0x4f, 0x8c, 0xff), |ui| {
                flip |= kit::icon_btn_on(ui, p, "menu", crate::i18n::t("Ẩn/hiện thanh bên (Ctrl+B)"), tree_on).clicked();
                // Icons alone when narrow: with their labels the connection's name was drawn over them.
                let label = |t: &'static str| if narrow { "" } else { crate::i18n::t(t) };
                new_conn = kit::btn(ui, p, "plus", label("Kết nối")).on_hover_text(crate::i18n::t("Kết nối mới")).clicked();
                new_query = first.is_some() && kit::btn(ui, p, "file", label("Truy vấn mới")).on_hover_text(crate::i18n::t("Tab truy vấn trên kết nối đầu tiên")).clicked();
                // The connection's room at the right edge is measured first; the search box sits in
                // the middle of the bar when it fits there, else it fills what is left.
                let bar = ui.max_rect();
                let font = egui::FontId::new(13.0, crate::theme::semibold());
                let conn = active_conn.as_ref().filter(|(n, _)| !n.is_empty()).map(|(name, env)| (name, env, fit_text(ui, name, (bar.width() * 0.2).clamp(80.0, 220.0), &font)));
                let side = conn.as_ref().map_or(0.0, |(_, env, short)| {
                    let chip = if crate::dbx::env_color(env).is_some() { text_w(ui, &format!(" {} ", crate::dbx::env_short(env)), &egui::FontId::new(11.0, crate::theme::bold())) + 8.0 } else { 0.0 };
                    text_w(ui, short, &font) + chip + 14.0
                });
                // No room for the name: the status bar has it too.
                let conn = conn.filter(|_| bar.right() - ui.cursor().left() >= side);
                let side = if conn.is_some() { side } else { 0.0 };
                let lo = ui.cursor().left() + 4.0;
                if let Some((x, w)) = header_box(lo, bar.right() - side, bar.center().x, 420.0) {
                    ui.add_space(x - ui.cursor().left());
                    ui.add(egui::TextEdit::singleline(&mut self.filter).align(egui::Align2::LEFT_CENTER).hint_text(crate::i18n::t("Tìm kết nối, database, bảng…")).desired_width(w).min_size(egui::vec2(0.0, 30.0)));
                }
                if let Some((name, env, short)) = conn {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let col = crate::dbx::env_color(env);
                        let tip = if env == "prod" { crate::i18n::t("Kết nối production: lệnh thay đổi dữ liệu cần xác nhận") } else { crate::i18n::t("Kết nối của tab đang mở") };
                        let tip = if short == *name { tip.to_string() } else { format!("{name}\n{tip}") };
                        ui.add(egui::Label::new(RichText::new(&short).font(font.clone()).color(col.unwrap_or(p.fg2))).wrap_mode(egui::TextWrapMode::Extend)).on_hover_text(tip);
                        if let Some(c) = col {
                            ui.add(egui::Label::new(RichText::new(format!(" {} ", crate::dbx::env_short(env))).size(11.0).family(crate::theme::bold()).color(Color32::WHITE).background_color(c)).wrap_mode(egui::TextWrapMode::Extend));
                        }
                    });
                }
            });
        });
        if new_conn {
            self.start_form(&ctx, blank_form());
        }
        if new_query {
            if let Some(c) = first {
                self.new_query(&c, None);
            }
        }
        if flip {
            tree_on = !tree_on;
            self.tree = (tree_on == narrow).then_some(tree_on);
        } else if narrow && tree_on && (new_conn || new_query) {
            tree_on = false;
            self.tree = None;
        }
        egui::Panel::bottom("db-status").frame(egui::Frame::NONE).show(ui, |ui| {
            let mut left = vec![crate::i18n::tf(format!("{} kết nối", self.conns.len()))];
            if !self.bg.is_empty() {
                left.push(crate::i18n::tf(format!("Đang dump {} database…", self.bg.len())));
            }
            if !self.scripts.is_empty() {
                left.push(crate::i18n::t("Đang tạo script…").to_string());
            }
            // The active tab: its connection (and environment), and a query running.
            if let Some(t) = self.tabs.get(self.active) {
                let name = self.conn(&t.conn).and_then(|c| c["name"].as_str()).unwrap_or("").to_string();
                let env = crate::dbx::env_short(&crate::dbx::env_of(&t.conn));
                if !name.is_empty() {
                    left.push(if env.is_empty() { name } else { format!("{name} · {env}") });
                }
                if let TabKind::Query { x, req, .. } = &t.kind {
                    if let Some((b, ..)) = x.batch.as_ref().filter(|_| t.guard.is_none()) {
                        left.push(crate::i18n::tf(format!("Đang chạy câu lệnh {}/{}", (b.next + 1).min(b.stmts.len()), b.stmts.len())));
                    } else if req.is_some() {
                        left.push(crate::i18n::t("Đang chạy…").to_string());
                    }
                }
            }
            let right = vec![crate::i18n::tf(format!("{} tab đang mở", self.tabs.len())), "Strata DB Studio".to_string()];
            kit::status_bar(ui, p, &left, &right);
        });
        let over = narrow && tree_on;
        if over {
            // In place of the tabs, until a table, a query or a form is opened from it.
            if egui::CentralPanel::default().frame(egui::Frame::new().fill(p.panel).inner_margin(8)).show(ui, |ui| self.tree_ui(ui, p, &ctx)).inner {
                self.tree = None;
                ctx.request_repaint();
            }
        } else if tree_on {
            let tree_max = (ui.available_width() * 0.5).max(220.0);
            egui::Panel::left("db-tree").resizable(true).default_size(270.0).size_range(200.0..=tree_max).frame(egui::Frame::new().fill(p.panel).inner_margin(8)).show(ui, |ui| self.tree_ui(ui, p, &ctx));
        }
        // The form covers the tabs: opening one from the tree looked like nothing happened.
        if shown_tab != (self.tabs.len(), self.active) && self.form_req.is_none() {
            if let Some(f) = &self.form {
                if form_state(f) == f.start {
                    self.form = None;
                } else {
                    kit::toast(&ctx, kit::Kind::Info, crate::i18n::t("Tab đã mở phía sau form kết nối: Lưu hoặc Huỷ form để xem"));
                }
            }
        }
        if !over {
            egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg)).show(ui, |ui| {
                if self.form.is_some() {
                    self.form_ui(ui, p, &ctx);
                    return;
                }
                self.tabs_ui(ui, p, &ctx);
            });
        }
        self.confirm_delete_ui(&ctx, p);
        self.save_buffers(ctx.input(|i| i.time));
        show_load_problems(&ctx);
        if !self.store_warned {
            // Settings files that could not be read are kept as they are; say so once.
            self.store_warned = true;
            for e in [crate::dbx::env_error(), crate::dbx::saved_error()].into_iter().flatten() {
                kit::toast(&ctx, kit::Kind::Error, e);
            }
        }
    }

    /// Draws the tree; true when something was opened from it (a tab or the connection form).
    fn tree_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) -> bool {
        // Like Strata's sidebar: search box, then add and refresh buttons.
        let search_id = egui::Id::NULL.with("db-tree-search");
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::P)) {
            ctx.memory_mut(|m| m.request_focus(search_id));
        }
        let mut new_conn = false;
        line(ui, 30.0, |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if kit::btn(ui, p, "refresh", "").on_hover_text(crate::i18n::t("Tải lại danh sách kết nối")).clicked() {
                    self.conns_req = Some(backend::get(ctx, "strata:/connections"));
                }
                if kit::btn(ui, p, "plus", "").on_hover_text(crate::i18n::t("Kết nối mới")).clicked() {
                    new_conn = true;
                }
                let r = ui.add(egui::TextEdit::singleline(&mut self.filter).align(egui::Align2::LEFT_CENTER).id(search_id).hint_text(crate::i18n::t("Tìm trong cây (Ctrl+P)")).desired_width(f32::INFINITY).min_size(egui::vec2(0.0, 30.0)).margin(egui::Margin::symmetric(6, 7)));
                // Esc clears the search.
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    self.filter.clear();
                }
                r.on_hover_text(crate::i18n::t("Tìm kết nối, database và bảng đã tải; Esc xoá"));
            });
        });
        if new_conn {
            self.start_form(ctx, blank_form());
        }
        ui.add_space(4.0);
        if let Some(e) = &self.error {
            ui.add(egui::Label::new(RichText::new(e).color(err_col(p))).wrap());
        }
        let f = self.filter.trim().to_lowercase();
        // The search changed: open the nodes that hold a match (once, so they can still be closed).
        let fresh = f != self.tree_q;
        if fresh {
            self.tree_q = f.clone();
        }
        let searching = !f.is_empty();
        let hit = |name: &str| searching && crate::dbx::find_hit(name, &f).is_some();
        let obj_label = |o: &Value| -> String {
            let name = o["name"].as_str().unwrap_or("");
            match o["schema"].as_str() {
                Some(s) if !s.is_empty() && s != "public" => format!("{s}.{name}"),
                _ => name.to_string(),
            }
        };
        // A database: its name or a loaded object matches (None: objects not loaded).
        let db_match = |node: &ConnNode, db: &str| -> Option<bool> {
            let objs = node.db_nodes.get(db).and_then(|d| d.objects.as_ref()).map(|os| os.iter().map(|o| Some(hit(&obj_label(o)))).collect::<Vec<_>>());
            crate::dbx::tree_match(hit(db), objs.as_deref())
        };
        let mut actions: Vec<TreeAct> = vec![];
        // The table of the active tab is marked in the tree.
        let current: Option<(String, String, Option<String>, String)> = self.tabs.get(self.active).and_then(|t| match &t.kind {
            TabKind::Table { db, schema, name, .. } => Some((t.conn.clone(), db.clone(), schema.clone(), name.clone())),
            _ => None,
        });
        // Test switch DEVSUITE_NATIVE_DB_VIEW=tree: the loaded nodes are shown open.
        let demo_tree = std::env::var("DEVSUITE_NATIVE_DB_VIEW").is_ok_and(|v| v == "tree");
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            if self.conns.is_empty() && self.conns_req.is_some() {
                kit::skeleton(ui, p, 4);
                return;
            }
            // Connections grouped like Strata's tree: an uppercase group name, then its connections.
            let mut conns: Vec<&Value> = self.conns.iter().collect();
            conns.sort_by_key(|c| c["group"].as_str().unwrap_or("").to_lowercase());
            let mut last_group: Option<String> = None;
            let mut shown_conns = 0;
            for c in conns {
                let id = c["id"].as_str().unwrap_or("").to_string();
                let kind = c["kind"].as_str().unwrap_or("");
                let cname = c["name"].as_str().unwrap_or("");
                let node = self.nodes.get(&id);
                // Hidden while searching when everything under it is loaded and nothing matches.
                let below: Option<Vec<Option<bool>>> = node.and_then(|n| n.dbs.as_ref().map(|dbs| dbs.iter().map(|d| db_match(n, d["name"].as_str().unwrap_or(""))).collect()));
                if searching && crate::dbx::tree_match(hit(cname), below.as_deref()) == Some(false) {
                    continue;
                }
                let open_conn = (fresh && searching && below.as_ref().is_some_and(|b| b.contains(&Some(true))) || demo_tree && node.is_some()).then_some(true);
                shown_conns += 1;
                let group = c["group"].as_str().unwrap_or("").trim().to_string();
                if last_group.as_ref() != Some(&group) {
                    if !group.is_empty() {
                        ui.add_space(4.0);
                        ui.label(RichText::new(group.to_uppercase()).size(11.5).color(p.fg2));
                    }
                    last_group = Some(group);
                }
                // A long name is cut (whole on hover): it made the panel wider, and ran under the dot
                // and the environment pill at the right.
                let env = crate::dbx::env_of(&id);
                let pill = if crate::dbx::env_color(&env).is_some() { text_w(ui, crate::dbx::env_short(&env), &egui::FontId::new(9.5, crate::theme::bold())) + 16.0 } else { 0.0 };
                let room = ui.available_width() - ui.spacing().indent - 78.0 - pill;
                let short = fit_text(ui, cname, room.max(40.0), &egui::FontId::new(13.0, crate::theme::semibold()));
                let head = egui::CollapsingHeader::new(conn_title(kind, &short, p, &f))
                    .id_salt(&id)
                    .default_open(false)
                    .open(open_conn)
                    .show(ui, |ui| {
                        if matches!(kind, "elasticsearch" | "opensearch") && kit::tree_row(ui, p, "server", crate::i18n::t("Tổng quan cluster"), "", true, false).on_hover_text(crate::i18n::t("Sức khoẻ, node, index, tìm kiếm và REST console (như Elasticvue)")).clicked() {
                            actions.push(TreeAct::Cluster(id.clone()));
                        }
                        // No node: nothing is loading (never opened, or closed). A static row, not
                        // the animated skeleton, which would repaint forever.
                        let Some(node) = node else {
                            if kit::tree_row(ui, p, "refresh", crate::i18n::t("Chưa kết nối — bấm để tải"), "", false, false).clicked() {
                                actions.push(TreeAct::LoadDbs(id.clone()));
                            }
                            return;
                        };
                        if let Some(e) = &node.error {
                            ui.label(RichText::new(e).size(12.0).color(err_col(p)));
                            if ui.small_button(crate::i18n::t("Thử lại")).clicked() {
                                actions.push(TreeAct::LoadDbs(id.clone()));
                            }
                        }
                        let Some(dbs) = &node.dbs else {
                            if node.req.is_some() && tree_wait(ui, p) {
                                actions.push(TreeAct::CancelDbs(id.clone()));
                            }
                            return;
                        };
                        for d in dbs {
                            let db = d["name"].as_str().unwrap_or("").to_string();
                            let state = db_match(node, &db);
                            if searching && state == Some(false) {
                                continue;
                            }
                            let dn = node.db_nodes.get(&db);
                            let obj_hit = dn.and_then(|x| x.objects.as_ref()).is_some_and(|os| os.iter().any(|o| hit(&obj_label(o))));
                            let mut job = egui::text::LayoutJob::default();
                            let font = egui::FontId::proportional(13.0);
                            let db_short = fit_text(ui, &db, (ui.available_width() - ui.spacing().indent - 10.0).max(40.0), &font);
                            hl_append(&mut job, &db_short, &f, egui::text::TextFormat { font_id: font, color: p.fg, ..Default::default() }, p);
                            let r = egui::CollapsingHeader::new(job).id_salt((&id, &db)).open((fresh && obj_hit || demo_tree).then_some(true)).show(ui, |ui| {
                                // Open with nothing loaded or loading (left open from before the
                                // connection was closed or refreshed): load it now, instead of an
                                // animated skeleton that would wait (and repaint) forever.
                                let Some(dn) = dn else {
                                    tree_wait(ui, p);
                                    actions.push(TreeAct::LoadObjects(id.clone(), db.clone()));
                                    return;
                                };
                                if let Some(e) = &dn.error {
                                    ui.label(RichText::new(e).size(12.0).color(err_col(p)));
                                    if ui.small_button(crate::i18n::t("Thử lại")).clicked() {
                                        actions.push(TreeAct::LoadObjects(id.clone(), db.clone()));
                                    }
                                }
                                let Some(objs) = &dn.objects else {
                                    if dn.req.is_some() && tree_wait(ui, p) {
                                        actions.push(TreeAct::CancelObjects(id.clone(), db.clone()));
                                    }
                                    return;
                                };
                                // Grouped like Navicat: Tables, Views, Functions… each with a count.
                                let mut shown = 0;
                                let groups: [(&str, &str, &[&str]); 4] = [
                                    ("Bảng", "table", &["table", "base table", ""]),
                                    ("Khung nhìn (view)", "eye", &["view", "materialized view"]),
                                    ("Hàm", "code", &["function", "procedure"]),
                                    ("Tập hợp", "file", &["collection", "index", "key"]),
                                ];
                                let known: Vec<&str> = groups.iter().flat_map(|g| g.2.iter().copied()).collect();
                                // A name alone matching shows every object; else only the matching ones.
                                let all = !searching || hit(&db) && !obj_hit;
                                for (gi, (gname, icon, kinds)) in groups.iter().enumerate() {
                                    let list: Vec<&Value> = objs
                                        .iter()
                                        .filter(|o| {
                                            let k = o["kind"].as_str().unwrap_or("table").to_lowercase();
                                            kinds.contains(&k.as_str()) || (gi == 0 && !known.contains(&k.as_str()))
                                        })
                                        .filter(|o| all || hit(&obj_label(o)))
                                        .collect();
                                    if list.is_empty() {
                                        continue;
                                    }
                                    shown += list.len();
                                    let title = format!("{}  {}", crate::i18n::t(gname), list.len());
                                    egui::CollapsingHeader::new(RichText::new(title).size(12.5).color(p.fg2)).id_salt((&id, &db, gname)).default_open(gi == 0 || searching).open((fresh && searching).then_some(true)).show(ui, |ui| {
                                        for o in list {
                                            let name = o["name"].as_str().unwrap_or("");
                                            let okind = o["kind"].as_str().unwrap_or("table");
                                            let label = obj_label(o);
                                            let is_open = current.as_ref().is_some_and(|(c, d, s, n)| *c == id && *d == db && n == name && s.as_deref() == o["schema"].as_str());
                                            let rows = o["rows"].as_u64().map(short_count).unwrap_or_default();
                                            let (r, cut) = hl_row(ui, p, icon, &label, &rows, &f, is_open);
                                            // A cut name is shown whole on hover, above the row count.
                                            let tip = o["rows"].as_u64().map(|n| crate::i18n::tf(format!("{okind} · ~{n} dòng · bấm để mở")));
                                            let r = match (cut, tip) {
                                                (true, Some(t)) => r.on_hover_text(format!("{label}\n{t}")),
                                                (true, None) => r.on_hover_text(&label),
                                                (false, Some(t)) => r.on_hover_text(t),
                                                (false, None) => r,
                                            };
                                            if r.clicked() {
                                                actions.push(TreeAct::OpenTable(id.clone(), db.clone(), o.clone()));
                                            }
                                            r.context_menu(|ui| {
                                                if ui.button(crate::i18n::t("Mở bảng")).clicked() {
                                                    actions.push(TreeAct::OpenTable(id.clone(), db.clone(), o.clone()));
                                                    ui.close();
                                                }
                                                if is_sql(kind) && ui.button(crate::i18n::t("Xem cấu trúc")).clicked() {
                                                    actions.push(TreeAct::Structure(id.clone(), db.clone(), o.clone()));
                                                    ui.close();
                                                }
                                                if ui.button(crate::i18n::t("Làm mới")).on_hover_text(crate::i18n::t("Tải lại danh sách đối tượng của database")).clicked() {
                                                    actions.push(TreeAct::LoadObjects(id.clone(), db.clone()));
                                                    ui.close();
                                                }
                                                if ui.button(crate::i18n::t("Sao chép tên")).clicked() {
                                                    ui.ctx().copy_text(name.to_string());
                                                    ui.close();
                                                }
                                                if is_sql(kind) {
                                                    // Text for a new query tab only: nothing runs until the user runs it.
                                                    ui.separator();
                                                    for (sk, label) in [(Script::Select, "Script SELECT ra editor"), (Script::Insert, "Script INSERT ra editor"), (Script::Update, "Script UPDATE ra editor"), (Script::Delete, "Script DELETE ra editor"), (Script::Create, "Script CREATE ra editor")] {
                                                        if ui.button(crate::i18n::t(label)).on_hover_text(crate::i18n::t("Mở trong tab truy vấn mới, chưa chạy")).clicked() {
                                                            actions.push(TreeAct::Script(id.clone(), db.clone(), o.clone(), sk));
                                                            ui.close();
                                                        }
                                                    }
                                                    // Of tables only: a view has other statements for these. The two that lose data last.
                                                    if gi == 0 {
                                                        ui.separator();
                                                        for (sk, label) in [(Script::Copy, "Script nhân bản bảng"), (Script::Rename, "Script đổi tên bảng"), (Script::Empty, "Script làm trống bảng"), (Script::Drop, "Script xoá bảng")] {
                                                            if ui.button(crate::i18n::t(label)).on_hover_text(crate::i18n::t("Mở trong tab truy vấn mới, chưa chạy")).clicked() {
                                                                actions.push(TreeAct::Script(id.clone(), db.clone(), o.clone(), sk));
                                                                ui.close();
                                                            }
                                                        }
                                                    }
                                                }
                                                ui.separator();
                                                if ui.button(crate::i18n::t("Nhập từ CSV / JSON / Excel…")).clicked() {
                                                    actions.push(TreeAct::Import(id.clone(), db.clone(), o.clone()));
                                                    ui.close();
                                                }
                                            });
                                        }
                                    });
                                }
                                if shown == 0 {
                                    ui.label(RichText::new(crate::i18n::t("Không có đối tượng")).size(12.0).color(p.fg3));
                                }
                            });
                            if db_short != db {
                                r.header_response.clone().on_hover_text(&db);
                            }
                            // Not loaded yet: the body asks for it once it shows (see above).
                            if r.header_response.clicked() && dn.is_some_and(|x| x.objects.is_none() && x.req.is_none()) {
                                actions.push(TreeAct::LoadObjects(id.clone(), db.clone()));
                            }
                            r.header_response.context_menu(|ui| {
                                if ui.button(crate::i18n::t("Truy vấn mới ở đây")).clicked() {
                                    actions.push(TreeAct::Query(id.clone(), Some(db.clone())));
                                    ui.close();
                                }
                                if ui.button(crate::i18n::t("Làm mới")).clicked() {
                                    actions.push(TreeAct::LoadObjects(id.clone(), db.clone()));
                                    ui.close();
                                }
                                if ui.button(crate::i18n::t("Sao chép tên")).clicked() {
                                    ui.ctx().copy_text(db.clone());
                                    ui.close();
                                }
                                if is_sql(kind) {
                                    ui.separator();
                                    if ui.button(crate::i18n::t("Sơ đồ ER")).clicked() {
                                        actions.push(TreeAct::Er(id.clone(), db.clone()));
                                        ui.close();
                                    }
                                    if ui.button(crate::i18n::t("So sánh schema…")).clicked() {
                                        actions.push(TreeAct::Compare(id.clone(), db.clone()));
                                        ui.close();
                                    }
                                    if ui.button(crate::i18n::t("Dump SQL (cấu trúc + dữ liệu)…")).clicked() {
                                        actions.push(TreeAct::Dump(id.clone(), db.clone(), true));
                                        ui.close();
                                    }
                                    if ui.button(crate::i18n::t("Dump SQL (chỉ cấu trúc)…")).clicked() {
                                        actions.push(TreeAct::Dump(id.clone(), db.clone(), false));
                                        ui.close();
                                    }
                                }
                            });
                        }
                    });
                // Coloured bar on the left and a green dot once connected, as in Strata.
                {
                    let r = head.header_response.rect;
                    let bar = egui::Rect::from_min_size(egui::pos2(r.left() - 4.0, r.top() + 3.0), egui::vec2(2.5, r.height() - 6.0));
                    let col = crate::dbx::env_color(&env).or_else(|| c["color"].as_str().and_then(|h| Color32::from_hex(h).ok())).unwrap_or_else(|| kind_color(kind));
                    ui.painter().rect_filled(bar, 1.0, col);
                    let mut right = ui.max_rect().right() - 10.0;
                    if node.is_some_and(|n| n.dbs.is_some()) {
                        ui.painter().circle_filled(egui::pos2(right, r.center().y), 3.5, Color32::from_rgb(0x22, 0xbf, 0x5c));
                        right -= 10.0;
                    }
                    crate::dbx::env_pill(ui.painter(), egui::pos2(right, r.center().y), &env);
                }
                if short != cname {
                    head.header_response.clone().on_hover_text(cname);
                }
                if head.header_response.clicked() && node.is_none_or(|n| n.dbs.is_none() && n.req.is_none()) {
                    actions.push(TreeAct::LoadDbs(id.clone()));
                }
                head.header_response.context_menu(|ui| {
                    if ui.button(crate::i18n::t("Truy vấn mới")).clicked() {
                        actions.push(TreeAct::Query(id.clone(), None));
                        ui.close();
                    }
                    if ui.button(crate::i18n::t("Làm mới")).clicked() {
                        actions.push(TreeAct::LoadDbs(id.clone()));
                        ui.close();
                    }
                    if ui.button(crate::i18n::t("Sao chép tên")).clicked() {
                        ui.ctx().copy_text(cname.to_string());
                        ui.close();
                    }
                    if ui.button(crate::i18n::t("Sửa kết nối")).clicked() {
                        actions.push(TreeAct::Edit(c.clone()));
                        ui.close();
                    }
                    if ui.button(crate::i18n::t("Nhân bản kết nối…")).on_hover_text(crate::i18n::t("Mở một kết nối mới với cùng thiết lập (trừ mật khẩu) để sửa rồi lưu")).clicked() {
                        actions.push(TreeAct::Dup(c.clone()));
                        ui.close();
                    }
                    ui.menu_button(crate::i18n::t("Môi trường"), |ui| {
                        let cur = crate::dbx::env_of(&id);
                        for (k, label) in crate::dbx::ENVS {
                            if ui.radio(cur == k, crate::i18n::t(label)).clicked() {
                                actions.push(TreeAct::SetEnv(id.clone(), k.to_string()));
                                ui.close();
                            }
                        }
                    });
                    if ui.button(crate::i18n::t("Đóng kết nối")).clicked() {
                        actions.push(TreeAct::Close(id.clone()));
                        ui.close();
                    }
                    ui.separator();
                    if ui.button(RichText::new(crate::i18n::t("Xoá kết nối…")).color(err_col(p))).clicked() {
                        actions.push(TreeAct::Delete(id.clone(), cname.to_string()));
                        ui.close();
                    }
                });
            }
            if self.conns.is_empty() && self.conns_req.is_none() {
                // After a failed load the list is unknown, not empty (the error is shown above).
                if self.error.is_some() {
                    return;
                }
                ui.label(RichText::new(crate::i18n::t("Chưa có kết nối nào.")).color(p.fg2));
            } else if searching && shown_conns == 0 {
                ui.add_space(6.0);
                ui.label(RichText::new(crate::i18n::t("Không có gì khớp.")).color(p.fg2));
                ui.label(RichText::new(crate::i18n::t("Chỉ tìm trong các database và bảng đã mở ra.")).size(12.0).color(p.fg3));
            }
        });
        let opened = new_conn || actions.iter().any(|a| !matches!(a, TreeAct::LoadDbs(_) | TreeAct::LoadObjects(..) | TreeAct::CancelDbs(_) | TreeAct::CancelObjects(..) | TreeAct::SetEnv(..) | TreeAct::Dump(..) | TreeAct::Close(_) | TreeAct::Delete(..)));
        for a in actions {
            match a {
                TreeAct::LoadDbs(id) => self.load_dbs(ctx, &id),
                TreeAct::LoadObjects(id, db) => self.load_objects(ctx, &id, &db),
                TreeAct::CancelDbs(id) => {
                    if let Some(n) = self.nodes.get_mut(&id) {
                        n.req = None;
                        n.error = Some(crate::i18n::t("Đã huỷ").to_string());
                    }
                }
                TreeAct::CancelObjects(id, db) => {
                    if let Some(d) = self.nodes.get_mut(&id).and_then(|n| n.db_nodes.get_mut(&db)) {
                        d.req = None;
                        d.error = Some(crate::i18n::t("Đã huỷ").to_string());
                    }
                }
                TreeAct::OpenTable(id, db, o) => self.open_table(ctx, &id, &db, &o),
                TreeAct::Structure(id, db, o) => {
                    self.open_table(ctx, &id, &db, &o);
                    if let Some(TabKind::Table { view, .. }) = self.tabs.get_mut(self.active).map(|t| &mut t.kind) {
                        // The structure was asked for when the table opened.
                        *view = TableView::Structure;
                    }
                }
                TreeAct::Script(id, db, o, kind) => self.script_to_editor(ctx, &id, &db, &o, kind),
                TreeAct::Cluster(id) => self.open_cluster(ctx, &id),
                TreeAct::Query(id, db) => self.new_query(&id, db),
                TreeAct::Edit(c) => self.start_form(ctx, form_from(&c)),
                TreeAct::Dup(c) => self.start_form(ctx, dup_form(&c)),
                TreeAct::SetEnv(id, env) => {
                    if let Err(e) = crate::dbx::set_env(&id, &env) {
                        kit::toast(ctx, kit::Kind::Error, e);
                    }
                }
                TreeAct::Er(id, db) => self.open_er(ctx, &id, &db),
                TreeAct::Compare(id, db) => self.open_compare(&id, &db),
                TreeAct::Import(id, db, o) => self.import_into(ctx, &id, &db, &o),
                TreeAct::Dump(id, db, data) => {
                    let path = format!("strata:/connections/{}/export?db={}&name=&data={data}", enc(&id), enc(&db));
                    if let Some(p) = start_export(ctx, &db, "sql", "GET", path, None) {
                        self.bg.push(p);
                    }
                }
                TreeAct::Close(id) => {
                    let _ = backend::post(ctx, &format!("strata:/connections/{}/close", enc(&id)), json!({}));
                    self.nodes.remove(&id);
                }
                TreeAct::Delete(id, name) => self.confirm_del = Some((id, name)),
            }
        }
        opened
    }

    /// Asks for what a script needs (columns, or the DDL); it opens in a new query tab when it comes.
    fn script_to_editor(&mut self, ctx: &egui::Context, conn: &str, db: &str, o: &Value, kind: Script) {
        let name = o["name"].as_str().unwrap_or("").to_string();
        let schema = o["schema"].as_str().filter(|s| !s.is_empty()).map(str::to_string);
        let engine = self.conn(conn).and_then(|c| c["kind"].as_str()).unwrap_or("").to_string();
        // These need nothing but the name.
        if matches!(kind, Script::Rename | Script::Empty | Script::Drop) {
            let text = script_text(kind, &engine, schema.as_deref(), &name, &Value::Null);
            self.open_sql(conn, Some(db.to_string()), text);
            return;
        }
        let q = format!("db={}&schema={}&name={}", enc(db), enc(schema.as_deref().unwrap_or("")), enc(&name));
        let what = if matches!(kind, Script::Create) { "ddl" } else { "describe" };
        let req = backend::get(ctx, &format!("strata:/connections/{}/{what}?{q}", enc(conn)));
        self.scripts.push(ScriptReq { kind, conn: conn.to_string(), db: db.to_string(), schema, name, engine, req });
    }

    /// A new query tab on `conn` with `sql` in the editor (not run).
    fn open_sql(&mut self, conn: &str, db: Option<String>, sql: String) {
        self.new_query(conn, db);
        if let Some(TabKind::Query { sql: s, .. }) = self.tabs.last_mut().map(|t| &mut t.kind) {
            *s = sql;
        }
    }

    /// Asks before a saved connection is removed (the profile only: no database is touched).
    fn confirm_delete_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some((id, name)) = self.confirm_del.clone() else { return };
        // Its tabs close with it (their query text is not kept): say so.
        let n_tabs = self.tabs.iter().filter(|t| t.conn == id).count();
        let mut answer = None;
        let m = egui::Modal::new(egui::Id::NULL.with("db-del-conn")).frame(egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18)).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.label(RichText::new(crate::i18n::t("Xoá kết nối?")).family(crate::theme::semibold()).size(16.0));
            ui.add_space(6.0);
            ui.add(egui::Label::new(RichText::new(crate::i18n::tf(format!("Xoá “{name}” khỏi danh sách kết nối? Dữ liệu trong database không bị đụng tới."))).color(p.fg2)).wrap());
            if n_tabs > 0 {
                ui.add_space(4.0);
                ui.add(egui::Label::new(RichText::new(crate::i18n::tf(format!("{n_tabs} tab đang mở của kết nối này sẽ đóng, kể cả nội dung truy vấn và thay đổi chưa lưu trong đó."))).color(kit::warn_text(p))).wrap());
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if kit::danger_btn(ui, p, "trash", crate::i18n::t("Xoá kết nối")).clicked() {
                    answer = Some(true);
                }
                if kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked() {
                    answer = Some(false);
                }
            });
        });
        if m.should_close() && answer.is_none() {
            answer = Some(false);
        }
        match answer {
            Some(true) => {
                self.confirm_del = None;
                self.del_reqs.push((name.clone(), backend::call(ctx, "DELETE", &format!("strata:/connections/{}", enc(&id)), None)));
                self.nodes.remove(&id);
                // Tab indices shift: a pending close question would point to another tab.
                self.close_ask = None;
                self.tabs.retain(|t| t.conn != id);
                self.active = self.active.min(self.tabs.len().saturating_sub(1));
                self.conns.retain(|c| c["id"] != id.as_str());
            }
            Some(false) => self.confirm_del = None,
            None => {}
        }
    }

    /// Closes tab `i` (its SQL is kept for Ctrl+Shift+T); the active tab stays the same one.
    fn close_tab(&mut self, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        let t = self.tabs.remove(i);
        if let Some(b) = closed_buffer(&t) {
            push_closed(&mut self.closed, b);
        }
        if self.active > i {
            self.active -= 1;
        }
        self.active = self.active.min(self.tabs.len().saturating_sub(1));
        // Not onto a tab that is in its own window (the main view would only point to it).
        if self.tabs.get(self.active).is_some_and(|t| t.popped.is_some()) {
            let popped: Vec<bool> = self.tabs.iter().map(|t| t.popped.is_some()).collect();
            if let Some(j) = step_shown(&popped, self.active, false) {
                self.active = j;
            }
        }
    }

    /// Ctrl+Shift+T: opens again the last closed query tab whose connection still exists.
    fn reopen_closed(&mut self, ctx: &egui::Context) {
        while let Some(b) = self.closed.pop() {
            if self.conn(&b.conn).is_some() {
                self.open_sql(&b.conn, b.db, b.sql);
                if let Some(t) = self.tabs.last_mut().filter(|_| !b.title.trim().is_empty()) {
                    t.title = b.title;
                }
                return;
            }
        }
        kit::toast(ctx, kit::Kind::Info, crate::i18n::t("Không có tab truy vấn nào vừa đóng để mở lại"));
    }

    /// Opens again the closed query tab `k` of `self.closed` (from the "recently closed" menu).
    fn reopen_at(&mut self, k: usize) {
        if k >= self.closed.len() {
            return;
        }
        let b = self.closed.remove(k);
        if self.conn(&b.conn).is_none() {
            return;
        }
        self.open_sql(&b.conn, b.db, b.sql);
        if let Some(t) = self.tabs.last_mut().filter(|_| !b.title.trim().is_empty()) {
            t.title = b.title;
        }
    }

    /// Asks before a tab with unsaved row edits is closed (they would be lost).
    fn close_ask_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(i) = self.close_ask else { return };
        let Some(t) = self.tabs.get(i).filter(|t| keeps_open(t)) else {
            // Saved or discarded meanwhile (or gone): nothing to ask.
            self.close_ask = None;
            return;
        };
        let (title, n) = (t.title.clone(), t.edit.unsaved());
        // An export goes on without its tab, unsaved edits do not: those are what to ask about.
        let doing = tab_running(t).filter(|k| *k != "export" || n == 0);
        let running = doing.is_some();
        let mut answer = None;
        let m = egui::Modal::new(egui::Id::NULL.with("db-close-tab")).frame(egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18)).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.label(RichText::new(match doing {
                Some("save") => crate::i18n::t("Đóng tab đang ghi dữ liệu?"),
                Some("export") => crate::i18n::t("Đóng tab đang xuất dữ liệu?"),
                Some(_) => crate::i18n::t("Đóng tab đang chạy lệnh?"),
                None => crate::i18n::t("Đóng tab còn thay đổi chưa lưu?"),
            }).family(crate::theme::semibold()).size(16.0));
            ui.add_space(6.0);
            let text = if doing == Some("save") {
                crate::i18n::tf(format!("“{title}” đang ghi vào bảng. Lệnh đã gửi vẫn chạy tới hết trên server, và kết quả hay lỗi sẽ không hiện ra."))
            } else if doing == Some("export") {
                crate::i18n::tf(format!("“{title}” đang xuất dữ liệu. File vẫn được ghi tiếp, nhưng nếu có lỗi thì sẽ không hiện ra."))
            } else if running {
                crate::i18n::tf(format!("“{title}” đang chạy. Câu lệnh đã gửi vẫn chạy tới hết trên server, các câu sau của script sẽ không chạy, và kết quả hay lỗi sẽ không hiện ra."))
            } else {
                crate::i18n::tf(format!("“{title}” có {n} thay đổi chưa lưu. Đóng tab sẽ bỏ các thay đổi này; bảng không bị đụng tới."))
            };
            ui.add(egui::Label::new(RichText::new(text).color(p.fg2)).wrap());
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if kit::danger_btn(ui, p, if running { "" } else { "trash" }, if running { crate::i18n::t("Vẫn đóng") } else { crate::i18n::t("Bỏ thay đổi và đóng") }).clicked() {
                    answer = Some(true);
                }
                if kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked() {
                    answer = Some(false);
                }
            });
        });
        if m.should_close() && answer.is_none() {
            answer = Some(false);
        }
        match answer {
            Some(true) => {
                self.close_ask = None;
                self.close_tab(i);
            }
            Some(false) => self.close_ask = None,
            None => {}
        }
    }

    fn tabs_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        // Ctrl+Shift+T before Ctrl+T, which would take it too (extra Shift is ignored there).
        // No tab shortcuts while the close question is open: they would move its tab index.
        let asking = self.close_ask.is_some();
        if !asking && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::T)) {
            self.reopen_closed(ctx);
        }
        self.close_ask_ui(ctx, p);
        if self.tabs.is_empty() {
            let first = self.conns.first().and_then(|c| c["id"].as_str()).map(str::to_string);
            let mut new_conn = false;
            let mut new_query = false;
            let mut reopen = false;
            // Every tab was closed in this run: a way back to the last query, as Ctrl+Shift+T.
            let can_reopen = !self.closed.is_empty();
            let keys_new = first.is_some() && !asking && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::T));
            welcome_ui(ui, p, |ui| {
                kit::centered_row(ui, |ui| {
                    new_conn = kit::primary_btn(ui, p, "plus", crate::i18n::t("Kết nối mới")).clicked();
                    new_query = first.is_some() && kit::btn(ui, p, "file", crate::i18n::t("Truy vấn mới")).on_hover_text("Ctrl+T").clicked();
                    reopen = can_reopen && kit::btn(ui, p, "history", crate::i18n::t("Mở lại tab vừa đóng")).on_hover_text("Ctrl+Shift+T").clicked();
                });
            });
            new_query |= keys_new;
            if new_conn {
                self.start_form(ctx, blank_form());
            }
            if new_query {
                if let Some(c) = first {
                    self.new_query(&c, None);
                }
            }
            if reopen {
                self.reopen_closed(ctx);
            }
            return;
        }
        let mut close = None;
        let mut dup: Option<usize> = None;
        let mut close_others: Option<usize> = None;
        let mut close_right: Option<usize> = None;
        // (tab, true = into its own window / false = back into the strip).
        let mut pop: Option<(usize, bool)> = None;
        let mut add_tab = false;
        let mut reopen = false;
        let can_reopen = !self.closed.is_empty();
        // The "recently closed" submenu: (index in `closed`, label, SQL on hover), newest first.
        let recent = closed_menu(&self.closed, |c| self.conn(c).is_some(), 10);
        let mut reopen_k: Option<usize> = None;
        // Ctrl+T new query tab (on the active tab's connection), Ctrl+W close, Ctrl+Tab next.
        let (new_tab, close_tab, next_tab, prev_tab) = if asking { (false, false, false, false) } else { ctx.input_mut(|i| {
            let ct = i.consume_key(egui::Modifiers::COMMAND, egui::Key::T);
            let cw = i.consume_key(egui::Modifiers::COMMAND, egui::Key::W);
            let prev = i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::Tab);
            let next = i.consume_key(egui::Modifiers::COMMAND, egui::Key::Tab);
            (ct, cw, next, prev)
        }) };
        let n_tabs = self.tabs.len();
        // Tabs in their own window are skipped (unless every tab is).
        if next_tab || prev_tab {
            let popped: Vec<bool> = self.tabs.iter().map(|t| t.popped.is_some()).collect();
            let from = self.active.min(n_tabs - 1);
            self.active = step_shown(&popped, from, next_tab).unwrap_or((from + if next_tab { 1 } else { n_tabs - 1 }) % n_tabs);
        }
        if new_tab {
            self.new_query_here();
            return;
        }
        if close_tab {
            close = Some(self.active.min(n_tabs - 1));
        }
        egui::Frame::new().fill(p.panel).inner_margin(egui::Margin::symmetric(8, 5)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::horizontal().id_salt("db-tabs").show(ui, |ui| {
                // A tab opened or picked elsewhere (the tree, Ctrl+Tab) may be past the edge.
                let seen_id = egui::Id::NULL.with("db-tab-seen");
                let now = (self.active, n_tabs);
                let moved = ui.data(|d| d.get_temp::<(usize, usize)>(seen_id)) != Some(now);
                if moved {
                    ui.data_mut(|d| d.insert_temp(seen_id, now));
                }
                line(ui, 28.0, |ui| {
                    for (i, t) in self.tabs.iter_mut().enumerate() {
                        let on = i == self.active;
                        let icon = match t.kind {
                            TabKind::Query { .. } => "⌨",
                            TabKind::Elastic(_) => "◉",
                            TabKind::Er(_) => "◇",
                            TabKind::Compare(_) => "⇄",
                            _ => "▦",
                        };
                        // A tab in its own window stays here, dimmed and marked ↗; a click shows its window.
                        // A long name (a query tab's, a schema-qualified table) is cut, whole on hover.
                        let short = kit::elide(ui, &t.title, 240.0, 14.0);
                        let cut = short != t.title;
                        let (label, col) = match t.popped {
                            Some(_) => (format!("{icon} {short} ↗"), p.fg3),
                            None => (format!("{icon} {short}"), if on { p.fg } else { p.fg2 }),
                        };
                        let b = ui.add(egui::Button::new(RichText::new(label).color(col)).fill(if on { p.bg } else { Color32::TRANSPARENT }).stroke(if on { egui::Stroke::new(1.0, p.border) } else { egui::Stroke::NONE }).min_size(egui::vec2(0.0, 26.0)));
                        if on && moved {
                            b.scroll_to_me(None);
                        }
                        let b = if t.popped.is_some() { b.on_hover_text(crate::i18n::t("Đang mở trong cửa sổ riêng: bấm để hiện cửa sổ đó")) } else { b };
                        // The connection's environment: a coloured line under the tab.
                        if let Some(c) = crate::dbx::env_color(&crate::dbx::env_of(&t.conn)) {
                            let r = b.rect;
                            ui.painter().line_segment([egui::pos2(r.left() + 4.0, r.bottom() - 1.0), egui::pos2(r.right() - 4.0, r.bottom() - 1.0)], egui::Stroke::new(2.0, c));
                        }
                        if b.clicked() {
                            self.active = i;
                            if let Some(n) = t.popped {
                                ctx.send_viewport_cmd_to(pop_viewport(n), egui::ViewportCommand::Focus);
                            }
                        }
                        if b.middle_clicked() {
                            close = Some(i);
                        }
                        let is_query = matches!(t.kind, TabKind::Query { .. });
                        let can_pop = can_pop_out(&t.kind);
                        let popped = t.popped.is_some();
                        let keys = crate::i18n::t("Chuột phải: đổi tên, nhân bản, đóng · Ctrl+T tab truy vấn mới · Ctrl+W đóng · Ctrl+Shift+T mở lại tab vừa đóng · Ctrl+Tab tab sau");
                        let tip = if cut { format!("{}\n{keys}", t.title) } else { keys.to_string() };
                        b.on_hover_text(tip).context_menu(|ui| {
                            if is_query {
                                ui.label(RichText::new(crate::i18n::t("Tên tab")).size(11.5).color(p.fg3));
                                let r = ui.add(egui::TextEdit::singleline(&mut t.title).align(egui::Align2::LEFT_CENTER).desired_width(220.0));
                                if r.lost_focus() && ui.input(|x| x.key_pressed(egui::Key::Enter)) {
                                    ui.close();
                                }
                                if ui.button(crate::i18n::t("Nhân bản tab")).clicked() {
                                    dup = Some(i);
                                    ui.close();
                                }
                                ui.separator();
                            }
                            if popped {
                                if ui.button(crate::i18n::t("Đưa về cửa sổ chính")).clicked() {
                                    pop = Some((i, false));
                                    ui.close();
                                }
                                ui.separator();
                            } else if can_pop {
                                if ui.button(crate::i18n::t("Mở trong cửa sổ riêng")).clicked() {
                                    pop = Some((i, true));
                                    ui.close();
                                }
                                ui.separator();
                            }
                            if ui.add(egui::Button::new(crate::i18n::t("Đóng tab")).shortcut_text("Ctrl+W")).clicked() {
                                close = Some(i);
                                ui.close();
                            }
                            if ui.button(crate::i18n::t("Đóng các tab khác")).on_hover_text(crate::i18n::t("Tab còn thay đổi chưa lưu, tab đang chạy lệnh và tab ở cửa sổ riêng vẫn mở")).clicked() {
                                close_others = Some(i);
                                ui.close();
                            }
                            if ui.add_enabled(i + 1 < n_tabs, egui::Button::new(crate::i18n::t("Đóng các tab bên phải"))).on_hover_text(crate::i18n::t("Tab còn thay đổi chưa lưu, tab đang chạy lệnh và tab ở cửa sổ riêng vẫn mở")).clicked() {
                                close_right = Some(i);
                                ui.close();
                            }
                            if ui.add_enabled(can_reopen, egui::Button::new(crate::i18n::t("Mở lại tab vừa đóng")).shortcut_text("Ctrl+Shift+T")).clicked() {
                                reopen = true;
                                ui.close();
                            }
                            if recent.len() > 1 {
                                ui.menu_button(crate::i18n::t("Tab đã đóng gần đây"), |ui| {
                                    for (k, label, sql) in &recent {
                                        if ui.button(label).on_hover_text(RichText::new(sql).monospace().size(12.0)).clicked() {
                                            reopen_k = Some(*k);
                                            ui.close();
                                        }
                                    }
                                });
                            }
                        });
                        if on && can_pop && !popped && kit::icon_btn(ui, p, "external", crate::i18n::t("Mở trong cửa sổ riêng")).clicked() {
                            pop = Some((i, true));
                        }
                        if on && kit::icon_btn(ui, p, "x", crate::i18n::t("Đóng tab (chuột giữa)")).clicked() {
                            close = Some(i);
                        }
                    }
                    add_tab = kit::icon_btn(ui, p, "plus", crate::i18n::t("Tab truy vấn mới (Ctrl+T)")).clicked();
                });
            });
        });
        if add_tab {
            self.new_query_here();
            return;
        }
        if reopen {
            self.reopen_closed(ctx);
            return;
        }
        if let Some(k) = reopen_k {
            self.reopen_at(k);
            return;
        }
        match pop {
            Some((i, true)) => {
                self.pop_out(i);
                return;
            }
            Some((i, false)) => {
                self.tabs[i].popped = None;
                self.active = i;
                return;
            }
            None => {}
        }
        if let Some(i) = dup {
            if let (TabKind::Query { db, sql, .. }, conn, title) = (&self.tabs[i].kind, self.tabs[i].conn.clone(), self.tabs[i].title.clone()) {
                let (db, sql) = (db.clone(), sql.clone());
                self.open_sql(&conn, db, sql);
                if let Some(t) = self.tabs.last_mut() {
                    t.title = format!("{title} (2)");
                }
            }
            return;
        }
        if let Some(i) = close_others {
            // Tabs with unsaved row edits, and tabs in their own window, stay open.
            let keep = self.tabs.remove(i);
            let (stay, gone): (Vec<Tab>, Vec<Tab>) = std::mem::take(&mut self.tabs).into_iter().partition(|t| keeps_open(t) || t.popped.is_some());
            for t in &gone {
                if let Some(b) = closed_buffer(t) {
                    push_closed(&mut self.closed, b);
                }
            }
            self.tabs = stay;
            self.tabs.insert(0, keep);
            self.active = 0;
            return;
        }
        if let Some(i) = close_right {
            // As "close the others": tabs with unsaved row edits or in their own window stay.
            let stay: Vec<bool> = self.tabs.iter().map(|t| keeps_open(t) || t.popped.is_some()).collect();
            let (gone, active) = close_right_plan(&stay, i, self.active);
            let mut kept = vec![];
            for (t, g) in std::mem::take(&mut self.tabs).into_iter().zip(gone) {
                if !g {
                    kept.push(t);
                } else if let Some(b) = closed_buffer(&t) {
                    push_closed(&mut self.closed, b);
                }
            }
            self.tabs = kept;
            self.active = active.min(self.tabs.len().saturating_sub(1));
            return;
        }
        if let Some(i) = close {
            // Unsaved row edits (from any way of closing: Ctrl+W, ×, middle click, the menu) ask first.
            // So does a script or a write still running: its answer would be lost.
            if keeps_open(&self.tabs[i]) {
                self.close_ask = Some(i);
            } else {
                self.close_tab(i);
            }
            return;
        }
        let i = self.active.min(self.tabs.len() - 1);
        if let Some(n) = self.tabs[i].popped {
            // The tab is in its own window: say so here, with ways to show it or bring it back.
            let title = self.tabs[i].title.clone();
            let mut back = false;
            kit::empty_state(ui, p, "external", crate::i18n::tf(format!("“{title}” đang mở trong cửa sổ riêng")), crate::i18n::t("Chạy truy vấn và sửa dữ liệu ngay trong cửa sổ đó. Đóng cửa sổ hoặc bấm Đưa về cửa sổ chính để tab quay lại đây."), |ui| {
                kit::centered_row(ui, |ui| {
                    if kit::primary_btn(ui, p, "external", crate::i18n::t("Hiện cửa sổ")).clicked() {
                        ctx.send_viewport_cmd_to(pop_viewport(n), egui::ViewportCommand::Focus);
                    }
                    back = kit::btn(ui, p, "", crate::i18n::t("Đưa về cửa sổ chính")).clicked();
                });
            });
            if back {
                self.tabs[i].popped = None;
            }
            return;
        }
        let conns = self.sql_conns();
        let out = tab_body(ui, p, ctx, &mut self.tabs[i], &conns);
        self.apply_tab_out(ctx, out);
    }

    /// The SQL connections, for the schema comparison: (id, name, kind).
    fn sql_conns(&self) -> Vec<(String, String, String)> {
        self.conns.iter().filter(|c| is_sql(c["kind"].as_str().unwrap_or(""))).map(|c| (c["id"].as_str().unwrap_or("").to_string(), c["name"].as_str().unwrap_or("").to_string(), c["kind"].as_str().unwrap_or("").to_string())).collect()
    }

    /// Does what a tab's body asked for (open an index as a table, SQL in a new tab).
    fn apply_tab_out(&mut self, ctx: &egui::Context, out: TabOut) {
        if let Some((conn, db, index)) = out.es_open {
            self.open_table(ctx, &conn, &db, &json!({ "name": index, "kind": "index" }));
        }
        if let Some((conn, db, sql)) = out.open_sql {
            self.open_sql(&conn, db, sql);
        }
        if let Some((conn, r)) = out.open_ref {
            self.open_ref(ctx, &conn, r);
        }
    }

    /// Moves tab `i` into its own window; the main view goes to the next tab still in the strip.
    fn pop_out(&mut self, i: usize) {
        if !self.tabs.get(i).is_some_and(|t| can_pop_out(&t.kind) && t.popped.is_none()) {
            return;
        }
        self.pop_seq += 1;
        self.tabs[i].popped = Some(self.pop_seq);
        let popped: Vec<bool> = self.tabs.iter().map(|t| t.popped.is_some()).collect();
        self.active = step_shown(&popped, i, true).unwrap_or(i);
    }

    fn open_er(&mut self, ctx: &egui::Context, conn: &str, db: &str) {
        if let Some(i) = self.tabs.iter().position(|t| t.conn == conn && matches!(&t.kind, TabKind::Er(v) if v.db == db)) {
            self.active = i;
            return;
        }
        let engine = self.conn(conn).and_then(|c| c["kind"].as_str()).unwrap_or("").to_string();
        self.tabs.push(Tab {
            conn: conn.to_string(),
            engine,
            nav: NavUi::default(),
            title: format!("ER · {db}"),
            kind: TabKind::Er(Box::new(ErView { conn: conn.to_string(), db: db.to_string(), all: vec![], filter: String::new(), shown: 0, req: Some(backend::get(ctx, &format!("strata:/connections/{}/er?db={}", enc(conn), enc(db)))), tables: 0, text: String::new(), tex: None, drawn: None, zoom: 1.0, fit: true, error: None })),
            error: None,
            edit: Edit::default(),
            job: None,
            note: None,
            guard: None,
            popped: None,
        });
        self.active = self.tabs.len() - 1;
    }

    fn open_compare(&mut self, conn: &str, db: &str) {
        let engine = self.conn(conn).and_then(|c| c["kind"].as_str()).unwrap_or("").to_string();
        self.tabs.push(Tab {
            conn: conn.to_string(),
            engine,
            nav: NavUi::default(),
            title: format!("{} · {db}", crate::i18n::t("So sánh")),
            kind: TabKind::Compare(Box::new(CompareView { src: (conn.to_string(), db.to_string()), dst: (conn.to_string(), String::new()), src_req: None, dst_req: None, src_tables: None, dst_tables: None, diffs: vec![], sql: String::new(), error: None, ran: None, src_dbs: DbPick::default(), dst_dbs: DbPick::default() })),
            error: None,
            edit: Edit::default(),
            job: None,
            note: None,
            guard: None,
            popped: None,
        });
        self.active = self.tabs.len() - 1;
    }

    /// Reads a CSV / JSON / Excel file and inserts its rows into a table (through `/changes`).
    fn import_into(&mut self, ctx: &egui::Context, conn: &str, db: &str, o: &Value) {
        // The table may be open already: a finished import would clear its unsaved edits, and a
        // save on its way would be dropped (its answer never read). Checked before the file is picked.
        self.open_table(ctx, conn, db, o);
        if let Some(t) = self.tabs.get(self.active).filter(|t| t.edit.count() > 0 || t.job.is_some() || t.guard.is_some()) {
            let why = if t.edit.count() > 0 { "Bảng đang có thay đổi chưa lưu: Lưu hoặc Bỏ thay đổi rồi nhập lại" } else { "Bảng đang lưu hoặc xuất: chờ xong rồi nhập lại" };
            kit::toast(ctx, kit::Kind::Info, crate::i18n::t(why));
            return;
        }
        let Some(path) = rfd::FileDialog::new().set_title(crate::i18n::t("Nhập dữ liệu")).add_filter("CSV / TSV / JSON / Excel", &["csv", "tsv", "txt", "json", "jsonl", "ndjson", "xlsx", "xls", "ods"]).pick_file() else { return };
        let sheet = match crate::dbx::read_file(&path) {
            Ok(s) => s,
            Err(e) => {
                kit::toast(ctx, kit::Kind::Error, format!("{}: {e}", crate::i18n::t("Không đọc được file")));
                return;
            }
        };
        let changes: Vec<Value> = sheet.rows.iter().map(|r| json!({ "op": "insert", "values": sheet.columns.iter().cloned().zip(r.iter().cloned()).collect::<serde_json::Map<String, Value>>() })).collect();
        if changes.is_empty() {
            kit::toast(ctx, kit::Kind::Info, crate::i18n::t("File không có dòng dữ liệu"));
            return;
        }
        let name = o["name"].as_str().unwrap_or("").to_string();
        let n = changes.len();
        let schema = o["schema"].as_str().map(str::to_string);
        if let Some(t) = self.tabs.get_mut(self.active) {
            let body = json!({ "table": table_ref(db, &schema, &name), "changes": changes });
            let what = format!("INSERT {n} {} {name} ← {}", crate::i18n::t("dòng vào"), path.display());
            post_write(ctx, conn, &mut t.job, &mut t.guard, "save", format!("strata:/connections/{}/changes", enc(conn)), body, what);
            t.note = Some((format!("{} {n} {}…", crate::i18n::t("Đang nhập"), crate::i18n::t("dòng")), false));
        }
    }

    fn form_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        let busy = self.form_req.is_some();
        let busy_kind = self.form_req.as_ref().map(|(s, _)| (*s, ()));
        let mut stop_test = false;
        let f = self.form.as_mut().unwrap();
        let mut save = false;
        let mut test = false;
        let mut cancel = false;
        // Scrolls in a short window: Save and Test sit under the fields and were cut off.
        egui::ScrollArea::vertical().id_salt("db-form-scroll").auto_shrink(false).show(ui, |ui| egui::Frame::new().inner_margin(20).show(ui, |ui| {
            ui.label(RichText::new(if f.raw["id"].as_str().unwrap_or("").is_empty() { crate::i18n::t("Kết nối mới") } else { crate::i18n::t("Sửa kết nối") }).family(crate::theme::semibold()).size(18.0));
            ui.add_space(8.0);
            // Fields shrink with a narrow view (labels take ~120 px) instead of running off it.
            let w = (ui.available_width() - 130.0).clamp(160.0, 340.0);
            let field = form_field;
            egui::Grid::new("db-form").num_columns(2).min_row_height(30.0).spacing([14.0, 8.0]).show(ui, |ui| {
                ui.spacing_mut().interact_size.y = 30.0;
                ui.label(crate::i18n::t("Tên"));
                ui.add(field(&mut f.name).desired_width(w));
                ui.end_row();
                ui.label(crate::i18n::t("Loại"));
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
                    ui.label(crate::i18n::t("Tệp"));
                    line(ui, 30.0, |ui| {
                        ui.add(field(&mut f.file).hint_text("D:\\data\\app.db").desired_width((w - 38.0).max(120.0)));
                        if kit::btn(ui, p, "folder", "").on_hover_text(crate::i18n::t("Chọn tệp…")).clicked() {
                            if let Some(path) = rfd::FileDialog::new().set_title(crate::i18n::t("Chọn tệp…")).add_filter("SQLite", &["db", "sqlite", "sqlite3", "db3"]).add_filter("*", &["*"]).pick_file() {
                                f.file = path.display().to_string();
                            }
                        }
                    });
                    ui.end_row();
                } else {
                    ui.label(crate::i18n::t("Máy chủ"));
                    ui.add(field(&mut f.host).desired_width(w));
                    ui.end_row();
                    ui.label(crate::i18n::t("Cổng"));
                    ui.add(field(&mut f.port).desired_width(90.0));
                    ui.end_row();
                    ui.label(crate::i18n::t("Người dùng"));
                    ui.add(field(&mut f.user).desired_width(w));
                    ui.end_row();
                    ui.label(crate::i18n::t("Mật khẩu"));
                    let saved = f.raw["has_password"].as_bool().unwrap_or(false);
                    ui.add(field(&mut f.password).password(true).hint_text(if saved { crate::i18n::t("đã lưu (để trống để giữ nguyên)") } else { "" }).desired_width(w));
                    ui.end_row();
                    ui.label(crate::i18n::t("Database"));
                    ui.add(field(&mut f.database).hint_text(crate::i18n::t("không bắt buộc")).desired_width(w));
                    ui.end_row();
                    ui.label(crate::i18n::t("TLS"));
                    ui.checkbox(&mut f.tls, crate::i18n::t("Dùng TLS/SSL"));
                    ui.end_row();
                }
                ui.label(crate::i18n::t("Nhóm"));
                ui.add(field(&mut f.group).hint_text(crate::i18n::t("không bắt buộc")).desired_width(w));
                ui.end_row();
                ui.label(crate::i18n::t("Môi trường"));
                ui.horizontal(|ui| {
                    for (k, label) in crate::dbx::ENVS {
                        let on = f.env == k;
                        // "None" has no colour of its own: the neutral tint, readable in both themes.
                        let (fill, fg, line) = match crate::dbx::env_color(k) {
                            Some(c) if on => (c, Color32::WHITE, c),
                            None if on => (p.bg3, p.fg, p.fg3),
                            _ => (Color32::TRANSPARENT, p.fg, p.border),
                        };
                        let b = egui::Button::new(RichText::new(crate::i18n::t(label)).color(fg)).fill(fill).stroke(egui::Stroke::new(1.0, line)).min_size(egui::vec2(0.0, 30.0));
                        if ui.add(b).clicked() {
                            f.env = k.to_string();
                        }
                    }
                });
                ui.end_row();
                if f.kind != "sqlite" {
                    ssh_rows(ui, p, f, w);
                }
            });
            if f.ssh && f.kind != "sqlite" {
                ui.add(egui::Label::new(RichText::new(crate::i18n::t("Khoá của máy chủ SSH (host key) không được kiểm tra: chỉ dùng trên mạng bạn tin cậy.")).size(12.0).color(p.fg3)).wrap());
            }
            if f.raw["url"].as_str().is_some_and(|u| !u.trim().is_empty()) || f.raw["options"].as_object().is_some_and(|o| !o.is_empty()) {
                ui.add(egui::Label::new(RichText::new(crate::i18n::t("URL và các tuỳ chọn khác giữ nguyên như đã đặt trong app Strata.")).size(12.0).color(p.fg3)).wrap());
            }
            ui.add_space(8.0);
            // A form that cannot work (no file, no host, a port that is not a port) is not sent:
            // a bad port used to be saved as 0 without a word.
            let problem = form_problem(f);
            if let Some(why) = problem {
                ui.label(RichText::new(crate::i18n::t(why)).size(12.5).color(kit::warn_text(p)));
                ui.add_space(4.0);
            }
            let ok = !busy && problem.is_none();
            let why_not = problem.map(crate::i18n::t).unwrap_or_else(|| crate::i18n::t("Đang chờ server trả lời"));
            ui.horizontal(|ui| {
                if ui.add_enabled(ok, |ui: &mut egui::Ui| kit::primary_btn(ui, p, "save", crate::i18n::t("Lưu"))).on_disabled_hover_text(why_not).clicked() && ok {
                    save = true;
                }
                if ui.add_enabled(ok, |ui: &mut egui::Ui| kit::btn(ui, p, "check", crate::i18n::t("Thử kết nối"))).on_disabled_hover_text(why_not).clicked() && ok {
                    test = true;
                }
                if kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked() {
                    cancel = true;
                }
                if let Some((saving, _)) = busy_kind {
                    kit::spinner(ui, 14.0, p.accent);
                    ui.label(RichText::new(if saving { crate::i18n::t("Đang lưu…") } else { crate::i18n::t("Đang kiểm tra kết nối…") }).color(p.fg2));
                    // A test only reads: stop waiting for it.
                    if !saving && ui.link(crate::i18n::t("Dừng kiểm tra")).clicked() {
                        stop_test = true;
                    }
                }
            });
            if let Some((t, failed)) = &f.test {
                ui.add(egui::Label::new(RichText::new(t).color(if *failed { err_col(p) } else { kit::ok_text(p) })).wrap());
            }
        }));
        if stop_test {
            self.form_req = None;
            f.test = Some((crate::i18n::t("Đã dừng kiểm tra").to_string(), true));
        }
        if cancel {
            self.form = None;
            // Only a test is dropped; a save goes on and reports when it is done.
            if self.form_req.as_ref().is_some_and(|(save, _)| !*save) {
                self.form_req = None;
            }
            return;
        }
        if save || test {
            let body = form_body(f);
            f.test = None;
            if save {
                self.save_env = Some(f.env.clone());
            }
            self.form_req = Some((save, if save { backend::post(ctx, "strata:/connections", body) } else { backend::post(ctx, "strata:/connections/test", body) }));
        }
    }
}

enum TreeAct {
    LoadDbs(String),
    LoadObjects(String, String),
    /// Stop waiting for a connection's databases / a database's objects.
    CancelDbs(String),
    CancelObjects(String, String),
    OpenTable(String, String, Value),
    /// Opens a table on its Structure view.
    Structure(String, String, Value),
    Script(String, String, Value, Script),
    Cluster(String),
    Query(String, Option<String>),
    Edit(Value),
    /// A new connection with the settings of this one.
    Dup(Value),
    SetEnv(String, String),
    Er(String, String),
    Compare(String, String),
    Import(String, String, Value),
    Dump(String, String, bool),
    Close(String),
    /// (id, name): asks first.
    Delete(String, String),
}

/// A script of a table put in a new query tab (from the tree's menu).
#[derive(Clone, Copy, PartialEq, Debug)]
enum Script {
    Select,
    Insert,
    /// UPDATE / DELETE templates keyed on the primary key (as written they change no row).
    Update,
    Delete,
    Create,
    /// The table and its rows under another name.
    Copy,
    Rename,
    /// Every row removed.
    Empty,
    Drop,
}

/// A script waiting for the columns (/describe) or the DDL (/ddl) it is made from.
struct ScriptReq {
    kind: Script,
    conn: String,
    db: String,
    schema: Option<String>,
    name: String,
    engine: String,
    req: Pending,
}

/// The text of a script from the /describe (SELECT, INSERT) or /ddl (CREATE) answer.
fn script_text(kind: Script, engine: &str, schema: Option<&str>, name: &str, v: &Value) -> String {
    let cols: Vec<(String, String)> = v["columns"].as_array().map(|a| a.iter().map(|c| (c["name"].as_str().unwrap_or("").to_string(), c["data_type"].as_str().unwrap_or("").to_string())).filter(|c| !c.0.is_empty()).collect()).unwrap_or_default();
    let pk: Vec<String> = v["columns"].as_array().into_iter().flatten().filter(|c| c["primary_key"].as_bool().unwrap_or(false)).filter_map(|c| c["name"].as_str().filter(|n| !n.is_empty()).map(str::to_string)).collect();
    match kind {
        Script::Update => crate::dbx::script_update(engine, schema, name, &cols, &pk),
        Script::Delete => crate::dbx::script_delete(engine, schema, name, &pk),
        Script::Select => crate::dbx::script_select(engine, schema, name, &cols.into_iter().map(|c| c.0).collect::<Vec<_>>()),
        Script::Insert => crate::dbx::script_insert(engine, schema, name, &cols),
        Script::Create => crate::dbx::script_ddl(v["ddl"].as_str().unwrap_or("")),
        Script::Copy => {
            let cols: Vec<(String, String)> = v["columns"].as_array().into_iter().flatten().map(|c| (c["name"].as_str().unwrap_or("").to_string(), c["extra"].as_str().unwrap_or("").to_string())).collect();
            crate::dbx::script_copy(engine, schema, name, &cols)
        }
        Script::Rename => crate::dbx::script_rename(engine, schema, name),
        Script::Empty => crate::dbx::script_empty(engine, schema, name),
        Script::Drop => crate::dbx::script_drop(engine, schema, name),
    }
}

/// The highlight behind the part of a name that matches the tree search.
fn hl_color(p: &Palette) -> Color32 {
    if p.dark {
        Color32::from_rgba_unmultiplied(0xe3, 0xb3, 0x41, 80)
    } else {
        Color32::from_rgba_unmultiplied(0xf5, 0xc5, 0x18, 120)
    }
}

/// Appends the text with the part matching the search highlighted.
fn hl_append(job: &mut egui::text::LayoutJob, text: &str, q: &str, fmt: egui::text::TextFormat, p: &Palette) {
    match crate::dbx::find_hit(text, q) {
        Some(h) => {
            let r = crate::dbx::byte_range(text, h);
            job.append(&text[..r.start], 0.0, fmt.clone());
            job.append(&text[r.clone()], 0.0, egui::text::TextFormat { background: hl_color(p), color: p.fg, ..fmt.clone() });
            job.append(&text[r.end..], 0.0, fmt);
        }
        None => job.append(text, 0.0, fmt),
    }
}

/// A tree row (as kit::tree_row) whose name shows the search match. A name too long for the row
/// is cut with "…" (it ran past the panel edge and hid the row count); true when it was cut.
fn hl_row(ui: &mut egui::Ui, p: &Palette, icon: &str, text: &str, extra: &str, q: &str, sel: bool) -> (egui::Response, bool) {
    let r = kit::tree_row(ui, p, icon, "", "", false, sel);
    let (font, xfont) = (egui::FontId::proportional(13.0), egui::FontId::proportional(11.5));
    let measure = |t: &str, f: &egui::FontId| ui.fonts_mut(|fs| fs.layout_no_wrap(t.to_string(), f.clone(), p.fg).size().x);
    let name_w = measure(text, &font);
    let extra_w = if extra.is_empty() { 0.0 } else { measure(extra, &xfont) };
    let (name_room, show_extra) = hl_room((r.rect.width() - 38.0).max(0.0), name_w, extra_w);
    let cut = name_w > name_room;
    let shown = if cut { kit::elide_with(text, name_room, |t| measure(t, &font)) } else { text.to_string() };
    let mut job = egui::text::LayoutJob::default();
    hl_append(&mut job, &shown, q, egui::text::TextFormat { font_id: font, color: p.fg, ..Default::default() }, p);
    let g = ui.painter().layout_job(job);
    let pos = egui::pos2(r.rect.left() + 32.0, r.rect.center().y - g.size().y / 2.0);
    let w = g.size().x;
    ui.painter().galley(pos, g, p.fg);
    if show_extra {
        ui.painter().text(egui::pos2(pos.x + w + 8.0, r.rect.center().y), egui::Align2::LEFT_CENTER, extra, xfont, p.fg3);
    }
    (r, cut)
}

/// Room for a tree row's name, and whether its grey count still shows: the count stays while the
/// name fits beside it or keeps at least 60 px, else the name gets the whole row.
fn hl_room(room: f32, name_w: f32, extra_w: f32) -> (f32, bool) {
    if extra_w <= 0.0 {
        return (room, false);
    }
    let with_extra = room - extra_w - 8.0;
    if name_w <= with_extra || with_extra >= 60.0 { (with_extra.max(0.0), true) } else { (room, false) }
}

/// A loading row of the tree: spinner, text and a Cancel link. True when Cancel is clicked.
fn tree_wait(ui: &mut egui::Ui, p: &Palette) -> bool {
    ui.horizontal(|ui| {
        ui.add_space(6.0);
        kit::spinner(ui, 12.0, p.accent);
        ui.label(RichText::new(crate::i18n::t("Đang tải…")).size(12.0).color(p.fg2));
        ui.link(RichText::new(crate::i18n::t("Huỷ")).size(12.0)).on_hover_text(crate::i18n::t("Ngừng chờ; bấm lại vào mục để tải lại")).clicked()
    })
    .inner
}

/// A long operation in the main area: kit's loading card, then a Cancel button when it can stop.
/// True when Cancel is clicked.
fn wait_ui(ui: &mut egui::Ui, p: &Palette, text: &str, cancel: Option<&str>) -> bool {
    kit::loading(ui, p, text);
    let mut stop = false;
    if let Some(tip) = cancel {
        ui.vertical_centered(|ui| {
            ui.add_space(8.0);
            stop = kit::btn(ui, p, "x", crate::i18n::t("Huỷ")).on_hover_text(tip).clicked();
        });
    }
    stop
}

fn form_from(c: &Value) -> Form {
    let s = |k: &str| c[k].as_str().unwrap_or("").to_string();
    let ssh = |k: &str| c["ssh"][k].as_str().unwrap_or("").to_string();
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
        ssh: c["ssh"]["enabled"].as_bool().unwrap_or(false),
        ssh_host: ssh("host"),
        ssh_port: c["ssh"]["port"].as_u64().filter(|p| *p > 0).map(|p| p.to_string()).unwrap_or_default(),
        ssh_user: ssh("user"),
        ssh_key: c["ssh"]["auth"] == "key",
        ssh_key_path: ssh("private_key_path"),
        ssh_secret: String::new(),
        group: s("group"),
        env: crate::dbx::env_of(&s("id")),
        test: None,
        start: Value::Null,
    }
}

/// The form of a new connection.
fn blank_form() -> Form {
    Form { kind: "mysql".into(), port: "3306".into(), host: "127.0.0.1".into(), ..Default::default() }
}

/// Everything the form would save, to compare with what it held when it was opened.
fn form_state(f: &Form) -> Value {
    json!([form_body(f), f.port, f.ssh_port, f.env])
}

/// Why a connection form cannot be saved or tested yet (a Vietnamese source text for `i18n::t`).
fn form_problem(f: &Form) -> Option<&'static str> {
    if f.kind == "sqlite" {
        return f.file.trim().is_empty().then_some("Nhập đường dẫn tệp SQLite");
    }
    // A profile made in Strata may connect by URL instead of host and port.
    let by_url = f.raw["url"].as_str().is_some_and(|u| !u.trim().is_empty());
    // Through a tunnel the host and port of the form are the ones used.
    if f.host.trim().is_empty() && (!by_url || f.ssh) {
        return Some("Nhập máy chủ");
    }
    let port = f.port.trim();
    // Empty: the engine's default port.
    if !port.is_empty() && !port.parse::<u16>().is_ok_and(|n| n > 0) {
        return Some("Cổng phải là số từ 1 đến 65535");
    }
    if f.ssh {
        let port = f.ssh_port.trim();
        if f.ssh_host.trim().is_empty() {
            return Some("Nhập máy chủ SSH");
        }
        if !port.is_empty() && !port.parse::<u16>().is_ok_and(|n| n > 0) {
            return Some("Cổng SSH phải từ 1 đến 65535");
        }
        if f.ssh_user.trim().is_empty() {
            return Some("Nhập người dùng SSH");
        }
        if f.ssh_key && f.ssh_key_path.trim().is_empty() {
            return Some("Chọn tệp khoá SSH");
        }
        // Also after a copy, which has no password of its own.
        if !f.ssh_key && f.ssh_secret.is_empty() && !ssh_saved(f) {
            return Some("Nhập mật khẩu SSH");
        }
    }
    None
}

/// The profile being edited already signs in to SSH the way chosen in the form. Its secret is never
/// sent here; one left empty in the form keeps it.
fn ssh_saved(f: &Form) -> bool {
    let s = &f.raw["ssh"];
    f.raw["id"].as_str().is_some_and(|id| !id.is_empty()) && s["host"].as_str().is_some_and(|h| !h.is_empty()) && (s["auth"] == "key") == f.ssh_key
}

/// A new connection form with the settings of `c` (SSH and options included): a copy, saved as a
/// new connection. The passwords are not copied; the profile only says one is stored.
fn dup_form(c: &Value) -> Form {
    let mut f = form_from(c);
    if let Some(o) = f.raw.as_object_mut() {
        for k in ["id", "has_password", "password", "open"] {
            o.remove(k);
        }
        if let Some(ssh) = o.get_mut("ssh").and_then(Value::as_object_mut) {
            ssh.remove("password");
            ssh.remove("passphrase");
        }
    }
    let name = f.name.trim().to_string();
    f.name = crate::i18n::tf(format!("{name} (bản sao)"));
    f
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
    // A profile that never had a tunnel stays without one.
    if f.ssh || v["ssh"].is_object() || !f.ssh_host.trim().is_empty() {
        let mut s = v["ssh"].as_object().cloned().unwrap_or_default();
        s.insert("enabled".into(), json!(f.ssh));
        s.insert("host".into(), json!(f.ssh_host.trim()));
        s.insert("port".into(), json!(f.ssh_port.trim().parse::<u16>().unwrap_or(0)));
        s.insert("user".into(), json!(f.ssh_user.trim()));
        s.insert("auth".into(), json!(if f.ssh_key { "key" } else { "password" }));
        let path = f.ssh_key_path.trim();
        s.insert("private_key_path".into(), if path.is_empty() { Value::Null } else { json!(path) });
        // Left out when not typed: the engine then keeps the stored one, while "" would replace it.
        s.remove("password");
        s.remove("passphrase");
        if !f.ssh_secret.is_empty() {
            s.insert(if f.ssh_key { "passphrase" } else { "password" }.into(), json!(f.ssh_secret));
        }
        v["ssh"] = Value::Object(s);
    }
    v
}

/// A one-line text box of the connection form and the find bar.
fn form_field(text: &mut String) -> egui::TextEdit<'_> {
    egui::TextEdit::singleline(text).align(egui::Align2::LEFT_CENTER).min_size(egui::vec2(0.0, 30.0))
}

/// The SSH tunnel rows of the connection form's grid: a tick, and the rest once it is on.
fn ssh_rows(ui: &mut egui::Ui, p: &Palette, f: &mut Form, w: f32) {
    ui.label("SSH tunnel");
    ui.checkbox(&mut f.ssh, crate::i18n::t("Kết nối qua máy chủ SSH"));
    ui.end_row();
    if !f.ssh {
        return;
    }
    ui.label(crate::i18n::t("Máy chủ SSH"));
    ui.add(form_field(&mut f.ssh_host).desired_width(w));
    ui.end_row();
    ui.label(crate::i18n::t("Cổng SSH"));
    ui.add(form_field(&mut f.ssh_port).hint_text("22").desired_width(90.0));
    ui.end_row();
    ui.label(crate::i18n::t("Người dùng SSH"));
    ui.add(form_field(&mut f.ssh_user).desired_width(w));
    ui.end_row();
    ui.label(crate::i18n::t("Đăng nhập SSH"));
    // What was typed for one way is not sent as the secret of the other.
    if kit::seg(ui, p, &mut f.ssh_key, &[(false, crate::i18n::t("Mật khẩu")), (true, crate::i18n::t("Tệp khoá"))]) {
        f.ssh_secret.clear();
    }
    ui.end_row();
    if f.ssh_key {
        ui.label(crate::i18n::t("Tệp khoá"));
        line(ui, 30.0, |ui| {
            ui.add(form_field(&mut f.ssh_key_path).hint_text("C:\\Users\\me\\.ssh\\id_ed25519").desired_width((w - 38.0).max(120.0)));
            if kit::btn(ui, p, "folder", "").on_hover_text(crate::i18n::t("Chọn file khoá…")).clicked() {
                let mut d = rfd::FileDialog::new().set_title(crate::i18n::t("Chọn file khoá…"));
                // ssh keeps its keys there.
                if let Some(dir) = std::env::var_os("USERPROFILE").map(|h| std::path::PathBuf::from(h).join(".ssh")).filter(|d| d.is_dir()) {
                    d = d.set_directory(dir);
                }
                if let Some(path) = d.pick_file() {
                    f.ssh_key_path = path.display().to_string();
                }
            }
        });
        ui.end_row();
    }
    ui.label(if f.ssh_key { "Passphrase" } else { crate::i18n::t("Mật khẩu SSH") });
    // Whether a key has a stored passphrase is not known.
    let hint = match (ssh_saved(f), f.ssh_key) {
        (true, false) => crate::i18n::t("đã lưu (để trống để giữ nguyên)"),
        (true, true) => crate::i18n::t("để trống: giữ passphrase đã lưu, nếu có"),
        (false, true) => crate::i18n::t("không bắt buộc"),
        (false, false) => "",
    };
    ui.add(form_field(&mut f.ssh_secret).password(true).hint_text(hint).desired_width(w));
    ui.end_row();
}

fn table_ref(db: &str, schema: &Option<String>, name: &str) -> Value {
    json!({ "database": db, "schema": schema, "name": name })
}

fn load_data(ctx: &egui::Context, t: &mut Tab) {
    let conn = t.conn.clone();
    if let TabKind::Table { db, schema, name, page, page_size, filter, sort, data_req, .. } = &mut t.kind {
        let sort: Vec<Value> = sort.iter().map(|(c, d)| json!({ "column": c, "desc": d })).collect::<Vec<_>>();
        *data_req = Some(backend::post(
            ctx,
            &format!("strata:/connections/{}/data", enc(&conn)),
            json!({ "table": table_ref(db, schema, name), "page": page, "page_size": page_size, "sort": sort, "filter": filter, "count": true }),
        ));
    }
    t.error = None;
}

/// Draws a table tab; returns SQL to open in a new query tab, (database, text), and the row of
/// another table to open (a foreign key followed).
fn table_tab_ui(ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, t: &mut Tab) -> (Option<(String, String)>, Option<RefOpen>) {
    let mut open_sql = None;
    let mut open_ref = None;
    let mut reload = false;
    let conn = t.conn.clone();
    if let Some((kind, v)) = job_poll(t) {
        match kind {
            "save" => {
                let sent = t.edit.count();
                match save_short(&t.engine, v["affected"].as_u64(), sent) {
                    Some(n) => {
                        // What was sent is committed, but some rows were not there any more. Which
                        // ones is not known: the changes stay (writing one again does no harm), but
                        // not the new rows, which a second save would add twice.
                        t.edit.inserts.clear();
                        t.edit.editing = None;
                        t.edit.partial = t.edit.count() > 0;
                        t.note = Some((crate::i18n::tf(format!("Chỉ {n}/{sent} thay đổi được ghi: có dòng không còn khớp khoá (đã bị sửa hoặc xoá ở nơi khác). Các dòng sửa và xoá được giữ lại để bạn kiểm tra; Bỏ thay đổi để tải lại bảng.")), true));
                        if t.edit.count() == 0 {
                            load_data(ctx, t);
                        }
                    }
                    None => {
                        t.note = Some((crate::i18n::tf(format!("Đã lưu — {} dòng bị ảnh hưởng", v["affected"])), false));
                        t.edit.clear();
                        load_data(ctx, t);
                    }
                }
            }
            "preview" => t.edit.preview = Some(v["statements"].as_array().map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect()).unwrap_or_default()),
            _ => {}
        }
    }
    let busy = t.job.is_some();
    let (edit, note, job, nav, guard) = (&mut t.edit, &mut t.note, &mut t.job, &mut t.nav, &mut t.guard);
    let engine = t.engine.clone();
    let sql_engine = is_sql(&engine);
    let TabKind::Table { db, schema, name, view, page, page_size, filter, sort, data, data_req, structure, structure_req, ddl, ddl_req } = &mut t.kind else { return (None, None) };
    // The page shown before this frame: a reload that would drop unsaved edits goes back to it.
    let (page_before, size_before) = (*page, *page_size);
    let mut fetch = None;
    line(ui, 32.0, |ui| {
        // A long name is cut so the view switch stays on screen; whole on hover.
        let full = format!("{db} › {name}");
        let short = fit_text(ui, &full, (ui.available_width() - 290.0).max(90.0), &egui::FontId::new(15.0, crate::theme::semibold()));
        let r = ui.add(egui::Label::new(RichText::new(&short).family(crate::theme::semibold()).size(15.0)).wrap_mode(egui::TextWrapMode::Extend));
        if short != full {
            r.on_hover_text(&full);
        }
        ui.add_space(10.0);
        let before = *view;
        kit::tabs(ui, p, view, &[(TableView::Data, crate::i18n::t("Dữ liệu")), (TableView::Structure, crate::i18n::t("Cấu trúc")), (TableView::Ddl, "DDL")]);
        let q = format!("db={}&schema={}&name={}", enc(db), enc(schema.as_deref().unwrap_or("")), enc(name));
        if *view != before {
            if *view == TableView::Structure && structure.is_none() {
                *structure_req = Some(backend::get(ctx, &format!("strata:/connections/{}/describe?{q}", enc(&conn))));
            }
            if *view == TableView::Ddl && ddl.is_none() {
                *ddl_req = Some(backend::get(ctx, &format!("strata:/connections/{}/ddl?{q}", enc(&conn))));
            }
        }
        // Structure and DDL were read once per tab: after an ALTER they stayed out of date.
        if *view != TableView::Data {
            let waiting = if *view == TableView::Structure { structure_req.is_some() } else { ddl_req.is_some() };
            if waiting {
                kit::spinner(ui, 14.0, p.accent);
            } else if kit::icon_btn(ui, p, "refresh", crate::i18n::t("Làm mới (F5)")).clicked() || ui.input(|i| i.key_pressed(egui::Key::F5)) {
                fetch = Some(*view);
            }
        }
    });
    if let Some(v) = fetch {
        let structural = v == TableView::Structure;
        let what = if structural { "describe" } else { "ddl" };
        let r = backend::get(ctx, &format!("strata:/connections/{}/{what}?db={}&schema={}&name={}", enc(&conn), enc(db), enc(schema.as_deref().unwrap_or("")), enc(name)));
        if structural {
            *structure_req = Some(r);
        } else {
            *ddl_req = Some(r);
        }
    }
    ui.add_space(4.0);
    match *view {
        TableView::Data => {
            // Test switch DEVSUITE_NATIVE_DB_EDIT=mark|preview|save: makes sample edits once the data is in.
            static DEMO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if let (Ok(mode), Some(d), true) = (std::env::var("DEVSUITE_NATIVE_DB_EDIT"), data.as_ref(), structure.is_some()) {
                if !DEMO.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    let n = d["result"]["columns"].as_array().map_or(0, Vec::len);
                    edit.cells.insert((0, 1), json!("Nguyễn Văn A (đã sửa)"));
                    edit.cells.insert((1, 3), json!("Hải Phòng"));
                    if mode != "save" {
                        edit.deletes.insert(2);
                    }
                    let mut r = vec![None; n];
                    r[1] = Some(json!("Khách mới"));
                    r[2] = Some(json!("new@example.test"));
                    r[3] = Some(json!("Vũng Tàu"));
                    edit.inserts.push(r);
                    let pk = pk_of(data.as_ref(), structure.as_ref());
                    let body = json!({ "table": table_ref(db, schema, name), "changes": build_changes(&d["result"], &pk, edit) });
                    match mode.as_str() {
                        m if m.starts_with("export=") => {
                            let fmt = &m[7..];
                            let q = format!("db={}&schema={}&name={}&format={fmt}&filter=", enc(db), enc(schema.as_deref().unwrap_or("")), enc(name));
                            *job = start_export(ctx, name, fmt, "GET", format!("strata:/connections/{}/export?{q}", enc(&conn)), None).map(|p| ("export", p));
                        }
                        "save" => *job = Some(("save", backend::post(ctx, &format!("strata:/connections/{}/changes", enc(&conn)), body))),
                        "preview" => *job = Some(("preview", backend::post(ctx, &format!("strata:/connections/{}/changes/preview", enc(&conn)), body))),
                        _ => {}
                    }
                }
            }
            // Ctrl+S while typing in a cell: what was typed is part of the save (it was left out, and
            // then dropped by the answer).
            if edit.editing.is_some() && !busy && ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::S)) {
                if let Some(d) = data.as_ref() {
                    if commit_typing(edit, &d["result"]) {
                        bin_toast(ctx);
                    }
                }
            }
            let pending = edit.count();
            // With the cell being typed in: filters and sorts wait for it too (see the reload below).
            let held = edit.unsaved();
            // A page is loading (the one shown is the previous one).
            let loading = data_req.is_some();
            let saving = job.as_ref().is_some_and(|(k, _)| *k == "save");
            let mut pk = usable_pk(pk_of(data.as_ref(), structure.as_ref()), data.as_ref());
            let pk_known = !pk.is_empty() || structure.is_some();
            let pk_bin = data.as_ref().is_some_and(|d| bin_pk(&pk, &d["result"]));
            if pk_bin {
                pk.clear();
            }
            let col_list: Vec<(String, String)> = data
                .as_ref()
                .and_then(|d| d["result"]["columns"].as_array())
                .map(|a| a.iter().map(|c| (c["name"].as_str().unwrap_or("").to_string(), c["type_name"].as_str().unwrap_or("").to_string())).collect())
                .unwrap_or_default();
            let ncols = col_list.len();
            let sql = is_sql(&engine);
            let n_filters = nav.conds.iter().filter(|c| c.on).count();
            let where_id = egui::Id::NULL.with(("db-where", conn.as_str(), name.as_str()));
            // Toolbar (Navicat's data toolbar): filter, sort, add row, export, then pending edits.
            // Wraps when narrow, so Save and the pending count are never cut off.
            tool_row(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let flabel = if filter.trim().is_empty() { crate::i18n::t("Lọc").to_string() } else { crate::i18n::tf(format!("Lọc ({})", n_filters.max(1))) };
                if toggle_btn(ui, p, "filter", &flabel, nav.show_filter).on_hover_text(crate::i18n::t("Trình lọc (Ctrl+F)")).clicked() || ui.input(|i| i.modifiers.command && !i.modifiers.shift && i.key_pressed(egui::Key::F)) {
                    nav.show_filter = !nav.show_filter;
                    if nav.show_filter && nav.conds.is_empty() && !filter.trim().is_empty() {
                        nav.raw = true;
                    }
                    if nav.show_filter && (nav.raw || !sql) {
                        ui.ctx().memory_mut(|m| m.request_focus(where_id));
                    }
                }
                let slabel = if sort.is_empty() { crate::i18n::t("Sắp xếp").to_string() } else { crate::i18n::tf(format!("Sắp xếp ({})", sort.len())) };
                if toggle_btn(ui, p, "collapse", &slabel, nav.show_sort).on_hover_text(crate::i18n::t("Sắp xếp theo nhiều cột")).clicked() {
                    nav.show_sort = !nav.show_sort;
                    if nav.show_sort {
                        nav.sorts = sort.clone();
                    }
                }
                let w = text_w(ui, crate::i18n::t("Thêm dòng"), &egui::FontId::proportional(13.0)) + 50.0;
                sep_for(ui, p, w);
                if gated(ui, ncols > 0 && !busy && !loading, crate::i18n::t("Thêm dòng"), |ui| kit::flat_btn(ui, p, "plus", crate::i18n::t("Thêm dòng"))).on_hover_text(crate::i18n::t("Thêm dòng mới")).on_disabled_hover_text(crate::i18n::t("Chờ tải xong trang dữ liệu")).clicked() && !loading {
                    edit.inserts.push(vec![None; ncols]);
                    edit.added = true;
                }
                let w = text_w(ui, crate::i18n::t("Xuất"), &egui::FontId::proportional(13.0)) + 46.0;
                wrap_for(ui, w);
                ui.add_enabled_ui(!busy, |ui| {
                    let b = kit::flat_btn(ui, p, "export", crate::i18n::t("Xuất"));
                    egui::Popup::menu(&b).show(|ui| {
                        ui.label(RichText::new(if filter.trim().is_empty() { crate::i18n::t("Cả bảng") } else { crate::i18n::t("Các dòng khớp bộ lọc") }).size(11.5).color(p.fg3));
                        for (label, fmt, ext) in EXPORTS {
                            if ui.button(label).clicked() {
                                ui.close();
                                let q = format!("db={}&schema={}&name={}&format={fmt}&filter={}", enc(db), enc(schema.as_deref().unwrap_or("")), enc(name), enc(filter.trim()));
                                if let Some(pend) = start_export(ctx, name, ext, "GET", format!("strata:/connections/{}/export?{q}", enc(&conn)), None) {
                                    *job = Some(("export", pend));
                                }
                            }
                        }
                    });
                });
                // The page as a statement to adapt: the same filter, sort and page, nothing runs.
                if sql && kit::flat_btn(ui, p, "code", "SQL").on_hover_text(crate::i18n::t("Mở câu SELECT của trang đang xem (lọc, sắp xếp, trang) trong tab truy vấn mới; chưa chạy")).clicked() {
                    open_sql = Some((db.clone(), view_select_sql(&engine, schema.as_deref(), name, filter, sort, *page, *page_size)));
                }
                if pk.is_empty() && pk_known && ncols > 0 {
                    let why = if pk_bin { crate::i18n::t("Khoá chính là dữ liệu nhị phân: chỉ thêm được dòng, không sửa được") } else { crate::i18n::t("Không có khoá chính: chỉ thêm được dòng, không sửa được") };
                    note_label(ui, p, why, false);
                }
                if pending > 0 {
                    let w = text_w(ui, &crate::i18n::tf(format!("{pending} thay đổi chưa lưu")), &egui::FontId::new(13.0, crate::theme::semibold()));
                    sep_for(ui, p, w);
                    ui.add(egui::Label::new(RichText::new(crate::i18n::tf(format!("{pending} thay đổi chưa lưu"))).family(crate::theme::semibold()).color(kit::warn_text(p))).wrap_mode(egui::TextWrapMode::Extend));
                    let body = data.as_ref().map(|d| json!({ "table": table_ref(db, schema, name), "changes": build_changes(&d["result"], &pk, edit) }));
                    if gated(ui, !busy, crate::i18n::t("Xem SQL"), |ui| kit::btn(ui, p, "", crate::i18n::t("Xem SQL"))).clicked() && !busy {
                        if let Some(b) = body.clone() {
                            *job = Some(("preview", backend::post(ctx, &format!("strata:/connections/{}/changes/preview", enc(&conn)), b)));
                        }
                    }
                    if gated(ui, !busy, crate::i18n::t("Lưu"), |ui| kit::primary_btn(ui, p, "save", crate::i18n::t("Lưu"))).on_hover_text("Ctrl+S").clicked() && !busy || (ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::S)) && !busy) {
                        if let Some(b) = body {
                            post_write(ctx, &conn, job, guard, "save", format!("strata:/connections/{}/changes", enc(&conn)), b, format!("{} {name}", crate::i18n::t("Lưu thay đổi vào bảng")));
                        }
                    }
                    if gated(ui, !busy, crate::i18n::t("Bỏ thay đổi"), |ui| kit::btn(ui, p, "", crate::i18n::t("Bỏ thay đổi"))).clicked() && !busy {
                        edit.clear();
                        // After a save that was only partly written, the rows shown are out of date.
                        if note.take().is_some_and(|(_, bad)| bad) {
                            reload = true;
                        }
                    }
                }
                if let Some((kind, _)) = job.as_ref() {
                    kit::spinner(ui, 14.0, p.accent);
                    let what = match *kind {
                        "export" => crate::i18n::t("Đang xuất…"),
                        "save" => crate::i18n::t("Đang lưu…"),
                        _ => crate::i18n::t("Đang tạo SQL…"),
                    };
                    ui.label(RichText::new(what).size(12.0).color(p.fg2));
                    // Only the preview (a read) can be left; a save or a file being written goes on.
                    if *kind == "preview" && kit::icon_btn(ui, p, "x", crate::i18n::t("Ngừng chờ")).clicked() {
                        *job = None;
                    }
                }
                if let Some((m, e)) = note.as_ref() {
                    note_label(ui, p, m, *e);
                }
            });
            // Filter Wizard
            if nav.show_filter {
                let mut apply = false;
                let mut clear = false;
                egui::Frame::new().fill(p.bg2).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().interact_size.y = 30.0;
                    if nav.raw || !sql {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("WHERE").monospace().color(p.accent));
                            let mut text = nav.draft.clone().unwrap_or_else(|| filter.clone());
                            let r = ui.add(egui::TextEdit::singleline(&mut text).align(egui::Align2::LEFT_CENTER).id(where_id).hint_text("id > 10 AND status = 'active'").font(egui::TextStyle::Monospace).desired_width((ui.available_width() - 10.0).max(80.0)).min_size(egui::vec2(0.0, 30.0)));
                            if r.changed() {
                                nav.draft = Some(text);
                            }
                            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                apply = true;
                            }
                        });
                    } else {
                        if nav.conds.is_empty() {
                            ui.label(RichText::new(crate::i18n::t("Chưa có điều kiện. Thêm một điều kiện, hoặc bấm chuột phải vào ô → Lọc.")).size(12.0).color(p.fg3));
                        }
                        let mut remove = None;
                        for (k, c) in nav.conds.iter_mut().enumerate() {
                            tool_row(ui, |ui| {
                                ui.checkbox(&mut c.on, "");
                                if k == 0 {
                                    word_box(ui, p, 68.0, "WHERE");
                                } else {
                                    egui::ComboBox::from_id_salt(("f-join", k)).width(68.0).selected_text(if c.or { "OR" } else { "AND" }).show_ui(ui, |ui| {
                                        ui.selectable_value(&mut c.or, false, "AND");
                                        ui.selectable_value(&mut c.or, true, "OR");
                                    });
                                }
                                egui::ComboBox::from_id_salt(("f-col", k)).width(170.0).selected_text(if c.col.is_empty() { crate::i18n::t("<cột>") } else { c.col.as_str() }).height(360.0).show_ui(ui, |ui| {
                                    for (n, ty) in &col_list {
                                        ui.selectable_value(&mut c.col, n.clone(), n).on_hover_text(ty);
                                    }
                                });
                                egui::ComboBox::from_id_salt(("f-op", k)).width(120.0).selected_text(crate::i18n::t(OPS[c.op].0)).height(420.0).show_ui(ui, |ui| {
                                    for (i, (label, _)) in OPS.iter().enumerate() {
                                        ui.selectable_value(&mut c.op, i, crate::i18n::t(label));
                                    }
                                });
                                let n = OPS[c.op].1;
                                let hint = if c.op >= 16 { "a, b, c" } else { crate::i18n::t("giá trị") };
                                if n >= 1 {
                                    let r = ui.add(egui::TextEdit::singleline(&mut c.a).align(egui::Align2::LEFT_CENTER).hint_text(hint).desired_width(if n == 2 { 120.0 } else { 240.0 }).min_size(egui::vec2(0.0, 30.0)));
                                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                        apply = true;
                                    }
                                }
                                if n == 2 {
                                    ui.label(RichText::new(crate::i18n::t("và")).color(p.fg3));
                                    let r = ui.add(egui::TextEdit::singleline(&mut c.b).align(egui::Align2::LEFT_CENTER).hint_text(crate::i18n::t("giá trị")).desired_width(120.0).min_size(egui::vec2(0.0, 30.0)));
                                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                        apply = true;
                                    }
                                }
                                if kit::icon_btn(ui, p, "x", crate::i18n::t("Bỏ điều kiện")).clicked() {
                                    remove = Some(k);
                                }
                            });
                        }
                        if let Some(k) = remove {
                            nav.conds.remove(k);
                        }
                    }
                    ui.add_space(2.0);
                    tool_row(ui, |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if sql && !nav.raw && kit::flat_btn(ui, p, "plus", crate::i18n::t("Thêm điều kiện")).clicked() {
                            nav.conds.push(Cond { on: true, col: col_list.first().map(|c| c.0.clone()).unwrap_or_default(), ..Default::default() });
                        }
                        if kit::btn(ui, p, "check", crate::i18n::t("Áp dụng")).on_hover_text("Ctrl+R / Enter").clicked() || ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::R)) {
                            apply = true;
                        }
                        if kit::btn(ui, p, "x", crate::i18n::t("Xoá hết")).clicked() {
                            clear = true;
                        }
                        if sql {
                            let mut raw = nav.raw;
                            if ui.checkbox(&mut raw, crate::i18n::t("Sửa dạng SQL")).changed() {
                                if raw && !nav.conds.is_empty() {
                                    nav.draft = Some(build_where(&engine, &nav.conds));
                                }
                                nav.raw = raw;
                            }
                        }
                    });
                    if sql && !nav.raw {
                        let w = build_where(&engine, &nav.conds);
                        if !w.is_empty() {
                            // A line of its own, cut at the panel's edge; the whole clause on hover.
                            let full = format!("WHERE {w}");
                            ui.add(egui::Label::new(RichText::new(&full).monospace().size(11.5).color(p.fg2)).truncate()).on_hover_text(full);
                        }
                    }
                });
                if clear {
                    nav.conds.clear();
                    nav.draft = Some(String::new());
                    apply = true;
                }
                if apply && held > 0 {
                    kit::toast(ctx, kit::Kind::Info, crate::i18n::t("Còn thay đổi chưa lưu: Lưu hoặc Bỏ thay đổi trước khi lọc hay sắp xếp"));
                } else if apply {
                    let typed = nav.draft.take();
                    if sql && !nav.raw {
                        *filter = build_where(&engine, &nav.conds);
                        nav.typed = false;
                    } else if let Some(w) = typed {
                        *filter = w;
                        nav.typed = true;
                    }
                    *page = 0;
                    reload = true;
                }
            }
            // Sort builder
            if nav.show_sort {
                let mut apply = false;
                egui::Frame::new().fill(p.bg2).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().interact_size.y = 30.0;
                    let mut remove = None;
                    let n = nav.sorts.len();
                    let mut swap = None;
                    for (k, (col, desc)) in nav.sorts.iter_mut().enumerate() {
                        line(ui, 30.0, |ui| {
                            word_box(ui, p, 68.0, if k == 0 { "ORDER BY" } else { crate::i18n::t("rồi") });
                            egui::ComboBox::from_id_salt(("s-col", k)).width(170.0).selected_text(col.as_str()).height(360.0).show_ui(ui, |ui| {
                                for (c, _) in &col_list {
                                    ui.selectable_value(col, c.clone(), c);
                                }
                            });
                            egui::ComboBox::from_id_salt(("s-dir", k)).width(80.0).selected_text(if *desc { "DESC" } else { "ASC" }).show_ui(ui, |ui| {
                                ui.selectable_value(desc, false, "ASC");
                                ui.selectable_value(desc, true, "DESC");
                            });
                            if k > 0 && kit::icon_btn(ui, p, "push", crate::i18n::t("Lên trên")).clicked() {
                                swap = Some(k);
                            }
                            if k + 1 < n && kit::icon_btn(ui, p, "pull", crate::i18n::t("Xuống dưới")).clicked() {
                                swap = Some(k + 1);
                            }
                            if kit::icon_btn(ui, p, "x", crate::i18n::t("Bỏ cột sắp xếp")).clicked() {
                                remove = Some(k);
                            }
                        });
                    }
                    if let Some(k) = swap {
                        nav.sorts.swap(k - 1, k);
                    }
                    if let Some(k) = remove {
                        nav.sorts.remove(k);
                    }
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if kit::flat_btn(ui, p, "plus", crate::i18n::t("Thêm sắp xếp")).clicked() {
                            let next = col_list.iter().find(|c| !nav.sorts.iter().any(|s| s.0 == c.0)).map(|c| c.0.clone()).unwrap_or_default();
                            nav.sorts.push((next, false));
                        }
                        if kit::btn(ui, p, "check", crate::i18n::t("Áp dụng")).clicked() {
                            apply = true;
                        }
                        if kit::btn(ui, p, "x", crate::i18n::t("Xoá hết")).clicked() {
                            nav.sorts.clear();
                            apply = true;
                        }
                    });
                });
                if apply && held > 0 {
                    kit::toast(ctx, kit::Kind::Info, crate::i18n::t("Còn thay đổi chưa lưu: Lưu hoặc Bỏ thay đổi trước khi lọc hay sắp xếp"));
                } else if apply {
                    *sort = nav.sorts.iter().filter(|s| !s.0.is_empty()).cloned().collect();
                    *page = 0;
                    reload = true;
                }
            }
            if data_req.is_some() && data.is_none() {
                if wait_ui(ui, p, crate::i18n::t("Đang tải dữ liệu bảng…"), Some(crate::i18n::t("Ngừng chờ; Làm mới (F5) để tải lại"))) {
                    *data_req = None;
                    *note = Some((crate::i18n::t("Đã huỷ tải dữ liệu").to_string(), true));
                }
            } else if data_req.is_none() && data.is_none() {
                // Failed or stopped: a way to try again besides F5 (the view was blank).
                let mut again = ui.input(|i| i.key_pressed(egui::Key::F5));
                ui.add_space(24.0);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new(crate::i18n::t("Chưa tải được dữ liệu của bảng")).color(p.fg2));
                    ui.add_space(6.0);
                    again |= kit::btn(ui, p, "refresh", crate::i18n::t("Tải lại")).on_hover_text("F5").clicked();
                });
                if again {
                    reload = true;
                }
            }
            let total = data.as_ref().and_then(|d| d["total"].as_u64());
            let pages = total.map(|t| t.div_ceil((*page_size).max(1)).max(1));
            // Taken for this block and put back after it: a copy of the page on every frame was slow.
            if let Some(d) = data.take() {
                let r = &d["result"];
                let fks = structure.as_ref().map(fk_links).unwrap_or_default();
                let mut out = GridOut { fks: fks.clone(), ..Default::default() };
                let foot = 30.0;
                let h = (ui.available_height() - foot).max(80.0);
                // Copied INSERTs go into this table (schema-qualified when there is one).
                let target = match schema.as_deref() {
                    Some(s) if !s.is_empty() => format!("{s}.{name}"),
                    _ => name.clone(),
                };
                ui.allocate_ui(egui::vec2(ui.available_width(), h), |ui| {
                    // Read-only while a page is on its way: an edit made on the rows shown now
                    // would land on the rows of the page that replaces them.
                    // Also while a save is on its way: its answer clears the edits, so one made
                    // meanwhile would be lost without a word.
                    let ed = if loading || saving { None } else { Some((&mut *edit, !pk.is_empty())) };
                    grid_ui_ex(ui, p, r, ("table", &format!("{conn}/{db}/{target}")), sort, &mut out, ed, (&target, &engine));
                });
                // Test switch DEVSUITE_NATIVE_DB_FK=1: follows the first foreign key of the first row.
                static FK_DEMO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                if !fks.is_empty() && std::env::var_os("DEVSUITE_NATIVE_DB_FK").is_some() && !FK_DEMO.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    out.goto = Some((0, 0));
                }
                if let Some((row, f)) = out.goto.and_then(|(row, k)| Some((row, fks.get(k)?))) {
                    let no_rows = vec![];
                    let rows = r["rows"].as_array().unwrap_or(&no_rows);
                    let key: Option<Vec<(String, Value)>> = f
                        .cols
                        .iter()
                        .zip(&f.refs)
                        .map(|(c, to)| {
                            let i = col_list.iter().position(|x| x.0 == *c)?;
                            Some((to.clone(), shown_value(rows, Some(edit), row, i))).filter(|(_, v)| !v.is_null())
                        })
                        .collect();
                    match key {
                        Some(key) => open_ref = Some(RefOpen { db: db.clone(), schema: f.schema.clone().or_else(|| schema.clone()), table: f.table.clone(), key }),
                        None => kit::toast(ctx, kit::Kind::Info, crate::i18n::t("Khoá ngoại của dòng này là NULL: không trỏ tới dòng nào")),
                    }
                }
                if held > 0 && (out.sort.is_some() || out.filter.is_some()) {
                    // Sorting or filtering reloads the page, which would drop the edits.
                    kit::toast(ctx, kit::Kind::Info, crate::i18n::t("Còn thay đổi chưa lưu: Lưu hoặc Bỏ thay đổi trước khi lọc hay sắp xếp"));
                } else if held == 0 {
                    if let Some((c, desc, add)) = out.sort {
                        if out.sort_as_is {
                            *sort = vec![(c, desc)];
                        } else {
                            sort_click(sort, c, desc, add);
                        }
                        nav.sorts = sort.clone();
                        reload = true;
                    }
                    if let Some(cond) = out.filter {
                        let instant = cond.op >= 10 && cond.op <= 13 || !cond.a.is_empty();
                        nav.show_filter = true;
                        if !filter.trim().is_empty() && (nav.typed || nav.conds.is_empty()) {
                            // The builder cannot hold a clause typed as SQL: the new condition is
                            // added to its text, never put in its place.
                            let w = and_filter(filter, &build_where(&engine, &[cond]));
                            (nav.raw, nav.typed) = (true, true);
                            if instant {
                                *filter = w;
                                nav.draft = None;
                                *page = 0;
                                reload = true;
                            } else {
                                // Its value is still to be typed.
                                nav.draft = Some(w);
                            }
                        } else {
                            nav.raw = false;
                            nav.draft = None;
                            nav.conds.push(cond);
                            if instant {
                                *filter = build_where(&engine, &nav.conds);
                                *page = 0;
                                reload = true;
                            }
                        }
                    }
                }
                // Bottom bar (Navicat): row actions, the statement, then paging and the count.
                ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top(), egui::Stroke::new(1.0, p.border));
                ui.horizontal(|ui| {
                    ui.set_height(foot - 2.0);
                    ui.spacing_mut().item_spacing.x = 2.0;
                    // Narrow: without what the toolbar or a typed page number does too (the pager was
                    // drawn over the row actions).
                    let compact = ui.available_width() < 500.0;
                    if !compact && kit::icon_btn(ui, p, "plus", crate::i18n::t("Thêm dòng")).clicked() && ncols > 0 && !busy && !loading {
                        edit.inserts.push(vec![None; ncols]);
                        edit.added = true;
                    }
                    let can_save = pending > 0 && !busy;
                    let none = crate::i18n::t("Không có thay đổi nào chưa lưu");
                    if ui.add_enabled(can_save, |ui: &mut egui::Ui| kit::icon_btn(ui, p, "check", crate::i18n::t("Lưu thay đổi (Ctrl+S)"))).on_disabled_hover_text(none).clicked() && can_save {
                        let b = json!({ "table": table_ref(db, schema, name), "changes": build_changes(r, &pk, edit) });
                        post_write(ctx, &conn, job, guard, "save", format!("strata:/connections/{}/changes", enc(&conn)), b, format!("{} {name}", crate::i18n::t("Lưu thay đổi vào bảng")));
                    }
                    // Not while a save is on its way: its answer clears the edits and reloads.
                    if ui.add_enabled(can_save, |ui: &mut egui::Ui| kit::icon_btn(ui, p, "x", crate::i18n::t("Bỏ thay đổi"))).on_disabled_hover_text(none).clicked() && can_save {
                        edit.clear();
                        if note.take().is_some_and(|(_, bad)| bad) {
                            reload = true;
                        }
                    }
                    if kit::icon_btn(ui, p, "refresh", crate::i18n::t("Làm mới (F5)")).clicked() || ui.input(|i| i.key_pressed(egui::Key::F5)) {
                        reload = true;
                    }
                    if data_req.is_some() {
                        kit::spinner(ui, 14.0, p.accent);
                        if kit::icon_btn(ui, p, "x", crate::i18n::t("Ngừng tải")).clicked() {
                            *data_req = None;
                            shown_page(Some(&d), page, page_size);
                        }
                    }
                    ui.add_space(8.0);
                    let st = r["statement"].as_str().unwrap_or("").lines().next().unwrap_or("").to_string();
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        // Which rows of the table this page holds, then how many there are:
                        // "201–400 · 500 rows". One label: as two they ran into each other.
                        let on_page = r["rows"].as_array().map_or(0, Vec::len);
                        // One page holds them all: the count says it.
                        let one_page = compact || pages == Some(1);
                        let range = page_rows(*page, *page_size, on_page).filter(|_| !one_page || total.is_none()).map(|(a, b)| format!("{a}–{b}"));
                        let count = total.map(|t| crate::i18n::tf(format!("{t} bản ghi")));
                        let text = [range, count].into_iter().flatten().collect::<Vec<_>>().join(" · ");
                        ui.add(egui::Label::new(RichText::new(text).size(12.0).color(p.fg2)).wrap_mode(egui::TextWrapMode::Extend));
                        ui.add_space(10.0);
                        // Rows per page, as TablePlus / HeidiSQL let you pick.
                        let mut size = *page_size;
                        egui::ComboBox::from_id_salt(("db-page-size", conn.as_str(), name.as_str()))
                            .width(64.0)
                            .selected_text(size.to_string())
                            .show_ui(ui, |ui| {
                                for n in PAGE_SIZES {
                                    ui.selectable_value(&mut size, n, n.to_string());
                                }
                            })
                            .response
                            .on_hover_text(crate::i18n::t("Số dòng mỗi trang"));
                        if size != *page_size {
                            *page_size = size;
                            *page = 0;
                            reload = true;
                        }
                        ui.add_space(6.0);
                        let last = pages.map(|x| x - 1);
                        let can_next = pages.is_none_or(|x| *page + 1 < x);
                        if !compact && ui.add_enabled(can_next && last.is_some(), |ui: &mut egui::Ui| kit::icon_btn(ui, p, "last", crate::i18n::t("Trang cuối"))).clicked() && can_next {
                            if let Some(l) = last {
                                *page = l;
                                reload = true;
                            }
                        }
                        if ui.add_enabled(can_next, |ui: &mut egui::Ui| kit::icon_btn(ui, p, "chevron-right", crate::i18n::t("Trang sau"))).clicked() && can_next {
                            *page += 1;
                            reload = true;
                        }
                        // Go to a page: click the number and type it (no drag, which would load every page passed).
                        if let Some(x) = pages {
                            ui.add_space(4.0);
                            ui.label(RichText::new(format!("/ {x}")).size(12.0));
                            ui.add_space(2.0);
                        }
                        let mut pg = *page + 1;
                        ui.add(egui::DragValue::new(&mut pg).range(1..=pages.unwrap_or(u64::MAX).max(1)).speed(0.0).update_while_editing(false))
                            .on_hover_text(crate::i18n::t("Bấm để nhập số trang cần tới"));
                        if pg != *page + 1 {
                            *page = pg.saturating_sub(1);
                            reload = true;
                        }
                        if ui.add_enabled(*page > 0, |ui: &mut egui::Ui| kit::icon_btn(ui, p, "chevron-left", crate::i18n::t("Trang trước"))).clicked() && *page > 0 {
                            *page -= 1;
                            reload = true;
                        }
                        if !compact && ui.add_enabled(*page > 0, |ui: &mut egui::Ui| kit::icon_btn(ui, p, "first", crate::i18n::t("Trang đầu"))).clicked() && *page > 0 {
                            *page = 0;
                            reload = true;
                        }
                        // Left out when only a few letters of it would fit; the whole of it on hover.
                        if ui.available_width() > 130.0 && !st.is_empty() {
                            ui.add_space(6.0);
                            ui.add(egui::Label::new(RichText::new(&st).monospace().size(11.0).color(p.fg3)).truncate()).on_hover_text(&st);
                        }
                    });
                });
                *data = Some(d);
            }
        }
        TableView::Structure => {
            if structure_req.is_some() && structure.is_none() && wait_ui(ui, p, crate::i18n::t("Đang đọc cấu trúc bảng…"), Some(crate::i18n::t("Ngừng chờ"))) {
                *structure_req = None;
                *note = Some((crate::i18n::t("Đã huỷ").to_string(), true));
            }
            if structure_req.is_none() && structure.is_none() && kit::btn(ui, p, "refresh", crate::i18n::t("Tải cấu trúc")).clicked() {
                let q = format!("db={}&schema={}&name={}", enc(db), enc(schema.as_deref().unwrap_or("")), enc(name));
                *structure_req = Some(backend::get(ctx, &format!("strata:/connections/{}/describe?{q}", enc(&conn))));
            }
            if let Some(s) = structure.as_ref() {
                structure_ui(ui, p, s, &engine, schema.as_deref(), name);
            }
        }
        TableView::Ddl => {
            if ddl_req.is_some() && wait_ui(ui, p, crate::i18n::t("Đang lấy DDL…"), Some(crate::i18n::t("Ngừng chờ"))) {
                *ddl_req = None;
                *note = Some((crate::i18n::t("Đã huỷ").to_string(), true));
            }
            if ddl_req.is_none() && ddl.is_none() && kit::btn(ui, p, "refresh", crate::i18n::t("Tải DDL")).clicked() {
                let q = format!("db={}&schema={}&name={}", enc(db), enc(schema.as_deref().unwrap_or("")), enc(name));
                *ddl_req = Some(backend::get(ctx, &format!("strata:/connections/{}/ddl?{q}", enc(&conn))));
            }
            // SQLite keeps the CREATE as it was typed, often on one line: a column per line here.
            if let Some(d) = ddl.as_ref().filter(|_| ddl_req.is_none()).map(|d| if sql_engine { crate::dbx::ddl_lines(d) } else { d.clone() }) {
                line(ui, 30.0, |ui| {
                    if kit::btn(ui, p, "copy", crate::i18n::t("Sao chép DDL")).clicked() {
                        ctx.copy_text(d.clone());
                        kit::toast(ctx, kit::Kind::Ok, crate::i18n::t("Đã sao chép DDL"));
                    }
                    if sql_engine && kit::btn(ui, p, "file", crate::i18n::t("Mở trong tab Query")).on_hover_text(crate::i18n::t("Mở trong tab truy vấn mới, chưa chạy")).clicked() {
                        open_sql = Some((db.clone(), d.clone()));
                    }
                });
                ui.add_space(4.0);
                // Read only (selectable): text typed here went nowhere.
                let hl = &mut nav.ddl_hl;
                let mut lay = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap: f32| query_layout(ui, p, hl, buf.as_str(), query_lang(&engine), wrap);
                egui::ScrollArea::vertical().id_salt("ddl").auto_shrink(false).show(ui, |ui| {
                    ui.add(egui::TextEdit::multiline(&mut d.as_str()).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY).min_size(egui::vec2(0.0, ui.available_height() - 4.0)).layouter(&mut lay));
                });
            }
        }
    }
    if let Some(list) = t.edit.preview.clone() {
        let m = egui::Modal::new(egui::Id::NULL.with("db-preview")).frame(egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18)).show(ctx, |ui| {
            ui.set_width(modal_w(ctx, 640.0));
            ui.label(RichText::new(crate::i18n::t("SQL sẽ chạy khi Lưu")).family(crate::theme::semibold()).size(16.0));
            ui.add_space(8.0);
            let joined: String = list.iter().map(|x| format!("{};", x.trim_end().trim_end_matches(';'))).collect::<Vec<_>>().join("\n");
            // Read only (selectable), coloured as in the editor.
            let hl = &mut t.nav.ddl_hl;
            let lang = query_lang(&t.engine);
            let mut lay = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap: f32| query_layout(ui, p, hl, buf.as_str(), lang, wrap);
            egui::ScrollArea::vertical().max_height((ctx.content_rect().height() - 220.0).clamp(120.0, 360.0)).show(ui, |ui| {
                ui.add(egui::TextEdit::multiline(&mut joined.as_str()).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY).layouter(&mut lay));
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if kit::btn(ui, p, "copy", crate::i18n::t("Sao chép")).clicked() {
                    ui.ctx().copy_text(joined.clone());
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| kit::btn(ui, p, "", crate::i18n::t("Đóng")).clicked()).inner
            })
            .inner
        });
        if m.inner || m.should_close() {
            t.edit.preview = None;
        }
    }
    // A cell still being typed in counts: a page button clicked while typing reloads before
    // the cell is committed (next frame), which dropped the typed value.
    if reload && t.edit.unsaved() > 0 {
        // Paging, the page size or a refresh would throw the edits away: stay where we are.
        if let TabKind::Table { page, page_size, .. } = &mut t.kind {
            *page = page_before;
            *page_size = size_before;
        }
        kit::toast(ctx, kit::Kind::Info, crate::i18n::t("Còn thay đổi chưa lưu: Lưu hoặc Bỏ thay đổi trước khi chuyển trang hay làm mới"));
    } else if reload {
        t.edit.clear();
        load_data(ctx, t);
    }
    (open_sql, open_ref)
}

/// How many rows a save changed, when that is fewer than the `sent` changes: a row with that key is
/// gone. Each change is one row, and MySQL counts the rows found here, also when their values were
/// the same already (sqlx asks for CLIENT_FOUND_ROWS). MongoDB counts only documents that changed.
fn save_short(engine: &str, affected: Option<u64>, sent: usize) -> Option<u64> {
    affected.filter(|n| is_sql(engine) && *n < sent as u64)
}

/// The last page, when `page` came back empty although the table has rows (`total`): the page is
/// past the end.
fn page_back(page: u64, size: u64, rows: usize, total: Option<u64>) -> Option<u64> {
    let last = total?.div_ceil(size.max(1)).checked_sub(1)?;
    (rows == 0 && last < page).then_some(last)
}

/// Puts the page number and size back to those of the rows shown (kept with them as `_page`): the
/// page asked for did not come.
fn shown_page(data: Option<&Value>, page: &mut u64, size: &mut u64) {
    if let Some((p, n)) = data.and_then(|d| Some((d["_page"][0].as_u64()?, d["_page"][1].as_u64()?))) {
        (*page, *size) = (p, n);
    }
}

/// Rows `from–to` (from 1) of the table that page `page` holds with `n` rows on it; none when empty.
fn page_rows(page: u64, size: u64, n: usize) -> Option<(u64, u64)> {
    let start = page.saturating_mul(size.max(1));
    (n > 0).then(|| (start.saturating_add(1), start.saturating_add(n as u64)))
}

/// The SELECT of a table page as the Data view loads it: its WHERE, its ORDER BY, and the page
/// as LIMIT / OFFSET (OFFSET … FETCH on SQL Server).
fn view_select_sql(engine: &str, schema: Option<&str>, name: &str, filter: &str, sort: &[(String, bool)], page: u64, page_size: u64) -> String {
    let mut s = format!("SELECT *\nFROM {}", crate::dbx::qualified(engine, schema, name));
    // Each clause on its own line: a "--" comment at the end of the filter ends there.
    let w = filter.trim();
    if !w.is_empty() {
        s.push_str(&format!("\nWHERE {w}"));
    }
    let order: Vec<String> = sort.iter().filter(|(c, _)| !c.is_empty()).map(|(c, d)| format!("{} {}", quote_ident(engine, c), if *d { "DESC" } else { "ASC" })).collect();
    let size = page_size.max(1);
    let offset = page.saturating_mul(size);
    if matches!(engine, "mssql" | "sqlserver") {
        let by = if order.is_empty() { "(SELECT NULL)".to_string() } else { order.join(", ") };
        s.push_str(&format!("\nORDER BY {by}\nOFFSET {offset} ROWS FETCH NEXT {size} ROWS ONLY"));
    } else {
        if !order.is_empty() {
            s.push_str(&format!("\nORDER BY {}", order.join(", ")));
        }
        s.push_str(&format!("\nLIMIT {size}"));
        if offset > 0 {
            s.push_str(&format!(" OFFSET {offset}"));
        }
    }
    s.push_str(";\n");
    s
}

/// Widths of the structure's columns (key marks, name, type, null, default, notes) in `room`:
/// they share it, and under 420 px the table scrolls sideways instead of squeezing them.
fn structure_widths(room: f32) -> [f32; 6] {
    let (keys, null) = (44.0, 66.0);
    let rest = (room - keys - null).max(310.0);
    [keys, rest * 0.30, rest * 0.24, null, rest * 0.24, rest * 0.22]
}

/// A table's structure: columns (with a filter and a copy of their definitions), then the indexes
/// and foreign keys as cards, each with its DDL to copy. Nothing here runs a statement.
fn structure_ui(ui: &mut egui::Ui, p: &Palette, s: &Value, engine: &str, schema: Option<&str>, table: &str) {
    let cols = s["columns"].as_array().cloned().unwrap_or_default();
    let idx = s["indexes"].as_array().cloned().unwrap_or_default();
    let fks = s["foreign_keys"].as_array().cloned().unwrap_or_default();
    let fid = egui::Id::NULL.with(("db-struct-q", table, schema.unwrap_or("")));
    let mut q: String = ui.ctx().data(|d| d.get_temp(fid)).unwrap_or_default();
    let ql = q.trim().to_lowercase();
    let shown: Vec<&Value> = cols.iter().filter(|c| ql.is_empty() || c["name"].as_str().unwrap_or("").to_lowercase().contains(&ql) || c["data_type"].as_str().unwrap_or("").to_lowercase().contains(&ql)).collect();
    let fk_cols: Vec<String> = fks.iter().flat_map(|f| f["columns"].as_array().into_iter().flatten().filter_map(|c| c.as_str().map(str::to_string))).collect();
    let amber = kit::AMBER;
    let title = |ui: &mut egui::Ui, text: &str, n: usize| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(text).family(crate::theme::semibold()).size(14.0));
            kit::badge(ui, p, &n.to_string());
        });
    };
    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        line(ui, 30.0, |ui| {
            title(ui, crate::i18n::t("Cột"), cols.len());
            // Narrow: icon buttons, so they do not run over the title.
            let narrow = ui.available_width() < 700.0;
            let copy_btn = |ui: &mut egui::Ui, icon: &str, label: &str, tip: &str| -> egui::Response {
                // Two different icons: as icons alone the two buttons looked the same.
                if narrow { kit::icon_btn(ui, p, icon, label).on_hover_text(tip) } else { kit::btn(ui, p, icon, label).on_hover_text(tip) }
            };
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if copy_btn(ui, "code", crate::i18n::t("Sao chép định nghĩa cột"), crate::i18n::t("Các cột đang hiện, dạng: tên kiểu NOT NULL DEFAULT …")).clicked() {
                    let text = shown.iter().map(|c| crate::dbx::column_def(engine, c)).collect::<Vec<_>>().join(",\n");
                    ui.ctx().copy_text(text);
                    kit::toast(ui.ctx(), kit::Kind::Ok, crate::i18n::tf(format!("Đã sao chép {} cột", shown.len())));
                }
                // For a SELECT list or an INSERT: `a`, `b`, `c`.
                if copy_btn(ui, "copy", crate::i18n::t("Sao chép tên các cột"), crate::i18n::t("Các cột đang hiện, cách nhau bằng dấu phẩy, đã đặt trong dấu trích dẫn của engine")).clicked() {
                    let names: Vec<&str> = shown.iter().filter_map(|c| c["name"].as_str()).collect();
                    ui.ctx().copy_text(ident_list(engine, &names));
                    kit::toast(ui.ctx(), kit::Kind::Ok, crate::i18n::tf(format!("Đã sao chép {} cột", names.len())));
                }
                let r = ui.add(egui::TextEdit::singleline(&mut q).align(egui::Align2::LEFT_CENTER).hint_text(if narrow { crate::i18n::t("Lọc cột…") } else { crate::i18n::t("Lọc cột theo tên hoặc kiểu…") }).desired_width(if narrow { 150.0 } else { 220.0 }).min_size(egui::vec2(0.0, 30.0)));
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    q.clear();
                }
            });
        });
        ui.add_space(2.0);
        if shown.is_empty() {
            ui.label(RichText::new(if cols.is_empty() { crate::i18n::t("Không đọc được cột của bảng này") } else { crate::i18n::t("Không có cột nào khớp") }).color(p.fg3));
        } else {
            // The room rows and columns really take, cell margins included: counted without them the
            // last columns of the table were hidden and the right ones ran past the edge.
            let m = ui.visuals().table.cell_margin.sum();
            // Every row is shown and the page scrolls; a very long list scrolls in its own box.
            let h = (shown.len() as f32 * (26.0 + m.y) + 26.0 + m.y + 4.0).min(if shown.len() > 200 { 520.0 } else { f32::INFINITY });
            let w = structure_widths(ui.available_width() - 5.0 * m.x);
            egui::ScrollArea::horizontal().id_salt("structure-h").max_height(h).auto_shrink([false, true]).show(ui, |ui| ui.allocate_ui(egui::vec2(w.iter().sum::<f32>() + 5.0 * m.x, h), |ui| {
                TableBuilder::new(ui)
                    .id_salt("structure-cols")
                    .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                    .striped(true)
                    .column(Column::exact(w[0]))
                    .column(Column::exact(w[1]).clip(true))
                    .column(Column::exact(w[2]).clip(true))
                    .column(Column::exact(w[3]))
                    .column(Column::exact(w[4]).clip(true))
                    .column(Column::exact(w[5]).clip(true))
                    .header(26.0, |mut h| {
                        for t in ["", "Tên", "Kiểu", "Null", "Mặc định", "Thêm / ghi chú"] {
                            h.col(|ui| {
                                ui.label(RichText::new(crate::i18n::t(t)).family(crate::theme::semibold()).color(p.fg2));
                            });
                        }
                    })
                    .body(|body| {
                        body.rows(26.0, shown.len(), |mut row| {
                            let c = shown[row.index()];
                            let name = c["name"].as_str().unwrap_or("");
                            row.col(|ui| {
                                if c["primary_key"].as_bool().unwrap_or(false) {
                                    ui.label(RichText::new("PK").size(10.5).family(crate::theme::bold()).color(kit::warn_text(p))).on_hover_text(crate::i18n::t("Khoá chính"));
                                }
                                if fk_cols.iter().any(|f| f == name) {
                                    ui.label(RichText::new("FK").size(10.5).family(crate::theme::bold()).color(p.accent)).on_hover_text(crate::i18n::t("Khoá ngoại"));
                                }
                            });
                            row.col(|ui| {
                                let r = ui.add(egui::Label::new(RichText::new(name).family(crate::theme::semibold())).truncate().sense(egui::Sense::click()));
                                if r.on_hover_text(crate::i18n::t("Bấm để sao chép định nghĩa cột")).clicked() {
                                    ui.ctx().copy_text(crate::dbx::column_def(engine, c));
                                    kit::toast(ui.ctx(), kit::Kind::Ok, crate::i18n::t("Đã sao chép định nghĩa cột"));
                                }
                            });
                            row.col(|ui| {
                                ui.add(egui::Label::new(RichText::new(c["data_type"].as_str().unwrap_or("")).monospace()).truncate());
                            });
                            row.col(|ui| {
                                ui.label(if c["nullable"].as_bool().unwrap_or(false) { RichText::new(crate::i18n::t("Có")).color(p.fg2) } else { RichText::new("NOT NULL").size(11.5).monospace().color(p.fg) });
                            });
                            row.col(|ui| {
                                ui.add(egui::Label::new(RichText::new(c["default"].as_str().unwrap_or("")).monospace().color(p.fg2)).truncate());
                            });
                            row.col(|ui| {
                                let extra = [c["extra"].as_str().unwrap_or(""), c["comment"].as_str().unwrap_or("")].iter().filter(|x| !x.is_empty()).cloned().collect::<Vec<_>>().join(" · ");
                                ui.add(egui::Label::new(RichText::new(extra).color(p.fg2)).truncate());
                            });
                        });
                    });
            }));
        }
        // A card per index / foreign key: what it is, its columns, its DDL to copy.
        let card = |ui: &mut egui::Ui, tag: &str, tag_col: Color32, name: &str, what: String, ddl: String| {
            egui::Frame::new().fill(p.bg2).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                line(ui, 28.0, |ui| {
                    ui.label(RichText::new(format!(" {tag} ")).size(10.5).family(crate::theme::bold()).color(Color32::WHITE).background_color(tag_col));
                    // Cut before the copy button at the right; whole on hover.
                    let full = if name.is_empty() { crate::i18n::t("(không tên)") } else { name };
                    let short = fit_text(ui, full, (ui.available_width() - 40.0).max(40.0), &egui::FontId::new(13.0, crate::theme::semibold()));
                    let r = ui.label(RichText::new(&short).size(13.0).family(crate::theme::semibold()));
                    if short != full {
                        r.on_hover_text(full);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if kit::icon_btn(ui, p, "copy", crate::i18n::t("Sao chép DDL")).on_hover_ui(|ui| {
                            ui.label(RichText::new(&ddl).monospace().size(12.0));
                        }).clicked() {
                            ui.ctx().copy_text(ddl.clone());
                            kit::toast(ui.ctx(), kit::Kind::Ok, crate::i18n::t("Đã sao chép DDL"));
                        }
                    });
                });
                ui.add(egui::Label::new(RichText::new(what).monospace().size(12.0).color(p.fg2)).wrap());
            });
            ui.add_space(6.0);
        };
        ui.add_space(12.0);
        line(ui, 30.0, |ui| {
            title(ui, crate::i18n::t("Chỉ mục"), idx.len());
            if !idx.is_empty() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if kit::flat_btn(ui, p, "copy", crate::i18n::t("Sao chép DDL tất cả")).clicked() {
                        ui.ctx().copy_text(idx.iter().map(|i| crate::dbx::index_ddl(engine, schema, table, i)).collect::<Vec<_>>().join("\n"));
                        kit::toast(ui.ctx(), kit::Kind::Ok, crate::i18n::t("Đã sao chép DDL"));
                    }
                });
            }
        });
        if idx.is_empty() {
            ui.label(RichText::new(crate::i18n::t("Bảng không có chỉ mục")).color(p.fg3));
        }
        for i in &idx {
            let (tag, col) = if i["primary"].as_bool().unwrap_or(false) { ("PRIMARY", amber) } else if i["unique"].as_bool().unwrap_or(false) { ("UNIQUE", Color32::from_rgb(0x8b, 0x5c, 0xf6)) } else { ("INDEX", p.accent) };
            let list: Vec<&str> = i["columns"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            card(ui, tag, col, i["name"].as_str().unwrap_or(""), format!("({})", list.join(", ")), crate::dbx::index_ddl(engine, schema, table, i));
        }
        ui.add_space(8.0);
        line(ui, 30.0, |ui| {
            title(ui, crate::i18n::t("Khoá ngoại"), fks.len());
            if !fks.is_empty() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if kit::flat_btn(ui, p, "copy", crate::i18n::t("Sao chép DDL tất cả")).clicked() {
                        ui.ctx().copy_text(fks.iter().map(|f| crate::dbx::fk_ddl(engine, schema, table, f)).collect::<Vec<_>>().join("\n"));
                        kit::toast(ui.ctx(), kit::Kind::Ok, crate::i18n::t("Đã sao chép DDL"));
                    }
                });
            }
        });
        if fks.is_empty() {
            ui.label(RichText::new(crate::i18n::t("Bảng không có khoá ngoại")).color(p.fg3));
        }
        for f in &fks {
            card(ui, "FK", Color32::from_rgb(0x2d, 0xa4, 0x4e), f["name"].as_str().unwrap_or(""), crate::dbx::fk_text(f), crate::dbx::fk_ddl(engine, schema, table, f));
        }
    });
    ui.ctx().data_mut(|d| d.insert_temp(fid, q));
}

fn query_tab_ui(ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, t: &mut Tab, new_tab: &mut Option<(Option<String>, String)>) {
    let conn = t.conn.clone();
    let engine = t.engine.clone();
    // Some(true): the whole script; Some(false): the selection, else the statement at the cursor.
    let mut run: Option<bool> = None;
    let mut explain = false;
    job_poll(t);
    let prod = crate::dbx::env_of(&conn) == "prod";
    // Production, or unknown because native-db-env.json could not be read.
    let confirm_writes = crate::dbx::needs_confirm(&conn);
    let guard = &mut t.guard;
    let TabKind::Query { db, sql, results, req, result_idx, x } = &mut t.kind else { return };
    let te_id = egui::Id::NULL.with(("db-sql", &**x as *const QueryX as usize));
    // Its own grid id: selection and column widths per tab.
    let gid = format!("q{:x}", &**x as *const QueryX as usize);
    if let Some((d, r)) = x.schema_req.as_ref().and_then(|(d, p)| p.poll().map(|r| (d.clone(), r))) {
        x.schema_req = None;
        let tables = r.ok().and_then(|v| v.as_array().cloned()).unwrap_or_default();
        x.words = crate::dbx::completion_words(&tables);
        x.schema = Some((d, tables));
    }
    if x.words.is_empty() {
        x.words = crate::dbx::completion_words(&[]);
    }
    if let Some(r) = x.plan_req.as_ref().and_then(Pending::poll) {
        x.plan_req = None;
        x.plan = Some(r.and_then(|v| v["results"].as_array().and_then(|a| a.first()).and_then(|s| crate::dbx::parse_plan(&engine, s)).ok_or_else(|| crate::i18n::t("Không đọc được kế hoạch thực thi").to_string())));
    }
    let amber = kit::warn_text(p);
    // Time the run from when its request is first seen.
    if req.is_some() {
        x.started.get_or_insert(ui.input(|i| i.time));
    } else {
        x.started = None;
    }
    let running_write = x.ran_write;
    let mut cancel_run = false;
    // Wraps in a narrow tab (a popped-out window, a wide tree) instead of cutting off the right end.
    tool_row(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let can = req.is_none() && guard.is_none() && !sql.trim().is_empty();
        if prod {
            ui.label(RichText::new(" PROD ").family(crate::theme::bold()).size(11.0).color(Color32::WHITE).background_color(crate::dbx::env_color("prod").unwrap_or(Color32::RED))).on_hover_text(crate::i18n::t("Kết nối production: lệnh thay đổi dữ liệu cần xác nhận"));
        }
        if ui.add_enabled(can, kit::primary(format!("▶  {}", crate::i18n::t("Chạy")), p).min_size(egui::vec2(0.0, 30.0))).on_hover_text(crate::i18n::t("Chạy đoạn đang chọn, hoặc câu lệnh tại con trỏ (Ctrl+Enter)")).clicked() {
            run = Some(false);
        }
        if gated(ui, can, crate::i18n::t("Chạy tất cả"), |ui| kit::btn(ui, p, "play", crate::i18n::t("Chạy tất cả"))).on_hover_text(crate::i18n::t("Chạy cả script, từng câu lệnh một: mỗi câu một tab kết quả, dừng ở lỗi đầu tiên (Ctrl+Shift+Enter). Script có giao dịch, SET hay bảng tạm được gửi cả một lần để chạy trên cùng một kết nối")).clicked() && can {
            run = Some(true);
        }
        // A script running: which statement, and a way to stop after it.
        if let Some((b, ..)) = x.batch.as_mut().filter(|_| guard.is_none()) {
            ui.label(RichText::new(crate::i18n::tf(format!("Câu lệnh {}/{}", (b.next + 1).min(b.stmts.len()), b.stmts.len()))).size(12.0).color(p.fg2));
            if kit::btn(ui, p, "x", crate::i18n::t("Dừng")).on_hover_text(crate::i18n::t("Dừng sau câu lệnh đang chạy")).clicked() {
                b.stop();
            }
        }
        if crate::dbx::explain_sql(&engine, "x").is_some() && gated(ui, can && x.plan_req.is_none(), crate::i18n::t("Kế hoạch"), |ui| kit::btn(ui, p, "table", crate::i18n::t("Kế hoạch"))).on_hover_text(crate::i18n::t("Kế hoạch thực thi dạng cây (Ctrl+E)")).clicked() && can && x.plan_req.is_none() {
            explain = true;
        }
        if is_sql(&engine) && gated(ui, !sql.trim().is_empty(), crate::i18n::t("Định dạng"), |ui| kit::btn(ui, p, "brackets", crate::i18n::t("Định dạng"))).on_hover_text(crate::i18n::t("Định dạng SQL (Ctrl+Shift+F)")).clicked() && !sql.trim().is_empty() {
            *sql = crate::dbx::format_sql(sql, &engine);
        }
        if is_sql(&engine) {
            let b = kit::btn(ui, p, "snippet", crate::i18n::t("Mẫu")).on_hover_text(crate::i18n::t("Chèn một câu lệnh mẫu tại con trỏ (thay đoạn đang chọn)"));
            egui::Popup::menu(&b).show(|ui| {
                ui.set_min_width(220.0);
                for (label, text) in crate::dbx::snippets(&engine) {
                    let r = ui.button(crate::i18n::t(label)).on_hover_ui(|ui| {
                        ui.label(RichText::new(&text).monospace().size(12.0));
                    });
                    if r.clicked() {
                        let n = sql.chars().count();
                        let (a, b) = egui::TextEdit::load_state(ctx, te_id).and_then(|s| s.cursor.char_range()).map_or((n, n), |r| {
                            let (pa, sa): (usize, usize) = (r.primary.index.into(), r.secondary.index.into());
                            (pa.min(sa), pa.max(sa))
                        });
                        let end = crate::dbx::insert_snippet(sql, a, b, &text);
                        let mut st = egui::TextEdit::load_state(ctx, te_id).unwrap_or_default();
                        st.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(end))));
                        st.store(ctx, te_id);
                        ctx.memory_mut(|m| m.request_focus(te_id));
                        ui.close();
                    }
                }
            });
        }
        kit::icon_btn(ui, p, "keyboard", crate::i18n::t("Phím tắt")).on_hover_ui(|ui| {
            ui.label(RichText::new(crate::i18n::t("Phím tắt")).family(crate::theme::semibold()));
            egui::Grid::new("db-keys").num_columns(2).spacing([16.0, 4.0]).show(ui, |ui| {
                for (k, what) in [
                    ("Ctrl+Enter", "Chạy câu lệnh tại con trỏ hoặc đoạn đang chọn"),
                    ("Ctrl+Shift+Enter", "Chạy cả script"),
                    ("Ctrl+E", "Kế hoạch thực thi"),
                    ("Ctrl+Shift+F", "Định dạng SQL"),
                    ("Ctrl+/", "Bật / tắt chú thích -- cho các dòng"),
                    ("Tab / Enter", "Nhận gợi ý bảng, cột, từ khoá"),
                    ("Ctrl+F / Ctrl+H", "Trong editor: tìm / tìm và thay thế"),
                    ("Ctrl+F", "Lọc dòng kết quả"),
                    ("F4", "Trong bảng: mở dòng mà khoá ngoại trỏ tới"),
                    ("Ctrl+V", "Trong bảng: dán ô từ Excel vào vùng đang chọn"),
                    ("Ctrl+C / Ctrl+Shift+C", "Sao chép ô đã chọn / kèm tiêu đề"),
                    ("Shift+Enter", "Xem giá trị của ô"),
                    ("Ctrl+D", "Bật / tắt bảng chi tiết dòng"),
                    ("Ctrl+T / Ctrl+W", "Tab truy vấn mới / đóng tab"),
                    ("Ctrl+Shift+T", "Mở lại tab vừa đóng"),
                ] {
                    ui.label(RichText::new(k).monospace().size(12.0).color(p.accent));
                    ui.label(RichText::new(crate::i18n::t(what)).size(12.5).color(p.fg2));
                    ui.end_row();
                }
            });
        });
        let w = text_w(ui, crate::i18n::t("Lịch sử"), &egui::FontId::proportional(13.0)) + 46.0;
        sep_for(ui, p, w);
        let hist = kit::btn(ui, p, "history", crate::i18n::t("Lịch sử")).on_hover_text(crate::i18n::t("Truy vấn đã chạy: ghim ★ để giữ ở trên cùng"));
        // Clicks inside (the search box) keep it open.
        egui::Popup::menu(&hist).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            ui.set_max_width(680.0);
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut x.hist_q).align(egui::Align2::LEFT_CENTER).hint_text(crate::i18n::t("Tìm trong lịch sử…")).desired_width(300.0));
                ui.checkbox(&mut x.hist_all, crate::i18n::t("Mọi kết nối"));
            });
            ui.label(RichText::new(crate::i18n::t(PICK_HINT)).size(11.5).color(p.fg3));
            let all = history_list();
            let list = crate::dbx::history_view(&all, &conn, x.hist_all, &x.hist_q);
            if list.is_empty() {
                ui.label(RichText::new(if all.is_empty() { crate::i18n::t("Chưa có truy vấn nào") } else { crate::i18n::t("Không có truy vấn nào khớp") }).color(p.fg3));
            }
            let mut pin = None;
            egui::ScrollArea::vertical().max_height(380.0).show(ui, |ui| {
                for h in list.iter().take(100) {
                    let q = h["sql"].as_str().unwrap_or("");
                    let pinned = h["pin"].as_bool().unwrap_or(false);
                    let one: String = q.split_whitespace().collect::<Vec<_>>().join(" ");
                    let short: String = one.chars().take(70).collect();
                    let when = h["at"].as_str().unwrap_or("");
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        let star = ui.add(egui::Label::new(RichText::new(if pinned { "★" } else { "☆" }).size(14.0).color(if pinned { amber } else { p.fg3 })).sense(egui::Sense::click()));
                        if star.on_hover_text(if pinned { crate::i18n::t("Bỏ ghim") } else { crate::i18n::t("Ghim lên đầu") }).clicked() {
                            pin = Some((h["conn"].as_str().unwrap_or("").to_string(), q.to_string()));
                        }
                        // How its last run went: time and rows, or that it failed.
                        let err = h["err"].as_str();
                        let mut meta = when.to_string();
                        if let Some(ms) = h["ms"].as_u64() {
                            meta.push_str(&format!(" · {}", crate::dbx::fmt_ms(ms)));
                        }
                        match (err, h["rows"].as_u64()) {
                            (Some(_), _) => meta.push_str(&format!(" · {}", crate::i18n::t("lỗi"))),
                            (None, Some(n)) => meta.push_str(&format!(" · {}", crate::i18n::tf(format!("{n} dòng")))),
                            _ => {}
                        }
                        let b = ui.add(egui::Button::new(RichText::new(format!("{short}{}", if one.chars().count() > 70 { "…" } else { "" })).monospace().size(12.0)).right_text(RichText::new(meta).size(11.0).color(if err.is_some() { err_col(p) } else { p.fg3 })).frame(false).min_size(egui::vec2(ui.available_width(), 22.0)));
                        let b = b.on_hover_ui(|ui| {
                            ui.set_max_width(560.0);
                            ui.label(RichText::new(short_sql(q)).monospace().size(12.0));
                            if let Some(e) = err {
                                ui.label(RichText::new(e).size(12.0).color(err_col(p)));
                            }
                        });
                        if b.clicked() {
                            let hdb = h["db"].as_str().filter(|d| !d.is_empty()).map(str::to_string);
                            if into_new_tab(sql, q, ui.input(|i| i.modifiers.command)) {
                                *new_tab = Some((hdb.or_else(|| db.clone()), q.to_string()));
                            } else {
                                *sql = q.to_string();
                                if hdb.is_some() {
                                    *db = hdb;
                                }
                            }
                            ui.close();
                        }
                    });
                }
            });
            if let Some((c, q)) = pin {
                history_toggle_pin(&c, &q);
            }
            if !all.is_empty() {
                ui.separator();
                if ui.button(crate::i18n::t("Xoá lịch sử")).on_hover_text(crate::i18n::t("Giữ lại các truy vấn đã ghim")).clicked() {
                    history_clear();
                    ui.close();
                }
            }
        });
        let saved = kit::btn(ui, p, "save", crate::i18n::t("Đã lưu")).on_hover_text(crate::i18n::t("Truy vấn đã lưu của kết nối này"));
        egui::Popup::menu(&saved).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            ui.set_min_width(380.0);
            ui.set_max_width(560.0);
            ui.horizontal(|ui| {
                let r = ui.add(egui::TextEdit::singleline(&mut x.save_name).align(egui::Align2::LEFT_CENTER).hint_text(crate::i18n::t("Tên (để trống: lấy đầu câu lệnh)")).desired_width(250.0));
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui.add_enabled(!sql.trim().is_empty(), kit::primary(crate::i18n::t("Lưu truy vấn"), p)).on_hover_text(crate::i18n::t("Lưu nội dung editor; trùng tên thì ghi đè")).clicked() || enter && !sql.trim().is_empty() {
                    let masked = sql.contains(SECRET_MASK);
                    match if masked { Ok(false) } else { crate::dbx::with_saved(|l| crate::dbx::saved_upsert(l, &conn, &x.save_name, db.as_deref(), sql)) } {
                        Ok(false) => kit::toast(ctx, kit::Kind::Info, crate::i18n::t("Mật khẩu trong câu lệnh đã được ẩn: nhập lại mật khẩu rồi lưu")),
                        Ok(true) => {
                            kit::toast(ctx, kit::Kind::Ok, crate::i18n::t("Đã lưu truy vấn"));
                            x.save_name.clear();
                        }
                        Err(e) => kit::toast(ctx, kit::Kind::Error, e),
                    }
                }
            });
            ui.separator();
            ui.label(RichText::new(crate::i18n::t(PICK_HINT)).size(11.5).color(p.fg3));
            let list = crate::dbx::saved_of(&conn);
            if list.is_empty() {
                ui.label(RichText::new(crate::i18n::t("Chưa có truy vấn nào được lưu cho kết nối này")).color(p.fg3));
            }
            let mut remove = None;
            egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                for s in &list {
                    let name = s["name"].as_str().unwrap_or("");
                    let q = s["sql"].as_str().unwrap_or("");
                    ui.horizontal(|ui| {
                        // Deleting asks once more, in the row itself.
                        if x.saved_del.as_deref() == Some(name) {
                            ui.label(RichText::new(crate::i18n::tf(format!("Xoá “{name}”?"))).family(crate::theme::semibold()));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked() {
                                    x.saved_del = None;
                                }
                                if kit::danger_btn(ui, p, "trash", crate::i18n::t("Xoá")).clicked() {
                                    remove = Some(name.to_string());
                                }
                            });
                            return;
                        }
                        if kit::icon_btn(ui, p, "trash", crate::i18n::t("Xoá truy vấn đã lưu")).clicked() {
                            x.saved_del = Some(name.to_string());
                        }
                        let dbn = s["db"].as_str().unwrap_or("");
                        let b = ui.add(egui::Button::new(RichText::new(name).size(12.5)).right_text(RichText::new(dbn).size(11.0).color(p.fg3)).frame(false).min_size(egui::vec2(ui.available_width(), 24.0)));
                        if b.on_hover_ui(|ui| {
                            ui.set_max_width(520.0);
                            ui.label(RichText::new(short_sql(q)).monospace().size(12.0));
                        })
                        .clicked()
                        {
                            let sdb = Some(dbn.to_string()).filter(|d| !d.is_empty());
                            if into_new_tab(sql, q, ui.input(|i| i.modifiers.command)) {
                                *new_tab = Some((sdb.or_else(|| db.clone()), q.to_string()));
                            } else {
                                *sql = q.to_string();
                                if sdb.is_some() {
                                    *db = sdb;
                                }
                            }
                            ui.close();
                        }
                    });
                }
            });
            if let Some(n) = remove {
                x.saved_del = None;
                match crate::dbx::with_saved(|l| crate::dbx::saved_remove(l, &conn, &n)) {
                    Ok(_) => kit::toast(ctx, kit::Kind::Ok, crate::i18n::tf(format!("Đã xoá truy vấn “{n}”"))),
                    Err(e) => kit::toast(ctx, kit::Kind::Error, e),
                }
            }
        });
        // The label, the box and its list stay together on one row.
        let w = text_w(ui, crate::i18n::t("Database:"), &egui::FontId::proportional(13.0)) + 160.0 + 30.0 + 16.0;
        sep_for(ui, p, w);
        ui.label(RichText::new(crate::i18n::t("Database:")).color(p.fg2));
        let mut d = db.clone().unwrap_or_default();
        ui.add(egui::TextEdit::singleline(&mut d).align(egui::Align2::LEFT_CENTER).hint_text(crate::i18n::t("mặc định")).desired_width(160.0).min_size(egui::vec2(0.0, 30.0)));
        if let Some(n) = x.dbs.ui(ui, p, ctx, &conn, d.trim()) {
            d = n;
        }
        *db = if d.trim().is_empty() { None } else { Some(d) };
        if req.is_some() && x.batch.is_none() {
            kit::spinner(ui, 14.0, p.accent);
            // A read can be left; a write cannot be taken back once sent, so it is waited for.
            if !running_write && kit::btn(ui, p, "x", crate::i18n::t("Huỷ")).on_hover_text(crate::i18n::t("Ngừng chờ kết quả; server có thể vẫn chạy xong câu lệnh")).clicked() {
                cancel_run = true;
            }
        }
        if let Some((m, e)) = t.note.as_ref() {
            note_label(ui, p, m, *e);
        }
    });
    if cancel_run {
        *req = None;
        x.started = None;
        t.note = Some((crate::i18n::t("Đã ngừng chờ kết quả").to_string(), false));
    }
    // Ctrl+F / Ctrl+H in the editor: find / replace there (elsewhere Ctrl+F filters the rows). Taken
    // before the editor sees them: Ctrl+H deletes a character in egui.
    let (find_id, to_id) = (te_id.with("find"), te_id.with("replace"));
    let (in_editor, in_bar) = ctx.memory(|m| (m.has_focus(te_id), m.has_focus(find_id) || m.has_focus(to_id)));
    if in_editor || in_bar {
        let (f, h) = ui.input_mut(|i| if i.modifiers.shift || i.modifiers.alt { (false, false) } else { (i.consume_key(egui::Modifiers::COMMAND, egui::Key::F), i.consume_key(egui::Modifiers::COMMAND, egui::Key::H)) });
        if f || h {
            let bar = x.bar.get_or_insert_default();
            if in_editor {
                let (a, b) = egui::TextEdit::load_state(ctx, te_id).and_then(|s| s.cursor.char_range()).map_or((0, 0), |r| {
                    let (pa, sa): (usize, usize) = (r.primary.index.into(), r.secondary.index.into());
                    (pa.min(sa), pa.max(sa))
                });
                bar.from = a;
                bar.of = None;
                // A selected word is what is looked for.
                if b > a && b - a <= 200 {
                    let sel: String = sql.chars().skip(a).take(b - a).collect();
                    if !sel.contains('\n') {
                        bar.q = sel;
                    }
                }
            }
            bar.replace |= h;
            bar.focus = true;
        }
    }
    let mut show_at = None;
    if let Some(mut bar) = x.bar.take() {
        let act = bar.ui(ui, p, sql, (find_id, to_id));
        match act {
            Some(FindAct::Close) => {
                let at = bar.hits.get(bar.cur).copied();
                if let (Some(at), Some(mut st)) = (at, egui::TextEdit::load_state(ctx, te_id)) {
                    st.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(at))));
                    st.store(ctx, te_id);
                }
                ctx.memory_mut(|m| m.request_focus(te_id));
            }
            Some(a) => {
                if let Some((new, n)) = bar.replaced(sql, a == FindAct::All) {
                    let at = bar.from.min(new.chars().count());
                    edit_sql(ctx, te_id, sql, new, at);
                    x.err_at = None;
                    bar.refresh(sql);
                    if a == FindAct::All {
                        kit::toast(ctx, kit::Kind::Ok, crate::i18n::tf(format!("Đã thay {n} chỗ")));
                    }
                }
            }
            None => {}
        }
        if act != Some(FindAct::Close) {
            show_at = std::mem::take(&mut bar.go).then(|| bar.hits.get(bar.cur).copied()).flatten();
            x.bar = Some(bar);
        }
    }
    // The editor's share of the height, the same in every query tab.
    let split_id = egui::Id::NULL.with("db-query-split");
    let room = ui.available_height();
    let editor_h = split_h(room, ui.data(|d| d.get_temp::<f32>(split_id)).unwrap_or(SPLIT));
    x.complete.keys(ctx, te_id, sql);
    // Painted under the text once its layout is known: the current statement's bar, the error line.
    let marks = ui.painter().add(egui::Shape::Noop);
    let resp = egui::Frame::new().inner_margin(egui::Margin::symmetric(6, 4)).stroke(egui::Stroke::new(1.0, if prod { crate::dbx::env_color("prod").unwrap_or(p.border) } else { p.border })).corner_radius(6).show(ui, |ui| {
        let hl = &mut x.hl;
        let lang = query_lang(&engine);
        let mut lay = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap: f32| query_layout(ui, p, hl, buf.as_str(), lang, wrap);
        egui::ScrollArea::vertical().id_salt("sql").max_height(editor_h).min_scrolled_height(editor_h).show(ui, |ui| {
            let out = egui::TextEdit::multiline(sql)
                .layouter(&mut lay)
                .id(te_id)
                .font(egui::TextStyle::Monospace)
                .hint_text(crate::i18n::t("SELECT * FROM …   (Ctrl+Enter chạy câu lệnh tại con trỏ hoặc đoạn đang chọn; Ctrl+Shift+Enter chạy tất cả; gợi ý bảng và cột khi gõ)"))
                .frame(egui::Frame::NONE)
                .desired_width(f32::INFINITY)
                .min_size(egui::vec2(ui.available_width(), editor_h))
                .show(ui);
            if let Some(k) = show_at {
                let r = out.galley.pos_from_cursor(egui::text::CCursor::new(k)).translate(out.galley_pos.to_vec2());
                ui.scroll_to_rect(r.expand2(egui::vec2(0.0, 24.0)), None);
            }
            out
        })
    });
    {
        // The gap under the editor: drag it to share the height, double-click for the usual share.
        let f = resp.response.rect;
        let bar = egui::Rect::from_x_y_ranges(f.x_range(), f.bottom()..=f.bottom() + 9.0);
        let g = ui.interact(bar, te_id.with("split"), egui::Sense::click_and_drag()).on_hover_and_drag_cursor(egui::CursorIcon::ResizeVertical);
        let on = g.hovered() || g.dragged();
        ui.painter().rect_filled(egui::Rect::from_center_size(bar.center(), egui::vec2(36.0, 3.0)), 1.5, if on { p.accent } else { p.border });
        if let Some(at) = g.interact_pointer_pos().filter(|_| g.dragged()) {
            // From the pointer, not its steps: past a limit the bar waits for the pointer to come back.
            let h = at.y - f.top() - 12.0;
            ui.data_mut(|d| d.insert_temp(split_id, (h / room.max(1.0)).clamp(0.05, 0.95)));
            ctx.request_repaint();
        }
        if g.double_clicked() {
            ui.data_mut(|d| d.insert_temp(split_id, SPLIT));
        }
        g.on_hover_text(crate::i18n::t("Kéo để đổi độ cao · bấm đúp: về mặc định"));
    }
    let view_rect = resp.inner.inner_rect;
    let out = resp.inner.inner;
    let te = out.response.clone();
    if te.changed() {
        // The error mark no longer matches the text.
        x.err_at = None;
    }
    // Tables and columns of the database, loaded once the editor is used.
    let want = db.clone().unwrap_or_default();
    if te.has_focus() && is_sql(&engine) && !want.is_empty() && x.schema.as_ref().is_none_or(|(d, _)| *d != want) && x.schema_req.as_ref().is_none_or(|(d, _)| *d != want) {
        x.schema_req = Some((want.clone(), backend::get(ctx, &format!("strata:/connections/{}/er?db={}", enc(&conn), enc(&want)))));
    }
    {
        let QueryX { complete, schema, words, .. } = &mut **x;
        let tables: &[Value] = schema.as_ref().map(|(_, t)| t.as_slice()).unwrap_or(&[]);
        complete.engine.clone_from(&engine);
        complete.after(ui, p, &out, te_id, sql, tables, words);
    }
    if te.has_focus() && ui.input(|i| i.modifiers.command && i.modifiers.shift && i.key_pressed(egui::Key::F)) && is_sql(&engine) {
        *sql = crate::dbx::format_sql(sql, &engine);
    }
    // Ctrl+/: comment out (or back in) the lines the cursor or selection touches.
    if te.has_focus() && is_sql(&engine) && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Slash)) {
        let n = sql.chars().count();
        let (a, b) = egui::TextEdit::load_state(ctx, te_id).and_then(|s| s.cursor.char_range()).map_or((n, n), |r| (r.primary.index.into(), r.secondary.index.into()));
        let (text, (na, nb)) = crate::dbx::toggle_comment(sql, a, b);
        *sql = text;
        x.err_at = None;
        let mut st = egui::TextEdit::load_state(ctx, te_id).unwrap_or_default();
        let range = if na == nb { egui::text::CCursorRange::one(egui::text::CCursor::new(na)) } else { egui::text::CCursorRange::two(egui::text::CCursor::new(na), egui::text::CCursor::new(nb)) };
        st.cursor.set_char_range(Some(range));
        st.store(ctx, te_id);
    }
    if te.has_focus() && ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::E)) && crate::dbx::explain_sql(&engine, "x").is_some() {
        explain = true;
    }
    if te.has_focus() && req.is_none() && guard.is_none() && ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Enter)) {
        run = Some(ui.input(|i| i.modifiers.shift));
    }
    // The selection, else the statement at the cursor (char range in the editor).
    let n_chars = sql.chars().count();
    let current: Option<(usize, usize)> = if te.has_focus() || run.is_some() || explain {
        egui::TextEdit::load_state(ctx, te_id).and_then(|s| s.cursor.char_range()).and_then(|r| {
            let (pa, sa): (usize, usize) = (r.primary.index.into(), r.secondary.index.into());
            let (pa, sa) = (pa.min(n_chars), sa.min(n_chars));
            if pa != sa {
                Some((pa.min(sa), pa.max(sa)))
            } else {
                crate::dbx::statement_at(sql, pa, &engine)
            }
        })
    } else {
        None
    };
    {
        let g = &out.galley;
        let gp = out.galley_pos;
        let rows_of = |a: usize, b: usize| (gp.y + g.pos_from_cursor(egui::text::CCursor::new(a)).min.y, gp.y + g.pos_from_cursor(egui::text::CCursor::new(b)).max.y);
        let gx = gp.x - 3.5;
        let mut shapes = vec![];
        if let Some(bar) = x.bar.as_ref().filter(|b| !b.hits.is_empty()) {
            // Only the matches in view: a long script may hold thousands.
            let at = |y: f32| -> usize { g.cursor_from_pos(egui::vec2(0.0, y - gp.y)).index.into() };
            let (from, to) = (at(view_rect.top() - 20.0), at(view_rect.bottom() + 40.0));
            let len = bar.q.chars().count();
            let first = bar.hits.partition_point(|h| h + len < from);
            for (k, &h) in bar.hits.iter().enumerate().skip(first).take_while(|(_, h)| **h <= to) {
                let fill = if k == bar.cur { kit::AMBER.gamma_multiply(0.45) } else { p.accent.gamma_multiply(0.22) };
                let (a, b) = (g.pos_from_cursor(egui::text::CCursor::new(h)), g.pos_from_cursor(egui::text::CCursor::new(h + len)));
                let mut part = |x0: f32, x1: f32, r: egui::Rect| shapes.push(egui::Shape::rect_filled(egui::Rect::from_x_y_ranges(x0..=x1, r.y_range()).translate(gp.to_vec2()), 2.0, fill));
                if (a.top() - b.top()).abs() < 1.0 {
                    part(a.left(), b.left(), a);
                } else {
                    // Wrapped in the middle: to the end of its row, and the start of the next.
                    part(a.left(), g.rect.right(), a);
                    part(0.0, b.left(), b);
                }
            }
        }
        if te.has_focus() && crate::dbx::statements(sql, &engine).len() > 1 {
            if let Some((a, b)) = current {
                let (top, bottom) = rows_of(a, b);
                shapes.push(egui::Shape::line_segment([egui::pos2(gx, top + 1.0), egui::pos2(gx, bottom - 1.0)], egui::Stroke::new(2.0, p.accent)));
            }
        }
        if let Some(k) = x.err_at.filter(|k| *k <= n_chars) {
            let (top, bottom) = rows_of(k, k);
            shapes.push(egui::Shape::rect_filled(egui::Rect::from_x_y_ranges(view_rect.x_range(), top..=bottom), 0.0, kit::RED.gamma_multiply(0.12)));
            shapes.push(egui::Shape::line_segment([egui::pos2(gx, top), egui::pos2(gx, bottom)], egui::Stroke::new(2.5, kit::RED)));
        }
        ui.painter().with_clip_rect(view_rect.expand2(egui::vec2(6.0, 0.0)).intersect(ui.clip_rect())).set(marks, egui::Shape::Vec(shapes));
    }
    let slice = |a: usize, b: usize| sql.chars().skip(a).take(b - a).collect::<String>();
    if explain && x.plan_req.is_none() {
        let q = current.map(|(a, b)| slice(a, b)).unwrap_or_else(|| sql.clone());
        // Only the first statement is explained.
        let first = crate::dbx::statements(&q, &engine).first().map(|&(a, b)| q.chars().skip(a).take(b - a).collect::<String>()).unwrap_or_default();
        if let Some(e) = crate::dbx::explain_sql(&engine, &first).filter(|_| !first.is_empty()) {
            x.plan = None;
            x.plan_req = Some(backend::post(ctx, &format!("strata:/connections/{}/execute", enc(&conn)), json!({ "db": db, "query": e, "max_rows": 5000 })));
        }
    }
    if let Some(all) = run {
        let (base, q) = match current.filter(|_| !all) {
            Some((a, b)) => (a, slice(a, b)),
            None => (0, sql.clone()),
        };
        // Several SQL statements run one at a time: a result tab each, stop at the first error.
        let batch = crate::dbx::Batch::new(base, &q, &engine);
        let texts: Vec<String> = batch.stmts.iter().map(|s| s.1.clone()).collect();
        if q.contains(SECRET_MASK) {
            // From the history or an earlier session: run as it is, the mask would become the password.
            kit::toast(ctx, kit::Kind::Info, crate::i18n::t("Mật khẩu trong câu lệnh đã được ẩn khi lưu: nhập lại mật khẩu rồi chạy"));
        } else if is_sql(&engine) && leaves_open(&texts, &engine) {
            let m = crate::i18n::t("Chưa chạy: giao dịch không kết thúc. Hãy chạy cả giao dịch trong một lần, có COMMIT (ghi) hoặc ROLLBACK (chỉ xem thử) ở cuối");
            kit::toast(ctx, kit::Kind::Info, m);
            t.note = Some((m.to_string(), true));
        } else if !q.trim().is_empty() {
            history_push(&conn, db.as_deref(), &q);
            x.hist = Some((q.clone(), ui.input(|i| i.time)));
            let path = format!("strata:/connections/{}/execute", enc(&conn));
            let session = is_sql(&engine) && texts.iter().any(|st| session_stmt(st, &engine));
            let block = session && texts.len() > 1;
            let many = is_sql(&engine) && texts.len() > 1 && !block;
            t.note = if block {
                Some((crate::i18n::t("Chạy cả script một lần trên một kết nối (có giao dịch, SET, bảng tạm…)").to_string(), false))
            } else if session && !lead_words(&q, 2).iter().any(|w| matches!(w.as_str(), "pragma" | "global" | "persist" | "password")) {
                Some((crate::i18n::t("Lần chạy sau có thể dùng kết nối khác: hãy chọn và chạy câu này cùng các câu liên quan trong một lần").to_string(), true))
            } else {
                None
            };
            // One statement is sent as parsed: raw text with MySQL DELIMITER lines is rejected.
            let (sent_at, sent) = if block { (base, one_script(base, &q, &batch.stmts)) } else if is_sql(&engine) { single_stmt(base, &q, &batch.stmts) } else { (base, q.clone()) };
            let body = json!({ "db": db, "query": sent, "max_rows": x.row_limit() });
            x.plan = None;
            x.ran_write = crate::dbx::is_write(&sent, &engine);
            x.ran = Some((sent_at, sent));
            x.ran_db.clone_from(db);
            x.ran_alone = !block && !many;
            x.err_at = None;
            x.failed = None;
            x.block = block.then_some(texts);
            x.batch = many.then(|| (batch, path.clone(), json!({ "db": db, "max_rows": x.row_limit() })));
            // A write on production, or a risky statement anywhere, waits for a confirmation.
            let danger = crate::dbx::dangers(&q, &engine);
            if confirm_writes && crate::dbx::is_write(&q, &engine) || !danger.is_empty() {
                *guard = Some(Guard { what: q, kind: if many { "script" } else { "query" }, path, body, prod, danger });
            } else if many {
                *req = batch_start(ctx, x, &engine, results);
            } else {
                *req = Some(send_run(ctx, &conn, &engine, x.block.as_deref(), &path, body));
            }
            t.error = None;
            return;
        }
    }
    // The error, with the statement and line it points to.
    let mut goto = None;
    if let Some(e) = t.error.clone() {
        ui.add_space(6.0);
        let mut close = false;
        egui::Frame::new().fill(kit::RED.gamma_multiply(0.08)).stroke(egui::Stroke::new(1.0, kit::RED.gamma_multiply(0.5))).corner_radius(6).inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(crate::i18n::t("Lỗi")).family(crate::theme::semibold()).color(err_col(p)));
                // The statement of a script that failed; the ones before it ran.
                if let Some((n, of, _)) = &x.failed {
                    ui.label(RichText::new(crate::i18n::tf(format!("câu lệnh {n}/{of} lỗi, các câu trước đã chạy"))).color(p.fg2));
                }
                if let Some(k) = x.err_at.filter(|k| *k <= n_chars) {
                    let (line, col) = crate::dbx::line_col(sql, k);
                    let mut at = crate::i18n::tf(format!("dòng {line}, cột {col}"));
                    if let Some((base, q)) = &x.ran {
                        let st = crate::dbx::statements(q, &engine);
                        if let Some(i) = st.iter().position(|(a, b)| (base + a..=base + b).contains(&k)).filter(|_| st.len() > 1) {
                            at = crate::i18n::tf(format!("câu lệnh {} / {}, {at}", i + 1, st.len()));
                        }
                    }
                    if ui.link(at).on_hover_text(crate::i18n::t("Hiện chỗ lỗi trong editor")).clicked() {
                        goto = Some(k);
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if kit::icon_btn(ui, p, "close", crate::i18n::t("Đóng thông báo")).clicked() {
                        close = true;
                    }
                    if kit::icon_btn(ui, p, "copy", crate::i18n::t("Sao chép thông báo lỗi")).clicked() {
                        ui.ctx().copy_text(e.clone());
                    }
                });
            });
            if let Some((_, _, st)) = &x.failed {
                let first: String = st.split_whitespace().collect::<Vec<_>>().join(" ");
                ui.add(egui::Label::new(RichText::new(format!("› {first}")).monospace().size(12.0).color(p.fg2)).truncate()).on_hover_text(short_sql(st));
            }
            ui.add(egui::Label::new(RichText::new(e.trim_start_matches("error returned from database: ")).monospace().size(12.0).color(err_col(p))).wrap());
        });
        if close {
            t.error = None;
            x.err_at = None;
        }
    }
    if let Some(k) = goto {
        if let Some(mut st) = egui::TextEdit::load_state(ctx, te_id) {
            st.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(k))));
            st.store(ctx, te_id);
        }
        ctx.memory_mut(|m| m.request_focus(te_id));
    }
    if x.plan_req.is_some() {
        ui.add_space(6.0);
        if wait_ui(ui, p, crate::i18n::t("Đang lấy kế hoạch thực thi…"), Some(crate::i18n::t("Ngừng chờ kế hoạch thực thi"))) {
            x.plan_req = None;
        }
        return;
    }
    // A single statement running: the loading card (old results would look current).
    if req.is_some() && x.batch.is_none() {
        ui.add_space(6.0);
        let secs = x.started.map_or(0.0, |s| ui.input(|i| i.time) - s);
        let text = crate::i18n::tf(format!("Đang chạy truy vấn… {secs:.1} s"));
        let tip = (!running_write).then_some(crate::i18n::t("Ngừng chờ kết quả; server có thể vẫn chạy xong câu lệnh"));
        if wait_ui(ui, p, &text, tip) {
            *req = None;
            x.started = None;
            t.note = Some((crate::i18n::t("Đã ngừng chờ kết quả").to_string(), false));
        }
        if running_write {
            ui.vertical_centered(|ui| ui.label(RichText::new(crate::i18n::t("Lệnh ghi đã gửi: chờ server trả lời, không huỷ giữa chừng được.")).size(12.0).color(p.fg3)));
        }
        return;
    }
    if let Some(plan) = &x.plan {
        ui.add_space(6.0);
        let mut close = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new(crate::i18n::t("Kế hoạch thực thi")).family(crate::theme::semibold()));
            if kit::icon_btn(ui, p, "x", crate::i18n::t("Về kết quả")).clicked() {
                close = true;
            }
        });
        match plan {
            Ok(n) => {
                egui::ScrollArea::both().id_salt("plan").auto_shrink(false).show(ui, |ui| crate::dbx::plan_ui(ui, p, n, 0));
            }
            Err(e) => {
                ui.label(RichText::new(e).color(err_col(p)));
            }
        }
        if close {
            x.plan = None;
        }
        return;
    }
    ui.add_space(6.0);
    let Some(res) = results.as_ref() else {
        // Nothing run yet: how to, where the rows will be.
        if t.error.is_none() {
            ui.add_space((ui.available_height() * 0.3).max(8.0));
            ui.vertical_centered(|ui| ui.label(RichText::new(format!("Ctrl+Enter · {}", crate::i18n::t("Chạy câu lệnh tại con trỏ hoặc đoạn đang chọn"))).color(p.fg3)));
        }
        return;
    };
    let no_sets = vec![];
    let sets = res["results"].as_array().unwrap_or(&no_sets);
    if sets.len() > 1 || x.failed.is_some() && !sets.is_empty() {
        result_tabs(ui, p, sets, result_idx, x.failed.as_ref());
        ui.add_space(4.0);
    }
    let idx = (*result_idx).min(sets.len().saturating_sub(1));
    let Some(set) = sets.get(idx) else { return };
    let cols: Vec<String> = set["columns"].as_array().map(|a| a.iter().map(|c| c["name"].as_str().unwrap_or("").to_string()).collect()).unwrap_or_default();
    let total = set["rows"].as_array().map_or(0, Vec::len);
    // Sort and filter in the grid, redone only when they or the results change.
    let key = (idx, x.sort.clone(), x.find.trim().to_lowercase(), x.gen);
    let local = !cols.is_empty() && (!key.1.is_empty() || !key.2.is_empty());
    if local && x.view.as_ref().is_none_or(|(k, _)| *k != key) {
        let rows = view_rows(&cols, set, &key.1, &key.2);
        let mut v = serde_json::Map::new();
        v.insert("columns".into(), set["columns"].clone());
        v.insert("rows".into(), Value::Array(rows));
        x.view = Some((key, Value::Object(v)));
    }
    // One plain read can be sent again with another limit; anything else keeps it for the next run.
    let again = x.ran_alone && !x.ran_write && x.batch.is_none() && x.failed.is_none() && x.ran.is_some();
    let mut new_limit = None;
    let shown_n = if local { x.view.as_ref().and_then(|(_, v)| v["rows"].as_array()).map_or(0, Vec::len) } else { total };
    line(ui, 30.0, |ui| {
        if let Some(m) = set["message"].as_str() {
            ui.label(RichText::new(m).color(p.fg2));
        }
        if let Some(a) = set["affected"].as_u64() {
            ui.label(RichText::new(crate::i18n::tf(format!("{a} dòng bị ảnh hưởng"))).color(p.fg2));
        }
        if !cols.is_empty() {
            let n = if shown_n == total { crate::i18n::tf(format!("{total} dòng")) } else { crate::i18n::tf(format!("{shown_n} / {total} bản ghi")) };
            ui.label(RichText::new(n).color(p.fg2));
        }
        // Not every answer has a time (a script's sets, some engines): no "null ms".
        if let Some(ms) = res["elapsed_ms"].as_f64() {
            ui.label(RichText::new(crate::dbx::fmt_ms(ms.max(0.0).round() as u64)).color(p.fg3));
        }
        let cut = set["truncated"].as_bool().unwrap_or(false);
        if cut || !cols.is_empty() && x.row_limit() != ROW_LIMIT {
            let limit = x.row_limit();
            let text = if cut { crate::i18n::tf(format!("Chỉ hiện {total} dòng đầu")) } else { crate::i18n::tf(format!("Giới hạn {limit} dòng")) };
            let tip = if again { "Đổi giới hạn số dòng và tải lại" } else { "Đổi giới hạn số dòng cho lần chạy sau" };
            let r = ui.link(RichText::new(text).size(12.0)).on_hover_text(crate::i18n::t(tip));
            egui::Popup::menu(&r).show(|ui| {
                for n in ROW_LIMITS {
                    if ui.selectable_label(n == limit, crate::i18n::tf(format!("{n} dòng"))).clicked() {
                        new_limit = Some(n).filter(|n| *n != limit);
                        ui.close();
                    }
                }
            });
        }
        if !cols.is_empty() {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // Beside the rows it writes (in the toolbar it took a row of its own).
                ui.add_enabled_ui(t.job.is_none(), |ui| {
                    let b = kit::btn(ui, p, "export", crate::i18n::t("Xuất")).on_hover_text(crate::i18n::t("Lưu kết quả đang xem (đã lọc, sắp xếp) ra file"));
                    egui::Popup::menu(&b).show(|ui| {
                        let table = set["_sql"].as_str().and_then(|s| crate::dbx::first_table(s, &engine)).unwrap_or_else(|| "result".to_string());
                        for (fmt, label, ext) in crate::dbx::EXPORT_AS {
                            if ui.button(label).clicked() {
                                ui.close();
                                let rows = view_rows(&cols, set, &x.sort, &x.find);
                                let types: Vec<String> = set["columns"].as_array().into_iter().flatten().map(|c| c["type_name"].as_str().unwrap_or("").to_string()).collect();
                                export_result(ctx, fmt, ext, &engine, &table, &cols, &types, &rows);
                            }
                        }
                        if ui.button("Excel").clicked() {
                            ui.close();
                            let rows = view_rows(&cols, set, &x.sort, &x.find);
                            let body = json!({ "columns": cols, "rows": rows, "format": "xlsx", "name": "result" });
                            if let Some(pend) = start_export(ctx, "result", "xlsx", "POST", "strata:/export/rows".into(), Some(body)) {
                                t.job = Some(("export", pend));
                            }
                        }
                    });
                });
                let find_id = egui::Id::NULL.with(("db-find", gid.as_str()));
                // Ctrl+F: to the filter box; Esc in it clears it.
                if ui.input(|i| i.modifiers.command && !i.modifiers.shift && i.key_pressed(egui::Key::F)) {
                    ui.ctx().memory_mut(|m| m.request_focus(find_id));
                }
                // Narrower when the counts and "Clear sort" leave less room.
                let w = (ui.available_width() - if x.sort.is_empty() { 4.0 } else { 130.0 }).clamp(90.0, 200.0);
                let r = ui.add(egui::TextEdit::singleline(&mut x.find).align(egui::Align2::LEFT_CENTER).id(find_id).hint_text(crate::i18n::t("Lọc dòng… (Ctrl+F)")).desired_width(w).min_size(egui::vec2(0.0, 30.0)));
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    x.find.clear();
                }
                if !x.sort.is_empty() && kit::flat_btn(ui, p, "x", crate::i18n::t("Bỏ sắp xếp")).clicked() {
                    x.sort.clear();
                }
            });
        }
    });
    // INSERTs copied from the result go into the table its statement reads: found once per result,
    // reading a long statement on every frame would freeze the window.
    let of = (idx, x.gen);
    if x.table.as_ref().is_none_or(|(k, _)| *k != of) {
        let from_ran = || {
            let (_, q) = x.ran.as_ref()?;
            let st = crate::dbx::statements(q, &engine);
            let (a, b) = *(if st.len() == sets.len() { st.get(idx) } else { st.first() })?;
            Some(q.chars().skip(a).take(b - a).collect::<String>())
        };
        let table = set["_sql"].as_str().map(str::to_string).or_else(from_ran).and_then(|s| crate::dbx::first_table(&s, &engine));
        x.table = Some((of, table.unwrap_or_else(|| "result".to_string())));
    }
    let table = x.table.as_ref().map_or("result", |t| t.1.as_str());
    let mut gout = GridOut::default();
    let shown = if local { x.view.as_ref().map_or(set, |(_, v)| v) } else { set };
    grid_ui_ex(ui, p, shown, ("query", gid.as_str()), &x.sort, &mut gout, None, (table, &engine));
    if let Some((c, desc, add)) = gout.sort {
        if gout.sort_as_is {
            x.sort = vec![(c, desc)];
        } else {
            sort_click(&mut x.sort, c, desc, add);
        }
    }
    if let Some(n) = new_limit {
        x.limit = n;
        // Checked once more: what was held for a confirmation is never sent from here.
        if let Some(q) = x.ran.as_ref().map(|r| r.1.clone()).filter(|q| again && !crate::dbx::is_write(q, &engine) && crate::dbx::dangers(q, &engine).is_empty()) {
            let body = json!({ "db": x.ran_db, "query": q, "max_rows": n });
            x.err_at = None;
            *req = Some(send_run(ctx, &conn, &engine, None, &format!("strata:/connections/{}/execute", enc(&conn)), body));
            t.error = None;
        }
    }
}

/// The editor's usual share of a query tab's height.
const SPLIT: f32 = 0.38;

/// The editor's height for its `share` of `room`: 90 px at least, and 150 px left for the results.
fn split_h(room: f32, share: f32) -> f32 {
    (room * share).clamp(90.0, (room - 150.0).max(90.0))
}

/// What a tab's body asks of the tool once drawn.
#[derive(Default)]
struct TabOut {
    /// Open an Elasticsearch index as a table: (connection, database, index).
    es_open: Option<(String, String, String)>,
    /// SQL for a new query tab: (connection, database, text).
    open_sql: Option<(String, Option<String>, String)>,
    /// Open a table on the row a foreign key points to: (connection, table and key).
    open_ref: Option<(String, RefOpen)>,
}

/// Can this tab go into its own window: query tabs and table tabs.
fn can_pop_out(kind: &TabKind) -> bool {
    matches!(kind, TabKind::Query { .. } | TabKind::Table { .. })
}

/// The window of a popped-out tab, as `kit::popup_window` names it for the key `("db-tab", n)`.
fn pop_viewport(n: u64) -> egui::ViewportId {
    kit::popup_viewport_id(&("db-tab", n))
}

/// The title of a tab's own window: "<tab> · <connection>", without the connection twice when
/// the tab's name already ends with it (query tabs are named "Truy vấn 1 · <connection>").
fn popup_title(title: &str, conn: &str) -> String {
    let title = title.trim();
    if conn.is_empty() || title == conn || title.ends_with(&format!(" · {conn}")) {
        title.to_string()
    } else {
        format!("{title} · {conn}")
    }
}

/// How many closed query tabs Ctrl+Shift+T can bring back.
const CLOSED_MAX: usize = 20;

/// What a tab is doing whose outcome would not be told once it is closed: "run" (a script, or a
/// statement that may write), "save" (row changes or an import) or "export"; not something waiting
/// for a confirmation, which was not sent.
fn tab_running(t: &Tab) -> Option<&'static str> {
    if let Some((k @ ("save" | "export"), _)) = &t.job {
        return Some(*k);
    }
    let run = matches!(&t.kind, TabKind::Query { req: Some(_), x, .. } if x.batch.is_some() || x.block.is_some() || x.ran_write);
    run.then_some("run")
}

/// Closing the tab would lose something: it is asked about first, and left open by the closes of
/// several tabs.
fn keeps_open(t: &Tab) -> bool {
    t.edit.unsaved() > 0 || tab_running(t).is_some()
}

/// What a closed tab leaves for Ctrl+Shift+T: a query tab with some text.
fn closed_buffer(t: &Tab) -> Option<crate::dbx::Buffer> {
    match &t.kind {
        TabKind::Query { db, sql, .. } if !sql.trim().is_empty() => Some(crate::dbx::Buffer { conn: t.conn.clone(), db: db.clone(), title: t.title.clone(), sql: sql.clone() }),
        _ => None,
    }
}

/// Keeps a closed tab (newest last), at most `CLOSED_MAX`: the same text closed again moves up.
fn push_closed(list: &mut Vec<crate::dbx::Buffer>, b: crate::dbx::Buffer) {
    list.retain(|x| !(x.conn == b.conn && x.sql == b.sql));
    list.push(b);
    if list.len() > CLOSED_MAX {
        list.drain(..list.len() - CLOSED_MAX);
    }
}

/// "Close tabs to the right" of tab `i`: which tabs go (those after `i` not marked `stay`), and
/// the active tab's new index (tab `i` when the active one goes).
fn close_right_plan(stay: &[bool], i: usize, active: usize) -> (Vec<bool>, usize) {
    let gone: Vec<bool> = stay.iter().enumerate().map(|(k, s)| k > i && !s).collect();
    let active = if gone.get(active).copied().unwrap_or(true) { i } else { active - gone[..active].iter().filter(|g| **g).count() };
    (gone, active)
}

/// The "recently closed" menu: at most `max` closed tabs whose connection still exists (`live`),
/// newest first, as (index in `list`, label, SQL for the hover). The label is the tab's name, else
/// the first line of its SQL, cut to 48 characters.
fn closed_menu(list: &[crate::dbx::Buffer], live: impl Fn(&str) -> bool, max: usize) -> Vec<(usize, String, String)> {
    list.iter()
        .enumerate()
        .rev()
        .filter(|(_, b)| live(&b.conn))
        .take(max)
        .map(|(k, b)| {
            let name = b.title.trim();
            let name = if name.is_empty() { b.sql.trim().lines().next().unwrap_or("").trim() } else { name };
            let label = if name.chars().count() > 48 { format!("{}…", name.chars().take(47).collect::<String>()) } else { name.to_string() };
            (k, label, short_sql(&b.sql))
        })
        .collect()
}

/// The next tab after `from` (or before it, `fwd` false), wrapping, that is not in its own
/// window: `from` itself when it is the only one, `None` when every tab is popped out.
fn step_shown(popped: &[bool], from: usize, fwd: bool) -> Option<usize> {
    let n = popped.len();
    (1..=n).map(|k| if fwd { (from + k) % n } else { (from + n - k) % n }).find(|&j| !popped[j])
}

/// Draws one tab: its content and its held-write confirmation. The same for the main view and
/// for the tab's own window (`ctx` and `ui` are then that window's: its input, focus and dialogs).
fn tab_body(ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, tab: &mut Tab, conns: &[(String, String, String)]) -> TabOut {
    let mut out = TabOut::default();
    let env = crate::dbx::env_of(&tab.conn);
    // Production: a red frame around the tab, as DataGrip and TablePlus do.
    let stroke = if env == "prod" { egui::Stroke::new(2.0, crate::dbx::env_color("prod").unwrap_or(Color32::RED)) } else { egui::Stroke::NONE };
    egui::Frame::new().inner_margin(10).stroke(stroke).show(ui, |ui| {
        if env == "prod" {
            ui.set_min_height(ui.available_height());
        }
        // A query tab shows its error itself, with the line it points to.
        if let Some(e) = tab.error.clone().filter(|_| !matches!(tab.kind, TabKind::Query { .. })) {
            // The same box as an error in a query tab.
            egui::Frame::new().fill(kit::RED.gamma_multiply(0.08)).stroke(egui::Stroke::new(1.0, kit::RED.gamma_multiply(0.5))).corner_radius(6).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    // The message wraps in the room left of the close button (else it pushed it off).
                    let w = (ui.available_width() - 34.0).max(80.0);
                    ui.vertical(|ui| {
                        ui.set_width(w);
                        ui.add_space(3.0);
                        ui.add(egui::Label::new(RichText::new(e.trim_start_matches("error returned from database: ")).monospace().size(12.0).color(err_col(p))).wrap());
                    });
                    if kit::icon_btn(ui, p, "x", crate::i18n::t("Đóng thông báo")).clicked() {
                        tab.error = None;
                    }
                });
            });
            ui.add_space(4.0);
        }
        if let TabKind::Elastic(v) = &mut tab.kind {
            if let Some(crate::elastic::EsAct::OpenIndex(db, index)) = v.ui(ui, p, ctx) {
                out.es_open = Some((tab.conn.clone(), db, index));
            }
        } else if let TabKind::Er(v) = &mut tab.kind {
            er_ui(ui, p, ctx, v);
        } else if let TabKind::Compare(v) = &mut tab.kind {
            if let Some(sql) = compare_ui(ui, p, ctx, v, conns) {
                out.open_sql = Some((v.dst.0.clone(), Some(v.dst.1.clone()), sql));
            }
        } else if matches!(tab.kind, TabKind::Table { .. }) {
            let (sql, to) = table_tab_ui(ui, p, ctx, tab);
            out.open_sql = sql.map(|(db, sql)| (tab.conn.clone(), Some(db), sql));
            out.open_ref = to.map(|r| (tab.conn.clone(), r));
        } else {
            let mut nt = None;
            query_tab_ui(ui, p, ctx, tab, &mut nt);
            if let Some((db, sql)) = nt {
                out.open_sql = Some((tab.conn.clone(), db, sql));
            }
        }
    });
    if let Some(g) = tab.guard.as_ref() {
        match guard_ui(ctx, p, g) {
            Some(true) => {
                let g = tab.guard.take().unwrap();
                // The run's time starts now, when it is sent, not when Run was pressed (the
                // wait for this confirmation is not part of it).
                if let TabKind::Query { x, .. } = &mut tab.kind {
                    let now = ctx.input(|i| i.time);
                    restart_hist(&mut x.hist, now);
                }
                match (&mut tab.kind, g.kind) {
                    (TabKind::Query { req, results, x, .. }, "script") => *req = batch_start(ctx, x, &tab.engine, results),
                    (TabKind::Query { req, x, .. }, "query") => *req = Some(send_run(ctx, &tab.conn, &tab.engine, x.block.as_deref(), &g.path, g.body)),
                    (_, k) => tab.job = Some((k, backend::post(ctx, &g.path, g.body))),
                }
            }
            Some(false) => {
                if let TabKind::Query { x, .. } = &mut tab.kind {
                    x.batch = None;
                    x.block = None;
                    tab.note = None;
                    // Not sent: nothing to note on its history entry.
                    x.hist = None;
                } else {
                    // A held save or import: its "Importing…" note would stay forever.
                    tab.note = Some((crate::i18n::t("Đã huỷ").to_string(), false));
                }
                tab.guard = None;
            }
            None => {}
        }
    }
    out
}

/// What a run of `q` (starting at char `base`) sends when it holds exactly one statement: that
/// statement and its offset, when the raw text differs from it (DELIMITER lines, comments around
/// it); else the text as it is.
fn single_stmt(base: usize, q: &str, stmts: &[(usize, String)]) -> (usize, String) {
    match stmts {
        [(at, st)] if st.trim() != q.trim() && !st.trim().is_empty() => (*at, st.clone()),
        _ => (base, q.to_string()),
    }
}

/// A held run is sent: its history timing starts at `now`.
fn restart_hist(hist: &mut Option<(String, f64)>, now: f64) {
    if let Some((_, at)) = hist.as_mut() {
        *at = now;
    }
}

/// How a pick from the history or the saved list lands (see `into_new_tab`).
const PICK_HINT: &str = "Bấm: đưa vào editor (editor đang có câu khác thì mở tab mới) · Ctrl+bấm: luôn mở tab mới";

/// A query picked from the history or the saved list goes into a new tab (instead of replacing
/// the editor) when Ctrl is held or the editor holds other text, which would otherwise be lost.
fn into_new_tab(editor: &str, picked: &str, ctrl: bool) -> bool {
    ctrl || !editor.trim().is_empty() && editor.trim() != picked.trim()
}

/// A statement for a tooltip: at most 14 lines.
fn short_sql(q: &str) -> String {
    let q = q.trim();
    let n = q.lines().count();
    let mut s: String = q.lines().take(14).collect::<Vec<_>>().join("\n");
    if n > 14 {
        s.push_str("\n…");
    }
    s
}

/// The result tabs of a run: one per result set ("2. UPDATE" for a statement of a script), the
/// statement on hover; a statement that failed gets a red tab after them.
fn result_tabs(ui: &mut egui::Ui, p: &Palette, sets: &[Value], idx: &mut usize, failed: Option<&(usize, usize, String)>) {
    let chip = |ui: &mut egui::Ui, label: &str, on: bool, color: Option<Color32>| -> egui::Response {
        let font = egui::FontId::proportional(12.5);
        let w = ui.fonts_mut(|f| f.layout_no_wrap(label.to_string(), font.clone(), p.fg).size().x) + 22.0;
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 26.0), egui::Sense::click());
        let (h, _) = kit::anim(ui, &resp);
        if on {
            ui.painter().rect_filled(rect, 6.0, kit::accent_bg(p));
        } else {
            ui.painter().rect(rect, 6.0, p.bg3.gamma_multiply(h), egui::Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
        }
        let fg = color.unwrap_or(if on { p.accent } else { kit::mix(p.fg2, p.fg, h) });
        ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, label, font, fg);
        resp
    };
    egui::ScrollArea::horizontal().id_salt("result-sets").show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (i, s) in sets.iter().enumerate() {
                let r = chip(ui, &crate::dbx::set_label(i, s), i == *idx, None);
                let r = match s["_sql"].as_str() {
                    Some(q) => r.on_hover_ui(|ui| {
                        ui.set_max_width(560.0);
                        ui.label(RichText::new(short_sql(q)).monospace().size(12.0));
                    }),
                    None => r,
                };
                if r.clicked() {
                    *idx = i;
                }
            }
            if let Some((n, of, q)) = failed {
                chip(ui, &format!("{n}. {} ✕", crate::dbx::verb(q)), false, Some(err_col(p))).on_hover_ui(|ui| {
                    ui.set_max_width(560.0);
                    ui.label(RichText::new(crate::i18n::tf(format!("Câu lệnh {n}/{of} lỗi; các câu sau không chạy"))).color(err_col(p)));
                    ui.label(RichText::new(short_sql(q)).monospace().size(12.0));
                });
            }
        });
    });
}

/// A header click on a sort list: Shift adds the column; a third click on the only sorted column
/// (descending) clears it.
fn sort_click(sort: &mut Vec<(String, bool)>, c: String, desc: bool, add: bool) {
    if add {
        match sort.iter_mut().find(|s| s.0 == c) {
            Some(s) => s.1 = desc,
            None => sort.push((c, desc)),
        }
    } else if sort.len() == 1 && sort[0].0 == c && sort[0].1 {
        sort.clear();
    } else {
        *sort = vec![(c, desc)];
    }
}

/// Selection, keyboard focus and value viewer of a result grid, kept in egui memory.
#[derive(Clone, Default)]
struct GridSel {
    /// Where the selection started and the cursor cell: (row, column).
    anchor: (usize, usize),
    cur: (usize, usize),
    on: bool,
    /// Rows × columns it was made in; other data drops it.
    shape: (usize, usize),
    /// Scroll the cursor cell into view.
    reveal: bool,
    /// The value viewer: (row, column, text, editable).
    view: Option<(usize, usize, String, bool)>,
    /// The viewer shows JSON as stored instead of indented.
    raw: bool,
    /// The row detail panel (the cursor row as a form) is open, and its field filter.
    form: bool,
    form_q: String,
    /// Statistics of the selected cells, with what they were counted for (see `stats_key`).
    stats: Option<(StatsKey, crate::dbx::SelStats)>,
    /// Bumped by "fit every column": the column widths start again from the content.
    fit: u32,
}

/// (bounds of the selection, rows buffer address, rows shown, pending edits): the cached
/// statistics hold while it stays the same.
type StatsKey = ((usize, usize, usize, usize), usize, usize, usize);

impl GridSel {
    /// (first row, last row, first column, last column).
    fn bounds(&self) -> (usize, usize, usize, usize) {
        (self.anchor.0.min(self.cur.0), self.anchor.0.max(self.cur.0), self.anchor.1.min(self.cur.1), self.anchor.1.max(self.cur.1))
    }

    fn has(&self, r: usize, c: usize) -> bool {
        let (r0, r1, c0, c1) = self.bounds();
        self.on && (r0..=r1).contains(&r) && (c0..=c1).contains(&c)
    }

    /// Moves the cursor; `extend` (Shift) keeps the anchor.
    fn set(&mut self, to: (usize, usize), extend: bool) {
        self.cur = to;
        if !extend || !self.on {
            self.anchor = to;
        }
        self.on = true;
    }

    /// Selects column `c` from the first row to `last_row`; `extend` (Shift) reaches from the
    /// anchor's column. The cursor goes to the top of the column.
    fn select_col(&mut self, c: usize, last_row: usize, extend: bool) {
        let from = if extend && self.on { self.anchor.1 } else { c };
        self.anchor = (last_row, from);
        self.cur = (0, c);
        self.on = true;
    }
}

/// The Delete key on rows `r0..=r1` of an editable grid with `loaded` rows from the table: rows of
/// a keyed table are marked for deletion (or unmarked, when all of them already are), new rows are
/// dropped. Nothing is written until Save. Returns how many rows changed.
fn apply_delete(e: &mut Edit, r0: usize, r1: usize, loaded: usize, keyed: bool) -> usize {
    let old: Vec<usize> = if keyed { (r0..=r1).filter(|r| *r < loaded).collect() } else { vec![] };
    if !old.is_empty() && old.iter().all(|r| e.deletes.contains(r)) {
        for r in &old {
            e.deletes.remove(r);
        }
    } else {
        e.deletes.extend(old.iter().copied());
    }
    let new: Vec<usize> = (r0..=r1).filter_map(|r| r.checked_sub(loaded)).filter(|k| *k < e.inserts.len()).collect();
    for k in new.iter().rev() {
        e.inserts.remove(*k);
    }
    if !new.is_empty() {
        e.editing = None;
    }
    old.len() + new.len()
}

/// The value a grid cell shows: a pending edit, a new row's value, or the loaded one.
fn shown_value(rows: &[Value], e: Option<&Edit>, i: usize, ci: usize) -> Value {
    let loaded = || rows.get(i).map_or(Value::Null, |r| r[ci].clone());
    match (e, i.checked_sub(rows.len())) {
        (Some(e), Some(k)) => e.inserts.get(k).and_then(|r| r.get(ci).cloned().flatten()).unwrap_or(Value::Null),
        (Some(e), None) => e.cells.get(&(i, ci)).cloned().unwrap_or_else(loaded),
        (None, _) => loaded(),
    }
}

/// Row `i` as indented JSON, column name → the value shown (pending edits included).
fn row_json(cols: &[String], rows: &[Value], e: Option<&Edit>, i: usize) -> String {
    let vals: Vec<Value> = (0..cols.len()).map(|c| shown_value(rows, e, i, c)).collect();
    serde_json::to_string_pretty(&crate::dbx::row_object(cols, &Value::Array(vals))).unwrap_or_default()
}

/// What a copy key asks for: Ctrl+C (egui's Copy event) is `Some(false)`, plain TSV; Ctrl+Shift+C
/// (no Copy event, a C key with Ctrl and Shift) is `Some(true)`, TSV with the column names.
fn copy_kind(copy_event: bool, cmd: bool, shift: bool, c_key: bool) -> Option<bool> {
    if cmd && shift && (c_key || copy_event) {
        Some(true)
    } else if copy_event {
        Some(false)
    } else {
        None
    }
}

/// A cell can be typed in: an editable grid, a new row or a keyed table, not a deleted row.
fn editable(edit: &Option<(&mut Edit, bool)>, loaded: usize, r: usize) -> bool {
    edit.as_ref().is_some_and(|(e, keyed)| (r >= loaded || *keyed) && !e.deletes.contains(&r))
}

/// Where the text of the one cell copied last is kept (see `same_cell`).
fn one_cell_id() -> egui::Id {
    egui::Id::NULL.with("db-one-cell")
}

/// Copies the text of one cell, remembering that it is one.
fn copy_cell(ctx: &egui::Context, text: String) {
    ctx.data_mut(|d| d.insert_temp(one_cell_id(), Some(text.clone())));
    ctx.copy_text(text);
}

/// The selected cells as text: one cell as it is, several as TSV, or in `fmt` with the names.
#[allow(clippy::too_many_arguments)]
fn sel_text(s: &GridSel, rows: &[Value], e: Option<&Edit>, cols: &[String], total: usize, fmt: Option<crate::dbx::CopyAs>, table: &str, engine: &str) -> String {
    let (r0, r1, c0, c1) = s.bounds();
    let (r1, c1) = (r1.min(total.saturating_sub(1)), c1.min(cols.len().saturating_sub(1)));
    let cells: Vec<Vec<Value>> = (r0..=r1).map(|r| (c0..=c1).map(|c| shown_value(rows, e, r, c)).collect()).collect();
    match fmt {
        None if r0 == r1 && c0 == c1 => cells.first().and_then(|r| r.first()).map(cell_text).unwrap_or_default(),
        None => crate::dbx::copy_as(crate::dbx::CopyAs::Tsv, engine, table, &cols[c0..=c1], &cells, false),
        Some(f) => crate::dbx::copy_as(f, engine, table, &cols[c0..=c1], &cells, true),
    }
}

/// The distinct values of a column as an SQL list, "(1, 2, 'a')", in the order first seen, with
/// how many: numbers and booleans bare, everything else quoted (a text "42" stays '42', which
/// every engine compares with a text column). NULLs are left out (IN never matches them).
fn in_list(vals: &[Value]) -> (String, usize) {
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<String> = vec![];
    for v in vals {
        let lit = match v {
            Value::Null => continue,
            Value::Number(n) => n.to_string(),
            Value::Bool(b) => if *b { "TRUE".to_string() } else { "FALSE".to_string() },
            other => format!("'{}'", cell_text(other).replace('\'', "''")),
        };
        if seen.insert(lit.clone()) {
            out.push(lit);
        }
    }
    let n = out.len();
    (format!("({})", out.join(", ")), n)
}

/// A result grid that is not a table's data (see `grid_ui_ex`).
pub(crate) fn grid_ui(ui: &mut egui::Ui, p: &Palette, rs: &Value, id: (&str, &str), sort: &[(String, bool)], out: &mut GridOut, edit: Option<(&mut Edit, bool)>) {
    grid_ui_ex(ui, p, rs, id, sort, out, edit, ("result", ""));
}

/// Result grid: column headers (click to sort when `sort` applies), NULL shown dimmed. Cells are
/// selected by click, Shift+click, the row number or the keyboard (arrows, Tab, Home / End, Page
/// keys, Ctrl+A; Esc drops it), copied with Ctrl+C (TSV), Ctrl+Shift+C (TSV with the column names)
/// or as CSV / JSON / INSERT / Markdown, and shown in a viewer (long text, JSON) with Shift+Enter
/// or a double-click. With `edit`, cells are edited by double-click, Enter or F2 (Esc cancels the
/// edit) and rows can be added and deleted (`keyed`: the table has a primary
/// key, so existing rows can change). `copy`: (table, engine) for copied INSERTs.
#[allow(clippy::too_many_arguments)]
pub(crate) fn grid_ui_ex(ui: &mut egui::Ui, p: &Palette, rs: &Value, id: (&str, &str), sort: &[(String, bool)], out: &mut GridOut, mut edit: Option<(&mut Edit, bool)>, copy: (&str, &str)) {
    let cols: Vec<String> = rs["columns"].as_array().map(|a| a.iter().map(|c| c["name"].as_str().unwrap_or("").to_string()).collect()).unwrap_or_default();
    let types: Vec<String> = rs["columns"].as_array().map(|a| a.iter().map(|c| c["type_name"].as_str().unwrap_or("").to_string()).collect()).unwrap_or_default();
    let no_rows = vec![];
    let rows: &Vec<Value> = rs["rows"].as_array().unwrap_or(&no_rows);
    if cols.is_empty() {
        return;
    }
    let n_ins = edit.as_ref().map_or(0, |e| e.0.inserts.len());
    let (total, ncols) = (rows.len() + n_ins, cols.len());
    let warn = kit::AMBER;
    // Server-side filters exist only for a table's data, and the quick ones are SQL.
    let filterable = edit.is_some() && is_sql(copy.1);
    let mut commit: Option<(usize, usize, Value)> = None;
    // The cell typed in was left (its value, when changed, is in `commit`), and was drawn at all.
    let mut left = false;
    let mut edit_drawn = false;
    // Tab in a cell: the next one to type in.
    let mut next_edit: Option<(usize, usize)> = None;
    // One value for every editable cell of a range (first row, last row, first column, last column).
    let mut fill: Option<((usize, usize, usize, usize), Value)> = None;
    let fks = std::mem::take(&mut out.fks);
    // A cell put back to its loaded value (from its menu).
    let mut reverted = false;
    let sel_id = egui::Id::NULL.with(("grid-sel", id));
    let mut s: GridSel = ui.ctx().data(|d| d.get_temp(sel_id)).unwrap_or_default();
    if s.shape != (rows.len(), ncols) {
        s = GridSel { shape: (rows.len(), ncols), form: s.form, form_q: std::mem::take(&mut s.form_q), fit: s.fit, ..Default::default() };
    }
    let last = (total.saturating_sub(1), ncols - 1);
    // Test switch DEVSUITE_NATIVE_DB_SEL=cells|form|view: selects a few cells (with the row detail
    // panel, or the value viewer).
    let mut demo_view = false;
    if total > 0 {
        static DEMO: std::sync::Once = std::sync::Once::new();
        if let Ok(m) = std::env::var("DEVSUITE_NATIVE_DB_SEL") {
            DEMO.call_once(|| {
                s.anchor = (1, 0);
                s.cur = (4.min(last.0), 2.min(last.1));
                s.on = true;
                s.form = m == "form";
                demo_view = m == "view";
            });
        }
    }
    s.cur = (s.cur.0.min(last.0), s.cur.1.min(last.1));
    s.anchor = (s.anchor.0.min(last.0), s.anchor.1.min(last.1));
    s.on &= total > 0;
    // An invisible widget over the grid takes the keyboard focus, so arrows, Tab and Ctrl+C reach it.
    ui.interact(ui.available_rect_before_wrap(), sel_id, egui::Sense::focusable_noninteractive());
    let focused = ui.ctx().memory(|m| m.has_focus(sel_id));
    if focused {
        ui.ctx().memory_mut(|m| m.set_focus_lock_filter(sel_id, egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: false }));
    }
    let sel_fill = if focused { p.sel } else { p.sel.gamma_multiply(0.6) };
    let mut focus = false;
    // A row just added is the last one, often far below: go to it.
    if let Some((e, _)) = edit.as_mut() {
        if std::mem::take(&mut e.added) && !e.inserts.is_empty() {
            s.set((last.0, 0), false);
            s.reveal = true;
            focus = true;
        }
    }
    let mut copy_req: Option<Option<crate::dbx::CopyAs>> = None;
    let mut view_req: Option<(usize, usize)> = demo_view.then_some(s.cur);
    let mut next_row: Option<(usize, usize)> = None;
    // Rows to delete (Delete key, row menu) and a column to select (Ctrl+click on its header).
    let mut del_rows: Option<(usize, usize)> = None;
    let mut col_sel: Option<(usize, bool)> = None;
    let editing = edit.as_ref().is_some_and(|e| e.0.editing.is_some());
    if focused && !editing && s.view.is_none() && total > 0 {
        let (r, c) = s.cur;
        if edit.is_some() && s.on && ui.input(|i| i.key_pressed(egui::Key::Delete)) {
            let (r0, r1, _, _) = s.bounds();
            del_rows = Some((r0, r1));
        }
        if ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::D)) {
            s.form = !s.form;
        }
        let (mv, extend, copy_key, edit_key, view_key, all, esc) = ui.input(|i| {
            use egui::Key;
            let (sh, cmd) = (i.modifiers.shift, i.modifiers.command);
            let k = |key: Key| i.key_pressed(key);
            let tab = k(Key::Tab);
            let mv = if k(Key::ArrowDown) {
                Some((if cmd { last.0 } else { (r + 1).min(last.0) }, c))
            } else if k(Key::ArrowUp) {
                Some((if cmd { 0 } else { r.saturating_sub(1) }, c))
            } else if k(Key::ArrowRight) || tab && !sh {
                Some((r, if cmd { last.1 } else { (c + 1).min(last.1) }))
            } else if k(Key::ArrowLeft) || tab && sh {
                Some((r, if cmd { 0 } else { c.saturating_sub(1) }))
            } else if k(Key::PageDown) {
                Some(((r + 20).min(last.0), c))
            } else if k(Key::PageUp) {
                Some((r.saturating_sub(20), c))
            } else if k(Key::Home) {
                Some((if cmd { 0 } else { r }, 0))
            } else if k(Key::End) {
                Some((if cmd { last.0 } else { r }, last.1))
            } else {
                None
            };
            let copy = copy_kind(i.events.iter().any(|e| matches!(e, egui::Event::Copy)), cmd, sh, k(Key::C));
            (mv, sh && !tab, copy, k(Key::F2) || k(Key::Enter) && !sh, k(Key::Enter) && sh, cmd && k(Key::A), k(Key::Escape))
        });
        if let Some(to) = mv {
            s.set(to, extend);
            s.reveal = true;
        }
        // Esc: drop the selection.
        if esc {
            s.on = false;
        }
        if all {
            s.anchor = (0, 0);
            s.cur = last;
            s.on = true;
        }
        // Ctrl+C: TSV (one cell as it is); Ctrl+Shift+C: TSV with the column names.
        if let Some(header) = copy_key {
            copy_req = Some(header.then_some(crate::dbx::CopyAs::Tsv));
        }
        // F4: the row this foreign key points to.
        if s.on && ui.input(|i| i.key_pressed(egui::Key::F4)) {
            out.goto = fks.iter().position(|f| f.cols.contains(&cols[s.cur.1])).map(|k| (s.cur.0, k));
        }
        // Ctrl+V: cells from a spreadsheet or a grid.
        let pasted = ui.input(|i| i.events.iter().find_map(|e| if let egui::Event::Paste(t) = e { Some(t.clone()) } else { None }));
        if let (Some(text), Some((e, keyed)), true) = (pasted, edit.as_mut(), s.on) {
            let copied = ui.ctx().data(|d| d.get_temp::<Option<String>>(one_cell_id())).flatten();
            let (n, added, skipped) = match same_cell(copied, &text) {
                Some(t) => paste_rows(e, rows, &types, s.bounds(), *keyed, &[vec![t]]),
                None => paste_cells(e, rows, &types, s.bounds(), *keyed, &text),
            };
            s.stats = None;
            ui.ctx().request_repaint();
            if n > 0 && skipped > 0 {
                // Said even when the rest went in: a new row would be saved without its binary cells.
                let m = if added > 0 {
                    crate::i18n::tf(format!("Đã dán vào {n} ô, thêm {added} dòng, bỏ qua {skipped} ô không sửa được hoặc nhị phân; bấm Lưu để ghi vào bảng"))
                } else {
                    crate::i18n::tf(format!("Đã dán vào {n} ô, bỏ qua {skipped} ô không sửa được hoặc nhị phân; bấm Lưu để ghi vào bảng"))
                };
                kit::toast(ui.ctx(), kit::Kind::Info, m);
            } else if n > 0 && added > 0 {
                kit::toast(ui.ctx(), kit::Kind::Ok, crate::i18n::tf(format!("Đã dán vào {n} ô, thêm {added} dòng; bấm Lưu để ghi vào bảng")));
            } else if n > 0 {
                kit::toast(ui.ctx(), kit::Kind::Ok, crate::i18n::tf(format!("Đã dán vào {n} ô; bấm Lưu để ghi vào bảng")));
            } else if skipped > 0 {
                kit::toast(ui.ctx(), kit::Kind::Info, crate::i18n::t("Không dán được: các ô này không sửa được (bảng không có khoá chính, dòng đang chờ xoá, hoặc dữ liệu nhị phân)"));
            }
        }
        if edit_key && s.on {
            let cur = shown_value(rows, edit.as_ref().map(|e| &*e.0), s.cur.0, s.cur.1);
            if editable(&edit, rows.len(), s.cur.0) && !is_bin(&types[s.cur.1], &cur) {
                let v = cell_text(&cur);
                if v.contains('\n') {
                    // Several lines do not fit a one-line box.
                    view_req = Some(s.cur);
                } else if let Some((e, _)) = edit.as_mut() {
                    e.editing = Some((s.cur.0, s.cur.1, v, false));
                    // It may have been scrolled away.
                    s.reveal = true;
                }
            } else {
                view_req = Some(s.cur);
            }
        }
        if view_key && s.on {
            view_req = Some(s.cur);
        }
    }
    // The row detail panel: the cursor row as a form (hidden while the grid is too narrow for it).
    if s.form && ui.available_width() >= 620.0 {
        egui::Panel::right(sel_id.with("form"))
            .resizable(true)
            .default_size(320.0)
            .size_range(240.0..=560.0)
            .frame(egui::Frame::new().fill(p.bg2).stroke(egui::Stroke::new(1.0, p.border)).inner_margin(10))
            .show(ui, |ui| {
                let r = s.cur.0;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let title = if s.on && total > 0 { crate::i18n::tf(format!("Dòng {} / {}", r + 1, total)) } else { crate::i18n::t("Chi tiết dòng").to_string() };
                    ui.label(RichText::new(title).family(crate::theme::semibold()));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if kit::icon_btn(ui, p, "close", crate::i18n::t("Đóng bảng chi tiết (Ctrl+D)")).clicked() {
                            s.form = false;
                        }
                        if s.on && total > 0 {
                            if ui.add_enabled(r < rows.len(), |ui: &mut egui::Ui| kit::icon_btn(ui, p, "copy", crate::i18n::t("Sao chép dòng dạng JSON (tên cột → giá trị)"))).clicked() && r < rows.len() {
                                ui.ctx().copy_text(row_json(&cols, rows, edit.as_ref().map(|e| &*e.0), r));
                                kit::toast(ui.ctx(), kit::Kind::Ok, crate::i18n::t("Đã sao chép dòng"));
                            }
                            if ui.add_enabled(r < last.0, |ui: &mut egui::Ui| kit::icon_btn(ui, p, "arrow-down", crate::i18n::t("Dòng sau"))).clicked() && r < last.0 {
                                s.set((r + 1, s.cur.1), false);
                                s.reveal = true;
                            }
                            if ui.add_enabled(r > 0, |ui: &mut egui::Ui| kit::icon_btn(ui, p, "arrow-up", crate::i18n::t("Dòng trước"))).clicked() && r > 0 {
                                s.set((r - 1, s.cur.1), false);
                                s.reveal = true;
                            }
                        }
                    });
                });
                if !s.on || total == 0 {
                    ui.add_space(20.0);
                    ui.vertical_centered(|ui| ui.label(RichText::new(crate::i18n::t("Chọn một ô để xem cả dòng ở đây")).color(p.fg3)));
                    return;
                }
                ui.add(egui::TextEdit::singleline(&mut s.form_q).align(egui::Align2::LEFT_CENTER).hint_text(crate::i18n::t("Lọc trường…")).desired_width(f32::INFINITY).min_size(egui::vec2(0.0, 30.0)));
                ui.add_space(4.0);
                let q = s.form_q.trim().to_lowercase();
                let r = s.cur.0;
                let mut pick = None;
                egui::ScrollArea::vertical().id_salt("form-fields").auto_shrink([false, false]).show(ui, |ui| {
                    let mut any = false;
                    for (ci, c) in cols.iter().enumerate().filter(|(_, c)| q.is_empty() || c.to_lowercase().contains(&q)) {
                        any = true;
                        let v = shown_value(rows, edit.as_ref().map(|e| &*e.0), r, ci);
                        let cur = s.cur.1 == ci;
                        egui::Frame::new().fill(if cur { kit::accent_bg(p) } else { Color32::TRANSPARENT }).corner_radius(6).inner_margin(egui::Margin::symmetric(6, 4)).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(c).family(crate::theme::semibold()).size(12.5).color(if cur { p.accent } else { p.fg2 }));
                                if !types[ci].is_empty() {
                                    ui.label(RichText::new(&types[ci]).size(11.0).color(p.fg3));
                                }
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if kit::icon_btn(ui, p, "copy", crate::i18n::t("Sao chép giá trị")).clicked() {
                                        copy_cell(ui.ctx(), cell_text(&v));
                                    }
                                });
                            });
                            let text = match &v {
                                Value::Null => RichText::new("NULL").italics().color(p.fg3),
                                Value::String(t) => RichText::new(if t.chars().count() > 2000 { t.chars().take(2000).chain(['…']).collect::<String>() } else { t.clone() }).monospace(),
                                other => RichText::new(other.to_string()).monospace(),
                            };
                            let resp = ui.add(egui::Label::new(text).wrap().sense(egui::Sense::click())).on_hover_text(crate::i18n::t("Bấm: chọn ô · bấm đúp: xem / sửa giá trị"));
                            if resp.clicked() {
                                pick = Some((ci, false));
                            }
                            if resp.double_clicked() {
                                pick = Some((ci, true));
                            }
                        });
                    }
                    if !any {
                        ui.label(RichText::new(crate::i18n::t("Không có trường nào khớp")).color(p.fg3));
                    }
                });
                if let Some((ci, open)) = pick {
                    s.set((r, ci), false);
                    s.reveal = true;
                    focus = true;
                    if open {
                        view_req = Some((r, ci));
                    }
                }
            });
    }
    // The footer under the grid: count, sum, average, min and max of the selected cells.
    let before = (s.on, s.bounds());
    if s.on && total > 0 {
        let (r0, r1, c0, c1) = s.bounds();
        let (r1, c1) = (r1.min(total - 1), c1.min(ncols - 1));
        let n_cells = (r1 + 1 - r0) * (c1 + 1 - c0);
        if n_cells > 1 && n_cells <= 1_000_000 {
            let e = edit.as_ref().map(|e| &*e.0);
            let key: StatsKey = ((r0, r1, c0, c1), rows.as_ptr() as usize, total, e.map_or(0, |e| e.cells.len()));
            if s.stats.as_ref().is_none_or(|(k, _)| *k != key) {
                let cells: Vec<Value> = (r0..=r1).flat_map(|r| (c0..=c1).map(move |c| (r, c))).map(|(r, c)| shown_value(rows, e, r, c)).collect();
                s.stats = Some((key, crate::dbx::sel_stats(cells.iter())));
            }
            if let Some((_, st)) = s.stats.clone() {
                egui::Panel::bottom(sel_id.with("stats")).frame(egui::Frame::new().fill(p.bg2).inner_margin(egui::Margin::symmetric(8, 3))).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let item = |ui: &mut egui::Ui, label: &str, value: String, raw: String| {
                            ui.label(RichText::new(label).size(11.5).color(p.fg3));
                            let r = ui.add(egui::Label::new(RichText::new(&value).size(12.0).monospace().color(p.fg)).sense(egui::Sense::click()));
                            if r.on_hover_text(crate::i18n::t("Bấm để sao chép")).clicked() {
                                ui.ctx().copy_text(raw);
                                kit::toast(ui.ctx(), kit::Kind::Ok, crate::i18n::tf(format!("Đã sao chép {value}")));
                            }
                            ui.add_space(8.0);
                        };
                        item(ui, crate::i18n::t("Ô"), st.cells.to_string(), st.cells.to_string());
                        item(ui, crate::i18n::t("Không NULL"), st.filled.to_string(), st.filled.to_string());
                        if st.nums > 0 {
                            if st.nums != st.filled {
                                item(ui, crate::i18n::t("Số"), st.nums.to_string(), st.nums.to_string());
                            }
                            let [sum, min, max] = st.totals();
                            item(ui, crate::i18n::t("Tổng"), sum.0, sum.1);
                            let avg = st.avg().unwrap_or(0.0);
                            item(ui, crate::i18n::t("TB"), crate::dbx::fmt_num(avg), avg.to_string());
                            item(ui, crate::i18n::t("Nhỏ nhất"), min.0, min.1);
                            item(ui, crate::i18n::t("Lớn nhất"), max.0, max.1);
                        } else {
                            ui.label(RichText::new(crate::i18n::t("Không có ô số để tính tổng")).size(11.5).color(p.fg3));
                        }
                    });
                });
            }
        }
    }
    // Columns start as wide as their content (first 50 rows; up to 1000 once "fit" was asked);
    // new columns, new widths.
    let widths = crate::dbx::col_widths(&cols, rows, if s.fit > 0 { 1000 } else { 50 }, 7.6, 26.0, (64.0, 360.0));
    let nums: Vec<bool> = (0..ncols).map(|c| num_col(&types[c], rows.iter().take(50).map(|r| &r[c]))).collect();
    // Two columns can share a name (a join): sorting needs to know which one.
    let keys = crate::dbx::unique_names(&cols);
    let mut fit_req = false;
    let mut col_in: Option<usize> = None;
    let cols_key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        cols.hash(&mut h);
        h.finish()
    };
    let area = egui::ScrollArea::horizontal().id_salt(("grid-h", id)).auto_shrink(false).show(ui, |ui| {
        let mut tb = TableBuilder::new(ui).id_salt(("grid", id, cols_key, s.fit)).min_scrolled_height(60.0).striped(true).resizable(true).cell_layout(egui::Layout::left_to_right(egui::Align::Center)).column(Column::exact(44.0));
        for w in &widths {
            tb = tb.column(Column::initial(*w).at_least(40.0).clip(true));
        }
        if s.reveal && s.on {
            tb = tb.scroll_to_row(s.cur.0, None);
        }
        tb.header(26.0, |mut h| {
            h.col(|ui| {
                // "#": opens the row detail panel.
                let r = ui.add(egui::Label::new(RichText::new("#").color(if s.form { p.accent } else { p.fg3 })).sense(egui::Sense::click()));
                if r.on_hover_text(crate::i18n::t("Bảng chi tiết dòng (Ctrl+D)")).clicked() {
                    s.form = !s.form;
                    focus = true;
                }
            });
            for (ci, c) in cols.iter().enumerate() {
                h.col(|ui| {
                    let key = &keys[ci];
                    let pos = sort.iter().position(|(s, _)| s == key);
                    let arrow = match pos {
                        Some(k) => {
                            let a = if sort[k].1 { " ▼" } else { " ▲" };
                            if sort.len() > 1 { format!("{a}{}", k + 1) } else { a.to_string() }
                        }
                        None => String::new(),
                    };
                    let label = egui::Label::new(RichText::new(format!("{c}{arrow}")).family(crate::theme::semibold()).color(if pos.is_some() { p.accent } else { p.fg2 })).sense(egui::Sense::click());
                    let r = cell_side(ui, nums[ci], label);
                    let tip = crate::i18n::t("Bấm: sắp xếp · Shift+bấm: thêm vào sắp xếp · Ctrl+bấm: chọn cả cột");
                    let r = if types[ci].is_empty() { r.on_hover_text(tip) } else { r.on_hover_text(format!("{} · {tip}", types[ci])) };
                    if r.clicked() {
                        let (shift, cmd) = ui.input(|i| (i.modifiers.shift, i.modifiers.command));
                        if cmd {
                            col_sel = Some((ci, shift));
                        } else {
                            let desc = pos.is_some_and(|k| !sort[k].1);
                            out.sort = Some((key.clone(), desc, shift));
                        }
                    }
                    r.context_menu(|ui| {
                        if ui.add(egui::Button::new(crate::i18n::t("Chọn cả cột")).shortcut_text("Ctrl+Click")).clicked() {
                            col_sel = Some((ci, false));
                            ui.close();
                        }
                        if ui.button(crate::i18n::t("Sắp xếp tăng dần")).clicked() {
                            out.sort = Some((key.clone(), false, false));
                            out.sort_as_is = true;
                            ui.close();
                        }
                        if ui.button(crate::i18n::t("Sắp xếp giảm dần")).clicked() {
                            out.sort = Some((key.clone(), true, false));
                            out.sort_as_is = true;
                            ui.close();
                        }
                        ui.separator();
                        if filterable && ui.button(crate::i18n::t("Lọc theo cột này…")).clicked() {
                            out.filter = Some(Cond { on: true, col: c.clone(), op: 0, ..Default::default() });
                            ui.close();
                        }
                        if ui.button(crate::i18n::t("Sao chép tên cột")).clicked() {
                            ui.ctx().copy_text(c.clone());
                            ui.close();
                        }
                        if ui.add_enabled(total > 0, egui::Button::new(crate::i18n::t("Sao chép giá trị dạng IN (…)"))).on_hover_text(crate::i18n::t("Các giá trị khác nhau, không NULL, của các dòng đang hiện: (1, 2, 'a')")).clicked() {
                            col_in = Some(ci);
                            ui.close();
                        }
                        ui.separator();
                        if ui.button(crate::i18n::t("Vừa nội dung mọi cột")).on_hover_text(crate::i18n::t("Đặt lại độ rộng các cột theo nội dung (tối đa 1000 dòng đầu)")).clicked() {
                            fit_req = true;
                            ui.close();
                        }
                    });
                });
            }
        })
        .body(|body| {
            body.rows(24.0, total, |mut row| {
                let i = row.index();
                let ins = i.checked_sub(rows.len());
                let deleted = edit.as_ref().is_some_and(|e| e.0.deletes.contains(&i));
                row.col(|ui| {
                    let (r0, r1, _, _) = s.bounds();
                    if s.on && (r0..=r1).contains(&i) {
                        ui.painter().rect_filled(cell_rect(ui), 0.0, sel_fill);
                    }
                    let (t, c) = match (ins, deleted) {
                        (Some(_), _) => ("+".to_string(), kit::ok_text(p)),
                        (None, true) => ("×".to_string(), kit::bad_text(p)),
                        _ => ((i + 1).to_string(), p.fg3),
                    };
                    ui.add(egui::Label::new(RichText::new(t).size(11.5).color(c)).selectable(false));
                    // Click: select the row; Shift+click: up to this row.
                    if ui.interact(ui.max_rect(), sel_id.with(("row", i)), egui::Sense::click()).clicked() {
                        let extend = s.on && ui.input(|x| x.modifiers.shift);
                        if !extend {
                            s.anchor = (i, 0);
                        }
                        s.anchor.1 = 0;
                        s.cur = (i, last.1);
                        s.on = true;
                        focus = true;
                    }
                });
                for ci in 0..ncols {
                    row.col(|ui| {
                        let orig = if ins.is_none() { rows[i][ci].clone() } else { Value::Null };
                        let (v, changed, default) = match (&edit, ins) {
                            (Some((e, _)), Some(k)) => match e.inserts.get(k).and_then(|r| r.get(ci)).cloned().flatten() {
                                Some(v) => (v, true, false),
                                None => (Value::Null, false, true),
                            },
                            (Some((e, _)), None) => match e.cells.get(&(i, ci)) {
                                Some(v) => (v.clone(), true, false),
                                None => (orig.clone(), false, false),
                            },
                            _ => (orig.clone(), false, false),
                        };
                        let can_edit = edit.as_ref().is_some_and(|e| ins.is_some() || e.1) && !deleted && !is_bin(&types[ci], &v);
                        // Typing in this cell?
                        if let Some((e, _)) = edit.as_mut() {
                            if let Some((er, ec, text, has_focus)) = e.editing.as_mut() {
                                if *er == i && *ec == ci {
                                    edit_drawn = true;
                                    let r = ui.add(egui::TextEdit::singleline(text).align(egui::Align2::LEFT_CENTER).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY));
                                    if std::mem::take(&mut s.reveal) {
                                        r.scroll_to_me(None);
                                    }
                                    if !*has_focus {
                                        r.request_focus();
                                        *has_focus = true;
                                    }
                                    if ui.input(|x| x.key_pressed(egui::Key::Escape)) {
                                        e.editing = None;
                                        focus = true;
                                    } else if r.lost_focus() {
                                        left = true;
                                        commit = typed_value(text, &types[ci], &v, &orig).map(|v| (i, ci, v));
                                        // Tab, Shift+Tab: on to the next cell, or the one before.
                                        let (tab, shift) = ui.input(|x| (x.key_pressed(egui::Key::Tab), x.modifiers.shift));
                                        if tab {
                                            next_edit = tab_cell((i, ci), last, shift);
                                            focus = true;
                                        }
                                        // Enter: back to the grid, one row down, as in a spreadsheet.
                                        if ui.input(|x| x.key_pressed(egui::Key::Enter)) {
                                            focus = true;
                                            next_row = Some(((i + 1).min(last.0), ci));
                                        }
                                    }
                                    return;
                                }
                            }
                        }
                        if changed || deleted {
                            ui.painter().rect_filled(cell_rect(ui), 0.0, if deleted { kit::RED.gamma_multiply(0.14) } else { warn.gamma_multiply(0.18) });
                        }
                        if s.has(i, ci) {
                            ui.painter().rect_filled(cell_rect(ui), 0.0, sel_fill);
                        }
                        if s.on && s.cur == (i, ci) {
                            ui.painter().rect_stroke(cell_rect(ui).shrink(0.5), 2.0, egui::Stroke::new(1.5, if focused { p.accent } else { p.fg3 }), egui::StrokeKind::Inside);
                            if s.reveal {
                                ui.scroll_to_rect(ui.max_rect(), None);
                                s.reveal = false;
                            }
                        }
                        let (text, dim) = match (&v, default) {
                            (_, true) => (crate::i18n::t("(mặc định)").to_string(), true),
                            (Value::Null, _) => ("NULL".to_string(), true),
                            (Value::String(s), _) => (cell_preview(s), false),
                            (other, _) => (cell_preview(&other.to_string()), false),
                        };
                        let long = text.chars().count() > 40;
                        let mut rt = if dim { RichText::new(&text).monospace().italics().color(p.fg3) } else { RichText::new(&text).monospace() };
                        if deleted {
                            rt = rt.strikethrough();
                        }
                        cell_side(ui, nums[ci], egui::Label::new(rt).truncate().selectable(false));
                        // The whole cell takes the clicks, not only its text (the sides are left to the
                        // column resize handles).
                        let mut resp = ui.interact(egui::Rect::from_x_y_ranges(ui.max_rect().x_range(), cell_rect(ui).y_range()), sel_id.with((i, ci)), egui::Sense::click());
                        if long {
                            resp = resp.on_hover_text(text.chars().take(400).collect::<String>());
                        }
                        if resp.clicked() || resp.secondary_clicked() && !s.has(i, ci) {
                            let extend = resp.clicked() && ui.input(|x| x.modifiers.shift);
                            s.set((i, ci), extend);
                            focus = true;
                        }
                        if resp.double_clicked() {
                            let t = cell_text(&v);
                            if can_edit && !t.contains('\n') {
                                if let Some((e, _)) = edit.as_mut() {
                                    e.editing = Some((i, ci, t, false));
                                }
                            } else {
                                view_req = Some((i, ci));
                            }
                        }
                        // Rows of a selection over several rows that this cell is in.
                        let span = {
                            let (a, b, _, _) = s.bounds();
                            (s.has(i, ci) && b > a).then_some((a, b))
                        };
                        resp.context_menu(|ui| {
                            if let Some((e, keyed)) = edit.as_mut() {
                                if can_edit {
                                    if ui.add(egui::Button::new(crate::i18n::t("Sửa")).shortcut_text("F2")).clicked() {
                                        let t = cell_text(&v);
                                        if t.contains('\n') {
                                            view_req = Some((i, ci));
                                        } else {
                                            e.editing = Some((i, ci, t, false));
                                        }
                                        ui.close();
                                    }
                                    if ui.add(egui::Button::new(crate::i18n::t("Sửa trong trình xem…")).shortcut_text("Shift+Enter")).clicked() {
                                        view_req = Some((i, ci));
                                        ui.close();
                                    }
                                    // On every selected cell when this one is among them.
                                    let range = if s.has(i, ci) { s.bounds() } else { (i, i, ci, ci) };
                                    let n = (range.1 + 1 - range.0) * (range.3 + 1 - range.2);
                                    let null = if n > 1 { crate::i18n::tf(format!("Đặt NULL cho {n} ô đã chọn")) } else { crate::i18n::t("Đặt NULL").to_string() };
                                    if ui.button(null).clicked() {
                                        fill = Some((range, Value::Null));
                                        ui.close();
                                    }
                                    let empty = if n > 1 { crate::i18n::tf(format!("Đặt chuỗi rỗng cho {n} ô đã chọn")) } else { crate::i18n::t("Đặt chuỗi rỗng").to_string() };
                                    if ui.button(empty).clicked() {
                                        fill = Some((range, Value::String(String::new())));
                                        ui.close();
                                    }
                                    if changed && ui.button(crate::i18n::t("Hoàn lại ô")).clicked() {
                                        reverted = true;
                                        match ins {
                                            Some(k) => {
                                                if let Some(x) = e.inserts.get_mut(k).and_then(|r| r.get_mut(ci)) {
                                                    *x = None;
                                                }
                                            }
                                            // After a partly written save the old value has to be sent (see `partial`).
                                            None if e.partial => {
                                                e.cells.insert((i, ci), orig.clone());
                                            }
                                            None => {
                                                e.cells.remove(&(i, ci));
                                            }
                                        }
                                        ui.close();
                                    }
                                }
                                match ins {
                                    Some(k) => {
                                        if ui.button(crate::i18n::t("Bỏ dòng mới")).clicked() {
                                            e.inserts.remove(k);
                                            e.editing = None;
                                            ui.close();
                                        }
                                    }
                                    None => {
                                        if ui.button(crate::i18n::t("Nhân bản thành dòng mới")).clicked() {
                                            let (mut r, left) = dup_row(rows[i].as_array().cloned().unwrap_or_default(), &types);
                                            if left > 0 {
                                                kit::toast(ui.ctx(), kit::Kind::Info, crate::i18n::t("Các ô nhị phân không được chép sang dòng mới: chúng để giá trị mặc định"));
                                            }
                                            for (c, v) in e.cells.iter().filter(|(k, _)| k.0 == i) {
                                                if let Some(x) = r.get_mut(c.1) {
                                                    *x = Some(v.clone());
                                                }
                                            }
                                            e.inserts.push(r);
                                            e.added = true;
                                            ui.close();
                                        }
                                        if *keyed {
                                            if let Some((a, b)) = span {
                                                // Several rows selected: the menu acts on all of them, as Delete does.
                                                if ui.add(egui::Button::new(crate::i18n::tf(format!("Xoá / bỏ xoá {} dòng đã chọn", b - a + 1))).shortcut_text("Del")).clicked() {
                                                    del_rows = Some((a, b));
                                                    ui.close();
                                                }
                                            } else if deleted {
                                                if ui.add(egui::Button::new(crate::i18n::t("Bỏ xoá")).shortcut_text("Del")).clicked() {
                                                    e.deletes.remove(&i);
                                                    ui.close();
                                                }
                                            } else if ui.add(egui::Button::new(crate::i18n::t("Xoá dòng")).shortcut_text("Del")).clicked() {
                                                e.deletes.insert(i);
                                                ui.close();
                                            }
                                        }
                                    }
                                }
                                ui.separator();
                            }
                            if ui.add(egui::Button::new(crate::i18n::t("Sao chép")).shortcut_text("Ctrl+C")).clicked() {
                                copy_req = Some(None);
                                ui.close();
                            }
                            if ui.add(egui::Button::new(crate::i18n::t("Sao chép kèm tiêu đề")).shortcut_text("Ctrl+Shift+C")).clicked() {
                                copy_req = Some(Some(crate::dbx::CopyAs::Tsv));
                                ui.close();
                            }
                            ui.menu_button(crate::i18n::t("Sao chép dạng"), |ui| {
                                for (f, label) in crate::dbx::COPY_AS {
                                    if ui.button(crate::i18n::t(label)).clicked() {
                                        copy_req = Some(Some(f));
                                        ui.close();
                                    }
                                }
                            });
                            if ui.button(crate::i18n::t("Sao chép giá trị")).clicked() {
                                copy_cell(ui.ctx(), cell_text(&v));
                                ui.close();
                            }
                            if !can_edit && ui.add(egui::Button::new(crate::i18n::t("Xem giá trị…")).shortcut_text("Shift+Enter")).clicked() {
                                view_req = Some((i, ci));
                                ui.close();
                            }
                            if ui.add(egui::Button::new(if s.form { crate::i18n::t("Ẩn chi tiết dòng") } else { crate::i18n::t("Chi tiết dòng") }).shortcut_text("Ctrl+D")).clicked() {
                                if !s.form {
                                    s.set((i, ci), false);
                                }
                                s.form = !s.form;
                                focus = true;
                                ui.close();
                            }
                            for (k, f) in fks.iter().enumerate().filter(|(_, f)| f.cols.contains(&cols[ci])) {
                                let b = egui::Button::new(crate::i18n::tf(format!("Mở dòng trong bảng {}", f.table))).shortcut_text("F4");
                                if ui.add_enabled(!v.is_null(), b).on_hover_text(crate::i18n::t("Mở bảng được khoá ngoại trỏ tới, lọc đúng dòng đó")).on_disabled_hover_text(crate::i18n::t("Khoá ngoại của dòng này là NULL: không trỏ tới dòng nào")).clicked() {
                                    out.goto = Some((i, k));
                                    ui.close();
                                }
                            }
                            if ins.is_none() && filterable {
                                let col = cols[ci].clone();
                                let quick = |op: usize, a: String| Cond { on: true, col: col.clone(), op, a, ..Default::default() };
                                ui.menu_button(crate::i18n::t("Lọc"), |ui| {
                                    if v.is_null() {
                                        if ui.button(crate::i18n::tf(format!("{} là null", cols[ci]))).clicked() {
                                            out.filter = Some(quick(10, String::new()));
                                            ui.close();
                                        }
                                        if ui.button(crate::i18n::tf(format!("{} không null", cols[ci]))).clicked() {
                                            out.filter = Some(quick(11, String::new()));
                                            ui.close();
                                        }
                                    } else {
                                        let t = cell_text(&v);
                                        let short: String = if t.chars().count() > 30 { t.chars().take(29).chain(['…']).collect() } else { t.clone() };
                                        for (op, label) in [(0usize, "="), (1, "<>"), (4, ">"), (2, "<"), (6, "chứa")] {
                                            if ui.button(format!("{} {} {short}", cols[ci], crate::i18n::t(label))).clicked() {
                                                out.filter = Some(quick(op, t.clone()));
                                                ui.close();
                                            }
                                        }
                                    }
                                });
                            }
                            // As the row detail panel copies it: column name → the value shown
                            // (pending edits included), not the bare array of loaded values.
                            if ins.is_none() && ui.button(crate::i18n::t("Sao chép dòng dạng JSON")).clicked() {
                                ui.ctx().copy_text(row_json(&cols, rows, edit.as_ref().map(|e| &*e.0), i));
                                ui.close();
                            }
                        });
                    });
                }
            });
        });
    });
    if total == 0 {
        // Under the header: an empty grid looked like one still loading.
        ui.painter().text(area.inner_rect.center(), egui::Align2::CENTER_CENTER, crate::i18n::t("Không có dòng nào"), egui::FontId::proportional(13.0), p.fg3);
    }
    if let Some(to) = next_row.or(next_edit) {
        s.set(to, false);
        s.reveal = true;
    }
    // The cell typed in was scrolled out of the view: keep its value as if it had been left (its
    // box is gone, and with it the keyboard).
    if let Some((e, _)) = edit.as_mut() {
        if !edit_drawn && !left && e.editing.as_ref().is_some_and(|x| x.3) {
            if commit_typing(e, rs) {
                bin_toast(ui.ctx());
            }
            ui.ctx().request_repaint();
        }
    }
    if fit_req {
        s.fit = s.fit.wrapping_add(1).max(1);
        ui.ctx().request_repaint();
    }
    if let Some(ci) = col_in {
        let e = edit.as_ref().map(|e| &*e.0);
        // Rows marked for deletion are left out.
        let mut vals: Vec<Vec<Value>> = (0..total).filter(|r| !e.is_some_and(|e| e.deletes.contains(r))).map(|r| vec![shown_value(rows, e, r, ci)]).collect();
        let lits = take_bins(copy.1, &types[ci..=ci], &mut vals);
        let (text, n) = in_list(&vals.concat());
        let text = put_bins(&text, &lits);
        if n == 0 {
            kit::toast(ui.ctx(), kit::Kind::Info, crate::i18n::t("Cột không có giá trị nào khác NULL"));
        } else {
            ui.ctx().copy_text(text);
            kit::toast(ui.ctx(), kit::Kind::Ok, crate::i18n::tf(format!("Đã sao chép {n} giá trị dạng IN (…)")));
        }
    }
    if let Some((c, extend)) = col_sel.filter(|_| total > 0) {
        s.select_col(c, last.0, extend);
        focus = true;
    }
    if let (Some((a, b)), Some((e, keyed))) = (del_rows, edit.as_mut()) {
        apply_delete(e, a, b, rows.len(), *keyed);
        focus = true;
    }
    if let Some(fmt) = copy_req.filter(|_| s.on && total > 0) {
        let e = edit.as_ref().map(|e| &*e.0);
        let (r0, r1, c0, c1) = s.bounds();
        let text = match fmt {
            Some(f @ (crate::dbx::CopyAs::Insert | crate::dbx::CopyAs::InList)) => {
                let mut cells: Vec<Vec<Value>> = (r0..=r1.min(total - 1)).map(|r| (c0..=c1).map(|c| shown_value(rows, e, r, c)).collect()).collect();
                let lits = take_bins(copy.1, &types[c0..=c1], &mut cells);
                put_bins(&crate::dbx::copy_as(f, copy.1, copy.0, &cols[c0..=c1], &cells, true), &lits)
            }
            _ => sel_text(&s, rows, e, &cols, total, fmt, copy.0, copy.1),
        };
        if fmt.is_none() && r0 == r1 && c0 == c1 {
            copy_cell(ui.ctx(), text);
        } else {
            ui.ctx().data_mut(|d| d.insert_temp(one_cell_id(), None::<String>));
            ui.ctx().copy_text(text);
        }
    }
    if let Some((r, c)) = view_req.filter(|v| v.0 < total) {
        let v = shown_value(rows, edit.as_ref().map(|e| &*e.0), r, c);
        s.view = Some((r, c, cell_text(&v), editable(&edit, rows.len(), r) && !is_bin(&types[c], &v)));
    }
    // The value viewer: long text and JSON, editable when the cell is.
    if let Some((r, c, mut text, can)) = s.view.take() {
        let ty = types.get(c).cloned().unwrap_or_default();
        let loaded = rows.get(r).map_or(Value::Null, |x| x[c].clone());
        let is_null = shown_value(rows, edit.as_ref().map(|e| &*e.0), r, c).is_null();
        let json: Option<Value> = {
            let t = text.trim();
            if t.starts_with('{') || t.starts_with('[') { serde_json::from_str(t).ok() } else { None }
        };
        let shown = match (&json, can || s.raw) {
            (Some(j), false) => serde_json::to_string_pretty(j).unwrap_or_else(|_| text.clone()),
            _ => text.clone(),
        };
        let mut keep = true;
        let m = egui::Modal::new(sel_id.with("view")).frame(egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(16)).show(ui.ctx(), |ui| {
            ui.set_width(modal_w(ui.ctx(), 720.0));
            ui.horizontal(|ui| {
                ui.label(RichText::new(&cols[c]).family(crate::theme::semibold()).size(15.0));
                let what = if ty.is_empty() { crate::i18n::tf(format!("bản ghi số {}", r + 1)) } else { format!("{ty} · {}", crate::i18n::tf(format!("bản ghi số {}", r + 1))) };
                ui.label(RichText::new(what).size(12.0).color(p.fg3));
                if is_null {
                    ui.label(RichText::new("NULL").italics().color(p.fg3));
                }
            });
            ui.add_space(6.0);
            egui::Frame::new().fill(p.bg2).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(6).show(ui, |ui| {
                egui::ScrollArea::vertical().max_height(420.0).auto_shrink([false, true]).show(ui, |ui| {
                    if can {
                        ui.add(egui::TextEdit::multiline(&mut text).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY).desired_rows(12).frame(egui::Frame::NONE));
                    } else {
                        ui.add(egui::TextEdit::multiline(&mut shown.as_str()).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY).desired_rows(12).frame(egui::Frame::NONE));
                    }
                });
            });
            ui.add_space(8.0);
            let count = {
                let b = if can { &text } else { &shown };
                crate::i18n::tf(format!("{} ký tự, {} dòng", b.chars().count(), b.lines().count().max(1)))
            };
            ui.horizontal(|ui| {
                ui.label(RichText::new(count).size(11.5).color(p.fg3));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if kit::btn(ui, p, "", crate::i18n::t("Đóng")).clicked() {
                        keep = false;
                    }
                    if can {
                        if kit::primary_btn(ui, p, "check", crate::i18n::t("Áp dụng")).on_hover_text(crate::i18n::t("Đưa giá trị vào ô; Lưu mới ghi vào bảng")).clicked() {
                            let shown = shown_value(rows, edit.as_ref().map(|e| &*e.0), r, c);
                            commit = typed_value(&text, &ty, &shown, &loaded).map(|v| (r, c, v));
                            keep = false;
                        }
                        if kit::btn(ui, p, "", crate::i18n::t("Đặt NULL")).clicked() {
                            commit = Some((r, c, Value::Null));
                            keep = false;
                        }
                    }
                    if kit::btn(ui, p, "copy", crate::i18n::t("Sao chép")).clicked() {
                        copy_cell(ui.ctx(), if can { text.clone() } else { shown.clone() });
                    }
                    if let Some(j) = &json {
                        if can {
                            if kit::btn(ui, p, "", crate::i18n::t("Định dạng JSON")).clicked() {
                                if let Ok(t) = serde_json::to_string_pretty(j) {
                                    text = t;
                                }
                            }
                        } else {
                            ui.checkbox(&mut s.raw, crate::i18n::t("Thô"));
                        }
                    }
                });
            });
        });
        if m.should_close() {
            keep = false;
        }
        if keep {
            s.view = Some((r, c, text, can));
        } else {
            focus = true;
        }
    }
    if focus {
        ui.ctx().memory_mut(|m| m.request_focus(sel_id));
    }
    // The footer was drawn from the selection before this frame's clicks: draw again.
    if (s.on, s.bounds()) != before {
        ui.ctx().request_repaint();
    }
    // A value typed, set to NULL or put back changes what the footer counted, though the number
    // of edited cells (part of its key) may stay the same: count again.
    if commit.is_some() || fill.is_some() || reverted {
        s.stats = None;
        ui.ctx().request_repaint();
    }
    ui.ctx().data_mut(|d| d.insert_temp(sel_id, s));
    if let Some((e, _)) = edit.as_mut() {
        if left || commit.is_some() {
            e.editing = None;
        }
        if let Some((i, ci, v)) = commit {
            if is_bin(&types[ci], &v) {
                bin_toast(ui.ctx());
            } else {
                put_cell(e, rows, i, ci, v);
            }
        }
    }
    if let Some(((r0, r1, c0, c1), v)) = fill {
        for r in (r0..=r1).filter(|r| *r < total) {
            if !editable(&edit, rows.len(), r) {
                continue;
            }
            if let Some((e, _)) = edit.as_mut() {
                for c in (c0..=c1.min(last.1)).filter(|c| !is_bin(&types[*c], &rows.get(r).map_or(Value::Null, |x| x[*c].clone()))) {
                    put_cell(e, rows, r, c, v.clone());
                }
            }
        }
    }
    if let Some((r, c)) = next_edit.filter(|to| editable(&edit, rows.len(), to.0)) {
        if let Some((e, _)) = edit {
            let t = cell_text(&shown_value(rows, Some(e), r, c));
            if !t.contains('\n') {
                e.editing = Some((r, c, t, false));
            }
        }
    }
}

/// A table cell with its margins: a tint of the inner part alone left gaps between the cells.
fn cell_rect(ui: &egui::Ui) -> egui::Rect {
    ui.max_rect() + ui.visuals().table.cell_margin
}

/// A cell's or a header's label: at the right for a column of numbers, so that the digits line up.
fn cell_side(ui: &mut egui::Ui, right: bool, label: egui::Label) -> egui::Response {
    // Not while a double-click on a column's edge measures it: the whole cell would count.
    if right && !ui.is_sizing_pass() {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.add(label)).inner
    } else {
        ui.add(label)
    }
}

/// A column of numbers: every value that is not NULL is one (a DECIMAL often comes as text). Not a
/// boolean column (0 / 1 in SQLite), nor one with only NULLs.
fn num_col<'a>(ty: &str, vals: impl Iterator<Item = &'a Value>) -> bool {
    let t = ty.to_lowercase();
    let dec = ["decimal", "numeric", "newdecimal"].iter().any(|k| t.starts_with(k));
    let mut some = false;
    for v in vals.filter(|v| !v.is_null()) {
        some = true;
        if !(v.is_number() || dec && v.as_str().is_some_and(|s| is_plain_number(s.trim()))) {
            return false;
        }
    }
    some && !t.starts_with("bool")
}

/// The cell Tab goes to from `at` (`back`: Shift+Tab), on to the next row at the end of one;
/// `None` past the first or the last cell. `last`: the last row and column.
fn tab_cell(at: (usize, usize), last: (usize, usize), back: bool) -> Option<(usize, usize)> {
    match (back, at) {
        (false, (r, c)) if c < last.1 => Some((r, c + 1)),
        (false, (r, _)) => (r < last.0).then_some((r + 1, 0)),
        (true, (r, c)) if c > 0 => Some((r, c - 1)),
        (true, (r, _)) => r.checked_sub(1).map(|r| (r, last.1)),
    }
}

/// "[My] Name": the engine badge in its colour, like Strata's tree.
fn conn_title(kind: &str, name: &str, p: &Palette, q: &str) -> egui::text::LayoutJob {
    use egui::text::{LayoutJob, TextFormat};
    let mut job = LayoutJob::default();
    // Monospace and padded to 4 letters, so every badge has the same width and the names line up.
    let badge = TextFormat { font_id: egui::FontId::monospace(10.5), color: Color32::WHITE, background: kind_color(kind), valign: egui::Align::Center, ..Default::default() };
    let abbr = kind_abbr(kind);
    let pad = 4usize.saturating_sub(abbr.chars().count());
    job.append(&format!(" {}{abbr}{} ", " ".repeat(pad / 2), " ".repeat(pad - pad / 2)), 0.0, badge);
    job.append(" ", 3.0, TextFormat { font_id: egui::FontId::new(13.0, crate::theme::semibold()), color: p.fg, ..Default::default() });
    hl_append(&mut job, name, q, TextFormat { font_id: egui::FontId::new(13.0, crate::theme::semibold()), color: p.fg, ..Default::default() }, p);
    job
}

// Settings are read with `theme::load_or_keep`: a file that cannot be read or parsed is kept (a
// `.bad-<ms>` copy is made of a broken one), is never written in this run, and its problem is
// shown once as a toast.
static LOAD_PROBLEMS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Loads `path` with [`crate::theme::load_or_keep`]; `keep` is set while the file must not be
/// written. No copy is made in tests or screenshot runs.
fn load_kept<T: serde::de::DeserializeOwned + Default>(path: &std::path::Path, keep: &std::sync::atomic::AtomicBool) -> T {
    let k = crate::theme::load_or_keep::<T>(path, !cfg!(test) && std::env::var_os("DEVSUITE_NATIVE_SHOT").is_none());
    keep.store(k.blocked, std::sync::atomic::Ordering::Relaxed);
    if let Some(m) = k.problem {
        LOAD_PROBLEMS.lock().unwrap_or_else(|e| e.into_inner()).push(m);
    }
    k.value
}

/// Shows (once) what went wrong loading the settings.
fn show_load_problems(ctx: &egui::Context) {
    let list = std::mem::take(&mut *LOAD_PROBLEMS.lock().unwrap_or_else(|e| e.into_inner()));
    for m in list {
        kit::toast(ctx, kit::Kind::Error, m);
    }
}

// ---------- query history ----------

/// What a password in a stored statement is replaced with. A statement holding it is not run.
pub(crate) const SECRET_MASK: &str = "***hidden***";

/// `sql` with the quoted passwords of account statements masked, for the files the history and the
/// open tabs are kept in: `IDENTIFIED [WITH plugin] BY '…'` (also AS, REPLACE), `PASSWORD '…'`,
/// `PASSWORD = '…'`, `PASSWORD('…')`, `SET PASSWORD FOR 'u'@'h' = '…'`, `MASTER_PASSWORD='…'`.
/// In comments too. Also what other engines have: MongoDB `pwd: "…"` and `db.auth(…)`, Redis `AUTH`,
/// `ACL SETUSER` and `CONFIG SET requirepass`, and `password=…` inside a quoted text (a connection
/// string). Masking twice changes nothing more.
pub(crate) fn mask_sql_secrets(sql: &str) -> String {
    // Most texts name no password: a quick look, as the open tabs are read every 1.5 s.
    let has = |k: &str| sql.as_bytes().windows(k.len()).any(|w| w.eq_ignore_ascii_case(k.as_bytes()));
    if !["passw", "pwd", "identified", "requirepass", "auth", "setuser", "://"].iter().any(|k| has(k)) {
        return sql.to_string();
    }
    let c: Vec<char> = sql.chars().collect();
    // Which engine it is for is not known here, and MySQL reads a backslash and a # its own way,
    // which moves where texts start and end: read both ways, and mask what either finds.
    let mut found = vec![];
    secret_ranges(&c, (0, c.len()), true, 0, &mut found);
    secret_ranges(&c, (0, c.len()), false, 0, &mut found);
    redis_secrets(sql, &c, &mut found);
    found.sort_unstable();
    let mut out = String::with_capacity(sql.len());
    let (mut at, mut k) = (0, 0);
    while k < found.len() {
        let (a, mut b) = found[k];
        k += 1;
        while k < found.len() && found[k].0 < b {
            b = b.max(found[k].1);
            k += 1;
        }
        out.extend(&c[at..a]);
        out.push_str(SECRET_MASK);
        at = b;
    }
    out.extend(&c[at..]);
    out
}

/// The word names a password: the quoted text after it is one.
fn secret_word(w: &str) -> bool {
    matches!(w, "password" | "passwd" | "pwd" | "requirepass" | "masterauth") || w.ends_with("_password")
}

/// The passwords inside a quoted text `c[a..b]`: `password=…` of a connection string, `"password":
/// "…"` of JSON, and the one of a URL.
fn inner_secrets(c: &[char], (a, b): (usize, usize), found: &mut Vec<(usize, usize)>) {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r#"(?i)(?:password|passwd|pwd)(?:\\?"\s*:\s*\\?"([^"\\]+)|\s*=\s*(?:''([^']+)|"([^"]+)|([^\s"';,&)]+)))|://[^\s/:@'"]*:([^\s@/'"]+)@"#).unwrap());
    let s: String = c[a..b].iter().collect();
    // Where the last match was, as (byte, char): the texts may be long.
    let (mut byte, mut at) = (0, a);
    for m in re.captures_iter(&s).filter_map(|m| m.iter().skip(1).flatten().next()) {
        at += s[byte..m.start()].chars().count();
        byte = m.start();
        found.push((at, at + m.as_str().chars().count()));
    }
}

/// The passwords of Redis commands, one per line. Not in a text that begins as SQL: a line of it
/// can start with a column named `auth`.
fn redis_secrets(sql: &str, c: &[char], found: &mut Vec<(usize, usize)>) {
    const SQL: [&str; 28] = [
        "with", "insert", "update", "delete", "create", "alter", "drop", "truncate", "replace", "merge", "grant", "revoke", "explain", "describe", "desc", "show", "use", "begin", "start", "call", "analyze", "comment", "values", "table", "delimiter", "pragma", "declare", "db",
    ];
    let first = lead_words(sql, 2);
    match first.first().map(String::as_str) {
        // Redis `SELECT 0` picks a database.
        Some("select") if first.get(1).is_none_or(|n| n.parse::<u32>().is_err()) => return,
        Some("set") if sql.lines().any(|l| l.trim_end().ends_with(';')) => return,
        Some(w) if SQL.contains(&w) => return,
        _ => {}
    }
    let mut from = 0;
    for line in c.split(|x| *x == '\n') {
        // The arguments, without their quotes.
        let mut args: Vec<(usize, usize)> = vec![];
        let mut i = 0;
        while i < line.len() {
            if line[i].is_whitespace() {
                i += 1;
                continue;
            }
            let st = i;
            if matches!(line[i], '"' | '\'') {
                i += 1;
                while i < line.len() && line[i] != line[st] {
                    i += if line[i] == '\\' { 2 } else { 1 };
                }
                i = i.min(line.len());
                args.push((from + st + 1, from + i));
                i += 1;
            } else {
                while i < line.len() && !line[i].is_whitespace() {
                    i += 1;
                }
                args.push((from + st, from + i));
            }
        }
        from += line.len() + 1;
        let word = |k: usize| args.get(k).map_or(String::new(), |&(a, b)| c[a..b].iter().collect::<String>().to_lowercase());
        let find = |w: &str| (1..args.len()).find(|&k| word(k) == w);
        let mut hide: Vec<(usize, usize)> = vec![];
        match (word(0).as_str(), word(1).as_str()) {
            // `AUTH password` or `AUTH user password`.
            ("auth", _) if args.len() > 1 => hide.extend(args.last()),
            ("hello", _) => hide.extend(find("auth").and_then(|k| args.get(k + 2))),
            ("migrate", _) => {
                hide.extend(find("auth").and_then(|k| args.get(k + 1)));
                hide.extend(find("auth2").and_then(|k| args.get(k + 2)));
            }
            // `>password` adds one, `<password` takes it away, `#` and `!` do so by its hash.
            ("acl", "setuser") => hide.extend(args.iter().skip(3).filter(|a| a.0 < a.1 && matches!(c[a.0], '>' | '<' | '#' | '!')).map(|a| (a.0 + 1, a.1))),
            ("config", "set") => hide.extend((2..args.len()).filter(|&k| matches!(word(k).as_str(), "requirepass" | "masterauth")).filter_map(|k| args.get(k + 1))),
            _ => {}
        }
        found.extend(hide.into_iter().filter(|(a, b)| a < b));
    }
}

/// The quoted passwords of `c[from..end]`, without their quotes (see `mask_sql_secrets`). `mysql`: a
/// backslash is an escape and # starts a comment. `depth`: comments within comments.
fn secret_ranges(c: &[char], (from, end): (usize, usize), mysql: bool, depth: u8, found: &mut Vec<(usize, usize)>) {
    let c = &c[..end];
    let word = |c: char| c.is_alphanumeric() || c == '_';
    // The next quoted text is a password; IDENTIFIED was seen in this statement; after SET PASSWORD
    // FOR, the password comes after the account and =.
    let (mut armed, mut identified, mut after_eq) = (false, false, false);
    // MongoDB `db.auth(user, password)`: the password is this many quoted texts away.
    let mut nth = 0;
    let mut i = from;
    while i < end {
        let start = i;
        let dash = c[i] == '-' && c.get(i + 1) == Some(&'-');
        if dash || mysql && c[i] == '#' || c[i] == '/' && c.get(i + 1) == Some(&'*') && c.get(i + 2) != Some(&'!') {
            // A whole line of dashes is one comment, not comments within comments.
            i += if dash { c[i..].iter().take_while(|x| **x == '-').count() } else if c[i] == '#' { 1 } else { 2 };
            let body = i;
            if c[start] == '/' {
                while i < end && !(c[i] == '*' && c.get(i + 1) == Some(&'/')) {
                    i += 1;
                }
            } else {
                while i < end && !matches!(c[i], '\n' | '\r') {
                    i += 1;
                }
            }
            // On its own: an apostrophe in a comment opens no text after it.
            if depth < 4 {
                secret_ranges(c, (body, i), mysql, depth + 1, found);
            }
            if c[start] == '/' {
                i = (i + 2).min(end);
            }
        } else if c[i] == '\'' || c[i] == '"' {
            let q = c[i];
            i += 1;
            while i < end {
                // Not an escape when no quote comes after it: the text would never end.
                if mysql && c[i] == '\\' && c.get(i + 1).is_some_and(|x| *x != q || c[i + 2..].contains(&q)) {
                    i += 2;
                } else if c[i] == q && c.get(i + 1) == Some(&q) {
                    i += 2;
                } else if c[i] == q {
                    break;
                } else {
                    i += 1;
                }
            }
            let close = i.min(end);
            i = (i + 1).min(end);
            let hit = std::mem::take(&mut armed) || nth == 1;
            nth = if nth > 0 { nth - 1 } else { 0 };
            if hit {
                // '' sets no password: nothing to hide.
                if close > start + 1 {
                    found.push((start + 1, close));
                }
            } else {
                inner_secrets(c, (start + 1, close), found);
                // `"password": "…"` or `"password" = '…'`: the name is quoted itself.
                let mut after = c[i..].iter().skip_while(|x| x.is_whitespace());
                let next = after.next();
                if close - start <= 40 && (next == Some(&':') && after.next() != Some(&':') || q == '"' && next == Some(&'=')) {
                    armed = secret_word(&c[start + 1..close].iter().collect::<String>().to_lowercase());
                }
            }
        } else if word(c[i]) {
            while i < end && word(c[i]) {
                i += 1;
            }
            let w: String = c[start..i].iter().collect::<String>().to_lowercase();
            if secret_word(&w) {
                armed = true;
            } else if matches!(w.as_str(), "auth" | "changeuserpassword") && start > 0 && c[start - 1] == '.' && c.get(i) == Some(&'(') {
                nth = 2;
            } else if w == "identified" {
                (identified, armed) = (true, false);
            } else if identified && matches!(w.as_str(), "by" | "as" | "replace") {
                armed = true;
            } else if armed && w == "for" {
                (armed, after_eq) = (false, true);
            } else if !(matches!(w.as_str(), "n" | "e") && c.get(i) == Some(&'\'')) {
                // N'…' and E'…' are still the quoted text awaited.
                armed = false;
            }
        } else {
            match c[i] {
                ';' => (armed, identified, after_eq, nth) = (false, false, false, 0),
                ')' => (armed, nth) = (false, 0),
                '=' if after_eq => (armed, after_eq) = (true, false),
                '=' | '(' | ':' | '`' => {}
                x if x.is_whitespace() => {}
                _ => armed = false,
            }
            i += 1;
        }
    }
}

/// The longest statement kept in the history: the file is written whole at every run.
const HISTORY_SQL_MAX: usize = 100_000;

/// History entries as they may be kept: passwords masked, and none too long (pinned ones stay).
fn history_clean(list: &mut Vec<Value>) {
    list.retain(|h| h["pin"].as_bool().unwrap_or(false) || h["sql"].as_str().is_none_or(|q| q.len() <= HISTORY_SQL_MAX));
    for h in list {
        if let Some(m) = h["sql"].as_str().map(mask_sql_secrets).filter(|m| h["sql"] != m.as_str()) {
            h["sql"] = json!(m);
        }
    }
}

/// The query tabs of last time (same path as `dbx::buffers_store` writes).
fn buffers_path() -> std::path::PathBuf {
    crate::dbx::buffers_path()
}

static HISTORY: std::sync::Mutex<Option<Vec<Value>>> = std::sync::Mutex::new(None);
/// Set while native-db-history.json could not be read or parsed: it is not written in this run.
static HISTORY_KEEP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn history_path() -> std::path::PathBuf {
    dirs::config_dir().unwrap_or_default().join("DevSuite").join("native-db-history.json")
}

fn with_history<R>(f: impl FnOnce(&mut Vec<Value>) -> R) -> R {
    let mut g = HISTORY.lock().unwrap_or_else(|e| e.into_inner());
    let list = g.get_or_insert_with(|| {
        // Entries of earlier versions too.
        let mut l = load_kept(&history_path(), &HISTORY_KEEP);
        history_clean(&mut l);
        l
    });
    f(list)
}

fn history_save(list: &[Value]) {
    if !crate::dbx::can_write() || HISTORY_KEEP.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let _ = crate::theme::write_atomic(&history_path(), &serde_json::to_string(list).unwrap_or_default());
}

/// Notes on the history entry of `sql` on `conn` how its run went (time, rows or the error).
fn history_record(conn: &str, sql: &str, ms: u64, rows: u64, err: Option<&str>) {
    if sql.len() > HISTORY_SQL_MAX {
        return;
    }
    let sql = mask_sql_secrets(sql);
    with_history(|l| {
        if crate::dbx::history_result(l, conn, &sql, ms, rows, err) {
            history_save(l);
        }
    });
}

fn history_list() -> Vec<Value> {
    with_history(|l| l.clone())
}

/// Remembers a query that was run (the last 300 besides pinned ones; running one again moves it
/// to the top). Not a very long script (a pasted dump), and without its passwords.
fn history_push(conn: &str, db: Option<&str>, sql: &str) {
    if sql.len() > HISTORY_SQL_MAX {
        return;
    }
    let sql = &mask_sql_secrets(sql);
    let at = chrono::Local::now().format("%d/%m %H:%M").to_string();
    with_history(|l| {
        crate::dbx::history_add(l, conn, db, sql, &at, 300);
        history_save(l);
    });
}

fn history_toggle_pin(conn: &str, sql: &str) {
    with_history(|l| {
        crate::dbx::history_pin(l, conn, sql);
        history_save(l);
    });
}

/// Clears the history but the pinned queries.
fn history_clear() {
    with_history(|l| {
        l.retain(|h| h["pin"].as_bool().unwrap_or(false));
        history_save(l);
    });
}

/// "Welcome to Strata DB Studio" with the product name in Strata's purple-blue.
/// The view with no tab open: what the tool does, its first actions and three feature cards.
/// Scrolls when the window is too short, keeps 24 px free at both sides, and sits a little above
/// the middle (its height is remembered from the last time it was drawn).
fn welcome_ui(ui: &mut egui::Ui, p: &Palette, actions: impl FnOnce(&mut egui::Ui)) {
    let view_h = ui.available_height();
    egui::ScrollArea::vertical().id_salt("db-welcome").auto_shrink(false).show(ui, |ui| {
        let hid = egui::Id::NULL.with("db-welcome-h");
        let last: Option<f32> = ui.data(|d| d.get_temp(hid));
        let w = (ui.available_width() - 48.0).clamp(160.0, 680.0);
        ui.add_space(last.map_or(16.0, |h| ((view_h - h) * 0.42).max(16.0)));
        let top = ui.cursor().top();
        let area = egui::Rect::from_min_size(egui::pos2(ui.max_rect().center().x - w / 2.0, top), egui::vec2(w, 2000.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(area).layout(egui::Layout::top_down(egui::Align::Center)), |ui| {
            let (r, _) = ui.allocate_exact_size(egui::vec2(60.0, 60.0), egui::Sense::hover());
            ui.painter().rect_filled(r, 14.0, p.bg2);
            crate::icons::paint(ui, r, "database", 30.0, p.accent);
            ui.add_space(12.0);
            // Smaller in a narrow view, so the title stays on one line.
            ui.label(welcome_title(p, if w < 600.0 { 24.0 } else { 30.0 }));
            ui.add_space(4.0);
            ui.label(RichText::new(crate::i18n::t("MySQL, PostgreSQL, SQLite, MongoDB, Redis và Elasticsearch. Mở một bảng từ cây bên trái, hoặc bắt đầu một truy vấn.")).color(p.fg2));
            ui.add_space(12.0);
            actions(ui);
            ui.add_space(18.0);
            feature_cards(ui, p, w);
            ui.add_space(8.0);
        });
        let h = ui.cursor().top() - top;
        if last.is_none_or(|l| (l - h).abs() > 0.5) {
            ui.data_mut(|d| d.insert_temp(hid, h));
            ui.ctx().request_discard("db welcome measured its height");
        }
    });
}

/// Three cards: side by side at the same height when there is room, else one under the other.
fn feature_cards(ui: &mut egui::Ui, p: &Palette, width: f32) {
    const CARDS: [(&str, &str); 3] = [
        ("Trình soạn truy vấn", "Ctrl+Enter chạy câu lệnh tại con trỏ, Ctrl+Shift+Enter chạy cả script."),
        ("Lưới dữ liệu", "Sửa ô, thêm và xoá dòng, sao chép ô dạng CSV / JSON / INSERT, xuất bảng. Ctrl+C sao chép, Ctrl+Shift+C sao chép kèm tiêu đề, F2 sửa ô."),
        ("Cấu trúc", "Cột, khoá và index của từng bảng, cùng DDL."),
    ];
    let cols = if width >= 600.0 { CARDS.len() } else { 1 };
    // Tighter when stacked, so the whole view fits the smallest window (900x600) without scrolling.
    let (gap, pad) = if cols > 1 { (12.0, 14.0) } else { (8.0, 10.0) };
    let rows = CARDS.len().div_ceil(cols);
    let w = (width - gap * (cols - 1) as f32) / cols as f32;
    let texts: Vec<_> = CARDS
        .iter()
        .map(|(t, d)| {
            let pt = ui.painter();
            let title = pt.layout(crate::i18n::t(t).to_string(), egui::FontId::new(13.0, crate::theme::semibold()), p.fg, w - 2.0 * pad);
            // fg2: fg3 is too faint on the grey card.
            let body = pt.layout(crate::i18n::t(d).to_string(), egui::FontId::proportional(12.0), p.fg2, w - 2.0 * pad);
            (title, body)
        })
        .collect();
    // Side by side they share a height; stacked, each is as tall as its text.
    let hs: Vec<f32> = texts.iter().map(|(t, d)| t.size().y + 4.0 + d.size().y + 2.0 * pad).collect();
    let tall = hs.iter().copied().fold(0.0, f32::max);
    let hs = if cols > 1 { vec![tall; hs.len()] } else { hs };
    let total: f32 = hs.iter().step_by(cols).sum();
    let (area, _) = ui.allocate_exact_size(egui::vec2(width, total + gap * (rows - 1) as f32), egui::Sense::hover());
    for (k, (t, d)) in texts.into_iter().enumerate() {
        let above: f32 = hs[..k / cols * cols].iter().step_by(cols).map(|h| h + gap).sum();
        let min = area.min + egui::vec2((k % cols) as f32 * (w + gap), above);
        ui.painter().rect(egui::Rect::from_min_size(min, egui::vec2(w, hs[k])), 8.0, p.bg2, egui::Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
        let at = min + egui::vec2(pad, pad);
        let below = at + egui::vec2(0.0, t.size().y + 4.0);
        ui.painter().galley(at, t, p.fg);
        ui.painter().galley(below, d, p.fg2);
    }
}

/// Where the header's search box goes between `lo` and `hi`: (left, width), centred on `center`
/// while a box of 220 px or more fits there, else filling the room (at most `max`). None when
/// there is too little room (the tree has the same search).
fn header_box(lo: f32, hi: f32, center: f32, max: f32) -> Option<(f32, f32)> {
    let room = hi - lo;
    if room < 140.0 {
        return None;
    }
    let sym = 2.0 * (center - lo).min(hi - center);
    let w = if sym >= 220.0 { sym.min(max) } else { room.min(max) };
    Some(((center - w / 2.0).min(hi - w).max(lo), w))
}

/// The width of one line of text.
fn text_w(ui: &egui::Ui, text: &str, font: &egui::FontId) -> f32 {
    ui.fonts_mut(|f| f.layout_no_wrap(text.to_string(), font.clone(), Color32::WHITE).size().x)
}

/// Text cut with "…" to `width`, measured in its real font (kit::elide measures the regular one,
/// narrower than the semibold used for names).
fn fit_text(ui: &egui::Ui, text: &str, width: f32, font: &egui::FontId) -> String {
    if text_w(ui, text, font) <= width { text.to_string() } else { kit::elide_with(text, width, |t| text_w(ui, t, font)) }
}

/// A row `h` tall from the start: what it holds is centred in that height. A plain
/// `ui.horizontal` starts lower than the 30 px controls, so labels before them sat too high.
fn line<R>(ui: &mut egui::Ui, h: f32, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), h), egui::Layout::left_to_right(egui::Align::Center), add).inner
}

/// A toolbar: rows 30 px tall that wrap in a narrow view.
fn tool_row<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 30.0), egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true), add).inner
}

/// Goes to the next row of a `tool_row` when `w` does not fit in this one. Needed before a nested
/// Ui (`add_enabled_ui`, a group): egui wraps widgets, not those, and one running past the edge
/// made everything under the toolbar wider than the view.
fn wrap_for(ui: &mut egui::Ui, w: f32) {
    if ui.cursor().left() > ui.max_rect().left() + 0.5 && ui.available_size_before_wrap().x < w {
        ui.end_row();
        ui.set_row_height(30.0);
    }
}

/// A toolbar separator before something `w` wide; the next row instead when that does not fit in
/// this one (a line at the end of a row separates nothing).
fn sep_for(ui: &mut egui::Ui, p: &Palette, w: f32) {
    let gap = ui.spacing().item_spacing.x;
    wrap_for(ui, 13.0 + gap + w);
    if ui.cursor().left() > ui.max_rect().left() + 0.5 {
        kit::tb_sep(ui, p);
    }
}

/// An SQL word before the boxes of a row, in a fixed width so that the boxes line up.
fn word_box(ui: &mut egui::Ui, p: &Palette, w: f32, text: &str) {
    ui.allocate_ui_with_layout(egui::vec2(w, 30.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_min_width(w);
        ui.add(egui::Label::new(RichText::new(text).monospace().color(p.accent)).wrap_mode(egui::TextWrapMode::Extend));
    });
}

/// A toolbar button that can be disabled, wrapped as one piece (see `wrap_for`).
fn gated(ui: &mut egui::Ui, on: bool, label: &str, add: impl FnOnce(&mut egui::Ui) -> egui::Response) -> egui::Response {
    let w = text_w(ui, label, &egui::FontId::proportional(13.0)) + 50.0;
    wrap_for(ui, w);
    ui.add_enabled_ui(on, add).inner
}

/// The last message of a tab, in its toolbar: on one row when it fits in one.
fn note_label(ui: &mut egui::Ui, p: &Palette, text: &str, bad: bool) {
    let w = text_w(ui, text, &egui::FontId::proportional(12.0)).min(ui.max_rect().width());
    wrap_for(ui, w);
    ui.label(RichText::new(text).size(12.0).color(if bad { err_col(p) } else { p.fg2 }));
}

/// The width of a dialog: `w`, or less in a small window.
fn modal_w(ctx: &egui::Context, w: f32) -> f32 {
    w.min(ctx.content_rect().width() - 72.0).max(240.0)
}

/// A button listing a connection's databases, next to a box where the name can also be typed.
/// The list is asked for each time the menu opens, so it is never out of date.
#[derive(Default)]
struct DbPick {
    open: bool,
    req: Option<Pending>,
    list: Vec<String>,
    err: Option<String>,
}

impl DbPick {
    /// Draws the button; the name picked.
    fn ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, conn: &str, cur: &str) -> Option<String> {
        if let Some(r) = self.req.as_ref().and_then(Pending::poll) {
            self.req = None;
            match r {
                Ok(v) => self.list = v.as_array().into_iter().flatten().filter_map(|d| d["name"].as_str().map(str::to_string)).collect(),
                Err(e) => self.err = Some(e),
            }
        }
        let b = kit::btn(ui, p, "chevron-down", "").on_hover_text(crate::i18n::t("Chọn database"));
        let mut pick = None;
        let mut drawn = false;
        egui::Popup::menu(&b).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            drawn = true;
            if !self.open {
                self.open = true;
                self.list.clear();
                self.err = None;
                self.req = Some(backend::get(ctx, &format!("strata:/connections/{}/databases", enc(conn))));
            }
            ui.set_min_width(200.0);
            ui.set_max_width(360.0);
            if self.req.is_some() {
                ui.horizontal(|ui| {
                    kit::spinner(ui, 12.0, p.accent);
                    ui.label(RichText::new(crate::i18n::t("Đang tải…")).size(12.0).color(p.fg2));
                });
            } else if let Some(e) = &self.err {
                ui.add(egui::Label::new(RichText::new(e).size(12.0).color(err_col(p))).wrap());
            } else if self.list.is_empty() {
                ui.label(RichText::new(crate::i18n::t("Không có database nào")).color(p.fg3));
            }
            egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                for n in &self.list {
                    if ui.selectable_label(n == cur, n).clicked() {
                        pick = Some(n.clone());
                        ui.close();
                    }
                }
            });
        });
        if !drawn && self.open {
            self.open = false;
            self.req = None;
        }
        pick
    }
}

fn welcome_title(p: &Palette, size: f32) -> egui::text::LayoutJob {
    use egui::text::{LayoutJob, TextFormat};
    let mut job = LayoutJob::default();
    let font = egui::FontId::new(size, crate::theme::bold());
    job.append(crate::i18n::t("Chào mừng đến với "), 0.0, TextFormat { font_id: font.clone(), color: p.fg, ..Default::default() });
    // Large text needs 3:1: on light themes the brand colours are darkened just enough.
    let brand = |c: Color32| crate::theme::readable(c, p.bg, p.fg, 3.0);
    job.append("Strata ", 0.0, TextFormat { font_id: font.clone(), color: brand(Color32::from_rgb(0x8b, 0x5c, 0xf6)), ..Default::default() });
    job.append("DB Studio", 0.0, TextFormat { font_id: font, color: brand(Color32::from_rgb(0x4f, 0xa8, 0xff)), ..Default::default() });
    job
}

/// A flat toolbar button that stays highlighted while its panel is open.
fn toggle_btn(ui: &mut egui::Ui, p: &Palette, icon: &str, label: &str, on: bool) -> egui::Response {
    let font = egui::FontId::proportional(13.0);
    let w = ui.fonts_mut(|f| f.layout_no_wrap(label.to_string(), font.clone(), p.fg).size().x) + 36.0;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 28.0), egui::Sense::click());
    let (h, d) = kit::anim(ui, &resp);
    if on {
        ui.painter().rect_filled(rect, 6.0, kit::accent_bg(p));
    } else if h > 0.0 || d > 0.0 {
        ui.painter().rect_filled(rect, 6.0, p.bg3.gamma_multiply(h.max(d)));
    }
    let fg = if on { p.accent } else { kit::mix(p.fg2, p.fg, h) };
    crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(rect.left() + 14.0, rect.center().y), egui::vec2(15.0, 15.0)), icon, 15.0, if on { p.accent } else { kit::mix(p.fg2, p.accent, h) });
    ui.painter().text(egui::pos2(rect.left() + 26.0, rect.center().y), egui::Align2::LEFT_CENTER, label, font, fg);
    resp
}

/// 441146 → "441K", like Navicat's row counts.
fn short_count(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        1_000..=999_999 => format!("{}K", n / 1000),
        _ => format!("{:.1}M", n as f64 / 1e6),
    }
}

const ER_MAX: usize = 40;

/// ER diagram tab: Strata's model drawn as a Mermaid erDiagram, with zoom, copy and PNG export.
fn er_ui(ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, v: &mut ErView) {
    if let Some(r) = v.req.as_ref().and_then(Pending::poll) {
        v.req = None;
        match r {
            Ok(t) => {
                v.all = t.as_array().cloned().unwrap_or_default();
                v.tables = v.all.len();
                v.filter = std::env::var("DEVSUITE_NATIVE_DB_ER_FILTER").unwrap_or_default();
                let (sub, _) = crate::dbx::er_subset(&v.all, &v.filter, ER_MAX);
                v.shown = sub.len();
                v.text = crate::dbx::er_mermaid(&v.db, &sub);
                v.drawn = None;
            }
            Err(e) => v.error = Some(e),
        }
    }
    let mut save = false;
    // Wraps when narrow: the buttons ran past the edge, and the diagram was fitted to that wider room.
    tool_row(ui, |ui| {
        ui.add(egui::Label::new(RichText::new(format!("{} › ER", v.db)).family(crate::theme::semibold()).size(15.0)).wrap_mode(egui::TextWrapMode::Extend));
        if v.tables > 0 {
            kit::badge(ui, p, &format!("{} {}", v.tables, crate::i18n::t("bảng")));
        }
        ui.add_space(8.0);
        let r = ui.add(egui::TextEdit::singleline(&mut v.filter).align(egui::Align2::LEFT_CENTER).hint_text(crate::i18n::t("Lọc bảng: orders, user…")).desired_width(200.0).min_size(egui::vec2(0.0, 30.0)));
        if r.changed() {
            let (sub, _) = crate::dbx::er_subset(&v.all, &v.filter, ER_MAX);
            v.shown = sub.len();
            v.text = crate::dbx::er_mermaid(&v.db, &sub);
            v.drawn = None;
            v.fit = true;
        }
        if v.shown < v.tables {
            ui.label(RichText::new(format!("{} {}/{}", crate::i18n::t("đang vẽ"), v.shown, v.tables)).size(12.0).color(kit::warn_text(p))).on_hover_text(crate::i18n::t("Sơ đồ chỉ vẽ tối đa 40 bảng: gõ tên để chọn bảng (kèm các bảng nối khoá ngoại)"));
        }
        if kit::icon_btn(ui, p, "minus", crate::i18n::t("Thu nhỏ")).clicked() {
            v.zoom = (v.zoom / 1.25).max(0.2);
        }
        ui.label(RichText::new(format!("{:.0}%", v.zoom * 100.0)).color(p.fg2));
        if kit::icon_btn(ui, p, "plus", crate::i18n::t("Phóng to")).clicked() {
            v.zoom = (v.zoom * 1.25).min(4.0);
        }
        if kit::btn(ui, p, "", "100%").clicked() {
            v.zoom = 1.0;
        }
        if kit::btn(ui, p, "", crate::i18n::t("Vừa khung")).clicked() {
            v.fit = true;
            v.drawn = None;
        }
        kit::tb_sep(ui, p);
        if gated(ui, !v.text.is_empty(), crate::i18n::t("Sao chép Mermaid"), |ui| kit::btn(ui, p, "copy", crate::i18n::t("Sao chép Mermaid"))).on_hover_text(crate::i18n::t("Dán vào tab Mermaid để sửa")).clicked() {
            ctx.copy_text(v.text.clone());
            kit::toast(ctx, kit::Kind::Ok, crate::i18n::t("Đã sao chép mã Mermaid"));
        }
        save = gated(ui, !v.text.is_empty(), crate::i18n::t("Lưu PNG…"), |ui| kit::btn(ui, p, "save", crate::i18n::t("Lưu PNG…"))).clicked();
    });
    ui.add_space(6.0);
    if let Some(e) = v.error.clone() {
        ui.label(RichText::new(e).color(err_col(p)));
        if !v.conn.is_empty() && kit::btn(ui, p, "refresh", crate::i18n::t("Thử lại")).clicked() {
            v.error = None;
            v.req = Some(backend::get(ctx, &format!("strata:/connections/{}/er?db={}", enc(&v.conn), enc(&v.db))));
        }
        return;
    }
    if v.req.is_some() {
        if wait_ui(ui, p, crate::i18n::t("Đang đọc cấu trúc database…"), Some(crate::i18n::t("Ngừng chờ"))) {
            v.req = None;
            v.error = Some(crate::i18n::t("Đã huỷ").to_string());
        }
        return;
    }
    if v.tables == 0 {
        kit::empty_state(ui, p, "table", crate::i18n::t("Không có bảng"), crate::i18n::t("Database này chưa có bảng nào."), |_| {});
        return;
    }
    if v.shown == 0 {
        // Else an empty frame with only the database name in it.
        kit::empty_state(ui, p, "search", crate::i18n::t("Không có gì khớp."), "", |_| {});
        return;
    }
    // Rasterise at 2× the zoom (sharp on HiDPI); redraw when the zoom or theme changes.
    let key = (p.dark, (v.zoom * 100.0) as u32);
    if v.drawn != Some(key) {
        v.drawn = Some(key);
        let bg = [p.bg.r(), p.bg.g(), p.bg.b()];
        match crate::mermaid::render_image(&v.text, p.dark, bg, v.zoom * ctx.pixels_per_point()) {
            Ok((img, size)) => {
                // Fit: scale to the view's width (not above 100%), then draw again at that zoom.
                let w = ui.available_width() - 16.0;
                if std::mem::take(&mut v.fit) && size.x > 0.0 {
                    let z = (w / size.x).clamp(0.2, 1.0);
                    if (z - v.zoom).abs() > 0.01 {
                        v.zoom = z;
                        v.drawn = None;
                        ctx.request_repaint();
                    }
                }
                v.tex = Some((ctx.load_texture(format!("er-{}", v.db), img, egui::TextureOptions::LINEAR), size));
            }
            Err(e) => v.error = Some(e),
        }
    }
    if save {
        if let Some(path) = rfd::FileDialog::new().set_file_name(format!("{}-er.png", v.db)).add_filter("PNG", &["png"]).save_file() {
            let bg = [p.bg.r(), p.bg.g(), p.bg.b()];
            let r = crate::mermaid::render_image(&v.text, p.dark, bg, 2.0).and_then(|(img, _)| {
                let raw: Vec<u8> = img.pixels().iter().flat_map(|c| c.to_array()).collect();
                image::RgbaImage::from_raw(img.resolution()[0] as u32, img.resolution()[1] as u32, raw).ok_or("image".to_string())?.save(&path).map_err(|e| e.to_string())
            });
            match r {
                Ok(()) => kit::toast(ctx, kit::Kind::Ok, format!("{} {}", crate::i18n::t("Đã lưu"), path.display())),
                Err(e) => kit::toast(ctx, kit::Kind::Error, e),
            }
        }
    }
    if let Some((tex, size)) = &v.tex {
        let sz = *size * v.zoom;
        egui::Frame::new().stroke(egui::Stroke::new(1.0, p.border)).corner_radius(6).show(ui, |ui| {
            egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
                let r = ui.add(egui::Image::new((tex.id(), sz)).sense(egui::Sense::drag()));
                // Drag to pan, Ctrl+wheel to zoom.
                if r.dragged() {
                    let d = r.drag_delta();
                    ui.scroll_with_delta(d);
                }
                if r.hovered() {
                    let z = ui.input(|i| i.zoom_delta());
                    if (z - 1.0).abs() > 0.001 {
                        v.zoom = (v.zoom * z).clamp(0.2, 4.0);
                    }
                }
            });
        });
    }
}

/// Schema comparison: pick source and target (connection + database), compare, then copy or open
/// the SQL that adds what the target lacks. Returns SQL to open in a query tab on the target.
fn compare_ui(ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, v: &mut CompareView, conns: &[(String, String, String)]) -> Option<String> {
    let mut open = None;
    let done = |req: &mut Option<Pending>, out: &mut Option<Vec<Value>>, err: &mut Option<String>| {
        if let Some(r) = req.as_ref().and_then(Pending::poll) {
            *req = None;
            match r {
                Ok(t) => *out = Some(t.as_array().cloned().unwrap_or_default()),
                Err(e) => *err = Some(e),
            }
        }
    };
    let fresh = v.src_req.is_some() || v.dst_req.is_some();
    done(&mut v.src_req, &mut v.src_tables, &mut v.error);
    done(&mut v.dst_req, &mut v.dst_tables, &mut v.error);
    if fresh && v.src_req.is_none() && v.dst_req.is_none() {
        if let (Some(a), Some(b)) = (&v.src_tables, &v.dst_tables) {
            v.diffs = crate::dbx::diff(a, b);
            let target = v.ran.as_ref().map_or(v.dst.0.as_str(), |r| r.1 .0.as_str());
            let engine = conns.iter().find(|c| c.0 == target).map(|c| c.2.as_str()).unwrap_or("");
            v.sql = crate::dbx::diff_sql(engine, a, &v.diffs);
        }
    }
    ui.label(RichText::new(crate::i18n::t("So sánh schema")).family(crate::theme::semibold()).size(15.0));
    ui.add_space(6.0);
    let pick = |ui: &mut egui::Ui, label: &'static str, sel: &mut (String, String), dbs: &mut DbPick, id: &str| {
        tool_row(ui, |ui| {
            ui.allocate_ui_with_layout(egui::vec2(60.0, 30.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.set_min_width(60.0);
                ui.label(RichText::new(crate::i18n::t(label)).color(p.fg2));
            });
            let name = conns.iter().find(|c| c.0 == sel.0).map(|c| c.1.clone()).unwrap_or_default();
            ui.spacing_mut().interact_size.y = 30.0;
            egui::ComboBox::from_id_salt(id).selected_text(name).width(220.0).show_ui(ui, |ui| {
                for (cid, cname, _) in conns {
                    ui.selectable_value(&mut sel.0, cid.clone(), cname);
                }
            });
            wrap_for(ui, 180.0 + 30.0 + 12.0);
            ui.add(egui::TextEdit::singleline(&mut sel.1).align(egui::Align2::LEFT_CENTER).hint_text("database").desired_width(180.0).min_size(egui::vec2(0.0, 30.0)));
            if let Some(n) = dbs.ui(ui, p, ctx, &sel.0, sel.1.trim()) {
                sel.1 = n;
            }
        });
    };
    pick(ui, "Nguồn", &mut v.src, &mut v.src_dbs, "cmp-src");
    pick(ui, "Đích", &mut v.dst, &mut v.dst_dbs, "cmp-dst");
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let can = !v.src.1.trim().is_empty() && !v.dst.1.trim().is_empty() && v.src_req.is_none() && v.dst_req.is_none();
        if ui.add_enabled(can, |ui: &mut egui::Ui| kit::primary_btn(ui, p, "", crate::i18n::t("So sánh"))).on_disabled_hover_text(crate::i18n::t("Nhập database nguồn và đích trước")).clicked() && can {
            v.error = None;
            v.diffs.clear();
            v.sql.clear();
            v.src_tables = None;
            v.dst_tables = None;
            v.ran = Some((v.src.clone(), v.dst.clone()));
            v.src_req = Some(backend::get(ctx, &format!("strata:/connections/{}/er?db={}", enc(&v.src.0), enc(v.src.1.trim()))));
            v.dst_req = Some(backend::get(ctx, &format!("strata:/connections/{}/er?db={}", enc(&v.dst.0), enc(v.dst.1.trim()))));
        }
        if kit::btn(ui, p, "swap", "").on_hover_text(crate::i18n::t("Đổi nguồn và đích")).clicked() {
            std::mem::swap(&mut v.src, &mut v.dst);
        }
    });
    if v.src_req.is_some() || v.dst_req.is_some() {
        if wait_ui(ui, p, crate::i18n::t("Đang đọc hai schema…"), Some(crate::i18n::t("Ngừng chờ"))) {
            v.src_req = None;
            v.dst_req = None;
            v.error = Some(crate::i18n::t("Đã huỷ").to_string());
        }
        return None;
    }
    if let Some(e) = &v.error {
        ui.label(RichText::new(e).color(err_col(p)));
    }
    let (Some(src), Some(_)) = (&v.src_tables, &v.dst_tables) else { return None };
    // Source or target changed since: the results (and their SQL) are for another pair, and
    // "Open in query tab" would open them on the wrong database.
    if v.ran.as_ref() != Some(&(v.src.clone(), v.dst.clone())) {
        ui.add_space(8.0);
        ui.label(RichText::new(crate::i18n::t("Nguồn hoặc đích đã đổi: bấm So sánh để so sánh lại.")).color(p.fg2));
        return None;
    }
    ui.add_space(8.0);
    use crate::dbx::Diff;
    if v.diffs.is_empty() {
        ui.label(RichText::new(format!("✓ {}", crate::i18n::t("Hai schema giống nhau"))).color(kit::ok_text(p)));
        return None;
    }
    let (green, red_c, amber) = (kit::ok_text(p), kit::bad_text(p), kit::warn_text(p));
    ui.columns(2, |cols| {
        egui::ScrollArea::vertical().id_salt("cmp-list").max_height(cols[0].available_height()).show(&mut cols[0], |ui| {
            for d in &v.diffs {
                let (sign, col, text) = match d {
                    Diff::TableMissing(t) => ("+", green, format!("{t}  — {}", crate::i18n::t("bảng chỉ có ở nguồn"))),
                    Diff::TableExtra(t) => ("−", red_c, format!("{t}  — {}", crate::i18n::t("bảng chỉ có ở đích"))),
                    Diff::ColumnMissing(t, c, ty) => ("+", green, format!("{t}.{c} {ty}")),
                    Diff::ColumnExtra(t, c) => ("−", red_c, format!("{t}.{c}  — {}", crate::i18n::t("cột chỉ có ở đích"))),
                    Diff::TypeDiffers(t, c, a, b) => ("~", amber, format!("{t}.{c}: {b} → {a}")),
                };
                ui.horizontal_top(|ui| {
                    ui.label(RichText::new(sign).monospace().strong().color(col));
                    // Wraps under itself, in the column beside its sign.
                    ui.vertical(|ui| ui.add(egui::Label::new(RichText::new(text).monospace().size(12.5)).wrap()));
                });
            }
        });
        let ui = &mut cols[1];
        tool_row(ui, |ui| {
            ui.label(RichText::new(crate::i18n::t("SQL cho đích")).family(crate::theme::semibold()));
            if kit::btn(ui, p, "copy", crate::i18n::t("Sao chép")).clicked() {
                ui.ctx().copy_text(v.sql.clone());
            }
            if kit::btn(ui, p, "file", crate::i18n::t("Mở trong tab Query")).on_hover_text(crate::i18n::t("Xem lại rồi tự chạy; không có gì bị xoá")).clicked() {
                open = Some(v.sql.clone());
            }
        });
        egui::ScrollArea::vertical().id_salt("cmp-sql").show(ui, |ui| {
            ui.add(egui::TextEdit::multiline(&mut v.sql.as_str()).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY));
        });
    });
    let _ = src;
    open
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_literals() {
        // Numbers stay bare; codes with a leading zero, words Rust would parse as floats, and
        // anything else are quoted.
        for (v, want) in [("42", "42"), ("-3.5", "-3.5"), ("0", "0"), ("0.25", "0.25"), ("1e3", "1e3"), ("+7", "+7"), (" 12 ", "12")] {
            assert_eq!(quote_val(v), want, "{v}");
        }
        for (v, want) in [("007", "'007'"), ("-007", "'-007'"), ("nan", "'nan'"), ("inf", "'inf'"), ("Infinity", "'Infinity'"), ("", "''"), ("e", "'e'"), ("1-2", "'1-2'"), ("O'Brien", "'O''Brien'")] {
            assert_eq!(quote_val(v), want, "{v}");
        }
        assert!(PAGE_SIZES.contains(&200));
    }

    #[test]
    fn filter_escapes() {
        let w = |engine: &str, op: usize, a: &str| build_where(engine, &[Cond { on: true, col: "c".into(), op, a: a.into(), ..Default::default() }]);
        // LIKE wildcards in the value match themselves.
        assert_eq!(w("mysql", 6, "50%"), "`c` LIKE '%50!%%' ESCAPE '!'");
        assert_eq!(w("postgres", 8, "a_b"), "\"c\" LIKE 'a!_b%' ESCAPE '!'");
        assert_eq!(w("sqlite", 9, "hi!"), "\"c\" LIKE '%hi!!' ESCAPE '!'");
        assert_eq!(w("mssql", 6, "[a]"), "[c] LIKE '%![a]%' ESCAPE '!'");
        // Nothing special: no ESCAPE clause.
        assert_eq!(w("sqlite", 6, "x"), "\"c\" LIKE '%x%'");
        assert_eq!(w("mysql", 6, "O'Brien"), "`c` LIKE '%O''Brien%'");
        // MySQL reads backslashes in strings: doubled there only.
        assert_eq!(w("mysql", 0, r"C:\temp"), r"`c` = 'C:\\temp'");
        assert_eq!(w("postgres", 0, r"C:\temp"), r#""c" = 'C:\temp'"#);
        assert_eq!(w("mysql", 6, r"a\b"), r"`c` LIKE '%a\\b%' ESCAPE '!'");
        assert_eq!(w("mysql", 16, r"a\b, 2"), r"`c` IN ('a\\b', 2)");
        let two = [Cond { on: true, col: "c".into(), op: 0, a: "1".into(), ..Default::default() }, Cond { on: true, or: true, col: "c".into(), op: 10, ..Default::default() }];
        assert_eq!(build_where("sqlite", &two), "\"c\" = 1 OR \"c\" IS NULL");
    }

    #[test]
    fn typed_numbers_keep_their_digits() {
        assert_eq!(parse_val(" 42 ", "int", None), json!(42));
        assert_eq!(parse_val("18446744073709551615", "bigint unsigned", None), json!(18446744073709551615u64));
        assert_eq!(parse_val("1.50", "decimal(10,2)", None), json!(1.5));
        // More digits than a float holds: sent as typed, not rounded.
        assert_eq!(parse_val("12345678901234567.89", "decimal(30,2)", None), json!("12345678901234567.89"));
        assert_eq!(parse_val("abc", "int", None), json!("abc"));
        assert_eq!((sig_digits("12345678901234567.89"), sig_digits("1.50"), sig_digits("-0.000120"), sig_digits("1e300"), sig_digits("100")), (19, 2, 2, 1, 3));
    }

    #[test]
    fn picked_query_lands() {
        // An empty editor, or the same text, is replaced; other text is kept by a new tab.
        assert!(!into_new_tab("", "select 1", false));
        assert!(!into_new_tab("  \n", "select 1", false));
        assert!(!into_new_tab("select 1", " select 1 ", false));
        assert!(into_new_tab("select 2", "select 1", false));
        assert!(into_new_tab("", "select 1", true));
    }

    #[test]
    fn close_to_the_right() {
        let stay = [false, false, true, false, false];
        assert_eq!(close_right_plan(&stay, 1, 4), (vec![false, false, false, true, true], 1));
        assert_eq!(close_right_plan(&stay, 1, 2).1, 2);
        assert_eq!(close_right_plan(&stay, 1, 0).1, 0);
        // The last tab: nothing goes.
        assert_eq!(close_right_plan(&stay, 4, 3), (vec![false; 5], 3));
        assert_eq!(close_right_plan(&[false; 4], 0, 0), (vec![false, true, true, true], 0));
    }

    #[test]
    fn column_selection() {
        let mut s = GridSel::default();
        s.select_col(2, 9, false);
        assert_eq!(s.bounds(), (0, 9, 2, 2));
        assert_eq!(s.cur, (0, 2));
        assert!(s.has(5, 2) && !s.has(5, 1));
        // Shift: from the first selected column to this one.
        s.select_col(4, 9, true);
        assert_eq!(s.bounds(), (0, 9, 2, 4));
        // Shift without a selection: only that column.
        let mut t = GridSel::default();
        t.select_col(1, 3, true);
        assert_eq!(t.bounds(), (0, 3, 1, 1));
    }

    #[test]
    fn delete_key() {
        let mut e = Edit::default();
        e.inserts = vec![vec![None], vec![Some(json!(1))], vec![None]];
        // Rows 1..=3 of 3 loaded rows (keyed), plus the first new row (index 3).
        assert_eq!(apply_delete(&mut e, 1, 3, 3, true), 3);
        assert_eq!(e.deletes.iter().copied().collect::<Vec<_>>(), vec![1, 2]);
        assert_eq!(e.inserts, vec![vec![Some(json!(1))], vec![None]]);
        // Delete again on rows all marked: unmarked.
        assert_eq!(apply_delete(&mut e, 1, 2, 3, true), 2);
        assert!(e.deletes.is_empty());
        // Some marked, some not: all marked.
        e.deletes.insert(0);
        apply_delete(&mut e, 0, 1, 3, true);
        assert_eq!(e.deletes.len(), 2);
        // Without a primary key, loaded rows stay; new rows go (from the end, so indexes hold).
        let mut n = Edit::default();
        n.inserts = vec![vec![Some(json!("a"))], vec![Some(json!("b"))], vec![Some(json!("c"))]];
        assert_eq!(apply_delete(&mut n, 0, 3, 2, false), 2);
        assert!(n.deletes.is_empty());
        assert_eq!(n.inserts, vec![vec![Some(json!("c"))]]);
    }

    #[test]
    fn copy_keys() {
        // Ctrl+C arrives as egui's Copy event: plain TSV.
        assert_eq!(copy_kind(true, true, false, false), Some(false));
        // Ctrl+Shift+C is no Copy event, only the C key: TSV with the header.
        assert_eq!(copy_kind(false, true, true, true), Some(true));
        assert_eq!(copy_kind(true, true, true, false), Some(true));
        // C alone, Shift+C, or nothing: no copy.
        assert_eq!(copy_kind(false, false, false, true), None);
        assert_eq!(copy_kind(false, false, true, true), None);
        assert_eq!(copy_kind(false, true, false, false), None);
        // What each copies: one cell as it is, or with its column name.
        let mut s = GridSel::default();
        s.set((0, 1), false);
        let rows = vec![json!([1, "Hà Nội"])];
        let cols = vec!["id".to_string(), "city".to_string()];
        assert_eq!(sel_text(&s, &rows, None, &cols, 1, None, "t", ""), "Hà Nội");
        assert_eq!(sel_text(&s, &rows, None, &cols, 1, Some(crate::dbx::CopyAs::Tsv), "t", ""), "city\nHà Nội");
    }

    #[test]
    fn scripts_from_answers() {
        let desc = json!({ "columns": [{ "name": "id", "data_type": "int" }, { "name": "", "data_type": "x" }, { "name": "ten", "data_type": "text" }] });
        assert_eq!(script_text(Script::Select, "mysql", None, "kh", &desc), "SELECT\n  `id`,\n  `ten`\nFROM `kh`\nLIMIT 100;\n");
        assert!(script_text(Script::Insert, "postgres", Some("app"), "kh", &desc).starts_with("INSERT INTO \"app\".\"kh\" (\n  \"id\",\n  \"ten\"\n)"));
        assert_eq!(script_text(Script::Create, "sqlite", None, "kh", &json!({ "ddl": "CREATE TABLE kh (id int)" })), "CREATE TABLE kh (id int);\n");
        assert_eq!(script_text(Script::Create, "sqlite", None, "kh", &json!({})), "");
        // Columns unknown: SELECT *.
        assert!(script_text(Script::Select, "sqlite", None, "kh", &json!({})).contains("  *\n"));
        // UPDATE / DELETE: keyed on the primary key from the description.
        let keyed = json!({ "columns": [{ "name": "id", "data_type": "int", "primary_key": true }, { "name": "ten", "data_type": "text" }] });
        assert_eq!(script_text(Script::Update, "mysql", None, "kh", &keyed), "UPDATE `kh`\nSET\n  `ten` = NULL -- text\nWHERE `id` = NULL;\n");
        assert_eq!(script_text(Script::Delete, "mysql", None, "kh", &keyed), "DELETE FROM `kh`\nWHERE `id` = NULL;\n");
        assert_eq!(script_text(Script::Delete, "mysql", None, "kh", &desc), "DELETE FROM `kh`\nWHERE 1 = 0;\n");
    }

    #[test]
    fn held_run_timing() {
        // Run pressed at 10 s, confirmed at 25 s: the run is timed from 25 s.
        let mut h = Some(("delete from t where id = 1".to_string(), 10.0));
        restart_hist(&mut h, 25.0);
        assert_eq!(h, Some(("delete from t where id = 1".to_string(), 25.0)));
        let mut none: Option<(String, f64)> = None;
        restart_hist(&mut none, 25.0);
        assert!(none.is_none());
    }

    #[test]
    fn shown_rows() {
        let cols = vec!["id".to_string(), "city".to_string()];
        let set = json!({ "rows": [[1, "Hà Nội"], [2, "Huế"], [3, "hà giang"], [4, null]] });
        let r = view_rows(&cols, &set, &[("id".into(), true)], " HÀ ");
        assert_eq!(r, vec![json!([3, "hà giang"]), json!([1, "Hà Nội"])]);
        assert_eq!(view_rows(&cols, &set, &[], "").len(), 4);
        assert_eq!(short_sql("a\n".repeat(20).as_str()).lines().count(), 15);
        assert_eq!(short_sql("  select 1  "), "select 1");
    }

    #[test]
    fn column_in_list() {
        let vals = vec![json!(3), json!(null), json!("O'Brien"), json!(3), json!("42"), json!(true), json!(1.5), json!("Hà Nội"), json!("O'Brien")];
        assert_eq!(in_list(&vals), ("(3, 'O''Brien', '42', TRUE, 1.5, 'Hà Nội')".to_string(), 6));
        assert_eq!(in_list(&[json!(null)]), ("()".to_string(), 0));
        assert_eq!(in_list(&[]).1, 0);
        // A number and the same digits as text are different values.
        assert_eq!(in_list(&[json!(7), json!("7")]).0, "(7, '7')");
    }

    fn query_tab(conn: &str, sql: &str) -> Tab {
        Tab { conn: conn.into(), engine: "sqlite".into(), nav: NavUi::default(), title: "Q".into(), kind: TabKind::Query { db: Some("main".into()), sql: sql.into(), results: None, req: None, result_idx: 0, x: Box::default() }, error: None, edit: Edit::default(), job: None, note: None, guard: None, popped: None }
    }

    #[test]
    fn closed_tabs() {
        // Only query tabs with text are kept.
        assert!(closed_buffer(&query_tab("c1", "  \n")).is_none());
        let b = closed_buffer(&query_tab("c1", "select 1")).unwrap();
        assert_eq!((b.conn.as_str(), b.db.as_deref(), b.sql.as_str()), ("c1", Some("main"), "select 1"));
        let mut list = vec![];
        for k in 0..(CLOSED_MAX + 5) {
            push_closed(&mut list, closed_buffer(&query_tab("c1", &format!("select {k}"))).unwrap());
        }
        // The oldest go first; the newest is last.
        assert_eq!(list.len(), CLOSED_MAX);
        assert_eq!(list.last().unwrap().sql, format!("select {}", CLOSED_MAX + 4));
        assert_eq!(list[0].sql, "select 5");
        // The same text closed again moves to the end instead of being there twice.
        push_closed(&mut list, closed_buffer(&query_tab("c1", "select 5")).unwrap());
        assert_eq!(list.len(), CLOSED_MAX);
        assert_eq!(list.last().unwrap().sql, "select 5");
        assert_eq!(list.iter().filter(|b| b.sql == "select 5").count(), 1);
        // On another connection it is another tab.
        push_closed(&mut list, closed_buffer(&query_tab("c2", "select 5")).unwrap());
        assert_eq!(list.iter().filter(|b| b.sql == "select 5").count(), 2);
    }

    #[test]
    fn page_as_select() {
        let s = view_select_sql("mysql", None, "kh", " id > 3 ", &[("ten".into(), false), ("id".into(), true)], 2, 100);
        assert_eq!(s, "SELECT *\nFROM `kh`\nWHERE id > 3\nORDER BY `ten` ASC, `id` DESC\nLIMIT 100 OFFSET 200;\n");
        // First page: no OFFSET; no filter, no sort: neither clause.
        assert_eq!(view_select_sql("postgres", Some("app"), "kh", "", &[], 0, 200), "SELECT *\nFROM \"app\".\"kh\"\nLIMIT 200;\n");
        // A comment ending the filter does not swallow the clauses after it.
        assert!(view_select_sql("sqlite", None, "t", "a = 1 -- x", &[("a".into(), false)], 0, 100).contains("-- x\nORDER BY"));
        // SQL Server pages with OFFSET … FETCH, which needs an ORDER BY.
        assert_eq!(view_select_sql("mssql", None, "t", "", &[], 1, 50), "SELECT *\nFROM [t]\nORDER BY (SELECT NULL)\nOFFSET 50 ROWS FETCH NEXT 50 ROWS ONLY;\n");
        // A page size of 0 and a huge page do not panic.
        assert!(view_select_sql("mysql", None, "t", "", &[], u64::MAX, 0).contains("LIMIT 1 OFFSET"));
    }

    #[test]
    fn connection_form_checks() {
        let base = Form { kind: "mysql".into(), host: "127.0.0.1".into(), port: "3306".into(), ..Default::default() };
        assert_eq!(form_problem(&base), None);
        // An empty port means the default one.
        assert_eq!(form_problem(&Form { port: " ".into(), ..base.clone() }), None);
        for bad in ["0", "70000", "33o6", "-1"] {
            assert!(form_problem(&Form { port: bad.into(), ..base.clone() }).is_some(), "{bad}");
        }
        assert!(form_problem(&Form { host: "  ".into(), ..base.clone() }).is_some());
        // A Strata profile that connects by URL needs no host.
        assert_eq!(form_problem(&Form { host: String::new(), raw: json!({ "url": "mysql://h/db" }), ..base.clone() }), None);
        let lite = Form { kind: "sqlite".into(), ..Default::default() };
        assert!(form_problem(&lite).is_some());
        assert_eq!(form_problem(&Form { file: "D:\\a.db".into(), ..lite }), None);
        // A copy: same settings, no id, no password, a new name.
        let c = json!({ "id": "x1", "name": "Prod DB", "kind": "postgres", "host": "h", "port": 5432, "has_password": true, "ssh": { "host": "jump" } });
        let d = dup_form(&c);
        assert_eq!((d.kind.as_str(), d.host.as_str(), d.port.as_str()), ("postgres", "h", "5432"));
        assert!(d.name.contains("Prod DB") && d.name != "Prod DB");
        assert!(d.raw.get("id").is_none() && d.raw.get("has_password").is_none());
        let body = form_body(&d);
        assert_eq!(body["ssh"]["host"], "jump");
        assert!(body.get("id").is_none() && body.get("password").is_none());
    }

    #[test]
    fn ssh_tunnel_form() {
        let c = json!({ "id": "x1", "name": "A", "kind": "mysql", "host": "h", "port": 3306, "has_password": true,
            "ssh": { "enabled": true, "host": "jump", "port": 2222, "user": "u", "auth": "password", "password": null, "private_key_path": null, "passphrase": null } });
        let f = form_from(&c);
        assert_eq!((f.ssh, f.ssh_host.as_str(), f.ssh_port.as_str(), f.ssh_user.as_str(), f.ssh_key), (true, "jump", "2222", "u", false));
        assert_eq!(form_problem(&f), None);
        // Secrets not typed are not sent at all: the stored ones stay.
        let b = form_body(&f);
        assert!(b["ssh"].get("password").is_none() && b["ssh"].get("passphrase").is_none() && b.get("password").is_none());
        assert_eq!((b["ssh"]["enabled"].as_bool(), b["ssh"]["port"].as_u64(), b["ssh"]["auth"].as_str()), (Some(true), Some(2222), Some("password")));
        let typed = Form { ssh_secret: "s".into(), ..f.clone() };
        assert_eq!(form_body(&typed)["ssh"]["password"], "s");
        assert_ne!(form_state(&typed), form_state(&f));
        let key = Form { ssh_key: true, ssh_key_path: " C:/k ".into(), ssh_secret: "s".into(), ..f.clone() };
        let b = form_body(&key);
        assert_eq!((b["ssh"]["private_key_path"].as_str(), b["ssh"]["passphrase"].as_str()), (Some("C:/k"), Some("s")));
        assert!(b["ssh"].get("password").is_none());
        // A bad port is noticed, though it would be saved as 0.
        let bad = Form { ssh_port: "x".into(), ..f.clone() };
        assert!(form_problem(&bad).is_some() && form_state(&bad) != form_state(&f));
        for bad in [Form { ssh_host: " ".into(), ..f.clone() }, Form { ssh_user: String::new(), ..f.clone() }, Form { ssh_key: true, ..f.clone() }] {
            assert!(form_problem(&bad).is_some());
        }
        // A copy has no password of its own: it must be typed.
        let d = dup_form(&c);
        assert_eq!(form_problem(&d), Some("Nhập mật khẩu SSH"));
        assert_eq!(form_problem(&Form { ssh_secret: "s".into(), ..d }), None);
        // Off: nothing of it is asked for, and a profile without a tunnel stays without one.
        assert_eq!(form_problem(&Form { ssh: false, ssh_host: String::new(), ..f }), None);
        assert!(form_body(&form_from(&json!({ "id": "x2", "kind": "mysql", "host": "h" }))).get("ssh").is_none());
        // With a tunnel, the host of the form is used even when the profile has a URL.
        let url = Form { kind: "mysql".into(), ssh: true, raw: json!({ "url": "mysql://h/db" }), ..Default::default() };
        assert_eq!(form_problem(&url), Some("Nhập máy chủ"));
    }

    #[test]
    fn editor_find_bar() {
        let sql = "select a from t where a = 1";
        let mut b = FindBar { q: "a".into(), to: "bb".into(), from: 8, ..Default::default() };
        b.refresh(sql);
        assert_eq!((b.hits.clone(), b.cur), (vec![7, 22], 1));
        b.step(false);
        assert_eq!((b.cur, b.from), (0, 7));
        // One is replaced and the next one follows; it is not found inside the new text.
        let (text, n) = b.replaced(sql, false).unwrap();
        assert_eq!((text.as_str(), n), ("select bb from t where a = 1", 1));
        b.refresh(&text);
        assert_eq!((b.hits.clone(), b.cur), (vec![23], 0));
        assert_eq!(b.replaced(&text, true), Some(("select bb from t where bb = 1".to_string(), 1)));
        b.refresh("nothing");
        b.step(true);
        assert_eq!(b.replaced("nothing", true), None);
    }

    #[test]
    fn editor_replace_is_one_undo_step() {
        let ctx = egui::Context::default();
        let id = egui::Id::NULL.with("t");
        let mut sql = "a a".to_string();
        edit_sql(&ctx, id, &mut sql, "b b".into(), 3);
        assert_eq!(sql, "b b");
        let st = egui::TextEdit::load_state(&ctx, id).unwrap();
        let now = (st.cursor.char_range().unwrap(), sql);
        assert_eq!(st.undoer().undo(&now).map(|s| s.1.clone()), Some("a a".to_string()));
    }

    #[test]
    fn row_limits() {
        assert_eq!(QueryX::default().row_limit(), 5000);
        assert_eq!(QueryX { limit: 1000, ..Default::default() }.row_limit(), 1000);
        assert!(ROW_LIMITS.contains(&ROW_LIMIT) && ROW_LIMITS.is_sorted());
    }

    #[test]
    fn key_needs_all_its_columns() {
        let page = json!({ "result": { "columns": [{ "name": "a" }, { "name": "b" }], "rows": [] } });
        let k = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(usable_pk(k(&["a", "b"]), Some(&page)), k(&["a", "b"]));
        assert!(usable_pk(k(&["a", "c"]), Some(&page)).is_empty());
        assert!(usable_pk(k(&["a"]), None).is_empty());
    }

    #[test]
    fn form_changes_are_noticed() {
        let mut f = form_from(&json!({ "id": "x1", "name": "A", "kind": "mysql", "host": "h", "port": 3306 }));
        f.start = form_state(&f);
        assert_eq!(form_state(&f), f.start);
        // A test result is not an edit; a bad port is one, though it is saved as 0 like an empty one.
        f.test = Some(("ok".into(), false));
        assert_eq!(form_state(&f), f.start);
        f.port = "33o6".into();
        assert_ne!(form_state(&f), f.start);
        f.port = "3306".into();
        f.env = "other".into();
        assert_ne!(form_state(&f), f.start);
    }

    #[test]
    fn header_search_place() {
        // Room on both sides of the middle: centred there.
        assert_eq!(header_box(100.0, 1300.0, 700.0, 420.0), Some((490.0, 420.0)));
        // Less room on one side: narrower, still centred.
        assert_eq!(header_box(340.0, 880.0, 480.0, 420.0), Some((340.0, 280.0)));
        // Nothing left around the middle: it fills the room.
        assert_eq!(header_box(470.0, 780.0, 480.0, 420.0), Some((470.0, 310.0)));
        assert_eq!(header_box(470.0, 560.0, 480.0, 420.0), None);
    }

    #[test]
    fn rows_and_names_copied() {
        assert_eq!(ident_list("mysql", &["id", "", "a`b"]), "`id`, `a``b`");
        assert_eq!(ident_list("postgres", &["Tên"]), "\"Tên\"");
        let cols = vec!["id".to_string(), "city".to_string()];
        let rows = vec![json!([1, "Huế"])];
        let mut e = Edit::default();
        e.cells.insert((0, 1), json!("Hà Nội"));
        let v: Value = serde_json::from_str(&row_json(&cols, &rows, Some(&e), 0)).unwrap();
        assert_eq!(v, json!({ "id": 1, "city": "Hà Nội" }));
        // Edits of a column the page does not have, or a too long new row, are left out.
        let rs = json!({ "columns": [{ "name": "id" }], "rows": [[1]] });
        let mut e = Edit::default();
        e.cells.insert((0, 5), json!("x"));
        e.inserts.push(vec![Some(json!(2)), Some(json!(3))]);
        let ch = build_changes(&rs, &["id".to_string()], &e);
        assert_eq!(ch, vec![json!({ "op": "insert", "values": { "id": 2 } })]);
    }

    #[test]
    fn recently_closed_menu() {
        let buf = |conn: &str, title: &str, sql: &str| crate::dbx::Buffer { conn: conn.into(), db: None, title: title.into(), sql: sql.into() };
        let long = "Truy vấn đơn hàng của khách ở Hà Nội và Thành phố Hồ Chí Minh năm nay";
        let list = vec![buf("c1", "Đầu tiên", "select 1"), buf("gone", "Mất kết nối", "select 2"), buf("c1", "  ", "\n  select *\nfrom t"), buf("c2", long, "select 4")];
        let m = closed_menu(&list, |c| c != "gone", 10);
        // Newest first, the tab on a deleted connection left out, indices into `list`.
        assert_eq!(m.iter().map(|x| x.0).collect::<Vec<_>>(), vec![3, 2, 0]);
        // A long Vietnamese name is cut on a character, not a byte.
        assert_eq!(m[0].1.chars().count(), 48);
        assert!(m[0].1.ends_with('…') && m[0].1.starts_with("Truy vấn đơn hàng"));
        // No name: the first line of the SQL.
        assert_eq!(m[1].1, "select *");
        assert_eq!(m[1].2, "select *\nfrom t");
        assert_eq!(m[2].1, "Đầu tiên");
        assert_eq!(closed_menu(&list, |_| true, 2).iter().map(|x| x.0).collect::<Vec<_>>(), vec![3, 2]);
        assert!(closed_menu(&[], |_| true, 5).is_empty());
    }

    #[test]
    fn unsaved_counts_the_cell_being_typed() {
        let mut e = Edit::default();
        assert_eq!(e.unsaved(), 0);
        e.editing = Some((0, 1, "Lê".into(), true));
        assert_eq!(e.unsaved(), 1);
        e.cells.insert((0, 1), json!("x"));
        e.cells.insert((2, 0), json!("y"));
        // Never more than the changes when they already include the row being typed in.
        assert_eq!(e.unsaved(), e.count());
        e.editing = None;
        assert_eq!(e.unsaved(), 2);
    }

    #[test]
    fn popped_tab_windows() {
        assert_eq!(popup_title("users", "Local MySQL"), "users · Local MySQL");
        // Query tabs already end with their connection.
        assert_eq!(popup_title("Truy vấn 2 · Local MySQL", "Local MySQL"), "Truy vấn 2 · Local MySQL");
        assert_eq!(popup_title(" users ", ""), "users");
        // The next tab still in the strip, both ways, wrapping.
        let popped = [false, true, false, true];
        assert_eq!(step_shown(&popped, 0, true), Some(2));
        assert_eq!(step_shown(&popped, 2, true), Some(0));
        assert_eq!(step_shown(&popped, 0, false), Some(2));
        assert_eq!(step_shown(&popped, 1, false), Some(0));
        assert_eq!(step_shown(&[false], 0, true), Some(0));
        assert_eq!(step_shown(&[true, true], 1, true), None);
        assert_eq!(step_shown(&[], 0, true), None);
    }

    #[test]
    fn one_statement_is_sent_as_parsed() {
        // A routine between DELIMITER lines: the lines go, the offset points at CREATE.
        let q = "DELIMITER //\nCREATE PROCEDURE p()\nBEGIN\n  SELECT 1;\nEND//\nDELIMITER ;";
        let b = crate::dbx::Batch::new(5, q, "mysql");
        assert_eq!(single_stmt(5, q, &b.stmts), (18, "CREATE PROCEDURE p()\nBEGIN\n  SELECT 1;\nEND".to_string()));
        // The same text, or nothing parsed: sent as it is.
        let plain = vec![(3, "select 1".to_string())];
        assert_eq!(single_stmt(3, " select 1 ", &plain), (3, " select 1 ".to_string()));
        assert_eq!(single_stmt(0, "-- x", &[]), (0, "-- x".to_string()));
        // Several statements are a script (run one by one elsewhere): untouched here.
        let two = vec![(0, "a".to_string()), (2, "b".to_string())];
        assert_eq!(single_stmt(0, "a;b", &two), (0, "a;b".to_string()));
    }

    #[test]
    fn page_row_range() {
        assert_eq!(page_rows(0, 200, 200), Some((1, 200)));
        assert_eq!(page_rows(2, 100, 37), Some((201, 237)));
        assert_eq!(page_rows(0, 200, 0), None);
        assert_eq!(page_rows(u64::MAX, 1000, 5), Some((u64::MAX, u64::MAX)));
    }

    #[test]
    fn session_scripts_stay_together() {
        for q in ["BEGIN", "start transaction", "SET @a = 1", "USE shop", "PRAGMA foreign_keys = OFF", "LOCK TABLES t WRITE", "CREATE TEMP TABLE t (a int)", "create or replace temporary view v as select 1", "-- note\nROLLBACK", "/* x */ commit", "/*!40101 SET NAMES utf8 */", "SELECT LAST_INSERT_ID()"] {
            assert!(session_stmt(q, "mysql"), "{q}");
        }
        assert!(session_stmt("select @n + 1", "mysql"));
        for q in ["SELECT 1", "START SLAVE", "CREATE TABLE temp_x (a int)", "insert into t values ('a@b.com')", "grant select on t to 'u'@'h'", "delete from t", "-- begin", ""] {
            assert!(!session_stmt(q, "mysql"), "{q}");
        }
        let v = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(leaves_open(&v(&["BEGIN", "DELETE FROM t"]), "mysql"));
        assert!(leaves_open(&v(&["BEGIN", "SAVEPOINT a", "ROLLBACK TO a"]), "mysql"));
        assert!(!leaves_open(&v(&["BEGIN", "DELETE FROM t", "ROLLBACK"]), "mysql"));
        assert!(!leaves_open(&v(&["SET x = 1"]), "mysql"));
    }

    #[test]
    fn script_as_one_text() {
        // The statements keep their offsets; comments and DELIMITER lines between them go.
        let q = "begin; -- a\ndelete from t;\nrollback";
        let st = vec![(5, "begin".to_string()), (17, "delete from t".to_string()), (32, "rollback".to_string())];
        assert_eq!(one_script(5, q, &st), "begin\n;    \ndelete from t\n;rollback");
        // One character between two statements: the `;` itself.
        assert_eq!(one_script(0, "a;b;", &[(0, "a".to_string()), (2, "b".to_string())]), "a;b ");
        // The script as dbx splits it: DELETE does not leave the text.
        let b = crate::dbx::Batch::new(0, "BEGIN;\nDELETE FROM t;\nROLLBACK;", "sqlite");
        assert_eq!(one_script(0, "BEGIN;\nDELETE FROM t;\nROLLBACK;", &b.stmts), "BEGIN\n;DELETE FROM t\n;ROLLBACK ");
        let mut v = json!({ "results": [{}, {}] });
        tag_block(&mut v, &["a".to_string(), "b".to_string()]);
        assert_eq!(v["results"][1], json!({ "_sql": "b", "_n": 2 }));
        let mut v = json!({ "results": [{}] });
        tag_block(&mut v, &["a".to_string(), "b".to_string()]);
        assert_eq!(v, json!({ "results": [{}] }));
    }

    #[test]
    fn binary_cells() {
        assert_eq!(hex_cell("0x00ff"), Some(("00ff", true)));
        assert_eq!(hex_cell("0x"), Some(("", true)));
        assert_eq!(hex_cell("0xab… (5000 bytes)"), Some(("ab", false)));
        assert_eq!(hex_cell("0xabc"), None);
        assert_eq!(hex_cell("0xAB"), None);
        assert_eq!(hex_cell("ab"), None);
        assert!(is_bin("BLOB", &json!("0x00ff")) && is_bin("VARBINARY", &json!("0x01")) && is_bin("BYTEA", &json!("0x01")));
        // A text column can hold "0x…" for real; the cut form is only written by the engine.
        assert!(!is_bin("VARCHAR", &json!("0x00ff")) && !is_bin("", &json!("0x00ff")) && !is_bin("BLOB", &json!("text")) && !is_bin("BLOB", &Value::Null));
        assert!(is_bin("TEXT", &json!("0xab… (5000 bytes)")));
        assert_eq!(bin_literal("sqlite", "0x00ff"), "X'00ff'");
        assert_eq!(bin_literal("mssql", "0x00ff"), "0x00ff");
        assert_eq!(bin_literal("postgres", "0x00ff"), "'\\x00ff'::bytea");
        assert_eq!(bin_literal("mysql", "0xab… (5000 bytes)"), "NULL /* (5000 bytes) */");
        // Copied as INSERT: a literal, not the text.
        let types = vec!["INTEGER".to_string(), "BLOB".to_string()];
        let mut rows = vec![vec![json!(1), json!("0x00ff")], vec![json!(2), json!("it's")]];
        let lits = take_bins("sqlite", &types, &mut rows);
        let cols = vec!["id".to_string(), "b".to_string()];
        let text = crate::dbx::copy_as(crate::dbx::CopyAs::Insert, "sqlite", "t", &cols, &rows, true);
        assert_eq!(put_bins(&text, &lits), "INSERT INTO \"t\" (\"id\", \"b\") VALUES (1, X'00ff');\nINSERT INTO \"t\" (\"id\", \"b\") VALUES (2, 'it''s');");
        // A duplicated row leaves them to their default.
        assert_eq!(dup_row(vec![json!(1), json!("0x00ff")], &types), (vec![Some(json!(1)), None], 1));
        assert_eq!(dup_row(vec![json!(1)], &types), (vec![Some(json!(1)), None], 0));
        // Not pasted, neither onto one nor from one.
        let loaded = vec![json!([1, "0x00ff"]), json!([2, null])];
        let mut e = Edit::default();
        assert_eq!(paste_cells(&mut e, &loaded, &types, (0, 0, 1, 1), true, "x"), (0, 0, 1));
        assert_eq!(paste_cells(&mut e, &loaded, &types, (1, 1, 1, 1), true, "0x00ff"), (0, 0, 1));
        assert_eq!(e.count(), 0);
        // Bytes in the key: no row can be found by it.
        let rs = json!({ "columns": [{ "name": "id", "type_name": "BINARY" }, { "name": "n", "type_name": "TEXT" }], "rows": [["0x01ff", "a"]] });
        assert!(bin_pk(&["id".to_string()], &rs));
        assert!(!bin_pk(&["n".to_string()], &rs));
        assert!(!bin_pk(&[], &rs));
    }

    #[test]
    fn one_copied_cell_is_pasted_as_one() {
        let cell = "a\tb\r\nc".to_string();
        // The clipboard gives plain line breaks; the cell keeps its own.
        assert_eq!(same_cell(Some(cell.clone()), "a\tb\nc"), Some(cell));
        assert_eq!(same_cell(Some("a".into()), "b"), None);
        assert_eq!(same_cell(None, "a"), None);
        let rows = vec![json!(["x", "y"])];
        let types = vec!["TEXT".to_string(), "TEXT".to_string()];
        let mut e = Edit::default();
        assert_eq!(paste_rows(&mut e, &rows, &types, (0, 0, 0, 0), true, &[vec!["a\tb\nc".to_string()]]), (1, 0, 0));
        assert_eq!(e.cells, HashMap::from([((0, 0), json!("a\tb\nc"))]));
    }

    #[test]
    fn save_that_missed_rows() {
        assert_eq!(save_short("mysql", Some(1), 3), Some(1));
        assert_eq!(save_short("sqlite", Some(0), 1), Some(0));
        assert_eq!(save_short("sqlite", Some(3), 3), None);
        assert_eq!(save_short("sqlite", None, 3), None);
        // MongoDB leaves out documents that already had the value.
        assert_eq!(save_short("mongodb", Some(0), 1), None);
    }

    #[test]
    fn passwords_are_masked() {
        let m = |q: &str| mask_sql_secrets(q);
        assert_eq!(m("CREATE USER 'a'@'%' IDENTIFIED BY 'p''w'; select 'x'"), "CREATE USER 'a'@'%' IDENTIFIED BY '***hidden***'; select 'x'");
        assert_eq!(m("alter user a identified with caching_sha2_password by 'n' replace 'o'"), "alter user a identified with caching_sha2_password by '***hidden***' replace '***hidden***'");
        assert_eq!(m("ALTER ROLE a WITH ENCRYPTED PASSWORD 'p' VALID UNTIL '2030-01-01'"), "ALTER ROLE a WITH ENCRYPTED PASSWORD '***hidden***' VALID UNTIL '2030-01-01'");
        assert_eq!(m("SET PASSWORD FOR 'u'@'h' = 'p'"), "SET PASSWORD FOR 'u'@'h' = '***hidden***'");
        assert_eq!(m("SET PASSWORD = PASSWORD('p')"), "SET PASSWORD = PASSWORD('***hidden***')");
        assert_eq!(m("CREATE LOGIN a WITH PASSWORD = N'p'"), "CREATE LOGIN a WITH PASSWORD = N'***hidden***'");
        assert_eq!(m("IDENTIFIED BY 'a\\'b' x"), "IDENTIFIED BY '***hidden***' x");
        // A text ending with a backslash (not an escape outside MySQL), and an apostrophe in a MySQL comment.
        assert_eq!(m("select 'C:\\'; alter role a password 'p'; select 'x'"), "select 'C:\\'; alter role a password '***hidden***'; select 'x'");
        assert_eq!(m("# don't\ncreate user a identified by 'p'"), "# don't\ncreate user a identified by '***hidden***'");
        // A statement left in a comment.
        assert_eq!(m("-- alter role a password 'p'\nselect 'it''s' /* passwd='q' */"), "-- alter role a password '***hidden***'\nselect 'it''s' /* passwd='***hidden***' */");
        assert_eq!(m(&format!("{}password 'p'", "--".repeat(50_000))).len(), 100_023);
        // Never closed: masked to the end.
        assert_eq!(m("PASSWORD 'abc"), "PASSWORD '***hidden***");
        // Everything else stays as it is, and masking again changes nothing.
        for q in ["select password, 'x' from t group by 'a'", "/* it's */ select '--' -- don't\n, 'b'", "PASSWORD ''", "select replace(a, 'b', 'c')", "Mật khẩu 'x'", ""] {
            assert_eq!(m(q), q);
        }
        let once = m("PASSWORD 'p'");
        assert_eq!(m(&once), once);
        let mut l = vec![json!({ "sql": "PASSWORD 'p'" }), json!({ "sql": "x".repeat(HISTORY_SQL_MAX + 1) }), json!({ "sql": "select 1" })];
        history_clean(&mut l);
        assert_eq!(l, vec![json!({ "sql": "PASSWORD '***hidden***'" }), json!({ "sql": "select 1" })]);
    }

    #[test]
    fn number_columns_and_split() {
        let is = |ty: &str, v: &[Value]| num_col(ty, v.iter());
        assert!(is("INTEGER", &[json!(1), Value::Null, json!(2.5)]));
        assert!(is("decimal(12,2)", &[json!("12.50"), json!("-3")]));
        // Text that looks like a number (a phone), flags, NULLs only and mixed values stay at the left.
        assert!(!is("VARCHAR(20)", &[json!("0901234567")]));
        assert!(!is("BOOLEAN", &[json!(1), json!(0)]));
        assert!(!is("INTEGER", &[Value::Null]));
        assert!(!is("", &[json!(1), json!("x")]));
        assert_eq!(split_h(1000.0, 0.5), 500.0);
        assert_eq!(split_h(1000.0, 0.95), 850.0);
        assert_eq!(split_h(1000.0, 0.05), 90.0);
        // A very short view: the editor keeps its least height.
        assert_eq!(split_h(100.0, 0.5), 90.0);
    }

    #[test]
    fn page_past_the_end() {
        // 400 rows, 200 a page: page 3 (index 2) came back empty, page 2 is the last.
        assert_eq!(page_back(2, 200, 0, Some(400)), Some(1));
        assert_eq!(page_back(1, 200, 0, Some(400)), None);
        assert_eq!(page_back(2, 200, 5, Some(400)), None);
        // An empty table, or an unknown count: stay.
        assert_eq!(page_back(1, 200, 0, Some(0)), None);
        assert_eq!(page_back(1, 200, 0, None), None);
        let (mut p, mut n) = (4, 500);
        shown_page(Some(&json!({ "_page": [1, 200] })), &mut p, &mut n);
        assert_eq!((p, n), (1, 200));
        shown_page(None, &mut p, &mut n);
        assert_eq!((p, n), (1, 200));
    }

    #[test]
    fn tree_name_room() {
        // No count: the whole row.
        assert_eq!(hl_room(200.0, 500.0, 0.0), (200.0, false));
        // The count fits beside a short name, or leaves at least 60 px to a long one.
        assert_eq!(hl_room(200.0, 50.0, 30.0), (162.0, true));
        assert_eq!(hl_room(200.0, 500.0, 30.0), (162.0, true));
        // Too narrow for both: the name takes the row and the count goes.
        assert_eq!(hl_room(90.0, 500.0, 30.0), (90.0, false));
    }

    #[test]
    fn untouched_cells_stay() {
        let null = Value::Null;
        // Opened and left: nothing changes, NULL is not '' and "12.50" not 12.5.
        assert_eq!(typed_value("", "TEXT", &null, &null), None);
        assert_eq!(typed_value("12.50", "decimal(12,2)", &json!("12.50"), &json!("12.50")), None);
        assert_eq!(typed_value("x", "TEXT", &null, &null), Some(json!("x")));
        assert_eq!(typed_value("", "TEXT", &json!("x"), &json!("x")), Some(json!("")));
        // A number cleared is NULL.
        assert_eq!(typed_value("", "INTEGER", &json!(5), &json!(5)), Some(Value::Null));
        // Ctrl+S while typing keeps the text.
        let rs = json!({ "columns": [{ "name": "id", "type_name": "INTEGER" }, { "name": "n", "type_name": "TEXT" }], "rows": [[1, null]] });
        let mut e = Edit { editing: Some((0, 1, "Huế".into(), true)), ..Default::default() };
        assert!(!commit_typing(&mut e, &rs));
        assert!(e.editing.is_none());
        assert_eq!(e.cells.get(&(0, 1)), Some(&json!("Huế")));
        let mut e = Edit { editing: Some((0, 1, String::new(), true)), ..Default::default() };
        assert!(!commit_typing(&mut e, &rs));
        assert_eq!(e.count(), 0);
    }

    #[test]
    fn pasted_cells() {
        let rows = vec![json!([1, "a"]), json!([2, null])];
        let types = vec!["INTEGER".to_string(), "TEXT".to_string()];
        // Down and right from the first cell; past the last row a new one, past the last column nothing.
        let mut e = Edit::default();
        assert_eq!(paste_cells(&mut e, &rows, &types, (1, 1, 0, 0), true, "2\tx\tzzz\n7\ty\n"), (4, 1, 0));
        assert_eq!(e.cells, HashMap::from([((1, 1), json!("x"))]));
        assert_eq!(e.inserts, vec![vec![Some(json!(7)), Some(json!("y"))]]);
        // One value fills the selection; without a key, loaded rows are left alone.
        let mut e = Edit::default();
        assert_eq!(paste_cells(&mut e, &rows, &types, (0, 1, 1, 1), true, "b"), (2, 0, 0));
        assert_eq!(e.cells.len(), 2);
        let mut e = Edit::default();
        assert_eq!(paste_cells(&mut e, &rows, &types, (0, 1, 1, 1), false, "b"), (0, 0, 2));
        assert_eq!(e.count(), 0);
        assert_eq!(paste_cells(&mut e, &rows, &types, (0, 0, 0, 0), true, ""), (0, 0, 0));
    }

    #[test]
    fn foreign_key_links() {
        let s = json!({ "foreign_keys": [
            { "columns": ["city_id"], "ref_schema": null, "ref_table": "cities", "ref_columns": ["id"] },
            { "columns": ["x"], "ref_table": "implicit", "ref_columns": [""] },
        ] });
        assert_eq!(fk_links(&s), vec![FkLink { cols: vec!["city_id".into()], schema: None, table: "cities".into(), refs: vec!["id".into()] }]);
        assert!(fk_links(&Value::Null).is_empty());
    }

    #[test]
    fn grid_small_helpers() {
        assert_eq!(tab_cell((0, 0), (1, 1), false), Some((0, 1)));
        assert_eq!(tab_cell((0, 1), (1, 1), false), Some((1, 0)));
        assert_eq!(tab_cell((1, 1), (1, 1), false), None);
        assert_eq!(tab_cell((1, 0), (1, 1), true), Some((0, 1)));
        assert_eq!(tab_cell((0, 0), (1, 1), true), None);
        assert_eq!(cell_preview("a\r\nb\tc"), "a ⏎ b c");
        assert_eq!(cell_preview(&"ế".repeat(CELL_SHOWN + 5)).chars().count(), CELL_SHOWN + 1);
        // The structure's columns fill the room, down to where they scroll.
        assert!((structure_widths(506.0).iter().sum::<f32>() - 506.0).abs() < 0.01);
        assert!((structure_widths(100.0).iter().sum::<f32>() - 420.0).abs() < 0.01);
    }

    #[test]
    fn fix_transactions_left_open() {
        let left = |l: &[&str], engine: &str| tx_left(&l.iter().map(|s| s.to_string()).collect::<Vec<_>>(), engine);
        for (l, engine) in [
            (&["BEGIN"][..], "postgres"),
            (&["-- look first\nstart transaction", "delete from t where a"], "mysql"),
            (&["begin", "delete from t", "commit and chain", "delete from u"], "mysql"),
            (&["begin", "rollback work to savepoint a"], "postgres"),
            (&["begin", "commit prepared 'x'"], "postgres"),
            (&["savepoint a", "delete from t"], "sqlite"),
            (&["savepoint a", "savepoint b", "release b"], "sqlite"),
            (&["xa start 'x'", "delete from t"], "mysql"),
            (&["set autocommit = 0", "delete from t"], "mysql"),
        ] {
            assert!(left(l, engine).0, "{l:?}");
        }
        for (l, engine) in [
            (&["begin", "delete from t", "end"][..], "postgres"),
            (&["begin", "commit and no chain"], "mysql"),
            (&["begin", "prepare transaction 'x'"], "postgres"),
            (&["savepoint a", "delete from t", "release savepoint a"], "sqlite"),
            (&["savepoint a", "release a"], "mysql"),
            (&["xa start 'x'", "delete from t", "xa end 'x'", "xa prepare 'x'"], "mysql"),
            (&["begin not atomic delete from t; end"], "mariadb"),
            (&["create procedure p() begin delete from t; end"], "mysql"),
            (&["set names utf8", "delete from t"], "mysql"),
        ] {
            assert_eq!(left(l, engine), (false, false), "{l:?}");
        }
        // As phpMyAdmin exports: it may run, and its connection is closed after it.
        assert_eq!(left(&["SET AUTOCOMMIT = 0", "START TRANSACTION", "insert into t values (1)", "COMMIT"], "mysql"), (false, true));
        assert_eq!(left(&["SET @OLD_AUTOCOMMIT=@@AUTOCOMMIT, AUTOCOMMIT=0", "insert into t values (1)", "SET AUTOCOMMIT=@OLD_AUTOCOMMIT"], "mysql"), (false, false));
        assert_eq!(left(&["set autocommit = off", "select 1"], "mysql"), (false, true));
    }

    #[test]
    fn fix_note_of_a_stopped_script() {
        let note = |l: &[&str], engine: &str| block_note(engine, &l.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert!(note(&["set @d = 1", "insert into t values (1)", "bad"], "mysql").contains("đã chạy và được ghi"));
        assert!(note(&["pragma foreign_keys = off", "bad"], "sqlite").contains("đã chạy và được ghi"));
        assert!(note(&["set x = 1", "insert into t values (1)", "bad"], "postgres").contains("huỷ mọi thay đổi"));
        for engine in ["mysql", "postgres", "sqlite"] {
            assert!(note(&["begin", "bad", "rollback"], engine).contains("giao dịch còn mở đã bị huỷ"));
        }
        assert_eq!(run_result(Ok(json!({ "_err": "bad" }))), (Err("bad".to_string()), true));
        assert_eq!(run_result(Err("no answer".into())), (Err("no answer".to_string()), false));
        assert_eq!(run_result(Ok(json!({ "results": [] }))), (Ok(json!({ "results": [] })), false));
    }

    #[test]
    fn fix_passwords_of_other_engines() {
        let m = |q: &str| mask_sql_secrets(q);
        for (q, want) in [
            ("CONFIG SET requirepass hunter2", "CONFIG SET requirepass #"),
            ("config set maxmemory 1 masterauth \"a b\"", "config set maxmemory 1 masterauth \"#\""),
            ("SELECT 0\nAUTH hunter2\nGET a", "SELECT 0\nAUTH #\nGET a"),
            ("auth bob hunter2", "auth bob #"),
            ("HELLO 3 AUTH bob hunter2 SETNAME x", "HELLO 3 AUTH bob # SETNAME x"),
            ("ACL SETUSER u on >hunter2 ~* +@all", "ACL SETUSER u on ># ~* +@all"),
            ("db.createUser({user: \"a\", pwd: \"s3cret\", roles: [\"x\"]})", "db.createUser({user: \"a\", pwd: \"#\", roles: [\"x\"]})"),
            ("{\"password\": \"x\", \"a\": \"b\"}", "{\"password\": \"#\", \"a\": \"b\"}"),
            ("db.auth(\"u\", \"s3cret\"); db.t.find({a: \"b\"})", "db.auth(\"u\", \"#\"); db.t.find({a: \"b\"})"),
            ("CREATE SUBSCRIPTION s CONNECTION 'host=h password=s3cret dbname=d' PUBLICATION p", "CREATE SUBSCRIPTION s CONNECTION 'host=h password=# dbname=d' PUBLICATION p"),
            ("select * from dblink('é password=''a b'' host=h', 'select 1')", "select * from dblink('é password=''#'' host=h', 'select 1')"),
            ("select dblink_connect('postgres://u:s3cret@h/db')", "select dblink_connect('postgres://u:#@h/db')"),
            ("insert into t values ('{\"password\":\"x\"}')", "insert into t values ('{\"password\":\"#\"}')"),
        ] {
            let want = want.replacen('#', SECRET_MASK, 1);
            assert_eq!(m(q), want);
            assert_eq!(m(&want), want);
        }
        for q in ["create table t (\n  auth varchar(20),\n  pwd text)", "select\n  auth x\nfrom t", "select pwd, 'x' from t", "CONFIG GET requirepass", "GET auth", "select 'see http://a.b/c', 'password: none'", "select \"password\"::text, 'x'"] {
            assert_eq!(m(q), q);
        }
    }

    #[test]
    fn fix_binary_and_filters() {
        // Binary data typed in a cell is dropped, and that is told.
        let rs = json!({ "columns": [{ "name": "b", "type_name": "BLOB" }], "rows": [[null]] });
        let mut e = Edit { editing: Some((0, 0, "0x4142".into(), true)), ..Default::default() };
        assert!(commit_typing(&mut e, &rs));
        assert_eq!(e.count(), 0);
        // A whole row with a binary cell pasted below the last one.
        let types = vec!["INTEGER".to_string(), "BLOB".to_string()];
        let mut e = Edit::default();
        assert_eq!(paste_cells(&mut e, &[], &types, (0, 0, 0, 1), true, "1\t0x4142"), (1, 1, 1));
        // A typed clause is narrowed, not replaced.
        assert_eq!(and_filter(" a = 1 OR b = 2 ", "\"c\" = 3"), "(a = 1 OR b = 2) AND \"c\" = 3");
        assert_eq!(and_filter("a = 1 -- x", "b = 2"), "(a = 1 -- x\n) AND b = 2");
    }

    #[test]
    fn fix_a_tab_that_writes_asks_before_closing() {
        let mut t = query_tab("a", "select 1");
        assert!(!keeps_open(&t));
        for (kind, asks) in [("save", true), ("export", true), ("preview", false)] {
            t.job = Some((kind, backend::spawn(&egui::Context::default(), async { Ok(Value::Null) })));
            assert_eq!(keeps_open(&t), asks, "{kind}");
        }
    }

    #[test]
    fn fix3_edit_kept_after_a_partial_save() {
        let rows = vec![json!(["a"])];
        let mut e = Edit::default();
        put_cell(&mut e, &rows, 0, 0, json!("b"));
        put_cell(&mut e, &rows, 0, 0, json!("a"));
        assert!(e.cells.is_empty());
        // The table may hold "b" by now: going back to "a" has to be written.
        e.partial = true;
        put_cell(&mut e, &rows, 0, 0, json!("a"));
        assert_eq!(e.cells.get(&(0, 0)), Some(&json!("a")));
        e.clear();
        assert!(!e.partial);
    }

    #[test]
    fn fix3_quoted_password_column() {
        let want = format!("UPDATE users SET \"password\" = '{SECRET_MASK}' WHERE id = 1");
        assert_eq!(mask_sql_secrets("UPDATE users SET \"password\" = 'S3cret' WHERE id = 1"), want);
        assert_eq!(mask_sql_secrets(&want), want);
        for q in ["select \"password\", 'x' from t", "select \"password\"::text, 'x'", "select \"city\" = 'x'"] {
            assert_eq!(mask_sql_secrets(q), q);
        }
        // A lone carriage return ends the comment for PostgreSQL.
        assert_eq!(lead_words("-- note\rBEGIN; x", 1), ["begin"]);
    }

    #[test]
    fn fix2_records_read_right_in_english() {
        // The texts of the result count and the cell viewer have entries of their own (`dòng` is
        // also a line of text).
        let src = include_str!("database.rs");
        for text in ["{shown_n} / {total} bản ghi", "bản ghi số {}"] {
            assert!(src.contains(&format!("tf(format!(\"{text}\"")), "{text}");
        }
    }
}
