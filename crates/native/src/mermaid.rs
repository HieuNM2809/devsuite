//! Mermaid, native, with what mermaid.live offers: code editor with highlighting, live preview,
//! a Config tab (JSON: theme, themeVariables, spacing), `%%{init: …}%%` directives, five themes,
//! auto-render on/off, pan & zoom, PNG (1–4×, transparent) / SVG export, copy as image, share
//! links (mermaid.live, mermaid.ink, Markdown), a history of versions, 23 sample diagrams,
//! error line marking (the banner jumps to the line and column) and a full-screen view; find &
//! replace (Ctrl+F / Ctrl+H), recent files, a sample filter and a side-by-side / stacked layout;
//! an Insert menu of line snippets per diagram type, an Outline tab (nodes, participants… with
//! click-to-jump and hover-to-highlight), a minimap while zoomed in, and a shortcuts tooltip.
//!
//! Drawn entirely in Rust: mermaid-rs-renderer turns the text into SVG, resvg turns the SVG into
//! pixels, egui shows them. Rendering runs on a worker thread; the last good diagram stays
//! visible while the text has an error.

use crate::i18n::t;
use crate::kit;
use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Samples: (name, Vietnamese text, English text); the menu shows the one for the UI language.
const TEMPLATES: [(&str, &str, &str); 23] = [
    ("Flowchart", "flowchart LR\n    A[Người dùng] -->|HTTP| B(API Gateway)\n    B --> C{Đã đăng nhập?}\n    C -->|Có| D[Service]\n    C -->|Không| E[Trang login]\n    D --> F[(Database)]\n", "flowchart LR\n    A[User] -->|HTTP| B(API Gateway)\n    B --> C{Signed in?}\n    C -->|Yes| D[Service]\n    C -->|No| E[Login page]\n    D --> F[(Database)]\n"),
    // Sequence messages stay short: the renderer wraps them at about 14 characters.
    ("Sequence", "sequenceDiagram\n    autonumber\n    actor U as Người dùng\n    participant W as Web\n    participant A as API\n    participant D as DB\n    U->>W: Đặt hàng\n    W->>A: POST /orders\n    A->>D: INSERT order\n    D-->>A: id = 42\n    A-->>W: 201 Created\n    W-->>U: Hiện đơn #42\n", "sequenceDiagram\n    autonumber\n    actor U as User\n    participant W as Web\n    participant A as API\n    participant D as DB\n    U->>W: Place order\n    W->>A: POST /orders\n    A->>D: INSERT order\n    D-->>A: id = 42\n    A-->>W: 201 Created\n    W-->>U: Order #42\n"),
    ("Class", "classDiagram\n    class Order {\n      +int id\n      +Date createdAt\n      +total() decimal\n    }\n    class OrderItem {\n      +int qty\n      +decimal price\n    }\n    Order \"1\" *-- \"many\" OrderItem\n    Customer \"1\" --> \"many\" Order\n", "classDiagram\n    class Order {\n      +int id\n      +Date createdAt\n      +total() decimal\n    }\n    class OrderItem {\n      +int qty\n      +decimal price\n    }\n    Order \"1\" *-- \"many\" OrderItem\n    Customer \"1\" --> \"many\" Order\n"),
    ("State", "stateDiagram-v2\n    [*] --> Draft\n    Draft --> Review: submit\n    Review --> Approved: approve\n    Review --> Draft: request changes\n    Approved --> Merged: merge\n    Merged --> [*]\n", "stateDiagram-v2\n    [*] --> Draft\n    Draft --> Review: submit\n    Review --> Approved: approve\n    Review --> Draft: request changes\n    Approved --> Merged: merge\n    Merged --> [*]\n"),
    ("ER", "erDiagram\n    CUSTOMER ||--o{ ORDER : places\n    ORDER ||--|{ ORDER_ITEM : contains\n    PRODUCT ||--o{ ORDER_ITEM : \"ordered in\"\n    CUSTOMER {\n      int id PK\n      string name\n      string email\n    }\n    ORDER {\n      int id PK\n      int customer_id FK\n      date created_at\n    }\n", "erDiagram\n    CUSTOMER ||--o{ ORDER : places\n    ORDER ||--|{ ORDER_ITEM : contains\n    PRODUCT ||--o{ ORDER_ITEM : \"ordered in\"\n    CUSTOMER {\n      int id PK\n      string name\n      string email\n    }\n    ORDER {\n      int id PK\n      int customer_id FK\n      date created_at\n    }\n"),
    ("Gantt", "gantt\n    title Kế hoạch phát hành\n    dateFormat YYYY-MM-DD\n    section Phát triển\n    Thiết kế        :a1, 2026-01-05, 7d\n    Code            :a2, after a1, 14d\n    section Kiểm thử\n    Review code     :b1, after a2, 3d\n    QA              :b2, after b1, 5d\n    section Phát hành\n    Deploy          :milestone, after b2, 0d\n", "gantt\n    title Release plan\n    dateFormat YYYY-MM-DD\n    section Development\n    Design          :a1, 2026-01-05, 7d\n    Code            :a2, after a1, 14d\n    section Testing\n    Code review     :b1, after a2, 3d\n    QA              :b2, after b1, 5d\n    section Release\n    Deploy          :milestone, after b2, 0d\n"),
    ("Pie", "pie title Thời gian trong tuần\n    \"Code\" : 45\n    \"Review\" : 20\n    \"Họp\" : 15\n    \"Debug\" : 20\n", "pie title Time in a week\n    \"Code\" : 45\n    \"Review\" : 20\n    \"Meetings\" : 15\n    \"Debug\" : 20\n"),
    ("Mindmap", "mindmap\n  root((DevSuite))\n    Database\n      MySQL\n      PostgreSQL\n      Elasticsearch\n    API\n    Code\n    Git\n      Review\n      Blame\n    Linux Admin\n", "mindmap\n  root((DevSuite))\n    Database\n      MySQL\n      PostgreSQL\n      Elasticsearch\n    API\n    Code\n    Git\n      Review\n      Blame\n    Linux Admin\n"),
    ("Git graph", "gitGraph\n    commit\n    branch feature\n    checkout feature\n    commit\n    commit\n    checkout main\n    merge feature\n    commit\n", "gitGraph\n    commit\n    branch feature\n    checkout feature\n    commit\n    commit\n    checkout main\n    merge feature\n    commit\n"),
    ("Timeline", "timeline\n    title Lịch sử dự án\n    2024 : Ý tưởng\n    2025 : Bản beta : Người dùng đầu tiên\n    2026 : Phát hành 1.0\n", "timeline\n    title Project history\n    2024 : Idea\n    2025 : Beta : First users\n    2026 : Release 1.0\n"),
    ("User journey", "journey\n    title Mua hàng online\n    section Tìm\n      Tìm sản phẩm: 4: Khách\n      Xem đánh giá: 3: Khách\n    section Mua\n      Thanh toán: 2: Khách, Hệ thống\n      Nhận hàng: 5: Khách\n", "journey\n    title Shopping online\n    section Find\n      Search products: 4: Customer\n      Read reviews: 3: Customer\n    section Buy\n      Pay: 2: Customer, System\n      Delivery: 5: Customer\n"),
    ("Subgraphs", "flowchart TB\n    subgraph Client\n      UI[Web UI]\n    end\n    subgraph Server\n      API[Axum API] --> GIT[git engine]\n      API --> DB[(SQLite)]\n    end\n    UI -- WebSocket --> API\n", "flowchart TB\n    subgraph Client\n      UI[Web UI]\n    end\n    subgraph Server\n      API[Axum API] --> GIT[git engine]\n      API --> DB[(SQLite)]\n    end\n    UI -- WebSocket --> API\n"),
    ("Requirement", "requirementDiagram\n    requirement login_req {\n      id: 1\n      text: Người dùng phải đăng nhập\n      risk: high\n      verifymethod: test\n    }\n    element login_page {\n      type: page\n    }\n    login_page - satisfies -> login_req\n", "requirementDiagram\n    requirement login_req {\n      id: 1\n      text: Users must sign in\n      risk: high\n      verifymethod: test\n    }\n    element login_page {\n      type: page\n    }\n    login_page - satisfies -> login_req\n"),
    ("C4 context", "C4Context\n    title Hệ thống đặt hàng\n    Person(customer, \"Khách hàng\", \"Mua sắm online\")\n    System(shop, \"Website bán hàng\", \"Cho phép đặt hàng\")\n    System_Ext(pay, \"Cổng thanh toán\")\n    Rel(customer, shop, \"Dùng\")\n    Rel(shop, pay, \"Thanh toán qua\", \"HTTPS\")\n", "C4Context\n    title Ordering system\n    Person(customer, \"Customer\", \"Shops online\")\n    System(shop, \"Web shop\", \"Takes orders\")\n    System_Ext(pay, \"Payment gateway\")\n    Rel(customer, shop, \"Uses\")\n    Rel(shop, pay, \"Pays through\", \"HTTPS\")\n"),
    ("Sankey", "sankey-beta\nTruy cập,Xem sản phẩm,1000\nXem sản phẩm,Thêm giỏ hàng,400\nXem sản phẩm,Thoát,600\nThêm giỏ hàng,Thanh toán,250\nThêm giỏ hàng,Bỏ giỏ,150\n", "sankey-beta\nVisits,Product views,1000\nProduct views,Add to cart,400\nProduct views,Leave,600\nAdd to cart,Checkout,250\nAdd to cart,Abandon,150\n"),
    ("Quadrant", "quadrantChart\n    title Ưu tiên tính năng\n    x-axis Công sức thấp --> Công sức cao\n    y-axis Giá trị thấp --> Giá trị cao\n    quadrant-1 Làm ngay\n    quadrant-2 Lên kế hoạch\n    quadrant-3 Bỏ qua\n    quadrant-4 Cân nhắc\n    Tìm kiếm: [0.3, 0.8]\n    Dark mode: [0.2, 0.4]\n    Báo cáo: [0.7, 0.75]\n    Đa ngôn ngữ: [0.8, 0.3]\n", "quadrantChart\n    title Feature priority\n    x-axis Low effort --> High effort\n    y-axis Low value --> High value\n    quadrant-1 Do now\n    quadrant-2 Plan\n    quadrant-3 Skip\n    quadrant-4 Consider\n    Search: [0.3, 0.8]\n    Dark mode: [0.2, 0.4]\n    Reports: [0.7, 0.75]\n    Translations: [0.8, 0.3]\n"),
    ("XY chart", "xychart-beta\n    title \"Doanh thu theo tháng\"\n    x-axis [T1, T2, T3, T4, T5, T6]\n    y-axis \"Triệu đồng\" 0 --> 120\n    bar [52, 60, 75, 82, 95, 110]\n    line [52, 60, 75, 82, 95, 110]\n", "xychart-beta\n    title \"Monthly revenue\"\n    x-axis [Jan, Feb, Mar, Apr, May, Jun]\n    y-axis \"Revenue (k$)\" 0 --> 120\n    bar [52, 60, 75, 82, 95, 110]\n    line [52, 60, 75, 82, 95, 110]\n"),
    ("Block", "block-beta\n    columns 3\n    a[\"Ứng dụng web\"] b[\"API\"] c[\"Worker\"]\n    d[\"Bộ đệm Redis\"]:2 e[(\"Cơ sở dữ liệu\")]\n", "block-beta\n    columns 3\n    a[\"Web app\"] b[\"API\"] c[\"Worker\"]\n    d[\"Redis cache\"]:2 e[(\"Database\")]\n"),
    ("Packet", "packet-beta\n    title Gói TCP\n    0-15: \"Source Port\"\n    16-31: \"Destination Port\"\n    32-63: \"Sequence Number\"\n    64-95: \"Acknowledgment Number\"\n    96-99: \"Data Offset\"\n    100-105: \"Reserved\"\n    106-111: \"Flags\"\n    112-127: \"Window\"\n", "packet-beta\n    title TCP packet\n    0-15: \"Source Port\"\n    16-31: \"Destination Port\"\n    32-63: \"Sequence Number\"\n    64-95: \"Acknowledgment Number\"\n    96-99: \"Data Offset\"\n    100-105: \"Reserved\"\n    106-111: \"Flags\"\n    112-127: \"Window\"\n"),
    ("Kanban", "kanban\n  Todo\n    t1[Thiết kế màn hình]@{ ticket: DS-12, assigned: 'An', priority: 'High' }\n    t2[Viết API]\n  Doing\n    t3[Review code]\n  Done\n    t4[Deploy staging]\n", "kanban\n  Todo\n    t1[Design screens]@{ ticket: DS-12, assigned: 'An', priority: 'High' }\n    t2[Write the API]\n  Doing\n    t3[Code review]\n  Done\n    t4[Deploy staging]\n"),
    ("Architecture", "architecture-beta\n    group api(cloud)[API]\n    service db(database)[Database] in api\n    service server(server)[Server] in api\n    service disk(disk)[Storage] in api\n    db:L -- R:server\n    disk:T -- B:server\n", "architecture-beta\n    group api(cloud)[API]\n    service db(database)[Database] in api\n    service server(server)[Server] in api\n    service disk(disk)[Storage] in api\n    db:L -- R:server\n    disk:T -- B:server\n"),
    ("Radar", "radar-beta\n    title Kỹ năng\n    axis a[\"Rust\"], b[\"SQL\"], c[\"DevOps\"], d[\"UI\"], e[\"Test\"]\n    curve x[\"Bạn\"]{4, 3, 5, 2, 4}\n    curve y[\"Team\"]{3, 4, 3, 4, 3}\n    max 5\n", "radar-beta\n    title Skills\n    axis a[\"Rust\"], b[\"SQL\"], c[\"DevOps\"], d[\"UI\"], e[\"Testing\"]\n    curve x[\"You\"]{4, 3, 5, 2, 4}\n    curve y[\"Team\"]{3, 4, 3, 4, 3}\n    max 5\n"),
    ("Treemap", "treemap-beta\n\"Dịch vụ\"\n    \"API\": 40\n    \"Web\": 30\n\"Hạ tầng\"\n    \"DB\": 20\n    \"Cache\": 10\n", "treemap-beta\n\"Services\"\n    \"API\": 40\n    \"Web\": 30\n\"Infrastructure\"\n    \"Database\": 20\n    \"Cache\": 10\n"),
];

/// Diagram keyword → (name, docs page). Every type here renders (see the tests); ZenUML only
/// roughly, so it has no sample.
const KINDS: [(&str, &str, &str); 24] = [
    ("flowchart", "Flowchart", "flowchart"),
    ("graph", "Flowchart", "flowchart"),
    ("sequencediagram", "Sequence", "sequenceDiagram"),
    ("classdiagram", "Class", "classDiagram"),
    ("statediagram", "State", "stateDiagram"),
    ("erdiagram", "ER", "entityRelationshipDiagram"),
    ("gantt", "Gantt", "gantt"),
    ("pie", "Pie", "pie"),
    ("mindmap", "Mindmap", "mindmap"),
    ("gitgraph", "Git graph", "gitgraph"),
    ("timeline", "Timeline", "timeline"),
    ("journey", "User journey", "userJourney"),
    ("requirementdiagram", "Requirement", "requirementDiagram"),
    ("c4", "C4", "c4"),
    ("sankey", "Sankey", "sankey"),
    ("quadrantchart", "Quadrant", "quadrantChart"),
    ("xychart", "XY chart", "xyChart"),
    ("block", "Block", "block"),
    ("packet", "Packet", "packet"),
    ("kanban", "Kanban", "kanban"),
    ("architecture", "Architecture", "architecture"),
    ("radar", "Radar", "radar"),
    ("treemap", "Treemap", "treemap"),
    ("zenuml", "ZenUML", "zenuml"),
];

/// A sample's text in the UI language.
fn tpl_text(tpl: &(&'static str, &'static str, &'static str)) -> &'static str {
    if crate::i18n::english() { tpl.2 } else { tpl.1 }
}

/// Soft, distinct pie slices for the app look (the modern theme's are near white).
const PIE_LIGHT: [&str; 12] = ["#a3c4f3", "#ffcf9e", "#f4a6a6", "#a8dadc", "#b5e0a8", "#f6e3a1", "#cdb4db", "#ffc8dd", "#d4c4b0", "#c9d1d9", "#9ad0ec", "#e2b6cf"];
/// Muted slices for a dark page (the dark theme's first one is near black).
const PIE_DARK: [&str; 12] = ["#3e6a9e", "#a86a32", "#a34d4f", "#3f8682", "#4e7f45", "#9a8a3c", "#7a5a8c", "#a35a76", "#6e5a48", "#5c6670", "#2f7fa3", "#8a4f6e"];

/// Branches, people and curves of the app look, dark enough for white words: the renderer's own are
/// pure blue, yellow and lime.
const GIT_LIGHT: [&str; 8] = ["#3f6fb5", "#23806f", "#b0601a", "#7a4fa3", "#b03a60", "#4c7a2e", "#7d6a1b", "#2f7796"];
const GIT_DARK: [&str; 8] = ["#4f7fc4", "#2f8f7f", "#b8692a", "#8d63b8", "#b84a70", "#5c8f3a", "#8f7c2a", "#3d88ab"];

const THEMES: [(&str, &str); 6] = [("auto", "Theo app"), ("default", "Default"), ("dark", "Dark"), ("forest", "Forest"), ("neutral", "Neutral"), ("modern", "Modern")];

const DEFAULT_CONFIG: &str = "{\n  \"themeVariables\": {}\n}\n";

#[derive(serde::Serialize, serde::Deserialize, Default)]
struct Saved {
    code: String,
    path: Option<PathBuf>,
    #[serde(default)]
    split: Option<f32>,
    #[serde(default)]
    theme: Option<String>,
    #[serde(default)]
    config: Option<String>,
    #[serde(default)]
    manual: bool,
    #[serde(default)]
    png_scale: Option<f32>,
    #[serde(default)]
    transparent: bool,
    /// Editor above the diagram instead of beside it.
    #[serde(default)]
    stacked: bool,
    #[serde(default)]
    split_v: Option<f32>,
    /// Files opened or saved, newest first.
    #[serde(default)]
    recent: Vec<PathBuf>,
}

/// One saved version of the text.
#[derive(serde::Serialize, serde::Deserialize, Clone)]
struct Snap {
    at: i64,
    code: String,
    #[serde(default)]
    pinned: bool,
}

/// Screenshot runs (test switches) leave the saved state alone.
fn shot_mode() -> bool {
    std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some()
}

fn saved_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-mermaid.json")
}

/// A delayed, newest-wins writer: many `put`s within the delay become one write of the latest
/// text, done off the UI thread; `now` writes at once (on exit) and drops what was pending.
struct LazyWrite {
    pending: Mutex<Option<String>>,
    /// Held while taking and writing, so writes land in the order their texts were taken.
    order: Mutex<()>,
}

impl LazyWrite {
    const fn new() -> Self {
        Self { pending: Mutex::new(None), order: Mutex::new(()) }
    }

    /// Stores the newest text. True when nothing was pending: the caller starts a flush.
    fn put(&self, text: String) -> bool {
        let mut g = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let start = g.is_none();
        *g = Some(text);
        start
    }

    /// Writes the pending text, if any.
    fn flush(&self, write: impl FnOnce(&str)) -> bool {
        let _o = self.order.lock().unwrap_or_else(|e| e.into_inner());
        let t = self.pending.lock().unwrap_or_else(|e| e.into_inner()).take();
        t.map(|t| write(&t)).is_some()
    }

    /// Writes `text` now; whatever was pending is older and is dropped.
    fn now(&self, text: &str, write: impl FnOnce(&str)) {
        let _o = self.order.lock().unwrap_or_else(|e| e.into_inner());
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).take();
        write(text);
    }
}

/// native-mermaid.json, written at most about once a second while typing.
static SAVED_WRITE: LazyWrite = LazyWrite::new();
const SAVE_DELAY: Duration = Duration::from_secs(1);

fn history_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-mermaid-history.json")
}

/// System fonts, loaded once (the first load takes ~100 ms).
fn fontdb() -> Arc<usvg::fontdb::Database> {
    static DB: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    DB.get_or_init(|| {
        let mut db = usvg::fontdb::Database::new();
        db.load_system_fonts();
        db.set_sans_serif_family("Segoe UI");
        Arc::new(db)
    })
    .clone()
}

struct Job {
    seq: u64,
    /// Ok((svg, image, natural size, background)) or the error text.
    result: Result<(String, egui::ColorImage, egui::Vec2, [u8; 4]), String>,
    ms: u128,
    /// Shapes that point back at a line; None when only the zoom changed.
    hits: Option<Vec<(egui::Rect, usize)>>,
}

/// What a render depends on besides the text.
#[derive(Clone, PartialEq)]
struct Look {
    dark: bool,
    bg: [u8; 3],
    /// "auto" follows the app; otherwise a Mermaid theme name.
    theme: String,
    config: String,
    transparent: bool,
}

fn hex(c: &str) -> Option<[u8; 4]> {
    let c = c.trim().trim_start_matches('#');
    let v = |i: usize| u8::from_str_radix(c.get(i..i + 2)?, 16).ok();
    match c.len() {
        6 | 8 => Some([v(0)?, v(2)?, v(4)?, 255]),
        3 => {
            // `get`, not `[i..i + 1]`: three bytes may be one multi-byte char plus one ("é1").
            let d = |i: usize| u8::from_str_radix(&c.get(i..i + 1)?.repeat(2), 16).ok();
            Some([d(0)?, d(1)?, d(2)?, 255])
        }
        _ => None,
    }
}

/// JSON or the JSON5-ish text Mermaid accepts in directives (single quotes, bare keys).
fn loose_json(s: &str) -> Option<Value> {
    if let Ok(v) = serde_json::from_str::<Value>(s) {
        return Some(v);
    }
    let fixed = s.replace('\'', "\"");
    // Compiled once: the Config tab checks its text on every frame.
    static BARE_KEY: OnceLock<regex::Regex> = OnceLock::new();
    let re = BARE_KEY.get_or_init(|| regex::Regex::new(r#"([{,]\s*)([A-Za-z_][A-Za-z0-9_]*)\s*:"#).unwrap());
    serde_json::from_str(&re.replace_all(&fixed, "$1\"$2\":")).ok()
}

/// The Config tab's text as an object; any other JSON value is no configuration.
fn config_object(s: &str) -> Option<Value> {
    loose_json(s).filter(Value::is_object)
}

/// The configuration a mermaid.live link carries: the Config tab's, with a theme.
fn live_config(config: &str, theme: &str) -> Value {
    let mut cfg = config_object(config).unwrap_or_else(|| serde_json::json!({}));
    if cfg.get("theme").is_none() {
        cfg["theme"] = Value::from(if theme == "auto" { "default" } else { theme });
    }
    cfg
}

/// The `%%{init: {...}}%%` object in the text, if any.
fn init_directive(code: &str) -> Option<Value> {
    for line in code.lines().take(20) {
        let l = line.trim();
        if let Some(rest) = l.strip_prefix("%%{") {
            let body = rest.trim_end_matches("}%%").trim();
            // "initialize" first: "init" is its prefix.
            let body = body.strip_prefix("initialize").or_else(|| body.strip_prefix("init"))?.trim_start().strip_prefix(':')?.trim();
            return loose_json(body);
        }
    }
    None
}

fn apply_vars(t: &mut mermaid_rs_renderer::Theme, vars: &Value) {
    let s = |k: &str| vars.get(k).and_then(Value::as_str).map(str::to_string);
    let pairs: [(&str, &mut String); 16] = [
        ("primaryColor", &mut t.primary_color),
        ("primaryTextColor", &mut t.primary_text_color),
        ("primaryBorderColor", &mut t.primary_border_color),
        ("lineColor", &mut t.line_color),
        ("secondaryColor", &mut t.secondary_color),
        ("tertiaryColor", &mut t.tertiary_color),
        ("textColor", &mut t.text_color),
        ("edgeLabelBackground", &mut t.edge_label_background),
        ("clusterBkg", &mut t.cluster_background),
        ("clusterBorder", &mut t.cluster_border),
        ("background", &mut t.background),
        ("actorBkg", &mut t.sequence_actor_fill),
        ("actorBorder", &mut t.sequence_actor_border),
        ("actorLineColor", &mut t.sequence_actor_line),
        ("noteBkgColor", &mut t.sequence_note_fill),
        ("noteBorderColor", &mut t.sequence_note_border),
    ];
    for (k, slot) in pairs {
        if let Some(v) = s(k) {
            *slot = v;
        }
    }
    for (i, slot) in t.pie_colors.iter_mut().enumerate() {
        if let Some(v) = s(&format!("pie{}", i + 1)) {
            *slot = v;
        }
    }
    if let Some(f) = s("fontFamily") {
        t.font_family = f;
    }
    if let Some(n) = vars.get("fontSize").and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim_end_matches("px").parse().ok()))) {
        t.font_size = n as f32;
    }
}

/// Theme and layout from (lowest first) the app look, the Config tab, the front matter's
/// `config:` and the text's init directive.
fn options(code: &str, look: &Look) -> mermaid_rs_renderer::RenderOptions {
    let config = loose_json(&look.config).unwrap_or(Value::Null);
    let front = front_matter(code).map_or(Value::Null, |f| f["config"].clone());
    let init = init_directive(&prepare(code)).unwrap_or(Value::Null);
    // %%{init}%% wins, then the front matter, then the toolbar theme, then the Config tab; "auto" follows the app.
    let name = init["theme"].as_str().or(front["theme"].as_str()).map(str::to_string).or_else(|| (look.theme != "auto").then(|| look.theme.clone())).or_else(|| config["theme"].as_str().map(str::to_string)).unwrap_or_else(|| "auto".into());
    let (mut theme, own_bg) = match mermaid_rs_renderer::Theme::from_name(&name) {
        Some(t) if name != "auto" => (t, true),
        _ => (if look.dark { mermaid_rs_renderer::Theme::dark() } else { mermaid_rs_renderer::Theme::modern() }, false),
    };
    theme.font_family = "Segoe UI, sans-serif".into();
    if !own_bg {
        theme.background = format!("#{:02x}{:02x}{:02x}", look.bg[0], look.bg[1], look.bg[2]);
        theme.pie_colors = (if look.dark { PIE_DARK } else { PIE_LIGHT }).map(str::to_string);
        // Labels sit on their lines: a plate in the page's color reads as a gap in the line.
        theme.edge_label_background = theme.background.clone();
        theme.git_colors = (if look.dark { GIT_DARK } else { GIT_LIGHT }).map(str::to_string);
        theme.git_branch_label_colors.fill("#ffffff".into());
        // The box of a HIGHLIGHT commit, and commit names on the page instead of a yellow strip.
        theme.git_inv_colors.fill(theme.primary_text_color.clone());
        theme.git_commit_label_color = theme.primary_text_color.clone();
        theme.git_commit_label_background = theme.background.clone();
    }
    for src in [&config, &front, &init] {
        if let Some(v) = src.get("themeVariables") {
            apply_vars(&mut theme, v);
        }
    }
    let mut layout = mermaid_rs_renderer::LayoutConfig::default();
    let kind = kind_of(&prepare(code)).map(|k| k.0);
    if kind == Some("ER") {
        // One row for each column of a table: the type of a long one stood alone, like a column.
        layout.max_label_width_chars = 200;
    }
    if kind == Some("Gantt") {
        // Task names stay on their row: a second line ran into the rows around it.
        layout.max_label_width_chars = 60;
    }
    if hex(&theme.background).is_some_and(|[r, g, b, _]| (r as u32 + g as u32 + b as u32) < 384) {
        // These two types have fixed light colors of their own.
        let r = &mut layout.requirement;
        (r.fill, r.label_color) = (theme.primary_color.clone(), theme.primary_text_color.clone());
        (r.edge_stroke, r.edge_label_color, r.edge_label_background) = (theme.line_color.clone(), theme.primary_text_color.clone(), theme.background.clone());
        layout.mindmap.root_fill = Some("#4f7fc4".into());
        layout.mindmap.root_text = Some("#ffffff".into());
        // Its neon branches had white words on some; muted ones read and suit the page.
        layout.mindmap.section_colors = PIE_DARK.map(str::to_string).to_vec();
        layout.mindmap.section_line_colors = layout.mindmap.section_colors.clone();
        layout.mindmap.section_label_colors = vec!["#ffffff".into(); PIE_DARK.len()];
    } else if !own_bg {
        layout.mindmap.root_fill = Some(GIT_LIGHT[0].into());
        layout.mindmap.root_text = Some("#ffffff".into());
        layout.mindmap.section_colors = PIE_LIGHT.map(str::to_string).to_vec();
        layout.mindmap.section_line_colors = layout.mindmap.section_colors.clone();
        layout.mindmap.section_label_colors = vec![theme.primary_text_color.clone(); PIE_LIGHT.len()];
    }
    for src in [&config, &front, &init] {
        for scope in [src, &src["flowchart"]] {
            if let Some(n) = scope["nodeSpacing"].as_f64() {
                layout.node_spacing = n as f32;
            }
            if let Some(n) = scope["rankSpacing"].as_f64() {
                layout.rank_spacing = n as f32;
            }
        }
    }
    mermaid_rs_renderer::RenderOptions { theme, layout }
}

/// SVG plus the background it should sit on.
fn to_svg(code: &str, look: &Look) -> Result<(String, [u8; 4]), String> {
    let opts = options(code, look);
    let bg = if look.transparent { [0, 0, 0, 0] } else { hex(&opts.theme.background).unwrap_or([look.bg[0], look.bg[1], look.bg[2], 255]) };
    let dark_page = hex(&opts.theme.background).map_or(look.dark, |[r, g, b, _]| 0.299 * r as f32 + 0.587 * g as f32 + (0.114 * b as f32) < 128.0);
    let src = prepare(code);
    let kind = kind_of(&src).map(|k| k.0);
    let ink = opts.theme.primary_text_color.clone();
    let page = opts.theme.background.clone();
    let head = diagram_title(code, kind).or_else(|| (kind == Some("Pie")).then(|| pie_title(code))?).map(|s| (s, opts.theme.text_color.clone(), opts.theme.background.clone()));
    // The parser can panic on odd input; keep that inside this job.
    let svg = std::panic::catch_unwind(move || render_src(&src, kind, opts)).map_err(|_| t("Không vẽ được sơ đồ (lỗi trình vẽ)").to_string())??;
    let svg = if svg.contains(BLOCK_SPACE) { svg.replace(BLOCK_SPACE, " ") } else { svg };
    let svg = match kind {
        Some(k) if dark_page => dark_fix(k, svg, &ink),
        _ => svg,
    };
    let svg = match head {
        Some((s, ink, bg)) => add_title(&svg, &s, &ink, &bg).unwrap_or(svg),
        None => svg,
    };
    let svg = mark_bg(&svg, &page);
    Ok((if look.transparent { transparent_svg(&svg) } else { svg }, bg))
}

/// render_with_options, minus the checks that turn down valid Mermaid: a class `<<interface>>`
/// line read as an arrow, and sequence participants that are used before (or without) being
/// declared, or with `+`/`-` activation marks. Parser errors get a line number or a plain word.
fn render_src(src: &str, kind: Option<&str>, opts: mermaid_rs_renderer::RenderOptions) -> Result<String, String> {
    use mermaid_rs_renderer as mr;
    static STEREO: OnceLock<regex::Regex> = OnceLock::new();
    let stereo = STEREO.get_or_init(|| regex::Regex::new(r"^\s*<<\s*[\w ]+\s*>>").unwrap());
    let check = if kind == Some("Class") { src.split('\n').map(|l| if stereo.is_match(l) { "" } else { l }).collect::<Vec<_>>().join("\n") } else { src.to_string() };
    match mr::validator::validate(&check) {
        Ok(()) | Err(mr::ParseError::UnknownParticipant { .. }) => {}
        Err(e) => return Err(check_error(src, &e)),
    }
    if let Some(u) = unclosed(src) {
        let (l, c, open, close) = (u.line + 1, u.col + 1, u.open, u.close);
        return Err(crate::i18n::tf(format!("Dòng {l}, cột {c}: {open} mở ở đây chưa có {close} đóng lại")));
    }
    let seq = (kind == Some("Sequence")).then(|| read_sequence(src));
    if let Some(n) = seq.as_ref().and_then(|s| s.bad) {
        let line: String = src.split('\n').nth(n).unwrap_or("").trim().chars().take(60).collect();
        return Err(crate::i18n::tf(format!("Dòng {}: không đọc được \"{line}\", cần dạng A->>B: nội dung", n + 1)));
    }
    let src = seq.as_ref().map_or(src, |s| &s.src);
    // The renderer draws a packet as a chain of boxes, whatever their bits.
    if let Some(svg) = (kind == Some("Packet")).then(|| packet_svg(src, &opts.theme)).flatten() {
        return Ok(svg);
    }
    let mut graph = mr::parse_mermaid(src).map_err(|e| parse_error(src, &e.to_string()))?.graph;
    // Drawn in one style, in a band of their own, by `add_title` (the pie's ran into the circle).
    graph.pie_title = None;
    graph.journey_title = None;
    graph.quadrant.title = None;
    graph.xychart.title = None;
    graph.timeline.title = None;
    if graph.kind == mr::ir::DiagramKind::Er {
        // `: "ordered in"` is the label ordered in.
        for l in graph.edges.iter_mut().filter_map(|e| e.label.as_mut()) {
            *l = wrap_words(l.trim().trim_matches('"'), 22);
        }
    }
    match graph.kind {
        mr::ir::DiagramKind::GitGraph => git_links(&mut graph, src),
        mr::ir::DiagramKind::Class => class_extras(&mut graph, src, &opts.theme),
        mr::ir::DiagramKind::Gantt => {
            // Its title gets the same band as the others: it wrapped into the first row.
            graph.gantt_title = None;
            gantt_dates(&mut graph, src);
        }
        // `<<choice>>` is a bare diamond, without its id.
        mr::ir::DiagramKind::State => graph.nodes.values_mut().filter(|n| n.shape == mr::ir::NodeShape::Diamond).for_each(|n| n.label = " ".into()),
        _ => {}
    }
    if let Some(s) = &seq {
        sequence_marks(&mut graph, s);
    }
    let held = hold_sources(&mut graph);
    let mut layout = mr::compute_layout(&graph, &opts.theme, &opts.layout);
    if held > 0 && layout.edges.len() == graph.edges.len() {
        layout.edges.truncate(graph.edges.len() - held);
        graph.edges.truncate(graph.edges.len() - held);
    }
    tidy(&mut layout, &graph, &opts, src.contains("UpdateRelStyle"));
    part_labels(&mut layout);
    let fills = seq.as_ref().map(|s| sequence_frames(&mut layout, &graph, s, &opts.theme)).unwrap_or_default();
    gantt_axis(&mut layout, src);
    let ends = er_ends(&mut layout, &opts.theme) + &timeline_sections(&mut layout, &graph, &opts.theme);
    let mut svg = mr::render_svg(&layout, &opts.theme, &opts.layout);
    // Right after the page's own ground, under everything else.
    if let Some(i) = svg.find("<rect").and_then(|i| svg[i..].find("/>").map(|j| i + j + 2)).filter(|_| !fills.is_empty()) {
        svg.insert_str(i, &fills);
    }
    if layout.kind == mr::ir::DiagramKind::Radar {
        svg = radar_scale(&svg, &layout, src, &opts.theme);
    }
    Ok(mend_svg(layout.kind, svg, &layout, &opts.theme, &ends))
}

/// Text put into an SVG written here.
fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The fields of a packet: (first bit, last bit, name). `0-15: "x"`, `106: "x"` or `+16: "x"` (the
/// next 16 bits). None when a line cannot be read or the packet is absurdly long.
fn packet_fields(src: &str) -> Option<Vec<(usize, usize, String)>> {
    const MAX_BITS: usize = 32 * 256;
    let mut out: Vec<(usize, usize, String)> = vec![];
    for line in src.lines().map(str::trim) {
        if line.is_empty() || line.starts_with("%%") || !line.starts_with(|c: char| c == '+' || c.is_ascii_digit()) {
            continue;
        }
        let (range, name) = line.split_once(':')?;
        let range = range.trim();
        let next = out.last().map_or(0, |f| f.1 + 1);
        let (a, b) = if let Some(n) = range.strip_prefix('+') {
            (next, (next + n.trim().parse::<usize>().ok()?.min(MAX_BITS)).checked_sub(1)?)
        } else if let Some((a, b)) = range.split_once('-') {
            (a.trim().parse().ok()?, b.trim().parse().ok()?)
        } else {
            let a = range.parse().ok()?;
            (a, a)
        };
        if b < a || a < next || b >= MAX_BITS {
            return None;
        }
        out.push((a, b, name.trim().trim_matches('"').to_string()));
    }
    Some(out).filter(|f| !f.is_empty())
}

/// A packet as Mermaid draws it: rows of 32 bits, each field as wide as its bits, their numbers above.
fn packet_svg(src: &str, theme: &mermaid_rs_renderer::Theme) -> Option<String> {
    const ROW: usize = 32;
    const BIT: f32 = 28.0;
    const H: f32 = 36.0;
    const STEP: f32 = 58.0;
    let fields = packet_fields(src)?;
    let rows = fields.last()?.1 / ROW + 1;
    let (w, h) = (ROW as f32 * BIT + 16.0, rows as f32 * STEP + 10.0);
    let mut out = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\"><rect x=\"0\" y=\"0\" width=\"{w}\" height=\"{h}\" fill=\"{}\"/>", theme.background);
    let text = |x: f32, y: f32, size: f32, anchor: &str, s: &str| format!("<text x=\"{x:.2}\" y=\"{y:.2}\" text-anchor=\"{anchor}\" font-family=\"Segoe UI, sans-serif\" font-size=\"{size:.1}\" fill=\"{}\">{}</text>", theme.primary_text_color, esc(s));
    for (a, b, name) in &fields {
        // A field that goes on into the next rows is drawn as one box in each.
        for row in a / ROW..=b / ROW {
            let (from, to) = ((*a).max(row * ROW), (*b).min(row * ROW + ROW - 1));
            let (x, y) = (8.0 + (from % ROW) as f32 * BIT, 20.0 + row as f32 * STEP);
            let bw = (to - from + 1) as f32 * BIT;
            let size = 14.0f32.min((bw - 6.0) / (name.chars().count().max(1) as f32 * 0.56)).max(6.0);
            out += &format!("<rect x=\"{:.2}\" y=\"{y:.2}\" width=\"{:.2}\" height=\"{H}\" rx=\"3\" fill=\"{}\" stroke=\"{}\"/>", x + 1.0, bw - 2.0, theme.primary_color, theme.primary_border_color);
            out += &text(x + bw / 2.0, y + H / 2.0 + size * 0.35, size, "middle", name);
            if from == to {
                out += &text(x + bw / 2.0, y - 4.0, 10.0, "middle", &from.to_string());
            } else {
                out += &text(x + 2.0, y - 4.0, 10.0, "start", &from.to_string());
                out += &text(x + bw - 2.0, y - 4.0, 10.0, "end", &to.to_string());
            }
        }
    }
    Some(out + "</svg>")
}

/// A radar drawn to its own `max` and `min` (the renderer always put the highest value on the outer
/// ring), and in the app look's colours.
fn radar_scale(svg: &str, l: &mermaid_rs_renderer::Layout, src: &str, theme: &mermaid_rs_renderer::Theme) -> String {
    const RING: f32 = 300.0;
    const HUES: [&str; 8] = ["240", "60", "80", "270", "300", "330", "0", "30"];
    static SHAPE: OnceLock<regex::Regex> = OnceLock::new();
    let limit = |k: &str| src.lines().find_map(|l| l.trim().strip_prefix(k).filter(|r| r.starts_with([' ', '\t'])).and_then(|r| r.trim().parse::<f32>().ok()));
    let top = l.nodes.values().flat_map(|n| n.label.lines.iter().skip(1)).filter_map(|l| l.rsplit_once(':')?.1.trim().parse::<f32>().ok()).fold(0.0f32, f32::max);
    let top = if top > 0.0 { top } else { 1.0 };
    let (min, max) = (limit("min").unwrap_or(0.0).max(0.0), limit("max").unwrap_or(top));
    let mut svg = svg.to_string();
    if max > min && (max != top || min != 0.0) {
        let re = re_once(&SHAPE, r#"<path d="M([-\d., L]+) Z" fill="hsl"#);
        svg = re.replace_all(&svg, |c: &regex::Captures| {
            let pts: Vec<String> = c[1].split(" L").filter_map(|p| p.split_once(',')).filter_map(|(x, y)| Some((x.trim().parse::<f32>().ok()?, y.trim().parse::<f32>().ok()?))).map(|(x, y)| {
                let r = x.hypot(y);
                let to = (r / RING * top - min) / (max - min);
                let k = if r > 0.01 { to.clamp(0.0, 1.0) * RING / r } else { 0.0 };
                format!("{:.3},{:.3}", x * k, y * k)
            }).collect();
            format!("<path d=\"M{} Z\" fill=\"hsl", pts.join(" L"))
        }).into_owned();
    }
    if theme.git_colors[0] == GIT_LIGHT[0] || theme.git_colors[0] == GIT_DARK[0] {
        for (h, c) in HUES.iter().zip(&theme.git_colors) {
            svg = svg.replace(&format!("\"hsl({h}, 100%, 76.2745098039%)\""), &format!("\"{c}\""));
        }
        svg = svg.replace("fill-opacity=\"0.5\" stroke", "fill-opacity=\"0.25\" stroke");
    }
    svg
}

/// All sections of a journey on one line: the renderer put each lower than the last.
fn journey_row(j: &mut mermaid_rs_renderer::layout::JourneyLayout) {
    let Some(top) = j.sections.first().map(|s| s.y) else { return };
    if j.tasks.iter().any(|t| t.section_idx >= j.sections.len()) {
        return;
    }
    for t in &mut j.tasks {
        let d = j.sections[t.section_idx].y - top;
        t.y -= d;
        t.score_y -= d;
        t.actor_y = t.actor_y.map(|y| y - d);
    }
    let d = j.sections.iter().map(|s| s.y - top).fold(0.0, f32::max);
    j.sections.iter_mut().for_each(|s| s.y = top);
    if let Some(b) = &mut j.baseline {
        b.1 -= d;
    }
    j.height -= d;
}

/// How light a colour is, 0 to 1 (WCAG's relative luminance).
fn luminance([r, g, b, _]: [u8; 4]) -> f32 {
    let f = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b)
}

/// The words of a box with its own fill (`style A fill:#e8f5e9`) when the theme's would not read on
/// it: light words on a light box, on a dark page.
fn readable_words(style: &mut mermaid_rs_renderer::ir::NodeStyle, ink: &str) {
    let (Some(fill), Some(ink)) = (style.fill.as_deref().and_then(hex), hex(ink)) else { return };
    let (a, b) = (luminance(fill), luminance(ink));
    if style.text_color.is_none() && fill[3] > 127 && (a.max(b) + 0.05) / (a.min(b) + 0.05) < 3.0 {
        style.text_color = Some(if a > 0.18 { "#111827" } else { "#f8fafc" }.into());
    }
}

// ---------------------------------------------------------------------------------------------
// Second pass over the renderer's layout. mermaid-rs places nodes well, but its edges meet a
// diamond beside its corner, run behind other boxes and leave their labels next to the line; some
// other types overlap their own text. Everything here moves boxes, lines and labels before the
// SVG is written, or mends the SVG where the renderer offers no field to change.
// ---------------------------------------------------------------------------------------------

type Pt = (f32, f32);

/// Right, down, left, up.
const DIRS: [Pt; 4] = [(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0)];
/// Lines keep this far from boxes they do not touch.
const EDGE_GAP: f32 = 8.0;
/// Grid points looked at for all edges of one diagram; past it the rest keep the renderer's route.
const ROUTE_BUDGET: usize = 250_000;
const ROUTE_MAX_NODES: usize = 120;

/// A place where an edge may touch a box; `cost` in px of detour.
#[derive(Clone, Copy, Debug)]
struct Port {
    p: Pt,
    dir: usize,
    cost: f32,
}

#[derive(Clone, Copy)]
struct Seg {
    a: Pt,
    b: Pt,
    edge: usize,
}

fn bx(x: f32, y: f32, w: f32, h: f32) -> egui::Rect {
    egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h))
}

/// Do the open insides of two boxes meet?
fn boxes_meet(a: egui::Rect, b: egui::Rect) -> bool {
    a.min.x < b.max.x - 0.01 && b.min.x < a.max.x - 0.01 && a.min.y < b.max.y - 0.01 && b.min.y < a.max.y - 0.01
}

/// Does an upright or level segment run through the inside of a box?
fn seg_hits(a: Pt, b: Pt, r: egui::Rect) -> bool {
    a.0.min(b.0) < r.max.x - 0.01 && a.0.max(b.0) > r.min.x + 0.01 && a.1.min(b.1) < r.max.y - 0.01 && a.1.max(b.1) > r.min.y + 0.01
}

fn flat_sides(n: &mermaid_rs_renderer::layout::NodeLayout) -> bool {
    use mermaid_rs_renderer::ir::NodeShape as S;
    matches!(n.shape, S::Rectangle | S::RoundRect | S::Subroutine | S::ActorBox | S::Text)
}

/// The middle of each side (the corner of a diamond), then, on boxes with straight sides, points
/// off the middle for edges that would otherwise share it.
fn ports(n: &mermaid_rs_renderer::layout::NodeLayout, toward: Option<&mermaid_rs_renderer::layout::NodeLayout>) -> Vec<Port> {
    use mermaid_rs_renderer::ir::NodeShape as S;
    let (cx, cy) = (n.x + n.width / 2.0, n.y + n.height / 2.0);
    let (hw, hh) = match n.shape {
        S::Circle | S::DoubleCircle => (n.width.min(n.height) / 2.0, n.width.min(n.height) / 2.0),
        // Slanted sides: half way up they sit inside the box by half the slant.
        S::Parallelogram | S::ParallelogramAlt | S::Trapezoid | S::TrapezoidAlt => (n.width * 0.41, n.height / 2.0),
        _ => (n.width / 2.0, n.height / 2.0),
    };
    let mut out: Vec<Port> = DIRS.iter().enumerate().map(|(dir, d)| Port { p: (cx + d.0 * hw, cy + d.1 * hh), dir, cost: 0.0 }).collect();
    // Straight top and bottom, round or pointed sides: only a small shift to line up.
    let caps = matches!(n.shape, S::Stadium | S::Hexagon | S::Cylinder);
    if let Some(t) = toward.filter(|_| caps) {
        let c = t.x + t.width / 2.0;
        if (c - cx).abs() > 0.5 && (c - cx).abs() < 10.0 && n.width > 50.0 {
            out.extend([1, 3].map(|dir| Port { p: (c, out[dir].p.1), dir, cost: 0.0 }));
        }
    }
    if flat_sides(n) {
        let other = toward.map(|t| (t.x + t.width / 2.0, t.y + t.height / 2.0));
        for dir in 0..4 {
            let base = out[dir].p;
            // Along the side: (middle, half length).
            let level = dir % 2 == 1;
            let (mid, half) = if level { (cx, hw) } else { (cy, hh) };
            let mut at: Vec<(f32, f32)> = vec![];
            // Straight across from the other box's middle.
            if let Some(o) = other {
                let c = if level { o.0 } else { o.1 };
                if (c - mid).abs() > 0.5 && (c - mid).abs() < half - 11.0 {
                    at.push((c, if (c - mid).abs() < 10.0 { 0.0 } else { 8.0 }));
                }
            }
            // The same offset on every box, so two boxes in line stay in line.
            let q = if half >= 44.0 { 28.0 } else { half * 0.6 };
            if half - q > 5.0 {
                at.extend([(mid - q, 6.0 + q), (mid + q, 6.0 + q)]);
            }
            out.extend(at.into_iter().map(|(v, cost)| Port { p: if level { (v, base.1) } else { (base.0, v) }, dir, cost }));
        }
    }
    out
}

/// May two edges run on the same line? Those that leave one box (or reach one) with the same look
/// fan out from a common trunk; anything else on top of another edge would read as one line.
fn share_line(a: &mermaid_rs_renderer::layout::EdgeLayout, b: &mermaid_rs_renderer::layout::EdgeLayout) -> bool {
    if a.style != b.style || a.override_style.stroke != b.override_style.stroke || (a.from == b.from) == (a.to == b.to) {
        return false;
    }
    if a.from == b.from {
        a.arrow_start == b.arrow_start && a.arrow_start_kind == b.arrow_start_kind && a.start_decoration == b.start_decoration && a.start_label.is_none() && b.start_label.is_none()
    } else {
        a.arrow_end == b.arrow_end && a.arrow_end_kind == b.arrow_end_kind && a.end_decoration == b.end_decoration && a.end_label.is_none() && b.end_label.is_none()
    }
}

/// Opens `d` px at coordinate `c` (x, or y when `down`): what lies past it moves, what spans it grows.
fn stretch(l: &mut mermaid_rs_renderer::Layout, down: bool, c: f32, d: f32) {
    let m = |v: f32| if v > c { v + d } else { v };
    let span = |a: &mut f32, len: &mut f32| {
        let end = m(*a + *len);
        *a = m(*a);
        *len = end - *a;
    };
    let pt = |p: &mut Pt| if down { p.1 = m(p.1) } else { p.0 = m(p.0) };
    for n in l.nodes.values_mut() {
        if down { span(&mut n.y, &mut n.height) } else { span(&mut n.x, &mut n.width) }
    }
    for s in &mut l.subgraphs {
        if down { span(&mut s.y, &mut s.height) } else { span(&mut s.x, &mut s.width) }
    }
    for e in &mut l.edges {
        e.points.iter_mut().for_each(pt);
        for a in [&mut e.label_anchor, &mut e.start_label_anchor, &mut e.end_label_anchor].into_iter().flatten() {
            pt(a);
        }
    }
    if let mermaid_rs_renderer::layout::DiagramData::Graph { state_notes } = &mut l.diagram {
        for n in state_notes {
            if down { span(&mut n.y, &mut n.height) } else { span(&mut n.x, &mut n.width) }
        }
    }
}

/// Node boxes lines must go around (id empty for notes).
fn obstacles(l: &mermaid_rs_renderer::Layout) -> Vec<(String, egui::Rect)> {
    let mut v: Vec<(String, egui::Rect)> = l.nodes.values().filter(|n| !n.hidden && n.anchor_subgraph.is_none()).map(|n| (n.id.clone(), bx(n.x, n.y, n.width, n.height))).collect();
    if let mermaid_rs_renderer::layout::DiagramData::Graph { state_notes } = &l.diagram {
        v.extend(state_notes.iter().map(|n| (String::new(), bx(n.x, n.y, n.width, n.height))));
    }
    v
}

/// The share of the theme's font size edge labels are drawn at.
fn label_scale(l: &mermaid_rs_renderer::Layout) -> f32 {
    if l.kind == mermaid_rs_renderer::ir::DiagramKind::State { 0.85 } else { 1.0 }
}

/// The box an edge ends at: a node's, or a whole group's when the edge names the group.
fn end_box(l: &mermaid_rs_renderer::Layout, id: &str) -> Option<mermaid_rs_renderer::layout::NodeLayout> {
    let n = l.nodes.get(id)?;
    let Some(s) = n.anchor_subgraph else { return (!n.hidden).then(|| n.clone()) };
    let s = l.subgraphs.get(s)?;
    let mut n = n.clone();
    (n.x, n.y, n.width, n.height, n.shape) = (s.x, s.y, s.width, s.height, mermaid_rs_renderer::ir::NodeShape::Rectangle);
    Some(n)
}

/// Widens the gaps between boxes that are too short for the edge's label and arrow.
fn open_gaps(l: &mut mermaid_rs_renderer::Layout, flow: usize) {
    use mermaid_rs_renderer::ir::{DiagramKind as K, EdgeArrowhead as H, EdgeDecoration as D};
    let k = label_scale(l);
    for i in 0..l.edges.len() {
        let e = &l.edges[i];
        if e.from == e.to {
            continue;
        }
        let (Some(a), Some(b)) = (end_box(l, &e.from), end_box(l, &e.to)) else { continue };
        let (ra, rb) = (bx(a.x, a.y, a.width, a.height), bx(b.x, b.y, b.width, b.height));
        let gap = |down: bool| if down { ra.min.y.max(rb.min.y) - ra.max.y.min(rb.max.y) } else { ra.min.x.max(rb.min.x) - ra.max.x.min(rb.max.x) };
        // Blocks stand in rows whatever the direction: a line between two rows needs no room sideways.
        let mut down = flow % 2 == 1 || l.kind == K::Block;
        if gap(down) <= 0.0 {
            down = !down;
        }
        let g = gap(down);
        if g <= 0.0 {
            continue;
        }
        let size = |t: &Option<mermaid_rs_renderer::layout::TextBlock>| t.as_ref().map(|t| if down { t.height * k } else { t.width * k });
        let mut need = 32.0 + size(&e.label).map_or(0.0, |s| s + 24.0);
        // Edges that fan out or in also bend on the way to their label.
        let fan = l.edges.iter().filter(|x| x.from == e.from).count().max(l.edges.iter().filter(|x| x.to == e.to).count());
        if e.label.is_some() && fan > 1 {
            need += if fan > 2 { 40.0 } else { 22.0 };
        }
        need += size(&e.start_label).map_or(0.0, |s| s + 4.0) + size(&e.end_label).map_or(0.0, |s| s + 4.0);
        if l.kind == K::Er {
            need += 34.0;
        }
        for big in [matches!(e.arrow_end_kind, Some(H::OpenTriangle)), matches!(e.arrow_start_kind, Some(H::OpenTriangle)), matches!(e.start_decoration, Some(D::Diamond | D::DiamondFilled)), matches!(e.end_decoration, Some(D::Diamond | D::DiamondFilled))] {
            need += if big { 12.0 } else { 0.0 };
        }
        if g >= need {
            continue;
        }
        let side = |r: egui::Rect| if down { (r.min.y, r.max.y) } else { (r.min.x, r.max.x) };
        let (lo, hi) = (side(ra).1.min(side(rb).1), side(ra).0.max(side(rb).0));
        let boxes: Vec<(f32, f32)> = obstacles(l).iter().map(|o| side(o.1)).collect();
        // A cut that goes through no box, nearest the middle of the gap.
        let mut cuts: Vec<f32> = vec![lo, (lo + hi) / 2.0, hi - 0.01];
        cuts.extend(boxes.iter().flat_map(|b| [b.0 - 0.01, b.1]).filter(|v| *v >= lo && *v < hi));
        cuts.sort_by(|x, y| (x - (lo + hi) / 2.0).abs().total_cmp(&(y - (lo + hi) / 2.0).abs()));
        if let Some(c) = cuts.into_iter().find(|c| !boxes.iter().any(|b| b.0 <= *c && b.1 > *c)) {
            stretch(l, down, c, need - g);
            continue;
        }
        // Boxes in other ranks are in the way of a cut: a box with no other edge moves by itself.
        let mut ends = [(e.from.clone(), ra, rb), (e.to.clone(), rb, ra)];
        ends.reverse();
        if !l.subgraphs.is_empty() || l.kind == K::Block {
            continue;
        }
        for (id, me, other) in ends {
            if l.edges.iter().filter(|x| x.from == id || x.to == id).count() != 1 {
                continue;
            }
            let d = (need - g) * if side(me).0 >= side(other).1 { 1.0 } else { -1.0 };
            let to = me.translate(if down { egui::vec2(0.0, d) } else { egui::vec2(d, 0.0) });
            if obstacles(l).iter().any(|o| o.0 != id && boxes_meet(o.1, to.expand(EDGE_GAP))) {
                continue;
            }
            if let Some(n) = l.nodes.get_mut(&id) {
                (n.x, n.y) = (to.min.x, to.min.y);
            }
            break;
        }
    }
}

/// A route from one box to the other along a sparse grid (A*): short, few bends, around every box,
/// not on top of or across other edges. None when there is none within the budget.
#[allow(clippy::too_many_arguments)]
fn route(src: (egui::Rect, &[Port]), dst: (egui::Rect, &[Port]), boxes: &[egui::Rect], titles: &[egui::Rect], lanes: (&[f32], &[f32]), segs: &[(Seg, bool)], (bend_late, room): (bool, f32), flow: usize, budget: &mut usize) -> Option<Vec<Pt>> {
    let grid = |lanes: &[f32], axis: fn(&Port) -> f32| -> Vec<f32> {
        let mut v: Vec<f32> = vec![];
        let mut own: Vec<f32> = src.1.iter().chain(dst.1).map(axis).collect();
        own.sort_by(f32::total_cmp);
        own.dedup_by(|a, b| (*a - *b).abs() < 1.0);
        v.extend(lanes.iter().filter(|x| !own.iter().any(|o| (o - **x).abs() < 1.5)));
        v.extend(own);
        v.sort_by(f32::total_cmp);
        v.dedup_by(|a, b| (*a - *b).abs() < 0.5);
        v
    };
    let (xs, ys) = (grid(lanes.0, |p| p.p.0), grid(lanes.1, |p| p.p.1));
    let near = |v: &[f32], x: f32| v.iter().enumerate().min_by(|a, b| (a.1 - x).abs().total_cmp(&(b.1 - x).abs())).map_or(0, |i| i.0);
    let (nx, ny) = (xs.len(), ys.len());
    let at = |ix: usize, iy: usize, d: usize| (iy * nx + ix) * 4 + d;
    let goals: Vec<(usize, usize, usize, f32)> = dst.1.iter().map(|p| (near(&xs, p.p.0), near(&ys, p.p.1), (p.dir + 2) % 4, p.cost)).collect();
    let h = |ix: usize, iy: usize| goals.iter().map(|g| (xs[g.0] - xs[ix]).abs() + (ys[g.1] - ys[iy]).abs()).fold(f32::INFINITY, f32::min);
    let mut best = vec![f32::INFINITY; nx * ny * 4];
    let mut from = vec![u32::MAX; nx * ny * 4];
    // Costs in 1/64 px so the heap can order them.
    let key = |c: f32| std::cmp::Reverse((c * 64.0) as u64);
    let mut heap = std::collections::BinaryHeap::new();
    for p in src.1 {
        let s = at(near(&xs, p.p.0), near(&ys, p.p.1), p.dir);
        if p.cost < best[s] {
            best[s] = p.cost;
            heap.push((key(p.cost + h(near(&xs, p.p.0), near(&ys, p.p.1))), s));
        }
    }
    // Along a port's own line, outside the box: the only way past the gap kept around it.
    let on_port = |a: Pt, b: Pt, ps: &[Port]| {
        ps.iter().any(|p| {
            let (ax, across) = if p.dir % 2 == 0 { ((a.0, b.0, p.p.0), (a.1, b.1, p.p.1)) } else { ((a.1, b.1, p.p.1), (a.0, b.0, p.p.0)) };
            let out = if p.dir < 2 { ax.0.min(ax.1) >= ax.2 - 1.0 } else { ax.0.max(ax.1) <= ax.2 + 1.0 };
            out && (across.0 - across.2).abs() < 1.0 && (across.1 - across.2).abs() < 1.0
        })
    };
    let blocked = |a: Pt, b: Pt| {
        boxes.iter().any(|r| seg_hits(a, b, r.expand(EDGE_GAP)) && !((*r == src.0 && on_port(a, b, src.1)) || (*r == dst.0 && on_port(a, b, dst.1))))
    };
    let mut goal = None;
    while let Some((k, s)) = heap.pop() {
        if *budget == 0 {
            return None;
        }
        let (ix, iy, d) = ((s / 4) % nx, s / 4 / nx, s % 4);
        let g = best[s];
        if k.0 > key(g + h(ix, iy)).0 {
            continue;
        }
        *budget -= 1;
        if goals.iter().any(|q| (q.0, q.1, q.2) == (ix, iy, d)) {
            goal = Some(s);
            break;
        }
        for nd in [d, (d + 1) % 4, (d + 3) % 4] {
            let (jx, jy) = match nd {
                0 if ix + 1 < nx => (ix + 1, iy),
                1 if iy + 1 < ny => (ix, iy + 1),
                2 if ix > 0 => (ix - 1, iy),
                3 if iy > 0 => (ix, iy - 1),
                _ => continue,
            };
            let (a, b) = ((xs[ix], ys[iy]), (xs[jx], ys[jy]));
            if blocked(a, b) {
                continue;
            }
            let len = (a.0 - b.0).abs() + (a.1 - b.1).abs();
            let mut c = g + len;
            if nd != d {
                // Turning on the source's port itself would run along its side.
                if from[s] == u32::MAX {
                    continue;
                }
                // A turn right at a box leaves no room for the arrow head.
                let p = egui::pos2(a.0, a.1);
                c += if src.0.distance_to_pos(p).min(dst.0.distance_to_pos(p)) < room { 54.0 } else { 24.0 };
            }
            if nd % 2 != flow % 2 {
                // Sideways runs sit near the source (fan-out) or near the target (fan-in).
                let edge = if bend_late { dst.0 } else { src.0 };
                let off = if flow % 2 == 0 { (a.0 - edge.center().x).abs() } else { (a.1 - edge.center().y).abs() };
                c += (off * 0.002).min(1.0) * len.min(40.0);
            }
            for (o, shared) in segs {
                let level = (a.1 - b.1).abs() < 0.01;
                let o_level = (o.a.1 - o.b.1).abs() <= (o.a.0 - o.b.0).abs();
                if level == o_level {
                    let (gap, a0, a1, b0, b1) = if level { (a.1 - o.a.1, a.0.min(b.0), a.0.max(b.0), o.a.0.min(o.b.0), o.a.0.max(o.b.0)) } else { (a.0 - o.a.0, a.1.min(b.1), a.1.max(b.1), o.a.1.min(o.b.1), o.a.1.max(o.b.1)) };
                    let on = a1.min(b1) - a0.max(b0);
                    if gap.abs() < 6.0 && on > 0.01 {
                        c += if *shared && gap.abs() < 1.0 { 0.0 } else { 8.0 * on };
                    }
                } else if !*shared && a.0.min(b.0) < o.a.0.max(o.b.0) && a.0.max(b.0) >= o.a.0.min(o.b.0) && a.1.min(b.1) < o.a.1.max(o.b.1) && a.1.max(b.1) >= o.a.1.min(o.b.1) {
                    c += 40.0;
                }
            }
            if titles.iter().any(|r| seg_hits(a, b, *r)) {
                c += 100.0;
            }
            let t = at(jx, jy, nd);
            // Ports off the middle cost a little when the path ends there.
            let end = goals.iter().find(|q| (q.0, q.1, q.2) == (jx, jy, nd)).map_or(0.0, |q| q.3);
            if c + end < best[t] {
                best[t] = c + end;
                from[t] = s as u32;
                heap.push((key(c + end + h(jx, jy)), t));
            }
        }
    }
    let mut s = goal?;
    let mut path = vec![(xs[(s / 4) % nx], ys[s / 4 / nx])];
    while from[s] != u32::MAX {
        s = from[s] as usize;
        path.push((xs[(s / 4) % nx], ys[s / 4 / nx]));
    }
    path.reverse();
    Some(straighten(path))
}

/// Without the points in the middle of a straight run.
fn straighten(path: Vec<Pt>) -> Vec<Pt> {
    let mut out: Vec<Pt> = vec![];
    for p in path {
        if out.last().is_some_and(|q| (q.0 - p.0).abs() < 0.01 && (q.1 - p.1).abs() < 0.01) {
            continue;
        }
        if let [.., a, b] = out[..] {
            if ((b.0 - a.0) * (p.1 - b.1) - (b.1 - a.1) * (p.0 - b.0)).abs() < 0.01 {
                out.pop();
            }
        }
        out.push(p);
    }
    out
}

/// Cuts `d` px off the last segment (room for an arrow head drawn past the line's end).
fn trim_end(path: &mut [Pt], d: f32) {
    let n = path.len();
    if n < 2 || d <= 0.0 {
        return;
    }
    let (a, b) = (path[n - 2], path[n - 1]);
    let len = (b.0 - a.0).hypot(b.1 - a.1);
    if len > d + 1.0 {
        path[n - 1] = (b.0 - (b.0 - a.0) * d / len, b.1 - (b.1 - a.1) * d / len);
    }
}

/// Routes every edge between two plain boxes again and puts its labels on the line.
fn clean_edges(l: &mut mermaid_rs_renderer::Layout, flow: usize) {
    use mermaid_rs_renderer::ir::{DiagramKind as K, EdgeArrowhead as H, EdgeDecoration as D};
    if l.edges.is_empty() || l.nodes.len() > ROUTE_MAX_NODES || l.edges.len() > 2 * ROUTE_MAX_NODES {
        return;
    }
    open_gaps(l, flow);
    let obs = obstacles(l);
    let boxes: Vec<egui::Rect> = obs.iter().map(|o| o.1).collect();
    let titles: Vec<egui::Rect> = l.subgraphs.iter().filter(|s| !s.label.trim().is_empty()).map(|s| bx(s.x + (s.width - s.label_block.width) / 2.0, s.y + 8.0, s.label_block.width, s.label_block.height + 6.0)).collect();
    let gap = |l: &mermaid_rs_renderer::Layout, e: &mermaid_rs_renderer::layout::EdgeLayout| -> Option<(f32, f32)> {
        let (a, b) = (end_box(l, &e.from)?, end_box(l, &e.to)?);
        let (ra, rb) = (bx(a.x, a.y, a.width, a.height), bx(b.x, b.y, b.width, b.height));
        // An edge between a group and something inside it keeps the renderer's line.
        if ra.contains_rect(rb) || rb.contains_rect(ra) {
            return None;
        }
        let g = match flow { 0 => rb.min.x - ra.max.x, 1 => rb.min.y - ra.max.y, 2 => ra.min.x - rb.max.x, _ => ra.min.y - rb.max.y };
        Some((g, ra.center().distance(rb.center())))
    };
    // Forward edges first, short ones before long ones: they get the straight lines.
    let mut order: Vec<(bool, f32, usize)> = l.edges.iter().enumerate().filter(|(_, e)| e.from != e.to).filter_map(|(i, e)| gap(l, e).map(|(g, d)| (g <= 0.0, d, i))).collect();
    order.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)));
    let todo: Vec<usize> = order.iter().map(|o| o.2).collect();
    let mut segs: Vec<Seg> = vec![];
    let add = |segs: &mut Vec<Seg>, i: usize, pts: &[Pt]| segs.extend(pts.windows(2).map(|w| Seg { a: w[0], b: w[1], edge: i }));
    for (i, e) in l.edges.iter().enumerate() {
        if !todo.contains(&i) {
            add(&mut segs, i, &e.points);
        }
    }
    let mut used: Vec<(String, Pt, usize)> = vec![];
    let mut budget = ROUTE_BUDGET;
    let block = l.kind == K::Block;
    let mut lines: Vec<Vec<Pt>> = vec![vec![]; l.edges.len()];
    for i in todo.iter().copied() {
        let Some(g) = gap(l, &l.edges[i]) else { continue };
        let path = match edge_path(l, i, g.0 > 0.0, flow, (&boxes, &titles, &[]), &segs, &used, &mut budget) {
            Some(p) => p,
            // The block grid joins middles: keep the line, from border to border.
            None if block => {
                let e = &l.edges[i];
                let (Some(a), Some(b)) = (end_box(l, &e.from), end_box(l, &e.to)) else { continue };
                border_line(bx(a.x, a.y, a.width, a.height), bx(b.x, b.y, b.width, b.height))
            }
            None => {
                add(&mut segs, i, &l.edges[i].points);
                continue;
            }
        };
        add(&mut segs, i, &path);
        used.push((l.edges[i].from.clone(), path[0], i));
        used.push((l.edges[i].to.clone(), path[path.len() - 1], i));
        lines[i] = path;
    }
    let kind = l.kind;
    let set = |e: &mut mermaid_rs_renderer::layout::EdgeLayout, mut path: Vec<Pt>| {
        let inset = |on: bool, head: Option<H>, deco: Option<D>| match (kind, head, deco) {
            (K::Class, Some(H::OpenTriangle), _) if on => 17.0,
            (K::Class, Some(H::ClassDependency), _) if on => 5.0,
            (K::Class, None, _) if on => 4.0,
            (K::Flowchart, _, Some(D::Circle | D::Cross)) => 6.0,
            // Its arrow head is drawn past the line's end, under the block.
            (K::Block, _, _) if on => 6.0,
            _ => 0.0,
        };
        trim_end(&mut path, inset(e.arrow_end, e.arrow_end_kind, e.end_decoration));
        path.reverse();
        trim_end(&mut path, inset(e.arrow_start, e.arrow_start_kind, e.start_decoration));
        path.reverse();
        e.points = path;
    };
    let back: Vec<bool> = l.edges.iter().map(|e| gap(l, e).is_some_and(|g| g.0 <= 0.0)).collect();
    for (i, path) in lines.iter().enumerate().filter(|(_, p)| p.len() > 1) {
        set(&mut l.edges[i], path.clone());
    }
    let mut taken = end_labels(l, &boxes, &titles, &segs);
    // Edges the pass above left alone have labels too.
    let rest: Vec<usize> = (0..l.edges.len()).filter(|i| !todo.contains(i)).collect();
    for i in todo.into_iter().chain(rest) {
        let Some((cost, mut c, mut r)) = label_spot(l, i, &boxes, &titles, &taken, &segs) else { continue };
        if cost >= 700.0 && lines[i].len() > 1 {
            // Its label lands on another label: go round that one with room for this text.
            let wide: Vec<egui::Rect> = taken.iter().filter(|t| boxes_meet(**t, r)).map(|t| t.expand2(egui::vec2(r.width() / 2.0 - EDGE_GAP + 4.0, r.height() / 2.0 - EDGE_GAP + 4.0).max(egui::Vec2::ZERO))).collect();
            let others: Vec<Seg> = segs.iter().filter(|s| s.edge != i).copied().collect();
            let ends: Vec<(String, Pt, usize)> = used.iter().filter(|u| u.2 != i).cloned().collect();
            if let Some(p) = edge_path(l, i, !back[i], flow, (&boxes, &titles, &wide), &others, &ends, &mut budget) {
                let old = l.edges[i].points.clone();
                set(&mut l.edges[i], p.clone());
                let mut new_segs = others;
                add(&mut new_segs, i, &p);
                match label_spot(l, i, &boxes, &titles, &taken, &new_segs) {
                    Some(n) if n.0 < cost => {
                        (c, r) = (n.1, n.2);
                        segs = new_segs;
                    }
                    _ => l.edges[i].points = old,
                }
            }
        }
        taken.push(r);
        l.edges[i].label_anchor = Some(c);
    }
    fit_page(l);
}

/// One edge's route: which sides it uses, the lanes open to it, then `route`. `around` is (boxes,
/// group titles to avoid, labels to go round).
#[allow(clippy::too_many_arguments)]
fn edge_path(l: &mermaid_rs_renderer::Layout, i: usize, forward: bool, flow: usize, around: (&[egui::Rect], &[egui::Rect], &[egui::Rect]), segs: &[Seg], used: &[(String, Pt, usize)], budget: &mut usize) -> Option<Vec<Pt>> {
    let e = &l.edges[i];
    let (a, b) = (end_box(l, &e.from)?, end_box(l, &e.to)?);
    let (ra, rb) = (bx(a.x, a.y, a.width, a.height), bx(b.x, b.y, b.width, b.height));
    // Which sides read best: along the flow going forward, facing sides for neighbours in one
    // rank, and anything but the flow sides for an edge that goes back.
    let side_cost = |dir: usize, start: bool, flat: bool| -> f32 {
        let want = if start { flow } else { (flow + 2) % 4 };
        if forward {
            if dir == want { 0.0 } else if dir % 2 == flow % 2 { 90.0 } else if !start { 75.0 } else if flat { 60.0 } else { 45.0 }
        } else {
            let (p, q) = if start { (ra, rb) } else { (rb, ra) };
            let facing = match dir { 0 => q.min.x >= p.max.x, 1 => q.min.y >= p.max.y, 2 => q.max.x <= p.min.x, _ => q.max.y <= p.min.y };
            let apart = if flow % 2 == 1 { ra.max.y <= rb.min.y || rb.max.y <= ra.min.y } else { ra.max.x <= rb.min.x || rb.max.x <= ra.min.x };
            if dir % 2 == flow % 2 { if apart { 50.0 } else { 30.0 } } else if facing || apart { 0.0 } else { 20.0 }
        }
    };
    let priced = |id: &str, n: &mermaid_rs_renderer::layout::NodeLayout, t: &mermaid_rs_renderer::layout::NodeLayout, start: bool| -> Vec<Port> {
        let mut v = ports(n, Some(t));
        for p in &mut v {
            p.cost += side_cost(p.dir, start, flat_sides(n));
            if used.iter().any(|u| u.0 == id && (u.1 .0 - p.p.0).abs() < 4.0 && (u.1 .1 - p.p.1).abs() < 4.0 && !share_line(e, &l.edges[u.2])) {
                p.cost += 60.0;
            }
        }
        v
    };
    let (pa, pb) = (priced(&e.from, &a, &b, true), priced(&e.to, &b, &a, false));
    // Lanes beside the boxes around this edge, and half way between its ends.
    let area = ra.union(rb).expand(if around.0.len() <= 25 { 4000.0 } else { 220.0 });
    let (mut xs, mut ys) = (vec![(ra.max.x.min(rb.max.x) + ra.min.x.max(rb.min.x)) / 2.0], vec![(ra.max.y.min(rb.max.y) + ra.min.y.max(rb.min.y)) / 2.0]);
    for r in around.0.iter().chain(around.2).filter(|r| r.intersects(area)) {
        for d in [12.0, 20.0, 34.0] {
            xs.extend([r.min.x - d, r.max.x + d]);
            ys.extend([r.min.y - d, r.max.y + d]);
        }
    }
    let outs = l.edges.iter().filter(|x| x.from == e.from).count();
    let ins = l.edges.iter().filter(|x| x.to == e.to).count();
    // The first bend clears the arrow head, or the small label beside that end.
    let room = [&e.start_label, &e.end_label].into_iter().flatten().fold(16.0f32, |m, t| m.max(t.height + 8.0));
    // An inheritance triangle is longer: on a shorter run it was drawn under the box.
    let triangle = [e.arrow_start_kind, e.arrow_end_kind].contains(&Some(mermaid_rs_renderer::ir::EdgeArrowhead::OpenTriangle));
    let room = if triangle { room.max(22.0) } else { room };
    let seen: Vec<(Seg, bool)> = segs
        .iter()
        .map(|s| {
            let o = &l.edges[s.edge];
            // Two answers of one question part right after it: on a long common line their labels would mix.
            let apart = e.from == o.from && e.label.is_some() && o.label.is_some() && (s.a.0 - s.b.0).abs() + (s.a.1 - s.b.1).abs() > 40.0;
            (*s, !apart && share_line(e, o))
        })
        .collect();
    let mut all: Vec<egui::Rect> = around.0.iter().chain(around.2).copied().collect();
    for (n, r) in [(&a, ra), (&b, rb)] {
        if n.anchor_subgraph.is_some() {
            all.push(r);
        }
    }
    route((ra, &pa), (rb, &pb), &all, around.1, (&xs, &ys), &seen, (ins > outs, room), flow, budget).filter(|p| p.len() > 1)
}

/// The line between two boxes' middles, cut at their borders.
fn border_line(a: egui::Rect, b: egui::Rect) -> Vec<Pt> {
    let cut = |r: egui::Rect, to: egui::Pos2| {
        let (c, d) = (r.center(), to - r.center());
        let k = (r.width() / 2.0 / d.x.abs().max(1e-3)).min(r.height() / 2.0 / d.y.abs().max(1e-3)).min(1.0);
        (c.x + d.x * k, c.y + d.y * k)
    };
    vec![cut(a, b.center()), cut(b, a.center())]
}

/// What a label at `r` would cover, as a cost.
fn label_hits(r: egui::Rect, boxes: &[egui::Rect], titles: &[egui::Rect], taken: &[egui::Rect]) -> f32 {
    let n = |v: &[egui::Rect], r: egui::Rect, c: f32| v.iter().filter(|b| boxes_meet(r, **b)).count() as f32 * c;
    n(boxes, r, 1000.0) + n(taken, r.expand(1.0), 800.0) + n(titles, r, 200.0)
}

/// Puts the small labels at the ends of edges ("1", "many") beside their lines; returns the space
/// they take.
fn end_labels(l: &mut mermaid_rs_renderer::Layout, boxes: &[egui::Rect], titles: &[egui::Rect], segs: &[Seg]) -> Vec<egui::Rect> {
    let k = label_scale(l);
    let mut taken: Vec<egui::Rect> = vec![];
    for i in 0..l.edges.len() {
        let mut pts = l.edges[i].points.clone();
        for end in [false, true] {
            if end {
                pts.reverse();
            }
            let e = &l.edges[i];
            let Some((w, h)) = (if end { &e.end_label } else { &e.start_label }).as_ref().map(|t| (t.width * k + 4.0, t.height * k + 2.0)) else { continue };
            let [p, q, ..] = pts[..] else { continue };
            let up = (p.0 - q.0).abs() < (p.1 - q.1).abs();
            let best = [(1.0f32, 0.0f32), (-1.0, 0.0), (1.0, 14.0), (-1.0, 14.0)]
                .into_iter()
                .map(|(s, far)| {
                    let c = if up { (p.0 + s * (w / 2.0 + 9.0), p.1 + (q.1 - p.1).signum() * (h / 2.0 + 3.0 + far)) } else { (p.0 + (q.0 - p.0).signum() * (w / 2.0 + 6.0 + far), p.1 - s * (h / 2.0 + 8.0)) };
                    let r = bx(c.0 - w / 2.0, c.1 - h / 2.0, w, h);
                    (label_hits(r, boxes, titles, &taken) + segs.iter().filter(|g| seg_hits(g.a, g.b, r)).count() as f32 * 60.0 + far, c, r)
                })
                .min_by(|a, b| a.0.total_cmp(&b.0));
            if let Some((_, c, r)) = best {
                taken.push(r);
                let e = &mut l.edges[i];
                *(if end { &mut e.end_label_anchor } else { &mut e.start_label_anchor }) = Some(c);
            }
        }
    }
    taken
}

/// The best place for an edge's label: (cost, middle, box). In the middle of a run long enough for
/// it, off boxes, other labels and other lines.
fn label_spot(l: &mermaid_rs_renderer::Layout, i: usize, boxes: &[egui::Rect], titles: &[egui::Rect], taken: &[egui::Rect], segs: &[Seg]) -> Option<(f32, Pt, egui::Rect)> {
    let k = label_scale(l);
    let e = &l.edges[i];
    let (w, h) = e.label.as_ref().filter(|t| t.width > 0.0).map(|t| (t.width * k + 9.0, t.height * k + 5.0))?;
    let n = e.points.len();
    let mut best: Option<(f32, Pt, egui::Rect)> = None;
    for (j, s) in e.points.windows(2).enumerate() {
        let (a, b) = (s[0], s[1]);
        let (dx, dy) = ((b.0 - a.0).abs(), (b.1 - a.1).abs());
        let (len, need) = if dx > dy { (dx, w) } else { (dy, h) };
        // A last run ends in an arrow head: its middle is half way to the head's back.
        let tail = if j + 2 == n { (10.0 / len.max(1.0)).min(0.3) } else { 0.0 };
        for f in [0.5f32, 0.35, 0.65, 0.2, 0.8] {
            let f = f * (1.0 - tail);
            let c = (a.0 + (b.0 - a.0) * f, a.1 + (b.1 - a.1) * f);
            let r = bx(c.0 - w / 2.0, c.1 - h / 2.0, w, h);
            let over = segs.iter().filter(|g| g.edge != i && seg_hits(g.a, g.b, r)).count().min(4) as f32 * 60.0;
            let near = boxes.iter().filter(|b| boxes_meet(r.expand(5.0), **b)).count() as f32 * 30.0;
            // Off the arrow head.
            let tip = e.points[n - 1];
            let head = if j + 2 == n && r.expand(9.0).contains(egui::pos2(tip.0, tip.1)) { 25.0 } else { 0.0 };
            let others = l.edges.iter().enumerate().filter(|(k, o)| *k != i && o.arrow_end && o.points.last().is_some_and(|p| r.expand(6.0).contains(egui::pos2(p.0, p.1)))).count() as f32 * 40.0;
            let cost = label_hits(r, boxes, titles, taken) + near + head + others + over + (need + 16.0 - len).max(0.0) * 1.5 + (f - 0.5).abs() * 20.0 - len.min(200.0) * 0.05;
            if best.as_ref().is_none_or(|b| cost < b.0) {
                best = Some((cost, c, r));
            }
        }
    }
    best
}

/// A label that hides part of another line (two lines close together, there and back) moves to the
/// side of its own upright line, still touching it.
fn part_labels(l: &mut mermaid_rs_renderer::Layout) {
    use mermaid_rs_renderer::ir::DiagramKind as K;
    if !matches!(l.kind, K::Flowchart | K::Class | K::State | K::Er | K::Requirement) || l.edges.len() > 2 * ROUTE_MAX_NODES {
        return;
    }
    let k = label_scale(l);
    let boxes = obstacles(l);
    let plate = |e: &mermaid_rs_renderer::layout::EdgeLayout| e.label.as_ref().filter(|t| t.width > 0.0).zip(e.label_anchor).map(|(t, a)| bx(a.0 - t.width * k / 2.0 - 4.5, a.1 - t.height * k / 2.0 - 2.5, t.width * k + 9.0, t.height * k + 5.0));
    let mut moved = false;
    for i in 0..l.edges.len() {
        let (Some(r), Some(a)) = (plate(&l.edges[i]), l.edges[i].label_anchor) else { continue };
        let crossed = |r: egui::Rect| l.edges.iter().enumerate().any(|(j, e)| j != i && e.points.windows(2).any(|w| seg_hits(w[0], w[1], r)));
        if !crossed(r) {
            continue;
        }
        let d = r.width() / 2.0 - 8.0;
        let free = |r: egui::Rect| !crossed(r) && !boxes.iter().any(|b| boxes_meet(b.1.expand(6.0), r)) && !l.edges.iter().enumerate().any(|(j, e)| j != i && plate(e).is_some_and(|o| boxes_meet(o, r)));
        let mut runs: Vec<(Pt, Pt)> = l.edges[i].points.windows(2).map(|w| (w[0], w[1])).filter(|(a, b)| (a.0 - b.0).abs() < 0.1).collect();
        runs.sort_by(|a, b| (b.0.1 - b.1.1).abs().total_cmp(&(a.0.1 - a.1.1).abs()));
        let spots = runs.iter().flat_map(|(p, q)| [0.5f32, 0.35, 0.65, 0.2, 0.8].into_iter().flat_map(move |f| [(p.0 - d, p.1 + (q.1 - p.1) * f), (p.0 + d, p.1 + (q.1 - p.1) * f)]));
        if let Some(c) = spots.into_iter().find(|c| free(r.translate(egui::vec2(c.0 - a.0, c.1 - a.1)))) {
            l.edges[i].label_anchor = Some(c);
            moved = true;
        }
    }
    if moved {
        fit_page(l);
    }
}

/// Moves the diagram to an 8 px margin and sizes the page to it.
fn fit_page(l: &mut mermaid_rs_renderer::Layout) {
    let k = label_scale(l);
    let mut r = egui::Rect::NOTHING;
    for (_, b) in obstacles(l) {
        r = r.union(b);
    }
    for s in &l.subgraphs {
        r = r.union(bx(s.x, s.y, s.width, s.height));
    }
    for e in &l.edges {
        e.points.iter().for_each(|p| r.extend_with(egui::pos2(p.0, p.1)));
        for (t, a) in [(&e.label, e.label_anchor), (&e.start_label, e.start_label_anchor), (&e.end_label, e.end_label_anchor)] {
            if let (Some(t), Some(a)) = (t, a) {
                r = r.union(bx(a.0 - t.width * k / 2.0 - 5.0, a.1 - t.height * k / 2.0 - 3.0, t.width * k + 10.0, t.height * k + 6.0));
            }
        }
    }
    if !r.is_finite() || r.is_negative() {
        return;
    }
    let (dx, dy) = (8.0 - r.min.x, 8.0 - r.min.y);
    for n in l.nodes.values_mut() {
        n.x += dx;
        n.y += dy;
    }
    for s in &mut l.subgraphs {
        s.x += dx;
        s.y += dy;
    }
    for e in &mut l.edges {
        e.points.iter_mut().for_each(|p| *p = (p.0 + dx, p.1 + dy));
        for a in [&mut e.label_anchor, &mut e.start_label_anchor, &mut e.end_label_anchor].into_iter().flatten() {
            *a = (a.0 + dx, a.1 + dy);
        }
    }
    if let mermaid_rs_renderer::layout::DiagramData::Graph { state_notes } = &mut l.diagram {
        for n in state_notes {
            n.x += dx;
            n.y += dy;
        }
    }
    l.width = r.width() + 16.0;
    l.height = r.height() + 16.0;
}

/// Moves and mends in the layout, by diagram type.
fn tidy(l: &mut mermaid_rs_renderer::Layout, graph: &mermaid_rs_renderer::Graph, opts: &mermaid_rs_renderer::RenderOptions, own_c4_offsets: bool) {
    use mermaid_rs_renderer::ir::{DiagramKind as K, Direction as Dir};
    use mermaid_rs_renderer::layout::DiagramData as Data;
    let flow = match graph.direction {
        Dir::LeftRight => 0,
        Dir::TopDown => 1,
        Dir::RightLeft => 2,
        Dir::BottomTop => 3,
    };
    match l.kind {
        K::Er => er_heights(l, opts),
        K::Kanban => kanban_cards(l),
        K::Block => {
            if let Some(b) = &graph.block {
                block_cells(l, b);
            }
        }
        _ => {}
    }
    if l.kind == K::State {
        for n in l.nodes.values_mut().filter(|n| n.shape == mermaid_rs_renderer::ir::NodeShape::Diamond) {
            let c = bx(n.x, n.y, n.width, n.height).center();
            (n.x, n.y, n.width, n.height) = (c.x - 15.0, c.y - 15.0, 30.0, 30.0);
        }
    }
    if matches!(l.kind, K::Flowchart | K::Class | K::State | K::Er | K::Requirement | K::Block) && matches!(l.diagram, Data::Graph { .. }) {
        clean_edges(l, flow);
    }
    match &mut l.diagram {
        Data::Sankey(s) => {
            let widths: std::collections::HashMap<String, f32> = l.nodes.iter().map(|(id, n)| (id.clone(), n.label.width)).collect();
            sankey_space(s, &widths);
            (l.width, l.height) = (s.width, s.height);
        }
        Data::Journey(j) => {
            journey_row(j);
            l.height = j.height;
        }
        Data::C4(c) => {
            c4_space(c, own_c4_offsets);
            (l.width, l.height) = (c.viewbox_width, c.viewbox_height);
        }
        _ => {}
    }
    let ink = &opts.theme.primary_text_color;
    l.nodes.values_mut().map(|n| &mut n.style).chain(l.subgraphs.iter_mut().map(|s| &mut s.style)).for_each(|s| readable_words(s, ink));
}

/// Entity boxes only as tall as their rows (the renderer leaves about two blank ones).
fn er_heights(l: &mut mermaid_rs_renderer::Layout, opts: &mermaid_rs_renderer::RenderOptions) {
    let size = opts.theme.font_size;
    let line = size * opts.layout.label_line_height;
    for n in l.nodes.values_mut() {
        let rows = n.label.lines.iter().skip(1).filter(|s| !s.trim().is_empty() && s.trim() != "---").count();
        if rows > 0 {
            n.height = n.height.min((line + size * 0.6).max(line + 6.0) + rows as f32 * line + 2.0);
        }
    }
}

/// Kanban: cards start under the column's title (they cut its lower half) and fill the column.
fn kanban_cards(l: &mut mermaid_rs_renderer::Layout) {
    for s in &mut l.subgraphs {
        let top = s.nodes.iter().filter_map(|id| l.nodes.get(id)).map(|n| n.y).fold(f32::INFINITY, f32::min);
        if !top.is_finite() || s.label.trim().is_empty() {
            continue;
        }
        let d = (s.y + s.label_block.height + 20.0 - top).max(0.0);
        for id in &s.nodes {
            if let Some(n) = l.nodes.get_mut(id) {
                n.y += d;
                (n.x, n.width) = (s.x + 8.0, (s.width - 16.0).max(n.width));
            }
        }
        s.height += d;
    }
    l.height = l.subgraphs.iter().map(|s| s.y + s.height + 8.0).chain(l.nodes.values().map(|n| n.y + n.height + 8.0)).fold(l.height, f32::max);
}

/// Blocks fill their grid cells, like Mermaid's own: every column is as wide as its widest block
/// and a `:2` block spans two.
fn block_cells(l: &mut mermaid_rs_renderer::Layout, b: &mermaid_rs_renderer::ir::BlockDiagram) {
    const GAP: f32 = 10.0;
    let cols = b.columns.filter(|c| *c > 0).unwrap_or(b.nodes.len()).clamp(1, 200);
    let mut cells: Vec<(usize, usize, usize, String)> = vec![];
    let (mut row, mut col) = (0, 0);
    for n in &b.nodes {
        let span = n.span.clamp(1, cols);
        if col + span > cols {
            (row, col) = (row + 1, 0);
        }
        if !n.is_space && l.nodes.contains_key(&n.id) {
            cells.push((row, col, span, n.id.clone()));
        }
        col += span;
    }
    // Blocks inside groups are placed by the renderer: leave such a grid alone.
    if cells.is_empty() || !l.subgraphs.is_empty() || cells.len() < l.nodes.len() {
        return;
    }
    let (mut w, mut h) = (vec![0.0f32; cols], vec![0.0f32; row + 1]);
    for (r, c, span, id) in &cells {
        let n = &l.nodes[id];
        h[*r] = h[*r].max(n.height);
        let each = (n.width - GAP * (*span as f32 - 1.0)) / *span as f32;
        w[*c..c + span].iter_mut().for_each(|w| *w = w.max(each));
    }
    let start = |v: &[f32], i: usize| 8.0 + v[..i].iter().sum::<f32>() + GAP * i as f32;
    for (r, c, span, id) in &cells {
        if let Some(n) = l.nodes.get_mut(id) {
            (n.x, n.y) = (start(&w, *c), start(&h, *r));
            n.width = w[*c..c + span].iter().sum::<f32>() + GAP * (*span as f32 - 1.0);
            n.height = h[*r];
        }
    }
    l.width = start(&w, cols) - GAP + 8.0;
    l.height = start(&h, h.len()) - GAP + 8.0;
}

/// Sankey: room between the boxes of a column and for a name beside each one.
fn sankey_space(s: &mut mermaid_rs_renderer::layout::SankeyLayout, label_w: &std::collections::HashMap<String, f32>) {
    let ranks = s.nodes.iter().map(|n| n.rank).max().map_or(0, |r| r + 1);
    if ranks == 0 {
        return;
    }
    let mut x = 8.0;
    for r in 0..ranks {
        let w = s.nodes.iter().filter(|n| n.rank == r).filter_map(|n| label_w.get(&n.id)).fold(40.0f32, |a, b| a.max(*b));
        for n in s.nodes.iter_mut().filter(|n| n.rank == r) {
            n.x = x;
        }
        x += s.node_width + if r + 1 < ranks { (w + 70.0).max(170.0) } else { w + 16.0 };
    }
    let index: std::collections::HashMap<String, usize> = s.nodes.iter().enumerate().map(|(i, n)| (n.id.clone(), i)).collect();
    let ends: Vec<(usize, usize)> = s.links.iter().map(|k| (index.get(&k.source).copied().unwrap_or(0), index.get(&k.target).copied().unwrap_or(0))).collect();
    let mut bottom = 0.0f32;
    for r in 0..ranks {
        // Each box sits level with what flows into it, then is pushed clear of the one above.
        let mut col: Vec<(f32, usize)> = (0..s.nodes.len())
            .filter(|i| s.nodes[*i].rank == r)
            .map(|i| {
                let (mut sum, mut w) = (0.0, 0.0);
                for (k, e) in s.links.iter().zip(&ends).filter(|(_, e)| e.1 == i && s.nodes[e.0].rank < r) {
                    let out: f32 = s.links.iter().zip(&ends).take_while(|(x, _)| !std::ptr::eq(*x, k)).filter(|(_, x)| x.0 == e.0).map(|(x, _)| x.thickness).sum();
                    sum += (s.nodes[e.0].y + out + k.thickness / 2.0) * k.thickness;
                    w += k.thickness;
                }
                (if w > 0.0 { sum / w } else { s.nodes[i].y + s.nodes[i].height / 2.0 }, i)
            })
            .collect();
        col.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let mut free = 8.0f32;
        for (mid, i) in col {
            let n = &mut s.nodes[i];
            // A thin box still has two lines of text beside it.
            let extra = ((36.0 - n.height) / 2.0).max(0.0);
            n.y = (mid - n.height / 2.0).max(free + extra);
            free = n.y + n.height + extra + 14.0;
            bottom = bottom.max(n.y + n.height + extra);
        }
    }
    // Links leave and arrive in the order of the boxes they join, so they do not cross at a box.
    for out in [true, false] {
        for i in 0..s.nodes.len() {
            let mut ks: Vec<usize> = (0..s.links.len()).filter(|k| (if out { ends[*k].0 } else { ends[*k].1 }) == i).collect();
            ks.sort_by(|a, b| {
                let y = |k: &usize| s.nodes[if out { ends[*k].1 } else { ends[*k].0 }].y;
                y(a).total_cmp(&y(b)).then(a.cmp(b))
            });
            let mut y = s.nodes[i].y;
            for k in ks {
                let half = s.links[k].thickness / 2.0;
                let at = (s.nodes[i].x + if out { s.node_width } else { 0.0 }, y + half);
                *(if out { &mut s.links[k].start } else { &mut s.links[k].end }) = at;
                y += 2.0 * half;
            }
        }
    }
    s.width = x;
    s.height = bottom + 8.0;
}

/// C4: gaps wide enough for the text of a relation, that text above its line, and no empty band
/// around the shapes.
fn c4_space(c: &mut mermaid_rs_renderer::layout::C4Layout, own_offsets: bool) {
    let text = |r: &mermaid_rs_renderer::layout::C4RelLayout| r.label.width.max(r.techn.as_ref().map_or(0.0, |t| t.width));
    for i in 0..c.rels.len() {
        let r = &c.rels[i];
        let (a, b) = (r.start.0.min(r.end.0), r.start.0.max(r.end.0));
        let need = text(r) + 24.0;
        if (r.end.1 - r.start.1).abs() > (b - a) || b - a >= need || b - a < 8.0 {
            continue;
        }
        let (cut, d) = ((a + b) / 2.0, need - (b - a));
        if c.shapes.iter().any(|s| s.x < cut && s.x + s.width > cut) {
            continue;
        }
        let m = |v: f32| if v > cut { v + d } else { v };
        for s in &mut c.shapes {
            s.x = m(s.x);
        }
        for s in &mut c.boundaries {
            let end = m(s.x + s.width);
            s.x = m(s.x);
            s.width = end - s.x;
        }
        for r in &mut c.rels {
            r.start.0 = m(r.start.0);
            r.end.0 = m(r.end.0);
            r.waypoints.iter_mut().for_each(|p| p.0 = m(p.0));
        }
    }
    let mut page = egui::Rect::NOTHING;
    for r in &mut c.rels {
        let lines = r.label.lines.len().max(1) as f32;
        let techn = r.techn.as_ref().map_or(0.0, |t| 17.0 * t.lines.len() as f32);
        if !own_offsets && r.waypoints.len() <= 2 {
            if (r.end.1 - r.start.1).abs() <= (r.end.0 - r.start.0).abs() {
                let slope = (r.end.1 - r.start.1).abs() / 2.0;
                (r.offset_x, r.offset_y) = (0.0, -(lines * 6.0 + 8.0 + techn + slope));
            } else {
                // Beside an upright line.
                (r.offset_x, r.offset_y) = (text(r) / 2.0 + 10.0, 0.0);
            }
        }
        let mid = egui::pos2((r.start.0 + r.end.0) / 2.0 + r.offset_x, (r.start.1 + r.end.1) / 2.0 + r.offset_y);
        let w = text(r) / 2.0 + 4.0;
        page = page.union(egui::Rect::from_min_max(mid - egui::vec2(w, lines * 6.0 + 4.0), mid + egui::vec2(w, lines * 6.0 + 4.0 + techn)));
        for p in r.waypoints.iter().chain([&r.start, &r.end]) {
            page.extend_with(egui::pos2(p.0, p.1));
        }
    }
    for s in &c.shapes {
        page = page.union(bx(s.x, s.y, s.width, s.height));
    }
    for s in &c.boundaries {
        page = page.union(bx(s.x, s.y, s.width, s.height));
    }
    if page.is_finite() && !page.is_negative() {
        let page = page.expand(16.0);
        (c.viewbox_x, c.viewbox_y, c.viewbox_width, c.viewbox_height) = (page.min.x, page.min.y, page.width(), page.height());
    }
}

/// Crow's feet drawn at the boxes of an ER relation: the renderer draws them pointing the wrong
/// way, their "many" half hidden under the box. Takes the marks off the layout, returns SVG.
fn er_ends(l: &mut mermaid_rs_renderer::Layout, theme: &mermaid_rs_renderer::Theme) -> String {
    use mermaid_rs_renderer::ir::EdgeDecoration as D;
    let mut out = String::new();
    if l.kind != mermaid_rs_renderer::ir::DiagramKind::Er {
        return out;
    }
    for e in &mut l.edges {
        let (start, end) = (e.start_decoration.take(), e.end_decoration.take());
        let n = e.points.len();
        if n < 2 {
            continue;
        }
        for (deco, p, q) in [(start, e.points[0], e.points[1]), (end, e.points[n - 1], e.points[n - 2])] {
            // x runs from the box outwards.
            let bar = |x: i32| format!("M {x} -6 L {x} 6 ");
            let (path, circle) = match deco {
                Some(D::CrowsFootOne) => (bar(7) + &bar(12), None),
                Some(D::CrowsFootZeroOne) => (bar(7), Some(15)),
                Some(D::CrowsFootMany) => ("M 11 0 L 0 -6 M 11 0 L 0 6 ".to_string() + &bar(14), None),
                Some(D::CrowsFootZeroMany) => ("M 11 0 L 0 -6 M 11 0 L 0 6 ".to_string(), Some(15)),
                _ => continue,
            };
            let turn = (q.1 - p.1).atan2(q.0 - p.0).to_degrees();
            let circle = circle.map_or(String::new(), |x| format!("<circle cx=\"{x}\" cy=\"0\" r=\"4\" fill=\"{}\"/>", theme.background));
            out += &format!("<g class=\"er-end\" transform=\"translate({:.2} {:.2}) rotate({turn:.2})\" fill=\"none\" stroke=\"{}\" stroke-width=\"1.2\" stroke-linecap=\"round\"><path d=\"{}\"/>{circle}</g>", p.0, p.1, theme.line_color, path.trim_end());
        }
    }
    out
}

/// Widens the SVG's page by (left, top, right, bottom), paints it with `bg` and puts `inner` first.
fn grow(svg: &str, by: [f32; 4], bg: &str, inner: &str) -> Option<String> {
    let start = svg.find("<svg")?;
    let end = start + svg[start..].find('>')?;
    let tag = &svg[start..end];
    let attr = |name: &str| -> Option<&str> {
        let k = format!(" {name}=\"");
        let i = tag.find(&k)? + k.len();
        Some(&tag[i..i + tag[i..].find('"')?])
    };
    let num = |name: &str| attr(name).and_then(|v| v.trim_end_matches("px").parse::<f32>().ok());
    let [x, y, w, h] = view_box(svg)?;
    let (nx, ny, nw, nh) = (x - by[0], y - by[1], w + by[0] + by[2], h + by[1] + by[3]);
    let mut out = tag.to_string();
    let set = |out: &mut String, name: &str, old: &str, new: String| *out = out.replace(&format!(" {name}=\"{old}\""), &format!(" {name}=\"{new}\""));
    if let Some(v) = attr("viewBox") {
        set(&mut out, "viewBox", v, format!("{nx} {ny} {nw} {nh}"));
    } else {
        out += &format!(" viewBox=\"{nx} {ny} {nw} {nh}\"");
    }
    if let (Some(v), Some(n)) = (attr("width"), num("width")) {
        set(&mut out, "width", v, format!("{}", n + by[0] + by[2]));
    }
    if let (Some(v), Some(n)) = (attr("height"), num("height")) {
        set(&mut out, "height", v, format!("{}", n + by[1] + by[3]));
    }
    if let Some(i) = out.find("max-width: ") {
        let j = i + 11 + out[i + 11..].find("px").unwrap_or(0);
        out.replace_range(i + 11..j, &format!("{nw:.3}"));
    }
    Some(format!("{}{out}><rect x=\"{nx}\" y=\"{ny}\" width=\"{nw}\" height=\"{nh}\" fill=\"{bg}\"/>{inner}{}", &svg[..start], &svg[end + 1..]))
}

/// The page of an SVG: (x, y, width, height).
fn view_box(svg: &str) -> Option<[f32; 4]> {
    let start = svg.find("<svg")?;
    let tag = &svg[start..start + svg[start..].find('>')?];
    let attr = |name: &str| -> Option<&str> {
        let k = format!(" {name}=\"");
        let i = tag.find(&k)? + k.len();
        Some(&tag[i..i + tag[i..].find('"')?])
    };
    let vb: Vec<f32> = attr("viewBox").map(|v| v.split([' ', ',']).filter_map(|n| n.parse().ok()).collect()).unwrap_or_default();
    let num = |name: &str| attr(name).and_then(|v| v.trim_end_matches("px").parse::<f32>().ok());
    match vb[..] {
        [x, y, w, h] => Some([x, y, w, h]),
        _ => Some([0.0, 0.0, num("width")?, num("height")?]),
    }
}

/// The regex of one fixed pattern, compiled once.
fn re_once(cell: &'static OnceLock<regex::Regex>, pat: &str) -> &'static regex::Regex {
    cell.get_or_init(|| regex::Regex::new(pat).unwrap())
}

/// What the layout has no field for, fixed in the SVG text.
fn mend_svg(kind: mermaid_rs_renderer::ir::DiagramKind, svg: String, l: &mermaid_rs_renderer::Layout, theme: &mermaid_rs_renderer::Theme, ends: &str) -> String {
    use mermaid_rs_renderer::ir::DiagramKind as K;
    let num = |c: &regex::Captures, i: usize| c[i].parse::<f32>().unwrap_or(0.0);
    match kind {
        K::Flowchart | K::State | K::Class | K::Er | K::Requirement | K::Block => {
            // The plate behind a label on a line: solid, or the line shows through the text.
            static PLATE: OnceLock<regex::Regex> = OnceLock::new();
            let re = re_once(&PLATE, r#"(<rect data-edge-id="[^"]*" data-label-kind="center" [^>]*? fill-opacity=")(0\.\d+)""#);
            let mut svg = re.replace_all(&svg, |c: &regex::Captures| if num(c, 2) > 0.0 { format!("{}1\"", &c[1]) } else { c[0].to_string() }).into_owned();
            if kind == K::Requirement {
                // Its box text is drawn half a line too high, on the box's edges.
                svg = drop_start_text(&svg, 11.0);
            }
            if kind == K::Class {
                // The line showed through the hollow diamond at its end.
                svg = svg.replace("points=\"0,0 9,6 18,0 9,-6\" fill=\"none\"", &format!("points=\"0,0 9,6 18,0 9,-6\" fill=\"{}\"", theme.background));
            }
            if !ends.is_empty() {
                if let Some(i) = svg.rfind("</svg>") {
                    svg.insert_str(i, ends);
                }
            }
            svg
        }
        K::Timeline => match svg.rfind("</svg>") {
            Some(i) => format!("{}{ends}{}", &svg[..i], &svg[i..]),
            None => svg,
        },
        K::Pie => {
            // Legend text: level with its colored square, and a little away from it.
            static KEY: OnceLock<regex::Regex> = OnceLock::new();
            let svg = drop_start_text(&svg, theme.pie_legend_text_size * 0.35);
            let re = re_once(&KEY, r#"<text x="([\d.]+)"( y="[^"]*" text-anchor="start"[^>]*><tspan x=")[\d.]+""#);
            let out = re.replace_all(&svg, |c: &regex::Captures| format!("<text x=\"{0:.2}\"{1}{0:.2}\"", num(c, 1) + 5.0, &c[2])).into_owned();
            grow(&out, [0.0, 0.0, 8.0, 0.0], &theme.background, "").unwrap_or(out)
        }
        K::Journey => {
            // Scores: dark words, as their circles are light on every page.
            static SCORE: OnceLock<regex::Regex> = OnceLock::new();
            let re = re_once(&SCORE, r#"(<circle [^>]*/><text [^>]* text-anchor="middle"[^>]* fill=")[^"]*(">\d+</text>)"#);
            re.replace_all(&svg, "${1}#111827${2}").into_owned()
        }
        K::Sequence => {
            // Message numbers of two digits ran over their circle.
            static NUMBER: OnceLock<regex::Regex> = OnceLock::new();
            let re = re_once(&NUMBER, r#"(<circle cx="[^"]*" cy=")([-\d.]+)(" r=")[\d.]+("[^>]*/><text x="[^"]*" y=")[-\d.]+(" text-anchor="middle"[^>]* font-size=")[\d.]+("[^>]*>)(\d+)</text>"#);
            re.replace_all(&svg, |c: &regex::Captures| {
                let (size, y) = (if c[7].len() > 2 { 9.0 } else { 11.0 }, num(c, 2));
                format!("{}{y:.2}{}9.00{}{:.2}{}{size}{}{}</text>", &c[1], &c[3], &c[4], y + size * 0.36, &c[5], &c[6], &c[7])
            }).into_owned()
        }
        K::Radar => {
            // Axis names outside the circle, not across the end of their axis.
            static AXIS: OnceLock<regex::Regex> = OnceLock::new();
            let re = re_once(&AXIS, r#"<text x="(-?[\d.]+)" (y="-?[\d.]+") text-anchor="(end|start)" (dominant-baseline="middle"[^>]*>)([^<]*)"#);
            let mut over = 0.0f32;
            let out = re.replace_all(&svg, |c: &regex::Captures| {
                let right = &c[3] == "end";
                let x = num(c, 1) + if right { 6.0 } else { -6.0 };
                over = over.max(x.abs() + c[5].chars().count() as f32 * 7.0 + 12.0);
                format!("<text x=\"{x:.3}\" {} text-anchor=\"{}\" {}{}", &c[2], if right { "start" } else { "end" }, &c[4], &c[5])
            });
            let out = out.into_owned();
            let d = view_box(&out).map_or(0.0, |v| (over - v[2] / 2.0).max(0.0));
            if d > 0.0 { grow(&out, [d, 0.0, d, 0.0], &theme.background, "").unwrap_or(out) } else { out }
        }
        K::Architecture => {
            // A line runs down through a service's name: a page-colored rim keeps it readable.
            static NAME: OnceLock<regex::Regex> = OnceLock::new();
            let re = re_once(&NAME, r#"(<text x="[^"]*" y="[^"]*" text-anchor="middle") "#);
            re.replace_all(&svg, |c: &regex::Captures| format!("{} paint-order=\"stroke\" stroke=\"{}\" stroke-width=\"6\" stroke-linejoin=\"round\" ", &c[1], theme.background)).into_owned()
        }
        K::Sankey => sankey_labels(svg, l, theme),
        _ => svg,
    }
}

/// Moves the left-aligned text of an SVG down by `dy`.
fn drop_start_text(svg: &str, dy: f32) -> String {
    static START: OnceLock<regex::Regex> = OnceLock::new();
    let re = re_once(&START, r#"(<text x="[^"]*" y=")(-?[\d.]+)(" text-anchor="start")"#);
    re.replace_all(svg, |c: &regex::Captures| format!("{}{:.2}{}", &c[1], c[2].parse::<f32>().unwrap_or(0.0) + dy, &c[3])).into_owned()
}

/// Sankey names to the right of their boxes and over the links: the renderer stacks a column's
/// names away from their boxes, under the links' tint.
fn sankey_labels(svg: String, l: &mermaid_rs_renderer::Layout, theme: &mermaid_rs_renderer::Theme) -> String {
    let mermaid_rs_renderer::layout::DiagramData::Sankey(s) = &l.diagram else { return svg };
    let Some(a) = svg.find("<g class=\"node-labels\"") else { return svg };
    let Some(b) = svg[a..].find("</g>").map(|b| a + b + 4) else { return svg };
    let esc = |t: &str| t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let mut names = format!("<g class=\"node-labels\" font-family=\"Segoe UI, sans-serif\" font-size=\"14\" fill=\"{}\">", theme.primary_text_color);
    for n in &s.nodes {
        let value = format!("{:.2}", n.total);
        let value = value.trim_end_matches('0').trim_end_matches('.');
        let (x, y) = (n.x + s.node_width + 7.0, n.y + n.height / 2.0);
        names += &format!("<text x=\"{x:.2}\" y=\"{:.2}\">{}</text><text x=\"{x:.2}\" y=\"{:.2}\" fill-opacity=\"0.75\">{value}</text>", y - 3.0, esc(&n.label), y + 14.0);
    }
    names += "</g>";
    let mut out = format!("{}{}", &svg[..a], &svg[b..]);
    if let Some(i) = out.rfind("</svg>") {
        out.insert_str(i, &names);
    }
    // "multiply" turns the links black on a dark page.
    out.replace("mix-blend-mode: multiply;", "")
}

/// A bracket, quote or block opened and never closed: where (0-based line and char column), what
/// opened it, what closes it, and where the closing text goes (line, char column).
#[derive(Debug, PartialEq)]
struct Unclosed {
    line: usize,
    col: usize,
    open: String,
    close: &'static str,
    at: (usize, usize),
}

/// Where `find` first stands in `s` outside "quotes"; a quote left open hides nothing.
fn find_unquoted(s: &str, find: char) -> Option<usize> {
    let mut quote = false;
    s.char_indices().find(|(_, c)| {
        quote ^= *c == '"';
        !quote && *c == find
    }).map(|x| x.0).or_else(|| if quote { s.find(find) } else { None })
}

/// The first shape bracket, quote or `|label|` of a flowchart that is not closed on its line. The
/// renderer drew `B{Ok?` as a box named "B{Ok?", away from the real node B; Mermaid calls it an error.
fn flow_unclosed(src: &str) -> Option<Unclosed> {
    // Longest opener first.
    const SHAPES: [(&str, &str); 7] = [("(((", ")))"), ("((", "))"), ("([", "])"), ("[[", "]]"), ("{{", "}}"), ("[(", ")]"), ("[", "]")];
    static SKIP: OnceLock<regex::Regex> = OnceLock::new();
    static TEXT: OnceLock<regex::Regex> = OnceLock::new();
    static NEXT: OnceLock<regex::Regex> = OnceLock::new();
    let skip = SKIP.get_or_init(|| regex::Regex::new(r"^\s*(?:%%|style\s|classDef\s|class\s|linkStyle\s|click\s|direction\s|accTitle|accDescr|end\s*;?\s*$)").unwrap());
    // `A -- text -->`: an opened arrow, then its words.
    let words = TEXT.get_or_init(|| regex::Regex::new(r"(?:(?:^|[^-<ox])--|(?:^|[^=<ox])==|-\.)\s+[^\s>-]").unwrap());
    let arrow = NEXT.get_or_init(|| regex::Regex::new(r"\s*(?:<?--|<?==|<?-\.|&|;)").unwrap());
    let mut block = false;
    for (n, line) in src.split('\n').enumerate() {
        // `accDescr { … }` holds plain text over several lines.
        if block || (line.trim_start().starts_with("accDescr") && line.contains('{')) {
            block = !line.contains('}');
            continue;
        }
        if skip.is_match(line) {
            continue;
        }
        let line = line.split(" %%").next().unwrap_or(line);
        let group = line.trim_start().starts_with("subgraph");
        let slip = |at: usize, open: &str, close: &'static str| {
            // The closing text goes before the next arrow, else at the end of the line.
            let from = at + open.len();
            let end = arrow.find(&line[from..]).map_or(line.trim_end().len(), |m| from + m.start()).max(from);
            let chars = |b: usize| line[..b].chars().count();
            Some(Unclosed { line: n, col: chars(at), open: open.to_string(), close, at: (n, chars(end)) })
        };
        let (mut i, mut last) = (0, 0);
        while i < line.len() {
            let rest = &line[i..];
            let c = rest.chars().next().unwrap_or(' ');
            let w = c.len_utf8();
            if c == '|' {
                match find_unquoted(&rest[1..], '|') {
                    Some(j) => i += j + 2,
                    None => return slip(i, "|", "|"),
                }
                last = i;
                continue;
            }
            // Quoted words (an arrow's, a group's name, `label: "…"`) hold any character.
            if c == '"' {
                i += rest[1..].find('"').map_or(w, |j| j + 2);
                continue;
            }
            let prev = line[..i].chars().next_back();
            let after_id = prev.is_some_and(|p| p.is_alphanumeric() || p == '_') || (group && prev == Some(' '));
            if !matches!(c, '[' | '(' | '{') || !after_id {
                i += w;
                continue;
            }
            // Brackets in the words on an arrow are only words.
            if let Some(m) = words.find_iter(&line[last..i]).last() {
                // After the arrow's opening two signs; the character before them, of any length, may be in the match.
                let t = line[last + m.start()..i].trim_start_matches(|c| c != '-' && c != '=').get(2..).unwrap_or("");
                if !["-->", "---", "==>", "===", ".->", ".-", "--x", "--o"].iter().any(|a| t.contains(a)) {
                    i += w;
                    continue;
                }
            }
            let (open, close) = SHAPES.iter().copied().find(|s| rest.starts_with(s.0)).unwrap_or(if c == '(' { ("(", ")") } else { ("{", "}") });
            let body = i + open.len();
            let lead = line[body..].len() - line[body..].trim_start_matches([' ', '/', '\\']).len();
            let quoted = body + lead;
            let text = if line[quoted..].starts_with('"') {
                match line[quoted + 1..].find('"') {
                    Some(j) => quoted + 1 + j + 1,
                    None => return slip(quoted, "\"", "\""),
                }
            } else {
                body
            };
            let Some(j) = line[text..].find(close).map(|j| j + close.len()).or_else(|| (open == "[(").then(|| line[text..].find(']').map(|j| j + 1)).flatten()) else { return slip(i, open, close) };
            i = text + j;
            last = i;
        }
    }
    None
}

/// A `{` that opens a class, a state, an entity… and is never closed: everything after it was
/// silently taken as its body.
fn brace_unclosed(src: &str) -> Option<Unclosed> {
    let mut open: Vec<(usize, usize)> = vec![];
    let lines: Vec<&str> = src.split('\n').collect();
    for (n, l) in lines.iter().enumerate() {
        let t = l.trim();
        if t.starts_with("%%") {
            continue;
        }
        if t.starts_with('}') {
            open.pop();
        }
        if t.ends_with('{') {
            open.push((n, l.trim_end().chars().count() - 1));
        }
    }
    let (line, col) = open.pop()?;
    let last = lines.iter().rposition(|l| !l.trim().is_empty())?;
    Some(Unclosed { line, col, open: "{".into(), close: "}", at: (last, lines[last].trim_end().chars().count()) })
}

/// The unclosed bracket of a prepared text, for the types that have some.
fn unclosed(src: &str) -> Option<Unclosed> {
    match kind_of(src).map(|k| k.0) {
        Some("Flowchart") => flow_unclosed(src),
        Some("Class" | "State" | "ER" | "Requirement") => brace_unclosed(src),
        _ => None,
    }
}

/// A one-click repair of a missing closing bracket, quote or `end`: (what is added, the text with it).
/// It runs on the window's thread: a panic on odd text means no repair, not the end of the app.
fn quick_fix(code: &str) -> Option<(&'static str, String)> {
    std::panic::catch_unwind(|| close_open(code)).ok().flatten()
}

fn close_open(code: &str) -> Option<(&'static str, String)> {
    let src = prepare(code);
    let mut lines: Vec<String> = code.split('\n').map(str::to_string).collect();
    let cr = if lines.first().is_some_and(|l| l.ends_with('\r')) { "\r" } else { "" };
    if let Some(u) = unclosed(&src) {
        let l = lines.get_mut(u.at.0)?;
        if l.chars().count() < u.at.1 {
            return None;
        }
        let at = l.char_indices().nth(u.at.1).map_or(l.len(), |c| c.0);
        // A block closes on a line of its own.
        let block = u.at.0 != u.line || l.trim_end().ends_with('{');
        l.insert_str(at, &if block { format!("{cr}\n}}") } else { u.close.to_string() });
        return Some((u.close, lines.join("\n")));
    }
    if let Err(mermaid_rs_renderer::ParseError::UnclosedSubgraph { opened_at }) = mermaid_rs_renderer::validator::validate(&src) {
        let open = lines.get((opened_at as usize).checked_sub(1)?)?;
        let indent: String = open.chars().take_while(|c| c.is_whitespace() && *c != '\r').collect();
        // Before a Markdown fence that closes the diagram, else after the last line.
        let last = src.split('\n').collect::<Vec<_>>().iter().rposition(|l| !l.trim().is_empty())?;
        lines.insert((last + 1).min(lines.len()), format!("{indent}end{cr}"));
        return Some(("end", lines.join("\n")));
    }
    None
}

/// An error of the renderer's own checks in the user's language, starting with its place.
fn check_error(src: &str, e: &mermaid_rs_renderer::ParseError) -> String {
    use mermaid_rs_renderer::ParseError as P;
    match e {
        P::UnclosedSubgraph { opened_at: n } => {
            let word = src.lines().nth(*n as usize - 1).and_then(|l| l.split_whitespace().next()).unwrap_or("subgraph");
            crate::i18n::tf(format!("Dòng {n}: khối {word} mở ở đây chưa có end đóng lại"))
        }
        P::UnexpectedToken { line, col, found, .. } if found == "end" => crate::i18n::tf(format!("Dòng {line}, cột {col}: thừa end, không có khối nào đang mở")),
        P::UnexpectedToken { line, col, found, .. } if found == "\"" => crate::i18n::tf(format!("Dòng {line}, cột {col}: thiếu dấu ngoặc kép đóng")),
        P::UnexpectedToken { line, col, found, .. } => crate::i18n::tf(format!("Dòng {line}, cột {col}: thiếu nút đứng trước mũi tên {found}")),
        P::InvalidDirective { line, col, reason, .. } => crate::i18n::tf(format!("Dòng {line}, cột {col}: chỉ thị init không đọc được ({reason})")),
        e => e.to_string(),
    }
}

/// An error without its "Dòng 2, cột 16: " start, for places that show the line beside it.
fn error_text(e: &str) -> &str {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"^(?:Dòng|Line) \d+(?:, (?:cột|column) \d+)?: ").unwrap());
    re.find(e).map_or(e, |m| &e[m.end()..])
}

/// What the renderer misreads in a sequence diagram, read from the text itself.
#[derive(Default)]
struct Sequence {
    /// The text with arrows it does not know (`-)`, `-x`, `<<->>`) as plain ones; it dropped such
    /// messages without a word.
    src: String,
    /// Messages (by number from 0) that end in a cross, or point both ways.
    cross: Vec<usize>,
    both: Vec<usize>,
    /// In the order of the text: None for `activate X` / `deactivate X`, Some(message) for a `+` or
    /// `-` on an arrow.
    marks: Vec<Option<usize>>,
    /// Notes before each block's first line and before its `end`, in the order the blocks close.
    frames: Vec<(usize, usize)>,
    /// The first line that is no sequence diagram line (0-based).
    bad: Option<usize>,
}

fn read_sequence(src: &str) -> Sequence {
    const ARROWS: [&str; 16] = ["-->>+", "->>+", "-->+", "->+", "-->>-", "->>-", "-->-", "->-", "<--+", "<-+", "<--", "<-", "-->>", "->>", "-->", "->"];
    static ODD: OnceLock<regex::Regex> = OnceLock::new();
    let odd = ODD.get_or_init(|| regex::Regex::new(r"^(.*?[^\s-])\s*(--?)([x)])\s*([+-]?)\s*([^\s:+-].*)$").unwrap());
    let mut s = Sequence::default();
    let (mut n, mut notes, mut text) = (0, 0, false);
    // Open blocks; None is a `box`, which is no frame.
    let mut open: Vec<Option<usize>> = vec![];
    let mut out: Vec<String> = vec![];
    for (i, raw) in src.split('\n').enumerate() {
        let t = raw.trim();
        let low = t.to_lowercase();
        let word = low.split([' ', '\t', ':', ';', '{']).next().unwrap_or("");
        let mut line = raw.to_string();
        if text {
            text = !t.contains('}');
            line.clear();
        } else if t.is_empty() || t.starts_with("%%") || word == "sequencediagram" {
        } else if word == "accdescr" && t.contains('{') {
            text = !t.contains('}');
            line.clear();
        } else {
            match word {
                "participant" | "actor" | "autonumber" | "title" | "acctitle" | "accdescr" | "link" | "links" | "properties" | "details" | "else" | "and" | "option" if !low[word.len()..].trim_start().starts_with(['-', '<']) => {}
                // Drawn from the top on; the renderer knows neither word.
                "create" => line = t["create".len()..].trim().to_string(),
                "destroy" => line.clear(),
                "note" if t.contains(':') => notes += 1,
                "activate" | "deactivate" => s.marks.push(None),
                "box" => open.push(None),
                "alt" | "opt" | "loop" | "par" | "par_over" | "rect" | "critical" | "break" => open.push(Some(notes)),
                "end" => {
                    if let Some(Some(a)) = open.pop() {
                        s.frames.push((a, notes));
                    }
                }
                _ => {
                    let cut = t.find(':').unwrap_or(t.len());
                    let (head, label) = t.split_at(cut);
                    let mut head = head.to_string();
                    if head.contains("<<-") {
                        head = head.replacen("<<-", "-", 1);
                        s.both.push(n);
                    } else if !head.contains("->") && !head.contains("<-") {
                        if let Some(c) = odd.captures(&head).filter(|c| c[1].trim() != "") {
                            if &c[3] == "x" {
                                s.cross.push(n);
                            }
                            head = format!("{}{}>>{}{}", &c[1], &c[2], &c[4], &c[5]);
                        }
                    }
                    let found = ARROWS.iter().find_map(|a| head.find(a).filter(|p| !head[..*p].trim().is_empty() && !head[p + a.len()..].trim().is_empty()).map(|_| *a));
                    match found {
                        Some(a) => {
                            if a.ends_with(['+', '-']) && a != "<--" && a != "<-" {
                                s.marks.push(Some(n));
                            }
                            n += 1;
                            line = format!("{head}{label}");
                        }
                        None if s.bad.is_none() => s.bad = Some(i),
                        None => {}
                    }
                }
            }
        }
        out.push(line);
    }
    s.src = out.join("\n");
    s
}

/// Before the layout: `A-->>-B` ends A's bar (the renderer ended B's), and the heads of `-x`, `<<->>`.
fn sequence_marks(graph: &mut mermaid_rs_renderer::Graph, s: &Sequence) {
    use mermaid_rs_renderer::ir::{EdgeDecoration, SequenceActivationKind as A};
    if s.marks.len() == graph.sequence_activations.len() {
        for (a, m) in graph.sequence_activations.iter_mut().zip(&s.marks) {
            if let Some(e) = m.filter(|_| a.kind == A::Deactivate).and_then(|m| graph.edges.get(m)) {
                a.participant = e.from.clone();
            }
        }
    }
    for i in &s.cross {
        if let Some(e) = graph.edges.get_mut(*i) {
            (e.arrow_end, e.end_decoration) = (false, Some(EdgeDecoration::Cross));
        }
    }
    for i in &s.both {
        if let Some(e) = graph.edges.get_mut(*i) {
            e.arrow_start = true;
        }
    }
}

/// After the layout: a block starts under a note written before it (the renderer put that note
/// inside), and is wide enough for its own title.
fn sequence_frames(l: &mut mermaid_rs_renderer::Layout, graph: &mermaid_rs_renderer::Graph, s: &Sequence, theme: &mermaid_rs_renderer::Theme) -> String {
    let font = theme.font_size.max(16.0);
    // Colours picked for a white page stay under light words on a dark one.
    let faint = if hex(&theme.background).is_some_and(|c| c[..3].iter().map(|v| *v as u32).sum::<u32>() < 384) { " fill-opacity=\"0.22\"" } else { "" };
    let mut fills = String::new();
    let ys: Vec<f32> = l.edges.iter().map(|e| e.points.first().map_or(0.0, |p| p.1)).collect();
    // How far a message to oneself reaches to the right, with its words.
    let reach: Vec<Option<f32>> = l.edges.iter().map(|e| (e.from == e.to).then(|| e.points.iter().map(|p| p.0).fold(0.0, f32::max).max(e.label_anchor.zip(e.label.as_ref()).map_or(0.0, |(a, t)| a.0 + t.width / 2.0)) + 10.0)).collect();
    let mermaid_rs_renderer::layout::DiagramData::Sequence(q) = &mut l.diagram else { return fills };
    if s.frames.len() != graph.sequence_frames.len() || q.notes.len() != graph.sequence_notes.len() {
        return fills;
    }
    // The renderer's own order: outer blocks first; it leaves out empty ones.
    let mut order: Vec<_> = graph.sequence_frames.iter().zip(&s.frames).collect();
    order.sort_by(|a, b| a.0.start_idx.cmp(&b.0.start_idx).then(b.0.end_idx.cmp(&a.0.end_idx)));
    order.retain(|(f, _)| f.start_idx < f.end_idx && f.start_idx < ys.len());
    if order.len() != q.frames.len() {
        return fills;
    }
    // `rect rgb(…)` is a coloured ground, not a titled frame.
    let grounds: Vec<Option<String>> = order.iter().map(|(g, _)| (g.kind == mermaid_rs_renderer::ir::SequenceFrameKind::Rect).then(|| g.sections.first().and_then(|s| s.label.clone()).unwrap_or_default())).collect();
    let (mut wide, notes, bars) = (0.0f32, &q.notes, &q.activations);
    // Does text of this width at (x, y) lie under a participant's active bar?
    let bar = |x: f32, y: f32, w: f32| bars.iter().find(|b| b.x < x + w / 2.0 + 2.0 && b.x + b.width > x - w / 2.0 - 2.0 && b.y < y + 8.0 && b.y + b.height > y - 8.0);
    for (f, (g, (n0, n1))) in q.frames.iter_mut().zip(order) {
        let (first, last) = (ys[g.start_idx], ys[(g.end_idx - 1).min(ys.len() - 1)]);
        let own = &notes[(*n0).min(notes.len())..(*n1).min(notes.len())];
        let above = notes[..(*n0).min(notes.len())].iter().map(|n| n.y + n.height).fold(f32::NEG_INFINITY, f32::max);
        let (lo, hi) = own.iter().fold((first, last), |(a, b), n| (a.min(n.y), b.max(n.y + n.height)));
        let after = notes[(*n1).min(notes.len())..].iter().map(|n| n.y - 6.0).filter(|y| *y > hi).fold(f32::INFINITY, f32::min);
        let bottom = (hi + (font * 0.85).max(12.0)).min(f.y + f.height).min(after);
        // The room the renderer kept above the first message, less what a note above it takes.
        let old = notes.iter().filter(|n| n.index >= g.start_idx && n.index <= g.end_idx).map(|n| n.y).fold(first, f32::min);
        let top = (f.y + lo - old).max((above + 8.0).min(lo - 24.0));
        let dy = top - f.y;
        (f.y, f.height) = (top, (bottom - top).max(24.0));
        f.label_box.1 += dy;
        f.label.y += dy;
        if let Some(t) = f.section_labels.first_mut().filter(|_| g.sections.first().is_some_and(|s| s.label.is_some())) {
            t.y += dy;
            let need = f.label_box.2 + t.text.width + 16.0;
            if f.width < need {
                f.width = need;
                t.x = f.x + f.label_box.2 + 8.0 + t.text.width / 2.0;
            }
        }
        // Bars are drawn over the frames: the frame's tab and its conditions move clear of them.
        let tab = f.label_box.2 + 4.0;
        if f.x > tab + 8.0 && bar(f.label_box.0 + f.label_box.2 / 2.0, f.label_box.1 + 8.0, f.label_box.2).is_some() {
            (f.x, f.width) = (f.x - tab, f.width + tab);
            f.label_box.0 -= tab;
            f.label.x -= tab;
        }
        for (k, t) in f.section_labels.iter_mut().enumerate() {
            let w = t.text.width;
            if let Some(b) = bar(t.x, t.y, w) {
                let left = f.x + 8.0 + w / 2.0 + if k == 0 { f.label_box.2 } else { 0.0 };
                t.x = if bar(left, t.y, w).is_none() { left } else { b.x + b.width + 6.0 + w / 2.0 };
                f.width = f.width.max(t.x + w / 2.0 + 8.0 - f.x);
            }
        }
        for r in reach[g.start_idx..g.end_idx.min(reach.len())].iter().flatten() {
            f.width = f.width.max(r - f.x);
        }
        wide = wide.max(f.x + f.width);
    }
    for (f, c) in q.frames.iter().zip(&grounds) {
        if let Some(c) = c {
            let ok = !c.is_empty() && c.chars().all(|c| c.is_ascii_alphanumeric() || "#(),.% ".contains(c));
            fills += &format!("<rect x=\"{:.2}\" y=\"{:.2}\" width=\"{:.2}\" height=\"{:.2}\" fill=\"{}\"{faint}/>", f.x, f.y, f.width, f.height, if ok { c } else { "none" });
        }
    }
    let mut keep = grounds.iter().map(Option::is_none);
    q.frames.retain(|_| keep.next().unwrap_or(true));
    l.width = l.width.max(wide + 8.0);
    fills
}

/// Commits, branches and merges read again from the text: the renderer took `merge x tag: "v1"`
/// for a branch named `x tag: "v1"` (no line drawn to it) and `branch x order: 2` alike, and
/// skipped `cherry-pick`.
fn git_links(graph: &mut mermaid_rs_renderer::Graph, src: &str) {
    use mermaid_rs_renderer::ir::{GitGraphCommit, GitGraphCommitType as T};
    static NAME: OnceLock<regex::Regex> = OnceLock::new();
    static ID: OnceLock<regex::Regex> = OnceLock::new();
    let name = NAME.get_or_init(|| regex::Regex::new(r#"^\S+\s+(?:"([^"]+)"|(\S+))"#).unwrap());
    let id = ID.get_or_init(|| regex::Regex::new(r#"\bid:\s*"([^"]*)""#).unwrap());
    let g = &mut graph.gitgraph;
    let mut old = std::mem::take(&mut g.commits).into_iter().peekable();
    let mut heads: std::collections::HashMap<String, Option<String>> = [(g.main_branch.clone(), None)].into();
    let mut cur = g.main_branch.clone();
    let mut out: Vec<GitGraphCommit> = vec![];
    for line in src.lines().map(str::trim) {
        let word = line.split_whitespace().next().unwrap_or("").to_lowercase();
        let arg = || name.captures(line).and_then(|c| c.get(1).or(c.get(2)).map(|m| m.as_str().to_string()));
        let head = heads.get(&cur).cloned().flatten();
        let parents = match word.as_str() {
            "branch" => {
                if let Some(b) = arg() {
                    heads.insert(b.clone(), head);
                    cur = b;
                }
                continue;
            }
            "checkout" | "switch" => {
                if let Some(b) = arg() {
                    heads.entry(b.clone()).or_insert(None);
                    cur = b;
                }
                continue;
            }
            "cherry-pick" => {
                let Some(from) = id.captures(line).map(|c| c[1].to_string()) else { continue };
                let new = format!("{}-{from}", out.len());
                out.push(GitGraphCommit { id: new.clone(), message: None, seq: out.len(), commit_type: T::CherryPick, custom_type: None, tags: vec![format!("cherry-pick:{from}")], parents: head.into_iter().chain([from]).collect(), branch: cur.clone(), custom_id: false });
                heads.insert(cur.clone(), Some(new));
                continue;
            }
            "merge" if old.peek().is_some_and(|c| c.commit_type == T::Merge) => head.into_iter().chain(arg().and_then(|b| heads.get(&b).cloned().flatten())).collect(),
            w if w.starts_with("commit") && old.peek().is_some_and(|c| c.commit_type != T::Merge) => head.into_iter().collect(),
            _ => continue,
        };
        let Some(mut c) = old.next() else { continue };
        (c.parents, c.branch, c.seq) = (parents, cur.clone(), out.len());
        heads.insert(cur.clone(), Some(c.id.clone()));
        out.push(c);
    }
    g.commits = out;
    // `x order: 2` is branch x; the order was read right.
    let clean = |n: &str| {
        let line = format!("branch {n}");
        name.captures(&line).and_then(|c| c.get(1).or(c.get(2)).map(|m| m.as_str().to_string())).unwrap_or_else(|| n.to_string())
    };
    let mut seen: Vec<String> = vec![];
    g.branches.retain_mut(|b| {
        b.name = clean(&b.name);
        let new = !seen.contains(&b.name);
        seen.push(b.name.clone());
        new
    });
    g.branches.iter_mut().enumerate().for_each(|(i, b)| b.insertion_index = i);
}

/// The dates of a gantt worked out like Mermaid does: `dateFormat`, `after a b`, an end date instead
/// of a length, a start at the end of the task above, `excludes` (days off make a task longer). Only
/// for charts in whole days; the others are left to the renderer.
fn gantt_dates(graph: &mut mermaid_rs_renderer::Graph, src: &str) {
    use chrono::{Datelike, Days, Months, NaiveDate};
    let setting = |k: &str| src.lines().map(str::trim).find_map(|l| l.get(..k.len()).filter(|h| h.eq_ignore_ascii_case(k)).map(|_| l[k.len()..].trim().to_string()));
    let form = setting("dateFormat").unwrap_or_else(|| "YYYY-MM-DD".into());
    let form = form.replace("YYYY", "%Y").replace("YY", "%y").replace("MM", "%m").replace("DD", "%d");
    if form.replace("%Y", "").replace("%y", "").replace("%m", "").replace("%d", "").contains(|c: char| c.is_alphabetic() || c == '%') {
        return;
    }
    let date = |s: &str| NaiveDate::parse_from_str(s, &form).ok();
    let off: Vec<String> = src.lines().map(str::trim).filter(|l| l.to_lowercase().starts_with("excludes")).flat_map(|l| l["excludes".len()..].split([',', ' ']).map(|s| s.trim().to_lowercase()).collect::<Vec<_>>()).filter(|s| !s.is_empty()).collect();
    let is_off = |d: NaiveDate| {
        let day = d.weekday().num_days_from_monday() as usize;
        off.iter().any(|o| (o == "weekends" && day > 4) || *o == ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"][day] || date(o) == Some(d))
    };
    let mut ends: Vec<(String, NaiveDate, NaiveDate)> = vec![];
    let keys = ["title", "dateformat", "axisformat", "tickinterval", "todaymarker", "excludes", "includes", "section", "gantt", "acctitle", "accdescr", "weekday", "weekend", "click"];
    for line in src.lines().map(str::trim).filter(|l| !l.starts_with("%%") && !keys.iter().any(|k| l.to_lowercase().starts_with(k))) {
        let Some((label, meta)) = line.split_once(':').filter(|x| !x.0.trim().is_empty()) else { continue };
        let _ = label;
        let mut parts: Vec<&str> = meta.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
        while parts.first().is_some_and(|s| ["done", "active", "crit", "milestone", "vert"].contains(&s.to_lowercase().as_str())) {
            parts.remove(0);
        }
        // id, start, length — start, length — length.
        let Some(len) = parts.pop() else { return };
        let start = parts.pop();
        let id = parts.pop().unwrap_or("").to_string();
        let Some(prev) = (match start {
            Some(s) if s.to_lowercase().starts_with("after ") => s[6..].split_whitespace().filter_map(|a| ends.iter().rev().find(|e| e.0.eq_ignore_ascii_case(a))).map(|e| e.2).max(),
            Some(s) => date(s),
            None => ends.last().map(|e| e.2),
        }) else { return };
        let end = if let Some(d) = date(len) {
            d
        } else {
            let split = len.find(|c: char| c.is_alphabetic()).unwrap_or(len.len());
            let (Ok(n), unit) = (len[..split].trim().parse::<u32>(), &len[split..]) else { return };
            let end = match unit {
                _ if n > 20_000 => return,
                "d" => prev.checked_add_days(Days::new(n as u64)),
                "w" => prev.checked_add_days(Days::new(n as u64 * 7)),
                "M" => prev.checked_add_months(Months::new(n)),
                "y" => prev.checked_add_months(Months::new(n * 12)),
                _ => return,
            };
            let Some(mut end) = end else { return };
            if !off.is_empty() {
                // Every day off inside the task moves its end one day; a calendar of only days off stops.
                let (mut d, mut left) = (prev, 40_000);
                while d < end && left > 0 {
                    if is_off(d) {
                        let Some(e) = end.succ_opt() else { return };
                        end = e;
                    }
                    let Some(next) = d.succ_opt() else { return };
                    (d, left) = (next, left - 1);
                }
                if left == 0 {
                    return;
                }
            }
            end
        };
        ends.push((id, prev, end.max(prev)));
    }
    if ends.len() != graph.gantt_tasks.len() {
        return;
    }
    for (t, (_, a, b)) in graph.gantt_tasks.iter_mut().zip(ends) {
        (t.start, t.duration, t.after) = (Some(a.format("%Y-%m-%d").to_string()), Some(format!("{}d", (b - a).num_days())), None);
    }
}

/// The dates under a gantt written as its `axisFormat` says (d3's codes are strftime's).
fn gantt_axis(l: &mut mermaid_rs_renderer::Layout, src: &str) {
    use chrono::format::{Item, StrftimeItems};
    use std::fmt::Write;
    let Some(form) = src.lines().find_map(|l| l.trim().strip_prefix("axisFormat")).map(str::trim).filter(|f| !f.is_empty()) else { return };
    // An unknown code would panic when written.
    if StrftimeItems::new(form).any(|i| matches!(i, Item::Error)) {
        return;
    }
    let mermaid_rs_renderer::layout::DiagramData::Gantt(g) = &mut l.diagram else { return };
    for t in &mut g.ticks {
        if let Some(d) = chrono::NaiveDate::parse_from_str(&t.label, "%Y-%m-%d").ok().and_then(|d| d.and_hms_opt(0, 0, 0)) {
            // A code for what a plain date lacks (a time zone) is an error only when written.
            let mut s = String::new();
            if write!(s, "{}", d.format(form)).is_ok() {
                t.label = s;
            }
        }
    }
}

/// Timeline sections, which the renderer leaves out: a named band above the periods of each one.
fn timeline_sections(l: &mut mermaid_rs_renderer::Layout, graph: &mermaid_rs_renderer::Graph, theme: &mermaid_rs_renderer::Theme) -> String {
    const BAND: f32 = 30.0;
    let mut out = String::new();
    let mermaid_rs_renderer::layout::DiagramData::Timeline(t) = &mut l.diagram else { return out };
    let names: Vec<&Option<String>> = graph.timeline.events.iter().map(|e| &e.section).collect();
    if t.direction != mermaid_rs_renderer::ir::Direction::LeftRight || names.len() != t.events.len() || names.iter().all(|n| n.is_none()) {
        return out;
    }
    // Where the title ended the line began 60 px on: the bands take that space.
    let y = t.line_y - 58.0;
    let mut i = 0;
    while i < names.len() {
        let mut j = i;
        while j + 1 < names.len() && names[j + 1] == names[i] {
            j += 1;
        }
        if let Some(n) = names[i] {
            let (x0, x1) = (t.events[i].x, t.events[j].x + t.events[j].width);
            let size = 14.0f32.min((x1 - x0 - 12.0) / (n.chars().count().max(1) as f32 * 0.56)).max(8.0);
            let esc = n.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
            out += &format!("<rect x=\"{x0:.2}\" y=\"{y:.2}\" width=\"{:.2}\" height=\"{BAND}\" rx=\"5\" fill=\"{}\" stroke=\"{}\"/><text x=\"{:.2}\" y=\"{:.2}\" text-anchor=\"middle\" font-family=\"Segoe UI, sans-serif\" font-size=\"{size:.1}\" font-weight=\"600\" fill=\"{}\">{esc}</text>", x1 - x0, theme.secondary_color, theme.primary_border_color, (x0 + x1) / 2.0, y + BAND / 2.0 + size * 0.35, theme.primary_text_color);
        }
        i = j + 1;
    }
    out
}

/// A node nothing points at sits right above what it feeds, as Mermaid places it: the renderer put
/// it in the first row, which stretched its group over the whole diagram. Adds helper edges (from
/// what comes before its target) for the layout only and returns how many.
fn hold_sources(graph: &mut mermaid_rs_renderer::Graph) -> usize {
    use mermaid_rs_renderer::ir::DiagramKind as K;
    use std::collections::{HashMap, HashSet, VecDeque};
    if !matches!(graph.kind, K::Flowchart | K::State) || graph.nodes.len() > ROUTE_MAX_NODES {
        return 0;
    }
    let groups: HashSet<&str> = graph.subgraphs.iter().flat_map(|s| [s.id.as_deref().unwrap_or(""), s.label.as_str()]).collect();
    let mut next: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut into: HashMap<&str, usize> = HashMap::new();
    for e in graph.edges.iter().filter(|e| e.from != e.to) {
        // A whole group at the end of an edge: its place is not one row.
        if groups.contains(e.from.as_str()) || groups.contains(e.to.as_str()) {
            return 0;
        }
        next.entry(&e.from).or_default().push(&e.to);
        *into.entry(&e.to).or_default() += 1;
    }
    let walk = |from: Vec<&str>| {
        let mut depth: HashMap<String, usize> = from.iter().map(|s| (s.to_string(), 0)).collect();
        let mut todo: VecDeque<String> = from.iter().map(|s| s.to_string()).collect();
        while let Some(a) = todo.pop_front() {
            let d = depth[&a] + 1;
            for b in next.get(a.as_str()).into_iter().flatten() {
                if !depth.contains_key(*b) {
                    depth.insert(b.to_string(), d);
                    todo.push_back(b.to_string());
                }
            }
        }
        depth
    };
    let sources: Vec<&str> = graph.edges.iter().filter(|e| e.from != e.to).map(|e| e.from.as_str()).filter(|a| !into.contains_key(a)).collect::<Vec<_>>();
    let mut firsts: Vec<&str> = vec![];
    sources.into_iter().for_each(|s| if !firsts.contains(&s) { firsts.push(s) });
    let mut add: Vec<(String, String)> = vec![];
    for s in &firsts {
        let depth = walk(firsts.iter().copied().filter(|o| o != s).collect());
        // The row of what it feeds first, without it.
        let Some((t, d)) = next.get(s).into_iter().flatten().map(|t| (*t, depth.get(*t).copied().unwrap_or(0))).min_by_key(|x| x.1) else { continue };
        if d < 3 {
            continue;
        }
        let below = walk(vec![t]);
        let before = graph.edges.iter().filter(|e| e.to == t && e.from != *s && !below.contains_key(&e.from)).max_by_key(|e| depth.get(&e.from).copied().unwrap_or(0));
        if let Some(e) = before {
            add.push((e.from.clone(), s.to_string()));
        }
    }
    let n = add.len();
    for (from, to) in add {
        graph.edges.push(mermaid_rs_renderer::ir::Edge { from, to, label: None, start_label: None, end_label: None, directed: false, arrow_start: false, arrow_end: false, arrow_start_kind: None, arrow_end_kind: None, start_decoration: None, end_decoration: None, style: mermaid_rs_renderer::ir::EdgeStyle::Solid });
    }
    n
}

/// Class diagrams: `List~T~` reads List<T>, and notes, which the renderer dropped, are boxes tied to
/// their class by a dotted line.
fn class_extras(graph: &mut mermaid_rs_renderer::Graph, src: &str, theme: &mermaid_rs_renderer::Theme) {
    static GENERIC: OnceLock<regex::Regex> = OnceLock::new();
    static NOTE: OnceLock<regex::Regex> = OnceLock::new();
    let generic = GENERIC.get_or_init(|| regex::Regex::new(r"~([^~\n]+)~").unwrap());
    let note = NOTE.get_or_init(|| regex::Regex::new(r#"^\s*note\s+(?:for\s+(\S+)\s+)?"([^"]+)"\s*$"#).unwrap());
    for n in graph.nodes.values_mut().filter(|n| n.label.contains('~')) {
        n.label = generic.replace_all(&n.label, "<$1>").into_owned();
    }
    for (i, c) in src.lines().filter_map(|l| note.captures(l)).enumerate() {
        let id = format!("note-{i}");
        graph.ensure_node(&id, Some(c[2].replace("\\n", "\n").replace("<br/>", "\n").replace("<br>", "\n")), Some(mermaid_rs_renderer::ir::NodeShape::Rectangle));
        graph.node_styles.insert(id.clone(), mermaid_rs_renderer::ir::NodeStyle { fill: Some(theme.sequence_note_fill.clone()), stroke: Some(theme.sequence_note_border.clone()), text_color: Some(theme.primary_text_color.clone()), ..Default::default() });
        if let Some(to) = c.get(1).map(|m| m.as_str().to_string()).filter(|t| graph.nodes.contains_key(t)) {
            graph.edges.push(mermaid_rs_renderer::ir::Edge { from: to, to: id, label: None, start_label: None, end_label: None, directed: false, arrow_start: false, arrow_end: false, arrow_start_kind: None, arrow_end_kind: None, start_decoration: None, end_decoration: None, style: mermaid_rs_renderer::ir::EdgeStyle::Dotted });
        }
    }
}

/// `s` with a `<br/>` before each word that would pass `max` characters on its line.
fn wrap_words(s: &str, max: usize) -> String {
    let (mut out, mut n) = (String::new(), 0);
    for w in s.split_whitespace() {
        let len = w.chars().count();
        if n > 0 {
            let fits = n + 1 + len <= max;
            out += if fits { " " } else { "<br/>" };
            n = if fits { n + 1 } else { 0 };
        }
        out += w;
        n += len;
    }
    out
}

/// A quoted flowchart label over several lines, as Mermaid allows, on its first line with `<br/>`;
/// the lines it took are left blank so line numbers stay. Labels without quotes go the same way.
fn join_labels(lines: &mut [String]) {
    join_quoted(lines);
    let mut i = 0;
    while i < lines.len() {
        let end = flow_unclosed(&lines[i]).filter(|u| !matches!(u.open.as_str(), "|" | "\"")).and_then(|u| label_end(lines, i, u.close));
        let Some(j) = end else {
            i += 1;
            continue;
        };
        for k in i + 1..=j {
            // (Empty: taken by the label before this one.)
            let part = std::mem::take(&mut lines[k]);
            if !part.trim().is_empty() {
                lines[i] = format!("{}<br/>{}", lines[i].trim_end(), part.trim());
            }
        }
        // The same line again: its last label may run on as well.
    }
}

/// The line where a label opened on line `i` ends with `close`: only plain words may come before
/// it, so a bracket forgotten on one line never swallows the statements under it.
fn label_end(lines: &[String], i: usize, close: &str) -> Option<usize> {
    for (j, l) in lines.iter().enumerate().skip(i + 1).take(40) {
        let t = l.trim();
        let word = t.split_whitespace().next().unwrap_or("");
        if t.starts_with("%%") || word == "subgraph" || t.trim_end_matches(';') == "end" {
            return None;
        }
        let words = l.find(close).map_or(l.as_str(), |c| &l[..c]);
        if words.contains(['[', ']', '(', ')', '{', '}', '|', '"']) || ["--", "==", "-.", "~~~"].iter().any(|a| words.contains(a)) {
            return None;
        }
        if words.len() < l.len() {
            return Some(j);
        }
    }
    None
}

fn join_quoted(lines: &mut [String]) {
    // `from`: the first line not yet taken by the label(s) of line `i`.
    let (mut i, mut from) = (0, 1);
    while i < lines.len() {
        let odd = |l: &str| l.matches('"').count() % 2 == 1;
        let opens = !lines[i].trim_start().starts_with("%%") && odd(&lines[i]) && lines[i].rfind('"').is_some_and(|q| lines[i][..q].trim_end_matches([' ', '/', '\\']).ends_with(['[', '(', '{', '|']));
        // The next line with a quote must close it, right before a bracket.
        from = from.max(i + 1);
        let end = (from..lines.len().min(from + 39)).find(|&j| lines[j].contains('"')).filter(|&j| opens && lines[j].split_once('"').is_some_and(|x| x.1.trim_start().starts_with([']', ')', '}', '|', '/', '\\'])));
        if let Some(j) = end {
            for k in from..=j {
                let part = std::mem::take(&mut lines[k]);
                lines[i] = format!("{}<br/>{}", lines[i].trim_end(), part.trim());
            }
            // The same line again: it may now end in the next open label.
            from = j + 1;
            continue;
        }
        i += 1;
    }
}

/// A parser message the user can act on: the line it means, or what the first line should be.
fn parse_error(src: &str, msg: &str) -> String {
    if msg.contains("unknown or missing Mermaid diagram header") {
        let first = src.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with("%%"));
        return match first {
            None => t("Chưa có mã sơ đồ: chọn một Mẫu hoặc gõ loại sơ đồ ở dòng đầu, vd. flowchart LR").to_string(),
            Some("---") => t("Front matter chưa đóng: thêm một dòng --- sau phần cấu hình").to_string(),
            Some(l) => {
                let word: String = l.split_whitespace().next().unwrap_or(l).chars().take(40).collect();
                crate::i18n::tf(format!("Trình vẽ tích hợp không hỗ trợ loại sơ đồ \"{word}\". Dòng đầu phải là loại sơ đồ: flowchart, sequenceDiagram, classDiagram, stateDiagram-v2, erDiagram, gantt, pie, mindmap, timeline, gitGraph…"))
            }
        };
    }
    if let Some(frag) = msg.strip_prefix("invalid flowchart edge syntax: ").map(str::trim).filter(|f| !f.is_empty()) {
        if let Some(n) = src.lines().position(|l| l.contains(frag)) {
            return crate::i18n::tf(format!("Dòng {}: mũi tên thiếu nút ở một đầu: {frag}", n + 1));
        }
    }
    msg.to_string()
}

/// A Markdown fence line: its character, how many of them, and the words after them.
fn fence(line: &str) -> Option<(char, usize, &str)> {
    let l = line.trim_start_matches('\u{feff}').trim();
    let c = l.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let n = l.chars().take_while(|x| *x == c).count();
    let info = l[n..].trim();
    // ```x``` on one line is inline code.
    (n >= 3 && !(c == '`' && info.contains('`'))).then_some((c, n, info))
}

/// The diagrams of a Markdown text: (line of the opening fence, line of the closing one, or the
/// number of lines when it is never closed). Empty for a plain Mermaid text.
fn blocks(code: &str) -> Vec<(usize, usize)> {
    let lines: Vec<&str> = code.split('\n').collect();
    // `nested`: look inside other code blocks too.
    let walk = |nested: bool| {
        let (mut out, mut i) = (vec![], 0);
        while i < lines.len() {
            let Some((c, n, info)) = fence(lines[i]) else {
                i += 1;
                continue;
            };
            let ours = info.to_ascii_lowercase().contains("mermaid");
            if !ours && nested {
                i += 1;
                continue;
            }
            // A diagram whose fence was forgotten ends at the next one, whatever that opens.
            let close = (i + 1..lines.len()).find(|&j| fence(lines[j]).is_some_and(|f| f.0 == c && f.1 >= n && (ours || f.2.is_empty())));
            if ours {
                let end = close.unwrap_or(lines.len());
                out.push((i, end));
                i = if close.is_some_and(|j| fence(lines[j]).is_some_and(|f| !f.2.is_empty())) { end } else { end + 1 };
            } else {
                i = close.map_or(i + 1, |j| j + 1);
            }
        }
        out
    };
    let mut out = walk(false);
    if out.is_empty() {
        out = walk(true);
    }
    // A text that is one fenced block, without the word.
    if out.is_empty() {
        if let Some(i) = lines.iter().position(|l| !l.trim().is_empty()).filter(|&i| fence(lines[i]).is_some()) {
            out.push((i, (i + 1..lines.len()).find(|&j| fence(lines[j]).is_some()).unwrap_or(lines.len())));
        }
    }
    out
}

/// Block `n` of the text (the last one when there are fewer).
fn block_at(code: &str, n: usize) -> Option<(usize, usize)> {
    let all = blocks(code);
    all.get(n.min(all.len().saturating_sub(1))).copied()
}

/// The text with everything outside block `n` turned into spaces: line numbers and char positions
/// stay those of the editor, and all that reads a diagram sees this one only.
fn only_block(code: &str, n: usize) -> std::borrow::Cow<'_, str> {
    let Some((open, close)) = block_at(code, n) else { return code.into() };
    let mut out = String::with_capacity(code.len());
    for (i, l) in code.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        if (open..=close).contains(&i) {
            out.push_str(l);
        } else {
            out.extend(l.chars().map(|c| if c == '\r' { c } else { ' ' }));
        }
    }
    out.into()
}

/// `code` with block `n` as it is in `edited`, an edited [`only_block`] text: every other line
/// stays as it was.
fn merge_block(code: &str, n: usize, edited: &str) -> String {
    let Some((open, close)) = block_at(code, n) else { return edited.to_string() };
    let (old, new): (Vec<&str>, Vec<&str>) = (code.split('\n').collect(), edited.split('\n').collect());
    let tail = old.len() - close;
    if new.len() < open + 1 + tail {
        return code.to_string();
    }
    [&old[..=open], &new[open + 1..new.len() - tail], &old[close..]].concat().join("\n")
}

/// The Mermaid code of block `n`, without the indentation of its fence; a plain text as it is.
fn block_text(code: &str, n: usize) -> String {
    let Some((open, close)) = block_at(code, n) else { return code.to_string() };
    let lines: Vec<&str> = code.split('\n').collect();
    let indent = fence_indent(lines[open]).chars().count();
    lines[open + 1..close].iter().map(|l| {
        let own = l.chars().take(indent).take_while(|c| matches!(c, ' ' | '\t')).count();
        format!("{}\n", l[own..].trim_end_matches('\r'))
    }).collect()
}

fn fence_indent(line: &str) -> &str {
    let l = line.trim_start_matches('\u{feff}');
    &l[..l.len() - l.trim_start_matches([' ', '\t']).len()]
}

/// `code` with `new` between the fences of block `n`, or `new` alone for a plain Mermaid text. None
/// when it is not clear where the diagram ends: prose would be lost.
fn put_block(code: &str, n: usize, new: &str) -> Option<String> {
    let Some((open, close)) = block_at(code, n) else {
        return (!code.replace('\r', "\n").split('\n').any(|l| fence(l).is_some())).then(|| new.to_string());
    };
    let lines: Vec<&str> = code.split('\n').collect();
    if close >= lines.len() {
        return None;
    }
    let (indent, cr) = (fence_indent(lines[open]), if lines[open].ends_with('\r') { "\r" } else { "" });
    let body: Vec<String> = new.trim_end().lines().map(|l| if l.trim().is_empty() { cr.to_string() } else { format!("{indent}{l}{cr}") }).collect();
    Some(lines[..=open].iter().copied().chain(body.iter().map(String::as_str)).chain(lines[close..].iter().copied()).collect::<Vec<_>>().join("\n"))
}

/// [`insert_line`] inside block `n`: a cursor outside it (or none) means the block's end.
fn insert_in_block(code: &str, n: usize, cursor: Option<usize>, insert: &str) -> (String, usize, usize) {
    let Some((open, close)) = block_at(code, n) else { return insert_line(code, cursor, insert) };
    let lines: Vec<&str> = code.split('\n').collect();
    let line_of = |at: usize| code.chars().take(at).filter(|&c| c == '\n').count();
    let at = cursor.filter(|&c| (open + 1..close).contains(&line_of(c))).unwrap_or_else(|| {
        let last = (open..close).rev().find(|&i| !lines[i].trim().is_empty()).unwrap_or(open);
        lines[..=last].iter().map(|l| l.chars().count() + 1).sum::<usize>() - 1
    });
    let (edited, a, b) = insert_line(&only_block(code, n), Some(at), insert);
    (merge_block(code, n, &edited), a, b)
}

/// An error's line numbers counted from the diagram's first line instead of the file's, for an
/// AI that only gets the diagram.
fn shift_lines(e: &str, by: usize) -> String {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"(?i)(\b(?:line|dòng) |\bat )(\d+)").unwrap());
    re.replace_all(e, |c: &regex::Captures| match c[2].parse::<usize>() {
        Ok(n) if n > by => format!("{}{}", &c[1], n - by),
        _ => c[0].to_string(),
    }).into_owned()
}

/// The text's lines; for Markdown (a ```mermaid fence) only those of its first diagram, the rest
/// blanked so line numbers stay those of the editor.
fn diagram_lines(code: &str) -> Vec<&str> {
    let lines: Vec<&str> = code.trim_start_matches('\u{feff}').split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect();
    let Some(&(open, close)) = blocks(code).first() else { return lines };
    lines.iter().enumerate().map(|(i, l)| if i > open && i < close { *l } else { "" }).collect()
}

/// The first line that is not front matter, a directive, a comment or blank: the diagram type.
fn header_line<'a>(lines: &[&'a str]) -> Option<&'a str> {
    header_index(lines).map(|i| lines[i].trim())
}

/// The index of `header_line`'s line.
fn header_index(lines: &[&str]) -> Option<usize> {
    let (mut front, mut directive, mut seen) = (false, false, false);
    for (i, l) in lines.iter().enumerate() {
        let t = l.trim();
        if t.is_empty() {
            continue;
        }
        let first = !seen;
        seen = true;
        if t == "---" && (first || front) {
            front = !front;
        } else if front {
        } else if directive || (t.starts_with("%%{") && !t.contains("}%%")) {
            directive = !t.contains("}%%");
        } else if !t.starts_with("%%") {
            return Some(i);
        }
    }
    None
}

/// The YAML front matter (`---` … `---` before the diagram) as JSON. Nested maps of plain values
/// are enough for `title`, `config.theme`, `config.themeVariables` and spacing.
fn front_matter(code: &str) -> Option<Value> {
    let lines = diagram_lines(code);
    let f = lines.iter().position(|l| !l.trim().is_empty())?;
    if lines[f].trim() != "---" {
        return None;
    }
    let n = lines[f + 1..].iter().position(|l| l.trim() == "---")?;
    let mut root = serde_json::Map::new();
    let mut path: Vec<(usize, String)> = vec![];
    for l in &lines[f + 1..f + 1 + n] {
        let body = l.trim_start();
        if body.is_empty() || body.starts_with('#') || body.starts_with('-') {
            continue;
        }
        let indent = l.len() - body.len();
        let Some((k, v)) = body.split_once(':') else { continue };
        while path.last().is_some_and(|(i, _)| *i >= indent) {
            path.pop();
        }
        let mut map = &mut root;
        for (_, p) in &path {
            let e = map.entry(p.clone()).or_insert_with(|| Value::Object(Default::default()));
            if !e.is_object() {
                *e = Value::Object(Default::default());
            }
            map = e.as_object_mut()?;
        }
        let key = k.trim().trim_matches(['"', '\'']).to_string();
        let v = v.trim();
        if v.is_empty() {
            map.insert(key.clone(), Value::Object(Default::default()));
            path.push((indent, key));
        } else {
            map.insert(key, yaml_scalar(v));
        }
    }
    Some(Value::Object(root))
}

fn yaml_scalar(v: &str) -> Value {
    if v.len() >= 2 && ((v.starts_with('"') && v.ends_with('"')) || (v.starts_with('\'') && v.ends_with('\''))) {
        return Value::String(v[1..v.len() - 1].to_string());
    }
    let v = v.split(" #").next().unwrap_or(v).trim();
    match v {
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        _ => v.parse::<i64>().map(Value::from).or_else(|_| v.parse::<f64>().map(Value::from)).unwrap_or_else(|_| Value::String(v.to_string())),
    }
}

/// The text the renderer reads: the same lines (error line numbers still match the editor), minus
/// what it trips on: a BOM, CR line ends, Markdown around the diagram, front matter (read on its
/// own), multi-line or `initialize` directives and other `%%{…}%%` ones, indentation it miscounts
/// (4 spaces or tabs in mindmap, kanban and treemap), radar `id["label"]` names, mindmap icons and
/// quadrant point styles it would print as text or drop the point for, kanban `@{…}` metadata
/// (shown as a clean second line), mindmap bang `))x((` and cloud `)x(` shapes (printed raw), and
/// spaces in block labels (the block parser splits a line at every space).
///
/// Left as they are (they need the renderer itself): mindmap icons are dropped rather than drawn,
/// bang and cloud nodes get the nearest shape (hexagon, rounded box), kanban priority is text, not
/// a colored border, and inner nodes of a nested `block:id … end` group are not drawn.
fn prepare(code: &str) -> String {
    let norm = code.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines: Vec<String> = diagram_lines(&norm).into_iter().map(str::to_string).collect();
    if let Some(f) = lines.iter().position(|l| !l.trim().is_empty()).filter(|&f| lines[f].trim() == "---") {
        if let Some(n) = lines[f + 1..].iter().position(|l| l.trim() == "---") {
            lines[f..=f + 1 + n].iter_mut().for_each(String::clear);
        }
    }
    let mut i = 0;
    while i < lines.len() {
        if !lines[i].trim_start().starts_with("%%{") {
            i += 1;
            continue;
        }
        let Some(j) = (i..lines.len()).find(|&j| lines[j].contains("}%%")) else { break };
        let joined = lines[i..=j].iter().map(|l| l.trim()).collect::<Vec<_>>().join(" ");
        lines[i + 1..=j].iter_mut().for_each(String::clear);
        let body = joined.trim_start_matches("%%{").trim_end().trim_end_matches("}%%").trim();
        lines[i] = match body.split_once(':') {
            Some((name, rest)) if matches!(name.trim(), "init" | "initialize") => format!("%%{{init: {}}}%%", rest.trim()),
            _ => String::new(),
        };
        i = j + 1;
    }
    let kind = kind_of(&lines.join("\n")).map(|k| k.0);
    let body = |l: &String| !l.trim().is_empty() && !l.trim_start().starts_with("%%");
    match kind {
        Some("Mindmap" | "Kanban" | "Treemap") => {
            // A line is a child of the closest line above it with less indentation; the
            // renderer instead counts 2 columns per level (a tab as 2).
            let mut stack: Vec<usize> = vec![];
            for l in lines.iter_mut().filter(|l| body(l)).skip(1) {
                let t = l.trim();
                if kind == Some("Mindmap") && t.starts_with("::icon(") {
                    l.clear();
                    continue;
                }
                let t = match kind {
                    Some("Mindmap") => mindmap_node(t),
                    Some("Kanban") => kanban_line(t),
                    _ => t.to_string(),
                };
                let width: usize = l.chars().take_while(|c| c.is_whitespace()).map(|c| if c == '\t' { 4 } else { 1 }).sum();
                while stack.last().is_some_and(|&w| w >= width) {
                    stack.pop();
                }
                *l = format!("{}{t}", "  ".repeat(stack.len()));
                stack.push(width);
            }
        }
        Some("Flowchart") => join_labels(&mut lines),
        Some("Block") => {
            for l in lines.iter_mut().filter(|l| body(l)) {
                *l = block_line(l);
            }
        }
        Some("Radar") => {
            static LABEL: OnceLock<regex::Regex> = OnceLock::new();
            let re = LABEL.get_or_init(|| regex::Regex::new(r#"[\w-]+\s*\[\s*("[^"]*")\s*\]"#).unwrap());
            for l in lines.iter_mut().filter(|l| l.trim_start().starts_with("axis") || l.trim_start().starts_with("curve")) {
                *l = re.replace_all(l, "$1").into_owned();
            }
        }
        Some("Quadrant") => {
            // "Name:::class: [x, y] radius: 9, color: #f00" → "Name: [x, y]".
            static POINT: OnceLock<regex::Regex> = OnceLock::new();
            let re = POINT.get_or_init(|| regex::Regex::new(r"^(\s*[^:\[]+?)(?::::[\w-]+)?\s*:\s*(\[[^\]]*\]).*$").unwrap());
            for l in lines.iter_mut() {
                *l = re.replace(l, "$1: $2").into_owned();
            }
        }
        _ => {}
    }
    lines.join("\n")
}

/// Stands in for a space inside a block label while the renderer reads the text; the SVG gets the
/// space back (a private-use character: not whitespace to the parser, never typed by a user).
const BLOCK_SPACE: char = '\u{E000}';

/// A block-beta line with the spaces inside `[…]`, `(…)`, `{…}` and `"…"` hidden from the parser,
/// so `a["Web app"]` stays one block instead of two broken ones.
fn block_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let (mut depth, mut quote) = (0i32, false);
    for c in line.chars() {
        match c {
            '"' => quote = !quote,
            '[' | '(' | '{' if !quote => depth += 1,
            ']' | ')' | '}' if !quote => depth = (depth - 1).max(0),
            ' ' if quote || depth > 0 => {
                out.push(BLOCK_SPACE);
                continue;
            }
            _ => {}
        }
        out.push(c);
    }
    out
}

/// `key: value, key: 'value'` pairs (kanban metadata); keys lower-cased, quotes removed, commas
/// inside quotes kept.
fn meta_pairs(body: &str) -> Vec<(String, String)> {
    let mut parts = vec![];
    let (mut cur, mut q) = (String::new(), None::<char>);
    for c in body.chars() {
        match (c, q) {
            ('"' | '\'', None) => q = Some(c),
            (c2, Some(o)) if c2 == o => q = None,
            (',', None) => {
                parts.push(std::mem::take(&mut cur));
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    parts.push(cur);
    parts
        .into_iter()
        .filter_map(|p| {
            let (k, v) = p.split_once(':')?;
            let v = v.trim();
            let v = v.strip_prefix(['"', '\'']).and_then(|s| s.strip_suffix(['"', '\''])).unwrap_or(v);
            Some((k.trim().to_ascii_lowercase(), v.trim().to_string()))
        })
        .filter(|(k, v)| !k.is_empty() && !v.is_empty())
        .collect()
}

/// A kanban task with `@{ ticket: …, assigned: …, priority: … }`: the renderer prints the braces'
/// raw text under the label, so give it just the values ("MC-2037 · knsv · High"); a `label:`
/// becomes the label of a task written without brackets.
fn kanban_line(line: &str) -> String {
    let Some((task, rest)) = line.split_once("@{") else { return line.to_string() };
    let body = rest.rsplit_once('}').map_or(rest, |(b, _)| b);
    let pairs = meta_pairs(body);
    let get = |k: &str| pairs.iter().find(|p| p.0 == k).map(|p| p.1.clone());
    let mut task = task.trim_end().to_string();
    if !task.contains(['[', '(', '{']) {
        if let Some(l) = get("label") {
            task = format!("{task}[{l}]");
        }
    }
    // Known keys in Mermaid's order, then any others; shape keys are not text.
    let mut vals: Vec<String> = ["ticket", "assigned", "priority"].iter().filter_map(|k| get(k)).collect();
    vals.extend(pairs.iter().filter(|p| !matches!(p.0.as_str(), "ticket" | "assigned" | "priority" | "label" | "shape" | "icon" | "form" | "pos" | "h" | "w" | "img" | "constraint")).map(|p| p.1.clone()));
    if vals.is_empty() {
        task
    } else {
        format!("{task}@{{ {} }}", vals.join(" · "))
    }
}

/// Mindmap bang `id))text((` and cloud `id)text(` nodes, which the renderer prints raw, as the
/// nearest shapes it draws: a hexagon and a rounded box. A `:::class` suffix is kept.
fn mindmap_node(t: &str) -> String {
    static BANG: OnceLock<regex::Regex> = OnceLock::new();
    static CLOUD: OnceLock<regex::Regex> = OnceLock::new();
    let (base, class) = match t.find(":::") {
        Some(i) => (&t[..i], &t[i..]),
        None => (t, ""),
    };
    let bang = BANG.get_or_init(|| regex::Regex::new(r"^([^\s()\[\]{}]*)\)\)(.*)\(\(\s*$").unwrap());
    let cloud = CLOUD.get_or_init(|| regex::Regex::new(r"^([^\s()\[\]{}]*)\)(.*)\(\s*$").unwrap());
    if let Some(c) = bang.captures(base) {
        return format!("{}{{{{{}}}}}{class}", &c[1], &c[2]);
    }
    if let Some(c) = cloud.captures(base) {
        return format!("{}({}){class}", &c[1], &c[2]);
    }
    t.to_string()
}

/// Tags the page-colored rectangles drawn behind the whole diagram (the renderer's, some types'
/// own, the title band's) so a transparent export can drop them.
fn mark_bg(svg: &str, bg: &str) -> String {
    let re = regex::Regex::new(&format!(r#"<rect x="[-\d.e]+" y="[-\d.e]+" width="[\d.e]+" height="[\d.e]+" fill="{}"\s*/>"#, regex::escape(bg)));
    match re {
        Ok(re) => re.replace_all(svg, |c: &regex::Captures| c[0].replacen("<rect ", "<rect class=\"mm-bg\" ", 1)).into_owned(),
        Err(_) => svg.to_string(),
    }
}

/// The SVG without its background (transparent PNG / SVG export).
fn transparent_svg(svg: &str) -> String {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r#"<rect class="mm-bg" [^>]*/>"#).unwrap()).replace_all(svg, "").into_owned()
}

/// The title Mermaid draws above the diagram: the front matter `title:`, or the `title` line of
/// the types whose title the renderer leaves out.
fn diagram_title(code: &str, kind: Option<&str>) -> Option<String> {
    let front = front_matter(code).and_then(|f| match &f["title"] {
        Value::String(s) => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    });
    if let Some(s) = front.filter(|s| !s.is_empty()) {
        return Some(s);
    }
    if !matches!(kind, Some("Sequence" | "Radar" | "C4" | "Packet" | "Gantt" | "User journey" | "Quadrant" | "XY chart" | "Timeline")) {
        return None;
    }
    let s = diagram_lines(code).into_iter().map(str::trim).find_map(|l| l.strip_prefix("title").filter(|r| r.starts_with([' ', '\t', ':'])))?;
    Some(s.trim_start_matches(':').trim().trim_matches('"').to_string()).filter(|s| !s.is_empty())
}

/// The title of a pie: `pie showData title X` on the first line, or a `title X` line. The renderer ran
/// it into the circle, so it gets the same band as the other titles.
fn pie_title(code: &str) -> Option<String> {
    let lines = diagram_lines(code);
    let s = match header_line(&lines)?.split_once(" title ") {
        Some((_, s)) => s,
        None => lines.iter().find_map(|l| l.trim().strip_prefix("title").filter(|r| r.starts_with([' ', '\t'])))?,
    };
    Some(s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Grows the SVG upwards (and sideways if needed) and writes the title in the new band.
fn add_title(svg: &str, title: &str, ink: &str, bg: &str) -> Option<String> {
    let [x, y, w, _] = view_box(svg)?;
    let (size, band) = (18.0, 40.0);
    let pad = ((title.chars().count() as f32 * size * 0.6 + 24.0 - w) / 2.0).max(0.0);
    let esc = title.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
    let head = format!("<text x=\"{}\" y=\"{}\" text-anchor=\"middle\" font-family=\"Segoe UI, sans-serif\" font-size=\"{size}\" font-weight=\"600\" fill=\"{ink}\">{esc}</text>", x + w / 2.0, y - band / 2.0 + size * 0.35);
    grow(svg, [pad, band, pad, 0.0], bg, &head)
}

/// The renderer paints some types in fixed light colors meant for a white page, so on a dark one
/// their text or shapes disappear: quadrant fills and labels, timeline cards, radar text and axes,
/// C4 relations. Swap in dark fills and the theme's text color.
fn dark_fix(kind: &str, svg: String, ink: &str) -> String {
    let swap = |s: String, pairs: &[(&str, &str)]| pairs.iter().fold(s, |s, (a, b)| s.replace(&format!("\"{a}\""), &format!("\"{b}\"")));
    match kind {
        "Quadrant" => swap(svg, &[("#ECECFF", "#2b3050"), ("#f1f1ff", "#272b45"), ("#f6f6ff", "#23263c"), ("#fbfbff", "#1f2233"), ("#c7c7f1", "#4d5384"), ("#131300", ink)]),
        "Timeline" => swap(svg, &[("#ECECFF", "#2b3050"), ("#FFE6CC", "#4a3722"), ("#D5E8D4", "#29422c"), ("#F8CECC", "#4d2a29"), ("#FFF2CC", "#4a4223"), ("#E1D5E7", "#3c2f45")]),
        "Radar" => swap(svg, &[("#333333", ink), ("#DEDEDE", "#5a5f6a")]),
        // Relations are #444444 and the arrow heads have no fill (black).
        "C4" => swap(svg, &[("#444444", ink), ("black", ink), ("#000000", ink)]).replace("z\"/></marker>", &format!("z\" fill=\"{ink}\"/></marker>")).replace("Z\"/></marker>", &format!("Z\" fill=\"{ink}\"/></marker>")),
        _ => svg,
    }
}

/// Shapes in the SVG that map back to a line of the text: (box in SVG units, 0-based line).
/// Flowchart-style nodes carry `id="node-X"`; anything else is matched by its label.
fn hit_map(svg: &str, code: &str) -> Vec<(egui::Rect, usize)> {
    let mut opt = usvg::Options { font_family: "Segoe UI".into(), ..Default::default() };
    opt.fontdb = fontdb();
    let Ok(tree) = usvg::Tree::from_str(svg, &opt) else { return vec![] };
    let lines: Vec<&str> = code.lines().collect();
    let mut out = vec![];
    fn bx(r: usvg::Rect) -> egui::Rect {
        egui::Rect::from_min_max(egui::pos2(r.left(), r.top()), egui::pos2(r.right(), r.bottom()))
    }
    fn walk(g: &usvg::Group, lines: &[&str], out: &mut Vec<(egui::Rect, usize)>) {
        for n in g.children() {
            match n {
                usvg::Node::Group(c) => {
                    if let Some(l) = c.id().strip_prefix("node-").and_then(|id| line_of_id(lines, id)) {
                        out.push((bx(c.abs_bounding_box()), l));
                    }
                    walk(c, lines, out);
                }
                usvg::Node::Text(tx) => {
                    let label = tx.chunks().iter().map(|c| c.text().trim()).find(|s| !s.is_empty()).unwrap_or("");
                    if let Some(l) = line_of_text(lines, label) {
                        out.push((bx(tx.abs_bounding_box()), l));
                    }
                }
                _ => {}
            }
        }
    }
    walk(tree.root(), &lines, &mut out);
    out
}

/// The first line (after the header) that uses the node id as a whole word.
fn line_of_id(lines: &[&str], id: &str) -> Option<usize> {
    let re = regex::Regex::new(&format!(r"(?:^|[^\w]){}(?:[^\w]|$)", regex::escape(id))).ok()?;
    lines.iter().enumerate().skip(1).find(|(_, l)| !l.trim_start().starts_with("%%") && re.is_match(l)).map(|(i, _)| i)
}

/// The first line that contains a label; bare numbers (axis ticks, step numbers) are skipped.
fn line_of_text(lines: &[&str], label: &str) -> Option<usize> {
    if label.is_empty() || label.chars().all(|c| c.is_ascii_digit() || c == '.' || c == '%' || c == '-') {
        return None;
    }
    lines.iter().position(|l| !l.trim_start().starts_with("%%") && l.contains(label))
}

/// The prompt sent to Claude: write a diagram, change the current one or fix its error.
fn ai_prompt(ask: &str, current: Option<&str>, error: Option<&str>) -> String {
    let mut s = String::from("You write Mermaid diagrams. Reply with the Mermaid code only, in one ```mermaid block, with no explanation. Write labels in the language of the request. Use syntax that Mermaid 11 accepts.\n\n");
    if let Some(c) = current {
        s += "Current diagram:\n```mermaid\n";
        s += c;
        s += "\n```\n\n";
    }
    if let Some(e) = error {
        s += "It fails to render with this error:\n";
        s += e;
        s += "\nFix it and keep the meaning.\n";
    }
    if !ask.trim().is_empty() {
        s += "Request: ";
        s += ask.trim();
        s += "\n";
    }
    s
}

fn ai_cut() -> String {
    t("Câu trả lời của AI bị cắt giữa chừng, sơ đồ được giữ nguyên").to_string()
}

/// The diagram in a reply of the Messages API; one stopped by the token limit is an error.
fn api_answer(v: &Value) -> Result<String, String> {
    if v["stop_reason"] == "max_tokens" {
        return Err(ai_cut());
    }
    // The text need not come first: a "thinking" block may stand before it.
    let text: String = v["content"].as_array().into_iter().flatten().filter_map(|b| b["text"].as_str()).collect();
    match text.trim() {
        a if !a.is_empty() => ai_extract(a),
        _ => Err(v["error"]["message"].as_str().unwrap_or("API error").to_string()),
    }
}

/// The Mermaid code in an answer: the first fenced block, or the whole text.
fn ai_extract(answer: &str) -> Result<String, String> {
    let body = match answer.find("```") {
        Some(i) => {
            let rest = &answer[i + 3..];
            let rest = rest.split_once('\n').map_or("", |(_, r)| r);
            // Never closed: the answer was cut off, and half a diagram must not replace a whole one.
            rest.split_once("```").ok_or_else(ai_cut)?.0
        }
        None => answer,
    };
    let code = body.trim().to_string() + "\n";
    if kind_of(&code).is_none() {
        return Err(t("AI không trả về sơ đồ Mermaid").to_string());
    }
    Ok(code)
}

/// The first `name` program on `path` (a PATH value): only absolute entries are searched, so
/// the working directory (or a relative entry) never supplies the program. On Windows the
/// extensions are tried in the order exe, cmd, bat.
fn find_on_path(name: &str, path: &std::ffi::OsStr, is_file: impl Fn(&std::path::Path) -> bool) -> Option<PathBuf> {
    let names: Vec<String> = if cfg!(windows) { ["exe", "cmd", "bat"].iter().map(|e| format!("{name}.{e}")).collect() } else { vec![name.to_string()] };
    std::env::split_paths(path).filter(|d| !d.as_os_str().is_empty() && d.is_absolute()).find_map(|d| names.iter().map(|n| d.join(n)).find(|f| is_file(f)))
}

/// A new, empty folder for one CLI run (created here, so nothing can be planted in it first).
fn private_run_dir() -> std::io::Result<PathBuf> {
    let base = std::env::temp_dir();
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    for n in 0..16u32 {
        let d = base.join(format!("devsuite-mermaid-ai-{}-{stamp}-{n}", std::process::id()));
        match std::fs::create_dir(&d) {
            Ok(()) => return Ok(d),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "temp folder"))
}

/// Asks Claude: first the Claude Code CLI (the user's own sign-in), else ANTHROPIC_API_KEY.
/// The CLI is found on PATH by full path (never in the working directory) and runs in a fresh
/// private folder, not %TEMP% itself.
fn ai_run(prompt: &str) -> Result<String, String> {
    use std::io::Write;
    let exe = std::env::var_os("PATH").and_then(|p| find_on_path("claude", &p, |f| f.is_file()));
    let run_dir = private_run_dir();
    let spawned = match (&exe, &run_dir) {
        (None, _) => Err(t("không tìm thấy claude trên PATH").to_string()),
        (_, Err(e)) => Err(e.to_string()),
        (Some(exe), Ok(dir)) => {
            // A .cmd / .bat is run by the standard library through cmd.exe with the full, quoted
            // path and escaped arguments.
            let mut cmd = std::process::Command::new(exe);
            cmd.args(["-p", "--model", "sonnet", "--output-format", "text"]).current_dir(dir).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x0800_0000);
            }
            cmd.spawn().map_err(|e| e.to_string())
        }
    };
    let cli = match spawned {
        Ok(mut ch) => {
            if let Some(mut i) = ch.stdin.take() {
                let _ = i.write_all(prompt.as_bytes());
            }
            match ch.wait_with_output() {
                Ok(o) if o.status.success() && !o.stdout.is_empty() => {
                    if let Ok(d) = &run_dir {
                        let _ = std::fs::remove_dir_all(d);
                    }
                    return ai_extract(&String::from_utf8_lossy(&o.stdout));
                }
                Ok(o) => {
                    let e = String::from_utf8_lossy(&o.stderr).trim().to_string();
                    if e.is_empty() { String::from_utf8_lossy(&o.stdout).trim().to_string() } else { e }
                }
                Err(e) => e.to_string(),
            }
        }
        Err(e) => e,
    };
    if let Ok(d) = &run_dir {
        let _ = std::fs::remove_dir_all(d);
    }
    let Ok(key) = std::env::var("ANTHROPIC_API_KEY") else {
        return Err(format!("{} {}", t("Không gọi được Claude CLI:"), cli.lines().next().unwrap_or("")));
    };
    let body = serde_json::json!({"model": "claude-sonnet-5-5", "max_tokens": 16000, "messages": [{"role": "user", "content": prompt}]}).to_string();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
    let text = rt.block_on(async move {
        let r = reqwest::Client::new()
            .post("https://api.anthropic.com/v1/messages")
            .header("x-api-key", key)
            .header("anthropic-version", "2023-06-01")
            .header("content-type", "application/json")
            .body(body)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        r.text().await.map_err(|e| e.to_string())
    })?;
    let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    api_answer(&v)
}

/// A diagram as pixels on the page color `bg` (Markdown previews in Code).
pub fn render_image(code: &str, dark: bool, bg: [u8; 3], scale: f32) -> Result<(egui::ColorImage, egui::Vec2), String> {
    let look = Look { dark, bg, theme: "auto".into(), config: String::new(), transparent: false };
    let (svg, bgc) = to_svg(code, &look)?;
    raster(&svg, scale, Some(bgc))
}

/// An SVG file as pixels (image preview in Code).
pub fn svg_image(svg: &str, scale: f32) -> Result<(egui::ColorImage, egui::Vec2), String> {
    raster(svg, scale, None)
}

/// SVG to pixels at `scale` (1.0 = natural size), with the diagram's background.
fn raster(svg: &str, scale: f32, bg: Option<[u8; 4]>) -> Result<(egui::ColorImage, egui::Vec2), String> {
    let (pm, n) = pixmap(svg, scale, bg)?;
    Ok((egui::ColorImage::from_rgba_premultiplied([pm.width() as usize, pm.height() as usize], pm.data()), n))
}

fn pixmap(svg: &str, scale: f32, bg: Option<[u8; 4]>) -> Result<(resvg::tiny_skia::Pixmap, egui::Vec2), String> {
    let mut opt = usvg::Options { font_family: "Segoe UI".into(), ..Default::default() };
    opt.fontdb = fontdb();
    let tree = usvg::Tree::from_str(svg, &opt).map_err(|e| e.to_string())?;
    let size = tree.size();
    // Keep the texture within GPU limits.
    let scale = capped_scale(egui::vec2(size.width(), size.height()), scale);
    let (w, h) = ((size.width() * scale).ceil() as u32, (size.height() * scale).ceil() as u32);
    let mut pm = resvg::tiny_skia::Pixmap::new(w.max(1), h.max(1)).ok_or("diagram too large")?;
    if let Some([r, g, b, a]) = bg {
        pm.fill(resvg::tiny_skia::Color::from_rgba8(r, g, b, a));
    }
    resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(scale, scale), &mut pm.as_mut());
    Ok((pm, egui::vec2(size.width(), size.height())))
}

/// The text of a flowchart with its direction turned: across becomes down and back. None for other
/// types, which have no direction on their first line.
fn flip_direction(code: &str) -> Option<String> {
    let at = header_index(&diagram_lines(code))?;
    let start: usize = code.split_inclusive('\n').take(at).map(str::len).sum();
    let line = code[start..].split('\n').next()?;
    static HEAD: OnceLock<regex::Regex> = OnceLock::new();
    let re = HEAD.get_or_init(|| regex::Regex::new(r"(?i)^\s*\u{feff}?\s*(?:flowchart(?:-elk)?|graph)(?:\s+(TB|TD|LR|RL|BT))?(?:\s|;|$)").unwrap());
    let c = re.captures(line)?;
    let (from, to, new) = match c.get(1) {
        Some(m) => (m.start(), m.end(), match m.as_str().to_ascii_uppercase().as_str() { "LR" => "TD", "RL" => "BT", "BT" => "RL", _ => "LR" }),
        // No direction means top down.
        None => {
            let end = c.get(0)?.as_str().trim_end_matches(|c: char| c.is_whitespace() || c == ';').len();
            (end, end, " LR")
        }
    };
    Some(format!("{}{new}{}", &code[..start + from], &code[start + to..]))
}

/// The diagram type of the text: (name, docs page).
fn kind_of(code: &str) -> Option<(&'static str, &'static str)> {
    let first = header_line(&diagram_lines(code))?.to_lowercase();
    // A whole word ("blockquote" is no block diagram), except C4Context, C4Container…
    KINDS.iter().find(|(k, _, _)| first.strip_prefix(k).is_some_and(|r| *k == "c4" || !r.starts_with(|c: char| c.is_ascii_alphanumeric()))).map(|(_, n, d)| (*n, *d))
}

/// The 1-based line an error message points at, if it names one.
fn error_line(e: &str) -> Option<usize> {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"(?i)\b(?:line|dòng) (\d+)|\bat (\d+):\d+|opened at line (\d+)").unwrap());
    let c = re.captures(e)?;
    c.iter().skip(1).flatten().next()?.as_str().parse().ok()
}

/// Panes narrower than this put the diagram under the editor.
const STACK_BELOW: f32 = 560.0;

/// Zoom and pan that show the whole width of a diagram, a tall one from its top: fitted whole, a
/// long flowchart is too small to read.
fn width_fit(natural: egui::Vec2, view: egui::Rect, base: egui::Pos2, present: bool) -> (f32, egui::Vec2) {
    let z = ((view.width() - 80.0) / natural.x.max(1.0)).clamp(0.02, if present { 3.0 } else { 1.0 });
    let h = natural.y * z;
    let y = if h > view.height() - 110.0 { view.min.y + 30.0 + h / 2.0 - base.y } else { 0.0 };
    (z, egui::vec2(0.0, y))
}

const ZOOM_MIN: f32 = 0.1;
const ZOOM_MAX: f32 = 4.0;

/// One step of the zoom buttons and keys: ×1.2 in or out, within ZOOM_MIN..=ZOOM_MAX.
fn zoom_step(z: f32, zoom_in: bool) -> f32 {
    (if zoom_in { z * 1.2 } else { z / 1.2 }).clamp(ZOOM_MIN, ZOOM_MAX)
}

/// The pan after zooming from `z0` to `z1` so that the diagram point under `at` stays put; the
/// diagram's center is at `base + pan`.
fn zoom_pan(pan: egui::Vec2, base: egui::Pos2, z0: f32, z1: f32, at: egui::Pos2) -> egui::Vec2 {
    if z0 <= 0.0 {
        return pan;
    }
    let k = z1 / z0;
    let off = at - base - pan;
    pan + off * (1.0 - k)
}

/// The (1-based) line and, when the message has one, column an error points at.
fn error_pos(e: &str) -> Option<(usize, Option<usize>)> {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"(?i)\bat (\d+):(\d+)|\b(?:line|dòng) (\d+)(?:,? (?:col(?:umn)?|cột) (\d+))?").unwrap());
    let c = re.captures(e)?;
    let n = |i: usize| c.get(i).and_then(|m| m.as_str().parse::<usize>().ok());
    match n(1) {
        Some(l) => Some((l, n(2))),
        None => Some((n(3)?, n(4))),
    }
}

/// The version history's size limit: a big file saved once a minute would otherwise grow the
/// history file (written on the UI thread) to hundreds of MB.
const HISTORY_MAX_BYTES: usize = 8 * 1024 * 1024;

/// Drops the oldest unpinned versions while there are more than `keep` of them or all versions
/// together pass `max_bytes`; pinned versions and the newest unpinned one always stay.
fn trim_history(h: &mut Vec<Snap>, keep: usize, max_bytes: usize) {
    loop {
        let unpinned = h.iter().filter(|s| !s.pinned).count();
        let bytes: usize = h.iter().map(|s| s.code.len()).sum();
        if unpinned <= 1 || (unpinned <= keep && bytes <= max_bytes) {
            return;
        }
        match h.iter().position(|s| !s.pinned) {
            Some(i) => {
                h.remove(i);
            }
            None => return,
        }
    }
}

/// Lines the text `new` has that `old` lacks, and the other way round, counted as multisets (a
/// line that only moved counts as neither; trailing spaces are ignored).
fn line_changes(old: &str, new: &str) -> (usize, usize) {
    let mut m: std::collections::HashMap<&str, isize> = std::collections::HashMap::new();
    for l in old.lines() {
        *m.entry(l.trim_end()).or_default() += 1;
    }
    for l in new.lines() {
        *m.entry(l.trim_end()).or_default() -= 1;
    }
    let added = m.values().filter(|v| **v < 0).map(|v| v.unsigned_abs()).sum();
    let removed = m.values().filter(|v| **v > 0).map(|v| v.unsigned_abs()).sum();
    (added, removed)
}

fn is_markdown_path(p: &std::path::Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown"))
}

/// A file the editor opens when dropped on it.
fn is_mermaid_path(p: &std::path::Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| ["mmd", "mermaid", "md", "markdown", "txt"].iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// How long a new render waits for a running one before starting anyway (a hung worker).
const RENDER_PATIENCE: Duration = Duration::from_secs(3);

/// How many recent files the Open menu keeps.
const RECENT_MAX: usize = 10;

/// Puts `p` first in the recent list (once), keeping at most RECENT_MAX.
fn push_recent(list: &mut Vec<PathBuf>, p: PathBuf) {
    list.retain(|x| x != &p);
    list.insert(0, p);
    list.truncate(RECENT_MAX);
}

/// Indices of the samples whose name or diagram keyword contains `q` (any case, spaces ignored).
fn template_matches(q: &str) -> Vec<usize> {
    let norm = |s: &str| s.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_lowercase).collect::<String>();
    let q = norm(q);
    TEMPLATES
        .iter()
        .enumerate()
        .filter(|(_, x)| q.is_empty() || norm(x.0).contains(&q) || x.1.split_whitespace().next().is_some_and(|k| norm(k).contains(&q)))
        .map(|(i, _)| i)
        .collect()
}

/// A literal (not regex) search pattern; case-insensitive unless `case`.
fn find_re(q: &str, case: bool) -> Option<regex::Regex> {
    if q.is_empty() {
        return None;
    }
    regex::RegexBuilder::new(&regex::escape(q)).case_insensitive(!case).build().ok()
}

/// Char ranges of the matches of `q` in `s` (at most 10 000).
fn find_ranges(s: &str, q: &str, case: bool) -> Vec<(usize, usize)> {
    let Some(re) = find_re(q, case) else { return vec![] };
    let (mut bi, mut ci) = (0usize, 0usize);
    let mut out = vec![];
    for m in re.find_iter(s).take(10_000) {
        ci += s[bi..m.start()].chars().count();
        let a = ci;
        ci += s[m.start()..m.end()].chars().count();
        bi = m.end();
        out.push((a, ci));
    }
    out
}

/// `s` with the chars `a..b` replaced by `with`.
fn replace_range(s: &str, a: usize, b: usize, with: &str) -> String {
    let byte = |c: usize| s.char_indices().nth(c).map_or(s.len(), |x| x.0);
    let (x, y) = (byte(a), byte(b.max(a)));
    format!("{}{with}{}", &s[..x], &s[y..])
}

/// Every match of `q` replaced by `with` (taken literally), and how many there were.
fn replace_every(s: &str, q: &str, with: &str, case: bool) -> (String, usize) {
    let Some(re) = find_re(q, case) else { return (s.to_string(), 0) };
    let n = re.find_iter(s).count();
    (re.replace_all(s, regex::NoExpand(with)).into_owned(), n)
}

/// The next (or previous) match index, wrapping around.
fn find_step(cur: usize, n: usize, back: bool) -> usize {
    if n == 0 {
        0
    } else if back {
        (cur + n - 1) % n
    } else {
        (cur + 1) % n
    }
}

/// The first match that starts at or after `at` (wrapping to the first).
fn next_after(ranges: &[(usize, usize)], at: usize) -> usize {
    ranges.iter().position(|r| r.0 >= at).unwrap_or(0)
}

/// The char index of 1-based `col` on 0-based line `line` (clamped to the line).
fn line_col_index(code: &str, line: usize, col: usize) -> usize {
    let start: usize = code.split_inclusive('\n').take(line).map(|s| s.chars().count()).sum();
    let len = code.split_inclusive('\n').nth(line).map_or(0, |s| s.trim_end_matches(['\n', '\r']).chars().count());
    start + col.saturating_sub(1).min(len)
}

/// The Ctrl+G text, "12", "12:5" or "12,5", as (0-based line, 1-based column) in a text of
/// `lines` lines; a line past the end goes to the last one. None for anything else.
fn parse_goto(s: &str, lines: usize) -> Option<(usize, usize)> {
    let s = s.trim();
    let (l, c) = match s.split_once([':', ',']) {
        Some((l, c)) => (l.trim(), Some(c.trim())),
        None => (s, None),
    };
    let l: usize = l.parse().ok()?;
    let c = match c {
        Some(c) => c.parse::<usize>().ok()?.max(1),
        None => 1,
    };
    (lines > 0).then(|| (l.clamp(1, lines) - 1, c))
}

/// The char offset where each line starts (a text ending in `\n` has an empty last line).
fn line_starts(chars: &[char]) -> Vec<usize> {
    std::iter::once(0).chain(chars.iter().enumerate().filter(|(_, c)| **c == '\n').map(|(i, _)| i + 1)).collect()
}

/// The (first, last) lines that chars `a..b` touch; a selection that ends at the very start of a
/// line leaves that line out, as code editors do.
fn touched_lines(starts: &[usize], a: usize, b: usize) -> (usize, usize) {
    let line = |pos: usize| starts.iter().rposition(|&s| s <= pos).unwrap_or(0);
    let (first, mut last) = (line(a), line(b));
    if b > a && last > first && starts[last] == b {
        last -= 1;
    }
    (first, last)
}

/// Ctrl+/: `%% ` put before the non-blank lines that chars `a..b` touch (after their
/// indentation), or taken off when all of them already have it. Returns the text and the
/// selection moved with the edits; None when only blank lines are touched.
fn toggle_comment(code: &str, a: usize, b: usize) -> Option<(String, usize, usize)> {
    let chars: Vec<char> = code.chars().collect();
    let (a, b) = (a.min(b).min(chars.len()), b.max(a).min(chars.len()));
    let starts = line_starts(&chars);
    let (first, last) = touched_lines(&starts, a, b);
    let end_of = |i: usize| starts.get(i + 1).map_or(chars.len(), |&s| s - 1);
    let targets: Vec<usize> = (first..=last).filter(|&i| chars[starts[i]..end_of(i)].iter().any(|c| !c.is_whitespace())).collect();
    if targets.is_empty() {
        return None;
    }
    let indent = |i: usize| chars[starts[i]..end_of(i)].iter().take_while(|c| **c == ' ' || **c == '\t').count();
    let commented = |i: usize| chars[starts[i] + indent(i)..end_of(i)].starts_with(&['%', '%']);
    let undo = targets.iter().all(|&i| commented(i));
    // (at, chars inserted, chars removed), in the original text.
    let edits: Vec<(usize, usize, usize)> = targets
        .iter()
        .map(|&i| {
            let at = starts[i] + indent(i);
            if undo {
                let space = usize::from(chars.get(at + 2) == Some(&' ') && at + 2 < end_of(i));
                (at, 0, 2 + space)
            } else {
                (at, 3, 0)
            }
        })
        .collect();
    let mut out = String::with_capacity(code.len() + 3 * edits.len());
    let mut pos = 0;
    for &(at, ins, rem) in &edits {
        out.extend(&chars[pos..at]);
        if ins > 0 {
            out.push_str("%% ");
        }
        pos = at + rem;
    }
    out.extend(&chars[pos..]);
    let map = |p: usize| -> usize {
        let mut q = p as isize;
        for &(at, ins, rem) in &edits {
            if ins > 0 && p >= at {
                q += ins as isize;
            } else if rem > 0 && p > at {
                q -= (p - at).min(rem) as isize;
            }
        }
        q.max(0) as usize
    };
    Some((out, map(a), map(b)))
}

/// Alt+↑ / Alt+↓: the lines chars `a..b` touch swapped with the line above or below. Returns the
/// text and the selection moved with the lines; None at the top / bottom.
fn move_lines(code: &str, a: usize, b: usize, up: bool) -> Option<(String, usize, usize)> {
    let chars: Vec<char> = code.chars().collect();
    let (a, b) = (a.min(b).min(chars.len()), b.max(a).min(chars.len()));
    let starts = line_starts(&chars);
    let (first, last) = touched_lines(&starts, a, b);
    let mut lines: Vec<String> = code.split('\n').map(str::to_string).collect();
    if (up && first == 0) || (!up && last + 1 >= lines.len()) {
        return None;
    }
    let tail_cr = lines.last().is_some_and(|l| l.ends_with('\r'));
    let (lo, hi) = if up {
        let l = lines.remove(first - 1);
        lines.insert(last, l);
        (first - 1, last)
    } else {
        let l = lines.remove(last + 1);
        lines.insert(first, l);
        (first, last + 1)
    };
    fix_crlf(&mut lines, code.contains("\r\n"), tail_cr, lo, hi);
    // The selection keeps its line and column; one ending at the start of the line moved past
    // it ends where that line now starts (or at the end of the text).
    let (d, at) = (if up { -1isize } else { 1 }, |p: usize| starts.iter().rposition(|&s| s <= p).unwrap_or(0));
    let pos = |p: usize| line_pos(&lines, (at(p) as isize + d) as usize, p - starts[at(p)]);
    Some((lines.join("\n"), pos(a), pos(b)))
}

/// Shift+Alt+↓ / ↑: the lines chars `a..b` touch, copied below themselves; the selection goes
/// with the lower copy (down) or stays on the upper one (up).
fn duplicate_lines(code: &str, a: usize, b: usize, down: bool) -> (String, usize, usize) {
    let chars: Vec<char> = code.chars().collect();
    let (a, b) = (a.min(b).min(chars.len()), b.max(a).min(chars.len()));
    let starts = line_starts(&chars);
    let (first, last) = touched_lines(&starts, a, b);
    let mut lines: Vec<String> = code.split('\n').map(str::to_string).collect();
    let tail_cr = lines.last().is_some_and(|l| l.ends_with('\r'));
    let block: Vec<String> = lines[first..=last].to_vec();
    let k = block.len();
    lines.splice(last + 1..last + 1, block);
    fix_crlf(&mut lines, code.contains("\r\n"), tail_cr, first, last + k);
    let d = if down { k } else { 0 };
    let at = |p: usize| starts.iter().rposition(|&s| s <= p).unwrap_or(0);
    let pos = |p: usize| line_pos(&lines, at(p) + d, p - starts[at(p)]);
    (lines.join("\n"), pos(a), pos(b))
}

/// In a CRLF text, lines `lo..=hi` after a line command: those now in the middle end in `\r`
/// and the one now last ends like the old last line did, so no line endings get mixed.
fn fix_crlf(lines: &mut [String], crlf: bool, tail_cr: bool, lo: usize, hi: usize) {
    if !crlf {
        return;
    }
    let n = lines.len();
    for (i, l) in lines.iter_mut().enumerate().take(hi + 1).skip(lo) {
        let want = if i + 1 == n { tail_cr } else { true };
        if want && !l.ends_with('\r') {
            l.push('\r');
        } else if !want && l.ends_with('\r') {
            l.pop();
        }
    }
}

/// The char offset of `col` on line `line` of `lines` (clamped to the line's text, before any
/// `\r`); past the last line, the end of the text.
fn line_pos(lines: &[String], line: usize, col: usize) -> usize {
    let start: usize = lines.iter().take(line).map(|l| l.chars().count() + 1).sum();
    match lines.get(line) {
        Some(l) => start + col.min(l.trim_end_matches('\r').chars().count()),
        None => start.saturating_sub(1),
    }
}

/// The scale `pixmap` really draws at: `scale`, made smaller when the picture would pass
/// PIXMAP_MAX pixels on a side (GPU texture and memory limits).
fn capped_scale(size: egui::Vec2, scale: f32) -> f32 {
    // The cap comes last: a texture over the GPU's limit is a panic.
    scale.max(0.05).min(PIXMAP_MAX / size.x.max(size.y).max(1.0))
}

/// The longest side, in pixels, of a picture drawn from an SVG.
const PIXMAP_MAX: f32 = 8000.0;

/// Files larger than this are not opened (the editor lays the whole text out every frame).
const OPEN_MAX_BYTES: u64 = 5 * 1024 * 1024;

/// (editor, splitter grab area, preview) in `avail`: the editor takes `ratio` of the width, or of
/// the height when `stacked`; none of it in full-screen view.
fn split_rects(avail: egui::Rect, stacked: bool, ratio: f32, present: bool) -> (egui::Rect, egui::Rect, egui::Rect) {
    if present {
        return (egui::Rect::from_min_size(avail.min, egui::vec2(0.0, avail.height())), egui::Rect::NOTHING, avail);
    }
    if stacked {
        let h = (avail.height() * ratio).round();
        let ed = egui::Rect::from_min_size(avail.min, egui::vec2(avail.width(), h));
        let split = egui::Rect::from_min_size(egui::pos2(avail.min.x, avail.min.y + h - 3.0), egui::vec2(avail.width(), 7.0));
        let pv = egui::Rect::from_min_max(egui::pos2(avail.min.x, avail.min.y + h + 1.0), avail.max);
        (ed, split, pv)
    } else {
        let w = (avail.width() * ratio).round();
        let ed = egui::Rect::from_min_size(avail.min, egui::vec2(w, avail.height()));
        let split = egui::Rect::from_min_size(egui::pos2(avail.min.x + w - 3.0, avail.min.y), egui::vec2(7.0, avail.height()));
        let pv = egui::Rect::from_min_max(egui::pos2(avail.min.x + w + 1.0, avail.min.y), avail.max);
        (ed, split, pv)
    }
}

/// The find/replace bar over the editor.
#[derive(Default)]
struct Find {
    q: String,
    with: String,
    case: bool,
    replace: bool,
    cur: usize,
    /// Put the keyboard in the search box next frame.
    focus: bool,
    /// Scroll the current match into view next frame.
    reveal: bool,
}

fn ago(at: i64) -> String {
    let now = chrono::Local::now().timestamp();
    let d = (now - at).max(0);
    match d {
        0..=59 => t("vừa xong").to_string(),
        60..=3599 => crate::i18n::tf(format!("{} phút trước", d / 60)),
        3600..=86_399 => crate::i18n::tf(format!("{} giờ trước", d / 3600)),
        _ => chrono::DateTime::from_timestamp(at, 0).map(|x| x.with_timezone(&chrono::Local).format("%d/%m %H:%M").to_string()).unwrap_or_default(),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Side {
    Code,
    Config,
    History,
    /// Nodes, participants… of the diagram; a click goes to the line.
    Outline,
}

pub struct Mermaid {
    code: String,
    /// Which diagram of a Markdown file is shown (0-based; see [`block_at`]).
    block: usize,
    /// The text now belongs to another file: the editor's undo steps of the old one go.
    undo_reset: bool,
    path: Option<PathBuf>,
    dirty: bool,
    split: f32,
    /// Text changed at; rendering waits 250 ms after the last key.
    changed_at: Option<Instant>,
    seq: u64,
    rx: Option<Receiver<Job>>,
    svg: String,
    svg_bg: [u8; 4],
    natural: egui::Vec2,
    tex: Option<egui::TextureHandle>,
    tex_scale: f32,
    error: Option<String>,
    error_open: bool,
    zoom: f32,
    fit: bool,
    look: Option<Look>,
    /// A message for the app's toast (true: an error), handed to `kit::toast` at the end of `ui`.
    status: Option<(String, bool)>,
    dialog: Option<Receiver<(&'static str, Option<PathBuf>)>>,
    pan: egui::Vec2,
    theme: String,
    config: String,
    /// Auto render off: only "Vẽ" / Ctrl+Enter redraws.
    manual: bool,
    side: Side,
    history: Vec<Snap>,
    last_snap: Option<Instant>,
    present: bool,
    png_scale: f32,
    transparent: bool,
    render_ms: u128,
    /// "Vẽ" was pressed.
    force: bool,
    /// Clickable shapes of the current diagram.
    hits: Vec<(egui::Rect, usize)>,
    /// A line to select in the editor (a shape or an error was clicked), or with a column, a
    /// place to put the cursor.
    goto: Option<(usize, Option<usize>)>,
    flash: Option<(usize, Instant)>,
    ai_open: bool,
    ai_ask: String,
    /// Change the current diagram instead of starting over.
    ai_edit: bool,
    /// The request under way changes the open diagram (the file stays open) instead of starting one.
    ai_keep: bool,
    /// The file and text the request was made for: an answer never goes into another one.
    ai_for: (Option<PathBuf>, String),
    /// The diagram of that text it was made for.
    ai_block: usize,
    ai_rx: Option<Receiver<Result<String, String>>>,
    ai_at: Option<Instant>,
    /// The open completion list in the editor.
    comp: Option<CompState>,
    /// Esc closed the list: it stays shut until the next edit.
    comp_quiet: bool,
    /// Editor above the diagram (split_v of the height) instead of beside it (split of the width).
    stacked: bool,
    split_v: f32,
    recent: Vec<PathBuf>,
    find: Option<Find>,
    /// The filter in the Samples menu.
    tpl_q: String,
    /// The code editor's widget id, for the Insert menu (set once the editor is drawn).
    editor_id: Option<egui::Id>,
    /// After a goto, select these chars instead of the whole line (an inserted placeholder).
    sel_after: Option<(usize, usize)>,
    /// The Outline tab: its filter, the text it was built from and its rows.
    outline_q: String,
    outline_cache: Option<(String, Vec<OutlineItem>)>,
    /// The outline row under the pointer: its shapes are outlined in the diagram.
    outline_hover: Option<usize>,
    /// A question waiting for an answer (unsaved changes, clear history, file changed on disk).
    confirm: Option<Confirm>,
    /// The file's modified time when it was last opened or saved here (None: not known).
    disk_mtime: Option<std::time::SystemTime>,
    /// The saved state / version history file could not be read or parsed at start: it is kept
    /// as it is and never written in this run.
    saved_blocked: bool,
    hist_blocked: bool,
    /// When the running full render started: a new one waits for it (up to RENDER_PATIENCE).
    render_at: Option<Instant>,
    /// The editor's caret while it has the keyboard: (0-based line, 1-based column, chars
    /// selected). Reset every frame; the status line shows it and the preview outlines the line's
    /// shapes.
    caret: Option<(usize, usize, usize)>,
    /// History rows' "+a −b" against the current text: (the text they were counted for,
    /// (version time, version length) → counts).
    hist_diff: (String, std::collections::HashMap<(i64, usize), (usize, usize)>),
    /// The one-click repair for the text it was worked out for.
    fix_for: Option<(String, Option<(&'static str, String)>)>,
    /// The Ctrl+G bar: its text and whether it takes the keyboard next frame.
    goto_q: Option<(String, bool)>,
    /// When the open file's time on disk was last looked at (auto reload), and the worker's
    /// answer (the file and its time) while it is out: a stat on a slow drive must not stall frames.
    disk_check: Option<Instant>,
    disk_rx: Option<Receiver<(PathBuf, Option<std::time::SystemTime>)>>,
    /// A PNG being made on a worker (copy or export): up to 8000 px a side takes seconds.
    png_rx: Option<Receiver<Result<PngDone, String>>>,
    /// The open file read at start on a worker (a slow or network drive must not hold up the
    /// window); until it is in, unsaved and changed-on-disk are not known.
    boot: Option<Boot>,
}

/// A finished PNG: pixels for the clipboard, or the note for a written file.
enum PngDone {
    Copy(egui::ColorImage),
    Saved(String),
}

/// The start-up read of the open file: (its text, modified time), None when it cannot be read.
type BootRead = Option<(String, Option<std::time::SystemTime>)>;

struct Boot {
    rx: Receiver<BootRead>,
    /// The file read, the text shown at start and whether that text is a sample (none was kept).
    path: PathBuf,
    start: String,
    blank: bool,
    at: Instant,
}

/// How long Save or opening another file waits for the start-up read before asking anyway.
const BOOT_WAIT: Duration = Duration::from_secs(2);

/// The open file's text, read after start, against the text shown since: (text to show instead,
/// unsaved). A sample shown because nothing was kept gives way to the file's own text when
/// nothing was typed since, and never counts as unsaved (Save would write it over the file).
fn boot_merge(start: &str, now: &str, blank: bool, file: &str) -> (Option<String>, bool) {
    if blank && now == start {
        return (Some(file.to_string()).filter(|f| !f.trim().is_empty()), false);
    }
    (None, file != now)
}

/// Reads the open file for [`Boot`] (one too large to open counts as unreadable).
fn boot_read(p: &std::path::Path) -> BootRead {
    let n = std::fs::metadata(p).ok()?.len();
    if n > OPEN_MAX_BYTES {
        return None;
    }
    std::fs::read_to_string(p).ok().map(|f| (f, mtime(p)))
}

/// What replaces the text once the user agrees.
enum Pending {
    /// (text, starts an untitled diagram)
    Code(String, bool),
    Open(PathBuf),
}

/// The questions the editor asks before doing something that cannot be undone.
enum Confirm {
    /// The open file has unsaved changes and something would replace the text.
    Replace(Pending),
    /// Clear the unpinned versions.
    ClearHistory,
    /// Save over a file that changed on disk since it was opened or saved here.
    Overwrite(PathBuf),
}

/// May an AI answer replace the text in place? Only a change of the diagram that was sent, still
/// open and untouched: another file opened or words typed since would be overwritten.
fn answer_fits(edit: bool, sent: &(Option<PathBuf>, String), path: Option<&std::path::Path>, code: &str) -> bool {
    edit && sent.0.as_deref() == path && sent.1 == code
}

/// True when the file's time on disk is known to differ from the one seen at open/save.
fn changed_on_disk(known: Option<std::time::SystemTime>, now: Option<std::time::SystemTime>) -> bool {
    matches!((known, now), (Some(a), Some(b)) if a != b)
}

fn mtime(p: &std::path::Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

/// Reads a saved-state file through [`crate::theme::load_or_keep`]: one that cannot be read
/// (locked, no permission) or does not parse comes back `blocked` with the default value, copied
/// to `<name>.bad-<ms>` when it was broken and `backup` is on, and must not be written in this
/// run. A file an editor saved with a BOM still parses.
fn load_json<T: serde::de::DeserializeOwned + Default>(path: &std::path::Path, backup: bool) -> crate::theme::Kept<T> {
    if let Ok(text) = std::fs::read_to_string(path) {
        if let Some(Ok(value)) = text.strip_prefix('\u{feff}').map(serde_json::from_str::<T>) {
            return crate::theme::Kept { value, problem: None, blocked: false, copy: None };
        }
    }
    crate::theme::load_or_keep(path, backup)
}

/// An open completion list: the matches, the highlighted one, and the text it replaces
/// (char indices `start..end`; equal for an insert at the cursor).
struct CompState {
    items: Vec<(usize, &'static Comp)>,
    sel: usize,
    end: usize,
    explicit: bool,
}

impl CompState {
    /// Where the list hangs from: the earliest text an item replaces.
    fn anchor(&self) -> usize {
        self.items.iter().map(|x| x.0).min().unwrap_or(self.end)
    }
}

impl Mermaid {
    pub fn new() -> Self {
        let saved: crate::theme::Kept<Saved> = load_json(&saved_path(), !shot_mode() && !cfg!(test));
        let (s, saved_blocked) = (saved.value, saved.blocked);
        // No text kept (a lost or cleared store): a sample until the open file's own text is in.
        let blank = s.code.trim().is_empty();
        let code = if blank { tpl_text(&TEMPLATES[0]).to_string() } else { s.code };
        let restored = code.clone();
        let code = std::env::var("DEVSUITE_NATIVE_MERMAID").ok().and_then(|n| TEMPLATES.iter().find(|x| x.0.eq_ignore_ascii_case(&n)).map(|x| tpl_text(x).to_string())).unwrap_or(code);
        let hist: crate::theme::Kept<Vec<Snap>> = load_json(&history_path(), !shot_mode() && !cfg!(test));
        let (history, hist_blocked) = (hist.value, hist.blocked);
        // A file that could not be read is left as it is for this run: say why (and where a broken
        // one was copied).
        let status = saved.problem.or(hist.problem).map(|problem| (crate::i18n::tf(format!("{problem}. File này sẽ không bị ghi đè trong lần chạy này.")), true));
        // Test switches: DEVSUITE_NATIVE_MERMAID_THEME / _SIDE.
        let theme = std::env::var("DEVSUITE_NATIVE_MERMAID_THEME").ok().or(s.theme).unwrap_or_else(|| "auto".into());
        let side = match std::env::var("DEVSUITE_NATIVE_MERMAID_SIDE").as_deref() {
            Ok("config") => Side::Config,
            Ok("history") => Side::History,
            Ok("outline") => Side::Outline,
            _ => Side::Code,
        };
        // The restored text may hold edits never saved to the open file: the file is read on a
        // worker and compared (see settle_boot), so they count as unsaved and later disk changes
        // are noticed. A test switch replaced the text: it is not the file's.
        let boot = s.path.clone().filter(|_| code == restored).map(|path| {
            let (tx, rx) = channel();
            let p = path.clone();
            std::thread::spawn(move || {
                let _ = tx.send(boot_read(&p));
            });
            Boot { rx, path, start: code.clone(), blank, at: Instant::now() }
        });
        Self {
            code,
            block: 0,
            undo_reset: false,
            path: s.path,
            dirty: false,
            // A hand-edited or broken value would push the preview off screen.
            split: s.split.filter(|x| (0.15..=0.8).contains(x)).unwrap_or(0.4),
            changed_at: Some(Instant::now() - Duration::from_secs(1)),
            seq: 0,
            rx: None,
            svg: String::new(),
            svg_bg: [255, 255, 255, 255],
            natural: egui::Vec2::ZERO,
            tex: None,
            tex_scale: 1.0,
            error: None,
            error_open: false,
            zoom: 1.0,
            fit: true,
            look: None,
            status,
            dialog: None,
            pan: egui::Vec2::ZERO,
            theme,
            config: s.config.unwrap_or_else(|| DEFAULT_CONFIG.to_string()),
            manual: s.manual,
            side,
            history,
            last_snap: None,
            present: false,
            png_scale: s.png_scale.filter(|x| (1.0..=4.0).contains(x)).unwrap_or(2.0),
            transparent: s.transparent,
            comp: None,
            comp_quiet: false,
            stacked: s.stacked,
            split_v: s.split_v.filter(|x| (0.15..=0.85).contains(x)).unwrap_or(0.45),
            recent: s.recent,
            find: None,
            tpl_q: String::new(),
            editor_id: None,
            sel_after: None,
            outline_q: String::new(),
            outline_cache: None,
            outline_hover: None,
            confirm: None,
            disk_mtime: None,
            fix_for: None,
            goto_q: None,
            disk_check: None,
            disk_rx: None,
            png_rx: None,
            boot,
            saved_blocked,
            hist_blocked,
            render_at: None,
            caret: None,
            hist_diff: Default::default(),
            render_ms: 0,
            force: false,
            hits: vec![],
            goto: None,
            flash: None,
            ai_open: std::env::var("DEVSUITE_NATIVE_MERMAID_AI").is_ok(),
            ai_ask: std::env::var("DEVSUITE_NATIVE_MERMAID_AI").unwrap_or_default(),
            ai_edit: false,
            ai_keep: false,
            ai_for: Default::default(),
            ai_block: 0,
            ai_rx: None,
            ai_at: None,
        }
    }

    /// Takes the start-up read of the open file once it is in (waiting up to `wait`): the text
    /// counts as unsaved when it differs from the file, a sample gives way to the file's text,
    /// and the file's time is known for auto reload and the overwrite check.
    fn settle_boot(&mut self, wait: Duration) {
        use std::sync::mpsc::{RecvTimeoutError, TryRecvError};
        let Some(b) = &self.boot else { return };
        let got = if wait.is_zero() {
            match b.rx.try_recv() {
                Ok(r) => r,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => None,
            }
        } else {
            match b.rx.recv_timeout(wait) {
                Ok(r) => r,
                Err(RecvTimeoutError::Timeout) => return,
                Err(RecvTimeoutError::Disconnected) => None,
            }
        };
        let Some(b) = self.boot.take() else { return };
        // Another file or a new diagram since: the read no longer speaks for the text.
        let Some((file, m)) = got.filter(|_| self.path.as_ref() == Some(&b.path)) else { return };
        let (text, dirty) = boot_merge(&b.start, &self.code, b.blank, &file);
        if let Some(text) = text {
            self.code = text;
            // Ctrl+Z must not bring the sample back under the file's name.
            self.undo_reset = true;
            self.fit = true;
            self.changed_at = Some(Instant::now() - Duration::from_secs(1));
            self.persist();
        }
        self.dirty = dirty;
        self.disk_mtime = m;
    }

    /// Saves the state soon (debounced, on a worker thread): this runs on every keystroke.
    fn persist(&self) {
        if shot_mode() || self.saved_blocked {
            return;
        }
        let Some(t) = self.saved_json() else { return };
        if SAVED_WRITE.put(t) {
            std::thread::spawn(|| {
                std::thread::sleep(SAVE_DELAY);
                SAVED_WRITE.flush(|t| {
                    let _ = crate::theme::write_atomic(&saved_path(), t);
                });
            });
        }
    }

    /// Saves the state right away (exit, backup).
    fn persist_now(&self) {
        if shot_mode() || self.saved_blocked {
            return;
        }
        if let Some(t) = self.saved_json() {
            SAVED_WRITE.now(&t, |t| {
                let _ = crate::theme::write_atomic(&saved_path(), t);
            });
        }
    }

    fn saved_json(&self) -> Option<String> {
        let s = Saved {
            code: self.code.clone(),
            path: self.path.clone(),
            split: Some(self.split),
            theme: Some(self.theme.clone()),
            config: Some(self.config.clone()),
            manual: self.manual,
            png_scale: Some(self.png_scale),
            transparent: self.transparent,
            stacked: self.stacked,
            split_v: Some(self.split_v),
            recent: self.recent.clone(),
        };
        serde_json::to_string(&s).ok()
    }

    fn save_history(&self) {
        if shot_mode() || self.hist_blocked {
            return;
        }
        if let Ok(t) = serde_json::to_string(&self.history) {
            let _ = crate::theme::write_atomic(&history_path(), &t);
        }
    }

    /// Keeps the current text as a version (unless it is the latest one already).
    fn snapshot(&mut self, pinned: bool) {
        if self.code.trim().is_empty() || self.history.last().is_some_and(|s| s.code == self.code) {
            if pinned {
                if let Some(s) = self.history.last_mut() {
                    s.pinned = true;
                    self.save_history();
                }
            }
            return;
        }
        self.history.push(Snap { at: chrono::Local::now().timestamp(), code: self.code.clone(), pinned });
        // Keep pinned versions and the latest 100 others, within HISTORY_MAX_BYTES.
        trim_history(&mut self.history, 100, HISTORY_MAX_BYTES);
        self.last_snap = Some(Instant::now());
        self.save_history();
    }

    pub fn on_exit(&self) {
        self.persist_now();
    }

    /// The text with only the shown diagram in it (see [`only_block`]).
    fn view(&self) -> std::borrow::Cow<'_, str> {
        only_block(&self.code, self.block)
    }

    /// Shows diagram `n` of a Markdown file; `jump` also takes the editor to it.
    fn pick_block(&mut self, n: usize, jump: bool) {
        self.block = n;
        self.outline_cache = None;
        self.outline_hover = None;
        self.fix_for = None;
        // Nothing of the other diagram stays: it would be exported under this one's name when this
        // one has an error, and a render still under way is of the other one.
        self.seq += 1;
        self.rx = None;
        self.tex = None;
        self.svg.clear();
        self.natural = egui::Vec2::ZERO;
        self.hits.clear();
        self.error = None;
        self.fit = true;
        self.pan = egui::Vec2::ZERO;
        self.changed_at = Some(Instant::now() - Duration::from_secs(1));
        self.force = true;
        if jump {
            let line = header_index(&diagram_lines(&self.view())).or_else(|| block_at(&self.code, n).map(|b| b.0));
            self.goto = line.map(|l| (l, None));
            self.sel_after = None;
        }
    }

    /// Starts drawing the current text (and pixels at `scale`) on a worker thread.
    fn render(&mut self, ctx: &egui::Context, look: &Look, scale: f32) {
        self.render_at = Some(Instant::now());
        self.seq += 1;
        let seq = self.seq;
        let code = self.view().into_owned();
        let (tx, rx) = channel();
        self.rx = Some(rx);
        let ctx = ctx.clone();
        let look = look.clone();
        std::thread::spawn(move || {
            let t0 = Instant::now();
            let result = to_svg(&code, &look).and_then(|(svg, bg)| raster(&svg, scale, Some(bg)).map(|(img, n)| (svg, img, n, bg)));
            let ms = t0.elapsed().as_millis();
            let hits = result.as_ref().ok().map(|(svg, ..)| hit_map(svg, &code));
            let _ = tx.send(Job { seq, result, ms, hits });
            ctx.request_repaint();
        });
    }

    /// Re-rasterizes the current SVG at a new scale (zoom change), keeping the text as is.
    fn reraster(&mut self, ctx: &egui::Context, scale: f32) {
        if self.svg.is_empty() {
            return;
        }
        self.seq += 1;
        let seq = self.seq;
        let svg = self.svg.clone();
        let bg = self.svg_bg;
        let (tx, rx) = channel();
        self.rx = Some(rx);
        let ctx = ctx.clone();
        let ms = self.render_ms;
        std::thread::spawn(move || {
            let result = raster(&svg, scale, Some(bg)).map(|(img, n)| (svg, img, n, bg));
            let _ = tx.send(Job { seq, result, ms, hits: None });
            ctx.request_repaint();
        });
        self.tex_scale = scale;
    }

    fn ai_start(&mut self, fix: bool) {
        self.ai_keep = self.ai_edit || fix;
        self.ai_for = (self.path.clone(), self.code.clone());
        self.ai_block = self.block;
        // Of a Markdown file only the diagram goes out, and only the diagram is replaced.
        let current = (self.ai_edit || fix).then(|| block_text(&self.code, self.block));
        let first = block_at(&self.code, self.block).map_or(0, |b| b.0 + 1);
        let error = if fix { self.error.as_ref().map(|e| shift_lines(e, first)) } else { None };
        let prompt = ai_prompt(if fix { "" } else { &self.ai_ask }, current.as_deref(), error.as_deref());
        let (tx, rx) = channel();
        self.ai_rx = Some(rx);
        self.ai_at = Some(Instant::now());
        std::thread::spawn(move || {
            let _ = tx.send(ai_run(&prompt));
        });
    }

    fn set_code(&mut self, code: &str, as_new: bool) {
        // The text being replaced goes into the history first.
        self.snapshot(false);
        self.code = code.to_string();
        if as_new {
            self.path = None;
            self.block = 0;
        }
        self.dirty = as_new;
        self.fit = true;
        self.pan = egui::Vec2::ZERO;
        self.changed_at = Some(Instant::now() - Duration::from_secs(1));
        self.persist();
    }

    fn ask(&mut self, kind: &'static str, name: String) {
        if self.dialog.is_some() {
            return;
        }
        let (tx, rx) = channel();
        self.dialog = Some(rx);
        let start = self.path.as_ref().and_then(|p| p.parent().map(|d| d.to_path_buf()));
        std::thread::spawn(move || {
            let mut d = rfd::FileDialog::new();
            if let Some(s) = start {
                d = d.set_directory(s);
            }
            let p = match kind {
                "open" => d.set_title("Open Mermaid file").add_filter("Mermaid", &["mmd", "mermaid", "md", "txt"]).add_filter("All files", &["*"]).pick_file(),
                "svg" => d.set_title(t("Xuất SVG")).set_file_name(&name).add_filter("SVG", &["svg"]).save_file(),
                "png" => d.set_title(t("Xuất PNG")).set_file_name(&name).add_filter("PNG", &["png"]).save_file(),
                _ => d.set_title(t("Lưu thành")).set_file_name(&name).add_filter("Mermaid", &["mmd"]).save_file(),
            };
            let _ = tx.send((kind, p));
        });
    }

    /// Sample diagram names (command palette).
    pub fn template_names() -> Vec<&'static str> {
        TEMPLATES.iter().map(|t| t.0).collect()
    }

    /// Replaces the text with a sample (command palette); the old text goes into the history.
    pub fn use_template(&mut self, name: &str) {
        if let Some(x) = TEMPLATES.iter().find(|t| t.0 == name) {
            self.request(Pending::Code(tpl_text(x).to_string(), true));
        }
    }

    /// Opens a .mmd file (from Code or OneDrive); asks first when the open file has unsaved changes.
    pub fn open_file(&mut self, p: PathBuf) {
        self.request(Pending::Open(p));
    }

    /// Replaces the text, after asking when the open file has unsaved changes.
    fn request(&mut self, what: Pending) {
        // Still reading the open file at start: unsaved is not known, so ask.
        self.settle_boot(BOOT_WAIT);
        if (self.dirty || self.boot.is_some()) && self.path.is_some() {
            self.confirm = Some(Confirm::Replace(what));
        } else {
            self.apply(what);
        }
    }

    fn apply(&mut self, what: Pending) {
        // A question about saving the text that goes now would write the new one over its file.
        if matches!(self.confirm, Some(Confirm::Overwrite(_))) {
            self.confirm = None;
        }
        match what {
            Pending::Code(c, as_new) => {
                self.set_code(&c, as_new);
                if as_new {
                    self.disk_mtime = None;
                }
            }
            Pending::Open(p) => {
                self.load_file(p);
            }
        }
    }

    /// Reads `p` into the editor; false (and a toast saying why) when it could not.
    fn load_file(&mut self, p: PathBuf) -> bool {
        // A huge file (a log or dump picked by mistake) would freeze the editor.
        if let Some(n) = std::fs::metadata(&p).ok().map(|m| m.len()).filter(|&n| n > OPEN_MAX_BYTES) {
            self.status = Some((crate::i18n::tf(format!("File quá lớn để mở: {:.1} MB (tối đa 5 MB)", n as f64 / 1_048_576.0)), true));
            return false;
        }
        match std::fs::read_to_string(&p) {
            Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
                self.status = Some((t("Không mở được: file không phải văn bản UTF-8").to_string(), true));
                false
            }
            Ok(t) => {
                // This read is newer than the start-up one and any auto-reload look under way.
                self.boot = None;
                self.disk_rx = None;
                self.set_code(&t, false);
                if self.path.as_ref() != Some(&p) {
                    // Ctrl+Z must not bring the previous file's text back under this file's name.
                    self.undo_reset = true;
                    self.block = 0;
                }
                push_recent(&mut self.recent, p.clone());
                self.disk_mtime = mtime(&p);
                self.path = Some(p);
                self.dirty = false;
                self.persist();
                true
            }
            Err(e) => {
                self.status = Some((crate::i18n::tf(format!("Không mở được: {e}")), true));
                false
            }
        }
    }

    /// The open file changed on disk while nothing here is unsaved: read it again, as code
    /// editors do, keeping the view. Looked at most once a second, on frames that run anyway.
    fn reload_if_changed(&mut self, ctx: &egui::Context) {
        let got = match self.disk_rx.as_ref().map(|r| r.try_recv()) {
            Some(Ok(x)) => Some(x),
            Some(Err(std::sync::mpsc::TryRecvError::Empty)) => return,
            _ => None,
        };
        if got.is_some() || self.disk_rx.is_some() {
            self.disk_rx = None;
        }
        if self.dirty || self.confirm.is_some() {
            return;
        }
        let Some(p) = self.path.clone() else { return };
        let Some((asked, seen)) = got else {
            if self.disk_check.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
                return;
            }
            self.disk_check = Some(Instant::now());
            let (tx, rx) = channel();
            self.disk_rx = Some(rx);
            let (known, ctx) = (self.disk_mtime, ctx.clone());
            std::thread::spawn(move || {
                let seen = mtime(&p);
                let changed = changed_on_disk(known, seen);
                let _ = tx.send((p, seen));
                // Only a change wakes the window; an idle one stays idle.
                if changed {
                    ctx.request_repaint();
                }
            });
            return;
        };
        // Another file opened, or the time seen at open/save moved, while the worker looked.
        if asked != p || !changed_on_disk(self.disk_mtime, seen) {
            return;
        }
        let (fit, pan, zoom) = (self.fit, self.pan, self.zoom);
        let name = p.file_name().map_or_else(|| p.display().to_string(), |s| s.to_string_lossy().into_owned());
        if self.load_file(p) {
            (self.fit, self.pan, self.zoom) = (fit, pan, zoom);
            self.note(crate::i18n::tf(format!("Đã tải lại {name}: file vừa thay đổi trên đĩa")));
        } else {
            // Unreadable now (too large, not UTF-8): say so once, not every second.
            self.disk_mtime = seen;
        }
    }

    fn base_name(&self) -> String {
        self.path.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "diagram".into())
    }

    /// Saves to `p`; asks first when `p` is the open file and it changed on disk meanwhile.
    /// True once the text is written.
    fn save_to(&mut self, p: PathBuf) -> bool {
        // The start-up read not in yet: whether the file changed is not known, so ask.
        self.settle_boot(BOOT_WAIT);
        if self.path.as_ref() == Some(&p) && (changed_on_disk(self.disk_mtime, mtime(&p)) || self.boot.as_ref().is_some_and(|b| b.path == p)) {
            self.confirm = Some(Confirm::Overwrite(p));
            return false;
        }
        self.write_file(p)
    }

    /// Writes the text to `p` (whole or not at all: a temp file renamed over it).
    /// True when that worked.
    fn write_file(&mut self, p: PathBuf) -> bool {
        match crate::theme::write_atomic(&p, &self.code) {
            Ok(()) => {
                if self.boot.as_ref().is_some_and(|b| b.path == p) {
                    self.boot = None;
                }
                // A look taken before this write would read our own save as a change on disk.
                self.disk_rx = None;
                self.status = Some((crate::i18n::tf(format!("Đã lưu {}", p.display())), false));
                push_recent(&mut self.recent, p.clone());
                self.disk_mtime = mtime(&p);
                self.path = Some(p);
                self.dirty = false;
                self.snapshot(false);
                self.persist();
                true
            }
            Err(e) => {
                self.status = Some((crate::i18n::tf(format!("Không lưu được: {e}")), true));
                false
            }
        }
    }

    /// The page color under an exported PNG: the theme's, or none.
    fn export_bg(&self) -> Option<[u8; 4]> {
        if self.transparent {
            None
        } else {
            Some(self.svg_bg)
        }
    }

    /// The SVG to export: with the theme background, or without it.
    fn export_svg(&self) -> String {
        if self.transparent { transparent_svg(&self.svg) } else { self.svg.clone() }
    }

    /// Makes the export PNG on a worker (`to`: the file to write, else the clipboard), so a big
    /// diagram does not freeze the window; one at a time.
    fn png_job(&mut self, ctx: &egui::Context, to: Option<PathBuf>) {
        if self.png_rx.is_some() {
            self.note(t("Đang tạo ảnh PNG, đợi chút…"));
            return;
        }
        let (svg, scale, bg) = (self.export_svg(), self.png_scale, self.export_bg());
        let (tx, rx) = channel();
        self.png_rx = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let r = match to {
                Some(p) => pixmap(&svg, scale, bg).and_then(|(pm, _)| pm.save_png(&p).map_err(|e| e.to_string())).map(|()| PngDone::Saved(crate::i18n::tf(format!("Đã xuất {}", p.display())))),
                None => raster(&svg, scale, bg).map(|(img, _)| PngDone::Copy(img)),
            };
            let _ = tx.send(r);
            ctx.request_repaint();
        });
    }

    /// Copies the diagram to the clipboard as a PNG image.
    fn copy_image(&mut self, ctx: &egui::Context) {
        self.png_job(ctx, None);
    }

    /// Hands a finished PNG over: to the clipboard, or a note that the file was written.
    fn png_poll(&mut self, ctx: &egui::Context) {
        let r = match self.png_rx.as_ref().map(|r| r.try_recv()) {
            Some(Ok(r)) => r,
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => Err(t("Không tạo được ảnh PNG").to_string()),
            _ => return,
        };
        self.png_rx = None;
        match r {
            Ok(PngDone::Copy(img)) => {
                ctx.copy_image(img);
                self.note(t("Đã copy ảnh vào clipboard"));
            }
            Ok(PngDone::Saved(m)) => self.note(m),
            Err(e) => self.status = Some((crate::i18n::tf(format!("Không xuất được: {e}")), true)),
        }
    }

    fn dialog_done(&mut self, ctx: &egui::Context, kind: &str, p: PathBuf) {
        match kind {
            "open" => self.open_file(p),
            "svg" => {
                self.status = Some(match crate::theme::write_atomic(&p, &self.export_svg()) {
                    Ok(()) => (crate::i18n::tf(format!("Đã xuất {}", p.display())), false),
                    Err(e) => (crate::i18n::tf(format!("Không xuất được: {e}")), true),
                });
            }
            "png" => self.png_job(ctx, Some(p)),
            _ => {
                self.save_to(p);
            }
        }
    }

    /// The mermaid.live editor state as a `#base64:` link.
    fn live_link(&self) -> String {
        use base64::Engine;
        let cfg = live_config(&self.config, &self.theme);
        let state = serde_json::json!({ "code": block_text(&self.code, self.block), "mermaid": serde_json::to_string_pretty(&cfg).unwrap_or_default(), "autoSync": true, "updateDiagram": true });
        format!("https://mermaid.live/edit#base64:{}", base64::engine::general_purpose::STANDARD.encode(state.to_string()))
    }

    fn ink_link(&self, kind: &str) -> String {
        use base64::Engine;
        format!("https://mermaid.ink/{kind}/{}", base64::engine::general_purpose::URL_SAFE.encode(block_text(&self.code, self.block)))
    }

    fn note(&mut self, m: impl Into<String>) {
        self.status = Some((m.into(), false));
    }

    /// Puts a palette snippet on its own line after the editor's cursor (the end without one),
    /// shows the Code tab there and selects the snippet's placeholder.
    fn insert_snippet(&mut self, ctx: &egui::Context, text: &str) {
        let cursor: Option<usize> = self.editor_id.and_then(|id| egui::TextEdit::load_state(ctx, id)).and_then(|st| st.cursor.char_range()).map(|r| r.primary.index.into());
        let (code, a, b) = insert_in_block(&self.code, self.block, cursor, text);
        self.code = code;
        let line = self.code.chars().take(a).filter(|&c| c == '\n').count();
        self.goto = Some((line, None));
        self.sel_after = Some((a, b));
        self.side = Side::Code;
        self.present = false;
        self.dirty = true;
        self.changed_at = Some(Instant::now());
        self.persist();
    }

    /// The Outline tab: the diagram's nodes, participants, classes… (filterable); a click selects
    /// the line in the editor, hovering a row outlines its shapes in the diagram.
    fn outline_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        if self.outline_cache.as_ref().is_none_or(|c| c.0 != self.code) {
            self.outline_cache = Some((self.code.clone(), outline(&self.view())));
        }
        let items = self.outline_cache.as_ref().map(|c| c.1.clone()).unwrap_or_default();
        let mut jump = None;
        let mut hover = None;
        egui::Frame::new().inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
            // The count ends where the rows' own right column does; the box takes the rest.
            let shown = outline_filter(&items, &self.outline_q).len();
            let count = if self.outline_q.trim().is_empty() { format!("{}", items.len()) } else { format!("{shown} / {}", items.len()) };
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 30.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(8.0);
                ui.label(RichText::new(count).size(11.5).color(p.fg3));
                ui.add(egui::TextEdit::singleline(&mut self.outline_q).align(egui::Align2::LEFT_CENTER).hint_text(t("Lọc nút, participant…")).desired_width(ui.available_width().max(80.0)).min_size(egui::vec2(0.0, 30.0)).margin(egui::Margin::symmetric(8, 7)));
            });
            ui.add_space(4.0);
            if items.is_empty() {
                let (title, help) = if kind_of(&self.view()).is_none() { (t("Chưa có sơ đồ"), t("Dòng đầu phải là loại sơ đồ, vd. flowchart LR")) } else { (t("Chưa có phần tử nào"), t("Thêm nút, participant… bằng nút Chèn trên thanh công cụ")) };
                kit::empty_state(ui, p, "list", RichText::new(title).family(crate::theme::semibold()).size(14.0), help, |_| {});
                return;
            }
            let rows = outline_filter(&items, &self.outline_q);
            if rows.is_empty() {
                ui.add_space(20.0);
                ui.vertical_centered(|ui| ui.label(RichText::new(t("Không có mục nào khớp")).color(p.fg3)));
                return;
            }
            egui::ScrollArea::vertical().id_salt("mm-outline").auto_shrink(false).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for it in rows {
                    let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 26.0), egui::Sense::click());
                    if resp.hovered() {
                        ui.painter().rect_filled(r, 5.0, p.bg3);
                        hover = Some(it.line);
                    }
                    let x = r.left() + 8.0 + 14.0 * it.depth.min(8) as f32;
                    let strong = matches!(it.tag, O_GROUP | O_SECTION | O_TITLE);
                    let dot = if strong { p.accent } else { p.fg3 };
                    ui.painter().circle_filled(egui::pos2(x + 3.0, r.center().y), 3.0, dot);
                    let right = format!("{} · {}", t(it.tag), it.line + 1);
                    let rw = ui.fonts_mut(|f| f.layout_no_wrap(right.clone(), egui::FontId::proportional(11.0), p.fg3).size().x);
                    let font = if strong { egui::FontId::new(13.0, crate::theme::semibold()) } else { egui::FontId::proportional(13.0) };
                    // Measured in the row's own font: a bold name is wider than a plain one.
                    let label = kit::elide_with(&it.label, (r.right() - rw - 16.0 - (x + 12.0)).max(20.0), |s| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), font.clone(), p.fg).size().x));
                    let cut_short = label != it.label;
                    ui.painter().text(egui::pos2(x + 12.0, r.center().y), egui::Align2::LEFT_CENTER, label, font, p.fg);
                    ui.painter().text(r.right_center() - egui::vec2(8.0, 0.0), egui::Align2::RIGHT_CENTER, right, egui::FontId::proportional(11.0), p.fg3);
                    let resp = if cut_short { resp.on_hover_text(&it.label) } else { resp };
                    if resp.clicked() {
                        jump = Some(it.line);
                    }
                }
            });
        });
        self.outline_hover = hover;
        if let Some(l) = jump {
            self.goto = Some((l, None));
            self.side = Side::Code;
            self.outline_hover = None;
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        let ppp = ctx.pixels_per_point();
        let dark = p.dark;
        self.caret = None;
        let look = Look { dark, bg: [p.bg.r(), p.bg.g(), p.bg.b()], theme: self.theme.clone(), config: self.config.clone(), transparent: false };
        // Results from the worker. One that died without an answer (a panic in the layout or the
        // rasterizer) must not leave "Đang vẽ…" up and zoom re-rendering blocked for good.
        let got = match self.rx.as_ref().map(|r| r.try_recv()) {
            Some(Ok(j)) => Some(j),
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
                self.rx = None;
                self.error = Some(t("Không vẽ được sơ đồ (lỗi trình vẽ)").to_string());
                None
            }
            _ => None,
        };
        if let Some(j) = got {
            if j.seq == self.seq {
                self.rx = None;
                self.render_ms = j.ms;
                match j.result {
                    Ok((svg, img, natural, bg)) => {
                        self.svg = svg;
                        self.svg_bg = bg;
                        self.natural = natural;
                        self.tex = Some(ctx.load_texture("mermaid", img, egui::TextureOptions::LINEAR));
                        // Only a full render speaks for the text: a zoom re-raster of the last good
                        // SVG must not hide the current error or keep the broken text as a version.
                        if let Some(h) = j.hits {
                            self.hits = h;
                            self.error = None;
                            // A good diagram is worth a version, at most one a minute while typing
                            // (not a sample shown while the open file is still being read).
                            if self.boot.is_none() && self.last_snap.is_none_or(|t| t.elapsed() > Duration::from_secs(60)) {
                                self.snapshot(false);
                            }
                        }
                    }
                    Err(e) => self.error = Some(e),
                }
            }
        }
        // (An open question is answered first: the result may need to ask one of its own.)
        let ai = match self.ai_rx.as_ref().filter(|_| self.confirm.is_none()).map(|r| r.try_recv()) {
            Some(Ok(r)) => Some(r),
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => Some(Err(t("AI dừng giữa chừng, không có kết quả").to_string())),
            _ => None,
        };
        if let Some(r) = ai {
            self.ai_rx = None;
            match r {
                Ok(code) => {
                    // Edits keep the file; a new diagram starts untitled. Either way the old text is in History.
                    // (Not by the error showing now: a new diagram must never be saved over the open file.)
                    self.ai_open = false;
                    let fits = answer_fits(self.ai_keep, &self.ai_for, self.path.as_deref(), &self.code);
                    // A Markdown file without a diagram block is prose: nothing in it to replace.
                    let prose = self.path.as_deref().is_some_and(is_markdown_path) && blocks(&self.code).is_empty();
                    match Some(()).filter(|_| fits && !prose).and_then(|_| put_block(&self.code, self.ai_block, &code)) {
                        Some(text) => {
                            self.set_code(&text, false);
                            self.dirty = true;
                            if self.block != self.ai_block {
                                self.pick_block(self.ai_block, true);
                            }
                        }
                        // A new diagram, or the file or text changed while Claude worked, or its place
                        // is not clear: it starts untitled, after asking about unsaved changes of an
                        // open file.
                        None => self.request(Pending::Code(code, true)),
                    }
                    if self.confirm.is_none() {
                        self.note(t("AI đã vẽ xong — bản cũ nằm trong Lịch sử"));
                    }
                }
                Err(e) => {
                    self.status = Some((e, true));
                }
            }
        }
        if self.ai_rx.is_some() {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
        match self.dialog.as_ref().map(|r| r.try_recv()) {
            Some(Ok((kind, path))) => {
                self.dialog = None;
                if let Some(path) = path {
                    self.dialog_done(&ctx, kind, path);
                }
            }
            // The dialog thread died: let the next Open/Save ask again.
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => self.dialog = None,
            _ => {}
        }
        self.png_poll(&ctx);
        self.settle_boot(Duration::ZERO);
        // Looked at again soon, slower once the read hangs (a drive gone to sleep or offline).
        if let Some(b) = &self.boot {
            ctx.request_repaint_after(Duration::from_millis(if b.at.elapsed() < BOOT_WAIT { 50 } else { 1000 }));
        }
        self.reload_if_changed(&ctx);
        if self.look.as_ref() != Some(&look) {
            self.look = Some(look.clone());
            self.changed_at = Some(Instant::now() - Duration::from_secs(1));
        }
        // Ctrl+Enter in the AI dialog asks Claude; it does not redraw too.
        let mut render_now = std::mem::take(&mut self.force) || (!self.ai_open && self.confirm.is_none() && ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Enter)));
        if let Some(t0) = self.changed_at {
            // A slow render still running: the next starts once it is in (its worker repaints),
            // so typing through a big diagram does not stack up render threads.
            let running = self.rx.as_ref().and(self.render_at).map(|at| RENDER_PATIENCE.saturating_sub(at.elapsed())).filter(|d| !d.is_zero());
            if self.manual && !render_now && self.tex.is_some() {
                // Waits for "Vẽ".
            } else if let Some(left) = running.filter(|_| !render_now) {
                ctx.request_repaint_after(left);
            } else {
                let wait = Duration::from_millis(250).saturating_sub(t0.elapsed());
                if wait.is_zero() || render_now {
                    render_now = true;
                } else {
                    ctx.request_repaint_after(wait);
                }
            }
        }
        if render_now {
            self.changed_at = None;
            self.tex_scale = (self.zoom * ppp).clamp(0.25, 4.0);
            self.render(&ctx, &look, self.tex_scale);
        }
        if self.confirm.is_none() && ui.input(|i| i.modifiers.command && !i.modifiers.shift && i.key_pressed(egui::Key::S)) {
            match self.path.clone() {
                Some(p) => {
                    self.save_to(p);
                }
                None => self.ask("save", format!("{}.mmd", self.base_name())),
            }
        }
        let cs = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
        let (save_as, export_png, outline_key, full) = if self.confirm.is_some() { (false, false, false, false) } else { ui.input_mut(|i| (i.consume_key(cs, egui::Key::S), i.consume_key(cs, egui::Key::E), i.consume_key(cs, egui::Key::O), i.consume_key(egui::Modifiers::NONE, egui::Key::F11))) };
        if save_as {
            self.ask("save", format!("{}.mmd", self.base_name()));
        }
        // Ctrl+Shift+C: the diagram to the clipboard as a PNG (the editor must not also copy text).
        let copy_png = self.confirm.is_none() && !self.ai_open && ui.input_mut(|i| {
            let k = i.consume_key(cs, egui::Key::C);
            if k {
                i.events.retain(|e| !matches!(e, egui::Event::Copy));
            }
            k
        });
        if copy_png {
            if self.svg.is_empty() {
                self.status = Some((t("Chưa có sơ đồ").to_string(), true));
            } else {
                self.copy_image(&ctx);
            }
        }
        if export_png && !self.svg.is_empty() {
            self.ask("png", format!("{}.png", self.base_name()));
        }
        // F8: to the place the error points at (the editor comes back from full screen).
        if self.confirm.is_none() && !self.ai_open && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F8)) {
            match self.error.as_deref().and_then(error_pos) {
                Some((l, col)) => {
                    self.goto = Some((l.saturating_sub(1), col));
                    self.side = Side::Code;
                    self.present = false;
                }
                None if self.error.is_some() => self.status = Some((t("Lỗi không chỉ ra dòng nào").to_string(), true)),
                None => self.note(t("Không có lỗi cú pháp")),
            }
        }
        if outline_key {
            self.side = if self.side == Side::Outline { Side::Code } else { Side::Outline };
            self.present = false;
        }
        if full {
            self.present = !self.present;
            self.fit = true;
            self.pan = egui::Vec2::ZERO;
        }
        if self.present && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.present = false;
        }

        // No gap under the toolbar: the page color showed there as a band.
        let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.y, 0.0);
        self.toolbar(ui, p, &ctx);
        ui.spacing_mut().item_spacing.y = gap;
        let line = ui.cursor().min.y;
        ui.painter().hline(ui.max_rect().x_range(), line, egui::Stroke::new(1.0, p.border));

        // Editor | preview
        let avail = ui.available_rect_before_wrap();
        // Side by side in a split pane of the app, neither half could be read.
        let stacked = self.stacked || avail.width() < STACK_BELOW;
        let ratio = if stacked { self.split_v } else { self.split };
        let (ed_rect, split_rect, pv_rect) = split_rects(avail, stacked, ratio, self.present);
        ui.allocate_rect(avail, egui::Sense::hover());

        if !self.present {
            self.side_ui(ui, p, ed_rect);
            // Splitter: 1 px line, wider grab area; across the width when stacked.
            let sr = ui.interact(split_rect, ui.make_persistent_id("mm-split"), egui::Sense::drag());
            let active = sr.hovered() || sr.dragged();
            let stroke = egui::Stroke::new(if active { 2.0 } else { 1.0 }, if active { p.accent } else { p.border });
            if stacked {
                ui.painter().hline(split_rect.x_range(), split_rect.center().y, stroke);
            } else {
                ui.painter().vline(split_rect.center().x, split_rect.y_range(), stroke);
            }
            if active {
                ctx.set_cursor_icon(if stacked { egui::CursorIcon::ResizeVertical } else { egui::CursorIcon::ResizeHorizontal });
            }
            if let Some(pos) = sr.interact_pointer_pos().filter(|_| sr.dragged()) {
                if stacked {
                    self.split_v = ((pos.y - avail.min.y) / avail.height()).clamp(0.15, 0.85);
                } else {
                    self.split = ((pos.x - avail.min.x) / avail.width()).clamp(0.15, 0.8);
                }
            }
            if sr.drag_stopped() {
                self.persist();
            }
        }
        self.preview_ui(ui, p, &ctx, pv_rect, ppp);
        self.drops(ui, p, &ctx, avail);
        self.ai_ui(&ctx, p);
        self.confirm_ui(&ctx, p);
        if let Some((m, err)) = self.status.take() {
            crate::kit::toast(&ctx, if err { crate::kit::Kind::Error } else { crate::kit::Kind::Ok }, m);
        }
    }

    /// Files dragged over the editor: a hint while they hover; a dropped .mmd (or .md, .txt) is
    /// opened, asking first when the open file has unsaved changes.
    fn drops(&mut self, ui: &egui::Ui, p: &Palette, ctx: &egui::Context, area: egui::Rect) {
        let (hovering, dropped, pos) = ctx.input(|i| (!i.raw.hovered_files.is_empty(), i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect::<Vec<_>>(), i.pointer.latest_pos()));
        let inside = pos.is_none_or(|q| area.contains(q));
        let blocked = self.confirm.is_some() || self.ai_open;
        if hovering && inside && !blocked {
            let painter = ui.painter().clone().with_layer_id(egui::LayerId::new(egui::Order::Foreground, egui::Id::NULL.with("mm-drop")));
            let r = area.shrink(6.0);
            painter.rect(r, 10.0, p.bg.gamma_multiply(0.92), egui::Stroke::new(1.5, p.accent), egui::StrokeKind::Inside);
            painter.text(r.center(), egui::Align2::CENTER_CENTER, t("Thả tệp .mmd để mở"), egui::FontId::proportional(15.0), p.accent);
        }
        if dropped.is_empty() || !inside || blocked {
            return;
        }
        match dropped.into_iter().find(|f| is_mermaid_path(f)) {
            Some(f) => self.open_file(f),
            None => self.status = Some((t("Chỉ mở được tệp .mmd, .mermaid, .md hoặc .txt").to_string(), true)),
        }
    }

    fn ai_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        if !self.ai_open {
            return;
        }
        let busy = self.ai_rx.is_some();
        let (mut go, mut close) = (false, false);
        let r = egui::Modal::new(egui::Id::NULL.with("mm-ai")).frame(egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18)).show(ctx, |ui| {
            ui.set_width(520.0);
            ui.horizontal(|ui| {
                crate::icons::show(ui, "ai-claude", 18.0, p.accent);
                ui.label(RichText::new(t("Tạo sơ đồ bằng AI")).family(crate::theme::semibold()).size(16.0));
            });
            ui.add_space(4.0);
            ui.label(RichText::new(t("Mô tả sơ đồ bạn muốn, Claude viết mã Mermaid. Dùng Claude CLI đã đăng nhập trên máy (hoặc biến ANTHROPIC_API_KEY).")).size(12.0).color(p.fg3));
            ui.add_space(8.0);
            let te = ui.add_enabled(
                !busy,
                egui::TextEdit::multiline(&mut self.ai_ask)
                    .hint_text(t("vd. Luồng đăng nhập bằng OTP: người dùng, web, API, SMS gateway; có nhánh OTP sai 3 lần thì khoá"))
                    .desired_rows(5)
                    .desired_width(f32::INFINITY),
            );
            if !busy && self.ai_ask.is_empty() {
                te.request_focus();
            }
            ui.add_space(6.0);
            ui.checkbox(&mut self.ai_edit, t("Sửa sơ đồ đang mở (gửi kèm mã hiện tại)"));
            ui.add_space(6.0);
            ui.label(RichText::new(t("Nội dung mô tả (và mã hiện tại nếu chọn sửa) sẽ được gửi tới Claude.")).size(11.5).color(p.fg3));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if busy {
                    ui.spinner();
                    let s = self.ai_at.map_or(0, |a| a.elapsed().as_secs());
                    ui.label(RichText::new(crate::i18n::tf(format!("Claude đang viết… {s} giây"))).color(p.fg2));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let ok = !busy && !self.ai_ask.trim().is_empty();
                    if ui.add_enabled(ok, kit::primary(t("Tạo"), p).min_size(egui::vec2(72.0, 30.0))).on_hover_text("Ctrl+Enter").clicked() {
                        go = true;
                    }
                    if kit::btn(ui, p, "", if busy { t("Huỷ") } else { t("Đóng") }).clicked() {
                        close = true;
                    }
                });
            });
            if ok_key(ui) && !busy && !self.ai_ask.trim().is_empty() {
                go = true;
            }
        });
        if r.should_close() {
            close = true;
        }
        if go {
            self.ai_start(false);
        }
        if close {
            // A running request is left to finish; its answer is dropped.
            self.ai_rx = None;
            self.ai_open = false;
        }
        fn ok_key(ui: &egui::Ui) -> bool {
            ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter))
        }
    }

    /// The open question as a modal: unsaved changes, clearing the history, a file changed on disk.
    fn confirm_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        #[derive(PartialEq)]
        enum Answer {
            Wait,
            Yes,
            Alt,
            Cancel,
        }
        let Some(c) = self.confirm.as_ref() else { return };
        // The file the answer is about.
        let about = if let Confirm::Overwrite(f) = c { Some(f) } else { self.path.as_ref() };
        let name = about.and_then(|x| x.file_name()).map_or_else(|| "Untitled.mmd".to_string(), |s| s.to_string_lossy().into_owned());
        let unpinned = self.history.iter().filter(|s| !s.pinned).count();
        let (title, body) = match c {
            Confirm::Replace(_) => (t("Có thay đổi chưa lưu"), crate::i18n::tf(format!("{name} có thay đổi chưa lưu. Nếu bỏ qua, nội dung hiện tại vẫn nằm trong Lịch sử."))),
            Confirm::ClearHistory => (t("Xoá lịch sử?"), crate::i18n::tf(format!("Xoá {unpinned} phiên bản chưa ghim? Không hoàn tác được."))),
            Confirm::Overwrite(_) => (t("File đã bị sửa bên ngoài"), crate::i18n::tf(format!("{name} đã thay đổi trên đĩa kể từ lần mở hoặc lưu trước. Ghi đè bằng nội dung đang soạn?"))),
        };
        let mut a = Answer::Wait;
        let r = egui::Modal::new(egui::Id::NULL.with("mm-confirm")).frame(egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18)).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.label(RichText::new(title).family(crate::theme::semibold()).size(16.0).color(p.fg));
            ui.add_space(6.0);
            ui.label(RichText::new(body).size(13.0).color(p.fg2));
            ui.add_space(16.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                match c {
                    Confirm::Replace(_) => {
                        if kit::primary_btn(ui, p, "save", t("Lưu rồi tiếp tục")).clicked() {
                            a = Answer::Yes;
                        }
                        if kit::btn(ui, p, "", t("Bỏ thay đổi")).clicked() {
                            a = Answer::Alt;
                        }
                    }
                    Confirm::ClearHistory => {
                        if kit::danger_btn(ui, p, "", t("Xoá")).clicked() {
                            a = Answer::Yes;
                        }
                    }
                    Confirm::Overwrite(_) => {
                        if kit::danger_btn(ui, p, "", t("Ghi đè")).clicked() {
                            a = Answer::Yes;
                        }
                        if kit::btn(ui, p, "", t("Mở lại từ đĩa")).on_hover_text(t("Bỏ nội dung đang soạn (vẫn nằm trong Lịch sử) và đọc lại file")).clicked() {
                            a = Answer::Alt;
                        }
                    }
                }
                if kit::btn(ui, p, "", t("Huỷ")).on_hover_text("Esc").clicked() {
                    a = Answer::Cancel;
                }
            });
        });
        if a == Answer::Wait {
            if r.should_close() {
                self.confirm = None;
            }
            return;
        }
        let Some(c) = self.confirm.take() else { return };
        match (c, a) {
            (Confirm::Replace(what), Answer::Yes) => {
                // Not saved (an error, or the file changed on disk and that is asked now): stop here.
                // (Not by `dirty`: it is not known while the start-up read is out.)
                if self.path.clone().is_some_and(|path| self.save_to(path)) {
                    self.apply(what);
                }
            }
            (Confirm::Replace(what), Answer::Alt) => self.apply(what),
            (Confirm::ClearHistory, Answer::Yes) => {
                self.history.retain(|s| s.pinned);
                self.save_history();
                self.note(t("Đã xoá lịch sử (giữ bản đã ghim)"));
            }
            (Confirm::Overwrite(path), Answer::Yes) => {
                self.write_file(path);
            }
            (Confirm::Overwrite(path), Answer::Alt) => {
                self.load_file(path);
            }
            _ => {}
        }
    }

    fn new_diagram(&mut self) {
        self.request(Pending::Code(if crate::i18n::english() { "flowchart TD\n    A[Start] --> B[End]\n" } else { "flowchart TD\n    A[Bắt đầu] --> B[Kết thúc]\n" }.to_string(), true));
    }

    fn toggle_stacked(&mut self) {
        self.stacked = !self.stacked;
        self.fit = true;
        self.pan = egui::Vec2::ZERO;
        self.persist();
    }

    fn recent_menu(&mut self, ui: &mut egui::Ui, p: &Palette) {
        ui.set_min_width(300.0);
        let mut open_recent = None;
        for f in &self.recent {
            let name = f.file_name().map_or_else(|| f.display().to_string(), |s| s.to_string_lossy().into_owned());
            let gone = !f.exists();
            let current = self.path.as_ref() == Some(f);
            let label = RichText::new(name).color(if gone { p.fg3 } else { p.fg });
            let r = ui.add_enabled(!gone, egui::Button::selectable(current, label).min_size(egui::vec2(ui.available_width(), 26.0)));
            let tip = if gone { format!("{}\n{}", f.display(), t("Không còn tồn tại")) } else { f.display().to_string() };
            if r.on_hover_text(tip).on_disabled_hover_text(t("Không còn tồn tại")).clicked() {
                open_recent = Some(f.clone());
                ui.close();
            }
        }
        ui.separator();
        if ui.button(t("Xoá danh sách")).clicked() {
            self.recent.clear();
            self.persist();
            ui.close();
        }
        if let Some(f) = open_recent {
            self.open_file(f);
        }
    }

    fn theme_menu(&mut self, ui: &mut egui::Ui, p: &Palette) {
        ui.set_min_width(170.0);
        for (k, l) in THEMES {
            if ui.selectable_label(self.theme == k, t(l)).clicked() {
                self.theme = k.to_string();
                self.persist();
                ui.close();
            }
        }
        ui.separator();
        ui.label(RichText::new(t("%%{init}%% trong code được ưu tiên hơn.")).size(11.5).color(p.fg3));
    }

    fn share_menu(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        ui.set_min_width(250.0);
        if ui.button(t("Sao chép link mermaid.live")).clicked() {
            ctx.copy_text(self.live_link());
            self.note(t("Đã copy link mermaid.live"));
            ui.close();
        }
        if ui.button(t("Mở trên mermaid.live")).on_hover_text(t("Mở trình duyệt với nội dung sơ đồ này")).clicked() {
            ctx.open_url(egui::OpenUrl::new_tab(self.live_link()));
            ui.close();
        }
        ui.separator();
        if ui.button(t("Sao chép link ảnh PNG (mermaid.ink)")).clicked() {
            ctx.copy_text(self.ink_link("img"));
            self.note(t("Đã copy link ảnh"));
            ui.close();
        }
        if ui.button(t("Sao chép link ảnh SVG (mermaid.ink)")).clicked() {
            ctx.copy_text(self.ink_link("svg"));
            self.note(t("Đã copy link ảnh"));
            ui.close();
        }
        if ui.button(t("Sao chép Markdown")).on_hover_text("```mermaid … ```").clicked() {
            ctx.copy_text(format!("```mermaid\n{}\n```\n", block_text(&self.code, self.block).trim_end()));
            self.note(t("Đã copy Markdown"));
            ui.close();
        }
        if ui.button(t("Sao chép mã Mermaid")).clicked() {
            ctx.copy_text(block_text(&self.code, self.block));
            self.note(t("Đã copy mã"));
            ui.close();
        }
        ui.separator();
        ui.label(RichText::new(t("Link chứa toàn bộ nội dung sơ đồ.")).size(11.5).color(p.fg3));
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        egui::Frame::new().fill(p.panel).inner_margin(egui::Margin { left: 14, right: 12, top: 6, bottom: 6 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            // Narrow: the lesser buttons go into "Thêm", so the row stays one row.
            let wide = ui.available_width();
            // ("Vẽ" and its dot take room while auto render is off.)
            let fit = wide - if self.manual { 64.0 } else { 0.0 };
            let (narrow, small, tiny) = (fit < 1250.0, fit < 1000.0, fit < 690.0);
            ui.spacing_mut().item_spacing.y = 4.0;
            // The row starts as tall as its buttons, so what comes before them is centered on them.
            let row_h = std::mem::replace(&mut ui.spacing_mut().interact_size.y, 42.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().interact_size.y = row_h;
                let title = self.path.as_ref().and_then(|p| p.file_name()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Untitled.mmd".into());
                // A long name is cut short (in full on hover); the unsaved dot stays in sight.
                let shown = kit::elide(ui, &title, if tiny { 76.0 } else if fit < 760.0 { 84.0 } else { 140.0 }, 12.5);
                // A split pane has the page's icon in its own header.
                let icon_w = if tiny { 0.0 } else { 26.0 };
                // Icon, name and file chip painted in one piece, on one middle line with the buttons.
                let (name_font, file_font) = (egui::FontId::new(16.0, crate::theme::semibold()), egui::FontId::proportional(12.5));
                let (name_w, file_w) = ui.fonts_mut(|f| (if narrow { -10.0 } else { f.layout_no_wrap("Mermaid".into(), name_font.clone(), p.fg).size().x }, f.layout_no_wrap(shown.clone(), file_font.clone(), p.fg2).size().x));
                let dot_w = if self.dirty { 12.0 } else { 0.0 };
                let chip_w = file_w + dot_w + 20.0;
                let (head, _) = ui.allocate_exact_size(egui::vec2(icon_w + name_w + 10.0 + chip_w, 42.0), egui::Sense::hover());
                let mid = head.center().y;
                if !tiny {
                    crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(head.left() + 9.0, mid), egui::Vec2::splat(18.0)), "mermaid", 18.0, p.accent);
                }
                if !narrow {
                    ui.painter().text(egui::pos2(head.left() + 26.0, mid), egui::Align2::LEFT_CENTER, "Mermaid", name_font, p.fg);
                }
                let chip_r = egui::Rect::from_min_size(egui::pos2(head.right() - chip_w, mid - 13.0), egui::vec2(chip_w, 26.0));
                ui.painter().rect(chip_r, 13.0, p.bg2, egui::Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
                if self.dirty {
                    ui.painter().circle_filled(egui::pos2(chip_r.left() + 13.0, mid), 3.0, crate::kit::warn_text(p));
                }
                ui.painter().text(egui::pos2(chip_r.left() + 10.0 + dot_w, mid), egui::Align2::LEFT_CENTER, shown, file_font, p.fg2);
                let chip = ui.interact(chip_r, ui.make_persistent_id("mm-file-chip"), egui::Sense::click());
                if let Some(pth) = self.path.clone() {
                    let chip = chip.on_hover_text(format!("{}\n{}", pth.display(), t("Chuột phải: sao chép đường dẫn, mở thư mục chứa")));
                    chip.context_menu(|ui| {
                        if ui.button(t("Sao chép đường dẫn")).clicked() {
                            ui.ctx().copy_text(pth.display().to_string());
                            self.note(t("Đã copy đường dẫn"));
                            ui.close();
                        }
                        if ui.button(t("Mở thư mục chứa")).on_hover_text(t("Mở Explorer và chọn file này")).clicked() {
                            reveal_in_folder(&pth);
                            ui.close();
                        }
                    });
                }
                ui.add_space(8.0);
                let mut pick = None;
                ui.spacing_mut().item_spacing.x = 2.0;
                let tpl = kit::tb_btn(ui, p, "mermaid", t("Mẫu"), true);
                egui::Popup::menu(&tpl).show(|ui| {
                    ui.set_min_width(330.0);
                    // A filter on top: Enter takes the first match.
                    let fr = ui.add(egui::TextEdit::singleline(&mut self.tpl_q).align(egui::Align2::LEFT_CENTER).hint_text(t("Lọc mẫu…")).desired_width(f32::INFINITY).min_size(egui::vec2(0.0, 26.0)).margin(egui::Margin::symmetric(8, 5)));
                    if !fr.has_focus() && !fr.lost_focus() && self.tpl_q.is_empty() {
                        fr.request_focus();
                    }
                    let shown = template_matches(&self.tpl_q);
                    if fr.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        if let Some(&i) = shown.first() {
                            pick = Some(tpl_text(&TEMPLATES[i]));
                            ui.close();
                        }
                    }
                    ui.add_space(4.0);
                    if shown.is_empty() {
                        ui.label(RichText::new(t("Không có mẫu nào khớp")).size(12.0).color(p.fg3));
                    }
                    egui::Grid::new("mm-tpl").num_columns(2).spacing([6.0, 2.0]).show(ui, |ui| {
                        for (n, &i) in shown.iter().enumerate() {
                            let x = &TEMPLATES[i];
                            let kw = x.1.split_whitespace().next().unwrap_or("");
                            if ui.add_sized([160.0, 24.0], egui::Button::new(x.0).frame(false)).on_hover_text(RichText::new(kw).monospace()).clicked() {
                                pick = Some(tpl_text(x));
                                ui.close();
                            }
                            if n % 2 == 1 {
                                ui.end_row();
                            }
                        }
                    });
                });
                if let Some(c) = pick {
                    self.tpl_q.clear();
                    self.request(Pending::Code(c.to_string(), true));
                }
                if !tiny && kit::tb_btn(ui, p, "ai-claude", t("AI"), true).on_hover_text(t("Tạo hoặc sửa sơ đồ bằng Claude")).clicked() {
                    self.ai_open = true;
                }
                // Insert: line snippets for the diagram type, put after the cursor's line.
                let kind = kind_of(&self.view()).map(|k| k.0);
                let ins = kit::tb_btn(ui, p, "snippet", t("Chèn"), true).on_hover_text(t("Chèn dòng mẫu (nút, cạnh, participant…) sau dòng đang đứng"));
                let mut insert = None;
                egui::Popup::menu(&ins).show(|ui| {
                    ui.set_min_width(300.0);
                    let head = match kind {
                        Some(k) => crate::i18n::tf(format!("Chèn vào sơ đồ {k}")),
                        None => t("Chưa có loại sơ đồ: chọn dòng đầu").to_string(),
                    };
                    ui.label(RichText::new(head).size(11.5).color(p.fg3));
                    ui.add_space(2.0);
                    egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                        for (label, text) in palette_items(kind) {
                            let plain = expand("", 0, 0, text).0;
                            let preview: String = plain.lines().next().unwrap_or("").chars().take(34).collect();
                            let r = ui.add(egui::Button::new("").frame(false).min_size(egui::vec2(ui.available_width(), 26.0)));
                            ui.painter().text(r.rect.left_center() + egui::vec2(8.0, 0.0), egui::Align2::LEFT_CENTER, t(label), egui::FontId::proportional(13.0), p.fg);
                            ui.painter().text(r.rect.right_center() - egui::vec2(8.0, 0.0), egui::Align2::RIGHT_CENTER, preview, egui::FontId::monospace(11.5), p.fg3);
                            if r.on_hover_text(RichText::new(plain).monospace()).clicked() {
                                insert = Some(text);
                                ui.close();
                            }
                        }
                    });
                });
                if let Some(text) = insert {
                    self.insert_snippet(ctx, text);
                }
                if !tiny {
                    kit::tb_sep(ui, p);
                }
                if !small && kit::tb_btn(ui, p, "new-file", t("Mới"), true).clicked() {
                    self.new_diagram();
                }
                if !tiny && kit::tb_btn(ui, p, "folder", t("Mở"), true).on_hover_text(t("Mở file .mmd")).clicked() {
                    self.ask("open", String::new());
                }
                if !small {
                    let rec = kit::tb_btn(ui, p, "clock", t("Gần đây"), !self.recent.is_empty()).on_hover_text(if self.recent.is_empty() { t("Chưa có tệp gần đây") } else { t("Mở gần đây") });
                    egui::Popup::menu(&rec).show(|ui| self.recent_menu(ui, p));
                }
                if kit::tb_btn(ui, p, "save", t("Lưu"), true).on_hover_text("Ctrl+S").clicked() {
                    match self.path.clone() {
                        Some(p) => {
                            self.save_to(p);
                        }
                        None => self.ask("save", format!("{}.mmd", self.base_name())),
                    }
                }
                if !small && kit::tb_btn(ui, p, "save", t("Lưu thành"), true).clicked() {
                    self.ask("save", format!("{}.mmd", self.base_name()));
                }
                if !tiny {
                    kit::tb_sep(ui, p);
                }
                let cur = THEMES.iter().find(|x| x.0 == self.theme).map_or("Theo app", |x| x.1);
                if !narrow {
                    let th = kit::tb_btn(ui, p, "sun", &format!("Theme: {}", t(cur)), true);
                    egui::Popup::menu(&th).show(|ui| self.theme_menu(ui, p));
                    // Layout: editor beside the diagram, or above it.
                    if tb_toggle(ui, p, "split", t("Trên dưới"), self.stacked).on_hover_text(t("Xếp trình soạn thảo trên, sơ đồ dưới (bật/tắt)")).clicked() {
                        self.toggle_stacked();
                    }
                    // Auto render on/off; with it off, "Vẽ" (Ctrl+Enter) draws.
                    if tb_toggle(ui, p, "refresh", t("Tự vẽ"), !self.manual).on_hover_text(t("Tự vẽ lại khi gõ (giống Auto sync của mermaid.live)")).clicked() {
                        self.manual = !self.manual;
                        self.persist();
                    }
                }
                if self.manual {
                    let pending = self.changed_at.is_some();
                    if kit::tb_btn(ui, p, "play", t("Vẽ"), true).on_hover_text("Ctrl+Enter").clicked() {
                        self.force = true;
                    }
                    if pending {
                        ui.label(RichText::new("●").size(10.0).color(crate::kit::warn_text(p))).on_hover_text(t("Có thay đổi chưa vẽ"));
                    }
                }
                // Laid from the right edge, or after the others when the row wraps: the same order on screen.
                let right_side = |ui: &mut egui::Ui, add: &mut dyn FnMut(&mut egui::Ui, u8)| {
                    if tiny {
                        [4, 0].into_iter().for_each(|n| add(ui, n));
                    } else if narrow {
                        [4, 3, 1, 0].into_iter().for_each(|n| add(ui, n));
                    } else {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| (0..5).for_each(|n| add(ui, n)));
                    }
                };
                right_side(ui, &mut |ui: &mut egui::Ui, n: u8| match n {
                    0 if narrow => {
                        let more = kit::tb_btn(ui, p, "more", t("Thêm"), true);
                        egui::Popup::menu(&more).show(|ui| {
                            ui.set_min_width(230.0);
                            if tiny {
                                if ui.button(t("Tạo hoặc sửa sơ đồ bằng Claude")).clicked() {
                                    self.ai_open = true;
                                    ui.close();
                                }
                                ui.menu_button(t("Chia sẻ"), |ui| self.share_menu(ui, p, ctx));
                                if ui.add(egui::Button::new(if self.present { t("Thoát") } else { t("Toàn màn") }).shortcut_text("F11")).on_hover_text(t("Chỉ xem sơ đồ (Esc để thoát)")).clicked() {
                                    self.present = !self.present;
                                    self.fit = true;
                                    self.pan = egui::Vec2::ZERO;
                                    ui.close();
                                }
                                ui.separator();
                                if ui.button(t("Mở file .mmd")).clicked() {
                                    self.ask("open", String::new());
                                    ui.close();
                                }
                            }
                            if small {
                                if ui.button(t("Mới")).clicked() {
                                    self.new_diagram();
                                    ui.close();
                                }
                                ui.add_enabled_ui(!self.recent.is_empty(), |ui| ui.menu_button(t("Gần đây"), |ui| self.recent_menu(ui, p)));
                                if ui.button(t("Lưu thành")).clicked() {
                                    self.ask("save", format!("{}.mmd", self.base_name()));
                                    ui.close();
                                }
                                ui.separator();
                            }
                            ui.menu_button(format!("Theme: {}", t(cur)), |ui| self.theme_menu(ui, p));
                            // A pane this narrow is always stacked.
                            let free = wide + 26.0 >= STACK_BELOW;
                            let mut on = self.stacked || !free;
                            if ui.add_enabled(free, egui::Checkbox::new(&mut on, t("Trên dưới"))).on_hover_text(t("Xếp trình soạn thảo trên, sơ đồ dưới (bật/tắt)")).clicked() {
                                self.toggle_stacked();
                            }
                            let mut auto = !self.manual;
                            if ui.checkbox(&mut auto, t("Tự vẽ")).on_hover_text(t("Tự vẽ lại khi gõ (giống Auto sync của mermaid.live)")).clicked() {
                                self.manual = !auto;
                                self.persist();
                            }
                            ui.separator();
                            if let Some((_, page)) = kind_of(&self.view()) {
                                if ui.button(t("Tài liệu")).on_hover_text(format!("mermaid.js.org/syntax/{page}")).clicked() {
                                    ctx.open_url(egui::OpenUrl::new_tab(format!("https://mermaid.js.org/syntax/{page}.html")));
                                    ui.close();
                                }
                            }
                            ui.menu_button(t("Phím tắt"), |ui| shortcuts_ui(ui, p));
                        });
                    }
                    0 => {
                        kit::tb_btn(ui, p, "keyboard", t("Phím"), true).on_hover_ui(|ui| shortcuts_ui(ui, p));
                    }
                    1 => {
                        if kit::tb_btn(ui, p, "external", if self.present { t("Thoát") } else { t("Toàn màn") }, true).on_hover_text(t("Chỉ xem sơ đồ (Esc để thoát)")).clicked() {
                            self.present = !self.present;
                            self.fit = true;
                            self.pan = egui::Vec2::ZERO;
                        }
                    }
                    2 => {
                        if let Some((_, page)) = kind_of(&self.view()) {
                            if kit::tb_btn(ui, p, "info", t("Tài liệu"), true).on_hover_text(format!("mermaid.js.org/syntax/{page}")).clicked() {
                                ctx.open_url(egui::OpenUrl::new_tab(format!("https://mermaid.js.org/syntax/{page}.html")));
                            }
                        }
                    }
                    3 => {
                        if !narrow {
                            kit::tb_sep(ui, p);
                        }
                        let share = kit::tb_btn(ui, p, "link", t("Chia sẻ"), true);
                        egui::Popup::menu(&share).show(|ui| self.share_menu(ui, p, ctx));
                        if narrow {
                            kit::tb_sep(ui, p);
                        }
                    }
                    _ => {
                        let has = !self.svg.is_empty();
                        let ex = kit::tb_btn(ui, p, "export", t("Xuất"), has);
                        let ex = if has { ex } else { ex.on_hover_text(t("Chưa có sơ đồ")) };
                        egui::Popup::menu(&ex).show(|ui| {
                            ui.set_min_width(250.0);
                            let (scale, transparent) = (self.png_scale, self.transparent);
                            egui::Grid::new("mm-export").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                                ui.label(RichText::new(t("Cỡ PNG")).color(p.fg2));
                                kit::seg(ui, p, &mut self.png_scale, &[(1.0f32, "1×"), (2.0, "2×"), (3.0, "3×"), (4.0, "4×")]);
                                ui.end_row();
                                ui.label(RichText::new(t("Nền")).color(p.fg2));
                                kit::seg(ui, p, &mut self.transparent, &[(false, t("Theo theme")), (true, t("Trong suốt"))]);
                                ui.end_row();
                            });
                            if (scale, transparent) != (self.png_scale, self.transparent) {
                                self.persist();
                            }
                            // The size the file really gets: very large diagrams are drawn smaller.
                            let s = capped_scale(self.natural, self.png_scale);
                            let dims = format!("PNG {} × {} px", (self.natural.x * s).ceil(), (self.natural.y * s).ceil());
                            if s < self.png_scale - 1e-3 {
                                ui.label(RichText::new(format!("{dims} · {}", t("đã giới hạn 8000 px mỗi cạnh"))).size(11.5).color(kit::warn_text(p)));
                            } else {
                                ui.label(RichText::new(dims).size(11.5).color(p.fg3));
                            }
                            if self.error.is_some() {
                                ui.label(RichText::new(t("Mã đang có lỗi: sẽ xuất bản vẽ được gần nhất")).size(11.5).color(err_red(p)));
                            }
                            ui.separator();
                            if ui.button(t("Xuất PNG…")).clicked() {
                                self.ask("png", format!("{}.png", self.base_name()));
                                ui.close();
                            }
                            if ui.button(t("Xuất SVG…")).clicked() {
                                self.ask("svg", format!("{}.svg", self.base_name()));
                                ui.close();
                            }
                            ui.separator();
                            if ui.button(t("Sao chép ảnh PNG")).on_hover_text(t("Dán được vào Word, Slack, Paint…")).clicked() {
                                self.copy_image(ctx);
                                ui.close();
                            }
                            if ui.button(t("Sao chép mã SVG")).clicked() {
                                ctx.copy_text(self.export_svg());
                                self.note(t("Đã copy SVG vào clipboard"));
                                ui.close();
                            }
                        });
                    }
                });
            });
        });
    }

    fn side_ui(&mut self, ui: &mut egui::Ui, p: &Palette, rect: egui::Rect) {
        ui.painter().rect_filled(rect, 0.0, p.bg);
        let mut side = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        let ui = &mut side;
        // The tab's content starts right under the tab strip.
        let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.y, 0.0);
        let n_hist = self.history.len();
        let hist_label = format!("{} ({n_hist})", t("Lịch sử"));
        egui::Frame::new().fill(p.bg2).inner_margin(egui::Margin { left: 8, right: 8, top: 0, bottom: 0 }).show(ui, |ui| {
            ui.set_width(rect.width() - 16.0);
            ui.push_id("mm-side", |ui| {
                ui.spacing_mut().item_spacing.y = gap;
                kit::tabs(ui, p, &mut self.side, &[(Side::Code, "Code"), (Side::Outline, t("Dàn ý")), (Side::Config, "Config"), (Side::History, &hist_label)]);
            });
        });
        let body = ui.available_rect_before_wrap();
        let status_h = 24.0;
        let main = egui::Rect::from_min_max(body.min, egui::pos2(body.max.x, body.max.y - status_h));
        let mut m = ui.new_child(egui::UiBuilder::new().max_rect(main));
        // A child keeps its parent's clip: without this a tall tab draws under the status line
        // (and, stacked, toward the diagram).
        m.set_clip_rect(main.intersect(m.clip_rect()));
        m.spacing_mut().item_spacing.y = gap;
        match self.side {
            Side::Code => self.code_ui(&mut m, p, main),
            Side::Config => self.config_ui(&mut m, p),
            Side::History => self.history_ui(&mut m, p),
            Side::Outline => self.outline_ui(&mut m, p),
        }
        if self.side != Side::Outline {
            self.outline_hover = None;
        }
        // Status line: type, lines, render time.
        let sr = egui::Rect::from_min_max(egui::pos2(body.min.x, body.max.y - status_h), body.max);
        ui.painter().rect_filled(sr, 0.0, p.bg2);
        ui.painter().hline(sr.x_range(), sr.top(), egui::Stroke::new(1.0, p.border));
        let kind = kind_of(&self.view()).map_or("?", |k| k.0);
        let lines = self.code.lines().count();
        let mut left = format!("{kind} · {lines} {} · {} {}", t("dòng"), self.code.chars().count(), t("ký tự"));
        if let Some((l, c, sel)) = self.caret.filter(|_| self.side == Side::Code) {
            left += &format!(" · {}", crate::i18n::tf(format!("Dòng {}, cột {}", l + 1, c)));
            if sel > 0 {
                left += &format!(" · {}", crate::i18n::tf(format!("{sel} ký tự đã chọn")));
            }
        } else if self.side == Side::Code && sr.width() > 380.0 {
            left += &format!(" · Ctrl+Space {}", t("gợi ý"));
        }
        let right = if self.error.is_some() { t("Lỗi cú pháp").to_string() } else if self.svg.is_empty() { String::new() } else { format!("{} {} ms", t("Vẽ trong"), self.render_ms) };
        let font = egui::FontId::proportional(11.5);
        let rw = ui.fonts_mut(|f| f.layout_no_wrap(right.clone(), font.clone(), p.fg3).size().x);
        // A narrow editor: the left text is cut short (in full on hover) instead of running under the right one.
        let room = (sr.width() - rw - 36.0).max(40.0);
        let shown = kit::elide(ui, &left, room, 11.5);
        if shown != left && ui.rect_contains_pointer(sr) {
            egui::Tooltip::always_open(ui.ctx().clone(), ui.layer_id(), egui::Id::NULL.with("mm-status-tip"), egui::PopupAnchor::Pointer).show(|ui| ui.label(&left));
        }
        ui.painter().text(sr.left_center() + egui::vec2(10.0, 0.0), egui::Align2::LEFT_CENTER, shown, font.clone(), p.fg3);
        ui.painter().text(sr.right_center() - egui::vec2(10.0, 0.0), egui::Align2::RIGHT_CENTER, right, font, if self.error.is_some() { err_red(p) } else { p.fg3 });
    }

    fn code_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ed_rect: egui::Rect) {
        let font = egui::FontId::monospace(13.0);
        let row_h = ui.fonts_mut(|f| f.row_height(&font));
        let lines = self.code.lines().count().max(1) + usize::from(self.code.ends_with('\n'));
        let gutter_w = 14.0 + 8.0 * lines.to_string().len().max(2) as f32;
        let err_line = self.error.as_deref().and_then(error_line);
        let red = err_red(p);
        // Keys for the completion list go to it before the editor sees them.
        let id = ui.make_persistent_id("mm-editor");
        self.editor_id = Some(id);
        // Ctrl+F finds, Ctrl+H also replaces; a one-line selection becomes the query.
        let (kf, kh) = ui.input_mut(|i| (i.consume_key(egui::Modifiers::COMMAND, egui::Key::F), i.consume_key(egui::Modifiers::COMMAND, egui::Key::H)));
        if kf || kh {
            let sel = egui::TextEdit::load_state(ui.ctx(), id).and_then(|st| st.cursor.char_range()).map(|r| {
                let [a, b] = r.sorted_cursors();
                let (a, b): (usize, usize) = (a.index.into(), b.index.into());
                self.code.chars().skip(a).take(b.saturating_sub(a)).collect::<String>()
            });
            let f = self.find.get_or_insert_with(Find::default);
            if let Some(s) = sel.filter(|s| !s.is_empty() && !s.contains('\n')) {
                f.q = s;
            }
            f.replace |= kh;
            f.focus = true;
            f.reveal = true;
            self.comp = None;
        }
        if self.find.is_some() {
            self.find_bar(ui, p);
        }
        // Ctrl+G: go to a line (or line:column).
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::G)) {
            self.goto_q = Some((String::new(), true));
            self.comp = None;
        }
        if self.goto_q.is_some() {
            self.goto_bar(ui, p);
        }
        let ed_rect = egui::Rect::from_min_max(egui::pos2(ed_rect.min.x, ui.cursor().min.y), ed_rect.max);
        // Matches of the find bar: (char ranges, current one, scroll to it).
        let found = self.find.as_mut().map(|f| {
            let reveal = std::mem::take(&mut f.reveal);
            (find_ranges(&self.code, &f.q, f.case), f.cur, reveal)
        });
        let focused = ui.memory(|m| m.has_focus(id));
        let explicit = focused && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Space));
        if !focused {
            self.comp = None;
        }
        // Alt+↑/↓ moves the cursor's lines, Shift+Alt+↑/↓ copies them (before the editor and the
        // completion list see the arrows; the Shift ones first, as Alt alone also matches them).
        if focused {
            let sa = egui::Modifiers::ALT | egui::Modifiers::SHIFT;
            let key = ui.input_mut(|i| {
                [(sa, egui::Key::ArrowDown, 0), (sa, egui::Key::ArrowUp, 1), (egui::Modifiers::ALT, egui::Key::ArrowUp, 2), (egui::Modifiers::ALT, egui::Key::ArrowDown, 3)].into_iter().find(|(m, k, _)| i.consume_key(*m, *k)).map(|x| x.2)
            });
            let sel = egui::TextEdit::load_state(ui.ctx(), id).and_then(|st| st.cursor.char_range()).map(|r| {
                let [a, b] = r.sorted_cursors();
                (usize::from(a.index), usize::from(b.index))
            });
            if let (Some(k), Some((a, b))) = (key, sel) {
                let edit = match k {
                    0 | 1 => Some(duplicate_lines(&self.code, a, b, k == 0)),
                    _ => move_lines(&self.code, a, b, k == 2),
                };
                if let Some((code, a, b)) = edit {
                    self.replace_keeping_cursor(ui.ctx(), id, code, a, b);
                }
            }
        }
        if let Some(c) = self.comp.as_mut() {
            let n = c.items.len().max(1);
            let (mut accept, mut close) = (false, false);
            ui.input_mut(|i| {
                if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
                    c.sel = (c.sel + 1) % n;
                }
                if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
                    c.sel = (c.sel + n - 1) % n;
                }
                accept = i.consume_key(egui::Modifiers::NONE, egui::Key::Tab) || i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
                close = i.consume_key(egui::Modifiers::NONE, egui::Key::Escape);
            });
            if close {
                self.comp = None;
                self.comp_quiet = true;
            } else if accept {
                let sel = c.sel;
                self.accept_comp(ui.ctx(), id, sel);
            }
        }
        egui::ScrollArea::both().id_salt("mm-code").auto_shrink(false).show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let (g, _) = ui.allocate_exact_size(egui::vec2(gutter_w, (lines as f32 * row_h + 20.0).max(ed_rect.height())), egui::Sense::hover());
                ui.painter().rect_filled(g, 0.0, p.bg2);
                let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, _wrap: f32| {
                    let mut job = mmd_job(buf.as_str(), p);
                    job.wrap.max_width = f32::INFINITY;
                    ui.fonts_mut(|f| f.layout_job(job))
                };
                let goto_at = self.goto.take();
                let goto = goto_at.map(|g| g.0);
                if let Some((l, col)) = goto_at {
                    let start: usize = self.code.split_inclusive('\n').take(l).map(|s| s.chars().count()).sum();
                    let len = self.code.split_inclusive('\n').nth(l).map_or(0, |s| s.trim_end_matches(['\n', '\r']).chars().count());
                    // A column puts the cursor there; a bare line selects all of it.
                    let (a, b) = match col {
                        Some(c) => {
                            let i = line_col_index(&self.code, l, c);
                            (i, i)
                        }
                        None => (start, start + len),
                    };
                    let mut st = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
                    let (a, b) = self.sel_after.take().unwrap_or((a, b));
                    st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(a), egui::text::CCursor::new(b))));
                    st.store(ui.ctx(), id);
                    ui.memory_mut(|m| m.request_focus(id));
                    self.flash = Some((l, Instant::now()));
                }
                if std::mem::take(&mut self.undo_reset) {
                    if let Some(mut st) = egui::TextEdit::load_state(ui.ctx(), id) {
                        st.clear_undoer();
                        st.store(ui.ctx(), id);
                    }
                }
                let mut out = egui::TextEdit::multiline(&mut self.code)
                    .id(id)
                    .font(egui::TextStyle::Monospace)
                    .code_editor()
                    // In the frame: egui drops `.margin()` once a frame is given.
                    .frame(egui::Frame::NONE.inner_margin(egui::Margin { left: 12, right: 12, top: 10, bottom: 10 }))
                    .desired_width((ed_rect.width() - gutter_w - 14.0).max(100.0))
                    .min_size(egui::vec2(0.0, ed_rect.height()))
                    .lock_focus(true)
                    .layouter(&mut layouter)
                    .show(ui);
                // Ctrl+/ comments or uncomments the selected lines with %%.
                if out.response.has_focus() && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Slash)) {
                    // A selection that ends at the start of a line leaves that line alone, blank
                    // lines get no marker, and the cursor stays on the same text.
                    if let Some(range) = out.cursor_range {
                        let [a, b] = range.sorted_cursors();
                        if let Some((code, a, b)) = toggle_comment(&self.code, a.index.into(), b.index.into()) {
                            self.replace_keeping_cursor(ui.ctx(), id, code, a, b);
                            out.response.mark_changed();
                        }
                    }
                }
                let cur_row = out.cursor_range.map(|c| out.galley.layout_from_cursor(c.primary).row);
                // Rows are lines here (no wrapping): the caret's line and column, and the selection.
                if let Some(c) = out.cursor_range.filter(|_| out.response.has_focus()) {
                    let lc = out.galley.layout_from_cursor(c.primary);
                    let [a, b] = c.sorted_cursors();
                    self.caret = Some((lc.row, usize::from(lc.column) + 1, usize::from(b.index) - usize::from(a.index)));
                }
                // The caret in another diagram of the file: that one is shown (and gets the inserts).
                if let Some((l, ..)) = self.caret {
                    let all = blocks(&self.code);
                    if let Some(k) = all.iter().position(|b| (b.0..=b.1).contains(&l)).filter(|&k| k != self.block.min(all.len() - 1)) {
                        self.pick_block(k, false);
                    }
                }
                let clip = ui.clip_rect();
                for (i, row) in out.galley.rows.iter().enumerate() {
                    let y = out.galley_pos.y + row.rect().center().y;
                    // Rows out of view are not painted: a long file would lay out every number each frame.
                    let (top, bottom) = (out.galley_pos.y + row.rect().top(), out.galley_pos.y + row.rect().bottom());
                    if (bottom < clip.top() || top > clip.bottom()) && self.flash.is_none_or(|f| f.0 != i) {
                        continue;
                    }
                    let is_err = err_line == Some(i + 1);
                    if let Some((fl, at)) = self.flash.filter(|(fl, _)| *fl == i) {
                        let band = egui::Rect::from_min_max(egui::pos2(g.min.x, out.galley_pos.y + row.rect().top()), egui::pos2(ed_rect.max.x, out.galley_pos.y + row.rect().bottom()));
                        let k = 1.0 - (at.elapsed().as_secs_f32() / 1.6).min(1.0);
                        if k > 0.0 {
                            ui.painter().rect_filled(band, 0.0, p.accent.gamma_multiply(0.28 * k));
                            ui.ctx().request_repaint();
                        } else {
                            self.flash = None;
                        }
                        if goto == Some(fl) {
                            ui.scroll_to_rect(band, Some(egui::Align::Center));
                        }
                    }
                    if is_err {
                        // The line's band, a red mark in the gutter, the message after the text
                        // and in full on hover.
                        let right = (out.galley_pos.x + out.galley.rect.right() + 400.0).max(ed_rect.max.x);
                        let band = egui::Rect::from_min_max(egui::pos2(g.min.x, out.galley_pos.y + row.rect().top()), egui::pos2(right, out.galley_pos.y + row.rect().bottom()));
                        ui.painter().rect_filled(band, 0.0, red.gamma_multiply(if p.dark { 0.18 } else { 0.10 }));
                        ui.painter().rect_filled(egui::Rect::from_min_size(band.min, egui::vec2(3.0, band.height())), 0.0, red);
                        if let Some(e) = &self.error {
                            let msg: String = error_text(e).lines().next().unwrap_or("").chars().take(120).collect();
                            ui.painter().text(egui::pos2(out.galley_pos.x + row.rect().right() + 28.0, y), egui::Align2::LEFT_CENTER, format!("● {msg}"), egui::FontId::proportional(11.5), red.gamma_multiply(0.85));
                            if ui.rect_contains_pointer(band) {
                                egui::Tooltip::always_open(ui.ctx().clone(), ui.layer_id(), id.with("err-tip"), egui::PopupAnchor::Pointer).show(|ui| {
                                    ui.label(RichText::new(crate::i18n::tf(format!("Dòng {}", i + 1))).family(crate::theme::semibold()).color(red));
                                    ui.label(RichText::new(error_text(e)).size(12.0));
                                });
                            }
                        }
                    }
                    let c = if is_err { red } else if Some(i) == cur_row { p.fg } else { p.fg3 };
                    ui.painter().text(egui::pos2(g.max.x - 10.0, y), egui::Align2::RIGHT_CENTER, (i + 1).to_string(), egui::FontId::monospace(11.5), c);
                }
                // Find matches: a soft band on each, a stronger one with an outline on the current.
                if let Some((ranges, cur, reveal)) = &found {
                    let cur = (*cur).min(ranges.len().saturating_sub(1));
                    for (k, &(a, b)) in ranges.iter().enumerate() {
                        let ra = out.galley.pos_from_cursor(egui::text::CCursor::new(a));
                        let rb = out.galley.pos_from_cursor(egui::text::CCursor::new(b));
                        let r = egui::Rect::from_min_max(ra.min, egui::pos2(rb.max.x.max(ra.min.x + 2.0), ra.max.y)).translate(out.galley_pos.to_vec2()).expand2(egui::vec2(1.0, 0.0));
                        if k == cur {
                            ui.painter().rect_filled(r, 2.0, Color32::from_rgb(0xf2, 0xb1, 0x3c).gamma_multiply(if p.dark { 0.45 } else { 0.55 }));
                            ui.painter().rect_stroke(r, 2.0, egui::Stroke::new(1.0, Color32::from_rgb(0xd2, 0x99, 0x22)), egui::StrokeKind::Outside);
                            if *reveal {
                                ui.scroll_to_rect(r.expand(30.0), Some(egui::Align::Center));
                            }
                        } else {
                            ui.painter().rect_filled(r, 2.0, Color32::from_rgb(0xf2, 0xb1, 0x3c).gamma_multiply(if p.dark { 0.20 } else { 0.25 }));
                        }
                    }
                }
                let changed = out.response.changed();
                if changed {
                    self.dirty = true;
                    self.changed_at = Some(Instant::now());
                    self.persist();
                    self.comp_quiet = false;
                }
                // Completion: Ctrl+Space, or typing the start of a keyword; the list follows the
                // cursor and closes when it moves away.
                let cur = out.cursor_range.filter(|_| out.response.has_focus()).map(|r| r.primary);
                match cur {
                    None => self.comp = None,
                    Some(cc) => {
                        let at: usize = cc.index.into();
                        let was = self.comp.as_ref().map(|c| (c.anchor(), c.end, c.explicit, c.sel));
                        let next = if explicit {
                            completions(&self.view(), at, true).map(|r| (r, true))
                        } else if changed {
                            match was {
                                // Typing on in a Ctrl+Space list: close once nothing matches any more.
                                Some((anchor, _, true, _)) => completions(&self.view(), at, true).filter(|r| r.iter().any(|x| x.0 != at) || at == anchor).map(|r| (r, true)),
                                _ if self.comp_quiet => None,
                                _ => completions(&self.view(), at, false).map(|r| (r, false)),
                            }
                        } else {
                            // Only the cursor moved: keep the list while it stays put.
                            was.filter(|w| w.1 == at).and_then(|_| self.comp.take()).map(|c| (c.items, c.explicit))
                        };
                        self.comp = next.map(|(items, explicit)| {
                            let anchor = items.iter().map(|x| x.0).min().unwrap_or(at);
                            let sel = was.filter(|w| w.0 == anchor).map_or(0, |w| w.3).min(items.len().saturating_sub(1));
                            CompState { items, sel, end: at, explicit }
                        });
                        if let Some(c) = &self.comp {
                            let anchor = out.galley.pos_from_cursor(egui::text::CCursor::new(c.anchor()));
                            let pos = out.galley_pos + anchor.left_bottom().to_vec2() + egui::vec2(-4.0, 2.0);
                            if let Some(i) = comp_popup(ui.ctx(), p, id, pos, c) {
                                self.accept_comp(ui.ctx(), id, i);
                            }
                        }
                    }
                }
            });
        });
    }

    /// Swaps in an edited text (a line command) and selects chars `a..b` in the editor.
    fn replace_keeping_cursor(&mut self, ctx: &egui::Context, id: egui::Id, code: String, a: usize, b: usize) {
        self.code = code;
        let mut st = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
        st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(a), egui::text::CCursor::new(b))));
        st.store(ctx, id);
        self.comp = None;
        self.dirty = true;
        self.changed_at = Some(Instant::now());
        self.persist();
    }

    /// Puts completion `i` of the open list into the text and selects its placeholder.
    fn accept_comp(&mut self, ctx: &egui::Context, id: egui::Id, i: usize) {
        let Some(c) = self.comp.take() else { return };
        let Some(&(start, item)) = c.items.get(i) else { return };
        let insert = if item.1.is_empty() { item.0 } else { item.1 };
        let (code, a, b) = expand(&self.code, start, c.end, insert);
        self.code = code;
        let mut st = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
        st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(a), egui::text::CCursor::new(b))));
        st.store(ctx, id);
        ctx.memory_mut(|m| m.request_focus(id));
        self.dirty = true;
        self.changed_at = Some(Instant::now());
        self.persist();
    }

    /// The find/replace bar at the top of the editor: Enter / Shift+Enter step through the
    /// matches, Esc closes it.
    fn find_bar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let Some(mut f) = self.find.take() else { return };
        let ranges = find_ranges(&self.code, &f.q, f.case);
        f.cur = f.cur.min(ranges.len().saturating_sub(1));
        let (mut close, mut step, mut one, mut all) = (false, 0i32, false, false);
        fn field<'a>(s: &'a mut String, hint: &str) -> egui::TextEdit<'a> {
            egui::TextEdit::singleline(s).align(egui::Align2::LEFT_CENTER).hint_text(hint.to_string()).min_size(egui::vec2(0.0, 26.0)).margin(egui::Margin::symmetric(8, 5))
        }
        egui::Frame::new().fill(p.bg2).inner_margin(egui::Margin::symmetric(8, 6)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
            let right_w = 24.0 * 4.0 + 4.0 * 4.0 + 64.0;
            ui.horizontal(|ui| {
                if kit::icon_btn(ui, p, if f.replace { "chevron-down" } else { "chevron-right" }, t("Bật/tắt thay thế")).clicked() {
                    f.replace = !f.replace;
                }
                let w = (ui.available_width() - right_w).max(80.0);
                let r = ui.add(field(&mut f.q, t("Tìm")).desired_width(w));
                if std::mem::take(&mut f.focus) {
                    r.request_focus();
                    if let Some(mut st) = egui::TextEdit::load_state(ui.ctx(), r.id) {
                        st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(f.q.chars().count()))));
                        st.store(ui.ctx(), r.id);
                    }
                }
                if r.changed() {
                    f.cur = 0;
                    f.reveal = true;
                }
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    step = if ui.input(|i| i.modifiers.shift) { -1 } else { 1 };
                    r.request_focus();
                }
                if (r.has_focus() || r.lost_focus()) && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    close = true;
                }
                let info = if f.q.is_empty() {
                    RichText::new("")
                } else if ranges.is_empty() {
                    RichText::new(t("Không có kết quả")).color(err_red(p))
                } else {
                    RichText::new(format!("{} / {}", f.cur + 1, ranges.len())).color(p.fg2)
                };
                ui.add_sized([64.0, 24.0], egui::Label::new(info.size(11.5)).truncate());
                let aa = egui::Button::selectable(f.case, RichText::new("Aa").size(11.5)).min_size(egui::vec2(24.0, 24.0)).corner_radius(6);
                if ui.add(aa).on_hover_text(t("Phân biệt hoa/thường")).clicked() {
                    f.case = !f.case;
                    f.reveal = true;
                }
                if kit::icon_btn(ui, p, "arrow-up", t("Kết quả trước (Shift+Enter)")).clicked() {
                    step = -1;
                }
                if kit::icon_btn(ui, p, "arrow-down", t("Kết quả sau (Enter)")).clicked() {
                    step = 1;
                }
                if kit::icon_btn(ui, p, "x", t("Đóng (Esc)")).clicked() {
                    close = true;
                }
            });
            if f.replace {
                ui.horizontal(|ui| {
                    ui.add_space(28.0);
                    let w = (ui.available_width() - 200.0).max(80.0);
                    let r = ui.add(field(&mut f.with, t("Thay bằng")).desired_width(w));
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        one = true;
                        r.request_focus();
                    }
                    let has = !ranges.is_empty();
                    if ui.add_enabled(has, |ui: &mut egui::Ui| kit::btn(ui, p, "", t("Thay thế"))).clicked() {
                        one = true;
                    }
                    if ui.add_enabled(has, |ui: &mut egui::Ui| kit::btn(ui, p, "", t("Thay tất cả"))).clicked() {
                        all = true;
                    }
                });
            }
        });
        let line = ui.cursor().min.y;
        ui.painter().hline(ui.max_rect().x_range(), line, egui::Stroke::new(1.0, p.border));
        if step != 0 && !ranges.is_empty() {
            f.cur = find_step(f.cur, ranges.len(), step < 0);
            f.reveal = true;
        }
        let mut edited = false;
        if one {
            if let Some(&(a, b)) = ranges.get(f.cur) {
                self.code = replace_range(&self.code, a, b, &f.with);
                f.cur = next_after(&find_ranges(&self.code, &f.q, f.case), a + f.with.chars().count());
                f.reveal = true;
                edited = true;
            }
        }
        if all {
            let (code, n) = replace_every(&self.code, &f.q, &f.with, f.case);
            if n > 0 {
                // The text before goes into the history: Ctrl+Z does not undo this.
                self.snapshot(false);
                self.code = code;
                f.cur = 0;
                edited = true;
                self.note(crate::i18n::tf(format!("Đã thay {n} chỗ (bản trước nằm trong Lịch sử)")));
            }
        }
        if edited {
            self.dirty = true;
            self.changed_at = Some(Instant::now());
            self.persist();
        }
        if !close {
            self.find = Some(f);
        }
    }

    /// The Ctrl+G bar at the top of the editor: Enter goes to the line, Esc closes.
    fn goto_bar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let Some((mut q, focus)) = self.goto_q.take() else { return };
        let lines = self.code.split('\n').count();
        let (mut go, mut close) = (false, false);
        egui::Frame::new().fill(p.bg2).inner_margin(egui::Margin::symmetric(8, 6)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(RichText::new(t("Đến dòng")).size(12.0).color(p.fg2));
                let w = (ui.available_width() - 36.0).max(60.0);
                let hint = crate::i18n::tf(format!("Dòng hoặc dòng:cột (1–{lines})"));
                let bad = !q.trim().is_empty() && parse_goto(&q, lines).is_none();
                let r = ui.add(egui::TextEdit::singleline(&mut q).align(egui::Align2::LEFT_CENTER).hint_text(hint).desired_width(w).min_size(egui::vec2(0.0, 26.0)).margin(egui::Margin::symmetric(8, 5)).text_color_opt(bad.then(|| err_red(p))));
                if focus {
                    r.request_focus();
                }
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    go = true;
                }
                if (r.has_focus() || r.lost_focus()) && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    close = true;
                }
                if kit::icon_btn(ui, p, "x", t("Đóng (Esc)")).clicked() {
                    close = true;
                }
            });
        });
        let line = ui.cursor().min.y;
        ui.painter().hline(ui.max_rect().x_range(), line, egui::Stroke::new(1.0, p.border));
        if go {
            match parse_goto(&q, lines) {
                Some((l, c)) => {
                    self.goto = Some((l, Some(c)));
                    return;
                }
                // Keep the bar (and the keyboard) for a fix.
                None => {
                    self.goto_q = Some((q, true));
                    return;
                }
            }
        }
        if !close {
            self.goto_q = Some((q, false));
        }
    }

    fn config_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        // The whole tab scrolls: a short editor (stacked layout) would cut off the JSON and the notes.
        egui::ScrollArea::vertical().id_salt("mm-config-page").auto_shrink(false).show(ui, |ui| {
        egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
            ui.label(RichText::new(t("Cấu hình Mermaid (JSON), giống tab Config của mermaid.live.")).size(12.0).color(p.fg2));
            ui.label(RichText::new(t("Hỗ trợ: theme, themeVariables (primaryColor, lineColor, textColor, background, fontSize…), nodeSpacing, rankSpacing.")).size(11.5).color(p.fg3));
            ui.add_space(6.0);
            let valid = self.config.trim().is_empty() || config_object(&self.config).is_some();
            if !valid {
                ui.label(RichText::new(t("⚠ JSON không hợp lệ: đang bỏ qua cấu hình")).size(12.0).color(err_red(p)));
            }
            ui.horizontal_wrapped(|ui| {
                for (label, cfg) in [
                    ("Trống", DEFAULT_CONFIG),
                    ("Default", "{\n  \"theme\": \"default\"\n}\n"),
                    ("Dark", "{\n  \"theme\": \"dark\"\n}\n"),
                    ("Màu riêng", "{\n  \"theme\": \"base\",\n  \"themeVariables\": {\n    \"primaryColor\": \"#e8f0fe\",\n    \"primaryBorderColor\": \"#1a73e8\",\n    \"primaryTextColor\": \"#0b2a5b\",\n    \"lineColor\": \"#1a73e8\",\n    \"fontSize\": \"15px\"\n  }\n}\n"),
                    ("Giãn rộng", "{\n  \"theme\": \"default\",\n  \"flowchart\": {\n    \"nodeSpacing\": 80,\n    \"rankSpacing\": 90\n  }\n}\n"),
                ] {
                    if kit::btn(ui, p, "", t(label)).clicked() {
                        self.config = cfg.to_string();
                        self.persist();
                    }
                }
            });
            ui.add_space(6.0);
            let mut lay = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap: f32| {
                let mut job = json_job(buf.as_str(), p);
                job.wrap.max_width = wrap;
                ui.fonts_mut(|f| f.layout_job(job))
            };
            egui::Frame::new().fill(p.bg2).stroke(egui::Stroke::new(1.0, if valid { p.border } else { err_red(p) })).corner_radius(6).inner_margin(8).show(ui, |ui| {
                // Grows with the JSON; the tab's scroll area moves it.
                if ui.add(egui::TextEdit::multiline(&mut self.config).font(egui::TextStyle::Monospace).code_editor().frame(egui::Frame::NONE).desired_rows(16).desired_width(f32::INFINITY).layouter(&mut lay)).changed() {
                    self.persist();
                }
            });
            ui.add_space(6.0);
            ui.label(RichText::new(t("Thứ tự ưu tiên: %%{init: {...}}%% trong code → Theme trên thanh công cụ → \"theme\" ở đây. Để Theme = \"Theo app\" thì \"theme\" ở đây mới có tác dụng.")).size(11.5).color(p.fg3));
        });
        });
    }

    fn history_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let mut restore = None;
        let mut remove = None;
        let mut pin = None;
        if self.hist_diff.0 != self.code {
            self.hist_diff = (self.code.clone(), Default::default());
        }
        egui::Frame::new().inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
            ui.horizontal(|ui| {
                if ui.add(kit::primary(t("Lưu phiên bản"), p).min_size(egui::vec2(0.0, 30.0))).on_hover_text(t("Ghim nội dung hiện tại vào lịch sử")).clicked() {
                    self.snapshot(true);
                    self.note(t("Đã lưu phiên bản"));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.history.iter().any(|s| !s.pinned) && kit::btn(ui, p, "", t("Xoá hết (trừ đã ghim)")).clicked() {
                        self.confirm = Some(Confirm::ClearHistory);
                    }
                });
            });
            ui.label(RichText::new(t("Tự lưu khi sơ đồ vẽ được (tối đa 1 lần/phút), khi mở file, đổi mẫu hoặc lưu.")).size(11.5).color(p.fg3));
            ui.add_space(4.0);
            egui::ScrollArea::vertical().id_salt("mm-hist").auto_shrink(false).show(ui, |ui| {
                if self.history.is_empty() {
                    kit::empty_state(ui, p, "clock", RichText::new(t("Chưa có phiên bản nào.")).family(crate::theme::semibold()).size(14.0), t("Bấm Lưu phiên bản để ghim nội dung hiện tại"), |_| {});
                }
                for (i, s) in self.history.iter().enumerate().rev() {
                    let w = ui.available_width();
                    let (r, resp) = ui.allocate_exact_size(egui::vec2(w, 50.0), egui::Sense::click());
                    // Rows out of view cost nothing: up to 100 versions of a large text.
                    if !ui.is_rect_visible(r) {
                        continue;
                    }
                    let current = s.code == self.code;
                    if current {
                        ui.painter().rect_filled(r, 6.0, kit::accent_bg(p));
                    } else if resp.hovered() {
                        ui.painter().rect_filled(r, 6.0, p.bg3);
                    }
                    let kind = kind_of(&s.code).map_or("?", |k| k.0);
                    let first = s.code.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("%%")).nth(1).unwrap_or("");
                    ui.painter().text(r.left_top() + egui::vec2(10.0, 14.0), egui::Align2::LEFT_CENTER, format!("{}{kind}", if s.pinned { "📌 " } else { "" }), egui::FontId::new(13.0, crate::theme::semibold()), p.fg);
                    ui.painter().text(r.right_top() + egui::vec2(-10.0, 14.0), egui::Align2::RIGHT_CENTER, format!("{} · {} {}", ago(s.at), s.code.lines().count(), t("dòng")), egui::FontId::proportional(11.5), p.fg3);
                    // How this version differs from the text now: "+2 −1" (lines), counted once
                    // per text and only for rows in view.
                    let mut diff_w = 0.0;
                    if !current && ui.is_rect_visible(r) {
                        let code = &self.code;
                        let (add, del) = *self.hist_diff.1.entry((s.at, s.code.len())).or_insert_with(|| line_changes(code, &s.code));
                        let font = egui::FontId::proportional(11.5);
                        let mut x = r.right() - 10.0;
                        for (txt, c) in [(format!("−{del}"), kit::bad_text(p)), (format!("+{add}"), kit::ok_text(p))] {
                            let g = ui.painter().layout_no_wrap(txt, font.clone(), c);
                            x -= g.size().x;
                            ui.painter().galley(egui::pos2(x, r.top() + 34.0 - g.size().y / 2.0), g, c);
                            x -= 6.0;
                        }
                        diff_w = r.right() - 10.0 - x;
                    }
                    let first: String = first.chars().take(300).collect();
                    let mono = egui::FontId::monospace(11.5);
                    let first = kit::elide_with(&first, (w - 30.0 - diff_w).max(30.0), |x| ui.fonts_mut(|f| f.layout_no_wrap(x.to_string(), mono.clone(), p.fg2).size().x));
                    ui.painter().text(r.left_top() + egui::vec2(10.0, 34.0), egui::Align2::LEFT_CENTER, first, egui::FontId::monospace(11.5), p.fg2);
                    let resp = resp.on_hover_text(s.code.lines().take(12).collect::<Vec<_>>().join("\n"));
                    if resp.clicked() && !current {
                        restore = Some(s.code.clone());
                    }
                    resp.context_menu(|ui| {
                        if ui.button(t("Khôi phục")).clicked() {
                            restore = Some(s.code.clone());
                            ui.close();
                        }
                        if ui.button(if s.pinned { t("Bỏ ghim") } else { t("Ghim") }).clicked() {
                            pin = Some(i);
                            ui.close();
                        }
                        if ui.button(t("Sao chép nội dung")).clicked() {
                            ui.ctx().copy_text(s.code.clone());
                            ui.close();
                        }
                        // A pinned version is one the user chose to keep: unpin it first.
                        if ui.add_enabled(!s.pinned, egui::Button::new(t("Xoá"))).on_disabled_hover_text(t("Bỏ ghim trước khi xoá")).clicked() {
                            remove = Some(i);
                            ui.close();
                        }
                    });
                }
            });
        });
        if let Some(c) = restore {
            self.set_code(&c, false);
            self.dirty = true;
            self.note(t("Đã khôi phục phiên bản (bản trước đó vẫn nằm trong lịch sử)"));
        }
        if let Some(i) = pin {
            self.history[i].pinned = !self.history[i].pinned;
            self.save_history();
        }
        if let Some(i) = remove {
            self.history.remove(i);
            self.save_history();
        }
    }

    /// A small map of the whole diagram over the preview's corner while it does not fit the view:
    /// the lit box is what the view shows; click or drag on the map to move there.
    fn minimap_ui(&mut self, ui: &mut egui::Ui, p: &Palette, pv_rect: egui::Rect, base: egui::Pos2) {
        let Some(tex) = self.tex.as_ref().map(|t| t.id()) else { return };
        if self.fit || self.natural.x <= 0.0 || pv_rect.width() < 360.0 || pv_rect.height() < 260.0 {
            return;
        }
        let rect = egui::Rect::from_center_size(base + self.pan, self.natural * self.zoom);
        if pv_rect.contains_rect(rect) {
            return;
        }
        let ms = minimap_size(self.natural, egui::vec2(180.0, 120.0));
        if ms.x < 8.0 || ms.y < 8.0 {
            return;
        }
        let mr = egui::Rect::from_min_size(pv_rect.right_bottom() - egui::vec2(20.0 + ms.x, 66.0 + ms.y), ms);
        let outer = mr.expand(6.0);
        let painter = ui.painter_at(pv_rect);
        let shadow = egui::epaint::Shadow { offset: [0, 2], blur: 10, spread: 0, color: Color32::from_black_alpha(if p.dark { 80 } else { 22 }) };
        painter.add(shadow.as_shape(outer, 8));
        painter.rect(outer, 8, p.bg, egui::Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
        let [r, g, b, _] = self.svg_bg;
        painter.rect_filled(mr, 2, Color32::from_rgb(r, g, b));
        painter.image(tex, mr, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
        let k = ms.x / self.natural.x;
        if let Some(v) = visible_part(pv_rect, rect, self.zoom) {
            let vr = egui::Rect::from_min_max(mr.min + v.min.to_vec2() * k, mr.min + v.max.to_vec2() * k).intersect(mr);
            painter.rect_filled(vr, 2, p.accent.gamma_multiply(0.14));
            painter.rect_stroke(vr, 2, egui::Stroke::new(1.5, p.accent), egui::StrokeKind::Inside);
        }
        let resp = ui.interact(outer, ui.make_persistent_id("mm-minimap"), egui::Sense::click_and_drag()).on_hover_text(t("Bản đồ thu nhỏ: bấm hoặc kéo để di chuyển"));
        if resp.hovered() || resp.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Move);
        }
        if let Some(pos) = resp.interact_pointer_pos().filter(|_| resp.is_pointer_button_down_on() || resp.clicked()) {
            let pt = (((pos - mr.min) / k).to_pos2()).clamp(egui::Pos2::ZERO, self.natural.to_pos2());
            self.pan = pan_to_show(pt, self.natural, self.zoom, base, pv_rect.center());
        }
    }

    /// "Diagram 1 / 3" with previous and next at the preview's bottom left (`up` above its edge),
    /// for a Markdown file with several diagrams.
    fn block_bar(&mut self, ui: &mut egui::Ui, p: &Palette, pv_rect: egui::Rect, up: f32) {
        let n = blocks(&self.code).len();
        if n < 2 {
            return;
        }
        let cur = self.block.min(n - 1);
        let mut to = None;
        let r = egui::Rect::from_min_size(pv_rect.left_bottom() + egui::vec2(14.0, -up), egui::vec2(200.0, 38.0));
        let mut bui = ui.new_child(egui::UiBuilder::new().max_rect(r));
        egui::Frame::new()
            .fill(p.bg)
            .stroke(egui::Stroke::new(1.0, p.border))
            .corner_radius(19)
            .shadow(egui::epaint::Shadow { offset: [0, 2], blur: 10, spread: 0, color: Color32::from_black_alpha(if p.dark { 80 } else { 22 }) })
            .inner_margin(egui::Margin::symmetric(10, 4))
            .show(&mut bui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if ui.add_enabled(cur > 0, |ui: &mut egui::Ui| kit::icon_btn(ui, p, "chevron-left", t("Sơ đồ trước trong file"))).clicked() {
                        to = Some(cur - 1);
                    }
                    ui.label(RichText::new(crate::i18n::tf(format!("Sơ đồ {} / {}", cur + 1, n))).size(12.5).color(p.fg2));
                    if ui.add_enabled(cur + 1 < n, |ui: &mut egui::Ui| kit::icon_btn(ui, p, "chevron-right", t("Sơ đồ sau trong file"))).clicked() {
                        to = Some(cur + 1);
                    }
                });
            });
        if let Some(k) = to {
            self.pick_block(k, true);
            ui.ctx().request_repaint();
        }
    }

    fn preview_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, pv_rect: egui::Rect, ppp: f32) {
        let dark = p.dark;
        // Preview: dotted canvas, diagram on a card.
        let canvas = if dark { p.bg2 } else { p.panel };
        let painter = ui.painter_at(pv_rect);
        painter.rect_filled(pv_rect, 0.0, canvas);
        let dot = if dark { Color32::from_white_alpha(14) } else { Color32::from_black_alpha(22) };
        let step = 18.0;
        let ox = self.pan.x.rem_euclid(step);
        let oy = self.pan.y.rem_euclid(step);
        let mut y = pv_rect.min.y + oy;
        while y < pv_rect.max.y {
            let mut x = pv_rect.min.x + ox;
            while x < pv_rect.max.x {
                painter.circle_filled(egui::pos2(x, y), 1.0, dot);
                x += step;
            }
            y += step;
        }
        let resp = ui.interact(pv_rect, ui.make_persistent_id("mm-preview"), egui::Sense::click_and_drag());
        // (Below the smallest step of the zoom buttons too: a long diagram in a split pane was cut off.)
        if self.fit && self.natural.x > 0.0 {
            self.zoom = ((pv_rect.width() - 80.0) / self.natural.x).min((pv_rect.height() - 110.0) / self.natural.y).clamp(0.02, if self.present { 3.0 } else { 1.0 });
        }
        // The diagram's center sits here when not panned.
        let base = pv_rect.center() - egui::vec2(0.0, 16.0);
        if resp.hovered() {
            // egui turns Ctrl+wheel (and pinch) into a zoom factor, a plain wheel into scrolling.
            let (scroll, zoom) = ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta()));
            if zoom != 1.0 && self.natural.x > 0.0 {
                let z1 = (self.zoom * zoom).clamp(ZOOM_MIN, ZOOM_MAX);
                let at = resp.hover_pos().unwrap_or(base);
                self.pan = zoom_pan(self.pan, base, self.zoom, z1, at);
                self.zoom = z1;
                self.fit = false;
            } else if scroll != egui::Vec2::ZERO {
                self.pan += scroll;
            }
        }
        if resp.dragged() {
            self.pan += resp.drag_delta();
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        } else if resp.hovered() {
            ctx.set_cursor_icon(egui::CursorIcon::Grab);
        }
        if resp.double_clicked() {
            self.fit = true;
            self.pan = egui::Vec2::ZERO;
        }
        // + / − / 0 (fit) / 1 (1:1) while no text box has the keyboard, like an image viewer.
        if self.natural.x > 0.0 && self.confirm.is_none() && !self.ai_open && ctx.memory(|m| m.focused().is_none()) {
            let none = egui::Modifiers::NONE;
            let (zin, zout, fit, one, width) = ui.input_mut(|i| {
                (i.consume_key(none, egui::Key::Plus) || i.consume_key(none, egui::Key::Equals), i.consume_key(none, egui::Key::Minus), i.consume_key(none, egui::Key::Num0), i.consume_key(none, egui::Key::Num1), i.consume_key(none, egui::Key::Num2))
            });
            if width {
                self.fit = false;
                (self.zoom, self.pan) = width_fit(self.natural, pv_rect, base, self.present);
            }
            if zin || zout {
                let z1 = zoom_step(self.zoom, zin);
                self.pan = zoom_pan(self.pan, base, self.zoom, z1, base);
                self.zoom = z1;
                self.fit = false;
            }
            if fit {
                self.fit = true;
                self.pan = egui::Vec2::ZERO;
            }
            if one {
                self.zoom = 1.0;
                self.fit = false;
                self.pan = egui::Vec2::ZERO;
            }
        }
        resp.context_menu(|ui| {
            let has = !self.svg.is_empty();
            if ui.add_enabled(has, egui::Button::new(t("Sao chép ảnh PNG"))).clicked() {
                self.copy_image(ui.ctx());
                ui.close();
            }
            if ui.add_enabled(has, egui::Button::new(t("Xuất PNG…"))).clicked() {
                self.ask("png", format!("{}.png", self.base_name()));
                ui.close();
            }
            if ui.add_enabled(has, egui::Button::new(t("Xuất SVG…"))).clicked() {
                self.ask("svg", format!("{}.svg", self.base_name()));
                ui.close();
            }
            ui.separator();
            if ui.add_enabled(has, egui::Button::new(t("Sao chép mã SVG"))).clicked() {
                ui.ctx().copy_text(self.export_svg());
                self.note(t("Đã copy SVG vào clipboard"));
                ui.close();
            }
            if ui.button(t("Vừa khung")).clicked() {
                self.fit = true;
                self.pan = egui::Vec2::ZERO;
                ui.close();
            }
            let turned = flip_direction(&self.view()).map(|v| merge_block(&self.code, self.block, &v));
            if let Some(code) = turned {
                if ui.button(t("Đổi hướng sơ đồ (ngang / dọc)")).on_hover_text(t("Sửa LR ↔ TD, RL ↔ BT ở dòng đầu")).clicked() {
                    self.code = code;
                    self.dirty = true;
                    self.fit = true;
                    self.pan = egui::Vec2::ZERO;
                    self.force = true;
                    self.persist();
                    ui.close();
                }
            }
        });
        // Keep the pixels sharp at the current zoom.
        let want = (self.zoom * ppp).clamp(0.25, 4.0);
        // With auto render off, edits waiting for "Vẽ" must not keep the zoomed picture blurry.
        if self.rx.is_none() && (self.changed_at.is_none() || self.manual) && !(0.9..=1.12).contains(&(want / self.tex_scale)) {
            self.reraster(ctx, want);
        }
        if let Some(tex) = &self.tex {
            let size = self.natural * self.zoom;
            let rect = egui::Rect::from_center_size(base + self.pan, size);
            let card = rect.expand(14.0);
            let shadow = egui::epaint::Shadow { offset: [0, 4], blur: 18, spread: 0, color: Color32::from_black_alpha(if dark { 90 } else { 28 }) };
            painter.add(shadow.as_shape(card, 10));
            let [r, g, b, _] = self.svg_bg;
            painter.rect(card, 10, Color32::from_rgb(r, g, b), egui::Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
            painter.image(tex.id(), rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
            // Hovering a shape outlines it; a click selects its line in the editor.
            let z = self.zoom;
            let hit = resp.hover_pos().filter(|_| !self.present && !resp.dragged()).and_then(|pos| {
                let sp = ((pos - rect.min) / z).to_pos2();
                self.hits.iter().filter(|(r, _)| r.expand(2.0).contains(sp)).min_by(|a, b| a.0.area().total_cmp(&b.0.area())).copied()
            });
            if let Some((r, l)) = hit {
                let sr = egui::Rect::from_min_max(rect.min + r.min.to_vec2() * z, rect.min + r.max.to_vec2() * z).expand(4.0);
                painter.rect_stroke(sr, 4, egui::Stroke::new(1.5, p.accent), egui::StrokeKind::Outside);
                let tag = crate::i18n::tf(format!("Dòng {}", l + 1));
                painter.text(sr.right_top() + egui::vec2(0.0, -3.0), egui::Align2::RIGHT_BOTTOM, tag, egui::FontId::proportional(11.0), p.accent);
                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                if resp.clicked() {
                    self.goto = Some((l, None));
                    self.side = Side::Code;
                }
            }
            // The editor's caret line: its shapes get a light outline (not over a hovered one).
            if let Some(l) = self.caret.map(|c| c.0).filter(|_| self.outline_hover.is_none() && !self.present) {
                for (r, _) in self.hits.iter().filter(|h| h.1 == l && hit.is_none_or(|x| x.0 != h.0)) {
                    let sr = egui::Rect::from_min_max(rect.min + r.min.to_vec2() * z, rect.min + r.max.to_vec2() * z).expand(4.0);
                    painter.rect_stroke(sr, 4, egui::Stroke::new(1.5, p.accent.gamma_multiply(0.55)), egui::StrokeKind::Outside);
                }
            }
            // The Outline row under the pointer: its shapes, outlined.
            if let Some(l) = self.outline_hover {
                for (r, _) in self.hits.iter().filter(|h| h.1 == l) {
                    let sr = egui::Rect::from_min_max(rect.min + r.min.to_vec2() * z, rect.min + r.max.to_vec2() * z).expand(4.0);
                    painter.rect_filled(sr, 4, p.accent.gamma_multiply(0.10));
                    painter.rect_stroke(sr, 4, egui::Stroke::new(2.0, p.accent), egui::StrokeKind::Outside);
                }
            }
        } else if self.error.is_none() {
            painter.text(pv_rect.center(), egui::Align2::CENTER_CENTER, t("Đang vẽ…"), egui::FontId::proportional(14.0), p.fg2);
        } else if !self.error_open && pv_rect.height() > 280.0 {
            // An error before the first drawing: say so instead of leaving the canvas blank.
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(pv_rect.shrink2(egui::vec2(24.0, 0.0)).with_min_y(pv_rect.min.y + 90.0)));
            kit::empty_state(&mut ui, p, "mermaid", RichText::new(t("Chưa vẽ được sơ đồ")).family(crate::theme::semibold()).size(14.0), t("Sửa chỗ lỗi nêu ở trên, sơ đồ sẽ hiện tại đây"), |_| {});
        }

        // Floating zoom bar, bottom right: as far from the edge as the error banner, whatever its
        // words take (its width is the last frame's).
        let zw_id = egui::Id::NULL.with("mm-zoom-w");
        let zw = ctx.data(|d| d.get_temp::<f32>(zw_id)).unwrap_or(270.0);
        let zb = egui::Rect::from_min_size(pv_rect.right_bottom() - egui::vec2(zw + 14.0, 52.0), egui::vec2(zw, 38.0));
        let mut zui = ui.new_child(egui::UiBuilder::new().max_rect(zb));
        // A preview narrower than the bar: it would cover the editor; keys and Ctrl+wheel still zoom.
        // Nothing drawn yet: nothing to zoom.
        if pv_rect.width() < zw + 28.0 || self.tex.is_none() {
            zui.set_invisible();
        }
        let bar = egui::Frame::new()
            .fill(p.bg)
            .stroke(egui::Stroke::new(1.0, p.border))
            .corner_radius(19)
            .shadow(egui::epaint::Shadow { offset: [0, 2], blur: 10, spread: 0, color: Color32::from_black_alpha(if dark { 80 } else { 22 }) })
            .inner_margin(egui::Margin::symmetric(10, 4))
            .show(&mut zui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    let flat = |t: &str| egui::Button::new(RichText::new(t).size(14.0)).frame(false).min_size(egui::vec2(28.0, 26.0));
                    if ui.add(flat("−")).on_hover_text(t("Thu nhỏ (Ctrl+lăn chuột)")).clicked() {
                        let z1 = zoom_step(self.zoom, false);
                        self.pan = zoom_pan(self.pan, base, self.zoom, z1, base);
                        self.zoom = z1;
                        self.fit = false;
                    }
                    ui.add_sized([46.0, 26.0], egui::Label::new(RichText::new(format!("{}%", (self.zoom * 100.0).round())).size(12.5).color(p.fg2)));
                    if ui.add(flat("+")).on_hover_text(t("Phóng to (Ctrl+lăn chuột)")).clicked() {
                        let z1 = zoom_step(self.zoom, true);
                        self.pan = zoom_pan(self.pan, base, self.zoom, z1, base);
                        self.zoom = z1;
                        self.fit = false;
                    }
                    ui.separator();
                    // "Fit" and "1:1": the same pill, lit while that zoom is on.
                    let pill = |on: bool, s: &str| egui::Button::selectable(on, RichText::new(s).size(12.5)).min_size(egui::vec2(40.0, 26.0)).corner_radius(13);
                    if ui.add(pill(self.fit, t("Vừa"))).on_hover_text(t("Vừa khung (nhấp đúp vào vùng vẽ)")).clicked() {
                        self.fit = true;
                        self.pan = egui::Vec2::ZERO;
                    }
                    if ui.add(pill(false, t("Bề rộng"))).on_hover_text(t("Vừa bề rộng, xem từ trên xuống (phím 2)")).clicked() {
                        self.fit = false;
                        (self.zoom, self.pan) = width_fit(self.natural, pv_rect, base, self.present);
                    }
                    if ui.add(pill(!self.fit && (self.zoom - 1.0).abs() < 1e-3, "1:1")).on_hover_text(t("Kích thước thật")).clicked() {
                        self.zoom = 1.0;
                        self.fit = false;
                        self.pan = egui::Vec2::ZERO;
                    }
                });
            });
        let w = bar.response.rect.width();
        if (w - zw).abs() > 0.5 {
            ctx.data_mut(|d| d.insert_temp(zw_id, w));
            ctx.request_repaint();
        }

        self.minimap_ui(ui, p, pv_rect, base);
        self.block_bar(ui, p, pv_rect, if pv_rect.width() < zw + 230.0 { 98.0 } else { 52.0 });

        // Error banner (the last good diagram stays visible); click for the full text.
        if let Some(e) = self.error.clone() {
            let full = self.error_open;
            // A missing bracket or `end` needs no AI. Worked out once per text, not every frame.
            if self.fix_for.as_ref().is_none_or(|f| f.0 != self.code) {
                self.fix_for = Some((self.code.clone(), Some(&self.code).filter(|c| c.len() < 50_000).and_then(|_| quick_fix(&self.view())).map(|(what, v)| (what, merge_block(&self.code, self.block, &v)))));
            }
            let fix = self.fix_for.as_ref().and_then(|f| f.1.clone());
            let place = error_pos(&e).filter(|_| !self.present);
            let at = place.map(|(l, col)| match col {
                Some(c) => crate::i18n::tf(format!("Dòng {l}, cột {c}")),
                None => crate::i18n::tf(format!("Dòng {l}")),
            });
            let msg = if self.present { &e } else { error_text(&e) }.lines().next().unwrap_or("").to_string();
            let busy = self.ai_rx.is_some();
            let ai_label = if busy { t("AI đang sửa…") } else { t("Sửa bằng AI") };
            let fix_label = fix.as_ref().map(|f| crate::i18n::tf(format!("Thêm {} còn thiếu", f.0)));
            // The message keeps its words: when they do not fit beside the buttons, these go under it.
            let need = ui.fonts_mut(|f| {
                let mut w = |s: &str, size: f32| f.layout_no_wrap(s.to_string(), egui::FontId::proportional(size), p.fg).size().x;
                let btns: f32 = [Some(ai_label), Some(t("Sao chép")), fix_label.as_deref()].into_iter().flatten().map(|s| w(s, 12.0) + 32.0).sum();
                w(&msg, 12.5) + at.as_deref().map_or(0.0, |s| w(s, 14.0) + 36.0) + btns + 70.0
            });
            let room = pv_rect.width() - 28.0;
            let one_row = need <= room;
            let h = if one_row { 46.0 } else { 80.0 } + if full { 104.0 } else { 0.0 };
            let r = egui::Rect::from_min_size(pv_rect.min + egui::vec2(14.0, 14.0), egui::vec2(room, h));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r));
            let (fill, stroke, text) = if dark {
                (Color32::from_rgb(0x3d, 0x1d, 0x20), Color32::from_rgb(0x8e, 0x2f, 0x35), Color32::from_rgb(0xff, 0xa1, 0x98))
            } else {
                (Color32::from_rgb(0xff, 0xeb, 0xe9), Color32::from_rgb(0xf5, 0xb5, 0xb0), Color32::from_rgb(0x82, 0x07, 0x1e))
            };
            let (mut go, mut ask_ai, mut copy, mut fixed) = (None, false, false, None);
            let mut buttons = |ui: &mut egui::Ui, order: [u8; 3]| order.into_iter().for_each(|n| match n {
                0 => {
                    if let Some((label, (_, code))) = fix_label.as_deref().zip(fix.as_ref()) {
                        if ui.add(egui::Button::new(RichText::new(label).size(12.0))).on_hover_text(t("Đóng phần còn mở; bản cũ nằm trong Lịch sử")).clicked() {
                            fixed = Some(code.clone());
                        }
                    }
                }
                1 => {
                    if ui.add_enabled(!busy, egui::Button::new(RichText::new(ai_label).size(12.0))).on_hover_text(t("Gửi mã và lỗi tới Claude để sửa")).clicked() {
                        ask_ai = true;
                    }
                }
                _ => {
                    if ui.add(egui::Button::new(RichText::new(t("Sao chép")).size(12.0))).on_hover_text(t("Sao chép toàn bộ thông báo lỗi")).clicked() {
                        copy = true;
                    }
                }
            });
            let fr = egui::Frame::new().fill(fill).stroke(egui::Stroke::new(1.0, stroke)).corner_radius(8).inner_margin(egui::Margin::symmetric(12, 8)).show(&mut child, |ui| {
                ui.set_width(r.width() - 24.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("⚠").color(text));
                    if let Some(((l, col), at)) = place.zip(at.as_ref()) {
                        // The place, as a link: the editor jumps there.
                        let link = ui.add(egui::Button::new(RichText::new(format!("{at} ↗")).family(crate::theme::semibold()).color(text).underline()).frame(false));
                        if link.on_hover_text(t("Đến chỗ lỗi trong trình soạn thảo")).clicked() {
                            go = Some((l.saturating_sub(1), col));
                        }
                    }
                    if one_row {
                        ui.label(RichText::new(&msg).size(12.5).color(text));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| buttons(ui, [2, 1, 0]));
                    } else {
                        ui.add(egui::Label::new(RichText::new(&msg).size(12.5).color(text)).truncate());
                    }
                });
                if !one_row {
                    ui.horizontal(|ui| buttons(ui, [0, 1, 2]));
                }
                if full {
                    egui::ScrollArea::vertical().max_height(96.0).show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(&e).monospace().size(11.5).color(text)).wrap());
                    });
                }
            });
            let acted = go.is_some() || ask_ai || copy || fixed.is_some();
            if let Some(at) = go {
                self.goto = Some(at);
                self.side = Side::Code;
            }
            if ask_ai {
                self.ai_start(true);
            }
            if let Some(code) = fixed {
                self.set_code(&code, false);
                self.dirty = true;
            }
            if copy {
                ui.ctx().copy_text(e.clone());
                self.note(t("Đã copy thông báo lỗi"));
            }
            if fr.response.interact(egui::Sense::click()).on_hover_text(t("Bấm để xem đầy đủ")).clicked() && !acted {
                self.error_open = !self.error_open;
            }
        }
    }
}

/// The editor's keyboard shortcuts (the toolbar's keyboard button shows them on hover).
fn shortcuts_ui(ui: &mut egui::Ui, p: &Palette) {
    ui.label(RichText::new(t("Phím tắt")).family(crate::theme::semibold()));
    ui.add_space(4.0);
    let rows: [(&str, &str); 20] = [
        ("Ctrl+Enter", t("Vẽ lại ngay")),
        ("Ctrl+S", t("Lưu")),
        ("Ctrl+Shift+S", t("Lưu thành")),
        ("Ctrl+Shift+E", t("Xuất PNG…")),
        ("Ctrl+Shift+C", t("Sao chép ảnh PNG")),
        ("Ctrl+F / Ctrl+H", t("Tìm / Thay thế")),
        ("Ctrl+G", t("Đến dòng")),
        ("Ctrl+Space", t("Gợi ý")),
        ("Ctrl+/", t("Bật/tắt chú thích %% cho dòng")),
        ("Alt+↑ / Alt+↓", t("Chuyển dòng lên / xuống")),
        ("Shift+Alt+↑ / ↓", t("Nhân đôi dòng")),
        ("F8", t("Đến chỗ lỗi")),
        ("Ctrl+Shift+O", t("Dàn ý (bật/tắt)")),
        ("F11", t("Toàn màn hình (Esc để thoát)")),
        ("Ctrl+lăn chuột", t("Phóng to / thu nhỏ")),
        ("+ / −", t("Phóng to / thu nhỏ (khi không gõ chữ)")),
        ("0 / 1", t("Vừa khung / kích thước thật")),
        ("2", t("Vừa bề rộng")),
        ("Nhấp đúp", t("Vừa khung")),
        ("Nhấp vào hình", t("Đến dòng của hình đó")),
    ];
    egui::Grid::new("mm-keys").num_columns(2).spacing([14.0, 4.0]).show(ui, |ui| {
        for (k, d) in rows {
            ui.label(RichText::new(t(k)).monospace().size(12.0).color(p.accent));
            ui.label(RichText::new(d).size(12.5).color(p.fg2));
            ui.end_row();
        }
    });
}

/// Opens the file's folder in Explorer with the file selected (elsewhere: the folder).
fn reveal_in_folder(p: &std::path::Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // explorer wants /select,"path" as one raw argument; Rust's quoting would wrap all of it.
        let _ = std::process::Command::new("explorer").raw_arg(format!("/select,\"{}\"", p.display())).spawn();
    }
    #[cfg(not(windows))]
    if let Some(d) = p.parent() {
        let _ = std::process::Command::new("xdg-open").arg(d).spawn();
    }
}

/// Error text that reads on both themes.
fn err_red(p: &Palette) -> Color32 {
    if p.dark { Color32::from_rgb(0xff, 0x7b, 0x72) } else { Color32::from_rgb(0xcf, 0x22, 0x2e) }
}

/// The completion list under the text at `pos`; returns the item clicked.
fn comp_popup(ctx: &egui::Context, p: &Palette, id: egui::Id, pos: egui::Pos2, c: &CompState) -> Option<usize> {
    const ROWS: usize = 9;
    const ROW_H: f32 = 24.0;
    let mono = egui::FontId::monospace(12.5);
    let small = egui::FontId::proportional(11.5);
    let hint = |it: &Comp| if it.3.is_empty() { group_name(it.2) } else { t(it.3) };
    let (lw, hw) = ctx.fonts_mut(|f| {
        c.items.iter().map(|x| x.1).fold((0.0f32, 0.0f32), |(a, b), it| (a.max(f.layout_no_wrap(it.0.to_string(), mono.clone(), p.fg).size().x), b.max(f.layout_no_wrap(hint(it).to_string(), small.clone(), p.fg3).size().x)))
    });
    let w = (lw + hw + 44.0).clamp(220.0, 460.0);
    // A window of rows that keeps the highlighted one in view.
    let first = c.sel.saturating_sub(ROWS - 1).min(c.items.len().saturating_sub(ROWS));
    let mut picked = None;
    egui::Area::new(id.with("comp")).order(egui::Order::Foreground).fixed_pos(pos).constrain(true).show(ctx, |ui| {
        egui::Frame::new()
            .fill(p.bg)
            .stroke(egui::Stroke::new(1.0, p.border))
            .corner_radius(8)
            .inner_margin(4)
            .shadow(egui::epaint::Shadow { offset: [0, 4], blur: 14, spread: 0, color: Color32::from_black_alpha(if p.dark { 110 } else { 40 }) })
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (i, it) in c.items.iter().map(|x| x.1).enumerate().skip(first).take(ROWS) {
                    let (r, resp) = ui.allocate_exact_size(egui::vec2(w, ROW_H), egui::Sense::click());
                    if i == c.sel {
                        ui.painter().rect_filled(r, 5.0, kit::accent_bg(p));
                    } else if resp.hovered() {
                        ui.painter().rect_filled(r, 5.0, p.bg3);
                    }
                    let fg = if i == c.sel { p.accent } else { p.fg };
                    ui.painter().text(r.left_center() + egui::vec2(10.0, 0.0), egui::Align2::LEFT_CENTER, it.0, mono.clone(), fg);
                    ui.painter().text(r.right_center() - egui::vec2(10.0, 0.0), egui::Align2::RIGHT_CENTER, hint(it), small.clone(), p.fg3);
                    if resp.clicked() {
                        picked = Some(i);
                    }
                }
                if c.items.len() > ROWS {
                    ui.add_space(2.0);
                    ui.label(RichText::new(format!("{} / {} · ↑↓ Tab", c.sel + 1, c.items.len())).size(11.0).color(p.fg3));
                }
            });
    });
    picked
}

/// kit::tb_btn (icon over label) that stays lit in the accent color while `on`.
fn tb_toggle(ui: &mut egui::Ui, p: &Palette, icon: &str, label: &str, on: bool) -> egui::Response {
    let font = egui::FontId::proportional(11.0);
    let w = ui.fonts_mut(|f| f.layout_no_wrap(label.to_string(), font.clone(), p.fg).size().x).max(30.0) + 16.0;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w.max(46.0), 42.0), egui::Sense::click());
    let (h, d) = kit::anim(ui, &resp);
    if on {
        ui.painter().rect_filled(rect, 7.0, kit::accent_bg(p));
    } else if h > 0.0 || d > 0.0 {
        ui.painter().rect_filled(rect, 7.0, p.bg3.gamma_multiply(h.max(d)));
    }
    let fg = if on { p.accent } else { kit::mix(p.fg2, p.fg, h) };
    let lift = h - d * 1.5;
    crate::icons::paint(ui, egui::Rect::from_center_size(rect.center_top() + egui::vec2(0.0, 14.0 - lift), egui::Vec2::splat(18.0)), icon, 18.0, fg);
    ui.painter().text(rect.center_top() + egui::vec2(0.0, 32.0), egui::Align2::CENTER_CENTER, label, font, fg);
    resp
}

/// JSON with colored keys, strings and numbers (Config tab).
fn json_job(s: &str, p: &Palette) -> egui::text::LayoutJob {
    let font = egui::FontId::monospace(12.5);
    let (key, string, number) = if p.dark {
        (Color32::from_rgb(0x9c, 0xdc, 0xfe), Color32::from_rgb(0xce, 0x91, 0x78), Color32::from_rgb(0xb5, 0xce, 0xa8))
    } else {
        (Color32::from_rgb(0x04, 0x51, 0xa5), Color32::from_rgb(0xa3, 0x15, 0x15), Color32::from_rgb(0x09, 0x86, 0x58))
    };
    let fmt = |c: Color32| egui::TextFormat { font_id: font.clone(), color: c, ..Default::default() };
    let mut job = egui::text::LayoutJob::default();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'"' {
            let st = i;
            i += 1;
            while i < b.len() && b[i] != b'"' && b[i] != b'\n' {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            i = (i + 1).min(b.len());
            let mut k = i;
            while k < b.len() && b[k] == b' ' {
                k += 1;
            }
            job.append(&s[st..i], 0.0, fmt(if k < b.len() && b[k] == b':' { key } else { string }));
        } else if b[i].is_ascii_digit() {
            let st = i;
            while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'.') {
                i += 1;
            }
            job.append(&s[st..i], 0.0, fmt(number));
        } else {
            let st = i;
            i += 1;
            while i < b.len() && b[i] != b'"' && !b[i].is_ascii_digit() {
                i += 1;
            }
            while i < b.len() && !s.is_char_boundary(i) {
                i += 1;
            }
            job.append(&s[st..i], 0.0, fmt(p.fg));
        }
    }
    job
}

/// Mermaid syntax colors: keywords, arrows, |labels| and strings, %% comments, brackets.
fn mmd_job(s: &str, p: &Palette) -> egui::text::LayoutJob {
    let font = egui::FontId::monospace(13.0);
    let (kw, arrow, string, comment, punct) = if p.dark {
        (Color32::from_rgb(0xc5, 0x86, 0xc0), Color32::from_rgb(0x4f, 0xc1, 0xff), Color32::from_rgb(0xce, 0x91, 0x78), Color32::from_rgb(0x6a, 0x99, 0x55), Color32::from_rgb(0xd7, 0xba, 0x7d))
    } else {
        (Color32::from_rgb(0xaf, 0x00, 0xdb), Color32::from_rgb(0x00, 0x70, 0xc1), Color32::from_rgb(0xa3, 0x15, 0x15), Color32::from_rgb(0x00, 0x80, 0x00), Color32::from_rgb(0x79, 0x5e, 0x26))
    };
    const KEYWORDS: [&str; 56] = [
        "flowchart", "graph", "sequenceDiagram", "classDiagram", "stateDiagram-v2", "stateDiagram", "erDiagram", "gantt", "pie", "mindmap", "gitGraph", "timeline", "journey", "subgraph", "end", "participant", "actor", "autonumber", "class", "section", "title", "dateFormat", "loop", "alt", "else", "opt", "note", "commit", "branch", "checkout",
        "merge", "par", "critical", "break", "requirementDiagram", "requirement", "element", "C4Context", "C4Container", "C4Component", "Person", "System", "Rel", "quadrantChart", "xychart-beta", "sankey-beta", "block-beta", "packet-beta", "kanban", "architecture-beta", "radar-beta", "treemap-beta", "service", "group", "columns", "direction",
    ];
    let fmt = |c: Color32| egui::TextFormat { font_id: font.clone(), color: c, ..Default::default() };
    let mut job = egui::text::LayoutJob::default();
    for line in s.split_inclusive('\n') {
        if line.trim_start().starts_with("%%") {
            job.append(line, 0.0, fmt(comment));
            continue;
        }
        let b = line.as_bytes();
        let mut i = 0;
        while i < b.len() {
            let c = b[i];
            // `|` starts a label only after an arrow (`-->|text|`), not in `<|--` or `||--o{`.
            let bar = c == b'|' && {
                let before = line[..i].trim_end();
                before.ends_with(['>', '-', '=', '.']) || before.ends_with("-x") || before.ends_with("-o")
            } && b.get(i + 1).is_some_and(|n| !b"|>{".contains(n)) && line[i + 1..].contains('|');
            if c == b'"' || bar {
                let st = i;
                i += 1;
                while i < b.len() && b[i] != c && b[i] != b'\n' {
                    i += 1;
                }
                i = (i + 1).min(b.len());
                job.append(&line[st..i], 0.0, fmt(string));
            } else if b"-=.<".contains(&c) && i + 1 < b.len() && b"-=.>".contains(&b[i + 1]) {
                let st = i;
                while i < b.len() && b"-=.<>xo".contains(&b[i]) && i - st < 6 {
                    if (b[i] == b'x' || b[i] == b'o') && i + 1 < b.len() && b[i + 1].is_ascii_alphanumeric() {
                        break;
                    }
                    i += 1;
                }
                job.append(&line[st..i], 0.0, fmt(arrow));
            } else if c == b'|' || (c == b'<' && b.get(i + 1) == Some(&b'|')) {
                job.append(&line[i..i + 1], 0.0, fmt(arrow));
                i += 1;
            } else if b"[](){}:;".contains(&c) {
                job.append(&line[i..i + 1], 0.0, fmt(punct));
                i += 1;
            } else if c.is_ascii_alphabetic() {
                let st = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || (b[i] == b'-' && i + 1 < b.len() && b[i + 1].is_ascii_alphanumeric())) {
                    i += 1;
                }
                let w = &line[st..i];
                job.append(w, 0.0, fmt(if KEYWORDS.contains(&w) { kw } else { p.fg }));
            } else {
                let st = i;
                i += 1;
                while i < b.len() && !line.is_char_boundary(i) {
                    i += 1;
                }
                job.append(&line[st..i], 0.0, fmt(p.fg));
            }
        }
    }
    job
}

/// A completion: the text shown and matched, what goes in ("" = the label; `${x}` marks the part
/// selected afterwards; a `\n` goes on at the line's indentation), its group, and a hint ("" =
/// the group's name).
type Comp = (&'static str, &'static str, u8, &'static str);

const G_KW: u8 = 0;
const G_SHAPE: u8 = 1;
const G_ARROW: u8 = 2;
const G_SNIP: u8 = 3;
const G_DIR: u8 = 4;
const G_HEAD: u8 = 5;

fn group_name(g: u8) -> &'static str {
    match g {
        G_KW => t("từ khoá"),
        G_SHAPE => t("hình"),
        G_ARROW => t("mũi tên"),
        G_SNIP => t("đoạn mẫu"),
        G_DIR => t("chỉ thị"),
        _ => t("loại sơ đồ"),
    }
}

/// The first line of a diagram, by type.
const C_HEAD: &[Comp] = &[
    ("flowchart LR", "", G_HEAD, ""), ("flowchart TD", "", G_HEAD, ""), ("sequenceDiagram", "", G_HEAD, ""), ("classDiagram", "", G_HEAD, ""), ("stateDiagram-v2", "", G_HEAD, ""), ("erDiagram", "", G_HEAD, ""),
    ("gantt", "", G_HEAD, ""), ("pie", "pie title ${Title}", G_HEAD, ""), ("mindmap", "", G_HEAD, ""), ("gitGraph", "", G_HEAD, ""), ("timeline", "", G_HEAD, ""), ("journey", "", G_HEAD, ""),
    ("quadrantChart", "", G_HEAD, ""), ("xychart-beta", "", G_HEAD, ""), ("sankey-beta", "", G_HEAD, ""), ("block-beta", "", G_HEAD, ""), ("packet-beta", "", G_HEAD, ""), ("kanban", "", G_HEAD, ""),
    ("architecture-beta", "", G_HEAD, ""), ("radar-beta", "", G_HEAD, ""), ("treemap-beta", "", G_HEAD, ""), ("requirementDiagram", "", G_HEAD, ""), ("C4Context", "", G_HEAD, ""),
];

/// Lines any diagram may hold.
const C_COMMON: &[Comp] = &[
    ("%%{init}%%", "%%{init: {\"theme\": \"${default}\"}}%%", G_DIR, ""),
    ("%% comment", "%% ${comment}", G_DIR, ""),
    ("accTitle", "accTitle: ${Title}", G_DIR, ""),
    ("accDescr", "accDescr: ${Description}", G_DIR, ""),
];

const C_FLOW: &[Comp] = &[
    ("subgraph", "subgraph ${Title}\n    \nend", G_SNIP, ""), ("end", "", G_KW, ""), ("direction", "direction ${LR}", G_KW, ""),
    ("classDef", "classDef ${name} fill:#f9f,stroke:#333", G_KW, ""), ("class", "class ${A} name", G_KW, ""), ("style", "style ${A} fill:#f9f,stroke:#333", G_KW, ""),
    ("click", "click ${A} \"https://\"", G_KW, ""), ("linkStyle", "linkStyle ${0} stroke:#f00", G_KW, ""),
    ("[…]", "[${Text}]", G_SHAPE, "chữ nhật"), ("(…)", "(${Text})", G_SHAPE, "bo góc"), ("([…])", "([${Text}])", G_SHAPE, "viên thuốc"), ("[[…]]", "[[${Text}]]", G_SHAPE, "thủ tục"),
    ("[(…)]", "[(${Text})]", G_SHAPE, "cơ sở dữ liệu"), ("((…))", "((${Text}))", G_SHAPE, "tròn"), ("(((…)))", "(((${Text})))", G_SHAPE, "tròn kép"), (">…]", ">${Text}]", G_SHAPE, "cờ"),
    ("{…}", "{${Text}}", G_SHAPE, "quyết định"), ("{{…}}", "{{${Text}}}", G_SHAPE, "lục giác"), ("[/…/]", "[/${Text}/]", G_SHAPE, "hình bình hành"), ("[/…\\]", "[/${Text}\\]", G_SHAPE, "hình thang"),
    ("-->", "--> ", G_ARROW, "mũi tên"), ("---", "--- ", G_ARROW, "đường nối"), ("-.->", "-.-> ", G_ARROW, "nét đứt"), ("==>", "==> ", G_ARROW, "nét đậm"),
    ("-->|…|", "-->|${text}| ", G_ARROW, "mũi tên có nhãn"), ("--o", "--o ", G_ARROW, "đầu tròn"), ("--x", "--x ", G_ARROW, "đầu chéo"), ("<-->", "<--> ", G_ARROW, "hai chiều"),
];

const C_SEQ: &[Comp] = &[
    ("participant", "participant ${A}", G_KW, ""), ("actor", "actor ${A}", G_KW, ""), ("autonumber", "", G_KW, ""), ("activate", "activate ${A}", G_KW, ""), ("deactivate", "deactivate ${A}", G_KW, ""),
    ("title", "title ${Title}", G_KW, ""), ("end", "", G_KW, ""),
    ("loop", "loop ${Every minute}\n    \nend", G_SNIP, ""), ("alt", "alt ${Success}\n    \nelse Failure\n    \nend", G_SNIP, ""), ("opt", "opt ${Optional}\n    \nend", G_SNIP, ""),
    ("par", "par ${A}\n    \nand B\n    \nend", G_SNIP, ""), ("critical", "critical ${Action}\n    \noption Failure\n    \nend", G_SNIP, ""), ("break", "break ${When}\n    \nend", G_SNIP, ""),
    ("rect", "rect rgb(${200, 220, 255})\n    \nend", G_SNIP, ""), ("box", "box ${Group}\n    \nend", G_SNIP, ""),
    ("Note right of", "Note right of ${A}: text", G_SNIP, ""), ("Note left of", "Note left of ${A}: text", G_SNIP, ""), ("Note over", "Note over ${A},B: text", G_SNIP, ""),
    ("->>", "->>", G_ARROW, "gọi"), ("-->>", "-->>", G_ARROW, "trả lời"), ("->", "->", G_ARROW, "đường liền"), ("-->", "-->", G_ARROW, "nét đứt"), ("-x", "-x", G_ARROW, "đầu chéo"), ("-)", "-)", G_ARROW, "không đồng bộ"),
];

const C_CLASS: &[Comp] = &[
    ("class", "class ${Name} {\n    +field\n}", G_SNIP, ""), ("<<interface>>", "", G_KW, ""), ("<<abstract>>", "", G_KW, ""), ("<<enumeration>>", "", G_KW, ""),
    ("namespace", "namespace ${Name} {\n    \n}", G_SNIP, ""), ("note", "note for ${A} \"text\"", G_KW, ""), ("direction", "direction ${LR}", G_KW, ""), ("classDef", "classDef ${name} fill:#f9f", G_KW, ""),
    ("<|--", "<|-- ", G_ARROW, "kế thừa"), ("*--", "*-- ", G_ARROW, "hợp thành"), ("o--", "o-- ", G_ARROW, "kết tập"), ("-->", "--> ", G_ARROW, "liên kết"),
    ("..>", "..> ", G_ARROW, "phụ thuộc"), ("..|>", "..|> ", G_ARROW, "hiện thực"), ("--", "-- ", G_ARROW, "đường nối"),
];

const C_STATE: &[Comp] = &[
    ("state", "state ${Name} {\n    [*] --> A\n}", G_SNIP, ""), ("[*]", "", G_KW, ""), ("note", "note right of ${A} : text", G_KW, ""), ("direction", "direction ${LR}", G_KW, ""),
    ("<<fork>>", "", G_KW, ""), ("<<join>>", "", G_KW, ""), ("<<choice>>", "", G_KW, ""), ("classDef", "classDef ${name} fill:#f9f", G_KW, ""),
    ("-->", "--> ", G_ARROW, "chuyển trạng thái"), ("--", "--", G_ARROW, "chia vùng song song"),
];

const C_ER: &[Comp] = &[
    ("entity", "${ENTITY} {\n    int id PK\n}", G_SNIP, ""), ("PK", "", G_KW, ""), ("FK", "", G_KW, ""), ("UK", "", G_KW, ""),
    ("||--o{", "||--o{ ", G_ARROW, "một - nhiều"), ("||--|{", "||--|{ ", G_ARROW, "một - một hoặc nhiều"), ("||--||", "||--|| ", G_ARROW, "một - một"),
    ("}o--o{", "}o--o{ ", G_ARROW, "nhiều - nhiều"), ("|o--o|", "|o--o| ", G_ARROW, "không hoặc một"), ("}|..|{", "}|..|{ ", G_ARROW, "nét đứt"),
];

const C_GANTT: &[Comp] = &[
    ("title", "title ${Title}", G_KW, ""), ("dateFormat", "dateFormat ${YYYY-MM-DD}", G_KW, ""), ("axisFormat", "axisFormat ${%d/%m}", G_KW, ""), ("section", "section ${Name}", G_KW, ""),
    ("excludes", "excludes ${weekends}", G_KW, ""), ("todayMarker", "todayMarker ${off}", G_KW, ""), ("task", "${Task} :t1, 2026-01-05, 3d", G_SNIP, ""),
    ("after", "after ${t1}", G_KW, ""), ("done", "done, ", G_KW, ""), ("active", "active, ", G_KW, ""), ("crit", "crit, ", G_KW, ""), ("milestone", "milestone, ", G_KW, ""),
];

const C_PIE: &[Comp] = &[("title", "title ${Title}", G_KW, ""), ("showData", "", G_KW, ""), ("slice", "\"${Label}\" : 10", G_SNIP, "")];

const C_MIND: &[Comp] = &[
    ("((…))", "((${Text}))", G_SHAPE, "tròn"), ("(…)", "(${Text})", G_SHAPE, "bo góc"), ("[…]", "[${Text}]", G_SHAPE, "chữ nhật"), ("{{…}}", "{{${Text}}}", G_SHAPE, "lục giác"),
    ("))…((", "))${Text}((", G_SHAPE, "nổ (vẽ thành lục giác)"), (")…(", ")${Text}(", G_SHAPE, "mây (vẽ thành bo góc)"), ("::icon", "::icon(${fa fa-book})", G_KW, ""),
];

const C_GIT: &[Comp] = &[
    ("commit", "", G_KW, ""), ("commit id", "commit id: \"${message}\"", G_SNIP, ""), ("commit tag", "commit tag: \"${v1.0}\"", G_SNIP, ""), ("branch", "branch ${feature}", G_KW, ""),
    ("checkout", "checkout ${main}", G_KW, ""), ("switch", "switch ${main}", G_KW, ""), ("merge", "merge ${feature}", G_KW, ""), ("cherry-pick", "cherry-pick id: \"${id}\"", G_KW, ""),
];

const C_TIMELINE: &[Comp] = &[("title", "title ${Title}", G_KW, ""), ("section", "section ${Name}", G_KW, ""), ("event", "${2026} : Event", G_SNIP, "")];

const C_JOURNEY: &[Comp] = &[("title", "title ${Title}", G_KW, ""), ("section", "section ${Name}", G_KW, ""), ("task", "${Task}: 5: Me", G_SNIP, "")];

const C_QUAD: &[Comp] = &[
    ("title", "title ${Title}", G_KW, ""), ("x-axis", "x-axis ${Low} --> High", G_KW, ""), ("y-axis", "y-axis ${Low} --> High", G_KW, ""),
    ("quadrant-1", "quadrant-1 ${Name}", G_KW, ""), ("quadrant-2", "quadrant-2 ${Name}", G_KW, ""), ("quadrant-3", "quadrant-3 ${Name}", G_KW, ""), ("quadrant-4", "quadrant-4 ${Name}", G_KW, ""),
    ("point", "${Point}: [0.5, 0.5]", G_SNIP, ""),
];

const C_XY: &[Comp] = &[
    ("title", "title \"${Title}\"", G_KW, ""), ("x-axis", "x-axis [${a}, b, c]", G_KW, ""), ("y-axis", "y-axis \"${Value}\" 0 --> 100", G_KW, ""),
    ("bar", "bar [${1}, 2, 3]", G_KW, ""), ("line", "line [${1}, 2, 3]", G_KW, ""), ("horizontal", "", G_KW, ""),
];

const C_SANKEY: &[Comp] = &[("flow", "${Source},Target,10", G_SNIP, "")];

const C_BLOCK: &[Comp] = &[
    ("columns", "columns ${3}", G_KW, ""), ("space", "", G_KW, ""), ("block", "block:${group}\n    \nend", G_SNIP, ""), ("end", "", G_KW, ""),
    ("[\"…\"]", "[\"${Text}\"]", G_SHAPE, "chữ nhật"), ("(\"…\")", "(\"${Text}\")", G_SHAPE, "bo góc"), ("[(\"…\")]", "[(\"${Text}\")]", G_SHAPE, "cơ sở dữ liệu"),
    ("((\"…\"))", "((\"${Text}\"))", G_SHAPE, "tròn"), ("{\"…\"}", "{\"${Text}\"}", G_SHAPE, "quyết định"), ("-->", "--> ", G_ARROW, "mũi tên"), ("---", "--- ", G_ARROW, "đường nối"),
];

const C_PACKET: &[Comp] = &[("title", "title ${Title}", G_KW, ""), ("field", "${0-15}: \"Field\"", G_SNIP, "")];

const C_KANBAN: &[Comp] = &[
    ("column", "${Column}\n  t1[Task]", G_SNIP, ""), ("task", "${t1}[Task]", G_SNIP, ""),
    ("@{…}", "@{ ticket: ${T-1}, assigned: 'me', priority: 'High' }", G_SHAPE, "mã, người làm, ưu tiên"),
];

const C_ARCH: &[Comp] = &[
    ("group", "group ${api}(cloud)[API]", G_KW, ""), ("service", "service ${db}(database)[Database] in api", G_KW, ""), ("junction", "junction ${j1}", G_KW, ""),
    ("edge", "${a}:R -- L:b", G_SNIP, ""), ("cloud", "", G_KW, ""), ("database", "", G_KW, ""), ("disk", "", G_KW, ""), ("internet", "", G_KW, ""), ("server", "", G_KW, ""),
];

const C_RADAR: &[Comp] = &[
    ("title", "title ${Title}", G_KW, ""), ("axis", "axis ${a}[\"A\"], b[\"B\"], c[\"C\"]", G_KW, ""), ("curve", "curve ${x}[\"X\"]{1, 2, 3}", G_KW, ""),
    ("max", "max ${5}", G_KW, ""), ("min", "min ${0}", G_KW, ""), ("graticule", "graticule ${polygon}", G_KW, ""), ("ticks", "ticks ${5}", G_KW, ""), ("showLegend", "", G_KW, ""),
];

const C_TREEMAP: &[Comp] = &[("group", "\"${Group}\"\n    \"Item\": 10", G_SNIP, ""), ("item", "\"${Item}\": 10", G_SNIP, "")];

const C_REQ: &[Comp] = &[
    ("requirement", "requirement ${name} {\n    id: 1\n    text: The text\n    risk: medium\n    verifymethod: test\n}", G_SNIP, ""), ("element", "element ${name} {\n    type: system\n}", G_SNIP, ""),
    ("satisfies", "- satisfies -> ", G_ARROW, ""), ("traces", "- traces -> ", G_ARROW, ""), ("contains", "- contains -> ", G_ARROW, ""), ("derives", "- derives -> ", G_ARROW, ""),
    ("refines", "- refines -> ", G_ARROW, ""), ("verifies", "- verifies -> ", G_ARROW, ""), ("copies", "- copies -> ", G_ARROW, ""),
    ("risk", "risk: ${high}", G_KW, ""), ("verifymethod", "verifymethod: ${test}", G_KW, ""),
];

const C_C4: &[Comp] = &[
    ("title", "title ${Title}", G_KW, ""), ("Person", "Person(${id}, \"Name\", \"Description\")", G_SNIP, ""), ("System", "System(${id}, \"Name\", \"Description\")", G_SNIP, ""),
    ("System_Ext", "System_Ext(${id}, \"Name\")", G_SNIP, ""), ("Container", "Container(${id}, \"Name\", \"Tech\", \"Description\")", G_SNIP, ""), ("ContainerDb", "ContainerDb(${id}, \"Name\", \"Tech\")", G_SNIP, ""),
    ("Component", "Component(${id}, \"Name\", \"Tech\")", G_SNIP, ""), ("Rel", "Rel(${a}, b, \"Uses\")", G_SNIP, ""), ("BiRel", "BiRel(${a}, b, \"Uses\")", G_SNIP, ""),
    ("System_Boundary", "System_Boundary(${id}, \"Name\") {\n    \n}", G_SNIP, ""),
];

/// The completions for a diagram type (by `kind_of` name), the common directives last.
fn comp_table(kind: Option<&str>) -> Vec<&'static Comp> {
    let own: &[Comp] = match kind {
        Some("Flowchart") => C_FLOW,
        Some("Sequence") => C_SEQ,
        Some("Class") => C_CLASS,
        Some("State") => C_STATE,
        Some("ER") => C_ER,
        Some("Gantt") => C_GANTT,
        Some("Pie") => C_PIE,
        Some("Mindmap") => C_MIND,
        Some("Git graph") => C_GIT,
        Some("Timeline") => C_TIMELINE,
        Some("User journey") => C_JOURNEY,
        Some("Quadrant") => C_QUAD,
        Some("XY chart") => C_XY,
        Some("Sankey") => C_SANKEY,
        Some("Block") => C_BLOCK,
        Some("Packet") => C_PACKET,
        Some("Kanban") => C_KANBAN,
        Some("Architecture") => C_ARCH,
        Some("Radar") => C_RADAR,
        Some("Treemap") => C_TREEMAP,
        Some("Requirement") => C_REQ,
        Some("C4") => C_C4,
        _ => &[],
    };
    own.iter().chain(C_COMMON).collect()
}

/// What to offer at char `cursor`: each item with the char where the text it replaces starts (the
/// cursor itself for an insert). `explicit` is Ctrl+Space: any suffix of the text before the
/// cursor may match (an arrow typed after an id), after an id the shapes are offered too, and with
/// no match every item of the type is offered as an insert. Typing only opens the list for a word
/// of two or more letters that starts a keyword, snippet or directive.
fn completions(code: &str, cursor: usize, explicit: bool) -> Option<Vec<(usize, &'static Comp)>> {
    let chars: Vec<char> = code.chars().collect();
    let cursor = cursor.min(chars.len());
    let line_start = chars[..cursor].iter().rposition(|&c| c == '\n').map_or(0, |i| i + 1);
    let word_start = chars[line_start..cursor].iter().rposition(|c| c.is_whitespace()).map_or(line_start, |i| line_start + i + 1);
    // On the type line (or with no type yet) the choices are the types.
    let lines = diagram_lines(code);
    let line_no = chars[..line_start].iter().filter(|&&c| c == '\n').count();
    let head = header_index(&lines);
    let kind = kind_of(code).map(|k| k.0);
    let table: Vec<&'static Comp> = if kind.is_none() || head.is_none_or(|h| line_no <= h) { C_HEAD.iter().chain(C_COMMON).collect() } else { comp_table(kind) };
    let starts = |c: &Comp, w: &str| c.0.len() > w.len() && c.0.to_lowercase().starts_with(&w.to_lowercase()) || (explicit && c.0.eq_ignore_ascii_case(w) && !c.1.is_empty());
    if !explicit {
        let w: String = chars[word_start..cursor].iter().collect();
        let wordy = w.chars().count() >= 2 && w.starts_with(|c: char| c.is_ascii_alphabetic() || c == '%') && w.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-' || c == '%');
        if !wordy {
            return None;
        }
        let items: Vec<_> = table.into_iter().filter(|c| matches!(c.2, G_KW | G_SNIP | G_DIR | G_HEAD) && starts(c, &w)).map(|c| (word_start, c)).collect();
        return (!items.is_empty()).then_some(items);
    }
    let mut items: Vec<(usize, &'static Comp)> = vec![];
    for s in word_start..cursor {
        let w: String = chars[s..cursor].iter().collect();
        items.extend(table.iter().copied().filter(|c| starts(c, &w)).map(|c| (s, c)));
        if !items.is_empty() {
            break;
        }
    }
    let id = cursor > word_start && chars[word_start..cursor].iter().all(|c| c.is_alphanumeric() || *c == '_');
    if id {
        items.extend(table.iter().copied().filter(|c| c.2 == G_SHAPE).map(|c| (cursor, c)));
    }
    if items.is_empty() {
        items = table.into_iter().map(|c| (cursor, c)).collect();
    }
    Some(items)
}

/// The text with `insert` (a completion's) put over chars `start..end`, and the char range to
/// select after: the `${…}` placeholder, or an empty range after the insert.
fn expand(code: &str, start: usize, end: usize, insert: &str) -> (String, usize, usize) {
    let chars: Vec<char> = code.chars().collect();
    let (start, end) = (start.min(chars.len()), end.min(chars.len()).max(start.min(chars.len())));
    let line_start = chars[..start].iter().rposition(|&c| c == '\n').map_or(0, |i| i + 1);
    let indent: String = chars[line_start..].iter().take_while(|c| **c == ' ' || **c == '\t').collect();
    let text = insert.replace('\n', &format!("\n{indent}"));
    let (text, sel) = match (text.find("${"), text.find("${").and_then(|i| text[i..].find('}').map(|j| i + j))) {
        (Some(a), Some(b)) => {
            let ph = &text[a + 2..b];
            let pre = text[..a].chars().count();
            (format!("{}{ph}{}", &text[..a], &text[b + 1..]), Some((pre, pre + ph.chars().count())))
        }
        _ => (text, None),
    };
    let n = text.chars().count();
    let out: String = chars[..start].iter().copied().chain(text.chars()).chain(chars[end..].iter().copied()).collect();
    let (a, b) = sel.unwrap_or((n, n));
    (out, start + a, start + b)
}

/// `insert` (a palette snippet) as a line of its own: on the cursor's line when that is blank,
/// else on a new line after it (the end of the text without a cursor), indented like the line
/// above or one level under the header. Returns the text and the char range to select.
fn insert_line(code: &str, cursor: Option<usize>, insert: &str) -> (String, usize, usize) {
    let chars: Vec<char> = code.chars().collect();
    let cur = cursor.unwrap_or(chars.len()).min(chars.len());
    let ls = chars[..cur].iter().rposition(|&c| c == '\n').map_or(0, |i| i + 1);
    let le = chars[cur..].iter().position(|&c| c == '\n').map_or(chars.len(), |i| cur + i);
    let blank = chars[ls..le].iter().all(|c| c.is_whitespace());
    // The line to take the indentation from: this one, or the last non-blank one above it.
    let lines: Vec<&str> = code.split('\n').collect();
    let line_no = chars[..ls].iter().filter(|&&c| c == '\n').count();
    let head = header_index(&diagram_lines(code));
    let r = (0..=line_no.min(lines.len().saturating_sub(1))).rev().find(|&i| !lines[i].trim().is_empty() && !(blank && i == line_no));
    let indent: String = match r {
        Some(i) if Some(i) == head && !matches!(kind_of(code).map(|k| k.0), Some("Sankey" | "Treemap")) => "    ".into(),
        Some(i) => {
            let l = lines[i].trim_end_matches('\r');
            let own: String = l.chars().take_while(|c| *c == ' ' || *c == '\t').collect();
            // Under an opening line (subgraph, loop, `{`…) one level deeper.
            let t = l.trim();
            let opens = t.ends_with('{') || ["subgraph", "loop", "alt", "opt", "par", "critical", "break", "rect", "box", "namespace"].iter().any(|k| t.split_whitespace().next() == Some(k));
            if opens { format!("{own}    ") } else { own }
        }
        None => String::new(),
    };
    let (base, pos) = if blank {
        let s: String = chars[..ls].iter().copied().chain(indent.chars()).chain(chars[le..].iter().copied()).collect();
        (s, ls + indent.chars().count())
    } else {
        let s: String = chars[..le].iter().copied().chain(std::iter::once('\n')).chain(indent.chars()).chain(chars[le..].iter().copied()).collect();
        (s, le + 1 + indent.chars().count())
    };
    expand(&base, pos, pos, insert)
}

/// Line-level snippets a diagram type gets first in the Insert menu: (label, text). Labels are
/// Vietnamese UI words (shown through t()) or Mermaid keywords.
fn quick_snippets(kind: Option<&str>) -> &'static [(&'static str, &'static str)] {
    match kind {
        Some("Flowchart") => &[("Nút", "${id}[Text]"), ("Nút quyết định", "${id}{Question?}"), ("Cạnh", "${A} --> B"), ("Cạnh có nhãn", "${A} -->|text| B"), ("Cạnh nét đứt", "${A} -.-> B")],
        Some("Sequence") => &[("participant", "participant ${A}"), ("actor", "actor ${U}"), ("Tin nhắn", "${A}->>B: text"), ("Trả lời", "${B}-->>A: text"), ("autonumber", "autonumber")],
        Some("Class") => &[("Kế thừa", "${Parent} <|-- Child"), ("Liên kết", "${A} --> B"), ("Thuộc tính", "${Name} : +field")],
        Some("State") => &[("Bắt đầu", "[*] --> ${A}"), ("Chuyển trạng thái", "${A} --> B : event"), ("Kết thúc", "${A} --> [*]")],
        Some("ER") => &[("Quan hệ", "${A} ||--o{ B : has")],
        Some("Gantt") => &[("section", "section ${Name}")],
        Some("Mindmap") => &[("Nút con", "${Child}")],
        Some("Git graph") => &[("commit", "commit"), ("branch", "branch ${feature}"), ("checkout", "checkout ${main}"), ("merge", "merge ${feature}")],
        Some("Kanban") => &[("Cột", "${Column}")],
        _ => &[],
    }
}

/// Everything the Insert menu offers for a type: its quick lines, then the type's snippets and
/// line keywords from the completion table (inline ones — shapes, arrows — are left out).
fn palette_items(kind: Option<&str>) -> Vec<(&'static str, &'static str)> {
    if kind.is_none() {
        return C_HEAD.iter().map(|c| (c.0, if c.1.is_empty() { c.0 } else { c.1 })).collect();
    }
    let mut v: Vec<(&'static str, &'static str)> = quick_snippets(kind).to_vec();
    for c in comp_table(kind) {
        let line_kw = c.2 == G_KW && !c.1.is_empty() && !c.1.ends_with(", ") && !c.1.starts_with("after");
        if (c.2 == G_SNIP || c.2 == G_DIR || line_kw) && !v.iter().any(|x| x.0 == c.0) {
            v.push((c.0, if c.1.is_empty() { c.0 } else { c.1 }));
        }
    }
    v
}

/// One row of the Outline tab.
#[derive(Debug, Clone, PartialEq)]
struct OutlineItem {
    /// 0-based line in the editor.
    line: usize,
    depth: usize,
    label: String,
    /// What it is: a Vietnamese word shown through t().
    tag: &'static str,
}

const O_NODE: &str = "nút";
const O_GROUP: &str = "nhóm";
const O_PART: &str = "người tham gia";
const O_CLASS: &str = "lớp";
const O_STATE: &str = "trạng thái";
const O_ENTITY: &str = "thực thể";
const O_SECTION: &str = "phần";
const O_ITEM: &str = "mục";
const O_BRANCH: &str = "nhánh";
const O_TITLE: &str = "tiêu đề";

/// Outline rows, each id once; a later line that gives a bare id its label takes its place.
#[derive(Default)]
struct OutlineAcc {
    out: Vec<OutlineItem>,
    keys: Vec<String>,
}

impl OutlineAcc {
    fn add(&mut self, line: usize, depth: usize, key: &str, label: &str, tag: &'static str) {
        let key = format!("{tag}:{key}");
        let label = label.trim().trim_matches(['"', '\'', '`']).trim();
        let label = if label.is_empty() { key.split_once(':').map_or("", |x| x.1).to_string() } else { label.to_string() };
        if label.is_empty() {
            return;
        }
        if let Some(i) = self.keys.iter().position(|k| *k == key) {
            let bare = key.split_once(':').is_some_and(|x| x.1 == self.out[i].label);
            if bare && label != self.out[i].label {
                self.out[i].label = label.to_string();
                self.out[i].line = line;
            }
            return;
        }
        self.keys.push(key);
        self.out.push(OutlineItem { line, depth, label: label.to_string(), tag });
    }
}

fn rx(cell: &'static OnceLock<regex::Regex>, pat: &str) -> &'static regex::Regex {
    cell.get_or_init(|| regex::Regex::new(pat).unwrap())
}

/// A flowchart node: id, then a shape's opening bracket and its label.
fn flow_shape() -> &'static regex::Regex {
    static R: OnceLock<regex::Regex> = OnceLock::new();
    rx(&R, r#"([A-Za-z_][\w]*)\s*(?:\(\[|\[\[|\[\(|\(\(\(|\(\(|\{\{|\[/|\[\\|\[|\(|\{|>)\s*(?:"([^"]*)"|([^\]\)\}"|/\\]*))[/\\]?[\]\)\}]*"#)
}

/// The nodes, participants, classes… of the diagram, in text order, for the Outline tab.
fn outline(code: &str) -> Vec<OutlineItem> {
    let lines = diagram_lines(code);
    let Some(h) = header_index(&lines) else { return vec![] };
    let kind = kind_of(code).map(|k| k.0);
    let mut acc = OutlineAcc::default();
    let body = lines.iter().enumerate().skip(h + 1).map(|(i, l)| (i, l.trim_end_matches('\r'))).filter(|(_, l)| !l.trim().is_empty() && !l.trim_start().starts_with("%%"));
    let first_word = |t: &str| t.split_whitespace().next().unwrap_or("").to_string();
    let after = |t: &str, kw: &str| t[kw.len()..].trim().to_string();
    match kind {
        Some("Flowchart") => {
            static EDGE_TEXT: OnceLock<regex::Regex> = OnceLock::new();
            static ARROW: OnceLock<regex::Regex> = OnceLock::new();
            static NOISE: OnceLock<regex::Regex> = OnceLock::new();
            let edge_text = rx(&EDGE_TEXT, r"(--|==|-\.)\s+[^>|]*?\s+(-->|==>|\.->|---|===|-\.-)");
            let arrow = rx(&ARROW, r"<?(?:-{2,}|={2,}|-\.+-)(?:>|[ox](?:\s|$))?");
            let noise = rx(&NOISE, r"\|[^|]*\||@\{[^}]*\}|:::[\w-]+");
            let mut depth = 0usize;
            for (i, l) in body {
                let t = l.trim();
                let w = first_word(t);
                if w == "subgraph" {
                    let rest = after(t, "subgraph");
                    match flow_shape().captures(&rest).filter(|c| c.get(0).is_some_and(|m| m.start() == 0)) {
                        Some(c) => acc.add(i, depth, &c[1], c.get(2).or(c.get(3)).map_or(&c[1], |m| m.as_str()), O_GROUP),
                        None => acc.add(i, depth, &rest, &rest, O_GROUP),
                    }
                    depth += 1;
                    continue;
                }
                if t == "end" {
                    depth = depth.saturating_sub(1);
                    continue;
                }
                if matches!(w.as_str(), "classDef" | "class" | "style" | "click" | "linkStyle" | "direction" | "accTitle" | "accDescr" | "title") {
                    continue;
                }
                let s = noise.replace_all(t, " ");
                let s = edge_text.replace_all(&s, " --> ");
                for c in flow_shape().captures_iter(&s) {
                    acc.add(i, depth, &c[1], c.get(2).or(c.get(3)).map_or(&c[1], |m| m.as_str()), O_NODE);
                }
                let bare = flow_shape().replace_all(&s, " $1 ");
                let bare = arrow.replace_all(&bare, " ");
                for word in bare.split(|c: char| c.is_whitespace() || c == '&' || c == ';') {
                    if word.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && word.chars().all(|c| c.is_alphanumeric() || c == '_') && word != "end" {
                        acc.add(i, depth, word, word, O_NODE);
                    }
                }
            }
        }
        Some("Sequence") => {
            static PART: OnceLock<regex::Regex> = OnceLock::new();
            static MSG: OnceLock<regex::Regex> = OnceLock::new();
            let part = rx(&PART, r"^(?:create\s+)?(participant|actor)\s+(.+?)(?:\s+as\s+(.+))?$");
            let msg = rx(&MSG, r"^([^\s:+\-<>]+)\s*(?:<<)?-{1,2}(?:>>|>|x|\))\s*[+-]?([^\s:]+)\s*:");
            let mut depth = 0usize;
            for (i, l) in body {
                let t = l.trim();
                if let Some(c) = part.captures(t) {
                    acc.add(i, depth, &c[2], c.get(3).map_or(&c[2], |m| m.as_str()), O_PART);
                } else if let Some(c) = msg.captures(t) {
                    acc.add(i, depth, &c[1], &c[1], O_PART);
                    acc.add(i, depth, &c[2], &c[2], O_PART);
                } else if matches!(first_word(t).as_str(), "loop" | "alt" | "opt" | "par" | "critical" | "break" | "rect" | "box") {
                    acc.add(i, depth, &format!("{i}"), t, O_GROUP);
                    depth += 1;
                } else if t == "end" {
                    depth = depth.saturating_sub(1);
                }
            }
        }
        Some("Class") => {
            static CLS: OnceLock<regex::Regex> = OnceLock::new();
            static REL: OnceLock<regex::Regex> = OnceLock::new();
            static MEMBER: OnceLock<regex::Regex> = OnceLock::new();
            let cls = rx(&CLS, r"^class\s+([\w]+)(?:~[^~]*~)?(?:\[\s*\x22([^\x22]*)\x22\s*\])?");
            let rel = rx(&REL, r#"^([\w]+)\s*(?:"[^"]*"\s*)?(?:<\|--|\*--|o--|<--|-->|--\*|--o|--\|>|\.\.>|<\.\.|\.\.\|>|<\|\.\.|--|\.\.)\s*(?:"[^"]*"\s*)?([\w]+)"#);
            let member = rx(&MEMBER, r"^([\w]+)\s*:\s*\S");
            for (i, l) in body {
                let t = l.trim();
                if let Some(c) = cls.captures(t) {
                    acc.add(i, 0, &c[1], c.get(2).map_or(&c[1], |m| m.as_str()), O_CLASS);
                } else if let Some(c) = rel.captures(t) {
                    acc.add(i, 0, &c[1], &c[1], O_CLASS);
                    acc.add(i, 0, &c[2], &c[2], O_CLASS);
                } else if let Some(c) = member.captures(t) {
                    acc.add(i, 0, &c[1], &c[1], O_CLASS);
                }
            }
        }
        Some("State") => {
            static ST: OnceLock<regex::Regex> = OnceLock::new();
            static TR: OnceLock<regex::Regex> = OnceLock::new();
            let st = rx(&ST, r#"^state\s+(?:"([^"]*)"\s+as\s+)?([\w]+)"#);
            let tr = rx(&TR, r"^(\[\*\]|[\w]+)\s*-->\s*(\[\*\]|[\w]+)");
            let mut depth = 0usize;
            for (i, l) in body {
                let t = l.trim();
                if let Some(c) = st.captures(t) {
                    acc.add(i, depth, &c[2], c.get(1).map_or(&c[2], |m| m.as_str()), O_STATE);
                    if t.ends_with('{') {
                        depth += 1;
                    }
                } else if t == "}" {
                    depth = depth.saturating_sub(1);
                } else if let Some(c) = tr.captures(t) {
                    for k in [&c[1], &c[2]] {
                        if k != "[*]" {
                            acc.add(i, depth, k, k, O_STATE);
                        }
                    }
                }
            }
        }
        Some("ER") => {
            static ENT: OnceLock<regex::Regex> = OnceLock::new();
            static REL: OnceLock<regex::Regex> = OnceLock::new();
            let ent = rx(&ENT, r"^([\w-]+)\s*(?:\[[^\]]*\])?\s*\{");
            let rel = rx(&REL, r"^([\w-]+)\s*[|}o]{1,2}(?:--|\.\.)[|{o]{1,2}\s*([\w-]+)");
            for (i, l) in body {
                let t = l.trim();
                if let Some(c) = rel.captures(t) {
                    acc.add(i, 0, &c[1], &c[1], O_ENTITY);
                    acc.add(i, 0, &c[2], &c[2], O_ENTITY);
                } else if let Some(c) = ent.captures(t) {
                    acc.add(i, 0, &c[1], &c[1], O_ENTITY);
                }
            }
        }
        Some("Gantt" | "User journey" | "Timeline") => {
            let mut in_section = false;
            for (i, l) in body {
                let t = l.trim();
                let w = first_word(t);
                match w.as_str() {
                    "title" => acc.add(i, 0, "title", &after(t, "title"), O_TITLE),
                    "section" => {
                        acc.add(i, 0, &format!("{i}"), &after(t, "section"), O_SECTION);
                        in_section = true;
                    }
                    "dateFormat" | "axisFormat" | "excludes" | "includes" | "todayMarker" | "tickInterval" | "weekday" | "inclusiveEndDates" | "topAxis" | "displayMode" | "accTitle" | "accDescr" => {}
                    _ => {
                        if let Some((name, _)) = t.split_once(':') {
                            // A timeline period shows its events too: "2025 · Beta · First users".
                            let label = if kind == Some("Timeline") { t.split(':').map(str::trim).collect::<Vec<_>>().join(" · ") } else { name.to_string() };
                            acc.add(i, usize::from(in_section), &format!("{i}"), &label, O_ITEM);
                        }
                    }
                }
            }
        }
        Some("Mindmap" | "Kanban" | "Treemap") => {
            static SHAPED: OnceLock<regex::Regex> = OnceLock::new();
            let shaped = rx(&SHAPED, r#"^[^\s\[\(\{\)]*[\[\(\{\)]+\s*"?(.*?)"?\s*[\]\)\}\(]+$"#);
            let mut stack: Vec<usize> = vec![];
            let mut first = kind == Some("Mindmap");
            for (i, l) in body {
                let width: usize = l.chars().take_while(|c| c.is_whitespace()).map(|c| if c == '\t' { 4 } else { 1 }).sum();
                let t = l.trim();
                if t.starts_with("::") {
                    continue;
                }
                while stack.last().is_some_and(|&w| w >= width) {
                    stack.pop();
                }
                let t = t.split("@{").next().unwrap_or(t).split(":::").next().unwrap_or(t).trim();
                let t = if kind == Some("Treemap") { t.rsplit_once(':').filter(|(_, n)| n.trim().parse::<f64>().is_ok()).map_or(t, |(a, _)| a) } else { t };
                let label = shaped.captures(t).map_or(t.to_string(), |c| c[1].to_string());
                let tag = if first || (kind == Some("Kanban") && stack.is_empty()) || (kind == Some("Treemap") && !t.contains(':') && stack.is_empty()) { O_GROUP } else { O_NODE };
                first = false;
                acc.add(i, stack.len(), &format!("{i}"), &label, tag);
                stack.push(width);
            }
        }
        Some("Pie") => {
            for (i, l) in body {
                if let Some((name, n)) = l.trim().rsplit_once(':').filter(|(n, _)| n.trim().starts_with('"')) {
                    acc.add(i, 0, &format!("{i}"), &format!("{} · {}", name.trim().trim_matches('"'), n.trim()), O_ITEM);
                }
            }
        }
        Some("Git graph") => {
            acc.add(h, 0, "main", "main", O_BRANCH);
            for (i, l) in body {
                let t = l.trim();
                if first_word(t) == "branch" {
                    let b = after(t, "branch");
                    let b = b.split_whitespace().next().unwrap_or("").to_string();
                    acc.add(i, 0, &b, &b, O_BRANCH);
                }
            }
        }
        Some("C4") => {
            static EL: OnceLock<regex::Regex> = OnceLock::new();
            let el = rx(&EL, r#"^(\w+)\(\s*([\w]+)\s*(?:,\s*"([^"]*)")?"#);
            let mut depth = 0usize;
            for (i, l) in body {
                let t = l.trim();
                if t == "}" {
                    depth = depth.saturating_sub(1);
                    continue;
                }
                let Some(c) = el.captures(t) else { continue };
                let f = &c[1];
                if f.starts_with("Rel") || f.starts_with("BiRel") || f.starts_with("Update") {
                    continue;
                }
                let tag = if f.ends_with("Boundary") { O_GROUP } else { O_NODE };
                acc.add(i, depth, &c[2], c.get(3).map_or(&c[2], |m| m.as_str()), tag);
                if t.ends_with('{') {
                    depth += 1;
                }
            }
        }
        Some("Architecture") => {
            static EL: OnceLock<regex::Regex> = OnceLock::new();
            let el = rx(&EL, r"^(group|service|junction)\s+([\w-]+)(?:\([^)]*\))?(?:\[([^\]]*)\])?(?:\s+in\s+([\w-]+))?");
            for (i, l) in body {
                if let Some(c) = el.captures(l.trim()) {
                    let tag = if &c[1] == "group" { O_GROUP } else { O_NODE };
                    acc.add(i, usize::from(c.get(4).is_some()), &c[2], c.get(3).map_or(&c[2], |m| m.as_str()), tag);
                }
            }
        }
        Some("Requirement") => {
            static EL: OnceLock<regex::Regex> = OnceLock::new();
            let el = rx(&EL, r"^(\w*[rR]equirement|element)\s+([\w-]+)\s*\{");
            for (i, l) in body {
                if let Some(c) = el.captures(l.trim()) {
                    acc.add(i, 0, &c[2], &c[2], if &c[1] == "element" { O_NODE } else { O_ITEM });
                }
            }
        }
        Some("Block") => {
            let mut depth = 0usize;
            for (i, l) in body {
                let t = l.trim();
                if let Some(g) = t.strip_prefix("block:") {
                    let id = g.split(|c: char| !(c.is_alphanumeric() || c == '_')).next().unwrap_or("");
                    acc.add(i, depth, id, id, O_GROUP);
                    depth += 1;
                } else if t == "end" {
                    depth = depth.saturating_sub(1);
                } else {
                    for c in flow_shape().captures_iter(t) {
                        acc.add(i, depth, &c[1], c.get(2).or(c.get(3)).map_or(&c[1], |m| m.as_str()), O_NODE);
                    }
                }
            }
        }
        Some("Sankey") => {
            for (i, l) in body {
                let cols: Vec<&str> = l.split(',').collect();
                if cols.len() >= 3 {
                    acc.add(i, 0, cols[0].trim(), cols[0], O_NODE);
                    acc.add(i, 0, cols[1].trim(), cols[1], O_NODE);
                }
            }
        }
        _ => {
            static POINT: OnceLock<regex::Regex> = OnceLock::new();
            let point = rx(&POINT, r#"^([^:\[]+?)(?::::[\w-]+)?\s*:\s*\[|^\d+(?:-\d+)?\s*:\s*"([^"]*)""#);
            for (i, l) in body {
                let t = l.trim();
                if first_word(t) == "title" {
                    acc.add(i, 0, "title", &after(t, "title"), O_TITLE);
                } else if let Some(c) = point.captures(t) {
                    acc.add(i, 0, &format!("{i}"), c.get(1).or(c.get(2)).map_or("", |m| m.as_str()), O_ITEM);
                }
            }
        }
    }
    acc.out
}

/// Rows of the outline whose label or tag contains `q` (any case).
fn outline_filter<'a>(items: &'a [OutlineItem], q: &str) -> Vec<&'a OutlineItem> {
    let q = q.trim().to_lowercase();
    items.iter().filter(|x| q.is_empty() || x.label.to_lowercase().contains(&q) || t(x.tag).to_lowercase().contains(&q)).collect()
}

/// The minimap's size: the diagram's shape, within `max`.
fn minimap_size(natural: egui::Vec2, max: egui::Vec2) -> egui::Vec2 {
    if natural.x <= 0.0 || natural.y <= 0.0 {
        return egui::Vec2::ZERO;
    }
    let k = (max.x / natural.x).min(max.y / natural.y);
    natural * k
}

/// The part of the diagram (in its own units) that `view` shows when it is drawn at `rect` and
/// `zoom`; empty (None) when none of it is in view.
fn visible_part(view: egui::Rect, rect: egui::Rect, zoom: f32) -> Option<egui::Rect> {
    let v = view.intersect(rect);
    if zoom <= 0.0 || !v.is_positive() {
        return None;
    }
    Some(egui::Rect::from_min_max(((v.min - rect.min) / zoom).to_pos2(), ((v.max - rect.min) / zoom).to_pos2()))
}

/// The pan that puts diagram point `pt` (its own units) at `center`, the diagram's middle being
/// at `base + pan`.
fn pan_to_show(pt: egui::Pos2, natural: egui::Vec2, zoom: f32, base: egui::Pos2, center: egui::Pos2) -> egui::Vec2 {
    center - base - (pt.to_vec2() - natural / 2.0) * zoom
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(theme: &str, config: &str) -> Look {
        Look { dark: false, bg: [255, 255, 255], theme: theme.into(), config: config.into(), transparent: false }
    }

    fn dark_look() -> Look {
        Look { dark: true, bg: [0x1e, 0x1e, 0x1e], theme: "auto".into(), config: String::new(), transparent: false }
    }

    /// The text of every <text> element, joined (labels are split over <tspan>s).
    fn texts(svg: &str) -> String {
        let re = regex::Regex::new(r"(?s)<text\b[^>]*>(.*?)</text>").unwrap();
        let tag = regex::Regex::new(r"<[^>]+>").unwrap();
        re.captures_iter(svg).map(|c| tag.replace_all(&c[1], " ").split_whitespace().collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join(" | ")
    }

    #[test]
    fn every_template_renders() {
        let mut bad = vec![];
        for tpl in TEMPLATES {
            for (lang, code) in [("vi", tpl.1), ("en", tpl.2)] {
                match to_svg(code, &look("auto", "")) {
                    Ok((svg, _)) if svg.contains("<text") => {}
                    Ok(_) => bad.push(format!("{} ({lang}): no text drawn", tpl.0)),
                    Err(e) => bad.push(format!("{} ({lang}): {e}", tpl.0)),
                }
                // The status line names the type the sample is for.
                let want = match tpl.0 {
                    "Subgraphs" => "Flowchart",
                    "C4 context" => "C4",
                    n => n,
                };
                assert_eq!(kind_of(code).map(|k| k.0), Some(want), "{} ({lang})", tpl.0);
            }
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    /// A small, correct sample of each type Mermaid has, with Vietnamese labels; the label must
    /// come out as drawn text (not dropped, not raw syntax).
    #[test]
    fn every_type_renders() {
        let cases: &[(&str, &str, &str)] = &[
            ("Flowchart", "flowchart TD\n    A[Chữ nhật] --> B(Bo góc)\n    B --> C{Quyết định?}\n    C -->|Có| D((Tròn))\n    C -- Không --> E[(Cơ sở dữ liệu)]\n    D -.-> F>Cờ]\n    E ==> G{{Lục giác}}\n    F --> H[/Song song/]\n    G --> I([Sân vận động])\n    H --> J[[Thủ tục]]\n    classDef nóng fill:#f96,stroke:#333\n    class A,B nóng\n    style C fill:#ff0\n", "Quyết định?"),
            ("Flowchart", "flowchart LR\n    subgraph KH [Khách hàng]\n      direction TB\n      W[Trình duyệt] --> M[Điện thoại]\n    end\n    subgraph BE [Máy chủ]\n      subgraph API [Dịch vụ API]\n        A1[Đơn hàng] --> A2[Thanh toán]\n      end\n      DB[(Dữ liệu)]\n    end\n    W -->|HTTPS| A1\n    A2 --> DB\n", "Dịch vụ API"),
            ("Flowchart", "graph TD;\n    A-->B;\n    A-->C;\n", "A"),
            ("Sequence", "sequenceDiagram\n    autonumber\n    actor KH as Khách hàng\n    participant W as Web\n    participant A as API\n    KH->>+W: Mở trang\n    loop Mỗi trang\n        W->>A: Lấy dữ liệu\n    end\n    alt Có hàng\n        A-->>W: 200\n    else Hết hàng\n        A-->>W: 404\n    end\n    Note right of W: Lưu cache\n    Note over W,A: HTTPS\n    activate A\n    A-->>W: Xong\n    deactivate A\n    W-->>-KH: Hiện trang\n", "Khách hàng"),
            ("Class", "classDiagram\n    class ĐộngVật {\n      <<abstract>>\n      +String tên\n      +kêu() void\n    }\n    class IBơi {\n      <<interface>>\n      +bơi()\n    }\n    ĐộngVật <|-- Chó : kế thừa\n    Chó ..|> IBơi\n    Chủ \"1\" --> \"*\" Chó : nuôi\n", "kế thừa"),
            ("State", "stateDiagram-v2\n    [*] --> Nháp\n    state \"Đang duyệt\" as Duyet\n    Nháp --> Duyet : gửi\n    state Soạn {\n        [*] --> Kiểm_tra\n        Kiểm_tra --> [*]\n    }\n    Duyet --> Soạn\n    note right of Nháp : Có thể sửa\n    Soạn --> [*]\n", "Đang duyệt"),
            ("State", "stateDiagram\n    [*] --> Đứng_yên\n    Đứng_yên --> Chạy\n    Chạy --> [*]\n", "Chạy"),
            ("ER", "erDiagram\n    KHÁCH_HÀNG ||--o{ ĐƠN_HÀNG : \"đặt\"\n    KHÁCH_HÀNG {\n        int id PK \"Mã khách\"\n        string tên\n    }\n", "ĐƠN_HÀNG"),
            ("Gantt", "gantt\n    title Kế hoạch\n    dateFormat YYYY-MM-DD\n    excludes weekends\n    section Thiết kế\n    Khảo sát :done, a1, 2026-01-05, 3d\n    Bản vẽ :active, a2, after a1, 5d\n    section Ra mắt\n    Phát hành :milestone, m1, after a2, 0d\n", "Khảo sát"),
            ("Pie", "pie showData\n    title Chi phí tháng\n    \"Nhà ở\" : 40\n    \"Ăn uống\" : 25.5\n    \"Đi lại\" : 15\n", "Ăn uống"),
            ("Mindmap", "mindmap\n  root((Dự án))\n    Mục tiêu\n      [Doanh thu]\n      (Người dùng)\n    Rủi ro\n      {{Thiếu người}}\n", "Thiếu người"),
            ("Timeline", "timeline\n    title Lịch sử công ty\n    2020 : Thành lập\n    2023 : Mở rộng : Gọi vốn\n", "Gọi vốn"),
            ("User journey", "journey\n    title Một ngày làm việc\n    section Buổi sáng\n      Pha cà phê: 5: Tôi\n      Đi làm: 2: Tôi, Đồng nghiệp\n", "Pha cà phê"),
            ("Git graph", "gitGraph\n    commit id: \"Khởi tạo\"\n    branch phát_triển\n    checkout phát_triển\n    commit\n    checkout main\n    merge phát_triển tag: \"v1.0\"\n", "phát_triển"),
            ("Quadrant", "quadrantChart\n    title Ưu tiên\n    x-axis Ít công sức --> Nhiều công sức\n    y-axis Ít giá trị --> Nhiều giá trị\n    quadrant-1 Làm ngay\n    Tìm kiếm: [0.3, 0.6]\n    Chế độ tối: [0.45, 0.23] radius: 12, color: #ff3300\n    Báo cáo:::lớp: [0.7, 0.8]\n    classDef lớp color: #109060\n", "Chế độ tối"),
            ("Requirement", "requirementDiagram\n    requirement đăng_nhập {\n        id: 1\n        text: \"Người dùng phải đăng nhập\"\n        risk: high\n        verifymethod: test\n    }\n    element trang_login {\n        type: \"trang web\"\n    }\n    trang_login - satisfies -> đăng_nhập\n", "Người dùng phải đăng nhập"),
            ("C4", "C4Context\n    title Ngân hàng số\n    Person(kh, \"Khách hàng\", \"Có tài khoản\")\n    System(nh, \"Ứng dụng\", \"Chuyển tiền\")\n    Rel(kh, nh, \"Dùng\")\n", "Có tài khoản"),
            ("C4", "C4Container\n    Person(kh, \"Khách hàng\")\n    System_Boundary(c1, \"Hệ thống\") {\n        Container(web, \"Web\", \"React\", \"Giao diện\")\n    }\n    Rel(kh, web, \"Dùng\", \"HTTPS\")\n", "Giao diện"),
            ("XY chart", "xychart-beta\n    title \"Doanh số\"\n    x-axis [Một, Hai, Ba]\n    y-axis \"Triệu đồng\" 0 --> 100\n    bar [20, 45, 60]\n    line [15, 40, 55]\n", "Triệu đồng"),
            ("Sankey", "sankey-beta\nĐiện gió,Lưới điện,25\nLưới điện,Nhà ở,25\n", "Lưới điện"),
            ("Block", "block-beta\n    columns 2\n    a[\"Giao_diện\"] b[\"Dịch_vụ\"]\n    a --> b\n", "Dịch_vụ"),
            ("Packet", "packet-beta\n    0-15: \"Cổng nguồn\"\n    16-31: \"Cổng đích\"\n", "Cổng đích"),
            ("Kanban", "kanban\n  Cần làm\n    v1[Thiết kế giao diện]\n  Xong\n    v2[Phát hành]\n", "Thiết kế giao diện"),
            ("Architecture", "architecture-beta\n    group api(cloud)[Dịch vụ]\n    service db(database)[Cơ sở dữ liệu] in api\n    service server(server)[Máy chủ] in api\n    db:L -- R:server\n", "Máy chủ"),
            ("Radar", "radar-beta\n    title Đánh giá\n    axis k[\"Kỹ thuật\"], g[\"Giao tiếp\"], l[\"Lãnh đạo\"]\n    curve a[\"Ứng viên A\"]{4, 3, 2}\n    max 5\n", "Kỹ thuật"),
            ("Treemap", "treemap-beta\n\"Chi phí\"\n    \"Nhân sự\": 50\n    \"Hạ tầng\": 25\n", "Hạ tầng"),
            ("ZenUML", "zenuml\n    title Đặt hàng\n    @Actor Khách\n    Khách->Web.đặtHàng()\n", "Khách"),
        ];
        let mut bad = vec![];
        for (kind, code, label) in cases {
            assert_eq!(kind_of(code).map(|k| k.0), Some(*kind), "{code}");
            match to_svg(code, &look("auto", "")) {
                Ok((svg, _)) if texts(&svg).contains(label) => {}
                Ok((svg, _)) => bad.push(format!("{kind}: \"{label}\" not drawn in {}", texts(&svg))),
                Err(e) => bad.push(format!("{kind}: {e}")),
            }
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    #[test]
    fn source_quirks_render() {
        let ok = |code: &str| to_svg(code, &look("auto", "")).map(|(s, _)| texts(&s)).unwrap_or_else(|e| panic!("{code:?}: {e}"));
        assert!(ok("\u{feff}flowchart LR\n    A[Có BOM] --> B\n").contains("Có BOM"));
        assert!(ok("flowchart LR\r\n    A[CRLF] --> B\r\n").contains("CRLF"));
        assert!(ok("flowchart LR\r    A[Chỉ CR] --> B\r").contains("Chỉ CR"));
        assert!(ok("flowchart LR\n\tA[Tab] --> B\n\tsubgraph S [Nhóm]\n\t\tC --> D\n\tend\n").contains("Nhóm"));
        assert!(ok("\n\n   \nflowchart LR\n    A[Sau dòng trống] --> B\n").contains("Sau dòng trống"));
        assert!(ok("flowchart LR\n    A[Một] --> B %% chú thích\n    %% dòng chú thích\n").contains("Một"));
        // A Markdown file opened as is: only the fenced diagram is read.
        assert!(ok("# Ghi chú\n\nVăn bản.\n\n```mermaid\nflowchart LR\n    A[Trong khối] --> B\n```\n").contains("Trong khối"));
        assert!(ok("```\nsequenceDiagram\n    A->>B: chào\n```").contains("chào"));
        // Directives: one-line, spaced, multi-line, the old "initialize", and others such as wrap.
        for code in ["%%{init: {'theme': 'dark'}}%%\nflowchart LR\n    A --> B\n", "%%{ init : { 'theme' : 'dark' } }%%\nflowchart LR\n    A --> B\n", "%%{\n  init: {\n    'theme': 'dark'\n  }\n}%%\nflowchart LR\n    A --> B\n", "%%{initialize: {'theme': 'dark'}}%%\nflowchart LR\n    A --> B\n"] {
            ok(code);
            assert_eq!(options(code, &look("auto", "")).theme.background, mermaid_rs_renderer::Theme::dark().background, "{code}");
            assert_eq!(kind_of(code).map(|k| k.0), Some("Flowchart"), "{code}");
        }
        assert!(ok("%%{wrap}%%\nsequenceDiagram\n    A->>B: chào\n").contains("chào"));
        // Front matter: any keys, the title drawn above, config read like an init directive.
        let fm = "---\ntitle: Sơ đồ có tiêu đề\ndisplayMode: compact\nconfig:\n  theme: forest\n  themeVariables:\n    primaryColor: \"#00ff00\"\n  flowchart:\n    nodeSpacing: 80\n---\nflowchart LR\n    A --> B\n";
        assert_eq!(kind_of(fm).map(|k| k.0), Some("Flowchart"));
        assert!(ok(fm).contains("Sơ đồ có tiêu đề"));
        let o = options(fm, &look("auto", ""));
        assert_eq!(o.theme.primary_color, "#00ff00");
        assert_eq!(o.layout.node_spacing, 80.0);
        assert_eq!(options(fm, &look("auto", "")).theme.background, mermaid_rs_renderer::Theme::forest().background);
        assert!(ok("---\ntitle: Bánh\n---\npie\n    \"A\" : 1\n").contains("Bánh"));
        assert_eq!(kind_of("---\ndisplayMode: compact\n---\ngantt\n    dateFormat YYYY-MM-DD\n    section S\n    A :a, 2026-01-01, 3d\n").map(|k| k.0), Some("Gantt"));
    }

    /// Valid Mermaid the renderer's own pre-checks turned down.
    #[test]
    fn checks_let_valid_mermaid_through() {
        let ok = |code: &str| to_svg(code, &look("auto", "")).map(|(s, _)| texts(&s)).unwrap_or_else(|e| panic!("{code:?}: {e}"));
        assert!(ok("classDiagram\n    class A {\n      <<interface>>\n      +x()\n    }\n").contains("interface"));
        ok("classDiagram\n    class A\n    <<interface>> A\n");
        assert!(ok("sequenceDiagram\n    participant A\n    participant B\n    A->>+B: chào\n    B-->>-A: ừ\n").contains("chào"));
        // Declared and undeclared participants mixed: Mermaid creates the missing ones.
        assert!(ok("sequenceDiagram\n    box Nội bộ\n    participant A\n    end\n    A->>B: chào\n").contains("chào"));
        // Real mistakes still fail.
        assert!(to_svg("flowchart LR\n    subgraph X\n    A --> B\n", &look("auto", "")).is_err());
        assert!(to_svg("%%{init: {theme: }}%%\nflowchart LR\n    A --> B\n", &look("auto", "")).is_err());
    }

    /// Children are found by indentation like Mermaid does (4 spaces, tabs), not 2 columns a level.
    #[test]
    fn indentation_nests_like_mermaid() {
        let p = prepare("treemap-beta\n\"A\"\n    \"A1\": 1\n    \"A2\": 2\n\"B\"\n\t\"B1\": 3\n");
        assert_eq!(p, "treemap-beta\n\"A\"\n  \"A1\": 1\n  \"A2\": 2\n\"B\"\n  \"B1\": 3\n");
        let p = prepare("mindmap\n    Gốc\n        Con\n            Cháu\n        Con 2\n        ::icon(fa fa-book)\n");
        assert_eq!(p, "mindmap\nGốc\n  Con\n    Cháu\n  Con 2\n\n");
        let p = prepare("kanban\n\tCần làm\n\t\tv1[Việc]\n");
        assert_eq!(p, "kanban\nCần làm\n  v1[Việc]\n");
        // Line count stays, so error lines match the editor.
        let code = "---\ntitle: x\n---\n%%{\n init: {}\n}%%\nflowchart LR\n    A --> B\n";
        assert_eq!(prepare(code).lines().count(), code.lines().count());
    }

    #[test]
    fn unclosed_brackets_are_errors() {
        let at = |s: &str| unclosed(&prepare(s)).map(|u| (u.line, u.col, u.open, u.close));
        assert_eq!(at("flowchart TD\n    A[Đầu] --> B{Ok?\n    B --> C\n"), Some((1, 16, "{".into(), "}")));
        assert_eq!(at("flowchart TD\n    A([Đầu] --> B\n"), Some((1, 5, "([".into(), "])")));
        assert_eq!(at("flowchart TD\n    A[\"Đầu] --> B\n"), Some((1, 6, "\"".into(), "\"")));
        assert_eq!(at("flowchart TD\n    A -->|Có B\n"), Some((1, 9, "|".into(), "|")));
        assert_eq!(at("classDiagram\n    class A {\n        +int x\n"), Some((1, 12, "{".into(), "}")));
        for ok in [
            "flowchart TD\n    A[a] -- xem mục 2(b --> B\n",
            "flowchart TD\n    A[(Kho)] --> B[[x]] --> C{{y}} --> D(((z))) --> E[/t/] --> F[\\u/]\n",
            "flowchart TD\n    A@{ shape: rect, label: \"x\" } --> B[\"a (b] c\"]\n",
            "flowchart TD\n    %% A[\n    A --> B\n    style A fill:#fff\n    click A call f(\n",
            "flowchart TD\n    A[\"một\n    hai\"] --> B\n",
            "erDiagram\n    A ||--o{ B : co\n    B {\n        int id\n    }\n",
        ] {
            assert_eq!(at(ok), None, "{ok}");
        }
        let e = to_svg("flowchart TD\n    A --> B{Ok?\n", &look("auto", "")).unwrap_err();
        assert_eq!((error_pos(&e), error_line(&e)), (Some((2, Some(12))), Some(2)));
        assert_eq!(error_text("Dòng 2, cột 12: x"), "x");
        assert_eq!(error_text("Line 2: x"), "x");
    }

    #[test]
    fn labels_without_quotes_may_span_lines() {
        let first = |s: &str| prepare(s).split('\n').map(str::to_string).collect::<Vec<_>>();
        assert_eq!(first("flowchart TD\nA[foo\nbar] --> B{x\n y\n z}\nB --> C"), ["flowchart TD", "A[foo<br/>bar] --> B{x<br/>y<br/>z}", "", "", "", "B --> C"]);
        let (svg, _) = to_svg("flowchart TD\n    A[foo\n    bar] --> B\n", &look("auto", "")).unwrap();
        let words = texts(&svg);
        assert!(words.contains("foo") && words.contains("bar") && !words.contains('['), "{words}");
        assert_eq!(laid_out("flowchart TD\n    A[foo\n    bar] --> B\n").nodes["A"].label.lines, ["foo", "bar"]);
        // Still never closed: what follows is a statement, not the label.
        for bad in [
            "flowchart TD\n    A --> B{Ok?\n",
            "flowchart TD\n    A --> B{Ok?\n    B --> C{Xong}\n",
            "flowchart TD\n    A --> B{Ok?\n    C{Xong}\n",
            "flowchart TD\n    subgraph S\n    A --> B{Ok?\n    end\n    x}\n",
        ] {
            let e = to_svg(bad, &look("auto", "")).map(|_| ()).unwrap_err();
            assert_eq!(error_pos(&e).map(|p| p.0), Some(bad.lines().position(|l| l.contains("Ok?")).unwrap() + 1), "{bad}: {e}");
        }
    }

    #[test]
    fn er_columns_take_one_row_each() {
        let code = "erDiagram\n    DON_HANG {\n        datetime ngay_giao_hang_cuo\n        int id PK\n    }\n    DON_HANG ||--o{ KHACH : \"được đặt bởi khách hàng thân thiết\"\n";
        let l = laid_out(code);
        let rows: Vec<&String> = l.nodes["DON_HANG"].label.lines.iter().filter(|r| r.contains("datetime") || r.contains("ngay_giao")).collect();
        assert_eq!(rows.len(), 1, "{:?}", l.nodes["DON_HANG"].label.lines);
        assert!(rows[0].contains("datetime") && rows[0].contains("ngay_giao_hang_cuo"));
        // The words on a line between tables still wrap.
        assert_eq!(wrap_words("được đặt bởi khách hàng thân thiết", 22), "được đặt bởi khách<br/>hàng thân thiết");
        assert!(to_svg(code, &look("auto", "")).is_ok());
    }

    #[test]
    fn quick_fix_closes_what_is_open() {
        assert_eq!(quick_fix("flowchart TD\n    A --> B{Ok? --> C\n"), Some(("}", "flowchart TD\n    A --> B{Ok?} --> C\n".into())));
        assert_eq!(quick_fix("flowchart TD\n    subgraph X\n    A --> B\n"), Some(("end", "flowchart TD\n    subgraph X\n    A --> B\n    end\n".into())));
        assert_eq!(quick_fix("classDiagram\nclass A {\n+int x\n"), Some(("}", "classDiagram\nclass A {\n+int x\n}\n".into())));
        assert_eq!(quick_fix("flowchart TD\n    A --> B\n"), None);
    }

    #[test]
    fn sequence_reads_every_arrow() {
        let s = read_sequence("sequenceDiagram\nA-)B: x\nA--xB: y: -) z\nNote over A: n\nloop l\nB<<->>A: z\nelse a -> b\nend\nactivate A\nA->>+B: q\nB-->>-A: r\ncreate participant C\ndestroy C\n");
        assert_eq!(s.src, "sequenceDiagram\nA->>B: x\nA-->>B: y: -) z\nNote over A: n\nloop l\nB->>A: z\nelse a -> b\nend\nactivate A\nA->>+B: q\nB-->>-A: r\nparticipant C\n\n");
        assert_eq!((s.cross, s.both, s.marks, s.frames, s.bad), (vec![1], vec![2], vec![None, Some(3), Some(4)], vec![(1, 1)], None));
        assert_eq!(read_sequence("sequenceDiagram\nA->>B: x\nA B x\n").bad, Some(2));
        let mut g = mermaid_rs_renderer::parse_mermaid("sequenceDiagram\nA->>+B: q\nB-->>-A: r\n").unwrap().graph;
        sequence_marks(&mut g, &read_sequence("sequenceDiagram\nA->>+B: q\nB-->>-A: r\n"));
        assert_eq!(g.sequence_activations.iter().map(|a| a.participant.as_str()).collect::<Vec<_>>(), ["B", "B"]);
    }

    #[test]
    fn git_merges_join_their_branch() {
        let src = "gitGraph\n    commit id: \"a\"\n    branch dev order: 2\n    commit id: \"b\"\n    checkout main\n    merge dev tag: \"v1\"\n    branch fix\n    cherry-pick id: \"b\"\n";
        let mut g = mermaid_rs_renderer::parse_mermaid(src).unwrap().graph;
        git_links(&mut g, src);
        let c = &g.gitgraph.commits;
        assert_eq!(c.iter().map(|c| c.branch.as_str()).collect::<Vec<_>>(), ["main", "dev", "main", "fix"]);
        assert_eq!(c[2].parents, ["a", "b"]);
        assert_eq!(c[3].parents, [c[2].id.as_str(), "b"]);
        assert_eq!(g.gitgraph.branches.iter().map(|b| b.name.as_str()).collect::<Vec<_>>(), ["main", "dev", "fix"]);
    }

    #[test]
    fn gantt_dates_follow_mermaid() {
        let run = |src: &str| {
            let mut g = mermaid_rs_renderer::parse_mermaid(src).unwrap().graph;
            gantt_dates(&mut g, src);
            g.gantt_tasks.iter().map(|t| format!("{} {}", t.start.clone().unwrap_or_default(), t.duration.clone().unwrap_or_default())).collect::<Vec<_>>()
        };
        // 2026-01-09 is a Friday: three working days end on Tuesday evening.
        assert_eq!(run("gantt\n    dateFormat DD/MM/YYYY\n    excludes weekends\n    A :a, 09/01/2026, 3d\n    B :b, after a, 1w\n"), ["2026-01-09 5d", "2026-01-14 9d"]);
        assert_eq!(run("gantt\n    dateFormat YYYY-MM-DD\n    A :a, 2026-01-05, 2026-01-08\n    B :2d\n    C :done, c, after a, 4d\n    D :after a c, 1d\n"), ["2026-01-05 3d", "2026-01-08 2d", "2026-01-08 4d", "2026-01-12 1d"]);
    }

    #[test]
    fn dropped_parts_are_drawn() {
        let svg = to_svg("timeline\n    section Khởi đầu\n    2016 : A\n    section Sau\n    2018 : B\n", &look("auto", "")).unwrap().0;
        assert!(svg.contains(">Khởi đầu</text>") && svg.contains(">Sau</text>"));
        let svg = to_svg("classDiagram\n    class Kho~T~ {\n        +them(T x)\n    }\n    note for Kho \"Ghi chú\"\n", &look("auto", "")).unwrap().0;
        assert!(svg.contains("Kho&lt;T&gt;") && svg.contains("Ghi chú"));
        let svg = to_svg("gantt\n    dateFormat YYYY-MM-DD\n    axisFormat %d/%m\n    A :a, 2026-01-05, 10d\n", &look("auto", "")).unwrap().0;
        assert!(svg.contains("05/01") && !svg.contains("2026-01-05"));
    }

    #[test]
    fn a_source_sits_above_what_it_feeds() {
        let src = "flowchart TD\n    A --> B --> C --> D --> E\n    X --> E\n";
        let mut g = mermaid_rs_renderer::parse_mermaid(src).unwrap().graph;
        assert_eq!(hold_sources(&mut g), 1);
        assert_eq!((g.edges.last().unwrap().from.as_str(), g.edges.last().unwrap().to.as_str()), ("D", "X"));
        // The helper is not drawn.
        assert!(!to_svg(src, &look("auto", "")).unwrap().0.contains("NaN"));
    }

    #[test]
    fn errors_say_what_is_wrong() {
        let err = |code: &str| to_svg(code, &look("auto", "")).unwrap_err();
        let e = err("vennDiagram\n    A\n");
        assert!(e.contains("\"vennDiagram\"") && e.contains("flowchart"), "{e}");
        assert!(err("").contains("flowchart LR"));
        assert!(err("%% chỉ có chú thích\n").contains("flowchart LR"));
        assert!(err("---\ntitle: x\nflowchart LR\n    A --> B\n").contains("---"));
        assert_eq!(error_line(&err("flowchart LR\n    A --> B\n    B --> \n")), Some(3));
        assert_eq!(error_line(&err("flowchart LR\n    subgraph X\n    A --> B\n")), Some(2));
    }

    #[test]
    fn kinds_are_named_right() {
        for (code, want) in [("graph LR", "Flowchart"), ("flowchart-elk TD", "Flowchart"), ("stateDiagram-v2", "State"), ("classDiagram-v2", "Class"), ("C4Container", "C4"), ("C4Deployment", "C4"), ("xychart-beta horizontal", "XY chart"), ("xychart", "XY chart"), ("sankey", "Sankey"), ("block", "Block"), ("packet", "Packet"), ("gitGraph TB:", "Git graph"), ("pie showData", "Pie"), ("zenuml", "ZenUML"), ("architecture-beta", "Architecture")] {
            assert_eq!(kind_of(code).map(|k| k.0), Some(want), "{code}");
        }
        assert_eq!(kind_of("blockquote"), None);
        assert_eq!(kind_of("piechart"), None);
        assert_eq!(kind_of("A --> B"), None);
    }

    #[test]
    fn titles_and_radar_labels_are_drawn() {
        for code in ["sequenceDiagram\n    title Đăng nhập\n    A->>B: chào\n", "radar-beta\n    title Kỹ năng\n    axis a[\"Rust\"], b[\"SQL\"], c[\"UI\"]\n    curve x[\"Bạn\"]{1, 2, 3}\n", "packet-beta\n    title Gói UDP\n    0-15: \"Cổng\"\n", "C4Context\n    title Ngân hàng\n    Person(a, \"Khách\")\n"] {
            let (svg, _) = to_svg(code, &look("auto", "")).unwrap();
            let s = texts(&svg);
            let title = diagram_title(code, kind_of(code).map(|k| k.0)).unwrap();
            assert!(s.contains(&title), "{title} not in {s}");
        }
        let (svg, _) = to_svg("radar-beta\n    axis a[\"Rust\"], b[\"SQL\"], c[\"UI\"]\n    curve x[\"Bạn\"]{1, 2, 3}\n", &look("auto", "")).unwrap();
        assert!(!svg.contains("[&quot;") && texts(&svg).contains("Bạn"), "{}", texts(&svg));
        // Types that draw their own title get no second one.
        assert_eq!(diagram_title("pie title Bánh\n    \"A\" : 1\n", Some("Pie")), None);
        // The title band widens a narrow diagram and still parses.
        let (svg, _) = to_svg("---\ntitle: Một tiêu đề khá dài cho một sơ đồ rất nhỏ\n---\nflowchart LR\n    A\n", &look("auto", "")).unwrap();
        raster(&svg, 1.0, None).unwrap();
    }

    #[test]
    fn dark_pages_keep_text_readable() {
        let dark = |code: &str| to_svg(code, &dark_look()).unwrap().0;
        let t = dark(TEMPLATES.iter().find(|x| x.0 == "Timeline").unwrap().1);
        assert!(!t.contains("\"#ECECFF\"") && !t.contains("\"#FFE6CC\""), "light timeline cards left");
        let r = dark(TEMPLATES.iter().find(|x| x.0 == "Radar").unwrap().1);
        assert!(!r.contains("\"#333333\""), "dark radar text left");
        let c = dark(TEMPLATES.iter().find(|x| x.0 == "C4 context").unwrap().1);
        assert!(!c.contains("\"#444444\"") && !c.contains("z\"/></marker>"), "dark C4 relations left");
        // The light page keeps the renderer's colors.
        let (t, _) = to_svg(TEMPLATES.iter().find(|x| x.0 == "Timeline").unwrap().1, &look("auto", "")).unwrap();
        assert!(t.contains("\"#ECECFF\""));
        // Pie slices: the app palette, unless themeVariables say otherwise.
        assert_eq!(options("pie\n\"A\": 1", &dark_look()).theme.pie_colors[0], PIE_DARK[0]);
        assert_eq!(options("%%{init: {'themeVariables': {'pie1': '#123456'}}}%%\npie\n\"A\": 1", &look("auto", "")).theme.pie_colors[0], "#123456");
        assert_eq!(options("pie\n\"A\": 1", &look("default", "")).theme.pie_colors, mermaid_rs_renderer::Theme::mermaid_default().pie_colors);
    }

    #[test]
    fn config_and_init_pick_the_theme() {
        let o = options("flowchart LR\nA-->B", &look("forest", ""));
        assert_eq!(o.theme.primary_color, mermaid_rs_renderer::Theme::forest().primary_color);
        let o = options("%%{init: {'theme': 'dark', 'themeVariables': {'primaryColor': '#ff0000'}}}%%\nflowchart LR\nA-->B", &look("auto", ""));
        assert_eq!(o.theme.primary_color, "#ff0000");
        assert_eq!(o.theme.background, mermaid_rs_renderer::Theme::dark().background);
        let o = options("flowchart LR\nA-->B", &look("default", "{\"flowchart\": {\"nodeSpacing\": 99}}"));
        assert_eq!(o.layout.node_spacing, 99.0);
    }

    #[test]
    fn quadrant_reads_on_dark() {
        let code = TEMPLATES.iter().find(|x| x.0 == "Quadrant").unwrap().1;
        let mut l = look("auto", "");
        l.dark = true;
        l.bg = [0x1e, 0x1e, 0x1e];
        let (svg, _) = to_svg(code, &l).unwrap();
        assert!(!svg.contains("#131300") && !svg.contains("#ECECFF"), "light quadrant colors left");
        let (svg, _) = to_svg(code, &look("auto", "")).unwrap();
        assert!(svg.contains("#ECECFF"));
    }

    #[test]
    fn shapes_point_at_lines() {
        let code = "flowchart LR\n    A[Người dùng] --> B(API)\n    B --> C{Đăng nhập?}\n";
        let (svg, _) = to_svg(code, &look("auto", "")).unwrap();
        let hits = hit_map(&svg, code);
        assert!(hits.iter().any(|(_, l)| *l == 1), "{hits:?}");
        assert!(hits.iter().any(|(_, l)| *l == 2), "{hits:?}");
        assert_eq!(line_of_id(&code.lines().collect::<Vec<_>>(), "C"), Some(2));
        // Boxes are in the same units as the raster size.
        let (_, size) = raster(&svg, 1.0, None).unwrap();
        assert!(hits.iter().all(|(r, _)| r.min.x >= -1.0 && r.min.y >= -1.0 && r.max.x <= size.x + 1.0 && r.max.y <= size.y + 1.0), "{hits:?} {size:?}");
    }

    #[test]
    fn ai_answers() {
        assert_eq!(ai_extract("Here:\n```mermaid\nflowchart LR\n  A-->B\n```\nDone").unwrap(), "flowchart LR\n  A-->B\n");
        assert!(ai_extract("sorry, no").is_err());
        // The kind of answer Claude gives: <br/> labels, stadium shapes, edge text.
        let got = ai_extract("```mermaid\nflowchart TD\n    A([Bắt đầu]) --> C{Tài khoản<br/>đang bị khoá?}\n    C -- Có --> D[Thông báo]\n    C -- Không --> E[Gửi OTP]\n```").unwrap();
        to_svg(&got, &look("auto", "")).unwrap();
        assert!(ai_prompt("thêm nút C", Some("flowchart LR\nA-->B"), None).contains("A-->B"));
    }

    #[test]
    fn error_lines() {
        assert_eq!(error_line("unexpected token '-->' at 3:5; expected node"), Some(3));
        assert_eq!(error_line("unclosed subgraph opened at line 7"), Some(7));
        assert_eq!(error_line("no line here"), None);
    }

    #[test]
    fn kanban_metadata_is_a_clean_line() {
        assert_eq!(kanban_line("t1[Thiết kế]@{ ticket: MC-2037, assigned: 'knsv', priority: 'Very High' }"), "t1[Thiết kế]@{ MC-2037 · knsv · Very High }");
        assert_eq!(kanban_line("t2@{ label: \"Viết, API\" }"), "t2[Viết, API]");
        assert_eq!(kanban_line("t3[Xong]@{ }"), "t3[Xong]");
        assert_eq!(kanban_line("t4[Không có]"), "t4[Không có]");
        assert_eq!(meta_pairs("a: 'x, y', B: \"z\", bad"), vec![("a".to_string(), "x, y".to_string()), ("b".to_string(), "z".to_string())]);
        let code = "kanban\n  Cần làm\n    t1[Thiết kế]@{ ticket: MC-2037, assigned: 'knsv', priority: 'High' }\n    t2@{ label: \"Viết API\" }\n";
        let s = texts(&to_svg(code, &look("auto", "")).unwrap().0);
        assert!(s.contains("MC-2037 · knsv · High") && s.contains("Viết API") && !s.contains("ticket") && !s.contains("label"), "{s}");
    }

    #[test]
    fn mindmap_bang_and_cloud_are_shapes() {
        assert_eq!(mindmap_node("id))Nổ to(("), "id{{Nổ to}}");
        assert_eq!(mindmap_node("))Nổ(("), "{{Nổ}}");
        assert_eq!(mindmap_node("c)Mây trắng("), "c(Mây trắng)");
        assert_eq!(mindmap_node("c))Gấp((:::urgent"), "c{{Gấp}}:::urgent");
        for keep in ["root((Tròn))", "(Bo góc)", "[Vuông]", "Chữ thường", "a(b)"] {
            assert_eq!(mindmap_node(keep), keep);
        }
        let s = texts(&to_svg("mindmap\n  root))Bùm((\n    a)Mây(\n    b((Tròn))\n", &look("auto", "")).unwrap().0);
        assert!(s.contains("Bùm") && s.contains("Mây") && !s.contains("))") && !s.contains(")Mây("), "{s}");
    }

    #[test]
    fn block_labels_keep_their_spaces() {
        assert_eq!(block_line("a[\"Web app\"] b c[x y]:2"), "a[\"Web\u{E000}app\"] b c[x\u{E000}y]:2");
        assert_eq!(block_line("a --> b"), "a --> b");
        let (svg, _) = to_svg("block-beta\n    columns 3\n    a[\"Ứng dụng web\"] b[\"API server\"] c[Worker pool]\n    d[\"Bộ đệm Redis\"]:2 e[(\"Cơ sở dữ liệu\")]\n    a --> b\n", &look("auto", "")).unwrap();
        let s = texts(&svg);
        assert!(!svg.contains(BLOCK_SPACE), "placeholder left");
        for label in ["Ứng dụng web", "API server", "Worker pool", "Bộ đệm Redis", "Cơ sở dữ liệu"] {
            assert!(s.contains(label), "{label} not in {s}");
        }
        assert!(!s.contains("[&quot;") && !s.contains("&quot;]"), "{s}");
    }

    #[test]
    fn transparent_export_drops_the_page() {
        let code = "---\ntitle: Tiêu đề\n---\nflowchart LR\n    A[Một] --> B[Hai]\n";
        let (svg, bg) = to_svg(code, &look("auto", "")).unwrap();
        assert!(svg.matches("class=\"mm-bg\"").count() >= 2, "page and title band are tagged");
        let clear = transparent_svg(&svg);
        assert!(!clear.contains("mm-bg") && texts(&clear).contains("Tiêu đề"));
        let (img, _) = raster(&clear, 1.0, None).unwrap();
        assert_eq!(img.pixels()[0].a(), 0, "corner is see-through");
        let (img, _) = raster(&svg, 1.0, Some(bg)).unwrap();
        assert_eq!(img.pixels()[0].a(), 255);
        let mut l = look("auto", "");
        l.transparent = true;
        assert!(!to_svg(code, &l).unwrap().0.contains("mm-bg"));
        // Every sample keeps its text when made transparent.
        for tpl in TEMPLATES {
            let (svg, _) = to_svg(tpl.2, &look("auto", "")).unwrap();
            assert_eq!(texts(&transparent_svg(&svg)), texts(&svg), "{}", tpl.0);
        }
    }

    /// The layout as it is drawn.
    fn laid_out(code: &str) -> mermaid_rs_renderer::Layout {
        let opts = options(code, &look("auto", ""));
        let graph = mermaid_rs_renderer::parse_mermaid(&prepare(code)).unwrap().graph;
        let mut l = mermaid_rs_renderer::compute_layout(&graph, &opts.theme, &opts.layout);
        tidy(&mut l, &graph, &opts, false);
        l
    }

    /// Edges are level or upright, run through no box, and carry their labels on the line.
    fn check_edges(l: &mermaid_rs_renderer::Layout, what: &str) {
        let boxes = obstacles(l);
        let mut labels: Vec<egui::Rect> = vec![];
        for e in &l.edges {
            for w in e.points.windows(2) {
                assert!((w[0].0 - w[1].0).abs() < 0.1 || (w[0].1 - w[1].1).abs() < 0.1, "{what}: {} -> {} is slanted", e.from, e.to);
                for (id, r) in &boxes {
                    assert!(!seg_hits(w[0], w[1], r.shrink(1.0)), "{what}: {} -> {} runs through {id}", e.from, e.to);
                }
            }
            let (Some(t), Some(a)) = (&e.label, e.label_anchor) else { continue };
            assert!(e.points.windows(2).any(|w| a.0 >= w[0].0.min(w[1].0) - 0.1 && a.0 <= w[0].0.max(w[1].0) + 0.1 && a.1 >= w[0].1.min(w[1].1) - 0.1 && a.1 <= w[0].1.max(w[1].1) + 0.1), "{what}: the label of {} -> {} is off its line", e.from, e.to);
            let r = bx(a.0 - t.width / 2.0, a.1 - t.height / 2.0, t.width, t.height);
            assert!(!labels.iter().any(|o| boxes_meet(*o, r)), "{what}: two labels overlap");
            labels.push(r);
        }
    }

    #[test]
    fn edges_meet_boxes_squarely_with_labels_on_the_line() {
        for name in ["Flowchart", "Class", "State", "ER", "Subgraphs"] {
            let (_, vi, en) = TEMPLATES.iter().find(|x| x.0 == name).unwrap();
            for code in [vi, en] {
                check_edges(&laid_out(code), name);
            }
        }
        // Both answers leave the decision at its right corner.
        let l = laid_out("flowchart LR\n A[In] --> C{Ok?}\n C -->|Yes| D[Go]\n C -->|No| E[Stop]\n");
        check_edges(&l, "decision");
        let c = &l.nodes["C"];
        for e in l.edges.iter().filter(|e| e.from == "C") {
            assert!((e.points[0].0 - (c.x + c.width)).abs() < 1.1 && (e.points[0].1 - (c.y + c.height / 2.0)).abs() < 1.1, "{:?}", e.points[0]);
        }
        // A back edge and its label stay clear of the way forward.
        check_edges(&laid_out("flowchart TD\n A[Start] --> B{Ok?}\n B -->|No| C[Ask]\n C -->|retry| B\n B -->|Yes| D[End]\n"), "back");
    }

    #[test]
    fn layout_pass_takes_odd_diagrams() {
        for code in [
            "flowchart LR\n A\n",
            "flowchart LR\n A --> A\n",
            "flowchart LR\n A --> B\n A --> B\n B --> A\n",
            "flowchart TD\n subgraph G\n  A --> B\n end\n C --> G\n G --> D\n A --> G\n",
            "flowchart BT\n A([x]) --o B((y))\n B --x C[/z/]\n",
            "stateDiagram-v2\n [*] --> A\n state A {\n  [*] --> B\n  B --> [*]\n }\n A --> C: done\n note right of C : hi\n",
            "erDiagram\n A ||--o{ B : \"\"\n",
            "block-beta\n columns 2\n a b:9\n a --> b\n",
            "sankey-beta\nA,B,0\n",
            "sankey-beta\nA,B,10\nB,A,5\n",
            "kanban\n  Todo\n",
        ] {
            // An error is fine, a panic or a page without a size is not.
            if let Ok((svg, _)) = to_svg(code, &look("auto", "")) {
                let v = view_box(&svg).unwrap();
                assert!(v.iter().all(|n| n.is_finite()) && v[2] > 0.0 && v[3] > 0.0, "{code}: {v:?}");
            }
        }
    }

    #[test]
    fn unclosed_check_takes_any_character() {
        // The character before the arrow is three bytes long: this cut closed the app.
        let code = "flowchart LR\n  Máy_chủ-- gọi API(v1) --> DB\n";
        assert_eq!((flow_unclosed(code), quick_fix(code)), (None, None));
        for code in ["flowchart LR\n  ạ-- 🚀(", "flowchart LR\n ế== ả(ộ", "flowchart LR\n 🚀-. é[", "flowchart LR\n A--ế|\"ộ"] {
            let _ = quick_fix(code);
            assert!(std::panic::catch_unwind(|| close_open(code)).is_ok(), "{code}");
        }
    }

    #[test]
    fn quoted_words_may_hold_a_bar() {
        for line in ["subgraph \"A | B\"\n A --> B\n end", "A -- \"a | b\" --> C", "A@{ shape: rect, label: \"a | b\" }", "A -->|\"a | b\"| C", "A -- \"x (y\" --> C"] {
            let code = format!("flowchart LR\n {line}\n");
            assert_eq!((flow_unclosed(&code), quick_fix(&code)), (None, None), "{line}");
        }
        assert_eq!(quick_fix("flowchart LR\n A -->|a B\n").map(|x| x.0), Some("|"));
        assert_eq!((find_unquoted("a \"|\" |", '|'), find_unquoted("\"a | b", '|')), (Some(6), Some(3)));
    }

    #[test]
    fn a_node_that_points_at_itself_renders() {
        for code in ["flowchart LR\n A --> A\n", "flowchart TD\n A --> B\n C --> C\n", "stateDiagram-v2\n A --> A\n"] {
            assert!(to_svg(code, &look("auto", "")).is_ok(), "{code}");
        }
    }

    #[test]
    fn ai_answers_stay_with_the_text_that_was_sent() {
        let a = (Some(PathBuf::from("a.mmd")), "x".to_string());
        assert!(answer_fits(true, &a, Some(std::path::Path::new("a.mmd")), "x"));
        assert!(!answer_fits(true, &a, Some(std::path::Path::new("b.mmd")), "x"));
        assert!(!answer_fits(true, &a, Some(std::path::Path::new("a.mmd")), "x typed"));
        assert!(!answer_fits(true, &a, None, "x") && !answer_fits(false, &a, Some(std::path::Path::new("a.mmd")), "x"));
    }

    #[test]
    fn width_fit_shows_a_tall_diagram_from_its_top() {
        let view = egui::Rect::from_min_size(egui::pos2(100.0, 50.0), egui::vec2(480.0, 600.0));
        let base = view.center() - egui::vec2(0.0, 16.0);
        // 800 wide in 400: half size, its top 30 px under the pane's.
        let (z, pan) = width_fit(egui::vec2(800.0, 4000.0), view, base, false);
        assert!((z - 0.5).abs() < 1e-4 && (base.y + pan.y - 4000.0 * z / 2.0 - 80.0).abs() < 0.1, "{z} {pan:?}");
        // One that fits stays in the middle, and small ones are not blown up.
        assert_eq!(width_fit(egui::vec2(200.0, 100.0), view, base, false), (1.0, egui::Vec2::ZERO));
    }

    #[test]
    fn labels_make_way_for_the_line_beside_them() {
        let mut l = laid_out("stateDiagram-v2\n A --> B: gửi duyệt\n B --> A: trả lại\n");
        part_labels(&mut l);
        let a: Vec<egui::Rect> = l.edges.iter().map(|e| { let (t, a) = (e.label.as_ref().unwrap(), e.label_anchor.unwrap()); bx(a.0 - t.width / 2.0, a.1 - t.height / 2.0, t.width, t.height) }).collect();
        for (i, r) in a.iter().enumerate() {
            assert!(!l.edges[1 - i].points.windows(2).any(|w| seg_hits(w[0], w[1], *r)), "{i} covers the other line");
        }
    }

    #[test]
    fn packets_are_rows_of_bits() {
        let f = packet_fields("packet-beta\n title X\n 0-15: \"Cổng nguồn\"\n +16: \"Đích\"\n 32: \"U\"\n").unwrap();
        assert_eq!(f, vec![(0, 15, "Cổng nguồn".to_string()), (16, 31, "Đích".to_string()), (32, 32, "U".to_string())]);
        for bad in ["packet", "packet\n 5-2: \"a\"", "packet\n 0-7: \"a\"\n 3-9: \"b\"", "packet\n +0: \"a\"", "packet\n 0-99999999999: \"a\""] {
            assert!(packet_fields(bad).is_none(), "{bad}");
        }
        // 40 bits in one field: a box in each of two rows.
        let (svg, _) = to_svg("packet-beta\n 0-39: \"Dữ liệu\"\n", &look("auto", "")).unwrap();
        assert_eq!(svg.matches("Dữ liệu").count(), 2);
    }

    #[test]
    fn radar_keeps_its_own_scale() {
        // 5 of 10 is half way out: 150 of the ring's 300.
        let (svg, _) = to_svg("radar-beta\n axis a[\"A\"], b[\"B\"], c[\"C\"]\n curve x[\"X\"]{5, 5, 5}\n max 10\n", &look("auto", "")).unwrap();
        assert!(svg.contains("-150.000 L") && !svg.contains("hsl("), "{svg}");
        // Without max the highest value is on the ring.
        let (svg, _) = to_svg("radar-beta\n axis a[\"A\"], b[\"B\"], c[\"C\"]\n curve x[\"X\"]{5, 5, 5}\n", &look("auto", "")).unwrap();
        assert!(svg.contains("-300.000 L"), "{svg}");
    }

    #[test]
    fn a_time_zone_in_the_axis_format_is_no_panic() {
        assert!(to_svg("gantt\n dateFormat YYYY-MM-DD\n axisFormat %d %Z\n section A\n X: a, 2026-01-01, 5d\n", &look("auto", "")).is_ok());
        for f in ["%z", "%+", "%Q", "%"] {
            assert!(to_svg(&format!("gantt\n dateFormat YYYY-MM-DD\n axisFormat {f}\n section A\n X: a, 2026-01-01, 5d\n"), &look("auto", "")).is_ok(), "{f}");
        }
    }

    #[test]
    fn words_read_on_a_box_with_its_own_fill() {
        let mut s = mermaid_rs_renderer::ir::NodeStyle { fill: Some("#e8f5e9".into()), ..Default::default() };
        readable_words(&mut s, "#e0dfdf");
        assert_eq!(s.text_color.as_deref(), Some("#111827"));
        // Dark words already read there, and a colour given stays.
        let mut s = mermaid_rs_renderer::ir::NodeStyle { fill: Some("#e8f5e9".into()), ..Default::default() };
        readable_words(&mut s, "#0F172A");
        assert_eq!(s.text_color, None);
        let mut s = mermaid_rs_renderer::ir::NodeStyle { fill: Some("#ffffff".into()), text_color: Some("#eeeeee".into()), ..Default::default() };
        readable_words(&mut s, "#e0dfdf");
        assert_eq!(s.text_color.as_deref(), Some("#eeeeee"));
    }

    #[test]
    fn er_marks_point_at_their_boxes() {
        let (svg, _) = to_svg("erDiagram\n A ||--o{ B : \"ordered in\"\n", &look("auto", "")).unwrap();
        assert_eq!(svg.matches("class=\"er-end\"").count(), 2);
        assert!(texts(&svg).contains("ordered in") && !svg.contains("&quot;ordered"));
    }

    #[test]
    fn sankey_boxes_and_names_have_room() {
        let l = laid_out("sankey-beta\nA,B,400\nA,C,600\nB,D,250\nB,E,150\n");
        let mermaid_rs_renderer::layout::DiagramData::Sankey(s) = &l.diagram else { panic!() };
        for a in &s.nodes {
            for b in s.nodes.iter().filter(|b| b.rank == a.rank && b.id > a.id) {
                assert!(((a.y + a.height / 2.0) - (b.y + b.height / 2.0)).abs() >= 36.0 && !boxes_meet(bx(a.x, a.y, a.width, a.height), bx(b.x, b.y, b.width, b.height)), "{} {}", a.id, b.id);
            }
            assert!(a.y >= 0.0 && a.y + a.height <= s.height);
        }
    }

    #[test]
    fn blocks_fill_their_cells() {
        let l = laid_out("block-beta\n columns 3\n a[\"Wide block\"] b c\n d:2 e\n");
        let n = |id: &str| &l.nodes[id];
        assert!((n("a").x - n("d").x).abs() < 0.1 && (n("b").x + n("b").width - n("d").x - n("d").width).abs() < 0.1);
        assert!((n("c").x - n("e").x).abs() < 0.1 && (n("c").width - n("e").width).abs() < 0.1);
    }

    #[test]
    fn pie_titles_sit_above_the_circle() {
        assert_eq!(pie_title("pie showData title Bánh mì\n \"A\" : 1").as_deref(), Some("Bánh mì"));
        assert_eq!(pie_title("pie\n  title Tuần này\n \"A\" : 1").as_deref(), Some("Tuần này"));
        assert_eq!(pie_title("pie\n \"A title B\" : 1"), None);
        let (svg, _) = to_svg("pie title Bánh\n \"A\" : 1\n \"B\" : 2\n", &look("auto", "")).unwrap();
        assert_eq!(svg.matches("Bánh").count(), 1);
    }

    #[test]
    fn direction_flips() {
        let f = |s: &str| flip_direction(s);
        assert_eq!(f("flowchart LR\n A-->B").as_deref(), Some("flowchart TD\n A-->B"));
        assert_eq!(f("%% é\r\ngraph tb;\r\n A").as_deref(), Some("%% é\r\ngraph LR;\r\n A"));
        assert_eq!(f("flowchart\n A").as_deref(), Some("flowchart LR\n A"));
        assert_eq!(f("flowchart BT").as_deref(), Some("flowchart RL"));
        assert_eq!(f("pie\n \"a\": 1"), None);
        assert_eq!(f(""), None);
    }

    #[test]
    fn zoom_keeps_the_point_under_the_cursor() {
        let (base, pan) = (egui::pos2(400.0, 300.0), egui::vec2(30.0, -20.0));
        let at = egui::pos2(520.0, 260.0);
        let (z0, z1) = (0.8, 2.0);
        // The diagram point under `at` before and after.
        let d0 = (at - (base + pan)) / z0;
        let pan1 = zoom_pan(pan, base, z0, z1, at);
        let d1 = (at - (base + pan1)) / z1;
        assert!((d0 - d1).length() < 1e-3, "{d0:?} {d1:?}");
        // Zooming at the center scales the pan.
        assert!((zoom_pan(pan, base, 1.0, 2.0, base) - pan * 2.0).length() < 1e-4);
        assert_eq!(zoom_pan(pan, base, 0.0, 2.0, at), pan);
    }

    #[test]
    fn completion_offers_by_type() {
        let labels = |r: Option<Vec<(usize, &'static Comp)>>| r.unwrap_or_default().iter().map(|x| x.1 .0).collect::<Vec<_>>();
        // The type line offers the types.
        assert!(labels(completions("fl", 2, false)).contains(&"flowchart LR"));
        assert!(labels(completions("", 0, true)).contains(&"sequenceDiagram"));
        // Keywords of the type; one letter or a full keyword alone does not open the list.
        let code = "flowchart LR\n    sub";
        let r = completions(code, code.chars().count(), false).unwrap();
        assert_eq!(r[0].1 .0, "subgraph");
        assert_eq!(r[0].0, code.chars().count() - 3);
        assert!(completions("flowchart LR\n    s", 18, false).is_none());
        assert!(completions("flowchart LR\n    end", 20, false).is_none());
        assert!(completions("flowchart LR\n    A --> B", 24, false).is_none());
        // Ctrl+Space after an id: the shapes, put after it; after "A --" the arrows that go on.
        let code = "flowchart LR\n    A";
        let n = code.chars().count();
        let r = completions(code, n, true).unwrap();
        assert!(r.iter().any(|x| x.1 .0 == "[(…)]" && x.0 == n));
        let code = "flowchart LR\n    A --";
        let n = code.chars().count();
        let r = completions(code, n, true).unwrap();
        assert!(r.iter().all(|x| x.1 .2 == G_ARROW && x.0 == n - 2), "{:?}", r.iter().map(|x| x.1 .0).collect::<Vec<_>>());
        // Each type has its own words.
        assert!(labels(completions("sequenceDiagram\n    par", 23, true)).contains(&"participant"));
        assert!(labels(completions("gantt\n    date", 14, false)).contains(&"dateFormat"));
        assert!(!labels(completions("gantt\n    sub", 13, true)).contains(&"subgraph"));
        // Directives everywhere.
        assert!(labels(completions("pie\n    acc", 11, false)).contains(&"accTitle"));
        // Every type has a table, and every insert has at most one well-formed placeholder.
        for (k, _, _) in KINDS {
            let kind = kind_of(k).map(|x| x.0);
            if kind != Some("ZenUML") {
                assert!(comp_table(kind).len() > C_COMMON.len(), "{k}");
            }
        }
        for c in C_HEAD.iter().chain(C_COMMON).chain(C_FLOW).chain(C_SEQ).chain(C_CLASS).chain(C_STATE).chain(C_ER).chain(C_GANTT).chain(C_PIE).chain(C_MIND).chain(C_GIT).chain(C_TIMELINE).chain(C_JOURNEY).chain(C_QUAD).chain(C_XY).chain(C_SANKEY).chain(C_BLOCK).chain(C_PACKET).chain(C_KANBAN).chain(C_ARCH).chain(C_RADAR).chain(C_TREEMAP).chain(C_REQ).chain(C_C4) {
            let ins = if c.1.is_empty() { c.0 } else { c.1 };
            assert!(ins.matches("${").count() <= 1, "{ins}");
            let (out, a, b) = expand("", 0, 0, ins);
            assert!(!out.contains("${") && a <= b && b <= out.chars().count(), "{ins}");
        }
    }

    #[test]
    fn completion_inserts_with_indent_and_placeholder() {
        let code = "flowchart LR\n    sub";
        let n = code.chars().count();
        let (out, a, b) = expand(code, n - 3, n, "subgraph ${Title}\n    \nend");
        assert_eq!(out, "flowchart LR\n    subgraph Title\n        \n    end");
        let chars: Vec<char> = out.chars().collect();
        assert_eq!(chars[a..b].iter().collect::<String>(), "Title");
        // An insert at the cursor keeps the text after it; no placeholder puts the cursor after.
        let (out, a, b) = expand("A B", 1, 1, "[${Text}]");
        assert_eq!(out, "A[Text] B");
        assert_eq!((a, b), (2, 6));
        let (out, a, b) = expand("A ", 2, 2, "--> ");
        assert_eq!((out.as_str(), a, b), ("A --> ", 6, 6));
        // Accepted snippets render.
        let (out, ..) = expand("flowchart LR\n    sub", 17, 20, C_FLOW[0].1);
        let out = out.replace("\n        \n", "\n        X --> Y\n");
        to_svg(&out, &look("auto", "")).unwrap_or_else(|e| panic!("{out}: {e}"));
    }

    #[test]
    fn error_positions_have_columns() {
        assert_eq!(error_pos("unexpected token '-->' at 3:5; expected node"), Some((3, Some(5))));
        assert_eq!(error_pos("invalid directive 'x' at 2:1: bad"), Some((2, Some(1))));
        assert_eq!(error_pos("unclosed subgraph opened at line 7"), Some((7, None)));
        assert_eq!(error_pos("line 4: invalid flowchart edge syntax: A -"), Some((4, None)));
        assert_eq!(error_pos("Line 9, column 12: oops"), Some((9, Some(12))));
        assert_eq!(error_pos("no place here"), None);
    }

    #[test]
    fn line_and_column_to_index() {
        let s = "ab\nđêf\n\nxyz";
        assert_eq!(line_col_index(s, 0, 1), 0);
        assert_eq!(line_col_index(s, 1, 2), 4);
        // Past the end of the line: its end, not the next line.
        assert_eq!(line_col_index(s, 1, 99), 6);
        assert_eq!(line_col_index(s, 2, 1), 7);
        assert_eq!(line_col_index(s, 3, 3), 10);
    }

    #[test]
    fn go_to_line_reads_line_and_column() {
        assert_eq!(parse_goto("12", 20), Some((11, 1)));
        assert_eq!(parse_goto(" 3:5 ", 20), Some((2, 5)));
        assert_eq!(parse_goto("3, 0", 20), Some((2, 1)));
        // Past the end: the last line; 0 is the first.
        assert_eq!(parse_goto("99", 20), Some((19, 1)));
        assert_eq!(parse_goto("0", 20), Some((0, 1)));
        for bad in ["", "abc", "3:", "-1", "3:x", "1:2:3", "99999999999999999999999"] {
            assert_eq!(parse_goto(bad, 20), None, "{bad}");
        }
        assert_eq!(parse_goto("5", 0), None);
    }

    #[test]
    fn recent_files_are_unique_newest_first_and_capped() {
        let mut v = vec![];
        for i in 0..15 {
            push_recent(&mut v, PathBuf::from(format!("f{i}.mmd")));
        }
        assert_eq!(v.len(), RECENT_MAX);
        assert_eq!(v[0], PathBuf::from("f14.mmd"));
        push_recent(&mut v, PathBuf::from("f10.mmd"));
        assert_eq!(v[0], PathBuf::from("f10.mmd"));
        assert_eq!(v.iter().filter(|p| **p == PathBuf::from("f10.mmd")).count(), 1);
        assert_eq!(v.len(), RECENT_MAX);
    }

    #[test]
    fn saved_state_reads_old_files() {
        // A file from before the layout and recent list still loads.
        let s: Saved = serde_json::from_str(r#"{"code":"pie","path":null,"split":0.5}"#).unwrap();
        assert!(!s.stacked && s.recent.is_empty() && s.split_v.is_none());
    }

    #[test]
    fn template_filter() {
        assert_eq!(template_matches("").len(), TEMPLATES.len());
        let names = |q: &str| template_matches(q).into_iter().map(|i| TEMPLATES[i].0).collect::<Vec<_>>();
        assert_eq!(names("seq"), ["Sequence"]);
        assert!(names("GITGRAPH").contains(&"Git graph"));
        // By the diagram keyword too.
        assert!(names("stateDiagram").contains(&"State"));
        assert!(names("zzz").is_empty());
    }

    #[test]
    fn find_and_replace() {
        let s = "A --> b\nđ --> a\nA";
        assert_eq!(find_ranges(s, "a", false), [(0, 1), (14, 15), (16, 17)]);
        assert_eq!(find_ranges(s, "a", true), [(14, 15)]);
        assert_eq!(find_ranges(s, "-->", false), [(2, 5), (10, 13)]);
        assert!(find_ranges(s, "", false).is_empty());
        // Regex characters are plain text.
        assert_eq!(find_ranges("a.b axb", ".", false), [(1, 2)]);
        assert_eq!(replace_range("đêf", 1, 2, "XY"), "đXYf");
        assert_eq!(replace_range("ab", 2, 2, "c"), "abc");
        assert_eq!(replace_every(s, "a", "Z", false), ("Z --> b\nđ --> Z\nZ".to_string(), 3));
        assert_eq!(replace_every("x", "x", "$0", true), ("$0".to_string(), 1));
        assert_eq!(replace_every("x", "", "y", true), ("x".to_string(), 0));
        assert_eq!(find_step(0, 3, true), 2);
        assert_eq!(find_step(2, 3, false), 0);
        assert_eq!(find_step(0, 0, false), 0);
        // Replacing "a" by "aa" moves on past the new text.
        let r = find_ranges("aa a", "a", false);
        assert_eq!(next_after(&r, 0 + 2), 2);
        assert_eq!(next_after(&r, 9), 0);
    }

    #[test]
    fn layouts_split_the_area() {
        let avail = egui::Rect::from_min_size(egui::pos2(0.0, 40.0), egui::vec2(1000.0, 600.0));
        let (ed, sp, pv) = split_rects(avail, false, 0.4, false);
        assert_eq!(ed.width(), 400.0);
        assert_eq!(ed.height(), 600.0);
        assert!(sp.contains(egui::pos2(400.0, 300.0)));
        assert_eq!(pv.min.x, 401.0);
        assert_eq!(pv.max, avail.max);
        let (ed, sp, pv) = split_rects(avail, true, 0.5, false);
        assert_eq!((ed.width(), ed.height()), (1000.0, 300.0));
        assert!(sp.contains(egui::pos2(500.0, 340.0)));
        assert_eq!(pv.min, egui::pos2(0.0, 341.0));
        let (ed, _, pv) = split_rects(avail, true, 0.5, true);
        assert_eq!(ed.width(), 0.0);
        assert_eq!(pv, avail);
    }

    #[test]
    fn lazy_write_keeps_only_the_newest() {
        let w = LazyWrite::new();
        let mut out: Vec<String> = Vec::new();
        // Three edits before the flush: one worker, one write of the last text.
        assert!(w.put("a".into()));
        assert!(!w.put("b".into()));
        assert!(!w.put("c".into()));
        assert!(w.flush(|t| out.push(t.to_string())));
        assert!(!w.flush(|t| out.push(t.to_string())));
        // Exit writes now and drops the older pending text.
        assert!(w.put("d".into()));
        w.now("e", |t| out.push(t.to_string()));
        assert!(!w.flush(|t| out.push(t.to_string())));
        assert_eq!(out, vec!["c", "e"]);
        // After a flush the next edit starts a new worker.
        assert!(w.put("f".into()));
    }

    fn labels(code: &str) -> Vec<(usize, usize, String, &'static str)> {
        outline(code).into_iter().map(|x| (x.line, x.depth, x.label, x.tag)).collect()
    }

    #[test]
    fn outline_lists_flowchart_nodes_and_groups() {
        let o = labels(TEMPLATES[0].2);
        let names: Vec<&str> = o.iter().map(|x| x.2.as_str()).collect();
        assert_eq!(names, ["User", "API Gateway", "Signed in?", "Service", "Login page", "Database"]);
        assert!(o.iter().all(|x| x.3 == O_NODE));
        // Edge labels and arrow heads are not nodes; a later label replaces a bare id.
        let o = labels("flowchart TB\n    UI -- WebSocket --> API\n    A --o B\n    subgraph S[Server]\n      API[Axum API]\n    end\n");
        let names: Vec<(&str, usize)> = o.iter().map(|x| (x.2.as_str(), x.1)).collect();
        assert_eq!(names, [("UI", 0), ("Axum API", 0), ("A", 0), ("B", 0), ("Server", 0)]);
        assert_eq!(o[1].0, 4);
        assert_eq!(o[4].3, O_GROUP);
        assert!(outline("").is_empty());
        assert!(outline("%% only a comment\n").is_empty());
    }

    #[test]
    fn outline_lists_other_types() {
        let seq = labels(TEMPLATES[1].2);
        assert_eq!(seq.iter().map(|x| x.2.as_str()).collect::<Vec<_>>(), ["User", "Web", "API", "DB"]);
        assert!(seq.iter().all(|x| x.3 == O_PART));
        // Participants used without being declared count too, once.
        let o = labels("sequenceDiagram\n    A->>B: hi\n    loop Every day\n      B-->>A: ok\n    end\n");
        assert_eq!(o.iter().map(|x| (x.2.as_str(), x.1)).collect::<Vec<_>>(), [("A", 0), ("B", 0), ("loop Every day", 0)]);
        let cls = labels(TEMPLATES[2].2);
        assert_eq!(cls.iter().map(|x| x.2.as_str()).collect::<Vec<_>>(), ["Order", "OrderItem", "Customer"]);
        let st = labels(TEMPLATES[3].2);
        assert_eq!(st.iter().map(|x| x.2.as_str()).collect::<Vec<_>>(), ["Draft", "Review", "Approved", "Merged"]);
        let er = labels(TEMPLATES[4].2);
        assert_eq!(er.iter().map(|x| x.2.as_str()).collect::<Vec<_>>(), ["CUSTOMER", "ORDER", "ORDER_ITEM", "PRODUCT"]);
        let gantt = labels(TEMPLATES[5].2);
        assert_eq!(gantt[0], (1, 0, "Release plan".to_string(), O_TITLE));
        assert_eq!(gantt[2], (4, 1, "Design".to_string(), O_ITEM));
        assert_eq!(gantt.iter().filter(|x| x.3 == O_SECTION).count(), 3);
        let mind = labels(TEMPLATES[7].2);
        assert_eq!(mind[0], (1, 0, "DevSuite".to_string(), O_GROUP));
        assert_eq!(mind[2], (3, 2, "MySQL".to_string(), O_NODE));
        let git = labels(TEMPLATES[8].2);
        assert_eq!(git.iter().map(|x| x.2.as_str()).collect::<Vec<_>>(), ["main", "feature"]);
        let c4 = labels(TEMPLATES[13].2);
        assert_eq!(c4.iter().map(|x| x.2.as_str()).collect::<Vec<_>>(), ["Customer", "Web shop", "Payment gateway"]);
        let quad = labels(TEMPLATES[15].2);
        assert!(quad.iter().any(|x| x.2 == "Dark mode" && x.3 == O_ITEM));
        // Every sample gives something to jump to, in both languages.
        for tpl in TEMPLATES {
            for code in [tpl.1, tpl.2] {
                let o = outline(code);
                assert!(!o.is_empty(), "{}: empty outline", tpl.0);
                let n = code.lines().count();
                assert!(o.iter().all(|x| x.line < n), "{}: line out of range", tpl.0);
            }
        }
    }

    #[test]
    fn outline_filter_matches_label_and_tag() {
        let o = outline(TEMPLATES[0].2);
        assert_eq!(outline_filter(&o, "").len(), o.len());
        assert_eq!(outline_filter(&o, "  dATA ").iter().map(|x| x.label.as_str()).collect::<Vec<_>>(), ["Database"]);
        assert!(outline_filter(&o, "zzz").is_empty());
    }

    #[test]
    fn insert_line_puts_snippets_on_their_own_line() {
        // After the cursor's line, with its indentation, the placeholder selected.
        let code = "flowchart LR\n    A --> B\n";
        let (s, a, b) = insert_line(code, Some(15), "${A} --> B");
        assert_eq!(s, "flowchart LR\n    A --> B\n    A --> B\n");
        assert_eq!((a, b), (29, 30));
        // On the header line: one level in.
        let (s, ..) = insert_line("flowchart LR", Some(3), "${id}[Text]");
        assert_eq!(s, "flowchart LR\n    id[Text]");
        // A blank line is used as it is, indented like the line above.
        let (s, a, _) = insert_line("sequenceDiagram\n  A->>B: x\n\n", Some(27), "participant ${C}");
        assert_eq!(s, "sequenceDiagram\n  A->>B: x\n  participant C\n");
        assert_eq!(a, 41);
        // The cursor at the very end (after the last newline) fills that empty line.
        let (s, ..) = insert_line("pie\n    \"A\" : 1\n", Some(17), "\"${B}\" : 10");
        assert_eq!(s, "pie\n    \"A\" : 1\n    \"B\" : 10");
        // No cursor: at the end. Under an opening line: one level deeper, multi-line kept aligned.
        let (s, ..) = insert_line("sequenceDiagram\n    loop L", None, "alt ${x}\n    \nend");
        assert_eq!(s, "sequenceDiagram\n    loop L\n        alt x\n            \n        end");
        // Sankey lines are not indented.
        let (s, ..) = insert_line("sankey-beta", None, "${Source},Target,10");
        assert_eq!(s, "sankey-beta\nSource,Target,10");
    }

    #[test]
    fn palette_offers_line_snippets_by_type() {
        let flow: Vec<&str> = palette_items(Some("Flowchart")).iter().map(|x| x.0).collect();
        assert_eq!(flow[0], "Nút");
        assert!(flow.contains(&"subgraph") && flow.contains(&"classDef"));
        // Inline pieces (shapes, arrows) are not lines.
        assert!(!flow.contains(&"-->") && !flow.contains(&"[…]"));
        let seq: Vec<&str> = palette_items(Some("Sequence")).iter().map(|x| x.0).collect();
        assert!(seq.contains(&"participant") && seq.contains(&"loop") && seq.contains(&"Tin nhắn"));
        assert_eq!(seq.iter().filter(|x| **x == "participant").count(), 1);
        let gantt: Vec<&str> = palette_items(Some("Gantt")).iter().map(|x| x.0).collect();
        assert!(!gantt.contains(&"done") && !gantt.contains(&"after"));
        // No type yet: the type lines.
        assert!(palette_items(None).iter().any(|x| x.0 == "sequenceDiagram"));
        // Every type has something to insert, and every snippet inserts cleanly.
        for (_, name, _) in KINDS {
            let items = palette_items(Some(name));
            assert!(!items.is_empty(), "{name}");
            for (_, text) in items {
                let (s, a, b) = insert_line("x\n", Some(0), text);
                assert!(!s.contains("${") && a <= b && b <= s.chars().count(), "{name}: {text}");
            }
        }
    }

    #[test]
    fn cli_is_found_only_on_absolute_path_entries() {
        let (abs, other) = if cfg!(windows) { ("C:\\tools", "C:\\bin") } else { ("/opt/tools", "/usr/bin") };
        let sep = if cfg!(windows) { ";" } else { ":" };
        let have = |f: &std::path::Path| {
            let s = f.to_string_lossy().replace('\\', "/");
            // A planted script in the working dir ("." and "" entries) and the real one.
            s.starts_with("./") || s.starts_with("claude") || s.ends_with("tools/claude.cmd") || s.ends_with("tools/claude")
        };
        let path = std::ffi::OsString::from(format!(".{sep}{sep}relative{sep}{other}{sep}{abs}"));
        let found = find_on_path("claude", &path, have).expect("found");
        assert!(found.is_absolute() && found.starts_with(abs), "{found:?}");
        if cfg!(windows) {
            assert_eq!(found.extension().and_then(|e| e.to_str()), Some("cmd"));
        }
        assert_eq!(find_on_path("claude", std::ffi::OsStr::new(&format!(".{sep}relative")), |_| true), None);
        assert_eq!(find_on_path("claude", std::ffi::OsStr::new(""), |_| true), None);
    }

    #[test]
    fn private_run_dir_is_new_and_empty() {
        let a = private_run_dir().unwrap();
        let b = private_run_dir().unwrap();
        assert_ne!(a, b);
        assert!(a.is_dir() && std::fs::read_dir(&a).unwrap().next().is_none());
        assert_ne!(a, std::env::temp_dir());
        let _ = std::fs::remove_dir(&a);
        let _ = std::fs::remove_dir(&b);
    }

    #[test]
    fn minimap_math() {
        assert_eq!(minimap_size(egui::vec2(400.0, 100.0), egui::vec2(180.0, 120.0)), egui::vec2(180.0, 45.0));
        assert!((minimap_size(egui::vec2(100.0, 400.0), egui::vec2(180.0, 120.0)) - egui::vec2(30.0, 120.0)).length() < 1e-3);
        assert_eq!(minimap_size(egui::Vec2::ZERO, egui::vec2(180.0, 120.0)), egui::Vec2::ZERO);
        // A 200×100 diagram at 2× drawn from (0,0); the view shows its middle.
        let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(400.0, 200.0));
        let view = egui::Rect::from_min_size(egui::pos2(100.0, 50.0), egui::vec2(200.0, 100.0));
        assert_eq!(visible_part(view, rect, 2.0), Some(egui::Rect::from_min_max(egui::pos2(50.0, 25.0), egui::pos2(150.0, 75.0))));
        assert_eq!(visible_part(egui::Rect::from_min_size(egui::pos2(500.0, 0.0), egui::vec2(10.0, 10.0)), rect, 2.0), None);
        // Showing a point puts it at the center.
        let (natural, zoom, base, center) = (egui::vec2(200.0, 100.0), 2.0, egui::pos2(300.0, 200.0), egui::pos2(300.0, 216.0));
        for pt in [egui::pos2(0.0, 0.0), egui::pos2(150.0, 20.0), egui::pos2(100.0, 50.0)] {
            let pan = pan_to_show(pt, natural, zoom, base, center);
            let r = egui::Rect::from_center_size(base + pan, natural * zoom);
            let at = r.min + pt.to_vec2() * zoom;
            assert!((at - center).length() < 1e-3, "{pt:?}");
        }
    }

    #[test]
    fn hex_and_loose_json_take_odd_input() {
        assert_eq!(hex("#abc"), Some([0xaa, 0xbb, 0xcc, 255]));
        assert_eq!(hex("#1a2b3c"), Some([0x1a, 0x2b, 0x3c, 255]));
        // Three bytes that are not three chars must not panic on a char boundary.
        assert_eq!(hex("é1"), None);
        assert_eq!(hex("#éa"), None);
        assert_eq!(hex("#1é"), None);
        assert_eq!(hex("#ééé"), None);
        assert_eq!(hex("zzz"), None);
        assert_eq!(loose_json("{theme: 'dark'}").and_then(|v| v["theme"].as_str().map(str::to_string)).as_deref(), Some("dark"));
        assert!(loose_json("{theme: ").is_none());
    }

    #[test]
    fn disk_change_is_only_seen_when_both_times_are_known() {
        let a = std::time::UNIX_EPOCH + Duration::from_secs(100);
        let b = std::time::UNIX_EPOCH + Duration::from_secs(200);
        assert!(!changed_on_disk(Some(a), Some(a)));
        assert!(changed_on_disk(Some(a), Some(b)));
        assert!(!changed_on_disk(None, Some(b)));
        assert!(!changed_on_disk(Some(a), None));
    }

    #[test]
    fn zoom_steps_stay_in_range() {
        assert!((zoom_step(1.0, true) - 1.2).abs() < 1e-6);
        assert!((zoom_step(1.2, false) - 1.0).abs() < 1e-6);
        assert_eq!(zoom_step(ZOOM_MAX, true), ZOOM_MAX);
        assert_eq!(zoom_step(ZOOM_MIN, false), ZOOM_MIN);
    }

    #[test]
    fn broken_saved_files_are_kept_aside() {
        let dir = std::env::temp_dir().join(format!("mm-load-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos())));
        std::fs::create_dir_all(&dir).unwrap();
        // Missing and blank: the default, nothing copied, free to write.
        let k: crate::theme::Kept<Vec<Snap>> = load_json(&dir.join("none.json"), true);
        assert!(k.value.is_empty() && k.copy.is_none() && !k.blocked && k.problem.is_none());
        std::fs::write(dir.join("blank.json"), "  \n").unwrap();
        let k: crate::theme::Kept<Vec<Snap>> = load_json(&dir.join("blank.json"), true);
        assert!(k.value.is_empty() && k.copy.is_none() && !k.blocked);
        // Good, with and without a BOM.
        std::fs::write(dir.join("ok.json"), "\u{feff}[{\"at\":1,\"code\":\"pie\"}]").unwrap();
        let k: crate::theme::Kept<Vec<Snap>> = load_json(&dir.join("ok.json"), true);
        assert_eq!((k.value.len(), k.copy, k.blocked), (1, None, false));
        std::fs::write(dir.join("ok2.json"), "[{\"at\":1,\"code\":\"pie\"}]").unwrap();
        let k: crate::theme::Kept<Vec<Snap>> = load_json(&dir.join("ok2.json"), true);
        assert_eq!((k.value.len(), k.blocked), (1, false));
        // Cannot be read (a folder in its place): blocked, nothing copied, with a reason.
        std::fs::create_dir_all(dir.join("locked.json")).unwrap();
        let k: crate::theme::Kept<Vec<Snap>> = load_json(&dir.join("locked.json"), true);
        assert!(k.value.is_empty() && k.blocked && k.copy.is_none() && k.problem.is_some());
        // Broken: blocked, and copied aside with its bytes unless backups are off.
        std::fs::write(dir.join("bad.json"), "[{\"at\":1,\"code\":\"pi").unwrap();
        let k: crate::theme::Kept<Vec<Snap>> = load_json(&dir.join("bad.json"), false);
        assert!(k.value.is_empty() && k.copy.is_none() && k.blocked);
        let k: crate::theme::Kept<Vec<Snap>> = load_json(&dir.join("bad.json"), true);
        assert!(k.value.is_empty() && k.blocked && k.problem.is_some());
        let bak = k.copy.expect("a copy");
        assert!(bak.file_name().unwrap().to_string_lossy().starts_with("bad.json.bad-"));
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), "[{\"at\":1,\"code\":\"pi");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn comment_toggle_skips_blank_lines_and_keeps_the_selection() {
        // The selection ends at the start of "c": that line is left alone.
        assert_eq!(toggle_comment("a\nb\nc\n", 0, 4), Some(("%% a\n%% b\nc\n".to_string(), 3, 10)));
        // And back again, to the same text and selection.
        assert_eq!(toggle_comment("%% a\n%% b\nc\n", 3, 10), Some(("a\nb\nc\n".to_string(), 0, 4)));
        // Blank lines get no marker; the marker goes after the indentation.
        assert_eq!(toggle_comment("a\n\n  b", 0, 6).map(|x| x.0), Some("%% a\n\n  %% b".to_string()));
        assert_eq!(toggle_comment("\n\n", 0, 1), None);
        // Some lines commented, some not: all get one more.
        assert_eq!(toggle_comment("%% a\nb", 0, 6).map(|x| x.0), Some("%% %% a\n%% b".to_string()));
        // Chars, not bytes; a reversed or out-of-range selection is fine.
        assert_eq!(toggle_comment("Người\nb", 2, 2), Some(("%% Người\nb".to_string(), 5, 5)));
        assert_eq!(toggle_comment("ab", 99, 0).map(|x| x.0), Some("%% ab".to_string()));
        assert_eq!(toggle_comment("", 0, 0), None);
    }

    #[test]
    fn lines_move_and_duplicate() {
        assert_eq!(move_lines("a\nb\nc", 2, 2, true), Some(("b\na\nc".to_string(), 0, 0)));
        assert_eq!(move_lines("a\nb\nc", 2, 2, false), Some(("a\nc\nb".to_string(), 4, 4)));
        assert_eq!(move_lines("a\nb", 0, 0, true), None);
        assert_eq!(move_lines("a\nb", 2, 2, false), None);
        // Two lines selected (ending at the start of a third, which stays put).
        assert_eq!(move_lines("a\nb\nc\nd", 2, 6, false), Some(("a\nd\nb\nc".to_string(), 4, 7)));
        assert_eq!(move_lines("a\nb\nc", 2, 4, true), Some(("b\na\nc".to_string(), 0, 2)));
        assert_eq!(move_lines("Ý\nb", 2, 3, true), Some(("b\nÝ".to_string(), 0, 1)));
        assert_eq!(duplicate_lines("a\nb", 0, 1, true), ("a\na\nb".to_string(), 2, 3));
        assert_eq!(duplicate_lines("a\nb", 0, 1, false), ("a\na\nb".to_string(), 0, 1));
        assert_eq!(duplicate_lines("", 0, 0, true), ("\n".to_string(), 1, 1));
    }

    #[test]
    fn start_up_read_decides_unsaved() {
        // Kept text: unsaved when it differs from the file (also after typing back to it).
        assert_eq!(boot_merge("a", "a", false, "a"), (None, false));
        assert_eq!(boot_merge("a", "a", false, "b"), (None, true));
        assert_eq!(boot_merge("a", "b", false, "b"), (None, false));
        // A sample shown for lost text gives way to the file, never counted as unsaved.
        assert_eq!(boot_merge("S", "S", true, "f"), (Some("f".to_string()), false));
        assert_eq!(boot_merge("S", "S", true, " \n"), (None, false));
        // Typed into the sample meanwhile: kept, and it differs from the file.
        assert_eq!(boot_merge("S", "S2", true, "f"), (None, true));
        let dir = std::env::temp_dir().join(format!("mm-boot-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos())));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.mmd"), "pie\n").unwrap();
        assert_eq!(boot_read(&dir.join("a.mmd")).map(|r| r.0), Some("pie\n".to_string()));
        assert!(boot_read(&dir.join("none.mmd")).is_none());
        std::fs::write(dir.join("bin.mmd"), [0xffu8, 0xfe, 0x00]).unwrap();
        assert!(boot_read(&dir.join("bin.mmd")).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn line_commands_keep_crlf_endings() {
        // The last line (no line break) moved up gets one; the line now last loses its \r.
        assert_eq!(move_lines("a\r\nb", 3, 3, true), Some(("b\r\na".to_string(), 0, 0)));
        assert_eq!(move_lines("a\r\nb", 0, 1, false), Some(("b\r\na".to_string(), 3, 4)));
        assert_eq!(move_lines("a\r\nb\r\nc", 0, 0, false), Some(("b\r\na\r\nc".to_string(), 3, 3)));
        // A text ending in a line break keeps it.
        assert_eq!(move_lines("a\r\nb\r\n", 3, 3, true), Some(("b\r\na\r\n".to_string(), 0, 0)));
        assert_eq!(duplicate_lines("a\r\nb", 3, 4, true), ("a\r\nb\r\nb".to_string(), 6, 7));
        assert_eq!(duplicate_lines("a\r\nb", 3, 4, false), ("a\r\nb\r\nb".to_string(), 3, 4));
        // A cursor after the \r of a line that becomes last stays inside the text.
        assert_eq!(move_lines("a\r\nb", 2, 2, false), Some(("b\r\na".to_string(), 4, 4)));
        // LF text: unchanged behaviour, columns kept on non-ASCII lines.
        assert_eq!(move_lines("Ưu\nđiểm", 5, 7, true), Some(("điểm\nƯu".to_string(), 2, 4)));
    }

    #[test]
    fn png_size_follows_the_pixel_cap() {
        assert_eq!(capped_scale(egui::vec2(100.0, 50.0), 2.0), 2.0);
        assert_eq!(capped_scale(egui::vec2(4000.0, 100.0), 4.0), 2.0);
        assert_eq!(capped_scale(egui::vec2(0.0, 0.0), 4.0), 4.0);
        // What the export menu shows is what pixmap draws.
        let (pm, n) = pixmap(r#"<svg xmlns="http://www.w3.org/2000/svg" width="4000" height="100"/>"#, 4.0, None).unwrap();
        assert_eq!((pm.width(), pm.height()), ((n.x * capped_scale(n, 4.0)).ceil() as u32, (n.y * capped_scale(n, 4.0)).ceil() as u32));
        assert_eq!(pm.width(), 8000);
        // A very long picture stays under the cap too: a wider texture is a panic.
        let (pm, _) = pixmap(r#"<svg xmlns="http://www.w3.org/2000/svg" width="700000" height="10"/>"#, 2.0, None).unwrap();
        assert!(pm.width() <= 8001 && pm.height() == 1, "{} x {}", pm.width(), pm.height());
    }

    #[test]
    fn a_config_that_is_no_object_is_ignored() {
        for odd in ["[]", "1", "\"x\"", "true", "null", "{", ""] {
            assert!(config_object(odd).is_none(), "{odd}");
            assert_eq!(live_config(odd, "auto"), serde_json::json!({ "theme": "default" }), "{odd}");
        }
        assert_eq!(live_config("{\"a\": 1}", "dark"), serde_json::json!({ "a": 1, "theme": "dark" }));
        assert_eq!(live_config("{\"theme\": \"base\"}", "dark")["theme"], "base");
    }

    #[test]
    fn a_cut_off_answer_is_an_error() {
        let v = |stop: &str, text: &str| serde_json::json!({ "stop_reason": stop, "content": [{ "type": "text", "text": text }] });
        let whole = "```mermaid\nflowchart LR\n A --> B\n```";
        assert_eq!(api_answer(&v("end_turn", whole)).unwrap(), "flowchart LR\n A --> B\n");
        assert!(api_answer(&v("max_tokens", whole)).is_err());
        assert!(ai_extract("```mermaid\nflowchart LR\n A --> B").is_err());
        // Another block before the text.
        let r = serde_json::json!({ "content": [{ "type": "thinking", "thinking": "hm" }, { "type": "text", "text": whole }] });
        assert_eq!(api_answer(&r).unwrap(), "flowchart LR\n A --> B\n");
        assert_eq!(ai_extract("flowchart LR\n A --> B").unwrap(), "flowchart LR\n A --> B\n");
        assert_eq!(api_answer(&serde_json::json!({ "error": { "message": "no" } })), Err("no".to_string()));
    }

    #[test]
    fn quoted_labels_in_a_row_may_span_lines() {
        let code = "flowchart LR\n    A[\"one\n    two\"] --> B[\"three\n    four\"]\n    B --> C";
        assert_eq!(prepare(code), "flowchart LR\n    A[\"one<br/>two\"] --> B[\"three<br/>four\"]\n\n\n    B --> C");
        assert!(to_svg(code, &look("auto", "")).is_ok());
    }

    const DOC: &str = "# Tài liệu\n\n```mermaid\nflowchart LR\n    A --> B\n```\nGiữa\n```js\nlet a;\n```\n  ~~~mermaid\n  sequenceDiagram\n      X->>Y: chào\n  ~~~\nCuối\n";

    #[test]
    fn markdown_diagrams_are_found() {
        assert_eq!(blocks(DOC), [(2, 5), (10, 13)]);
        assert!(blocks("flowchart LR\n    A --> B\n").is_empty());
        // One block without the word; other code blocks are no diagrams once there is one.
        assert_eq!(blocks("\u{feff}```\npie\n```"), [(0, 2)]);
        assert_eq!(blocks("```js\n1\n```\n```mermaid\r\npie\r\n```"), [(3, 5)]);
        // Never closed: up to the next fence, or the end.
        assert_eq!(blocks("```mermaid\npie\n```mermaid\npie"), [(0, 2), (2, 4)]);
        // An example of Markdown in Markdown counts only when there is nothing else.
        let sample = "x\n````md\n```mermaid\npie\n```\n````\n";
        assert_eq!(blocks(sample), [(2, 4)]);
        assert_eq!(blocks(&format!("{sample}```mermaid\npie\n```")), [(6, 8)]);
    }

    #[test]
    fn each_diagram_is_read_on_its_own() {
        for (n, kind) in [(0, "Flowchart"), (1, "Sequence"), (9, "Sequence")] {
            let v = only_block(DOC, n);
            assert_eq!(kind_of(&v).map(|k| k.0), Some(kind));
            assert_eq!((v.chars().count(), v.lines().count()), (DOC.chars().count(), DOC.lines().count()));
            assert_eq!(merge_block(DOC, n, &v), DOC);
            assert!(to_svg(&v, &look("auto", "")).is_ok());
        }
        assert_eq!(block_text(DOC, 0), "flowchart LR\n    A --> B\n");
        assert_eq!(block_text(DOC, 1), "sequenceDiagram\n    X->>Y: chào\n");
        assert_eq!((only_block("pie", 3).as_ref(), block_text("pie", 3).as_str()), ("pie", "pie"));
    }

    #[test]
    fn writes_go_into_the_right_diagram_only() {
        // An AI answer: the prose and the other diagram stay, the fence's indentation is kept.
        assert_eq!(put_block(DOC, 0, "pie\n    \"A\" : 1\n").unwrap(), DOC.replace("flowchart LR\n    A --> B", "pie\n    \"A\" : 1"));
        assert_eq!(put_block(DOC, 1, "pie\n    \"A\" : 1\n").unwrap(), DOC.replace("  sequenceDiagram\n      X->>Y: chào", "  pie\n      \"A\" : 1"));
        assert_eq!(put_block("a\r\n```mermaid\r\nx\r\n```\r\nb", 0, "p\nq\n").unwrap(), "a\r\n```mermaid\r\np\r\nq\r\n```\r\nb");
        assert_eq!(put_block("flowchart LR\n", 0, "pie\n").unwrap(), "pie\n");
        // Where the diagram ends is not known.
        assert_eq!(put_block("```mermaid\npie\n\nprose", 0, "pie\n"), None);
        assert_eq!(put_block("a\r```mermaid\rpie\r```\rb", 0, "pie\n"), None);
        // The one-click repair and the turned direction.
        let open = DOC.replace("A --> B", "A --> B[x").replace("Cuối", "```mermaid\nflowchart TD\n    C[y\n```");
        let fix = |n: usize| merge_block(&open, n, &quick_fix(&only_block(&open, n)).unwrap().1);
        assert_eq!(fix(0), open.replace("B[x", "B[x]"));
        assert_eq!(fix(2), open.replace("C[y", "C[y]"));
        assert_eq!(merge_block(&open, 2, &flip_direction(&only_block(&open, 2)).unwrap()), open.replace("flowchart TD", "flowchart LR"));
        // Insert: at the cursor inside the diagram, else at its end.
        let end = DOC.replace("A --> B\n", "A --> B\n    C\n");
        for cursor in [None, Some(0), Some(DOC.chars().count())] {
            let (s, a, b) = insert_in_block(DOC, 0, cursor, "${C}");
            assert_eq!(s, end);
            assert_eq!(s.chars().skip(a).take(b - a).collect::<String>(), "C");
        }
        let at = DOC.chars().collect::<Vec<_>>().windows(3).position(|w| w == ['c', 'h', 'à']).unwrap();
        assert_eq!(insert_in_block(DOC, 1, Some(at), "Y->>X: ok").0, DOC.replace("chào\n", "chào\n      Y->>X: ok\n"));
    }

    #[test]
    fn errors_for_the_ai_count_from_the_diagram() {
        assert_eq!(shift_lines("Dòng 12, cột 4: x", 10), "Dòng 2, cột 4: x");
        assert_eq!(shift_lines("unexpected '-->' at 13:5", 10), "unexpected '-->' at 3:5");
        assert_eq!(shift_lines("Line 3: x", 0), "Line 3: x");
    }

    #[test]
    fn history_is_capped_by_count_and_size() {
        let snap = |code: &str, pinned: bool| Snap { at: 0, code: code.into(), pinned };
        // Count: the oldest unpinned go first; pinned ones stay wherever they are.
        let mut h = vec![snap("a", false), snap("p", true), snap("b", false), snap("c", false)];
        trim_history(&mut h, 2, usize::MAX);
        assert_eq!(h.iter().map(|s| s.code.as_str()).collect::<Vec<_>>(), ["p", "b", "c"]);
        // Size: old versions go until the rest fits, but the newest always stays.
        let mut h = vec![snap(&"x".repeat(60), false), snap(&"y".repeat(60), false), snap(&"z".repeat(60), false)];
        trim_history(&mut h, 100, 130);
        assert_eq!(h.len(), 2);
        trim_history(&mut h, 100, 10);
        assert_eq!(h.len(), 1);
        assert!(h[0].code.starts_with('z'));
        // Only pinned: nothing to drop.
        let mut h = vec![snap(&"p".repeat(99), true)];
        trim_history(&mut h, 0, 1);
        assert_eq!(h.len(), 1);
        trim_history(&mut Vec::new(), 0, 0);
    }

    #[test]
    fn line_changes_count_added_and_removed() {
        assert_eq!(line_changes("a\nb\nc", "a\nb\nc"), (0, 0));
        assert_eq!(line_changes("a\nb", "a\nb\nc\nd"), (2, 0));
        assert_eq!(line_changes("a\nb\nc", "a\nX"), (1, 2));
        // A moved line or trailing spaces / CRLF are no change; repeats count.
        assert_eq!(line_changes("a\nb", "b  \r\na"), (0, 0));
        assert_eq!(line_changes("a", "a\na\na"), (2, 0));
        assert_eq!(line_changes("", "Người"), (1, 0));
    }

    #[test]
    fn dropped_files_that_open() {
        for ok in ["a.mmd", "b.MERMAID", "c.md", "d.txt", "e.markdown"] {
            assert!(is_mermaid_path(std::path::Path::new(ok)), "{ok}");
        }
        for no in ["a.png", "b", "c.mmd.exe", ".mmd"] {
            assert!(!is_mermaid_path(std::path::Path::new(no)), "{no}");
        }
    }
}
