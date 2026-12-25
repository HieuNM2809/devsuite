//! Linux, native: SSH hosts, a live overview (CPU, memory, disks, processes, services, Docker,
//! ports), running a command (saved snippets, per-server history), and service / container
//! start/stop/restart. Uses the in-process backend.

use crate::backend::{self, Pending};
use crate::theme::Palette;
use eframe::egui::{self, text::CCursor, text::CCursorRange, Color32, RichText};
use egui_extras::{Column, TableBuilder};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

/// Samples kept for the sparklines: 10 minutes at the 5 s refresh.
const HIST_MAX: usize = 120;
/// The full process list, read-only; `=` drops the header, `-ww` keeps long command lines whole.
/// BusyBox (Alpine) refuses the GNU flags: its plain `ps` table (with a header) is read instead.
const PS_CMD: &str = "LC_ALL=C ps -e -ww -o pid=,user=,pcpu=,pmem=,rss=,etime=,args= 2>/dev/null || ps";
/// Auto refresh choices in seconds; 0 is off.
const REFRESH: [u32; 5] = [0, 2, 5, 10, 30];
/// Commands kept per server in the Run command history.
const CMD_HISTORY_MAX: usize = 100;
/// Seconds a Run command may take: long enough for an upgrade or a dump ("Dừng chờ" gives up
/// earlier).
const CMD_TIMEOUT: u64 = 600;
/// The id of the Run command field (for ↑ / ↓ and moving the cursor).
const CMD_ID: &str = "linux-cmd";
/// Log files offered under the path field.
const LOG_FILES: [&str; 10] = [
    "/var/log/syslog",
    "/var/log/messages",
    "/var/log/auth.log",
    "/var/log/secure",
    "/var/log/kern.log",
    "/var/log/dpkg.log",
    "/var/log/nginx/error.log",
    "/var/log/nginx/access.log",
    "/var/log/apache2/error.log",
    "/var/log/mysql/error.log",
];

/// Column the process table is sorted by.
#[derive(Clone, Copy, PartialEq, Debug)]
enum PSort {
    Pid,
    User,
    Cpu,
    Mem,
    Rss,
    Cmd,
}

/// One line of `ps`. BusyBox's plain `ps` has no CPU, memory or RSS: those are None.
#[derive(Clone, Debug, PartialEq)]
struct Proc {
    pid: u32,
    user: String,
    cpu: Option<f32>,
    mem: Option<f32>,
    /// Bytes.
    rss: Option<u64>,
    /// Elapsed since start, as ps prints it ("1-02:03:04").
    time: String,
    cmd: String,
}

#[derive(Clone, Copy, PartialEq)]
enum SvcState {
    All,
    Active,
    Failed,
    Inactive,
}

/// Columns of the process table; the narrow and BusyBox layouts leave some out.
#[derive(Clone, Copy, PartialEq, Debug)]
enum PCol {
    Pid,
    User,
    Cpu,
    Mem,
    Rss,
    Time,
    Cmd,
    Act,
}

/// Which containers the Docker list shows.
#[derive(Clone, Copy, PartialEq, Debug)]
enum DockFilter {
    All,
    Running,
    Stopped,
}

/// A saved Run command: a name and the shell command.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
struct Snippet {
    name: String,
    cmd: String,
}

/// native-linux-snippets.json: saved commands, and the Run command history per server id
/// (oldest first, at most `CMD_HISTORY_MAX`).
#[derive(Serialize, Deserialize, Default, Debug, PartialEq)]
struct Snippets {
    #[serde(default)]
    snippets: Vec<Snippet>,
    #[serde(default)]
    history: HashMap<String, Vec<String>>,
}

/// native-linux.json: the auto refresh interval, the collapsed server groups and the pinned
/// servers (ids, shown first in the list).
#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct Prefs {
    #[serde(default = "default_refresh")]
    refresh: u32,
    #[serde(default)]
    collapsed: Vec<String>,
    #[serde(default)]
    pinned: Vec<String>,
    /// Long log and output lines run on to the right instead of wrapping.
    #[serde(default)]
    no_wrap: bool,
}

fn default_refresh() -> u32 {
    5
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs { refresh: default_refresh(), collapsed: vec![], pinned: vec![], no_wrap: false }
    }
}

fn snippets_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-linux-snippets.json")
}

fn prefs_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-linux.json")
}

fn load_json<T: for<'de> Deserialize<'de> + Default>(path: &std::path::Path) -> T {
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok()).unwrap_or_default()
}

/// Reads the snippets file through [`crate::theme::load_or_keep`]: one that cannot be read or does
/// not parse comes back `blocked` (copied to `<name>.bad-<ms>` when broken and `backup` is on)
/// and is never written in this run. A file an editor saved with a BOM still parses.
fn load_kept<T: for<'de> Deserialize<'de> + Default>(path: &std::path::Path, backup: bool) -> crate::theme::Kept<T> {
    if let Ok(text) = std::fs::read_to_string(path) {
        if let Some(Ok(value)) = text.strip_prefix('\u{feff}').map(serde_json::from_str::<T>) {
            return crate::theme::Kept { value, problem: None, blocked: false, copy: None };
        }
    }
    crate::theme::load_or_keep(path, backup)
}

fn save_json<T: Serialize>(path: &std::path::Path, v: &T) {
    // A screenshot run never writes the user's settings.
    if cfg!(test) || std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() {
        return;
    }
    // Written whole or not at all: a crash mid-write never leaves half a file.
    if let Ok(t) = serde_json::to_string_pretty(v) {
        let _ = crate::theme::write_atomic(path, &t);
    }
}

/// The snippet editor: which one (None for a new one), its name and command.
struct SnipEdit {
    index: Option<usize>,
    name: String,
    cmd: String,
    /// "Xoá" was clicked once: the next click deletes.
    del_armed: bool,
}

/// Where the Logs tab reads from; also the index into `log_targets`.
#[derive(Clone, Copy, PartialEq, Debug)]
enum LogKind {
    File,
    Journal,
    Docker,
}

/// Last known connection state of a server, for the dot in the list.
#[derive(Clone, Copy, PartialEq)]
enum Conn {
    Busy,
    Up,
    Down,
}

/// A state-changing command waiting for the user's OK.
struct Confirm {
    title: String,
    /// What it acts on (process command line, container image), shown under the title.
    detail: String,
    ok: &'static str,
    /// Stops or removes something: the OK button is red.
    danger: bool,
    cmd: String,
    sudo: bool,
    /// A stronger variant behind a checkbox (kill -9): label, command, chosen.
    alt: Option<(&'static str, String, bool)>,
    /// The server it was asked for (id, name): it runs there even if another one is picked
    /// meanwhile. Filled in by `Linux::ask`.
    host: String,
    host_name: String,
    /// A command typed in Run command: on OK it runs there (output in the tab, kept in the
    /// history) instead of in the background with a toast.
    run: bool,
    /// The process it kills and when it was seen (see [`kill_guard`]).
    proc: Option<(u32, std::time::Instant)>,
}

/// The last Run command: where it ran, when it started and how long it took (None while running).
struct CmdMeta {
    /// The server id it ran on, the command and its sudo (for "Chạy lại").
    host: String,
    cmd: String,
    sudo: bool,
    host_name: String,
    started: std::time::Instant,
    took: Option<std::time::Duration>,
    /// Sent again through the sudo option after sudo asked for a password: only once.
    retried: bool,
}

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
    /// Why the last save failed.
    err: Option<String>,
    /// The form as it was opened, to tell whether something was typed.
    start: Option<Box<Form>>,
    /// Cancel was asked once with unsaved changes: the next one drops them.
    leave_armed: bool,
    /// The hosts of ~/.ssh/config, read when their menu was opened.
    cfg: Vec<CfgHost>,
}

impl Form {
    /// An empty form for a new server.
    fn blank() -> Self {
        Form { port: "22".into(), ..Default::default() }.opened()
    }

    fn opened(mut self) -> Self {
        self.start = Some(Box::new(self.clone()));
        self
    }

    fn values(&self) -> ([&str; 7], bool) {
        ([&self.name, &self.host, &self.port, &self.user, &self.key_path, &self.secret, &self.group], self.key)
    }

    /// Something was changed since the form was opened.
    fn dirty(&self) -> bool {
        self.start.as_ref().is_some_and(|s| s.values() != self.values())
    }

    /// An empty secret field keeps the saved one. Not after switching between password and key:
    /// the old password would then be used as the key's passphrase (or the other way round).
    fn keeps_secret(&self) -> bool {
        self.has_secret && self.start.as_ref().is_none_or(|s| s.key == self.key)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Tab {
    Overview,
    Processes,
    Services,
    Network,
    Logs,
    Command,
}

/// The tabs in order, reached with Ctrl+1…6.
const TABS: [Tab; 6] = [Tab::Overview, Tab::Processes, Tab::Services, Tab::Network, Tab::Logs, Tab::Command];
const TAB_KEYS: [egui::Key; 6] = [egui::Key::Num1, egui::Key::Num2, egui::Key::Num3, egui::Key::Num4, egui::Key::Num5, egui::Key::Num6];

/// The keyboard shortcuts, for the header's keyboard button.
fn shortcuts_text() -> String {
    crate::i18n::t("Phím tắt:\nF5 — làm mới\nCtrl+1…6 — chuyển thẻ\nCtrl+F — tới ô lọc của thẻ (hoặc ô tìm server)\nEsc trong ô lọc — xoá ô\n↑ / ↓ trong ô lệnh — lệnh đã chạy trên server này\nEnter — chạy lệnh\nF8 — tạm dừng / tiếp tục nhật ký\nCtrl+S — lưu nhật ký hoặc kết quả lệnh ra file\nCtrl+Enter — lưu (form server, lệnh mẫu)\n\nDừng, khởi động lại, kill và lệnh nguy hiểm luôn hỏi trước.").to_string()
}

pub struct Linux {
    hosts: Vec<Value>,
    hosts_req: Option<Pending>,
    selected: Option<String>,
    overview: Option<Value>,
    overview_req: Option<Pending>,
    overview_at: Option<std::time::Instant>,
    /// When the shown overview arrived (the age in the connection pill).
    overview_ok_at: Option<std::time::Instant>,
    /// Auto refresh in seconds, 0 = off (one of `REFRESH`).
    refresh: u32,
    /// The pane is too narrow for the server list beside the page (set at the start of `ui`).
    narrow: bool,
    /// Narrow pane: the server list covers the page.
    list_open: bool,
    /// A dialog or menu was open at the end of the last frame: the Esc that closed it since is not
    /// also for the page behind it.
    covered: bool,
    /// Server groups folded in the list.
    collapsed: HashSet<String>,
    tab: Tab,
    error: Option<String>,
    form: Option<Form>,
    save_req: Option<Pending>,
    cmd: String,
    sudo: bool,
    cmd_out: Option<Value>,
    /// `cmd_out`'s stdout and stderr joined, and its line count (valid while `cmd_out` is Some).
    cmd_text: String,
    cmd_lines: usize,
    /// The filter over the command output.
    out_filter: String,
    /// The last filter applied to `cmd_text` and its matching lines (filtering megabytes on
    /// every frame would lag the typing).
    out_cache: Option<(String, String)>,
    cmd_req: Option<Pending>,
    filter: String,
    note: Option<String>,
    search: String,
    conn: HashMap<String, Conn>,
    /// The server the pending overview is for.
    overview_host: Option<String>,
    /// Overview reads of the shown server that failed in a row (0 once one succeeds): auto
    /// refresh keeps retrying a lost server, waiting longer after each failure.
    overview_fails: u32,
    /// CPU %, memory % and the 1-minute load as % of the cores, per server, oldest first.
    hist: HashMap<String, Vec<[f32; 3]>>,
    /// Swap % per server, kept like `hist`.
    swap_hist: HashMap<String, Vec<f32>>,
    procs: Vec<Proc>,
    procs_req: Option<Pending>,
    procs_at: Option<std::time::Instant>,
    procs_err: Option<String>,
    psort: PSort,
    pdesc: bool,
    pfilter: String,
    /// When `procs` was read (see [`kill_guard`]).
    procs_read: Option<std::time::Instant>,
    /// What a right-click or "Thao tác" was pressed on: the process, or the service's name and
    /// state. An open menu belongs to the row's place, and a new read puts another one there: the
    /// menus act on these, never on the row.
    menu_proc: Option<Proc>,
    menu_svc: Option<(String, String)>,
    svc_state: SvcState,
    log_kind: LogKind,
    log_targets: [String; 3],
    /// The target of the log shown (the field may hold a half-typed other one): what Follow reads.
    log_open: Option<String>,
    log_lines: u32,
    /// Journal and Docker logs: only the last this many minutes (0: all; one of `LOG_SINCE`).
    log_since: u32,
    log_sudo: bool,
    log_follow: bool,
    log_filter: String,
    log_text: String,
    /// stderr of a successful read (journalctl's permission hint).
    log_hint: String,
    log_err: Option<String>,
    log_req: Option<Pending>,
    log_at: Option<std::time::Instant>,
    /// The shown log is frozen: reads (Follow keeps going) wait in `log_pending`.
    log_paused: bool,
    /// The newest read while paused: stdout and stderr.
    log_pending: Option<(String, String)>,
    /// Lines shown by level: 0 all, 1 warnings and errors, 2 errors only.
    log_level: u8,
    confirm: Option<Confirm>,
    /// Confirmed actions running: command, server id and request each. Several can run at once
    /// (a second one confirmed meanwhile no longer drops the first one's result).
    act_req: Vec<(String, String, Pending)>,
    /// "Xoá lịch sử" was clicked once: the next click clears the history.
    hist_clear_armed: bool,
    /// The Docker list's filter (name, image or ID).
    docker_q: String,
    snips: Snippets,
    snip_edit: Option<SnipEdit>,
    /// Position in the server's history while ↑ / ↓ recall it (None: the line being typed).
    hist_pos: Option<usize>,
    /// What was typed before ↑ recalled the history.
    draft: String,
    docker_filter: DockFilter,
    /// The selected server's containers read with sudo ("Đọc với sudo", for a login outside the
    /// docker group), and when. Only read after a click, an action or F5, never by the auto refresh:
    /// each read is a line in the server's sudo log.
    dock: Option<(Vec<Value>, std::time::Instant)>,
    dock_req: Option<Pending>,
    dock_err: Option<String>,
    /// The server waiting for "Xoá server" to be confirmed: id, name.
    del_ask: Option<(String, String)>,
    del_req: Option<Pending>,
    /// Pinned server ids, in the order they were pinned.
    pinned: Vec<String>,
    cmd_meta: Option<CmdMeta>,
    /// The filter in the saved commands / history menu.
    snip_q: String,
    /// native-linux-snippets.json could not be read or parsed at start: it is kept as it is and
    /// never written in this run.
    snips_blocked: bool,
    /// Long log and output lines run on to the right (scrolled sideways) instead of wrapping.
    no_wrap: bool,
}

impl Linux {
    /// Goes on with work in progress while the page is not drawn: answers are taken in, but
    /// nothing is read again until the page is back (no SSH logins nobody looks at).
    pub fn background(&mut self, ctx: &egui::Context) {
        self.take_results(ctx);
    }

    /// Work that closing DevSuite would cut off (see `ToolHooks` in main.rs).
    pub fn busy(&self) -> Option<String> {
        self.cmd_req.is_some().then(|| crate::i18n::t("Đang chạy").to_string())
    }

    pub fn new(ctx: &egui::Context) -> Self {
        let prefs: Prefs = load_json(&prefs_path());
        let shot = std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some();
        let snips: crate::theme::Kept<Snippets> = load_kept(&snippets_path(), !cfg!(test) && !shot);
        if let Some(problem) = &snips.problem {
            crate::kit::toast(ctx, crate::kit::Kind::Error, crate::i18n::tf(format!("{problem}. File này sẽ không bị ghi đè trong lần chạy này.")));
        }
        // Test switch: made-up servers and data, nothing is read and nothing connects.
        let demo = if shot { std::env::var("DEVSUITE_NATIVE_LINUX_DEMO").ok() } else { None };
        let mut me = Self {
            hosts: vec![],
            hosts_req: demo.is_none().then(|| backend::get(ctx, "/linux/hosts")),
            selected: None,
            overview: None,
            overview_req: None,
            overview_at: None,
            overview_ok_at: None,
            refresh: if REFRESH.contains(&prefs.refresh) { prefs.refresh } else { default_refresh() },
            narrow: false,
            list_open: false,
            covered: false,
            collapsed: prefs.collapsed.into_iter().collect(),
            tab: Tab::Overview,
            error: None,
            form: None,
            save_req: None,
            cmd: String::new(),
            sudo: false,
            cmd_out: None,
            cmd_text: String::new(),
            cmd_lines: 0,
            out_filter: String::new(),
            out_cache: None,
            cmd_req: None,
            filter: String::new(),
            note: None,
            search: String::new(),
            conn: HashMap::new(),
            overview_host: None,
            overview_fails: 0,
            hist: HashMap::new(),
            swap_hist: HashMap::new(),
            procs: vec![],
            procs_req: None,
            procs_at: None,
            procs_err: None,
            psort: PSort::Cpu,
            pdesc: true,
            pfilter: String::new(),
            procs_read: None,
            menu_proc: None,
            menu_svc: None,
            svc_state: SvcState::All,
            log_kind: LogKind::File,
            log_targets: Default::default(),
            log_open: None,
            log_lines: 500,
            log_since: 0,
            log_sudo: false,
            log_follow: false,
            log_filter: String::new(),
            log_text: String::new(),
            log_hint: String::new(),
            log_err: None,
            log_req: None,
            log_at: None,
            log_paused: false,
            log_pending: None,
            log_level: 0,
            confirm: None,
            act_req: Vec::new(),
            hist_clear_armed: false,
            docker_q: String::new(),
            snips_blocked: snips.blocked,
            snips: snips.value,
            snip_edit: None,
            hist_pos: None,
            draft: String::new(),
            docker_filter: DockFilter::All,
            dock: None,
            dock_req: None,
            dock_err: None,
            del_ask: None,
            del_req: None,
            pinned: prefs.pinned,
            cmd_meta: None,
            snip_q: String::new(),
            no_wrap: prefs.no_wrap,
        };
        if let Some(view) = demo {
            me.fill_demo(&view);
        }
        me
    }

    /// DEVSUITE_NATIVE_LINUX_DEMO=<view> in a screenshot run: overview, processes, services,
    /// network (or docker), docker-denied, logs, logs-error, command, command-stopped,
    /// command-empty, form, form-key, add,
    /// confirm, confirm-run, snippet, delete, list (narrow pane), error or auth. Nothing is read.
    fn fill_demo(&mut self, view: &str) {
        let now = std::time::Instant::now();
        self.refresh = 0;
        self.hosts = [("a1", "web-01", "deploy", "web-01.example.com", "Production"), ("a2", "db-01 primary", "postgres", "10.0.0.12", "Production"), ("a3", "staging with a rather long name", "root", "staging.example.com", "Staging"), ("a4", "nas", "admin", "10.0.0.40", "")]
            .iter()
            .map(|(id, name, user, host, group)| json!({ "id": id, "name": name, "user": user, "host": host, "port": 22, "auth": "password", "keyPath": "", "group": group, "hasSecret": true }))
            .collect();
        self.pinned = vec!["a2".into()];
        self.selected = Some("a1".into());
        self.conn = [("a1", Conn::Up), ("a2", Conn::Busy), ("a3", Conn::Down)].into_iter().map(|(k, c)| (k.to_string(), c)).collect();
        if view == "error" || view == "auth" {
            self.conn.insert("a1".into(), Conn::Down);
            self.error = Some(if view == "auth" { "Đăng nhập SSH thất bại cho deploy@web-01.example.com" } else { "Connection refused (demo)" }.into());
            self.refresh = 5;
            // Far from due: nothing is read.
            self.overview_fails = 5;
            self.overview_at = Some(now);
            return;
        }
        const GB: u64 = 1 << 30;
        let disk = |mount: &str, fs: &str, size: u64, pct: u64| json!({ "fs": fs, "type": "ext4", "size": size * GB, "used": size * GB * pct / 100, "avail": size * GB * (100 - pct) / 100, "pct": pct, "mount": mount });
        let disks = vec![disk("/", "/dev/sda1", 80, 62), disk("/var/lib/docker", "/dev/sdb1", 200, 93), disk("/mnt/backup-archive-2026", "/dev/sdc1", 2000, 78)];
        let mut services = vec![
            json!({ "name": "nginx", "active": "active", "sub": "running", "desc": "A high performance web server and a reverse proxy server" }),
            json!({ "name": "backup-nightly", "active": "failed", "sub": "failed", "desc": "Nightly backup" }),
            json!({ "name": "systemd-networkd-wait-online", "active": "inactive", "sub": "dead", "desc": "Wait for Network to be Configured" }),
            json!({ "name": "worker", "active": "activating", "sub": "auto-restart", "desc": "Queue worker" }),
        ];
        services.extend((1..=40).map(|n| json!({ "name": format!("php-fpm@{n}"), "active": "active", "sub": "running", "desc": "The PHP FastCGI Process Manager" })));
        let ports: Vec<Value> = (0..24)
            .map(|n| {
                let proto = if n % 5 == 4 { "udp" } else { "tcp" };
                json!({ "proto": proto, "local": format!("0.0.0.0:{}", 22 + n * 431) })
            })
            .collect();
        self.overview = Some(json!({
            "hostname": "web-01", "os": "Ubuntu 24.04.1 LTS", "kernel": "6.8.0-45-generic", "arch": "x86_64", "uptime": 1_234_567.0, "load": [1.42, 1.10, 0.87], "ncpu": 8, "cpu": 37.5,
            "mem": { "total": 16 * GB, "used": 11 * GB, "swapTotal": 4 * GB, "swapUsed": GB / 2 },
            "disks": disks,
            "services": services,
            "net": [
                { "iface": "lo", "state": "UNKNOWN", "addrs": ["127.0.0.1/8", "::1/128"] },
                { "iface": "eth0", "state": "UP", "addrs": ["10.0.0.11/24", "fe80::5054:ff:fe12:3456/64"] },
                { "iface": "br-9f3c2a7d1e44", "state": "DOWN", "addrs": ["172.18.0.1/16"] }
            ],
            "ports": ports,
            "docker": [
                { "id": "3f2a9c1b7d10", "name": "web", "image": "nginx:1.27-alpine", "state": "running", "status": "Up 3 days (healthy)" },
                { "id": "9b1c7e22aa01", "name": "api-gateway-production-blue", "image": "registry.example.com/team/api-gateway:2026.12.1", "state": "running", "status": "Up 4 hours" },
                { "id": "77aa01c3de55", "name": "importer", "image": "importer:latest", "state": "exited", "status": "Exited (137) 2 hours ago" },
                { "id": "12fe88b0c9d2", "name": "cache", "image": "redis:7", "state": "paused", "status": "Up 3 days (Paused)" }
            ],
            "users": ["deploy   pts/0   2026-12-16 08:12 (10.0.0.5)"], "systemd": true
        }));
        let wave = |n: u32| {
            let w = (n as f32 * 0.35).sin();
            [38.0 + 22.0 * w, 66.0 + 4.0 * w, 20.0 + 12.0 * w]
        };
        self.hist.insert("a1".into(), (0..60).map(wave).collect());
        self.swap_hist.insert("a1".into(), (0..60).map(|n| 8.0 + n as f32 / 15.0).collect());
        self.overview_at = Some(now);
        self.overview_ok_at = Some(now);
        self.procs = (1..=60u32)
            .map(|n| Proc {
                pid: 900 + n * 37,
                user: if n % 3 == 0 { "www-data".into() } else { "systemd-resolve".into() },
                cpu: Some(96.0 / n as f32),
                mem: Some(24.0 / n as f32),
                rss: Some(GB / u64::from(n)),
                time: "12-04:11:09".into(),
                cmd: format!("/usr/sbin/php-fpm8.3 --nodaemonize --fpm-config /etc/php/8.3/fpm/pool.d/worker-{n}.conf"),
            })
            .collect();
        self.procs_at = Some(now);
        self.procs_read = Some(now);
        self.log_targets[0] = "/var/log/nginx/error.log".into();
        self.log_text = (0..80)
            .map(|n| {
                let at = format!("2026-12-16T08:{:02}:00Z", n % 60);
                match n % 7 {
                    3 => format!("{at} [warn] an upstream response is buffered to a temporary file while reading upstream, client: 10.0.0.{n}, server: example.com, request: GET /reports/{n}/export?format=csv\n"),
                    5 => format!("{at} [error] connect() failed (111: Connection refused) while connecting to upstream\n"),
                    _ => format!("{at} [notice] worker process {n} started\n"),
                }
            })
            .collect();
        self.cmd = "df -h".into();
        self.cmd_text = "Filesystem      Size  Used Avail Use% Mounted on\n/dev/sda1        80G   50G   30G  62% /\n/dev/sdb1       200G  186G   14G  93% /var/lib/docker\n".into();
        self.cmd_lines = self.cmd_text.lines().count();
        self.cmd_out = Some(json!({ "code": 0 }));
        self.cmd_meta = Some(CmdMeta { host: "a1".into(), cmd: self.cmd.clone(), sudo: false, host_name: "web-01".into(), started: now, took: Some(std::time::Duration::from_millis(420)), retried: false });
        self.tab = match view {
            "processes" => Tab::Processes,
            "services" => Tab::Services,
            "network" | "docker" => Tab::Network,
            "logs" | "logs-error" => Tab::Logs,
            "command" | "command-stopped" | "confirm-run" | "snippet" => Tab::Command,
            _ => Tab::Overview,
        };
        match view {
            // A login outside the docker group.
            "docker-denied" => {
                self.tab = Tab::Network;
                if let Some(o) = self.overview.as_mut() {
                    o["docker"] = json!([]);
                    o["dockerError"] = json!("permission denied while trying to connect to the Docker daemon socket at unix:///var/run/docker.sock");
                }
            }
            "command-empty" => {
                self.tab = Tab::Command;
                self.cmd.clear();
                self.cmd_out = None;
                self.cmd_meta = None;
            }
            "form" => self.form = self.host().map(|h| form_from_host(h, false)),
            "form-key" => {
                self.form = self.host().map(|h| form_from_host(h, false));
                if let Some(f) = self.form.as_mut() {
                    f.key = true;
                    f.key_path = "C:\\Users\\me\\.ssh\\id_ed25519".into();
                    f.port = "99999".into();
                    f.leave_armed = true;
                    f.err = Some("demo".into());
                }
            }
            "add" => self.form = Some(Form::blank()),
            "confirm-run" => {
                // Asked only: nothing runs without a click.
                self.cmd = "sudo find /var/log -name '*.gz' -mtime +30 -delete && systemctl restart nginx".into();
                self.ask(risky_confirm(self.cmd.clone(), "find -delete", false));
            }
            "snippet" => self.snip_edit = Some(SnipEdit { index: Some(0), name: "Disk".into(), cmd: "df -h".into(), del_armed: false }),
            "list" => self.list_open = true,
            "delete" => self.del_ask = Some(("a1".into(), "web-01".into())),
            "logs-error" => {
                self.log_text.clear();
                self.log_err = Some("tail: cannot open '/var/log/nginx/error.log' for reading: Permission denied".into());
            }
            "command-stopped" => self.show_stopped(),
            _ => {}
        }
        if view == "confirm" {
            self.ask(docker_confirm("rm", "web", &json!({ "image": "nginx:1.27-alpine", "state": "running" })));
        }
    }

    fn save_prefs(&self) {
        let mut collapsed: Vec<String> = self.collapsed.iter().cloned().collect();
        collapsed.sort();
        save_json(&prefs_path(), &Prefs { refresh: self.refresh, collapsed, pinned: self.pinned.clone(), no_wrap: self.no_wrap });
    }

    fn save_snips(&self) {
        if self.snips_blocked {
            return;
        }
        save_json(&snippets_path(), &self.snips);
    }

    /// Forgets what was read from the previous server (pending reads are dropped with it).
    fn reset_host_state(&mut self) {
        self.procs.clear();
        self.procs_req = None;
        self.procs_at = None;
        self.procs_err = None;
        self.log_text.clear();
        self.log_hint.clear();
        self.log_err = None;
        self.log_req = None;
        self.log_at = None;
        self.log_open = None;
        self.log_follow = false;
        self.log_paused = false;
        self.log_pending = None;
        self.hist_pos = None;
        self.draft.clear();
        self.dock = None;
        self.dock_req = None;
        self.dock_err = None;
    }

    /// Reads the containers with sudo (see `dock`).
    fn load_dock(&mut self, ctx: &egui::Context) {
        if let Some(id) = &self.selected {
            self.dock_req = Some(backend::post(ctx, "/linux/exec", json!({ "id": id, "cmd": DOCK_CMD, "sudo": true, "timeout": 30 })));
        }
    }

    fn load_procs(&mut self, ctx: &egui::Context) {
        if let Some(id) = &self.selected {
            self.procs_req = Some(backend::post(ctx, "/linux/exec", json!({ "id": id, "cmd": PS_CMD, "timeout": 20 })));
            self.procs_at = Some(std::time::Instant::now());
        }
    }

    /// The target of the log shown, or the typed one when none is open yet.
    fn log_target(&self) -> &str {
        self.log_open.as_deref().unwrap_or(&self.log_targets[self.log_kind as usize])
    }

    fn load_log(&mut self, ctx: &egui::Context) {
        let Some(id) = &self.selected else { return };
        let target = self.log_target().to_string();
        let Some(cmd) = log_cmd_since(self.log_kind, &target, self.log_lines, self.log_since) else { return };
        self.log_req = Some(backend::post(ctx, "/linux/exec", json!({ "id": id, "cmd": cmd, "sudo": self.log_sudo, "timeout": 30 })));
        self.log_open = Some(target);
        self.log_at = Some(std::time::Instant::now());
    }

    /// Shows a log in the Logs tab (from a service or container row).
    fn open_log(&mut self, ctx: &egui::Context, kind: LogKind, target: String) {
        self.tab = Tab::Logs;
        self.log_kind = kind;
        self.log_targets[kind as usize] = target;
        self.log_text.clear();
        self.log_hint.clear();
        self.log_err = None;
        // A paused view would park the new log out of sight under an empty box.
        self.log_paused = false;
        self.log_pending = None;
        // The previous log's filter would hide this one's lines.
        self.log_filter.clear();
        self.log_level = 0;
        self.log_open = None;
        self.load_log(ctx);
    }

    /// Runs a confirmed state-changing command in the background; the result comes as a toast.
    /// `guard` runs before it and ends it there when it must not go on.
    fn act(&mut self, ctx: &egui::Context, host: String, cmd: String, guard: Option<String>, sudo: bool) {
        if !host.is_empty() {
            let full = guard.map_or_else(|| cmd.clone(), |g| format!("{g}; {cmd}"));
            let req = backend::post(ctx, "/linux/exec", json!({ "id": host, "cmd": full, "sudo": sudo }));
            self.act_req.push((cmd, host, req));
        }
    }

    /// Opens the confirmation for the server selected now.
    fn ask(&mut self, mut c: Confirm) {
        let Some(h) = self.host() else { return };
        c.host = h["id"].as_str().unwrap_or("").to_string();
        c.host_name = h["name"].as_str().unwrap_or("").to_string();
        self.confirm = Some(c);
    }

    /// Whether the open server form holds changes (or is being saved): it is not replaced or
    /// closed by a click in the list, which says so instead.
    fn form_blocks(&self, ctx: &egui::Context) -> bool {
        let blocks = self.form.as_ref().is_some_and(|f| f.dirty() || self.save_req.is_some());
        if blocks {
            crate::kit::toast(ctx, crate::kit::Kind::Info, crate::i18n::t("Form server có thay đổi chưa lưu: lưu hoặc huỷ trước."));
        }
        blocks
    }

    /// The Run command output after "Dừng chờ".
    fn show_stopped(&mut self) {
        self.cmd_text = crate::i18n::t("Đã dừng chờ kết quả. Lệnh có thể vẫn đang chạy trên server.").to_string();
        self.cmd_lines = 1;
        self.out_cache = None;
        self.out_filter.clear();
        self.cmd_out = Some(json!({ "code": -1, "stopped": true }));
    }

    /// Goes where an overview alert can be looked into. A full disk only fills in the command
    /// that finds the biggest folders; it is run by hand.
    fn open_alert(&mut self, ctx: &egui::Context, a: Alert) {
        match a {
            Alert::Mem(_) | Alert::Swap(_) | Alert::Load(..) => {
                self.tab = Tab::Processes;
                self.pfilter.clear();
                self.psort = if matches!(a, Alert::Load(..)) { PSort::Cpu } else { PSort::Mem };
                self.pdesc = true;
            }
            Alert::Disk(mount, _) => {
                self.tab = Tab::Command;
                self.hist_pos = None;
                self.set_cmd(ctx, big_dirs_cmd(&mount));
                ctx.memory_mut(|m| m.request_focus(egui::Id::NULL.with(CMD_ID)));
            }
            Alert::Failed(_) => {
                self.tab = Tab::Services;
                self.filter.clear();
                self.svc_state = SvcState::Failed;
            }
            Alert::Crashed(_) => {
                self.tab = Tab::Network;
                self.docker_q.clear();
                self.docker_filter = DockFilter::Stopped;
            }
        }
    }

    fn host(&self) -> Option<&Value> {
        let id = self.selected.as_deref()?;
        self.hosts.iter().find(|h| h["id"] == id)
    }

    /// Shows server `id`: what was read from the previous one is dropped and its overview is read.
    fn select_host(&mut self, ctx: &egui::Context, id: String) {
        if self.selected.as_deref() == Some(id.as_str()) {
            return;
        }
        self.selected = Some(id);
        self.list_open = false;
        self.overview = None;
        self.error = None;
        self.overview_fails = 0;
        // A command still running keeps its line: its output arrives labelled with the server it
        // ran on.
        if self.cmd_req.is_none() {
            self.cmd_out = None;
            self.cmd_meta = None;
        }
        self.reset_host_state();
        self.load_overview(ctx);
    }

    fn load_overview(&mut self, ctx: &egui::Context) {
        // A read still pending for another server is dropped here: its amber "connecting" dot
        // must not stay on forever (its answer never comes).
        if let Some(old) = self.overview_host.take() {
            if self.selected.as_deref() != Some(old.as_str()) && self.conn.get(&old) == Some(&Conn::Busy) {
                self.conn.remove(&old);
            }
        }
        if let Some(id) = &self.selected {
            self.overview_req = Some(backend::post(ctx, "/linux/overview", json!({ "id": id })));
            self.overview_at = Some(std::time::Instant::now());
            self.overview_host = Some(id.clone());
            // A connected server keeps its green dot while it refreshes.
            let c = self.conn.entry(id.clone()).or_insert(Conn::Busy);
            if *c == Conn::Down {
                *c = Conn::Busy;
            }
        }
    }

    /// Takes in the answers that have arrived.
    fn take_results(&mut self, ctx: &egui::Context) {
        if let Some(r) = self.hosts_req.as_ref().and_then(Pending::poll) {
            self.hosts_req = None;
            match r {
                Ok(v) => {
                    self.hosts = v["hosts"].as_array().cloned().unwrap_or_default();
                    // Removed elsewhere (another window, the hosts file edited): stop reading it
                    // every few seconds under a blank page, and show the first server instead.
                    if let Some(gone) = self.selected.clone().filter(|id| !self.hosts.iter().any(|h| h["id"] == id.as_str())) {
                        self.reset_host_state();
                        self.selected = None;
                        self.overview = None;
                        self.overview_req = None;
                        self.overview_host = None;
                        self.error = None;
                        self.conn.remove(&gone);
                        if self.cmd_req.is_none() {
                            self.cmd_out = None;
                            self.cmd_meta = None;
                        }
                    }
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
            let host = self.overview_host.take().unwrap_or_default();
            // The server was deleted (or another one picked) while it was read: drop the answer,
            // it must not show under another server or bring back a removed one's dot.
            let current = self.selected.as_deref() == Some(host.as_str());
            match r {
                _ if !current => {
                    if self.hosts.iter().any(|h| h["id"] == host.as_str()) && self.conn.get(&host) == Some(&Conn::Busy) {
                        self.conn.remove(&host);
                    }
                }
                Ok(mut v) => {
                    // The login may read Docker by now, or still sees it through sudo only.
                    if !v["dockerError"].is_string() {
                        self.dock = None;
                    } else if let Some((rows, _)) = &self.dock {
                        v["docker"] = json!(rows);
                    }
                    if self.overview_fails > 0 {
                        // Back after a drop: the process list, stopped by the same drop, goes on.
                        self.procs_err = None;
                    }
                    self.overview_fails = 0;
                    self.conn.insert(host.clone(), Conn::Up);
                    push_swap(self.swap_hist.entry(host.clone()).or_default(), &v);
                    push_sample(self.hist.entry(host).or_default(), &v);
                    self.overview = Some(v);
                    self.overview_ok_at = Some(std::time::Instant::now());
                    self.error = None;
                }
                Err(e) => {
                    self.overview_fails = self.overview_fails.saturating_add(1);
                    self.conn.insert(host, Conn::Down);
                    self.error = Some(e);
                }
            }
        }
        if let Some(r) = self.procs_req.as_ref().and_then(Pending::poll) {
            self.procs_req = None;
            match r {
                Ok(v) => {
                    let list = parse_ps(v["stdout"].as_str().unwrap_or(""));
                    if list.is_empty() {
                        self.procs_err = Some(exec_error(&v));
                    } else {
                        self.procs = list;
                        self.procs_read = Some(std::time::Instant::now());
                        self.procs_err = None;
                    }
                }
                Err(e) => self.procs_err = Some(e),
            }
        }
        if let Some(r) = self.dock_req.as_ref().and_then(Pending::poll) {
            self.dock_req = None;
            match r {
                Ok(v) if v["code"] == 0 => {
                    let rows = parse_dock(v["stdout"].as_str().unwrap_or(""));
                    if let Some(o) = self.overview.as_mut() {
                        o["docker"] = json!(rows);
                    }
                    self.dock = Some((rows, std::time::Instant::now()));
                    self.dock_err = None;
                }
                Ok(v) => self.dock_err = Some(exec_error(&v)),
                Err(e) => self.dock_err = Some(crate::i18n::tf(e)),
            }
        }
        if let Some(r) = self.log_req.as_ref().and_then(Pending::poll) {
            self.log_req = None;
            match r {
                Ok(v) if v["code"].as_i64().unwrap_or(0) == 0 => {
                    // Apps in containers often log in colour: the escape codes would show as junk.
                    let (out, hint) = (clean_output(v["stdout"].as_str().unwrap_or("")).into_owned(), clean_output(v["stderr"].as_str().unwrap_or("")).trim().to_string());
                    // Paused: the view stays as it is, the newest read waits.
                    if self.log_paused {
                        self.log_pending = Some((out, hint));
                    } else {
                        self.log_text = out;
                        self.log_hint = hint;
                    }
                    self.log_err = None;
                }
                // A missing file or a denied read: stop following so it is not retried every 3 s.
                Ok(v) => {
                    self.log_err = Some(exec_error(&v));
                    self.log_follow = false;
                }
                Err(e) => {
                    self.log_err = Some(e);
                    self.log_follow = false;
                }
            }
        }
        let mut done = Vec::new();
        self.act_req.retain(|(w, h, q)| match q.poll() {
            Some(r) => {
                done.push((w.clone(), h.clone(), r));
                false
            }
            None => true,
        });
        for (what, host, r) in done {
            match r {
                Ok(v) if v["code"].as_i64().unwrap_or(-1) == 0 => crate::kit::toast(ctx, crate::kit::Kind::Ok, crate::i18n::tf(format!("Xong: {what}"))),
                Ok(v) if what.starts_with("kill ") && v["code"] == GONE => crate::kit::toast(ctx, crate::kit::Kind::Info, crate::i18n::t("Tiến trình đó đã kết thúc hoặc PID đã thuộc về tiến trình khác: không dừng gì cả.")),
                Ok(v) => crate::kit::toast(ctx, crate::kit::Kind::Error, format!("{what}: {}", exec_error(&v))),
                Err(e) => crate::kit::toast(ctx, crate::kit::Kind::Error, format!("{what}: {}", crate::i18n::tf(e))),
            }
            // Show the new state of services and processes (if that server is still shown).
            if self.selected.as_deref() == Some(host.as_str()) {
                self.load_overview(ctx);
                if self.procs_at.is_some() {
                    self.load_procs(ctx);
                }
                if self.dock.is_some() && what.starts_with("docker ") {
                    self.load_dock(ctx);
                }
            }
        }
        if let Some(r) = self.del_req.as_ref().and_then(Pending::poll) {
            self.del_req = None;
            if let Err(e) = r {
                crate::kit::toast(ctx, crate::kit::Kind::Error, crate::i18n::tf(e));
            }
            self.hosts_req = Some(backend::get(ctx, "/linux/hosts"));
        }
        if let Some(r) = self.save_req.as_ref().and_then(Pending::poll) {
            self.save_req = None;
            match r {
                Ok(v) => {
                    self.form = None;
                    self.hosts_req = Some(backend::get(ctx, "/linux/hosts"));
                    // The address or user changed: what was read is another machine's.
                    let new = &v["host"];
                    let moved = self.hosts.iter().any(|h| h["id"] == new["id"] && ["host", "port", "user"].iter().any(|k| h[*k] != new[*k]));
                    if let (true, Some(id)) = (moved, new["id"].as_str()) {
                        if self.selected.as_deref() == Some(id) {
                            self.reset_host_state();
                            self.overview = None;
                        }
                        self.hist.remove(id);
                        self.swap_hist.remove(id);
                        self.conn.remove(id);
                        if self.cmd_meta.as_ref().is_some_and(|m| m.host == id) {
                            if self.cmd_req.is_none() {
                                self.cmd_out = None;
                                self.cmd_text.clear();
                                self.cmd_meta = None;
                            } else if let Some(m) = self.cmd_meta.as_mut() {
                                // Still running on the old machine: never repeated on the new one,
                                // and its output is named after the old address.
                                m.retried = true;
                                m.host.clear();
                                m.host_name = crate::i18n::tf(format!("{} (địa chỉ cũ)", m.host_name));
                            }
                        }
                    }
                    self.error = None;
                    self.overview_fails = 0;
                    // A new server (or a copy) starts clean: the previous server's overview, error
                    // and processes must not show under its name while it is read.
                    match v["host"]["id"].as_str() {
                        Some(id) if self.selected.as_deref() != Some(id) => self.select_host(ctx, id.to_string()),
                        _ => self.load_overview(ctx),
                    }
                }
                // Shown in the form (which stays open with what was typed), not mixed with the
                // server's connection error.
                Err(e) => match self.form.as_mut() {
                    Some(f) => f.err = Some(e),
                    None => crate::kit::toast(ctx, crate::kit::Kind::Error, crate::i18n::tf(e)),
                },
            }
        }
        if let Some(r) = self.cmd_req.as_ref().and_then(Pending::poll) {
            self.cmd_req = None;
            // sudo had no terminal to ask for the password on, so nothing ran: once more through the
            // sudo option, which sends the saved one.
            if let (Ok(v), Some(m)) = (&r, self.cmd_meta.as_mut()) {
                if let (Some(c), false, false, true) = (plain_sudo(&m.cmd), m.sudo, m.retried, sudo_wants_password(v)) {
                    self.cmd_req = Some(backend::post(ctx, "/linux/exec", json!({ "id": m.host, "cmd": c, "sudo": true, "timeout": CMD_TIMEOUT })));
                    m.retried = true;
                }
            }
            if self.cmd_req.is_none() {
                self.show_result(r);
            }
        }
    }

    /// Reads again what the open tab shows, when it is due. Only while the page is drawn.
    fn auto_refresh(&mut self, ctx: &egui::Context) {
        // Auto refresh at the chosen interval. Between reads the UI wakes once, when the next one
        // is due (not twice a second while nothing changes). Paused while the window is minimised
        // (no SSH reads nobody sees); restoring it repaints, which picks the refresh up again.
        let minimised = ctx.input(|i| i.viewport().minimized == Some(true));
        let every = if minimised { 0 } else { self.refresh as u64 };
        let mut wake: Option<std::time::Duration> = None;
        let mut wake_in = |d: std::time::Duration| wake = Some(wake.map_or(d, |w| w.min(d)));
        let retry = self.error.as_deref().is_none_or(|e| conn_problem(e) == ConnProblem::Network);
        if every > 0 && retry && self.form.is_none() && self.overview_req.is_none() && self.selected.is_some() {
            // A lost server is tried again by itself, waiting longer after each failure.
            let wait = if self.error.is_some() { retry_secs(every, self.overview_fails) } else { every };
            match due_in(self.overview_at.map(|t| t.elapsed()), wait) {
                None => self.load_overview(ctx),
                Some(left) => wake_in(left),
            }
        }
        // The process list loads when its tab opens and then follows the auto refresh; a followed
        // log re-reads every 3 s. Both only while their tab is shown, and both are read-only.
        if self.form.is_none() && self.selected.is_some() {
            // Without an overview the tab is not drawn: no second login attempt behind the error.
            if self.tab == Tab::Processes && self.overview.is_some() && self.procs_req.is_none() && self.procs_err.is_none() {
                if self.procs_at.is_none() {
                    self.load_procs(ctx);
                } else if every > 0 {
                    match due_in(self.procs_at.map(|t| t.elapsed()), every) {
                        None => self.load_procs(ctx),
                        Some(left) => wake_in(left),
                    }
                }
            }
            if self.tab == Tab::Logs && self.log_follow && self.log_open.is_some() && self.log_req.is_none() && !minimised {
                match due_in(self.log_at.map(|t| t.elapsed()), 3) {
                    None => self.load_log(ctx),
                    Some(left) => wake_in(left),
                }
            }
        }
        if let Some(w) = wake {
            ctx.request_repaint_after(w);
        }
    }

    /// The answer of a command, in the Run command tab.
    fn show_result(&mut self, r: Result<Value, String>) {
        if let Some(m) = self.cmd_meta.as_mut() {
            m.took = Some(m.started.elapsed());
        }
        let v = match r {
            Ok(v) => v,
            Err(e) => json!({ "code": -1, "stdout": "", "stderr": crate::i18n::tf(e) }),
        };
        // Joined once here, not on every frame (the output can be megabytes).
        self.cmd_text = join_output(&clean_output(v["stdout"].as_str().unwrap_or("")), &clean_output(v["stderr"].as_str().unwrap_or("")));
        self.cmd_lines = self.cmd_text.lines().count();
        self.out_cache = None;
        self.cmd_out = Some(v);
    }

    fn run(&mut self, ctx: &egui::Context, cmd: String, sudo: bool) {
        if let Some(id) = self.selected.clone() {
            self.run_on(ctx, id, cmd, sudo);
        }
    }

    /// Runs `cmd` on server `id` with its output in the Run command tab.
    fn run_on(&mut self, ctx: &egui::Context, id: String, cmd: String, sudo: bool) {
        let host_name = self.hosts.iter().find(|h| h["id"] == id.as_str()).and_then(|h| h["name"].as_str()).unwrap_or("").to_string();
        self.tab = Tab::Command;
        self.cmd = cmd.clone();
        self.cmd_out = None;
        // Another command's output starts unfiltered; "Chạy lại" keeps the filter.
        if self.cmd_meta.as_ref().is_none_or(|m| m.cmd != cmd) {
            self.out_filter.clear();
        }
        self.cmd_meta = Some(CmdMeta { host: id.clone(), cmd: cmd.clone(), sudo, host_name, started: std::time::Instant::now(), took: None, retried: false });
        // A typed "sudo …" goes as typed: the sudo option wraps it in `sh -c`, which a sudoers rule
        // for that one command refuses. `take_results` repeats it that way when sudo wants a password.
        self.cmd_req = Some(backend::post(ctx, "/linux/exec", json!({ "id": id, "cmd": cmd, "sudo": sudo, "timeout": CMD_TIMEOUT })));
    }

    /// Re-reads the overview and the open tab's own data (the refresh button and F5).
    fn refresh_now(&mut self, ctx: &egui::Context) {
        self.error = None;
        self.load_overview(ctx);
        match self.tab {
            Tab::Processes => {
                self.procs_err = None;
                if self.overview.is_some() {
                    self.load_procs(ctx);
                }
            }
            Tab::Logs if self.log_req.is_none() => self.load_log(ctx),
            Tab::Network if self.dock.is_some() && self.dock_req.is_none() => self.load_dock(ctx),
            _ => {}
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette, actions: &mut Vec<crate::Action>) {
        let ctx = ui.ctx().clone();
        self.take_results(&ctx);
        self.auto_refresh(&ctx);
        self.narrow = ui.available_width() < 560.0;
        let blocked = covered(&ctx) || self.covered;

        // F5 refreshes, Ctrl+F goes to the open tab's filter (or the server search); not while a
        // dialog or the server form is open.
        if self.form.is_none() && self.confirm.is_none() && self.del_ask.is_none() && self.snip_edit.is_none() {
            let (f5, find) = ui.input_mut(|i| (i.consume_key(egui::Modifiers::NONE, egui::Key::F5), i.consume_key(egui::Modifiers::COMMAND, egui::Key::F)));
            if f5 && self.selected.is_some() {
                self.refresh_now(&ctx);
            }
            // Ctrl+1…6 switch tabs.
            if self.selected.is_some() {
                let picked = ui.input_mut(|i| TABS.iter().enumerate().find(|(n, _)| i.consume_key(egui::Modifiers::COMMAND, TAB_KEYS[*n])).map(|(_, t)| *t));
                if let Some(t) = picked {
                    self.tab = t;
                    self.list_open = false;
                }
            }
            if find {
                let target = match self.tab {
                    _ if self.list_open => "linux-host-search",
                    Tab::Processes if self.overview.is_some() => "linux-pfilter",
                    Tab::Services if self.overview.is_some() => "linux-sfilter",
                    Tab::Network if self.overview.is_some() => "linux-dfilter",
                    Tab::Logs => "linux-lfilter",
                    Tab::Command if self.cmd_out.is_some() && (self.cmd_lines > 1 || !self.out_filter.is_empty()) => "linux-ofilter",
                    _ => {
                        self.list_open = self.narrow;
                        "linux-host-search"
                    }
                };
                ctx.memory_mut(|m| m.request_focus(egui::Id::NULL.with(target)));
            }
        }

        // Host list: beside the page, or (a narrow pane, as in split view) instead of it, opened by
        // the server's name in the header. The fixed list took most of such a pane and the page ran
        // under it.
        if !self.narrow {
            self.list_open = false;
            egui::Panel::left("linux-hosts").resizable(true).default_size(230.0).min_size(170.0).frame(egui::Frame::new().fill(p.panel).inner_margin(10)).show(ui, |ui| self.host_list(ui, p, &ctx, actions));
        }

        egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg2).inner_margin(14)).show(ui, |ui| {
            if let Some(form) = self.form.as_mut() {
                let mut close = false;
                let mut save = false;
                // A short window scrolls to the Save button instead of cutting it off.
                egui::ScrollArea::vertical().id_salt("linux-form-scroll").auto_shrink(false).show(ui, |ui| form_ui(ui, p, form, &mut save, &mut close, self.save_req.is_some(), blocked));
                if close {
                    self.form = None;
                }
                if let (true, Some(f)) = (save, self.form.as_mut()) {
                    // Ctrl+Enter straight from the server field: an address still to split.
                    apply_ssh_paste(f);
                    // The Save button is off for a bad port, so this always has one.
                    if let Some(port) = parse_port(&f.port) {
                        f.err = None;
                        let mut body = json!({ "id": f.id, "name": f.name.trim(), "host": f.host.trim(), "port": port, "user": f.user.trim(),
                            "auth": if f.key { "key" } else { "password" }, "keyPath": f.key_path.trim(), "group": f.group.trim() });
                        if !f.secret.is_empty() || !f.keeps_secret() {
                            body["secret"] = json!(f.secret);
                        }
                        self.save_req = Some(backend::post(&ctx, "/linux/hosts", body));
                    }
                }
                return;
            }
            // A narrow pane shows the list in place of the page: asked for, or no server picked.
            let any = !self.hosts.is_empty() || self.error.is_some();
            if self.narrow && any && (self.list_open || self.host().is_none()) {
                // Esc goes back to the page (in the search box it empties the box first).
                if !blocked && self.search.is_empty() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    self.list_open = false;
                }
                self.host_list(ui, p, &ctx, actions);
                return;
            }
            let Some(h) = self.host().cloned() else {
                if self.hosts.is_empty() && self.hosts_req.is_none() {
                    let mut add = false;
                    crate::kit::empty_state(ui, p, "server", RichText::new(crate::i18n::t("Chưa có server nào")).family(crate::theme::semibold()).size(15.0), crate::i18n::t("Thêm một server SSH để xem CPU, bộ nhớ, dịch vụ, Docker và chạy lệnh."), |ui| {
                        add = ui.add(crate::kit::primary(crate::i18n::t("Thêm server"), p).min_size(egui::vec2(0.0, 30.0))).clicked();
                    });
                    if add {
                        self.form = Some(Form::blank());
                    }
                } else if self.hosts_req.is_some() {
                    crate::kit::loading(ui, p, crate::i18n::t("Đang tải…"));
                } else {
                    ui.centered_and_justified(|ui| ui.label(RichText::new(crate::i18n::t("Chọn hoặc thêm một server.")).color(p.fg2)));
                }
                return;
            };
            self.header(ui, p, &h, &ctx, actions);
            // Without an overview the error gets its own card below; with one it is a line.
            if let (Some(e), true) = (&self.error, self.overview.is_some()) {
                ui.add(egui::Label::new(RichText::new(crate::i18n::tf(e.clone())).color(bad(p))).wrap());
            }
            if let Some(n) = &self.note {
                ui.label(RichText::new(n).color(p.fg2));
            }
            for (what, host, _) in &self.act_req {
                ui.horizontal(|ui| {
                    crate::kit::spinner(ui, 12.0, p.accent);
                    // Started on another server: say which.
                    let text = match self.hosts.iter().find(|x| x["id"] == host.as_str()).and_then(|x| x["name"].as_str()) {
                        Some(n) if self.selected.as_deref() != Some(host.as_str()) => format!("{n}: {what}"),
                        _ => what.clone(),
                    };
                    ui.add(egui::Label::new(RichText::new(text).monospace().size(12.0).color(p.fg2)).truncate());
                });
            }
            ui.add_space(10.0);
            // Taken out while its tab draws (a copy of a big server's data every frame is slow) and
            // put back below.
            let Some(o) = self.overview.take() else {
                if self.overview_req.is_some() && !matches!(self.tab, Tab::Command | Tab::Logs) {
                    crate::kit::loading(ui, p, crate::i18n::t("Đang kết nối…"));
                } else if let Some(e) = self.error.clone() {
                    let red = Color32::from_rgb(0xcf, 0x22, 0x2e);
                    let mut retry = false;
                    // With auto refresh on, it is tried again by itself (less often each time).
                    let problem = conn_problem(&e);
                    let mut edit = false;
                    let auto_retry = (self.refresh > 0 && problem == ConnProblem::Network).then(|| retry_secs(self.refresh as u64, self.overview_fails));
                    egui::Frame::new().fill(crate::kit::mix(p.bg2, red, 0.07)).stroke(egui::Stroke::new(1.0, crate::kit::mix(p.border, red, 0.35))).corner_radius(10).inner_margin(egui::Margin::same(16)).show(ui, |ui| {
                        // As wide as the toolbar above it.
                        ui.set_width(ui.available_width());
                        ui.horizontal_top(|ui| {
                            let (r, _) = ui.allocate_exact_size(egui::vec2(36.0, 36.0), egui::Sense::hover());
                            // Dark themes: a stronger tile and a lighter red keep the icon readable.
                            ui.painter().rect_filled(r, 9.0, crate::kit::mix(p.bg2, red, if p.dark { 0.32 } else { 0.15 }));
                            crate::icons::paint(ui, r, "alert", 18.0, bad(p));
                            ui.add_space(6.0);
                            ui.vertical(|ui| {
                                ui.label(RichText::new(crate::i18n::t("Không kết nối được server")).family(crate::theme::semibold()).size(14.0).color(p.fg));
                                ui.add_space(2.0);
                                ui.add(egui::Label::new(RichText::new(crate::i18n::tf(e.clone())).size(12.5).color(p.fg2)).wrap());
                                ui.add_space(10.0);
                                ui.horizontal_wrapped(|ui| {
                                    retry = crate::kit::btn(ui, p, "refresh", crate::i18n::t("Thử lại")).clicked();
                                    edit = crate::kit::btn(ui, p, "edit", crate::i18n::t("Sửa")).clicked();
                                    // A changed host key already says what to do.
                                    let hint = match problem {
                                        ConnProblem::Network => crate::i18n::t("Kiểm tra địa chỉ, cổng và server SSH có đang chạy."),
                                        ConnProblem::Login => crate::i18n::t("Kiểm tra người dùng, mật khẩu hoặc private key."),
                                        ConnProblem::HostKey => "",
                                    };
                                    if !hint.is_empty() {
                                        ui.label(RichText::new(hint).size(12.0).color(p.fg3));
                                    }
                                });
                                if self.refresh > 0 && problem == ConnProblem::Login {
                                    ui.add_space(4.0);
                                    ui.add(egui::Label::new(RichText::new(crate::i18n::t("Không tự thử lại: đăng nhập sai nhiều lần có thể khiến server chặn máy này.")).size(12.0).color(p.fg3)).wrap());
                                }
                                if let Some(s) = auto_retry {
                                    ui.add_space(4.0);
                                    ui.label(RichText::new(crate::i18n::tf(format!("Tự thử lại sau khoảng {s} s."))).size(12.0).color(p.fg3));
                                }
                            });
                        });
                    });
                    if retry {
                        self.error = None;
                        self.load_overview(&ctx);
                    }
                    if edit {
                        self.form = Some(form_from_host(&h, false));
                    }
                }
                match self.tab {
                    Tab::Command => self.command_ui(ui, p, &ctx),
                    Tab::Logs => self.logs_ui(ui, p, &Value::Null, &ctx),
                    _ => {}
                }
                return;
            };
            match self.tab {
                Tab::Overview => {
                    let hist = self.selected.as_ref().and_then(|id| self.hist.get(id)).map(Vec::as_slice).unwrap_or(&[]);
                    let swap = self.selected.as_ref().and_then(|id| self.swap_hist.get(id)).map(Vec::as_slice).unwrap_or(&[]);
                    let title = format!("{} ({}@{})", h["name"].as_str().unwrap_or(""), h["user"].as_str().unwrap_or(""), h["host"].as_str().unwrap_or(""));
                    if let Some(a) = overview_ui(ui, p, &o, hist, swap, &title) {
                        self.open_alert(&ctx, a);
                    }
                }
                Tab::Processes => self.processes_ui(ui, p, &ctx),
                Tab::Services => self.services_ui(ui, p, &o, &ctx),
                Tab::Network => match network_ui(ui, p, &o, &mut self.docker_filter, &mut self.docker_q, &Dock { age: self.dock.as_ref().map(|d| d.1.elapsed().as_secs()), busy: self.dock_req.is_some(), err: self.dock_err.as_deref() }) {
                    Some(("sudo", _)) => self.load_dock(&ctx),
                    Some(("log", name)) => {
                        // Read through sudo: so are the logs.
                        self.log_sudo |= self.dock.is_some();
                        self.open_log(&ctx, LogKind::Docker, name);
                    }
                    Some(("shell", name)) => open_terminal(&ctx, &h, Some(&name), self.dock.is_some(), actions),
                    Some((verb, name)) => {
                        let d = o["docker"].as_array().and_then(|a| a.iter().find(|d| d["name"] == name.as_str())).cloned().unwrap_or(Value::Null);
                        self.ask(Confirm { sudo: self.dock.is_some(), ..docker_confirm(verb, &name, &d) });
                    }
                    None => {}
                },
                Tab::Logs => self.logs_ui(ui, p, &o, &ctx),
                Tab::Command => self.command_ui(ui, p, &ctx),
            }
            self.overview = Some(o);
        });
        self.confirm_ui(&ctx, p);
        self.delete_ui(&ctx, p);
        self.snippet_ui(&ctx, p);
        self.covered = covered(&ctx);
    }

    /// The saved servers: search, groups, pins and each server's menu.
    fn host_list(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, actions: &mut Vec<crate::Action>) {
        let (open, add) = crate::kit::section(ui, p, "linux-servers", crate::i18n::t("Danh sách server"), self.hosts.len(), true, Some(crate::i18n::t("Thêm server")));
        if add {
            if !self.form_blocks(ctx) {
                self.form = Some(Form::blank());
            }
        }
        // Folded: the chevron used to turn while the list stayed.
        if !open && !self.narrow {
            return;
        }
        ui.add_space(6.0);
        if self.hosts.is_empty() {
            if self.hosts_req.is_some() {
                crate::kit::skeleton(ui, p, 3);
            } else if let (Some(e), true) = (self.error.clone(), self.form.is_none()) {
                // The list itself failed to load: say so here, the main area has no server to show it.
                ui.add(egui::Label::new(RichText::new(crate::i18n::t("Không tải được danh sách server")).family(crate::theme::semibold()).color(bad(p))).wrap());
                ui.add(egui::Label::new(RichText::new(crate::i18n::tf(e)).size(12.0).color(p.fg2)).wrap());
                ui.add_space(6.0);
                if crate::kit::btn(ui, p, "refresh", crate::i18n::t("Thử lại")).clicked() {
                    self.error = None;
                    self.hosts_req = Some(backend::get(&ctx, "/linux/hosts"));
                }
            } else {
                ui.add(egui::Label::new(RichText::new(crate::i18n::t("Chưa có server nào. Bấm + để thêm server SSH.")).color(p.fg2)).wrap());
            }
        }
        let search_id = egui::Id::NULL.with("linux-host-search");
        if self.hosts.len() > 1 || !self.search.is_empty() {
            let r = ui.add(egui::TextEdit::singleline(&mut self.search).align(egui::Align2::LEFT_CENTER).id(search_id).hint_text(crate::i18n::t("Tìm… (Ctrl+F)")).desired_width(f32::INFINITY).min_size(egui::vec2(0.0, 30.0)));
            esc_clears(ui, &r, &mut self.search);
            ui.add_space(4.0);
        }
        let q = self.search.trim().to_lowercase();
        let rows = host_rows(&self.hosts, &self.pinned, &self.collapsed, &q);
        if rows.is_empty() && !q.is_empty() {
            ui.label(RichText::new(crate::i18n::t("Không có server nào khớp.")).size(12.5).color(p.fg3));
        }
        let mut pick = None;
        let mut toggle = None;
        let mut pin = None;
        let mut copy: Option<String> = None;
        let mut dup: Option<usize> = None;
        let mut edit: Option<usize> = None;
        let mut term: Option<usize> = None;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for row in &rows {
                let (i, is_pinned) = match row {
                    HostRow::Pinned(n) => {
                        ui.add_space(4.0);
                        group_header(ui, p, &crate::i18n::t("Đã ghim"), *n, "pin");
                        continue;
                    }
                    HostRow::Group(group, n, folded) => {
                        ui.add_space(4.0);
                        let label = if group.is_empty() { crate::i18n::t("Khác").to_string() } else { group.clone() };
                        let resp = group_header(ui, p, &label, *n, if *folded { "chevron-right" } else { "chevron-down" });
                        // While searching every match shows, folded group or not.
                        if resp.on_hover_text(if *folded { crate::i18n::t("Mở nhóm") } else { crate::i18n::t("Thu gọn nhóm") }).clicked() && q.is_empty() {
                            toggle = Some(group.clone());
                        }
                        continue;
                    }
                    HostRow::Host(i, pinned) => (*i, *pinned),
                };
                let h = &self.hosts[i];
                let id = h["id"].as_str().unwrap_or("");
                let on = self.selected.as_deref() == Some(id);
                // Server row: icon, name, user@host underneath.
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 40.0), egui::Sense::click());
                let row_bg = if on { p.sel } else if resp.hovered() { p.bg3 } else { p.panel };
                if on || resp.hovered() {
                    ui.painter().rect_filled(rect, 6.0, row_bg);
                }
                // On the selection fill the accent icon and grey address lose contrast: use fg / fg2.
                crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(rect.left() + 16.0, rect.center().y), egui::vec2(18.0, 18.0)), "server", 18.0, if on { p.fg } else { p.fg2 });
                crate::kit::focus_ring(ui, p, &resp, rect, 6.0);
                // Long names and addresses end in "…" inside a narrow list.
                let room = rect.width() - 40.0;
                let name = crate::kit::elide(ui, h["name"].as_str().unwrap_or(""), room, 13.0);
                let addr = crate::kit::elide(ui, &format!("{}@{}", h["user"].as_str().unwrap_or(""), h["host"].as_str().unwrap_or("")), room, 11.5);
                ui.painter().text(egui::pos2(rect.left() + 34.0, rect.top() + 12.0), egui::Align2::LEFT_CENTER, name, egui::FontId::proportional(13.0), p.fg);
                ui.painter().text(egui::pos2(rect.left() + 34.0, rect.top() + 28.0), egui::Align2::LEFT_CENTER, addr, egui::FontId::proportional(11.5), if on { p.fg2 } else { p.fg3 });
                // Connection dot on the icon, only for servers read in this session (nothing is probed).
                let state = self.conn.get(id).copied();
                if let Some(c) = state {
                    let at = egui::pos2(rect.left() + 23.0, rect.center().y + 6.0);
                    ui.painter().circle_filled(at, 4.6, row_bg);
                    ui.painter().circle_filled(at, 3.3, match c { Conn::Up => crate::kit::GREEN, Conn::Busy => warn(p), Conn::Down => crate::kit::RED });
                }
                let tip = format!("{}\n{}@{}:{}", h["name"].as_str().unwrap_or(""), h["user"].as_str().unwrap_or(""), h["host"].as_str().unwrap_or(""), h["port"].as_u64().unwrap_or(22));
                let resp = match state {
                    Some(Conn::Up) => resp.on_hover_text(format!("{tip}\n{}", crate::i18n::t("Đã kết nối"))),
                    Some(Conn::Busy) => resp.on_hover_text(format!("{tip}\n{}", crate::i18n::t("Đang kết nối…"))),
                    Some(Conn::Down) => resp.on_hover_text(format!("{tip}\n{}", crate::i18n::t("Không kết nối được server"))),
                    None => resp.on_hover_text(tip),
                };
                if resp.clicked() {
                    pick = Some(id.to_string());
                }
                // Right click: a terminal, pin, copy the address or ssh command, edit, delete.
                resp.context_menu(|ui| {
                    if ui.button("Terminal SSH").clicked() {
                        term = Some(i);
                        ui.close();
                    }
                    ui.separator();
                    if ui.button(if is_pinned { crate::i18n::t("Bỏ ghim") } else { crate::i18n::t("Ghim lên đầu") }).clicked() {
                        pin = Some(id.to_string());
                        ui.close();
                    }
                    ui.separator();
                    if ui.button(crate::i18n::t("Sao chép địa chỉ")).clicked() {
                        copy = Some(format!("{}@{}", h["user"].as_str().unwrap_or(""), h["host"].as_str().unwrap_or("")));
                        ui.close();
                    }
                    if ui.button(crate::i18n::t("Sao chép lệnh ssh")).clicked() {
                        copy = Some(ssh_command(h));
                        ui.close();
                    }
                    ui.separator();
                    if ui.button(crate::i18n::t("Nhân bản server…")).on_hover_text(crate::i18n::t("Mở form thêm server với thông tin của server này (trừ mật khẩu)")).clicked() {
                        dup = Some(i);
                        ui.close();
                    }
                    if ui.button(crate::i18n::t("Sửa")).clicked() {
                        edit = Some(i);
                        ui.close();
                    }
                    if ui.button(RichText::new(crate::i18n::t("Xoá server…")).color(bad(p))).clicked() {
                        self.del_ask = Some((id.to_string(), h["name"].as_str().unwrap_or("").to_string()));
                        ui.close();
                    }
                });
            }
        });
        if let Some(g) = toggle {
            if !self.collapsed.remove(&g) {
                self.collapsed.insert(g);
            }
            self.save_prefs();
        }
        if let Some(id) = pin {
            toggle_pin(&mut self.pinned, &id);
            self.save_prefs();
        }
        if let Some(text) = copy {
            ctx.copy_text(text.clone());
            crate::kit::toast(&ctx, crate::kit::Kind::Ok, crate::i18n::tf(format!("Đã sao chép: {text}")));
        }
        if let Some(h) = term.and_then(|i| self.hosts.get(i)) {
            open_terminal(&ctx, h, None, false, actions);
        }
        if (dup.is_some() || edit.is_some()) && self.form_blocks(ctx) {
            dup = None;
            edit = None;
        }
        if let Some(h) = edit.and_then(|i| self.hosts.get(i)).cloned() {
            // The form edits the server shown, so its result lands there too.
            self.select_host(&ctx, h["id"].as_str().unwrap_or("").to_string());
            self.form = Some(form_from_host(&h, false));
        }
        if let Some(h) = dup.and_then(|i| self.hosts.get(i)) {
            if h["hasSecret"].as_bool().unwrap_or(false) {
                crate::kit::toast(&ctx, crate::kit::Kind::Info, crate::i18n::t("Mật khẩu không được sao chép: nhập lại trước khi lưu."));
            }
            self.form = Some(form_from_host(h, true));
        }
        if let Some(id) = pick {
            // The form covered the page, so the click seemed to do nothing.
            if !self.form_blocks(ctx) {
                self.form = None;
                self.list_open = false;
                self.select_host(&ctx, id);
            }
        }
    }

    /// The confirmation of a kill / stop / restart; runs it on OK.
    fn confirm_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(c) = self.confirm.as_mut() else { return };
        let mut answer = None;
        let m = egui::Modal::new(egui::Id::NULL.with("linux-confirm")).frame(modal_frame(p)).show(ctx, |ui| {
            ui.set_width(modal_width(ctx, 500.0));
            ui.add(egui::Label::new(RichText::new(&c.title).family(crate::theme::semibold()).size(15.0).color(p.fg)).wrap());
            if c.run {
                // Why it is asked: a sentence, wrapped.
                ui.add(egui::Label::new(RichText::new(&c.detail).size(12.5).color(warn(p))).wrap());
            } else if !c.detail.is_empty() {
                ui.add(egui::Label::new(RichText::new(&c.detail).monospace().size(12.0).color(p.fg2)).truncate());
            }
            ui.add_space(10.0);
            ui.add(egui::Label::new(RichText::new(crate::i18n::tf(format!("Lệnh sẽ chạy trên server {}:", c.host_name))).size(12.0).color(p.fg3)).wrap());
            let cmd = match &c.alt {
                Some((_, alt, true)) => alt.clone(),
                _ => c.cmd.clone(),
            };
            egui::Frame::new().fill(p.bg2).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(8).show(ui, |ui| {
                ui.set_width(ui.available_width());
                // A pasted script scrolls: the buttons must stay on screen.
                egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(format!("{}{cmd}", if c.sudo { "sudo " } else { "" })).monospace().size(12.5).color(p.fg)).wrap());
                });
            });
            ui.add_space(6.0);
            if let Some((label, _, on)) = c.alt.as_mut() {
                ui.checkbox(on, *label);
            }
            ui.checkbox(&mut c.sudo, "sudo");
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                // Red only for what stops or removes something: starting a service is not a danger.
                if (if c.danger { crate::kit::danger_btn(ui, p, "", c.ok) } else { crate::kit::primary_btn(ui, p, "", c.ok) }).clicked() {
                    answer = Some(true);
                }
                if crate::kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked() {
                    answer = Some(false);
                }
            });
        });
        if m.should_close() && answer.is_none() {
            answer = Some(false);
        }
        match answer {
            Some(true) => {
                if let Some(c) = self.confirm.take() {
                    let cmd = match c.alt {
                        Some((_, alt, true)) => alt,
                        _ => c.cmd,
                    };
                    if c.run {
                        push_history(self.snips.history.entry(c.host.clone()).or_default(), &cmd);
                        self.save_snips();
                        self.hist_pos = None;
                        self.draft.clear();
                        self.run_on(ctx, c.host, cmd, c.sudo);
                    } else {
                        let guard = c.proc.map(|(pid, at)| kill_guard(pid, at.elapsed().as_secs()));
                        self.act(ctx, c.host, cmd, guard, c.sudo);
                    }
                }
            }
            Some(false) => self.confirm = None,
            None => {}
        }
    }

    /// "Xoá server": asks first, then removes it from the saved list (nothing runs on the server).
    fn delete_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some((id, name)) = self.del_ask.clone() else { return };
        let mut answer = None;
        let m = egui::Modal::new(egui::Id::NULL.with("linux-delete")).frame(modal_frame(p)).show(ctx, |ui| {
            ui.set_width(modal_width(ctx, 440.0));
            ui.add(egui::Label::new(RichText::new(crate::i18n::tf(format!("Xoá server {name}?"))).family(crate::theme::semibold()).size(15.0).color(p.fg)).wrap());
            ui.add_space(6.0);
            ui.add(egui::Label::new(RichText::new(crate::i18n::t("Server được bỏ khỏi danh sách cùng mật khẩu và lịch sử lệnh đã lưu. Không có gì thay đổi trên server.")).size(12.5).color(p.fg2)).wrap());
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if crate::kit::danger_btn(ui, p, "trash", crate::i18n::t("Xoá server")).clicked() {
                    answer = Some(true);
                }
                if crate::kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked() {
                    answer = Some(false);
                }
            });
        });
        if m.should_close() && answer.is_none() {
            answer = Some(false);
        }
        match answer {
            Some(true) => {
                self.del_ask = None;
                // Saving its open form would bring the server back.
                if self.form.as_ref().is_some_and(|f| f.id == id) {
                    self.form = None;
                }
                self.del_req = Some(backend::post(ctx, "/linux/hosts/delete", json!({ "id": id })));
                self.hosts.retain(|x| x["id"] != id.as_str());
                self.conn.remove(&id);
                self.hist.remove(&id);
                self.swap_hist.remove(&id);
                // Its Run command history goes with it (it was kept per server id, which is gone).
                if self.snips.history.remove(&id).is_some() {
                    self.save_snips();
                }
                if self.pinned.contains(&id) {
                    self.pinned.retain(|x| x != &id);
                    self.save_prefs();
                }
                if self.selected.as_deref() == Some(id.as_str()) {
                    self.reset_host_state();
                    self.selected = None;
                    self.overview = None;
                    self.error = None;
                    if self.cmd_req.is_none() {
                        self.cmd_out = None;
                        self.cmd_meta = None;
                    }
                }
            }
            Some(false) => self.del_ask = None,
            None => {}
        }
    }

    /// Adds or edits a saved command.
    fn snippet_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(e) = self.snip_edit.as_mut() else { return };
        let mut answer: Option<&str> = None;
        let m = egui::Modal::new(egui::Id::NULL.with("linux-snippet")).frame(modal_frame(p)).show(ctx, |ui| {
            ui.set_width(modal_width(ctx, 520.0));
            ui.label(RichText::new(if e.index.is_some() { crate::i18n::t("Sửa lệnh đã lưu") } else { crate::i18n::t("Lưu lệnh") }).family(crate::theme::semibold()).size(15.0).color(p.fg));
            ui.add_space(8.0);
            ui.label(RichText::new(crate::i18n::t("Tên")).size(12.0).color(p.fg2));
            let r = ui.add(egui::TextEdit::singleline(&mut e.name).align(egui::Align2::LEFT_CENTER).hint_text(crate::i18n::t("Ví dụ: Dung lượng thư mục log")).desired_width(f32::INFINITY).min_size(egui::vec2(0.0, 30.0)));
            if e.name.is_empty() && !r.has_focus() && !r.lost_focus() && ui.memory(|m| m.focused().is_none()) {
                r.request_focus();
            }
            ui.add_space(6.0);
            ui.label(RichText::new(crate::i18n::t("Lệnh")).size(12.0).color(p.fg2));
            ui.add(egui::TextEdit::multiline(&mut e.cmd).font(egui::TextStyle::Monospace).desired_rows(3).desired_width(f32::INFINITY));
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                let enter = ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter));
                let can = !e.cmd.trim().is_empty();
                if ui.add_enabled(can, crate::kit::primary(crate::i18n::t("Lưu"), p).min_size(egui::vec2(0.0, 30.0))).on_hover_text("Ctrl+Enter").clicked() || (enter && can) {
                    answer = Some("save");
                }
                if crate::kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked() {
                    answer = Some("cancel");
                }
                if e.index.is_some() {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // Two clicks: a saved command is gone for good once deleted.
                        let label = if e.del_armed { crate::i18n::t("Bấm lần nữa để xoá") } else { crate::i18n::t("Xoá") };
                        if crate::kit::btn(ui, p, "trash", label).clicked() {
                            if e.del_armed {
                                answer = Some("delete");
                            } else {
                                e.del_armed = true;
                            }
                        }
                    });
                }
            });
        });
        if m.should_close() && answer.is_none() {
            answer = Some("cancel");
        }
        match answer {
            Some("save") => {
                if let Some(e) = self.snip_edit.take() {
                    upsert_snippet(&mut self.snips.snippets, e.index, &e.name, &e.cmd);
                    self.save_snips();
                }
            }
            Some("delete") => {
                if let Some(i) = self.snip_edit.take().and_then(|e| e.index) {
                    if i < self.snips.snippets.len() {
                        self.snips.snippets.remove(i);
                        self.save_snips();
                    }
                }
            }
            Some(_) => self.snip_edit = None,
            None => {}
        }
    }

    fn header(&mut self, ui: &mut egui::Ui, p: &Palette, h: &Value, ctx: &egui::Context, actions: &mut Vec<crate::Action>) {
        let tabs = [(Tab::Overview, crate::i18n::t("Tổng quan")), (Tab::Processes, crate::i18n::t("Tiến trình")), (Tab::Services, crate::i18n::t("Dịch vụ")), (Tab::Network, crate::i18n::t("Mạng & Docker")), (Tab::Logs, crate::i18n::t("Nhật ký")), (Tab::Command, crate::i18n::t("Chạy lệnh"))];
        let name = h["name"].as_str().unwrap_or("").to_string();
        let addr = format!("{}@{}:{}", h["user"].as_str().unwrap_or(""), h["host"].as_str().unwrap_or(""), h["port"].as_u64().unwrap_or(22));
        // The tabs share the row with the name and buttons when there is room; otherwise they get
        // their own row below.
        let measure = |ui: &egui::Ui, t: &str, font: egui::FontId| ui.fonts_mut(|f| f.layout_no_wrap(t.to_string(), font, p.fg).size().x);
        let tabs_w: f32 = tabs.iter().map(|(_, t)| measure(ui, t, egui::FontId::new(13.0, crate::theme::semibold())) + 26.0).sum::<f32>() + 8.0;
        let name_w = measure(ui, &name, egui::FontId::new(14.5, crate::theme::bold()));
        // Buttons on the right: Terminal SSH, Edit, refresh, more, with spacing.
        // A narrow pane has icons only, without the keyboard help.
        let narrow = self.narrow;
        let buttons_w: f32 = if narrow { 144.0 } else { 340.0 };
        // The connection pill (about 110 px) shows once the server has been read in this session.
        let state = self.selected.as_ref().and_then(|id| self.conn.get(id)).copied();
        let state = state.filter(|_| !narrow || ui.available_width() >= 340.0);
        let badge_w = if state.is_some() { 110.0 } else { 0.0 };
        let one_row = ui.available_width() >= name_w + 150.0 + badge_w + tabs_w + buttons_w;
        row(ui, false, |ui| {
            let name_room = (ui.available_width() - buttons_w - badge_w).max(60.0);
            // Measured in the bold font it is drawn in; the address is on its hover too, for a
            // window too narrow to show it.
            let short_name = crate::kit::elide_with(&name, name_room, |t| measure(ui, t, egui::FontId::new(14.5, crate::theme::bold())));
            if narrow {
                // No list beside the page: the name opens it.
                let short = crate::kit::elide(ui, &name, (name_room - 58.0).max(24.0), 13.0);
                if crate::kit::btn(ui, p, "server", &short).on_hover_text(format!("{name}\n{addr}\n{}", crate::i18n::t("Bấm để đổi server"))).clicked() {
                    self.list_open = true;
                }
            } else {
                ui.add(egui::Label::new(RichText::new(short_name).family(crate::theme::bold()).size(14.5).color(p.fg))).on_hover_text(format!("{name}\n{addr}"));
            }
            conn_badge(ui, p, state, self.overview_ok_at.filter(|_| self.overview.is_some()).map(|t| t.elapsed().as_secs()), self.refresh);
            let room = if one_row { 150.0f32.max(ui.available_width() - tabs_w - buttons_w - 12.0) } else { ui.available_width() - buttons_w };
            let short = crate::kit::elide(ui, &addr, room.min(260.0), 12.5);
            if !short.is_empty() && !narrow {
                ui.label(RichText::new(short).size(12.5).color(p.fg3)).on_hover_text(&addr);
            }
            if one_row {
                ui.add_space(12.0);
                crate::kit::tabs(ui, p, &mut self.tab, &tabs);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // Less used actions go in a menu so the tabs keep their room. Every button on
                // this row is 30 px tall, outlined like Edit.
                let more = crate::kit::btn(ui, p, "chevron-down", "").on_hover_text(crate::i18n::t("Thêm"));
                let mut wt = false;
                let mut delete = false;
                let mut refresh = self.refresh;
                egui::Popup::menu(&more).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                    ui.set_min_width(250.0);
                    ui.label(RichText::new(crate::i18n::t("Tự làm mới")).size(12.0).color(p.fg2));
                    let labels: Vec<(u32, String)> = REFRESH.iter().map(|&s| (s, refresh_label(s))).collect();
                    let items: Vec<(u32, &str)> = labels.iter().map(|(s, l)| (*s, l.as_str())).collect();
                    crate::kit::seg(ui, p, &mut refresh, &items);
                    ui.add_space(4.0);
                    ui.separator();
                    if ui.button(crate::i18n::t("Mở ssh trong Windows Terminal")).clicked() {
                        wt = true;
                        ui.close();
                    }
                    ui.separator();
                    if ui.button(RichText::new(crate::i18n::t("Xoá server…")).color(bad(p))).clicked() {
                        delete = true;
                        ui.close();
                    }
                });
                if refresh != self.refresh {
                    self.refresh = refresh;
                    self.save_prefs();
                }
                if crate::kit::btn(ui, p, "refresh", "").on_hover_text(crate::i18n::t("Làm mới (F5)")).clicked() {
                    self.refresh_now(ctx);
                }
                if !narrow {
                    crate::kit::btn(ui, p, "keyboard", "").on_hover_text(shortcuts_text());
                }
                if delete {
                    if let Some(id) = self.selected.clone() {
                        self.del_ask = Some((id, name.clone()));
                    }
                }
                let (edit, term) = if narrow {
                    let edit = crate::kit::btn(ui, p, "edit", "").on_hover_text(crate::i18n::t("Sửa server"));
                    (edit, crate::kit::btn(ui, p, "terminal", ""))
                } else {
                    let edit = crate::kit::btn(ui, p, "edit", crate::i18n::t("Sửa"));
                    (edit, ui.add(crate::kit::primary("Terminal SSH", p).min_size(egui::vec2(0.0, 30.0))))
                };
                if edit.clicked() {
                    self.form = Some(form_from_host(h, false));
                }
                if term.on_hover_text(crate::i18n::t("Mở phiên ssh trong tab Terminal của DevSuite")).clicked() {
                    open_terminal(ctx, h, None, false, actions);
                }
                if wt {
                    // wt.exe splits its line on `;` and cmd.exe runs `&`, `|`, `^`…: only a target made of
                    // plain characters is passed to them, after `--` so it is never an ssh option.
                    match ssh_target(h) {
                        Some(target) => {
                            let port = h["port"].as_u64().unwrap_or(22).to_string();
                            let mut args = vec!["ssh".to_string(), "-p".into(), port];
                            // The server's key too, when its path is plain (see above).
                            if let Some(k) = plain_key_path(h) {
                                args.extend(["-i".to_string(), k]);
                            }
                            args.extend(["--".to_string(), target]);
                            let wt = std::process::Command::new("wt.exe").args(&args).spawn();
                            if wt.is_err() {
                                let _ = std::process::Command::new("cmd.exe").args(["/c", "start"]).args(&args).spawn();
                            }
                        }
                        None => crate::kit::toast(ctx, crate::kit::Kind::Error, crate::i18n::t("Tên người dùng hoặc địa chỉ server có ký tự không dùng được cho ssh.")),
                    }
                }
            });
        });
        if !one_row {
            ui.add_space(6.0);
            if ui.available_width() >= tabs_w {
                crate::kit::tabs(ui, p, &mut self.tab, &tabs);
            } else {
                // Narrower than the bar: two rows of three, rather than labels cut to three letters.
                for half in tabs.chunks(3) {
                    crate::kit::seg_fill(ui, p, &mut self.tab, half);
                }
            }
        }
    }

    /// Every process (not just the overview's top 30), sortable by column and filterable.
    fn processes_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        let q = self.pfilter.trim().to_lowercase();
        let mut rows: Vec<&Proc> = self.procs.iter().filter(|x| proc_matches(x, &q)).collect();
        sort_procs(&mut rows, self.psort, self.pdesc);
        // BusyBox's ps has no CPU / memory columns.
        let basic = !self.procs.is_empty() && self.procs.iter().all(|x| x.cpu.is_none());
        let mut refresh = false;
        let mut copy_tsv = false;
        row(ui, false, |ui| {
            let w = (ui.available_width() * 0.45).clamp(140.0, 280.0);
            let r = ui.add(egui::TextEdit::singleline(&mut self.pfilter).align(egui::Align2::LEFT_CENTER).id(egui::Id::NULL.with("linux-pfilter")).hint_text(crate::i18n::t("Lọc theo lệnh, người dùng, PID…")).desired_width(w));
            esc_clears(ui, &r, &mut self.pfilter);
            let (shown, total) = (rows.len(), self.procs.len());
            let count = ui.label(RichText::new(crate::i18n::tf(format!("{shown} / {total} tiến trình"))).size(12.0).color(p.fg3));
            // What the filtered processes use together (all php-fpm workers, one user's jobs…).
            if !q.is_empty() && !basic && !rows.is_empty() {
                let (cpu, mem, rss) = proc_totals(&rows);
                let text = format!("Σ CPU {cpu:.1}% · MEM {mem:.1}% · RSS {}", crate::onedrive::fmt_size(rss));
                let why = crate::i18n::t("Tổng của các tiến trình đang hiện (theo bộ lọc)");
                // A narrow pane keeps the refresh and copy buttons: the totals go on the count's hover.
                if ui.available_width() >= 300.0 {
                    ui.label(RichText::new(&text).size(12.0).color(p.fg2)).on_hover_text(why);
                } else {
                    count.on_hover_text(format!("{text}\n{why}"));
                }
            }
            if self.procs_req.is_some() {
                crate::kit::spinner(ui, 12.0, p.accent);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                refresh = crate::kit::btn(ui, p, "refresh", "").on_hover_text(crate::i18n::t("Làm mới (F5)")).clicked();
                // The rows shown, in their order, to paste in a spreadsheet or a ticket.
                let r = ui.add_enabled(!rows.is_empty(), |ui: &mut egui::Ui| crate::kit::btn(ui, p, "copy", ""));
                if r.on_hover_text(crate::i18n::t("Sao chép bảng đang hiện (TSV, dán vào Excel)")).clicked() {
                    copy_tsv = true;
                }
            });
        });
        if copy_tsv {
            ctx.copy_text(procs_tsv(&rows));
            crate::kit::toast(ctx, crate::kit::Kind::Ok, crate::i18n::tf(format!("Đã sao chép {} tiến trình", rows.len())));
        }
        if let Some(e) = &self.procs_err {
            ui.add(egui::Label::new(RichText::new(crate::i18n::tf(e.clone())).color(bad(p))).wrap());
        }
        if basic {
            ui.label(RichText::new(crate::i18n::t("ps của server này (BusyBox) không có cột CPU và bộ nhớ.")).size(12.0).color(p.fg3));
        }
        ui.add_space(4.0);
        if self.procs.is_empty() && self.procs_req.is_some() {
            crate::kit::skeleton(ui, p, 8);
            return;
        }
        if rows.is_empty() && !self.procs.is_empty() {
            ui.label(RichText::new(crate::i18n::t("Không có tiến trình nào khớp bộ lọc.")).size(12.5).color(p.fg2));
            ui.add_space(4.0);
        }
        // Nothing was read (the error is above): no empty table under it.
        if self.procs.is_empty() && self.procs_err.is_some() {
            if refresh {
                self.procs_err = None;
                self.load_procs(ctx);
            }
            return;
        }
        let (by, desc) = (self.psort, self.pdesc);
        let mut kill: Option<(u32, String)> = None;
        let mut pcopy: Option<String> = None;
        let mut target = self.menu_proc.take();
        let mut sort_click = None;
        let cols = proc_cols(ui.available_width() - 24.0, basic);
        let warn_c = warn(p);
        card(ui, p, |ui| {
            // The table's own default stops at 800 px: on a tall window it fills the pane instead.
            let avail = ui.available_height();
            let mut tb = TableBuilder::new(ui).id_salt("linux-procs").striped(true).cell_layout(egui::Layout::left_to_right(egui::Align::Center)).min_scrolled_height(60.0).max_scroll_height((avail - 32.0).max(60.0));
            for c in &cols {
                tb = tb.column(match c {
                    PCol::Pid => Column::exact(64.0),
                    PCol::User => Column::exact(96.0).clip(true),
                    PCol::Cpu | PCol::Mem => Column::exact(64.0),
                    PCol::Rss => Column::exact(84.0),
                    PCol::Time => Column::exact(96.0).clip(true),
                    PCol::Cmd => Column::remainder().clip(true),
                    PCol::Act => Column::exact(28.0),
                });
            }
            tb.header(28.0, |mut h| {
                for c in &cols {
                    let (t, s) = match c {
                        PCol::Pid => ("PID", Some(PSort::Pid)),
                        PCol::User => (crate::i18n::t("Người dùng"), Some(PSort::User)),
                        PCol::Cpu => ("CPU %", Some(PSort::Cpu)),
                        PCol::Mem => ("MEM %", Some(PSort::Mem)),
                        PCol::Rss => ("RSS", Some(PSort::Rss)),
                        PCol::Time => (crate::i18n::t("Đã chạy"), None),
                        PCol::Cmd => (crate::i18n::t("Lệnh"), Some(PSort::Cmd)),
                        PCol::Act => ("", None),
                    };
                    h.col(|ui| {
                        let on = s == Some(by);
                        let text = if on { format!("{t} {}", if desc { "↓" } else { "↑" }) } else { t.to_string() };
                        let r = ui.add(egui::Label::new(RichText::new(text).family(crate::theme::semibold()).color(if on { p.accent } else { p.fg2 })).truncate().sense(if s.is_some() { egui::Sense::click() } else { egui::Sense::hover() }));
                        if r.clicked() {
                            sort_click = s;
                        }
                    });
                }
            })
            .body(|body| {
                body.rows(30.0, rows.len(), |mut row| {
                    let x = rows[row.index()];
                    for c in &cols {
                        row.col(|ui| match c {
                            PCol::Pid => {
                                ui.label(x.pid.to_string());
                            }
                            PCol::User => {
                                ui.add(egui::Label::new(&x.user).truncate());
                            }
                            PCol::Cpu => {
                                let hot = x.cpu.is_some_and(|v| v >= 50.0);
                                ui.label(RichText::new(x.cpu.map_or("—".into(), |v| format!("{v:.1}"))).color(if hot { warn_c } else { p.fg }));
                            }
                            PCol::Mem => {
                                let hot = x.mem.is_some_and(|v| v >= 20.0);
                                ui.label(RichText::new(x.mem.map_or("—".into(), |v| format!("{v:.1}"))).color(if hot { warn_c } else { p.fg }));
                            }
                            PCol::Rss => {
                                ui.label(x.rss.map_or("—".into(), crate::onedrive::fmt_size));
                            }
                            PCol::Time => {
                                ui.add(egui::Label::new(RichText::new(&x.time).color(p.fg2)).truncate());
                            }
                            PCol::Cmd => {
                                // Right click copies the command line or the PID.
                                let r = ui.add(egui::Label::new(RichText::new(&x.cmd).monospace()).truncate().sense(egui::Sense::click())).on_hover_text(&x.cmd);
                                if r.secondary_clicked() {
                                    target = Some(x.clone());
                                }
                                r.context_menu(|ui| {
                                    let Some(x) = &target else { return };
                                    if ui.button(crate::i18n::t("Sao chép lệnh")).clicked() {
                                        pcopy = Some(x.cmd.clone());
                                        ui.close();
                                    }
                                    if ui.button(crate::i18n::t("Sao chép PID")).clicked() {
                                        pcopy = Some(x.pid.to_string());
                                        ui.close();
                                    }
                                });
                            }
                            PCol::Act => {
                                if crate::kit::icon_btn(ui, p, "stop", crate::i18n::t("Dừng")).clicked() {
                                    kill = Some((x.pid, x.cmd.clone()));
                                }
                            }
                        });
                    }
                });
            });
        });
        self.menu_proc = target;
        if let Some(text) = pcopy {
            ctx.copy_text(text.clone());
            crate::kit::toast(ctx, crate::kit::Kind::Ok, crate::i18n::tf(format!("Đã sao chép: {text}")));
        }
        if let Some(s) = sort_click {
            if s == self.psort {
                self.pdesc = !self.pdesc;
            } else {
                self.psort = s;
                // Numbers start biggest first, names A to Z.
                self.pdesc = matches!(s, PSort::Cpu | PSort::Mem | PSort::Rss);
            }
        }
        if let Some((pid, cmd)) = kill {
            self.ask(Confirm {
                title: crate::i18n::tf(format!("Dừng tiến trình {pid}?")),
                detail: cmd,
                ok: crate::i18n::t("Dừng"),
                danger: true,
                cmd: format!("kill {pid}"),
                sudo: true,
                alt: Some((crate::i18n::t("Buộc dừng ngay (SIGKILL, kill -9)"), format!("kill -9 {pid}"), false)),
                host: String::new(),
                host_name: String::new(),
                run: false,
                proc: self.procs_read.map(|at| (pid, at)),
            });
        }
        if refresh {
            self.procs_err = None;
            self.load_procs(ctx);
        }
    }

    fn services_ui(&mut self, ui: &mut egui::Ui, p: &Palette, o: &Value, ctx: &egui::Context) {
        let all: &[Value] = o["services"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        row(ui, true, |ui| {
            let w = (ui.available_width() * 0.34).clamp(140.0, 260.0);
            let r = ui.add(egui::TextEdit::singleline(&mut self.filter).align(egui::Align2::LEFT_CENTER).id(egui::Id::NULL.with("linux-sfilter")).hint_text(crate::i18n::t("Lọc dịch vụ…")).desired_width(w));
            esc_clears(ui, &r, &mut self.filter);
            // How many units each state has, so a failed one is seen without picking the filter.
            let n = |st: SvcState| all.iter().filter(|s| svc_matches(s, "", st)).count();
            let labels = [format!("{} {}", crate::i18n::t("Tất cả"), all.len()), format!("active {}", n(SvcState::Active)), format!("failed {}", n(SvcState::Failed)), format!("inactive {}", n(SvcState::Inactive))];
            crate::kit::seg(ui, p, &mut self.svc_state, &[(SvcState::All, labels[0].as_str()), (SvcState::Active, labels[1].as_str()), (SvcState::Failed, labels[2].as_str()), (SvcState::Inactive, labels[3].as_str())]);
        });
        ui.add_space(4.0);
        if all.is_empty() {
            let help = if o["systemd"].as_bool().unwrap_or(true) { crate::i18n::t("Không đọc được danh sách dịch vụ.") } else { crate::i18n::t("Server này không dùng systemd (ví dụ Alpine với OpenRC).") };
            crate::kit::empty_state(ui, p, "settings", RichText::new(crate::i18n::t("Không có dịch vụ")).family(crate::theme::semibold()), help, |_| {});
            return;
        }
        let f = self.filter.trim().to_lowercase();
        let svcs: Vec<&Value> = all.iter().filter(|s| svc_matches(s, &f, self.svc_state)).collect();
        if svcs.is_empty() {
            ui.label(RichText::new(crate::i18n::t("Không có dịch vụ nào khớp bộ lọc.")).size(12.5).color(p.fg2));
            ui.add_space(4.0);
        }
        let mut act: Option<(String, &str)> = None;
        let mut target = self.menu_svc.take();
        // The description is left out first when there is no room (it shows on hover instead).
        let wide = ui.available_width() >= 900.0;
        // A very narrow pane gets one menu button instead of five icons.
        let compact = ui.available_width() < 500.0;
        let (good_c, bad_c, warn_c) = (good(p), bad(p), warn(p));
        card(ui, p, |ui| {
            let avail = ui.available_height();
            let mut tb = TableBuilder::new(ui).id_salt("linux-services").striped(true).cell_layout(egui::Layout::left_to_right(egui::Align::Center)).min_scrolled_height(60.0).max_scroll_height((avail - 32.0).max(60.0));
            tb = if wide { tb.column(Column::exact(230.0).clip(true)) } else { tb.column(Column::remainder().at_least(120.0).clip(true)) };
            // Compact: the state alone says enough ("running" is active).
            if !compact {
                tb = tb.column(Column::exact(80.0));
            }
            tb = tb.column(Column::exact(80.0));
            if wide {
                tb = tb.column(Column::remainder().clip(true));
            }
            tb.column(Column::exact(if compact { 40.0 } else { icons_width(5) }))
                .header(28.0, |mut h| {
                    let mut titles = vec![crate::i18n::t("Tên")];
                    if !compact {
                        titles.push("Active");
                    }
                    titles.push(crate::i18n::t("Trạng thái"));
                    if wide {
                        titles.push(crate::i18n::t("Mô tả"));
                    }
                    titles.push("");
                    for t in titles {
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
                        let desc = s["desc"].as_str().unwrap_or("");
                        row.col(|ui| {
                            let r = ui.add(egui::Label::new(RichText::new(&name).family(crate::theme::semibold())).truncate());
                            if !wide && !desc.is_empty() {
                                r.on_hover_text(desc);
                            }
                        });
                        if !compact {
                            row.col(|ui| {
                                let c = match active {
                                    "active" => good_c,
                                    "failed" => bad_c,
                                    _ => p.fg3,
                                };
                                ui.label(RichText::new(active).color(c));
                            });
                        }
                        row.col(|ui| {
                            let sub = s["sub"].as_str().unwrap_or("");
                            let c = match sub {
                                "running" => good_c,
                                "failed" => bad_c,
                                "exited" | "dead" => p.fg3,
                                _ => warn_c,
                            };
                            ui.label(RichText::new(sub).color(c));
                        });
                        if wide {
                            row.col(|ui| {
                                ui.add(egui::Label::new(RichText::new(desc).color(p.fg2)).truncate());
                            });
                        }
                        row.col(|ui| {
                            // The four used most in the row when there is room, the others (or
                            // all) in the menu beside them.
                            ui.horizontal(|ui| {
                                for a in SVC_ROW.into_iter().filter(|_| !compact) {
                                    // Starting a running unit or stopping a stopped one does nothing.
                                    let why = svc_action_blocked(a, active);
                                    let tip = why.map_or_else(|| verb_tip(a).to_string(), |w| format!("{}\n{w}", verb_tip(a)));
                                    if ui.add_enabled(why.is_none(), |ui: &mut egui::Ui| crate::kit::icon_btn(ui, p, verb_icon(a), &tip)).clicked() {
                                        act = Some((name.clone(), a));
                                    }
                                }
                                let more = crate::kit::icon_btn(ui, p, "more", crate::i18n::t("Thao tác"));
                                if more.clicked() {
                                    target = Some((name.clone(), active.to_string()));
                                }
                                egui::Popup::menu(&more).show(|ui| {
                                    let Some((name, active)) = &target else { return };
                                    ui.set_min_width(170.0);
                                    for a in SVC_MENU.into_iter().filter(|a| compact || !SVC_ROW.contains(a)) {
                                        // At start-up: apart from what acts at once.
                                        if a == "enable" {
                                            ui.separator();
                                        }
                                        let why = svc_action_blocked(a, active);
                                        let r = ui.add_enabled(why.is_none(), egui::Button::new(verb_tip(a)).frame_when_inactive(false).min_size(egui::vec2(170.0, 24.0)));
                                        let r = match why {
                                            Some(w) => r.on_disabled_hover_text(w),
                                            None => r,
                                        };
                                        if r.clicked() {
                                            act = Some((name.clone(), a));
                                        }
                                    }
                                });
                            });
                        });
                    });
                });
        });
        self.menu_svc = target;
        if let Some((name, a)) = act {
            match a {
                // Read-only: status in Run command, the unit's journal in Logs.
                // One command at a time: a second one would drop the first one's output.
                "status" if self.cmd_req.is_some() => crate::kit::toast(ctx, crate::kit::Kind::Info, crate::i18n::t("Một lệnh khác đang chạy: đợi nó xong rồi thử lại.")),
                "status" => self.run(ctx, format!("systemctl status --no-pager -n 30 -- {}", sh_quote(&format!("{name}.service"))), false),
                "log" => self.open_log(ctx, LogKind::Journal, name),
                _ => {
                    let desc = all.iter().find(|s| s["name"] == name.as_str()).and_then(|s| s["desc"].as_str()).unwrap_or("").to_string();
                    let (title, ok) = match a {
                        "start" => (crate::i18n::tf(format!("Khởi động dịch vụ {name}?")), crate::i18n::t("Khởi động")),
                        "stop" => (crate::i18n::tf(format!("Dừng dịch vụ {name}?")), crate::i18n::t("Dừng dịch vụ")),
                        "reload" => (crate::i18n::tf(format!("Nạp lại cấu hình của {name}?")), crate::i18n::t("Nạp lại")),
                        "enable" => (crate::i18n::tf(format!("Cho {name} tự chạy khi server khởi động?")), crate::i18n::t("Bật tự chạy")),
                        "disable" => (crate::i18n::tf(format!("Không cho {name} tự chạy khi server khởi động nữa?")), crate::i18n::t("Tắt tự chạy")),
                        _ => (crate::i18n::tf(format!("Khởi động lại dịch vụ {name}?")), crate::i18n::t("Khởi động lại")),
                    };
                    // Both only change what happens at start-up: now as well, behind the checkbox.
                    let alt = match a {
                        "enable" => Some((crate::i18n::t("Khởi động luôn bây giờ (--now)"), service_cmd("enable --now", &name), false)),
                        "disable" => Some((crate::i18n::t("Dừng luôn bây giờ (--now); nếu không, dịch vụ còn chạy tới khi được dừng"), service_cmd("disable --now", &name), false)),
                        _ => None,
                    };
                    let danger = matches!(a, "stop" | "restart" | "disable");
                    self.ask(Confirm { title, detail: desc, ok, danger, cmd: service_cmd(a, &name), sudo: true, alt, host: String::new(), host_name: String::new(), run: false, proc: None });
                }
            }
        }
    }

    /// The selected server's Run command history, oldest first.
    fn cmd_history(&self) -> &[String] {
        self.selected.as_ref().and_then(|id| self.snips.history.get(id)).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Puts `text` in the command field with the cursor at its end.
    fn set_cmd(&mut self, ctx: &egui::Context, text: String) {
        let n = text.chars().count();
        self.cmd = text;
        let id = egui::Id::NULL.with(CMD_ID);
        let mut st = egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
        st.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(n))));
        st.store(ctx, id);
    }

    /// Runs a typed command on the selected server, kept in its history; one that can delete,
    /// stop or reboot something is shown in full and asked first.
    fn submit(&mut self, ctx: &egui::Context, c: String, s: bool) {
        if let Some(what) = risky(&c) {
            self.ask(risky_confirm(c, &what, s));
        } else {
            if let Some(sel) = self.selected.clone() {
                push_history(self.snips.history.entry(sel).or_default(), &c);
                self.save_snips();
            }
            self.hist_pos = None;
            self.draft.clear();
            self.run(ctx, c, s);
        }
    }

    fn command_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        let mut go = false;
        let id = egui::Id::NULL.with(CMD_ID);
        // ↑ / ↓ in the field walk this server's history, like a shell.
        if ui.memory(|m| m.has_focus(id)) {
            let (up, down) = ui.input_mut(|i| (i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp), i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown)));
            if up || down {
                let hist = self.cmd_history().to_vec();
                let next = hist_step(hist.len(), self.hist_pos, up);
                if next != self.hist_pos {
                    if self.hist_pos.is_none() {
                        self.draft = self.cmd.clone();
                    }
                    self.hist_pos = next;
                    let text = next.map_or_else(|| self.draft.clone(), |i| hist[i].clone());
                    self.set_cmd(ctx, text);
                }
            }
        }
        let mut pick: Option<String> = None;
        let mut edit: Option<SnipEdit> = None;
        let mut clear_hist = false;
        let mut save_snip = false;
        let mut starters = false;
        // Out of `self` while the menu is drawn (the menu also reads the history through `self`).
        let mut snip_q = std::mem::take(&mut self.snip_q);
        let armed = self.hist_clear_armed;
        let mut arm = false;
        let mut menu_open = false;
        row(ui, false, |ui| {
            let picker = crate::kit::btn(ui, p, "history", "").on_hover_text(crate::i18n::t("Lệnh đã lưu và lịch sử (↑ / ↓ trong ô lệnh)"));
            menu_open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&picker));
            egui::Popup::menu(&picker).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                let w = modal_width(ctx, 460.0);
                ui.set_width(w);
                // One filter for both lists: by name or command.
                ui.add(egui::TextEdit::singleline(&mut snip_q).align(egui::Align2::LEFT_CENTER).hint_text(crate::i18n::t("Lọc lệnh đã lưu và lịch sử…")).desired_width(f32::INFINITY));
                ui.add_space(4.0);
                let q = snip_q.trim().to_lowercase();
                egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(crate::i18n::t("LỆNH ĐÃ LƯU")).size(11.0).family(crate::theme::semibold()).color(p.fg2));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button(crate::i18n::t("+ Thêm")).clicked() {
                                edit = Some(SnipEdit { index: None, name: String::new(), cmd: self.cmd.trim().to_string(), del_armed: false });
                                ui.close();
                            }
                        });
                    });
                    if self.snips.snippets.is_empty() {
                        ui.label(RichText::new(crate::i18n::t("Chưa có lệnh nào được lưu.")).size(12.0).color(p.fg3));
                        // The menu stays open and shows them.
                        starters = crate::kit::btn(ui, p, "plus", crate::i18n::t("Thêm lệnh mẫu")).on_hover_text(crate::i18n::t("Các lệnh chỉ đọc hay dùng: ổ đĩa, bộ nhớ, log, cổng, lịch chạy…")).clicked();
                    } else if !q.is_empty() && !self.snips.snippets.iter().any(|s| snip_matches(s, &q)) {
                        ui.label(RichText::new(crate::i18n::t("Không có lệnh đã lưu nào khớp.")).size(12.0).color(p.fg3));
                    }
                    for (i, s) in self.snips.snippets.iter().enumerate().filter(|(_, s)| snip_matches(s, &q)) {
                        ui.horizontal(|ui| {
                            let e = crate::kit::btn(ui, p, "edit", "").on_hover_text(crate::i18n::t("Sửa"));
                            let room = ui.available_width();
                            let label = format!("{}  ·  {}", crate::kit::elide(ui, &s.name, room * 0.4, 13.0), s.cmd.lines().next().unwrap_or(""));
                            let r = ui.add(egui::Button::new(RichText::new(crate::kit::elide(ui, &label, room - 16.0, 13.0)).color(p.fg)).frame(false).min_size(egui::vec2(room, 30.0)));
                            if r.on_hover_text(&s.cmd).clicked() {
                                pick = Some(s.cmd.clone());
                                ui.close();
                            }
                            if e.clicked() {
                                edit = Some(SnipEdit { index: Some(i), name: s.name.clone(), cmd: s.cmd.clone(), del_armed: false });
                                ui.close();
                            }
                        });
                    }
                    ui.add_space(6.0);
                    ui.separator();
                    let hist = self.cmd_history();
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(crate::i18n::t("LỊCH SỬ TRÊN SERVER NÀY")).size(11.0).family(crate::theme::semibold()).color(p.fg2));
                        if !hist.is_empty() {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                // Two clicks; the menu stays open between them.
                                if armed {
                                    if ui.small_button(RichText::new(crate::i18n::t("Bấm lần nữa để xoá")).color(bad(p))).clicked() {
                                        clear_hist = true;
                                        ui.close();
                                    }
                                } else if ui.small_button(crate::i18n::t("Xoá lịch sử")).clicked() {
                                    arm = true;
                                }
                            });
                        }
                    });
                    if hist.is_empty() {
                        ui.label(RichText::new(crate::i18n::t("Chưa chạy lệnh nào.")).size(12.0).color(p.fg3));
                    } else if !q.is_empty() && !hist.iter().any(|c| c.to_lowercase().contains(&q)) {
                        ui.label(RichText::new(crate::i18n::t("Không có lệnh nào khớp trong lịch sử.")).size(12.0).color(p.fg3));
                    }
                    for c in hist.iter().rev().filter(|c| q.is_empty() || c.to_lowercase().contains(&q)) {
                        let r = ui.add(egui::Button::new(RichText::new(crate::kit::elide(ui, c, w - 24.0, 12.5)).monospace().size(12.5).color(p.fg)).frame(false).min_size(egui::vec2(w - 8.0, 26.0)));
                        if r.on_hover_text(c).clicked() {
                            pick = Some(c.clone());
                            ui.close();
                        }
                    }
                });
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add_enabled(self.cmd_req.is_none() && !self.cmd.trim().is_empty(), crate::kit::primary(crate::i18n::t("Chạy"), p).min_size(egui::vec2(0.0, 30.0))).clicked() {
                    go = true;
                }
                if crate::kit::btn(ui, p, "save", "").on_hover_text(crate::i18n::t("Lưu thành lệnh mẫu")).clicked() {
                    save_snip = true;
                }
                ui.checkbox(&mut self.sudo, "sudo");
                let r = ui.add(egui::TextEdit::singleline(&mut self.cmd).id(id).hint_text(crate::i18n::t("Lệnh shell, ví dụ: df -h")).font(egui::TextStyle::Monospace).desired_width(ui.available_width()).min_size(egui::vec2(0.0, 30.0)).align(egui::Align2::LEFT_CENTER));
                if r.changed() {
                    self.hist_pos = None;
                }
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    go = true;
                    // Ready for the next command, like a shell (a risky one opens its question).
                    if risky(&self.cmd).is_none() {
                        r.request_focus();
                    }
                }
            });
        });
        self.snip_q = snip_q;
        // The armed "clear" falls back when the menu closes.
        self.hist_clear_armed = (armed || arm) && menu_open && !clear_hist;
        if let Some(c) = pick {
            self.hist_pos = None;
            self.set_cmd(ctx, c);
            ctx.memory_mut(|m| m.request_focus(id));
        }
        if save_snip {
            edit = Some(SnipEdit { index: None, name: String::new(), cmd: self.cmd.trim().to_string(), del_armed: false });
        }
        if edit.is_some() {
            self.snip_edit = edit;
        }
        if clear_hist {
            if let Some(sel) = &self.selected {
                self.snips.history.remove(sel);
                self.save_snips();
            }
        }
        if go && !self.cmd.trim().is_empty() && self.cmd_req.is_none() {
            let (c, s) = (self.cmd.trim().to_string(), self.sudo);
            self.submit(ctx, c, s);
        }
        ui.add_space(6.0);
        let mut stop = false;
        if self.cmd_req.is_some() {
            row(ui, false, |ui| {
                crate::kit::spinner(ui, 12.0, p.accent);
                ui.label(RichText::new(crate::i18n::t("Đang chạy…")).color(p.fg2));
                // The spinner repaints, so the time counts up.
                if let Some(m) = &self.cmd_meta {
                    let secs = format!("{} s", m.started.elapsed().as_secs());
                    let text = foreign_host(self.selected.as_deref(), &m.host, &m.host_name).map_or(secs.clone(), |h| format!("{secs} · {h}"));
                    let short = crate::kit::elide(ui, &text, (ui.available_width() - 120.0).max(40.0), 12.0);
                    ui.label(RichText::new(short).size(12.0).color(p.fg3)).on_hover_text(&text);
                }
                // `tail -f` and the like never end: without this the tab stayed busy to the time limit.
                stop = crate::kit::btn(ui, p, "stop", crate::i18n::t("Dừng chờ")).on_hover_text(crate::i18n::t("Không chờ kết quả nữa; lệnh có thể vẫn chạy tiếp trên server")).clicked();
            });
        }
        if stop {
            self.cmd_req = None;
            if let Some(m) = self.cmd_meta.as_mut() {
                m.took = Some(m.started.elapsed());
            }
            self.show_stopped();
        }
        // "Chạy lại": the last command again, on the server it ran on (only while that one is shown).
        let again: Option<(String, bool)> = self.cmd_meta.as_ref().filter(|m| self.selected.as_deref() == Some(m.host.as_str()) && !m.cmd.trim().is_empty()).map(|m| (m.cmd.clone(), m.sudo));
        let mut rerun: Option<(String, bool)> = None;
        let mut toggle_wrap = false;
        let wrap_lines = !self.no_wrap;
        let narrow = self.narrow;
        if let Some(o) = &self.cmd_out {
            // -1: no exit code came back (connection lost, time limit); null: ended by a signal, or
            // cut for its size.
            let code = o["code"].as_i64();
            let stopped = o["stopped"] == true;
            let cut = o["truncated"] == true;
            let (status, status_c) = match code {
                _ if stopped => (crate::i18n::t("Đã dừng chờ").to_string(), warn(p)),
                Some(0) => ("exit 0".to_string(), good(p)),
                Some(-1) => (crate::i18n::t("Lỗi").to_string(), bad(p)),
                Some(c) => (format!("exit {c}"), bad(p)),
                None => ("exit ?".to_string(), warn(p)),
            };
            // Filtered: only the matching lines are shown, copied and saved.
            let q = self.out_filter.trim().to_lowercase();
            if !q.is_empty() && self.out_cache.as_ref().is_none_or(|c| c.0 != q) {
                self.out_cache = Some((q.clone(), filter_lines(&self.cmd_text, &q)));
            }
            let filtered: Option<&str> = if q.is_empty() { None } else { self.out_cache.as_ref().map(|c| c.1.as_str()) };
            let text: &str = filtered.unwrap_or(&self.cmd_text);
            let mut copy = false;
            // Ctrl+S saves the output (the Logs tab has its own).
            let keys_free = self.confirm.is_none() && self.del_ask.is_none() && self.snip_edit.is_none();
            let mut save = keys_free && !text.is_empty() && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::S));
            // The narrow row below has no room for the name, but another server's output needs it.
            if let Some(h) = self.cmd_meta.as_ref().filter(|_| narrow).and_then(|m| foreign_host(self.selected.as_deref(), &m.host, &m.host_name)) {
                ui.add(egui::Label::new(RichText::new(h).size(12.0).family(crate::theme::semibold()).color(warn(p))).truncate());
            }
            row(ui, false, |ui| {
                ui.label(RichText::new(status).family(crate::theme::semibold()).color(status_c));
                let n = self.cmd_lines;
                let lines = if filtered.is_some() { crate::i18n::tf(format!("{} / {n} dòng chữ", text.lines().count())) } else { crate::i18n::tf(format!("{n} dòng kết quả")) };
                ui.label(RichText::new(lines).size(12.0).color(p.fg3));
                // How long it took and where it ran: the server may have been switched since.
                // (No room in a narrow pane.)
                if let Some(m) = self.cmd_meta.as_ref().filter(|_| !narrow) {
                    let mut meta = m.took.map(fmt_took).unwrap_or_default();
                    if !m.host_name.is_empty() {
                        meta = if meta.is_empty() { m.host_name.clone() } else { format!("{meta} · {}", m.host_name) };
                    }
                    if !meta.is_empty() {
                        // A long server name must not push the run-again, copy and save buttons
                        // and the filter (about 370 px) off the row.
                        let room = (ui.available_width() - 370.0).max(40.0);
                        let short = crate::kit::elide(ui, &meta, room, 12.0);
                        let r = ui.label(RichText::new(&short).size(12.0).color(p.fg3));
                        if short != meta {
                            r.on_hover_text(&meta);
                        }
                    }
                }
                let busy = self.cmd_req.is_some();
                let r = ui.add_enabled(!busy && again.is_some(), |ui: &mut egui::Ui| crate::kit::btn(ui, p, "refresh", ""));
                let r = if busy {
                    r.on_disabled_hover_text(crate::i18n::t("Đang chạy…"))
                } else if again.is_none() {
                    r.on_disabled_hover_text(crate::i18n::t("Lệnh này đã chạy trên server khác"))
                } else {
                    r.on_hover_text(crate::i18n::t("Chạy lại lệnh này"))
                };
                if r.clicked() {
                    rerun = again.clone();
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let empty = text.is_empty();
                    save |= ui.add_enabled(!empty, |ui: &mut egui::Ui| crate::kit::btn(ui, p, "download", "")).on_hover_text(crate::i18n::t("Lưu kết quả ra file… (Ctrl+S)")).clicked();
                    copy = ui.add_enabled(!empty, |ui: &mut egui::Ui| crate::kit::btn(ui, p, "copy", "")).on_hover_text(crate::i18n::t("Sao chép kết quả")).clicked();
                    toggle_wrap = wrap_btn(ui, p, wrap_lines);
                    // Only worth it once there is something to search.
                    if self.cmd_lines > 1 || !self.out_filter.is_empty() {
                        let r = ui.add(egui::TextEdit::singleline(&mut self.out_filter).id(egui::Id::NULL.with("linux-ofilter")).hint_text(crate::i18n::t("Lọc kết quả…")).desired_width((ui.available_width() * 0.5).clamp(120.0, 240.0).min((ui.available_width() - 24.0).max(40.0))).min_size(egui::vec2(0.0, 30.0)).align(egui::Align2::LEFT_CENTER));
                        esc_clears(ui, &r, &mut self.out_filter);
                        r.on_hover_text("Ctrl+F");
                    }
                });
            });
            if copy {
                ctx.copy_text(text.to_string());
                crate::kit::toast(ctx, crate::kit::Kind::Ok, crate::i18n::t("Đã sao chép kết quả"));
            }
            if save {
                // Named after the command shown, not what has been typed in the field since.
                let (host, ran) = self.cmd_meta.as_ref().map(|m| (m.host_name.clone(), m.cmd.clone())).unwrap_or_else(|| (String::new(), self.cmd.clone()));
                save_text(ctx, &save_name(&host, &ran, "txt"), text);
            }
            if filtered == Some("") {
                ui.label(RichText::new(crate::i18n::t("Không có dòng nào khớp bộ lọc.")).size(12.5).color(p.fg2));
            }
            if cut {
                ui.label(RichText::new(crate::i18n::t("Kết quả chưa đủ: vượt 16 MB, hoặc lệnh đã thoát mà việc chạy nền vẫn còn ghi ra.")).size(12.0).color(warn(p)));
            }
            // A huge output shows its end (like a terminal); copy and save still take all of it.
            let (mut tail, clipped) = clip_tail(text, OUT_SHOW_MAX);
            if clipped {
                ui.label(RichText::new(crate::i18n::tf(format!("Kết quả quá dài: chỉ hiện {} cuối. Sao chép hoặc lưu để lấy toàn bộ.", crate::onedrive::fmt_size(tail.len() as u64)))).size(12.0).color(warn(p)));
            }
            // While filtering, the hits are marked in the lines shown.
            let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap: f32| {
                let mut job = output_job(buf.as_str(), &q, false, egui::TextStyle::Monospace.resolve(ui.style()), p);
                job.wrap.max_width = if wrap_lines { wrap } else { f32::INFINITY };
                ui.fonts_mut(|f| f.layout_job(job))
            };
            card(ui, p, |ui| {
                egui::ScrollArea::both().id_salt("linux-cmd-out").auto_shrink(false).show(ui, |ui| {
                    let mut te = egui::TextEdit::multiline(&mut tail).font(egui::TextStyle::Monospace).text_color(p.fg).desired_width(f32::INFINITY).frame(egui::Frame::NONE);
                    if !q.is_empty() || !wrap_lines {
                        te = te.layouter(&mut layouter);
                    }
                    ui.add(te);
                });
            });
        } else if self.cmd_req.is_none() {
            crate::kit::empty_state(ui, p, "terminal", RichText::new(crate::i18n::t("Chưa chạy lệnh nào.")).family(crate::theme::semibold()), crate::i18n::t("Gõ lệnh rồi bấm Enter. ↑ / ↓ gọi lại lệnh đã chạy trên server này; nút đồng hồ mở lệnh đã lưu."), |ui| {
                if self.snips.snippets.is_empty() {
                    starters |= crate::kit::btn(ui, p, "plus", crate::i18n::t("Thêm lệnh mẫu")).on_hover_text(crate::i18n::t("Các lệnh chỉ đọc hay dùng: ổ đĩa, bộ nhớ, log, cổng, lịch chạy…")).clicked();
                }
            });
        }
        if starters {
            add_starters(&mut self.snips.snippets);
            self.save_snips();
            crate::kit::toast(ctx, crate::kit::Kind::Ok, crate::i18n::t("Đã thêm lệnh mẫu: mở bằng nút đồng hồ bên trái ô lệnh"));
        }
        if toggle_wrap {
            self.no_wrap = !self.no_wrap;
            self.save_prefs();
        }
        if let Some((c, s)) = rerun {
            if self.cmd_req.is_none() {
                self.sudo = s;
                self.submit(ctx, c, s);
            }
        }
    }

    /// The end of a log file, a unit's journal or a container's log; Follow re-reads it every 3 s.
    fn logs_ui(&mut self, ui: &mut egui::Ui, p: &Palette, o: &Value, ctx: &egui::Context) {
        // `go` opens the typed target; `again` re-reads the open one (the field may hold a
        // half-typed other one).
        let mut go = false;
        let mut again = false;
        row(ui, true, |ui| {
            let before = self.log_kind;
            crate::kit::seg(ui, p, &mut self.log_kind, &[(LogKind::File, "File"), (LogKind::Journal, "journalctl"), (LogKind::Docker, "Docker")]);
            if self.log_kind != before {
                self.log_text.clear();
                self.log_hint.clear();
                self.log_err = None;
                self.log_req = None;
                self.log_at = None;
                self.log_open = None;
                self.log_follow = false;
                self.log_paused = false;
                self.log_pending = None;
            }
            let k = self.log_kind as usize;
            let hint = match self.log_kind {
                LogKind::File => crate::i18n::t("Đường dẫn file, ví dụ /var/log/syslog"),
                LogKind::Journal => crate::i18n::t("Unit, ví dụ nginx (trống: toàn bộ journal)"),
                LogKind::Docker => crate::i18n::t("Tên container"),
            };
            let r = ui.add(egui::TextEdit::singleline(&mut self.log_targets[k]).align(egui::Align2::LEFT_CENTER).hint_text(hint).font(egui::TextStyle::Monospace).desired_width(ui.available_width().clamp(160.0, 320.0)));
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                go = true;
            }
            // Common files, or this server's services / containers.
            let more = crate::kit::btn(ui, p, "chevron-down", "").on_hover_text(crate::i18n::t("Gợi ý"));
            let mut chosen = None;
            egui::Popup::menu(&more).show(|ui| {
                egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                    for s in log_suggestions(self.log_kind, o) {
                        if ui.button(RichText::new(&s).monospace()).clicked() {
                            chosen = Some(s);
                            ui.close();
                        }
                    }
                });
            });
            if let Some(s) = chosen {
                self.log_targets[k] = s;
                go = true;
            }
            // The count and its unit stay on one line.
            keep_together(ui, 124.0);
            let before_n = self.log_lines;
            egui::ComboBox::from_id_salt("linux-log-n").width(70.0).selected_text(self.log_lines.to_string()).show_ui(ui, |ui| {
                for n in [100, 200, 500, 1000, 2000] {
                    ui.selectable_value(&mut self.log_lines, n, n.to_string());
                }
            });
            ui.label(crate::i18n::t("dòng"));
            // An open log is read again with the new count, as with a new time window.
            if self.log_lines != before_n && self.log_at.is_some() {
                again = true;
            }
            // A time window: the journal and docker logs can filter by time, a file cannot.
            let timed = self.log_kind != LogKind::File;
            let before_since = self.log_since;
            let label = LOG_SINCE.iter().find(|(m, _)| *m == self.log_since).map_or("", |(_, l)| crate::i18n::t(l));
            // A nested ui never wraps by itself: it would run off the right edge.
            keep_together(ui, 130.0);
            let r = ui.add_enabled_ui(timed, |ui| {
                egui::ComboBox::from_id_salt("linux-log-since").width(100.0).selected_text(if timed { label } else { crate::i18n::t("Mọi lúc") }).show_ui(ui, |ui| {
                    for (m, l) in LOG_SINCE {
                        ui.selectable_value(&mut self.log_since, m, crate::i18n::t(l));
                    }
                });
            });
            if timed {
                r.response.on_hover_text(crate::i18n::t("Chỉ đọc nhật ký trong khoảng thời gian này"));
            } else {
                r.response.on_disabled_hover_text(crate::i18n::t("File log được đọc theo số dòng, không lọc theo thời gian"));
            }
            // A new window is read at once (when there is something to read).
            if timed && self.log_since != before_since && log_cmd(self.log_kind, self.log_target(), self.log_lines).is_some() {
                again = true;
            }
            // Room between a checkbox's label and the next box, or it reads as that one's.
            ui.checkbox(&mut self.log_sudo, "sudo");
            ui.add_space(8.0);
            // Ticked with nothing open yet: opens the typed log.
            if ui.checkbox(&mut self.log_follow, crate::i18n::t("Theo dõi")).on_hover_text(crate::i18n::t("Đọc lại mỗi 3 giây")).changed() && self.log_follow && self.log_open.is_none() {
                go = true;
            }
            let ready = log_cmd(self.log_kind, &self.log_targets[k], self.log_lines).is_some();
            if ui.add_enabled(ready && self.log_req.is_none(), crate::kit::primary(crate::i18n::t("Xem"), p).min_size(egui::vec2(0.0, 30.0))).clicked() {
                go = true;
            }
        });
        if go || again {
            self.log_err = None;
            // Asked for by hand: shown when it arrives, not parked behind the pause.
            self.log_paused = false;
            self.log_pending = None;
            // The typed target, from now on.
            let typed = &self.log_targets[self.log_kind as usize];
            if go && log_cmd(self.log_kind, typed, self.log_lines).is_some() {
                // Another log: the old one's lines must not stand (or be saved) under its name.
                if other_log(self.log_open.as_deref(), typed) {
                    self.log_text.clear();
                    self.log_hint.clear();
                }
                self.log_open = None;
            }
            self.load_log(ctx);
        }
        ui.add_space(4.0);
        // F8 pauses / resumes the view; Ctrl+S saves what is shown.
        let keys_free = self.confirm.is_none() && self.del_ask.is_none() && self.snip_edit.is_none();
        let (pause_key, save_key) = if keys_free {
            ui.input_mut(|i| (i.consume_key(egui::Modifiers::NONE, egui::Key::F8), i.consume_key(egui::Modifiers::COMMAND, egui::Key::S)))
        } else {
            (false, false)
        };
        let q = self.log_filter.trim().to_lowercase();
        // Owned: a resume below replaces the text it was made from.
        let shown: String = if q.is_empty() && self.log_level == 0 { self.log_text.clone() } else { filter_log(&self.log_text, &q, self.log_level) };
        let mut copy = false;
        let mut save = save_key && !self.log_text.is_empty();
        let mut pause = pause_key && !self.log_text.is_empty();
        let mut toggle_wrap = false;
        let wrap_lines = !self.no_wrap;
        let mut buttons = |me: &mut Self, ui: &mut egui::Ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let has = !me.log_text.is_empty();
                save |= ui.add_enabled(has, |ui: &mut egui::Ui| crate::kit::btn(ui, p, "download", "")).on_hover_text(crate::i18n::t("Lưu ra file… (Ctrl+S)")).clicked();
                copy = ui.add_enabled(has, |ui: &mut egui::Ui| crate::kit::btn(ui, p, "copy", "")).on_hover_text(crate::i18n::t("Sao chép các dòng đang hiện")).clicked();
                toggle_wrap = wrap_btn(ui, p, wrap_lines);
                let (icon, tip) = if me.log_paused { ("play", crate::i18n::t("Tiếp tục cập nhật (F8)")) } else { ("pause", crate::i18n::t("Tạm dừng: giữ nguyên nội dung đang xem (F8)")) };
                pause |= ui.add_enabled(has || me.log_paused, |ui: &mut egui::Ui| crate::kit::btn(ui, p, icon, "")).on_hover_text(tip).clicked();
                if me.log_paused {
                    let text = if me.log_pending.is_some() { crate::i18n::t("Đã tạm dừng · có dữ liệu mới") } else { crate::i18n::t("Đã tạm dừng") };
                    // Elided in a narrow pane rather than drawn over the filter on its left.
                    let short = crate::kit::elide(ui, text, (ui.available_width() - 8.0).max(0.0), 12.0);
                    let r = ui.label(RichText::new(&short).size(12.0).color(warn(p)));
                    if short != text {
                        r.on_hover_text(text);
                    }
                }
            });
        };
        let narrow = self.narrow;
        row(ui, false, |ui| {
            let r = ui.add(egui::TextEdit::singleline(&mut self.log_filter).align(egui::Align2::LEFT_CENTER).id(egui::Id::NULL.with("linux-lfilter")).hint_text(crate::i18n::t("Lọc…")).desired_width((ui.available_width() * 0.3).clamp(120.0, 240.0)));
            esc_clears(ui, &r, &mut self.log_filter);
            crate::kit::seg(ui, p, &mut self.log_level, &[(0, crate::i18n::t("Tất cả")), (1, crate::i18n::t("Cảnh báo")), (2, crate::i18n::t("Lỗi"))]);
            if !narrow {
                buttons(self, ui);
            }
        });
        // A narrow pane has no room for the buttons beside the filter: a row of their own.
        if narrow {
            row(ui, false, |ui| buttons(self, ui));
        }
        // The line count and the command share a line: in the row above, the count ran under the
        // buttons of a narrow window.
        let cmd = log_cmd_since(self.log_kind, self.log_target(), self.log_lines, self.log_since);
        if cmd.is_some() || !self.log_text.is_empty() {
            ui.horizontal(|ui| {
                if self.log_req.is_some() {
                    crate::kit::spinner(ui, 12.0, p.accent);
                }
                if !self.log_text.is_empty() {
                    let (n, total) = (shown.lines().count(), self.log_text.lines().count());
                    ui.label(RichText::new(crate::i18n::tf(format!("{n} / {total} dòng chữ"))).size(12.0).color(p.fg2));
                }
                if let Some(cmd) = cmd {
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(RichText::new(format!("{}{cmd}", if self.log_sudo { "sudo " } else { "" })).monospace().size(11.5).color(p.fg3)).truncate());
                }
            });
        }
        if toggle_wrap {
            self.no_wrap = !self.no_wrap;
            self.save_prefs();
        }
        if copy {
            ctx.copy_text(shown.to_string());
            crate::kit::toast(ctx, crate::kit::Kind::Ok, crate::i18n::tf(format!("Đã sao chép {} dòng", shown.lines().count())));
        }
        if save {
            let base = self.log_target().trim().rsplit('/').next().unwrap_or("").to_string();
            let name = save_name(self.host().and_then(|h| h["name"].as_str()).unwrap_or(""), if base.is_empty() { "journal" } else { &base }, "log");
            save_text(ctx, &name, &shown);
        }
        if pause {
            self.log_paused = !self.log_paused;
            if !self.log_paused {
                if let Some((out, hint)) = self.log_pending.take() {
                    self.log_text = out;
                    self.log_hint = hint;
                }
            }
        }
        if let Some(e) = &self.log_err {
            ui.add(egui::Label::new(RichText::new(crate::i18n::tf(e.clone())).color(bad(p))).wrap());
        }
        if !self.log_hint.is_empty() {
            ui.add(egui::Label::new(RichText::new(&self.log_hint).size(12.0).color(warn(p))).wrap());
        }
        // The usual reason a log does not open: one click instead of ticking sudo and reading again.
        let denied = needs_sudo(self.log_err.as_deref().unwrap_or("")) || needs_sudo(&self.log_hint);
        if denied && !self.log_sudo && self.log_req.is_none() && crate::kit::btn(ui, p, "refresh", crate::i18n::t("Thử lại với sudo")).clicked() {
            self.log_sudo = true;
            self.log_err = None;
            self.log_hint.clear();
            self.load_log(ctx);
        }
        ui.add_space(4.0);
        if self.log_text.is_empty() && self.log_req.is_none() {
            if self.log_err.is_none() {
                // Read and empty is not the same as not read yet.
                let (title, help) = if self.log_at.is_some() {
                    (crate::i18n::t("Nhật ký trống"), crate::i18n::t("Lệnh đọc chạy được nhưng không có dòng nào."))
                } else {
                    (crate::i18n::t("Chưa mở nhật ký nào"), crate::i18n::t("Chọn file log, unit systemd hoặc container Docker rồi bấm Xem."))
                };
                crate::kit::empty_state(ui, p, "log", RichText::new(title).family(crate::theme::semibold()), help, |_| {});
            }
            return;
        }
        if shown.is_empty() && !self.log_text.is_empty() {
            ui.label(RichText::new(crate::i18n::t("Không có dòng nào khớp bộ lọc.")).size(12.5).color(p.fg2));
            return;
        }
        // A huge log shows its end, as command output does; copy and save still take all of it.
        let (tail, clipped) = clip_tail(&shown, OUT_SHOW_MAX);
        if clipped {
            ui.label(RichText::new(crate::i18n::tf(format!("Kết quả quá dài: chỉ hiện {} cuối. Sao chép hoặc lưu để lấy toàn bộ.", crate::onedrive::fmt_size(tail.len() as u64)))).size(12.0).color(warn(p)));
        }
        // Errors red, warnings amber, filter hits marked; selectable so lines can be copied.
        let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap: f32| {
            let mut job = output_job(buf.as_str(), &q, true, egui::FontId::monospace(12.0), p);
            job.wrap.max_width = if wrap_lines { wrap } else { f32::INFINITY };
            ui.fonts_mut(|f| f.layout_job(job))
        };
        card(ui, p, |ui| {
            egui::ScrollArea::both().id_salt("linux-log").auto_shrink(false).stick_to_bottom(true).show(ui, |ui| {
                let mut text = tail;
                ui.add(egui::TextEdit::multiline(&mut text).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY).frame(egui::Frame::NONE).layouter(&mut layouter));
            });
        });
    }
}

/// `blocked`: a dialog or menu is open over the form, so Esc and Ctrl+Enter are not for it.
fn form_ui(ui: &mut egui::Ui, p: &Palette, f: &mut Form, save: &mut bool, close: &mut bool, busy: bool, blocked: bool) {
    ui.label(RichText::new(if f.id.is_empty() { crate::i18n::t("Thêm server SSH") } else { crate::i18n::t("Sửa server") }).family(crate::theme::semibold()).size(18.0));
    ui.add_space(8.0);
    let before = (f.values().0.map(str::to_string), f.key);
    // Only as wide as its fields need, not the whole of a big window.
    ui.set_max_width(ui.available_width().min(560.0));
    card(ui, p, |ui| {
        // Inputs shrink with a narrow window instead of running past the card.
        let w = (ui.available_width() - 150.0).clamp(140.0, 320.0);
        // What is typed after "Lưu" is not in the save, and goes when it closes the form.
        if busy {
            ui.disable();
        }
        ui.spacing_mut().interact_size.y = 30.0;
        egui::Grid::new("linux-form").num_columns(2).spacing([14.0, 10.0]).show(ui, |ui| {
            ui.label(crate::i18n::t("Tên hiển thị"));
            ui.add(egui::TextEdit::singleline(&mut f.name).align(egui::Align2::LEFT_CENTER).hint_text(crate::i18n::t("tuỳ chọn")).desired_width(w));
            ui.end_row();
            ui.label(crate::i18n::t("Máy chủ"));
            let r = ui
                .horizontal(|ui| {
                    let r = ui.add(egui::TextEdit::singleline(&mut f.host).align(egui::Align2::LEFT_CENTER).hint_text(crate::i18n::t("192.168.1.10 hoặc server.example.com")).desired_width(w - 36.0));
                    ssh_config_menu(ui, p, f);
                    r
                })
                .inner;
            // A pasted "user@host:port" or whole ssh command fills user, port and key too (on
            // paste or when leaving the field, never while typing).
            let pasted = r.changed() && ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Paste(_))));
            if (pasted || r.lost_focus()) && apply_ssh_paste(f) {
                crate::kit::toast(ui.ctx(), crate::kit::Kind::Info, crate::i18n::t("Đã tách địa chỉ thành máy chủ, người dùng và cổng."));
            }
            r.on_hover_text(crate::i18n::t("Có thể dán user@host:port hoặc cả lệnh ssh"));
            ui.end_row();
            ui.label(crate::i18n::t("Cổng"));
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut f.port).align(egui::Align2::LEFT_CENTER).hint_text("22").desired_width(80.0f32.min(w)));
                if parse_port(&f.port).is_none() {
                    let text = crate::i18n::t("Cổng phải là số từ 1 đến 65535");
                    let short = crate::kit::elide(ui, text, (w + 24.0 - 90.0).max(20.0), 12.0);
                    ui.label(RichText::new(short).size(12.0).color(bad(p))).on_hover_text(text);
                }
            });
            ui.end_row();
            ui.label(crate::i18n::t("Người dùng"));
            ui.add(egui::TextEdit::singleline(&mut f.user).align(egui::Align2::LEFT_CENTER).desired_width(w));
            ui.end_row();
            ui.label(crate::i18n::t("Đăng nhập bằng"));
            ui.horizontal(|ui| {
                ui.radio_value(&mut f.key, false, crate::i18n::t("Mật khẩu"));
                ui.add_space(10.0);
                ui.radio_value(&mut f.key, true, "Private key");
            });
            ui.end_row();
            if f.key {
                ui.label(crate::i18n::t("Tệp khoá"));
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut f.key_path).align(egui::Align2::LEFT_CENTER).hint_text("C:\\Users\\me\\.ssh\\id_ed25519").desired_width(w - 36.0));
                    if crate::kit::btn(ui, p, "folder", "").on_hover_text(crate::i18n::t("Chọn file khoá…")).clicked() {
                        let mut d = rfd::FileDialog::new().set_title(crate::i18n::t("Chọn file khoá…"));
                        // ssh keeps its keys there.
                        if let Some(dir) = std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join(".ssh")).filter(|d| d.is_dir()) {
                            d = d.set_directory(dir);
                        }
                        if let Some(picked) = d.pick_file() {
                            f.key_path = picked.display().to_string();
                        }
                    }
                });
                ui.end_row();
            }
            ui.label(if f.key { "Passphrase" } else { crate::i18n::t("Mật khẩu") });
            let keeps = f.keeps_secret();
            ui.add(egui::TextEdit::singleline(&mut f.secret).align(egui::Align2::LEFT_CENTER).password(true).hint_text(if keeps { crate::i18n::t("đã lưu (để trống để giữ nguyên)") } else { "" }).desired_width(w));
            ui.end_row();
            ui.label(crate::i18n::t("Nhóm"));
            ui.add(egui::TextEdit::singleline(&mut f.group).align(egui::Align2::LEFT_CENTER).hint_text(crate::i18n::t("Production / Staging (tuỳ chọn)")).desired_width(w));
            ui.end_row();
        });
        ui.add_space(4.0);
        ui.add(egui::Label::new(RichText::new(crate::i18n::t("Mật khẩu được mã hoá bằng Windows DPAPI: chỉ tài khoản Windows này giải mã được.")).size(12.0).color(p.fg3)).wrap());
    });
    let ready = !f.host.trim().is_empty() && !f.user.trim().is_empty() && parse_port(&f.port).is_some();
    // Ctrl+Enter saves, Esc cancels.
    let (enter, esc) = if blocked { (false, false) } else { ui.input_mut(|i| (i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter), i.key_pressed(egui::Key::Escape))) };
    // Editing goes on (typed, pasted, deleted, a key picked): the question about unsaved changes
    // starts over.
    if before != (f.values().0.map(str::to_string), f.key) {
        f.leave_armed = false;
    }
    ui.horizontal(|ui| {
        if ui.add_enabled(!busy && ready, crate::kit::primary(crate::i18n::t("Lưu"), p).min_size(egui::vec2(0.0, 30.0))).on_hover_text("Ctrl+Enter").on_disabled_hover_text(if busy { crate::i18n::t("Đang lưu…") } else { crate::i18n::t("Cần máy chủ, người dùng và cổng hợp lệ") }).clicked() || (enter && ready && !busy) {
            *save = true;
        }
        let armed = f.leave_armed && f.dirty();
        let label = if armed { crate::i18n::t("Bấm lần nữa để bỏ thay đổi") } else { crate::i18n::t("Huỷ") };
        // Not during a save: its answer would close or mark whatever form is open by then.
        if ui.add_enabled(!busy, |ui: &mut egui::Ui| crate::kit::btn(ui, p, "", label)).on_hover_text("Esc").on_disabled_hover_text(crate::i18n::t("Đang lưu…")).clicked() || (esc && !busy) {
            // One stray Esc must not lose a filled-in form.
            if f.dirty() && !armed {
                f.leave_armed = true;
            } else {
                *close = true;
            }
        }
        if busy {
            crate::kit::spinner(ui, 12.0, p.accent);
        }
    });
    if let Some(e) = &f.err {
        ui.add_space(4.0);
        ui.add(egui::Label::new(RichText::new(crate::i18n::tf(format!("Không lưu được server: {e}"))).color(bad(p))).wrap());
    }
}

/// The button beside the server field: the hosts of ~/.ssh/config, a click fills the form.
fn ssh_config_menu(ui: &mut egui::Ui, p: &Palette, f: &mut Form) {
    let home = std::env::var("USERPROFILE").unwrap_or_default();
    let b = crate::kit::btn(ui, p, "list", "").on_hover_text(crate::i18n::t("Chọn từ ~/.ssh/config"));
    if b.clicked() {
        let text = std::fs::read(PathBuf::from(&home).join(".ssh").join("config")).unwrap_or_default();
        f.cfg = parse_ssh_config(&String::from_utf8_lossy(&text));
    }
    let mut pick = None;
    egui::Popup::menu(&b).show(|ui| {
        ui.set_width(300.0);
        if f.cfg.is_empty() {
            ui.add(egui::Label::new(RichText::new(crate::i18n::t("Không có máy chủ nào trong ~/.ssh/config.")).size(12.0).color(p.fg3)).wrap());
        }
        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
            for c in &f.cfg {
                let to = c.user.as_ref().map_or_else(|| c.host.clone(), |u| format!("{u}@{}", c.host));
                let text = if c.alias == to { to } else { format!("{}  ·  {to}", c.alias) };
                let short = crate::kit::elide(ui, &text, 270.0, 13.0);
                if ui.add(egui::Button::new(short).frame_when_inactive(false).min_size(egui::vec2(290.0, 28.0))).on_hover_text(&text).clicked() {
                    pick = Some(c.clone());
                    ui.close();
                }
            }
        });
    });
    if let Some(c) = pick {
        apply_cfg_host(f, &c, &home);
        let (kind, text) = if c.proxy {
            (crate::kit::Kind::Info, crate::i18n::t("Máy chủ này đi qua ProxyJump / ProxyCommand: trang Linux chưa hỗ trợ, chỉ nối thẳng được."))
        } else {
            (crate::kit::Kind::Ok, crate::i18n::t("Đã điền từ ~/.ssh/config: kiểm tra lại rồi lưu."))
        };
        crate::kit::toast(ui.ctx(), kind, text);
    }
}

/// A host of an OpenSSH client config.
#[derive(Debug, PartialEq, Default, Clone)]
struct CfgHost {
    alias: String,
    host: String,
    user: Option<String>,
    port: Option<u16>,
    key: Option<String>,
    /// Reached through another machine, which this page cannot do.
    proxy: bool,
}

/// The named hosts of an OpenSSH client config, in the file's order, each with the settings ssh
/// would use: the first value found wins, over every `Host` block that matches. Include is not
/// followed, a `Match` block (other than `Match all`) is left out.
fn parse_ssh_config(text: &str) -> Vec<CfgHost> {
    // Patterns and settings of each block; what comes before the first one is for every host.
    let mut blocks: Vec<(Vec<String>, Vec<(String, String)>)> = vec![(vec!["*".into()], vec![])];
    for line in text.trim_start_matches('\u{feff}').lines() {
        let line = line.trim();
        let Some(end) = line.find(|c: char| c.is_whitespace() || c == '=').filter(|_| !line.starts_with('#')) else { continue };
        let key = line[..end].to_ascii_lowercase();
        let rest = line[end..].trim_start();
        let vals = shell_words(rest.strip_prefix('=').unwrap_or(rest));
        match key.as_str() {
            "host" => blocks.push((vals, vec![])),
            "match" => blocks.push((if vals.len() == 1 && vals[0].eq_ignore_ascii_case("all") { vec!["*".into()] } else { vec![] }, vec![])),
            _ => {
                if let (Some(b), Some(v)) = (blocks.last_mut(), vals.into_iter().next()) {
                    b.1.push((key, v));
                }
            }
        }
    }
    let mut out: Vec<CfgHost> = vec![];
    for alias in blocks.iter().flat_map(|b| &b.0).filter(|a| !a.is_empty() && !a.contains(['*', '?', '!'])) {
        if out.iter().any(|h| &h.alias == alias) {
            continue;
        }
        let applies = |pats: &[String]| {
            let hit = |p: &str| glob_match(p, alias);
            !pats.iter().any(|p| p.strip_prefix('!').is_some_and(hit)) && pats.iter().any(|p| !p.starts_with('!') && hit(p))
        };
        let get = |k: &str| blocks.iter().filter(|b| applies(&b.0)).flat_map(|b| &b.1).find(|(x, _)| x == k).map(|(_, v)| v.clone());
        let given = |k: &str| get(k).filter(|v| !v.eq_ignore_ascii_case("none"));
        out.push(CfgHost {
            alias: alias.clone(),
            host: get("hostname").map_or_else(|| alias.clone(), |h| h.replace("%h", alias)),
            user: get("user"),
            port: get("port").and_then(|v| v.parse().ok()).filter(|&n| n > 0),
            key: given("identityfile"),
            proxy: given("proxyjump").or_else(|| given("proxycommand")).is_some(),
        });
    }
    out
}

/// `*` (any run) and `?` (one character), as in ssh's Host patterns.
fn glob_match(pat: &str, s: &str) -> bool {
    let (p, s): (Vec<char>, Vec<char>) = (pat.chars().collect(), s.chars().collect());
    let (mut i, mut j) = (0, 0);
    // The last `*`, and where the text it takes ends: one character more at each retry.
    let mut star: Option<(usize, usize)> = None;
    while j < s.len() {
        if p.get(i) == Some(&'*') {
            star = Some((i, j));
            i += 1;
        } else if p.get(i).is_some_and(|c| *c == '?' || *c == s[j]) {
            i += 1;
            j += 1;
        } else if let Some((a, b)) = star {
            star = Some((a, b + 1));
            i = a + 1;
            j = b + 1;
        } else {
            return false;
        }
    }
    p[i..].iter().all(|c| *c == '*')
}

/// Fills the form from a host of ~/.ssh/config; what the config does not say stays as typed.
fn apply_cfg_host(f: &mut Form, c: &CfgHost, home: &str) {
    f.host = c.host.clone();
    f.port = c.port.unwrap_or(22).to_string();
    if let Some(u) = &c.user {
        f.user = u.clone();
    }
    if f.name.trim().is_empty() {
        f.name = c.alias.clone();
    }
    if let Some(k) = &c.key {
        f.key = true;
        f.key_path = match k.strip_prefix('~').or_else(|| k.strip_prefix("%d")).filter(|r| r.starts_with(['/', '\\']) && !home.is_empty()) {
            Some(rest) => format!("{home}{}", rest.replace('/', "\\")),
            None => k.clone(),
        };
    }
}

/// The server form filled from a saved server: to edit it, or (`copy`) to add a new one like it.
/// A copy has no id, "(bản sao)" after its name and no saved password (it is never copied).
fn form_from_host(h: &Value, copy: bool) -> Form {
    let s = |k: &str| h[k].as_str().unwrap_or("").to_string();
    let name = s("name");
    Form {
        id: if copy { String::new() } else { s("id") },
        name: if copy && !name.is_empty() { crate::i18n::tf(format!("{name} (bản sao)")) } else { name },
        host: s("host"),
        port: h["port"].as_u64().unwrap_or(22).to_string(),
        user: s("user"),
        key: h["auth"] == "key",
        key_path: s("keyPath"),
        group: s("group"),
        has_secret: !copy && h["hasSecret"].as_bool().unwrap_or(false),
        secret: String::new(),
        err: None,
        start: None,
        leave_armed: false,
        cfg: vec![],
    }
    .opened()
}

/// What an address or ssh command pasted in the form's server field gives: `user@host`,
/// `user@host:2222`, `ssh://user@[fe80::1]:22`, or a whole `ssh -p 2222 -i key user@host`.
#[derive(Debug, PartialEq, Default)]
struct SshPaste {
    user: Option<String>,
    host: String,
    port: Option<u16>,
    key: Option<String>,
}

/// Splits a command line into words; "…" and '…' group words with spaces (no escapes).
fn shell_words(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut started = false;
    for c in s.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => cur.push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                started = true;
            }
            None if c.is_whitespace() => {
                if started {
                    out.push(std::mem::take(&mut cur));
                    started = false;
                }
            }
            None => {
                cur.push(c);
                started = true;
            }
        }
    }
    if started {
        out.push(cur);
    }
    out
}

/// Reads a pasted address or ssh command (see [`SshPaste`]); None for a plain host name, which
/// stays as typed. An IPv6 address without brackets is a host, its colons are not a port.
fn parse_ssh_paste(s: &str) -> Option<SshPaste> {
    let words = shell_words(s.trim());
    let mut out = SshPaste::default();
    let dest = if words.first().is_some_and(|w| w == "ssh" || w.ends_with("/ssh") || w.eq_ignore_ascii_case("ssh.exe")) {
        // ssh's options that take a value; the first other word is the destination.
        const VALUE: &str = "BbcDEeFIiJLlmOoPpQRSWw";
        let mut dest = None;
        let mut i = 1;
        while i < words.len() {
            let w = &words[i];
            if w == "--" {
                dest = words.get(i + 1).cloned();
                break;
            }
            if let Some(opt) = w.strip_prefix('-').filter(|o| !o.is_empty()) {
                let f = opt.chars().next().unwrap_or(' ');
                if VALUE.contains(f) {
                    let inline = &opt[f.len_utf8()..];
                    let val = if inline.is_empty() {
                        i += 1;
                        words.get(i)?.clone()
                    } else {
                        inline.to_string()
                    };
                    match f {
                        'p' => out.port = Some(parse_port(&val).filter(|_| !val.trim().is_empty())?),
                        'i' => out.key = Some(val),
                        'l' => out.user = Some(val),
                        _ => {}
                    }
                }
                i += 1;
                continue;
            }
            dest = Some(w.clone());
            break;
        }
        dest?
    } else {
        // A bare word: only an address with a user or a scheme is read, not a plain name.
        match words.as_slice() {
            [w] if w.contains('@') || w.starts_with("ssh://") => w.clone(),
            _ => return None,
        }
    };
    let dest = dest.strip_prefix("ssh://").unwrap_or(&dest).trim_end_matches('/');
    let hostport = match dest.rsplit_once('@') {
        Some((u, h)) => {
            if u.is_empty() {
                return None;
            }
            out.user = Some(u.to_string());
            h
        }
        None => dest,
    };
    let (host, port) = if let Some(rest) = hostport.strip_prefix('[') {
        let (h, after) = rest.split_once(']')?;
        match after {
            "" => (h, None),
            p => (h, Some(p.strip_prefix(':')?)),
        }
    } else {
        match hostport.split_once(':') {
            Some((h, p)) if !p.contains(':') => (h, Some(p)),
            _ => (hostport, None),
        }
    };
    if let Some(p) = port {
        out.port = Some(p.parse::<u16>().ok().filter(|&n| n > 0)?);
    }
    if host.is_empty() || host.contains(char::is_whitespace) {
        return None;
    }
    out.host = host.to_string();
    Some(out)
}

/// Fills the form from a pasted address or ssh command; false when `f.host` is not one.
fn apply_ssh_paste(f: &mut Form) -> bool {
    let Some(v) = parse_ssh_paste(&f.host) else { return false };
    f.host = v.host;
    if let Some(u) = v.user {
        f.user = u;
    }
    if let Some(p) = v.port {
        f.port = p.to_string();
    }
    if let Some(k) = v.key {
        f.key = true;
        f.key_path = k;
    }
    true
}

/// A port typed in the server form: 1 to 65535 (spaces around it allowed); an empty field is 22.
fn parse_port(s: &str) -> Option<u16> {
    match s.trim() {
        "" => Some(22),
        t => t.parse::<u16>().ok().filter(|&n| n > 0),
    }
}

/// None when something read `elapsed` ago (None: never) is due again after `secs`; otherwise how
/// long until it is, plus a little so the wake-up does not land just before.
fn due_in(elapsed: Option<std::time::Duration>, secs: u64) -> Option<std::time::Duration> {
    let every = std::time::Duration::from_secs(secs);
    match elapsed {
        Some(e) if e < every => Some(every - e + std::time::Duration::from_millis(20)),
        _ => None,
    }
}

/// Seconds before a lost server is read again after `fails` failures in a row: the refresh
/// interval while it works, then at least 15 s doubling each time, at most 5 minutes.
fn retry_secs(every: u64, fails: u32) -> u64 {
    if fails == 0 {
        return every;
    }
    let base = every.max(15);
    base.saturating_mul(1u64 << (fails - 1).min(16)).min(300).max(every)
}

fn card(ui: &mut egui::Ui, p: &Palette, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(12).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui)
    });
    ui.add_space(8.0);
}

/// A toolbar row whose controls are all 30 px tall: with the default 26 px the first small widget
/// is centred on a lower row than the taller ones after it, so labels sat 2 px too high.
fn row<R>(ui: &mut egui::Ui, wrap: bool, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = 30.0;
        if wrap { ui.horizontal_wrapped(add).inner } else { ui.horizontal(add).inner }
    })
    .inner
}

/// In a wrapping row: starts a new line when the next `w` px do not fit on this one.
fn keep_together(ui: &mut egui::Ui, w: f32) {
    if ui.available_size_before_wrap().x < w && ui.cursor().left() > ui.max_rect().left() + 0.5 {
        ui.end_row();
        ui.set_row_height(30.0);
    }
}

/// The toggle for wrapping long lines, outlined in the accent while on; true when clicked.
fn wrap_btn(ui: &mut egui::Ui, p: &Palette, on: bool) -> bool {
    let tip = if on { crate::i18n::t("Đang ngắt dòng dài: bấm để giữ nguyên dòng và cuộn ngang") } else { crate::i18n::t("Đang giữ nguyên dòng: bấm để ngắt dòng dài theo khung") };
    let r = crate::kit::btn(ui, p, "wrap", "").on_hover_text(tip);
    if on {
        ui.painter().rect_stroke(r.rect, 7.0, egui::Stroke::new(1.5, p.accent), egui::StrokeKind::Inside);
    }
    r.clicked()
}

/// The width of `n` 24 px icon buttons with 6 px between them.
fn icons_width(n: usize) -> f32 {
    (n as f32 * 30.0 - 6.0).max(0.0)
}

/// The actions with a button of their own in a service's row, and all of them in the menu's order.
const SVC_ROW: [&str; 4] = ["start", "stop", "restart", "log"];
const SVC_MENU: [&str; 8] = ["start", "stop", "restart", "reload", "status", "log", "enable", "disable"];

/// The icon of a service or container action.
fn verb_icon(verb: &str) -> &'static str {
    match verb {
        "start" | "unpause" => "play",
        "stop" => "stop",
        "restart" => "refresh",
        "rm" => "trash",
        _ => "log",
    }
}

/// What a service or container action does, for its tooltip.
fn verb_tip(verb: &str) -> &'static str {
    match verb {
        "start" => crate::i18n::t("Khởi động"),
        "stop" => crate::i18n::t("Dừng lại"),
        "unpause" => crate::i18n::t("Bỏ tạm dừng"),
        "restart" => crate::i18n::t("Khởi động lại"),
        "reload" => crate::i18n::t("Nạp lại cấu hình"),
        "enable" => crate::i18n::t("Bật tự chạy khi khởi động"),
        "disable" => crate::i18n::t("Tắt tự chạy khi khởi động"),
        "status" => crate::i18n::t("Xem trạng thái chi tiết"),
        "rm" => crate::i18n::t("Xoá container"),
        _ => crate::i18n::t("Xem nhật ký"),
    }
}

/// How many of `n` cards at least `min` wide sit in one row `width` wide with `gap` between them;
/// four that do not all fit make two pairs rather than three and one.
fn card_cols(width: f32, n: usize, min: f32, gap: f32) -> usize {
    let fit = (((width + gap) / (min + gap)).floor().max(1.0) as usize).min(n.max(1));
    if n == 4 && fit == 3 { 2 } else { fit }
}

/// A gauge in the overview.
struct Meter<'a> {
    title: &'a str,
    pct: f32,
    /// Replaces the "NN%" figure.
    big: Option<String>,
    detail: String,
    /// The recent history, drawn at the bottom.
    spark: &'a [f32],
    tip: Option<String>,
}

/// The empty part of a usage bar: egui's own is the card's colour, so a bar showed no 100 %.
fn bar_track(p: &Palette) -> Color32 {
    crate::kit::mix(p.bg, p.fg, if p.dark { 0.16 } else { 0.1 })
}

/// A gauge card as wide as its column.
fn meter(ui: &mut egui::Ui, p: &Palette, m: &Meter) {
    let r = egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(12).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.visuals_mut().extreme_bg_color = bar_track(p);
        ui.add(egui::Label::new(RichText::new(m.title.to_uppercase()).size(11.5).color(p.fg3)).truncate());
        ui.label(RichText::new(m.big.clone().unwrap_or_else(|| format!("{:.0}%", m.pct))).size(24.0).family(crate::theme::semibold()));
        let color = if m.pct > 90.0 { bad(p) } else if m.pct > 70.0 { warn(p) } else { p.accent };
        ui.add(egui::ProgressBar::new((m.pct / 100.0).clamp(0.0, 1.0)).fill(color).desired_height(6.0));
        ui.add(egui::Label::new(RichText::new(&m.detail).size(12.0).color(p.fg3)).truncate());
        ui.add_space(4.0);
        sparkline(ui, p, m.spark);
    });
    if let Some(t) = &m.tip {
        r.response.on_hover_text(t);
    }
}

/// A rounded chip tinted with `c`: icon and text, `tip` on hover. Painted in one allocation, so
/// it moves to the next line of a wrapping row (a `Frame` there runs off the right edge instead).
/// With `click` it is a button; true when clicked.
fn alert_chip(ui: &mut egui::Ui, p: &Palette, c: Color32, icon: &str, text: &str, tip: Option<String>, click: bool) -> bool {
    let font = egui::FontId::proportional(12.5);
    let short = crate::kit::elide(ui, text, ui.max_rect().width() - 42.0, 12.5);
    let tw = ui.fonts_mut(|f| f.layout_no_wrap(short.clone(), font.clone(), p.fg).size().x);
    let (rect, r) = ui.allocate_exact_size(egui::vec2(tw + 40.0, 30.0), if click { egui::Sense::click() } else { egui::Sense::hover() });
    let edge = if click && r.hovered() { c } else { crate::kit::mix(p.border, c, 0.4) };
    ui.painter().rect(rect, 15.0, crate::kit::mix(p.bg2, c, if p.dark { 0.18 } else { 0.1 }), egui::Stroke::new(1.0, edge), egui::StrokeKind::Inside);
    crate::kit::focus_ring(ui, p, &r, rect, 15.0);
    let clicked = r.clicked();
    let r = if click { r.on_hover_cursor(egui::CursorIcon::PointingHand) } else { r };
    crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(rect.left() + 17.0, rect.center().y), egui::Vec2::splat(14.0)), icon, 13.0, c);
    ui.painter().text(egui::pos2(rect.left() + 29.0, rect.center().y), egui::Align2::LEFT_CENTER, &short, font, p.fg);
    let r = if short != text { r.on_hover_text(text) } else { r };
    if let Some(t) = tip {
        r.on_hover_text(t);
    }
    clicked
}

/// A `w` px wide cell of a row, its text on the left and cut with "…" (`add_sized` centres it, so
/// names in a list did not line up).
fn cell(ui: &mut egui::Ui, w: f32, text: RichText) -> egui::Response {
    ui.allocate_ui_with_layout(egui::vec2(w, 20.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_min_width(w);
        ui.add(egui::Label::new(text).truncate())
    })
    .inner
}

/// The connection pill in the header: a dot and a word; hover tells when it was last read.
fn conn_badge(ui: &mut egui::Ui, p: &Palette, state: Option<Conn>, age: Option<u64>, refresh: u32) {
    let Some(state) = state else { return };
    let (c, text) = match state {
        Conn::Up => (good(p), crate::i18n::t("Đã kết nối")),
        Conn::Busy => (warn(p), crate::i18n::t("Đang kết nối…")),
        Conn::Down => (bad(p), crate::i18n::t("Mất kết nối")),
    };
    let font = egui::FontId::proportional(11.5);
    let tw = ui.fonts_mut(|f| f.layout_no_wrap(text.to_string(), font.clone(), p.fg2).size().x);
    let (rect, r) = ui.allocate_exact_size(egui::vec2(tw + 30.0, 22.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 11.0, crate::kit::mix(p.bg2, c, if p.dark { 0.16 } else { 0.09 }));
    ui.painter().circle_filled(egui::pos2(rect.left() + 12.0, rect.center().y), 3.5, c);
    ui.painter().text(egui::pos2(rect.left() + 21.0, rect.center().y), egui::Align2::LEFT_CENTER, text, font, p.fg2);
    let mut tip = match age {
        Some(s) => crate::i18n::tf(format!("Cập nhật {}", ago_label(s))),
        None => String::new(),
    };
    let auto = if refresh == 0 { crate::i18n::t("Tự làm mới: tắt").to_string() } else { crate::i18n::tf(format!("Tự làm mới mỗi {refresh} s")) };
    tip = if tip.is_empty() { auto } else { format!("{tip}\n{auto}") };
    r.on_hover_text(tip);
}

/// The samples (at most `HIST_MAX`) as a line with a light fill across the whole box, oldest on
/// the left, 0–100 % high; a single one is a dot.
fn sparkline(ui: &mut egui::Ui, p: &Palette, vals: &[f32]) {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 28.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 4.0, p.bg2);
    let pts = spark_points(vals, rect.shrink(1.0), vals.len().min(HIST_MAX));
    if let [only] = pts[..] {
        let r = rect.shrink(3.0);
        ui.painter().circle_filled(egui::pos2(r.right(), only.y.clamp(r.top(), r.bottom())), 2.0, p.accent);
    }
    if pts.len() >= 2 {
        // Quads from the line down to the bottom: the area is not convex, so no polygon fill.
        let fill = p.accent.gamma_multiply(0.18);
        let mut mesh = egui::Mesh::default();
        let bottom = rect.bottom() - 1.0;
        for w in pts.windows(2) {
            let i = mesh.vertices.len() as u32;
            mesh.colored_vertex(w[0], fill);
            mesh.colored_vertex(w[1], fill);
            mesh.colored_vertex(egui::pos2(w[1].x, bottom), fill);
            mesh.colored_vertex(egui::pos2(w[0].x, bottom), fill);
            mesh.add_triangle(i, i + 1, i + 2);
            mesh.add_triangle(i, i + 2, i + 3);
        }
        ui.painter().add(egui::Shape::mesh(mesh));
        ui.painter().line(pts, egui::Stroke::new(1.5, p.accent));
    }
    if resp.hovered() && !vals.is_empty() {
        let n = vals.len();
        let avg = vals.iter().sum::<f32>() / n as f32;
        let max = vals.iter().copied().fold(0.0f32, f32::max);
        resp.on_hover_text(crate::i18n::tf(format!("{n} lần đo gần nhất: trung bình {avg:.0}%, cao nhất {max:.0}%")));
    }
}

/// Returns the alert whose chip was clicked.
fn overview_ui(ui: &mut egui::Ui, p: &Palette, o: &Value, hist: &[[f32; 3]], swap: &[f32], title: &str) -> Option<Alert> {
    let mut open: Option<usize> = None;
    let mut alerts = health_alerts(o);
    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        let mem = &o["mem"];
        let total = mem["total"].as_u64().unwrap_or(1).max(1);
        let used = mem["used"].as_u64().unwrap_or(0);
        let load: Vec<String> = o["load"].as_array().map(|a| a.iter().map(|x| format!("{:.2}", x.as_f64().unwrap_or(0.0))).collect()).unwrap_or_default();
        // What needs a look, as chips over the cards.
        // A missing core count (an older or odd backend) reads "?" instead of "null".
        let ncpu = o["ncpu"].as_u64().map_or("?".to_string(), |n| n.to_string());
        row(ui, true, |ui| {
            if alerts.is_empty() {
                alert_chip(ui, p, good(p), "check", crate::i18n::t("Không có gì bất thường"), None, false);
            }
            for (i, a) in alerts.iter().enumerate() {
                let c = if a.level() >= 2 { bad(p) } else { warn(p) };
                // One or two failed units are named on the chip itself.
                let (text, list) = match a {
                    Alert::Mem(v) => (crate::i18n::tf(format!("Bộ nhớ {v}%")), None),
                    Alert::Swap(v) => (crate::i18n::tf(format!("Swap {v}%")), None),
                    Alert::Disk(m, v) => (crate::i18n::tf(format!("Ổ {m} đầy {v}%")), None),
                    Alert::Load(l, n) => (crate::i18n::tf(format!("Tải {l:.2} trên {n} lõi")), None),
                    Alert::Failed(v) if v.len() <= 2 => (crate::i18n::tf(format!("Dịch vụ lỗi: {}", v.join(", "))), None),
                    Alert::Failed(v) => (crate::i18n::tf(format!("{} dịch vụ lỗi", v.len())), Some(v.join("\n"))),
                    Alert::Crashed(v) if v.len() <= 2 => (crate::i18n::tf(format!("Container lỗi: {}", v.join(", "))), None),
                    Alert::Crashed(v) => (crate::i18n::tf(format!("{} container lỗi", v.len())), Some(v.join("\n"))),
                };
                let what = match a {
                    Alert::Mem(_) | Alert::Swap(_) => crate::i18n::t("Bấm để xem tiến trình dùng nhiều bộ nhớ nhất"),
                    Alert::Load(..) => crate::i18n::t("Bấm để xem tiến trình dùng nhiều CPU nhất"),
                    Alert::Disk(..) => crate::i18n::t("Bấm để điền sẵn lệnh tìm thư mục lớn nhất (chưa chạy)"),
                    Alert::Failed(_) => crate::i18n::t("Bấm để xem các dịch vụ lỗi"),
                    Alert::Crashed(_) => crate::i18n::t("Bấm để xem các container đã dừng"),
                };
                let tip = list.map_or_else(|| what.to_string(), |l| format!("{l}\n{what}"));
                if alert_chip(ui, p, c, "alert", &text, Some(tip), true) {
                    open = Some(i);
                }
            }
            // The state as plain text, to paste in a chat or a ticket.
            if crate::kit::btn(ui, p, "copy", crate::i18n::t("Tóm tắt")).on_hover_text(crate::i18n::t("Sao chép tóm tắt tình trạng server (để dán vào chat, ticket)")).clicked() {
                ui.ctx().copy_text(overview_summary(o, title));
                crate::kit::toast(ui.ctx(), crate::kit::Kind::Ok, crate::i18n::t("Đã sao chép tóm tắt"));
            }
        });
        ui.add_space(8.0);
        // The system strip over the gauges. Both are laid out in columns of the pane's width: in a
        // wrapping row the frames never wrapped and the last ones were cut off at the right edge.
        card(ui, p, |ui| {
            let facts = [("Hostname", text_or_dash(o, "hostname")), ("OS", text_or_dash(o, "os")), ("Kernel", kernel_line(o)), ("Uptime", fmt_uptime(o["uptime"].as_f64().unwrap_or(0.0)))];
            let gap = ui.spacing().item_spacing.x;
            for line in facts.chunks(card_cols(ui.available_width(), facts.len(), 170.0, gap)) {
                ui.columns(line.len(), |cols| {
                    for (ui, (k, v)) in cols.iter_mut().zip(line) {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(RichText::new(*k).size(11.5).color(p.fg3));
                        // Long OS names end in "…"; the whole value shows on hover.
                        ui.add(egui::Label::new(RichText::new(v).family(crate::theme::semibold())).truncate());
                    }
                });
            }
        });
        let cpu_hist: Vec<f32> = hist.iter().map(|s| s[0]).collect();
        let mem_hist: Vec<f32> = hist.iter().map(|s| s[1]).collect();
        let load_hist: Vec<f32> = hist.iter().map(|s| s[2]).collect();
        let size = crate::onedrive::fmt_size;
        // No CPU figure (an unreadable /proc/stat) is not 0 %.
        let cpu = o["cpu"].as_f64();
        let mut meters = vec![
            Meter { title: "CPU", pct: cpu.unwrap_or(0.0) as f32, big: cpu.is_none().then(|| "—".to_string()), detail: crate::i18n::tf(format!("{ncpu} lõi")), spark: &cpu_hist, tip: None },
            Meter { title: crate::i18n::t("Bộ nhớ"), pct: used as f32 * 100.0 / total as f32, big: None, detail: format!("{} / {}", size(used), size(total)), spark: &mem_hist, tip: None },
        ];
        // Load as a share of the cores: the bar fills at one waiting task per core.
        if !load.is_empty() {
            let lp = load_pct(o);
            let tip = crate::i18n::tf(format!("Tải 1 / 5 / 15 phút. {lp:.0}% số lõi đang bận; trên 100% là có việc phải chờ."));
            meters.push(Meter { title: crate::i18n::t("Tải hệ thống"), pct: lp, big: Some(load[0].clone()), detail: crate::i18n::tf(format!("{} (1 / 5 / 15 phút)", load.join(" / "))), spark: &load_hist, tip: Some(tip) });
        }
        let st = mem["swapTotal"].as_u64().unwrap_or(0);
        if st > 0 {
            let su = mem["swapUsed"].as_u64().unwrap_or(0);
            meters.push(Meter { title: "Swap", pct: swap_pct(o), big: None, detail: format!("{} / {}", size(su), size(st)), spark: swap, tip: None });
        }
        let per_row = card_cols(ui.available_width(), meters.len(), 170.0, 8.0);
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            for line in meters.chunks(per_row) {
                ui.columns(per_row, |cols| {
                    for (ui, m) in cols.iter_mut().zip(line) {
                        meter(ui, p, m);
                    }
                });
                ui.add_space(3.0);
            }
        });
        ui.add_space(8.0);
        ui.label(RichText::new(crate::i18n::t("Dung lượng ổ đĩa")).family(crate::theme::semibold()));
        card(ui, p, |ui| {
            let disks = o["disks"].as_array().cloned().unwrap_or_default();
            if disks.is_empty() {
                ui.label(RichText::new(crate::i18n::t("Không đọc được ổ đĩa nào (lệnh df không chạy được).")).color(p.fg2));
            }
            let texts: Vec<String> = disks
                .iter()
                .map(|d| {
                    let pct = disk_pct(d);
                    crate::i18n::tf(format!(
                        "{pct:.0}% · trống {} / {} · {}",
                        crate::onedrive::fmt_size(d["avail"].as_u64().unwrap_or(0)),
                        crate::onedrive::fmt_size(d["size"].as_u64().unwrap_or(0)),
                        d["type"].as_str().unwrap_or("")
                    ))
                })
                .collect();
            // The names and the numbers take what they need, the bars all the rest.
            let body = egui::TextStyle::Body.resolve(ui.style());
            let bold = egui::FontId::new(body.size, crate::theme::semibold());
            let width = |ui: &egui::Ui, t: &str, font: &egui::FontId| ui.fonts_mut(|f| f.layout_no_wrap(t.to_string(), font.clone(), p.fg).size().x);
            let names = disks.iter().map(|d| width(ui, d["mount"].as_str().unwrap_or(""), &bold)).fold(0.0, f32::max);
            let numbers = texts.iter().map(|t| width(ui, t, &body)).fold(0.0, f32::max);
            let (name_w, bar_w, num_w) = disk_widths(ui.available_width(), names, numbers);
            for (d, text) in disks.iter().zip(&texts) {
                let pct = disk_pct(d);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = DISK_GAP;
                    ui.visuals_mut().extreme_bg_color = bar_track(p);
                    let mount = d["mount"].as_str().unwrap_or("");
                    cell(ui, name_w, RichText::new(mount).family(crate::theme::semibold())).on_hover_text(format!("{mount}\n{}", d["fs"].as_str().unwrap_or("")));
                    let color = if pct > 90.0 { bad(p) } else if pct > 75.0 { warn(p) } else { p.accent };
                    ui.add(egui::ProgressBar::new(pct / 100.0).fill(color).desired_width(bar_w).desired_height(8.0));
                    cell(ui, num_w, RichText::new(text).color(p.fg2));
                });
            }
        });
        let users: Vec<String> = o["users"].as_array().map(|a| a.iter().filter_map(|u| u.as_str().map(str::to_string)).collect()).unwrap_or_default();
        if !users.is_empty() {
            ui.label(RichText::new(crate::i18n::t("Đang đăng nhập")).family(crate::theme::semibold()));
            card(ui, p, |ui| {
                for u in users {
                    ui.add(egui::Label::new(RichText::new(u).monospace()).truncate());
                }
            });
        }
    });
    open.map(|i| alerts.swap_remove(i))
}

/// The containers read with sudo, for [`network_ui`]: their age in seconds (None: not read), a read
/// under way, why the last one failed.
struct Dock<'a> {
    age: Option<u64>,
    busy: bool,
    err: Option<&'a str>,
}

/// Interfaces, containers and ports. Returns a container action: ("log" | "shell" | "start" |
/// "stop" | "unpause" | "restart" | "rm", name), or ("sudo", "") to read
/// the containers with sudo.
fn network_ui(ui: &mut egui::Ui, p: &Palette, o: &Value, filter: &mut DockFilter, q: &mut String, dock: &Dock) -> Option<(&'static str, String)> {
    let mut act = None;
    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        ui.label(RichText::new(crate::i18n::t("Card mạng")).family(crate::theme::semibold()));
        card(ui, p, |ui| {
            let nets = o["net"].as_array().cloned().unwrap_or_default();
            if nets.is_empty() {
                ui.label(RichText::new(crate::i18n::t("Không đọc được card mạng nào (cần lệnh ip trên server).")).color(p.fg2));
            }
            for n in nets {
                let addrs: Vec<String> = n["addrs"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
                ui.horizontal(|ui| {
                    let iface = n["iface"].as_str().unwrap_or("");
                    cell(ui, 120.0, RichText::new(iface).family(crate::theme::semibold())).on_hover_text(iface);
                    let state = n["state"].as_str().unwrap_or("");
                    cell(ui, 84.0, RichText::new(state).color(if state == "UP" { good(p) } else { p.fg2 }));
                    let all = addrs.join("  ");
                    ui.add(egui::Label::new(RichText::new(&all).monospace()).truncate()).on_hover_text(addrs.join("\n"));
                });
            }
        });
        let docker = o["docker"].as_array().cloned().unwrap_or_default();
        // Docker is there but would not say: without this the page looked as if there was none.
        if let Some(e) = o["dockerError"].as_str() {
            let denied = needs_sudo(e);
            let mut again = |ui: &mut egui::Ui, label: &str| {
                if ui.add_enabled(!dock.busy, |ui: &mut egui::Ui| crate::kit::btn(ui, p, "refresh", label)).clicked() {
                    act = Some(("sudo", String::new()));
                }
                if dock.busy {
                    crate::kit::spinner(ui, 12.0, p.accent);
                }
            };
            if docker.is_empty() {
                ui.label(RichText::new(crate::i18n::t("Container Docker")).family(crate::theme::semibold()));
            }
            if let Some(s) = dock.age {
                row(ui, true, |ui| {
                    let text = if docker.is_empty() { crate::i18n::t("Không có container nào") } else { crate::i18n::t("Danh sách container đọc bằng sudo, không tự làm mới") };
                    ui.label(RichText::new(format!("{text} · {}", ago_label(s))).size(12.0).color(p.fg2));
                    again(ui, crate::i18n::t("Đọc lại"));
                });
            } else {
                card(ui, p, |ui| {
                    let text = if denied { crate::i18n::t("Tài khoản đăng nhập này không có quyền đọc Docker.") } else { crate::i18n::t("Không đọc được Docker trên server này.") };
                    ui.add(egui::Label::new(RichText::new(text).color(p.fg)).wrap());
                    ui.add(egui::Label::new(RichText::new(e).monospace().size(12.0).color(p.fg3)).wrap());
                    if denied {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| again(ui, crate::i18n::t("Đọc với sudo")));
                    }
                });
            }
            if let Some(e) = dock.err {
                ui.add(egui::Label::new(RichText::new(e).size(12.0).color(bad(p))).wrap());
            }
            ui.add_space(4.0);
        }
        if !docker.is_empty() {
            let running = docker.iter().filter(|d| d["state"] == "running" || (d["state"].is_null() && d["status"].as_str().unwrap_or("").starts_with("Up"))).count();
            row(ui, true, |ui| {
                ui.label(RichText::new(crate::i18n::t("Container Docker")).family(crate::theme::semibold()));
                ui.label(RichText::new(crate::i18n::tf(format!("{running} đang chạy / {}", docker.len()))).size(12.0).color(p.fg3));
                ui.add_space(8.0);
                crate::kit::seg(ui, p, filter, &[(DockFilter::All, crate::i18n::t("Tất cả")), (DockFilter::Running, crate::i18n::t("Đang chạy")), (DockFilter::Stopped, crate::i18n::t("Đã dừng"))]);
                let r = ui.add(egui::TextEdit::singleline(q).align(egui::Align2::LEFT_CENTER).id(egui::Id::NULL.with("linux-dfilter")).hint_text(crate::i18n::t("Lọc theo tên, image, ID…")).desired_width(200.0));
                esc_clears(ui, &r, q);
            });
            ui.add_space(4.0);
            card(ui, p, |ui| {
                let needle = q.trim().to_lowercase();
                let shown: Vec<&Value> = docker.iter().filter(|d| docker_matches(d, *filter) && docker_text_matches(d, &needle)).collect();
                if shown.is_empty() && !needle.is_empty() {
                    ui.label(RichText::new(crate::i18n::t("Không có container nào khớp bộ lọc.")).color(p.fg2));
                } else if shown.is_empty() {
                    ui.label(RichText::new(crate::i18n::t("Không có container nào ở trạng thái này.")).color(p.fg2));
                }
                // Room for the most buttons any row has, so the columns line up over all rows.
                let most = shown.iter().map(|d| docker_buttons(&docker_state(d))).max().unwrap_or(0);
                for d in shown {
                    let name = d["name"].as_str().unwrap_or("").to_string();
                    let state = docker_state(d);
                    let status = d["status"].as_str().unwrap_or("");
                    let color = match docker_level(&state, status) {
                        0 => good(p),
                        1 => warn(p),
                        2 => bad(p),
                        _ => p.fg3,
                    };
                    ui.horizontal(|ui| {
                        // Name, image and status share what the action buttons leave.
                        let w = ui.available_width();
                        let acts = docker_actions(&state);
                        let acts_w = icons_width(most);
                        // What the dot and buttons leave; a narrow pane drops the status column (it
                        // shows on the name's hover) rather than pushing the buttons off the edge.
                        let rest = (w - acts_w - 18.0).max(60.0);
                        let status_w = if rest >= 240.0 { (rest * 0.3).clamp(70.0, 200.0) } else { 0.0 };
                        let name_w = if status_w > 0.0 { (rest * 0.3).clamp(80.0, 220.0) } else { rest.min(220.0) };
                        let image_w = rest - name_w - status_w - 16.0;
                        let (dot, _) = ui.allocate_exact_size(egui::vec2(10.0, 20.0), egui::Sense::hover());
                        ui.painter().circle_filled(dot.center(), 4.0, color);
                        let tip = if status_w > 0.0 { format!("{name}\n{}", d["id"].as_str().unwrap_or("")) } else { format!("{name}\n{}\n{status}", d["id"].as_str().unwrap_or("")) };
                        cell(ui, name_w, RichText::new(&name).family(crate::theme::semibold())).on_hover_text(tip);
                        if image_w >= 50.0 {
                            let image = d["image"].as_str().unwrap_or("");
                            cell(ui, image_w, RichText::new(image).color(p.fg2)).on_hover_text(image);
                        }
                        if status_w > 0.0 {
                            cell(ui, status_w, RichText::new(status).color(color)).on_hover_text(format!("{state}\n{status}"));
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if crate::kit::icon_btn(ui, p, verb_icon("rm"), verb_tip("rm")).clicked() {
                                act = Some(("rm", name.clone()));
                            }
                            // Each button keeps its place in every row; one a state lacks leaves its gap.
                            let gap = |ui: &mut egui::Ui| {
                                ui.allocate_exact_size(egui::vec2(24.0, 24.0), egui::Sense::hover());
                            };
                            if most >= 5 && !acts.contains(&"restart") {
                                gap(ui);
                            }
                            for &a in acts.iter().rev() {
                                if crate::kit::icon_btn(ui, p, verb_icon(a), verb_tip(a)).clicked() {
                                    act = Some((a, name.clone()));
                                }
                            }
                            if crate::kit::icon_btn(ui, p, verb_icon("log"), verb_tip("log")).clicked() {
                                act = Some(("log", name.clone()));
                            }
                            if most >= 6 && state != "running" {
                                gap(ui);
                            }
                            if state == "running" && crate::kit::icon_btn(ui, p, "terminal", crate::i18n::t("Mở shell trong container (docker exec)")).clicked() {
                                act = Some(("shell", name.clone()));
                            }
                            let id = d["id"].as_str().unwrap_or("");
                            if !id.is_empty() && crate::kit::icon_btn(ui, p, "copy", &crate::i18n::tf(format!("Chép ID container: {id}"))).clicked() {
                                ui.ctx().copy_text(id.to_string());
                                crate::kit::toast(ui.ctx(), crate::kit::Kind::Ok, crate::i18n::t("Đã chép ID container"));
                            }
                        });
                    });
                }
            });
        }
        let ports = port_list(o);
        ui.horizontal(|ui| {
            ui.label(RichText::new(crate::i18n::t("Cổng đang nghe")).family(crate::theme::semibold()));
            if !ports.is_empty() {
                ui.label(RichText::new(ports.len().to_string()).size(12.0).color(p.fg3));
            }
        });
        card(ui, p, |ui| {
            if ports.is_empty() {
                ui.label(RichText::new(crate::i18n::t("Không đọc được cổng nào (cần ss hoặc netstat trên server).")).color(p.fg2));
            }
            ui.horizontal_wrapped(|ui| {
                // By port number; a click copies the address.
                for (proto, local) in &ports {
                    // Painted in one allocation so the chips wrap (a `Frame` in a row does not).
                    let galley = ui.fonts_mut(|f| f.layout_no_wrap(format!("{proto} {local}"), egui::FontId::monospace(12.0), p.fg));
                    let (rect, r) = ui.allocate_exact_size(egui::vec2(galley.size().x + 18.0, 24.0), egui::Sense::click());
                    let edge = if r.hovered() { p.accent } else { p.border };
                    ui.painter().rect(rect, 10.0, p.bg2, egui::Stroke::new(1.0, edge), egui::StrokeKind::Inside);
                    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, p.fg);
                    crate::kit::focus_ring(ui, p, &r, rect, 10.0);
                    let r = r.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(crate::i18n::t("Bấm để sao chép địa chỉ"));
                    if r.clicked() {
                        ui.ctx().copy_text(local.clone());
                        crate::kit::toast(ui.ctx(), crate::kit::Kind::Ok, crate::i18n::tf(format!("Đã sao chép: {local}")));
                    }
                }
            });
        });
    });
    act
}

/// The container list as the overview reads it, for [`Linux::load_dock`].
const DOCK_CMD: &str = "docker ps -a --format '{{.ID}}|{{.Names}}|{{.Image}}|{{.State}}|{{.Status}}'";

/// Reads [`DOCK_CMD`]'s lines, as the overview's own rows.
fn parse_dock(out: &str) -> Vec<Value> {
    out.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.trim().splitn(5, '|').collect();
            let [id, name, image, state, status] = f[..] else { return None };
            (!name.is_empty()).then(|| json!({ "id": id, "name": name, "image": image, "state": state.to_ascii_lowercase(), "status": status }))
        })
        .collect()
}

/// The confirmation for a container action, with the exact command (the name shell-quoted).
/// Removing a running container needs `rm -f`, offered behind the checkbox.
fn docker_confirm(verb: &str, name: &str, d: &Value) -> Confirm {
    let image = d["image"].as_str().unwrap_or("").to_string();
    let live = matches!(docker_state(d).as_str(), "running" | "paused" | "restarting");
    let (title, ok) = match verb {
        "start" => (crate::i18n::tf(format!("Khởi động container {name}?")), crate::i18n::t("Khởi động")),
        "stop" => (crate::i18n::tf(format!("Dừng container {name}?")), crate::i18n::t("Dừng lại")),
        "unpause" => (crate::i18n::tf(format!("Bỏ tạm dừng container {name}?")), crate::i18n::t("Bỏ tạm dừng")),
        "rm" => (crate::i18n::tf(format!("Xoá container {name}?")), crate::i18n::t("Xoá")),
        _ => (crate::i18n::tf(format!("Khởi động lại container {name}?")), crate::i18n::t("Khởi động lại")),
    };
    let alt = (verb == "rm" && live).then(|| (crate::i18n::t("Buộc xoá container đang chạy (docker rm -f)"), docker_cmd("rm -f", name), false));
    Confirm { title, detail: image, ok, danger: !matches!(verb, "start" | "unpause"), cmd: docker_cmd(verb, name), sudo: false, alt, host: String::new(), host_name: String::new(), run: false, proc: None }
}

/// `docker <verb> -- '<name>'`.
fn docker_cmd(verb: &str, name: &str) -> String {
    format!("docker {verb} -- {}", sh_quote(name))
}

/// A container's state word; rows from an older backend have only the status.
fn docker_state(d: &Value) -> String {
    match d["state"].as_str() {
        Some(s) if !s.is_empty() => s.to_string(),
        _ if d["status"].as_str().unwrap_or("").starts_with("Up") => "running".into(),
        _ => String::new(),
    }
}

/// The exit code in a status like "Exited (137) 3 days ago".
fn exit_code(status: &str) -> Option<i32> {
    let rest = status.trim().strip_prefix("Exited (")?;
    rest.split(')').next()?.trim().parse().ok()
}

/// The colour of a container: 0 running (green), 1 between states (amber), 2 dead or exited with
/// an error (red), 3 stopped cleanly or never started (grey).
fn docker_level(state: &str, status: &str) -> u8 {
    match state {
        "running" => 0,
        "paused" | "restarting" | "removing" => 1,
        "dead" => 2,
        "exited" if exit_code(status).is_some_and(|c| c != 0) => 2,
        _ => 3,
    }
}

/// The actions a row offers besides log and rm.
fn docker_actions(state: &str) -> &'static [&'static str] {
    match state {
        "running" | "restarting" => &["stop", "restart"],
        "paused" => &["unpause", "restart"],
        _ => &["start"],
    }
}

/// How many buttons a container's row shows: copy ID, log, rm, its actions, a shell when it runs.
fn docker_buttons(state: &str) -> usize {
    docker_actions(state).len() + 3 + usize::from(state == "running")
}

/// A container whose name, image or ID contains `q` (already lower-case; empty matches all).
fn docker_text_matches(d: &Value, q: &str) -> bool {
    q.is_empty() || ["name", "image", "id"].iter().any(|k| d[*k].as_str().unwrap_or("").to_lowercase().contains(q))
}

/// Esc in a filter box empties it. egui drops the focus on Esc itself, so a box that just lost it
/// counts too.
fn esc_clears(ui: &egui::Ui, r: &egui::Response, s: &mut String) {
    if (r.has_focus() || r.lost_focus()) && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        s.clear();
    }
}

fn docker_matches(d: &Value, f: DockFilter) -> bool {
    match f {
        DockFilter::All => true,
        DockFilter::Running => docker_state(d) == "running",
        DockFilter::Stopped => docker_state(d) != "running",
    }
}

/// Green / amber / red for text on the theme's background (the light theme takes darker shades).
fn good(p: &Palette) -> Color32 {
    if p.dark { crate::kit::GREEN } else { Color32::from_rgb(0x1a, 0x7f, 0x37) }
}

fn warn(p: &Palette) -> Color32 {
    if p.dark { Color32::from_rgb(0xe3, 0xb3, 0x41) } else { Color32::from_rgb(0x9a, 0x67, 0x00) }
}

fn bad(p: &Palette) -> Color32 {
    if p.dark { Color32::from_rgb(0xff, 0x7b, 0x72) } else { Color32::from_rgb(0xcf, 0x22, 0x2e) }
}

/// Whether a dialog or a menu is open over the page.
fn covered(ctx: &egui::Context) -> bool {
    egui::Popup::is_any_open(ctx) || ctx.memory(|m| m.top_modal_layer().is_some())
}

fn modal_frame(p: &Palette) -> egui::Frame {
    egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18)
}

/// `want` wide, or less in a small window.
fn modal_width(ctx: &egui::Context, want: f32) -> f32 {
    (ctx.content_rect().width() - 80.0).clamp(240.0, want)
}

/// "Tắt" or "5 s".
fn refresh_label(secs: u32) -> String {
    if secs == 0 { crate::i18n::t("Tắt").to_string() } else { format!("{secs} s") }
}

/// Process table columns for a table `width` wide; BusyBox (`basic`) has no CPU, memory or RSS.
fn proc_cols(width: f32, basic: bool) -> Vec<PCol> {
    let mut v = vec![PCol::Pid];
    if width >= 520.0 {
        v.push(PCol::User);
    }
    if !basic {
        v.push(PCol::Cpu);
        if width >= 520.0 {
            v.push(PCol::Mem);
        }
        if width >= 720.0 {
            v.push(PCol::Rss);
        }
    }
    if width >= 720.0 || (basic && width >= 520.0) {
        v.push(PCol::Time);
    }
    v.extend([PCol::Cmd, PCol::Act]);
    v
}

/// A line of the server list: the pinned header, a group header (name, servers, folded) or a
/// server (its index in the host list, pinned).
#[derive(Debug, PartialEq)]
enum HostRow {
    Pinned(usize),
    Group(String, usize, bool),
    Host(usize, bool),
}

/// The server list for search `q` (lowercase): pinned servers first under their own header (in the
/// order they were pinned), then the rest by group. Folded groups keep their header only, except
/// while searching. After the pinned block the servers without a group get a header too, so they
/// do not look pinned.
fn host_rows(hosts: &[Value], pinned: &[String], collapsed: &HashSet<String>, q: &str) -> Vec<HostRow> {
    let is_pinned = |h: &Value| h["id"].as_str().is_some_and(|id| pinned.iter().any(|x| x == id));
    let mut out = Vec::new();
    let pins: Vec<usize> = pinned.iter().filter_map(|id| hosts.iter().position(|h| h["id"] == id.as_str())).filter(|&i| host_matches(&hosts[i], q)).collect();
    if !pins.is_empty() {
        out.push(HostRow::Pinned(pins.len()));
        out.extend(pins.iter().map(|&i| HostRow::Host(i, true)));
    }
    let mut rest: Vec<usize> = (0..hosts.len()).filter(|&i| !is_pinned(&hosts[i]) && host_matches(&hosts[i], q)).collect();
    // A hand-edited hosts file can list a group's servers apart: keep each group together (in the
    // order groups first appear), or it would get two headers. Servers without a group come
    // first, as the backend sorts them: below a group, with no header, they would look in it.
    let mut order: Vec<&str> = vec![""];
    for &i in &rest {
        let g = hosts[i]["group"].as_str().unwrap_or("");
        if !order.contains(&g) {
            order.push(g);
        }
    }
    rest.sort_by_key(|&i| order.iter().position(|g| *g == hosts[i]["group"].as_str().unwrap_or("")));
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for &i in &rest {
        *counts.entry(hosts[i]["group"].as_str().unwrap_or("")).or_insert(0) += 1;
    }
    let mut last: Option<&str> = None;
    for &i in &rest {
        let group = hosts[i]["group"].as_str().unwrap_or("");
        let folded = q.is_empty() && collapsed.contains(group);
        if last != Some(group) && (!group.is_empty() || !pins.is_empty()) {
            out.push(HostRow::Group(group.to_string(), counts[group], folded));
        }
        last = Some(group);
        if !folded {
            out.push(HostRow::Host(i, false));
        }
    }
    out
}

/// A list header in spaced capitals with its icon (chevron or pin) and count; click to fold.
fn group_header(ui: &mut egui::Ui, p: &Palette, label: &str, n: usize, icon: &str) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 22.0), egui::Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(r, 5.0, p.bg3);
    }
    crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(r.left() + 9.0, r.center().y), egui::vec2(12.0, 12.0)), icon, 12.0, p.fg3);
    let name = crate::kit::elide(ui, &label.to_uppercase(), r.width() - 48.0, 11.0);
    let spaced: String = name.chars().flat_map(|c| [c, '\u{200A}']).collect();
    ui.painter().text(egui::pos2(r.left() + 20.0, r.center().y), egui::Align2::LEFT_CENTER, spaced, egui::FontId::new(11.0, crate::theme::semibold()), p.fg2);
    ui.painter().text(egui::pos2(r.right() - 6.0, r.center().y), egui::Align2::RIGHT_CENTER, n.to_string(), egui::FontId::proportional(11.0), p.fg3);
    resp
}

/// Pins a server (to the end of the pinned list) or unpins it.
fn toggle_pin(pinned: &mut Vec<String>, id: &str) {
    if pinned.iter().any(|x| x == id) {
        pinned.retain(|x| x != id);
    } else {
        pinned.push(id.to_string());
    }
}

/// `user@host` for launching ssh, or None when either part could run a command in cmd.exe / wt.exe
/// or be read as an ssh option: the host is letters, digits and `.` `-` `_` `:` (names, IPv4,
/// IPv6), the user also `\\` (DOMAIN\\user); neither may be empty or start with `-`.
fn ssh_target(h: &Value) -> Option<String> {
    let user = h["user"].as_str().unwrap_or("").trim();
    let host = h["host"].as_str().unwrap_or("").trim();
    let ok = |s: &str, extra: &[char]| !s.is_empty() && !s.starts_with('-') && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') || extra.contains(&c));
    (ok(user, &['\\']) && ok(host, &[':'])).then(|| format!("{user}@{host}"))
}

/// ssh's arguments for a server, its target last; with `container`, a shell inside that running
/// container (as a RemoteCommand, so the target stays the last argument, which the terminal
/// checks). None when the target or the container's name is not plain (see [`ssh_target`]).
fn ssh_args(h: &Value, container: Option<&str>) -> Option<Vec<String>> {
    let target = ssh_target(h)?;
    let mut args = vec!["-p".to_string(), h["port"].as_u64().unwrap_or(22).to_string()];
    if h["auth"] == "key" {
        if let Some(k) = h["keyPath"].as_str().filter(|k| !k.is_empty()) {
            args.extend(["-i".to_string(), k.to_string()]);
        }
    }
    if let Some(c) = container {
        // Docker's own rule for names; it also keeps the remote shell from reading anything in it.
        if !c.starts_with(|x: char| x.is_ascii_alphanumeric()) || !c.chars().all(|x| x.is_ascii_alphanumeric() || matches!(x, '_' | '.' | '-')) {
            return None;
        }
        args.extend(["-o".to_string(), "RequestTTY=yes".into(), "-o".into(), format!("RemoteCommand=docker exec -it {c} sh")]);
    }
    // `--` ends ssh's options: nothing after it is read as one.
    args.extend(["--".to_string(), target]);
    Some(args)
}

/// Opens an ssh session (or a shell in `container`, with `sudo` when only root may) in a tab of the
/// Terminal tool.
fn open_terminal(ctx: &egui::Context, h: &Value, container: Option<&str>, sudo: bool, actions: &mut Vec<crate::Action>) {
    match ssh_args(h, container) {
        Some(mut args) => {
            if sudo {
                for a in &mut args {
                    if let Some(c) = a.strip_prefix("RemoteCommand=") {
                        *a = format!("RemoteCommand=sudo {c}");
                    }
                }
            }
            let server = h["name"].as_str().filter(|n| !n.is_empty()).or(h["host"].as_str()).unwrap_or("ssh");
            let title = container.map_or_else(|| server.to_string(), |c| format!("{c} · {server}"));
            actions.push(crate::Action::Ssh(title, args));
        }
        None => crate::kit::toast(ctx, crate::kit::Kind::Error, crate::i18n::t("Tên người dùng hoặc địa chỉ server có ký tự không dùng được cho ssh.")),
    }
}

/// The server's key file when its path has only characters wt.exe and cmd.exe leave alone.
fn plain_key_path(h: &Value) -> Option<String> {
    let k = h["keyPath"].as_str().filter(|_| h["auth"] == "key")?.trim();
    (!k.is_empty() && !k.starts_with('-') && k.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '\\' | '/' | ':' | '.' | '_' | '-' | '~'))).then(|| k.to_string())
}

/// Why a server could not be read, from the backend's message.
#[derive(Clone, Copy, PartialEq, Debug)]
enum ConnProblem {
    /// Not reached, or the connection dropped: worth trying again by itself.
    Network,
    /// Wrong user, password or key. Never retried by itself: fail2ban and the like would lock
    /// this PC out.
    Login,
    /// The server's host key changed: nothing to retry until the user decides.
    HostKey,
}

fn conn_problem(e: &str) -> ConnProblem {
    if e.contains("Host key của") {
        ConnProblem::HostKey
    } else if ["Đăng nhập SSH thất bại", "Chưa lưu mật khẩu", "Không tìm thấy private key", "Không đọc được key"].iter().any(|w| e.contains(w)) {
        ConnProblem::Login
    } else {
        ConnProblem::Network
    }
}

/// Whether a failed or partial read says the user may not see it (root could).
fn needs_sudo(e: &str) -> bool {
    let e = e.to_ascii_lowercase();
    e.contains("permission denied") || e.contains("not seeing messages from other users")
}

/// `sudo <command>` without sudo, when running the rest as a whole under sudo means the same: no
/// sudo options, and nothing the user's own shell would do first (pipes, redirections, `&&`,
/// variables, `~`, wildcards).
fn plain_sudo(cmd: &str) -> Option<&str> {
    let rest = cmd.trim().strip_prefix("sudo ")?.trim_start();
    (!rest.is_empty() && !rest.starts_with('-') && !rest.contains(['|', '&', ';', '<', '>', '(', ')', '`', '$', '~', '*', '?', '[', '{', '\n'])).then_some(rest)
}

/// Whether sudo refused to start the command because it had no terminal to ask for the password
/// on ("no tty present" before sudo 1.9). Anything on stdout, another exit code than sudo's own 1 or
/// a line of another program on stderr means something did run: that is never repeated.
fn sudo_wants_password(v: &Value) -> bool {
    let err = v["stderr"].as_str().unwrap_or("");
    v["code"] == 1 && err.lines().all(|l| l.trim().is_empty() || l.starts_with("sudo:")) && v["stdout"].as_str().unwrap_or("").trim().is_empty() && ["a terminal is required", "a password is required", "no tty present and no askpass program"].iter().any(|m| err.contains(m))
}

/// The exit code of [`kill_guard`] when the process is not the one of the list.
const GONE: i64 = 97;

/// Shell line that ends the script with [`GONE`] unless process `pid` was already running `secs`
/// ago, when the list was read: a PID is given out again after its process ended, or after a
/// reboot. Both start times come from /proc (in 1/100 s), awk's own standing for "now", so neither
/// clock matters; one second is allowed for rounding.
fn kill_guard(pid: u32, secs: u64) -> String {
    let ticks = secs.saturating_sub(1).saturating_mul(100);
    format!("awk '{{sub(/.*\\) /, \"\"); t[NR] = $20}} END {{exit !(NR == 2 && t[1] - t[2] >= {ticks})}}' /proc/self/stat /proc/{pid}/stat 2>/dev/null || exit {GONE}")
}

/// The 25 biggest folders on a mount, itself first (`-x`: other disks mounted under it left out).
fn big_dirs_cmd(mount: &str) -> String {
    format!("du -xh --max-depth=2 {} 2>/dev/null | sort -rh | head -n 25", sh_quote(mount))
}

/// The question before a typed command that can delete, stop or reboot something (`what`).
fn risky_confirm(cmd: String, what: &str, sudo: bool) -> Confirm {
    Confirm {
        title: crate::i18n::t("Chạy lệnh có thể gây thay đổi lớn?").to_string(),
        detail: crate::i18n::tf(format!("Lệnh có \"{what}\": có thể xoá, dừng hoặc khởi động lại thứ gì đó trên server.")),
        ok: crate::i18n::t("Chạy"),
        danger: true,
        cmd,
        sudo,
        alt: None,
        host: String::new(),
        host_name: String::new(),
        run: true,
        proc: None,
    }
}

/// % used of a disk; df can print more than 100 (reserved blocks used by root).
fn disk_pct(d: &Value) -> f32 {
    d["pct"].as_u64().unwrap_or(0).min(100) as f32
}

/// Space between the name, bar and numbers of a disk row.
const DISK_GAP: f32 = 14.0;

/// The widths of a disk row `w` wide whose longest name and numbers measure `names` and
/// `numbers`: they get at most 30 % and 45 %, the bar the rest.
fn disk_widths(w: f32, names: f32, numbers: f32) -> (f32, f32, f32) {
    let name = (names.ceil() + 1.0).min((w * 0.3).floor());
    let num = (numbers.ceil() + 1.0).min((w * 0.45).floor());
    (name, (w - name - num - 2.0 * DISK_GAP).max(24.0), num)
}

/// The ssh command line for a server, to paste in a terminal: `ssh [-p N] [-i key] user@host`.
fn ssh_command(h: &Value) -> String {
    let mut s = String::from("ssh");
    let port = h["port"].as_u64().unwrap_or(22);
    if port != 22 {
        s += &format!(" -p {port}");
    }
    if h["auth"] == "key" {
        if let Some(k) = h["keyPath"].as_str().filter(|k| !k.trim().is_empty()) {
            // Double quotes work in cmd, PowerShell and POSIX shells for a path with spaces.
            if k.contains(char::is_whitespace) {
                s += &format!(" -i \"{k}\"");
            } else {
                s += &format!(" -i {k}");
            }
        }
    }
    s += &format!(" {}@{}", h["user"].as_str().unwrap_or(""), h["host"].as_str().unwrap_or(""));
    s
}

/// Why a typed command is asked before it runs: the part that can delete, stop, kill or reboot
/// something ("rm", "systemctl stop", "docker rm", …), or None. Each piece between `;`, `&&`,
/// `|`, … is read from its program name (after sudo, env assignments and the like), so
/// `grep reboot /var/log/syslog` is not caught. Only a hint: the user can always go on.
fn risky(cmd: &str) -> Option<String> {
    risky_in(&join_lines(cmd), 0, true)
}

/// Joins lines continued with `\` at their end, as the shell does (`\\` is a backslash, not one).
fn join_lines(cmd: &str) -> String {
    let mut out = String::with_capacity(cmd.len());
    let mut it = cmd.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('\n') => {}
            Some('\r') if it.peek() == Some(&'\n') => {
                it.next();
            }
            Some(n) => out.extend([c, n]),
            None => out.push(c),
        }
    }
    out
}

/// [`risky`] on joined lines. `depth`: how many `sh -c` this is inside; `scan`: see [`risky_words`].
fn risky_in(cmd: &str, depth: u8, scan: bool) -> Option<String> {
    if depth > 8 {
        return None;
    }
    cmd.split(|c| matches!(c, ';' | '&' | '|' | '\n' | '(' | ')' | '`')).find_map(|seg| {
        let seg_t = seg.trim();
        // Writing straight onto a disk (cloud VMs name theirs vda / xvda).
        if seg_t.contains('>') && ["sd", "nvme", "vd", "xvd", "hd", "mmcblk"].iter().any(|d| [">/dev/", "> /dev/"].iter().any(|r| seg_t.contains(&format!("{r}{d}")))) {
            return Some("> /dev/…".into());
        }
        risky_words(&seg_t.split_whitespace().collect::<Vec<_>>(), depth, scan)
    })
}

/// [`risky`] for the words of one command. `scan`: a command given to `docker exec` and the like is
/// looked for at every word after it, as their options are too many to know, and one given to
/// `find` at every `-exec`; off inside such a look, which covers the rest already.
fn risky_words(words: &[&str], depth: u8, scan: bool) -> Option<String> {
    const ALWAYS: [&str; 20] = [
        "rm", "rmdir", "shred", "wipefs", "dd", "fdisk", "sfdisk", "parted", "reboot", "shutdown", "poweroff", "halt", "kill", "pkill", "killall", "userdel", "groupdel", "truncate", "deluser", "umount",
    ];
    // `\rm`, `'rm'` and `/bin/rm` run the same program.
    // A quote or backslash left at either end belongs to a `sh -c '…'` that was split at `;`.
    let bare = |w: &str| -> String { w.trim_matches(['\'', '"', '\\']).to_string() };
    let base = |w: &str| -> String { bare(w).rsplit('/').next().unwrap_or("").to_string() };
    let mut i = 0;
    while i < words.len() {
        let w = words[i];
        // Shell keywords before a command: `for f in *; do rm "$f"; done`, `if …; then reboot; fi`.
        if matches!(w, "do" | "then" | "else" | "elif" | "if" | "while" | "until" | "!" | "{") {
            i += 1;
            continue;
        }
        if w.find('=').is_some_and(|e| e > 0 && !w[..e].contains('/') && !w.starts_with('-')) {
            // `A="x y" rm`: the value may be several words. A quote before the name is `eval`'s.
            i = if w.starts_with(['\'', '"']) { i + 1 } else { word_end(words, i) };
            continue;
        }
        let wrapper = base(w);
        if !matches!(wrapper.as_str(), "sudo" | "doas" | "nohup" | "time" | "exec" | "command" | "nice" | "ionice" | "xargs" | "env" | "stdbuf" | "timeout" | "setsid" | "watch" | "eval" | "chroot") {
            break;
        }
        i += 1;
        // Their options, and the value of the ones that take one (sudo -u root, but not
        // sudo -n, which takes none).
        while i < words.len() && words[i].starts_with('-') {
            if takes_value(wrapper_value_opts(&wrapper), words[i]) {
                i += 1;
            }
            i = word_end(words, i);
        }
        // timeout's duration and chroot's folder come before the command.
        if matches!(wrapper.as_str(), "timeout" | "chroot") {
            i = word_end(words, i);
        }
    }
    let first = bare(words.get(i)?);
    let prog = base(&first);
    let prog = prog.as_str();
    let args = &words[i + 1..];
    // The same words to compare with, without quotes: in `bash -c 'cd /x; git reset --hard'` the
    // last piece ends in `--hard'`. (`args` keeps them: they tell where a value ends.)
    let plain: Vec<String> = args.iter().map(|a| bare(a)).collect();
    // A command handed to a shell (`bash -c '…'`, `su -c '…'`), to BusyBox or to another server
    // is read too.
    let inner = match prog {
        "sh" | "bash" | "dash" | "zsh" | "ash" | "ksh" | "su" => {
            args.iter().position(|a| *a == "--command" || (a.starts_with('-') && !a.starts_with("--") && a.contains('c'))).map(|k| args[k + 1..].join(" "))
        }
        "busybox" => Some(args.join(" ")),
        "ssh" => {
            let mut k = 0;
            let mut host = false;
            while k < args.len() && (args[k].starts_with('-') || !host) {
                if !args[k].starts_with('-') {
                    host = true;
                } else if takes_value(value_opts(prog), args[k]) {
                    k += 1;
                }
                k = word_end(args, k);
            }
            args.get(k..).map(|a| a.join(" "))
        }
        _ => None,
    };
    if let Some(hit) = inner.and_then(|s| risky_in(&s.replace(['\'', '"'], " "), depth + 1, scan)) {
        return Some(hit);
    }
    let has = |set: &[&str]| plain.iter().any(|a| set.contains(&a.as_str()));
    let pos = || positionals(args, value_opts(prog));
    let sub = |set: &[&str]| pos().iter().take(2).find(|a| set.contains(a)).map(|a| a.to_string());
    // `docker exec web rm …`: may ask once too often, never misses.
    let handed = || {
        let v = sub(&["exec", "run"]).filter(|_| scan)?;
        let at = plain.iter().position(|a| *a == v)?;
        (at + 1..args.len()).find_map(|k| risky_words(&args[k..], depth, false))
    };
    match prog {
        p if ALWAYS.contains(&p) => Some(p.to_string()),
        p if p.starts_with("mkfs") => Some(p.to_string()),
        "init" | "telinit" if has(&["0", "6"]) => Some(format!("{prog} {}", if has(&["0"]) { "0" } else { "6" })),
        "chmod" | "chown" | "chgrp" if plain.iter().any(|a| a == "-R" || a == "--recursive" || (a.starts_with('-') && !a.starts_with("--") && a.contains('R'))) => Some(format!("{prog} -R")),
        // A word like `-exec` first: the rest of a find after its `\( … \)`, where it was split.
        p if p == "find" || p.starts_with('-') => {
            let rest = &words[i..];
            if p == "-delete" || has(&["-delete"]) {
                return Some("find -delete".into());
            }
            (0..rest.len()).filter(|&k| scan && matches!(bare(rest[k]).as_str(), "-exec" | "-execdir")).find_map(|k| risky_words(&rest[k + 1..], depth, false)).map(|v| format!("find -exec {v}"))
        }
        "crontab" if has(&["-r"]) => Some("crontab -r".into()),
        "iptables" | "ip6tables" if has(&["-F", "--flush", "-X", "--delete-chain"]) => Some(format!("{prog} -F")),
        "systemctl" => sub(&["stop", "restart", "disable", "mask", "kill", "reboot", "poweroff", "halt", "isolate", "rescue", "emergency"]).map(|v| format!("systemctl {v}")),
        "service" => plain.get(1).filter(|v| matches!(v.as_str(), "stop" | "restart")).map(|v| format!("service {v}")),
        _ if first.contains("/init.d/") => plain.first().filter(|v| matches!(v.as_str(), "stop" | "restart")).map(|v| format!("{prog} {v}")),
        "docker" | "podman" => sub(&["rm", "rmi", "stop", "kill", "restart", "prune", "down"]).map(|v| format!("{prog} {v}")).or_else(handed),
        "docker-compose" => sub(&["down", "rm", "stop", "kill", "restart"]).map(|v| format!("docker-compose {v}")).or_else(handed),
        "kubectl" => sub(&["delete", "drain", "restart"]).map(|v| format!("kubectl {v}")).or_else(handed),
        "git" if pos().first() == Some(&"reset") && has(&["--hard"]) => Some("git reset --hard".into()),
        "git" if pos().first() == Some(&"clean") && plain.iter().any(|a| a == "--force" || (a.starts_with('-') && !a.starts_with("--") && a.contains('f'))) => Some("git clean -f".into()),
        "apt" | "apt-get" | "yum" | "dnf" | "zypper" | "apk" | "pacman" => sub(&["remove", "purge", "autoremove", "erase", "del"]).or_else(|| (prog == "pacman" && plain.iter().any(|a| a.starts_with("-R") || a == "--remove")).then(|| "-R".to_string())).map(|v| format!("{prog} {v}")),
        _ => None,
    }
}

/// Options before a program's subcommand that take the next word as their value. Only those: a flag
/// listed by mistake would hide the subcommand after it.
fn value_opts(prog: &str) -> &'static [&'static str] {
    match prog {
        "docker" | "podman" | "docker-compose" => &[
            "-f", "--file", "-p", "--project-name", "--profile", "--env-file", "--project-directory", "-H", "--host", "-c", "--context", "--config", "-l", "--log-level", "--ansi", "--parallel", "--progress", "--tlscacert", "--tlscert", "--tlskey", "--url", "--connection", "--identity", "--root", "--runroot",
        ],
        "systemctl" => &["-H", "--host", "-M", "--machine", "-t", "--type", "-p", "--property", "-P", "-n", "--lines", "-o", "--output", "-s", "--signal", "--state", "--root", "--job-mode", "--kill-who", "--kill-whom", "--what", "--when", "--message"],
        "kubectl" => &["-n", "--namespace", "--context", "--cluster", "--kubeconfig", "--user", "-s", "--server", "--token", "--as", "--as-group", "--request-timeout", "--certificate-authority", "--client-certificate", "--client-key", "--cache-dir", "--username", "--password", "--tls-server-name", "-v"],
        "git" => &["-C", "-c", "--git-dir", "--work-tree", "--namespace"],
        "apt" | "apt-get" => &["-o", "--option", "-c", "--config-file", "-t", "--target-release", "--default-release"],
        "yum" | "dnf" => &["-c", "--config", "-d", "--debuglevel", "-e", "--errorlevel", "-x", "--exclude", "--enablerepo", "--disablerepo", "--repo", "--repoid", "--installroot", "--setopt", "--releasever"],
        "zypper" => &["-c", "--config", "-R", "--root", "-D", "--reposd-dir", "-C", "--cache-dir"],
        "ssh" => &["-b", "-B", "-c", "-D", "-E", "-e", "-F", "-I", "-i", "-J", "-L", "-l", "-m", "-O", "-o", "-p", "-Q", "-R", "-S", "-W", "-w"],
        "apk" => &["-p", "--root", "-X", "--repository", "--arch", "--keys-dir", "--repositories-file"],
        _ => &[],
    }
}

/// The words of `args` that are neither options nor the values of `opts` (`--opt=value` is one
/// word), without quotes. A quoted value with spaces is one value.
fn positionals<'a>(args: &[&'a str], opts: &[&str]) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if !args[i].starts_with('-') {
            out.push(args[i].trim_matches(['\'', '"']));
        } else if takes_value(opts, args[i]) {
            i += 1;
        }
        i = word_end(args, i);
    }
    out
}

/// Whether the next word is the value of option `w`: one of `opts`, or short options in one word
/// whose last letter is one (`-iu root`; in `-uroot` the value is there already).
fn takes_value(opts: &[&str], w: &str) -> bool {
    if w.starts_with("--") {
        return opts.contains(&w);
    }
    let Some(letters) = w.strip_prefix('-') else { return false };
    letters.char_indices().find(|(_, c)| opts.iter().any(|o| o.strip_prefix('-').is_some_and(|x| x.chars().eq([*c])))).is_some_and(|(k, c)| k + c.len_utf8() == letters.len())
}

/// The index after the shell word that starts at `words[i]`: an opened quote, or an escaped space,
/// runs on over the next words.
fn word_end(words: &[&str], mut i: usize) -> usize {
    let mut quote = None;
    while let Some(w) = words.get(i) {
        i += 1;
        quote = open_quote(w, quote);
        if quote.is_none() && !w.ends_with('\\') {
            break;
        }
    }
    i.min(words.len())
}

/// The quote still open after `word`, which starts inside `quote`. The other kind of quote is
/// plain text inside one (`"it's.yml"`).
fn open_quote(word: &str, quote: Option<char>) -> Option<char> {
    word.chars().fold(quote, |q, c| match q {
        None if matches!(c, '"' | '\'') => Some(c),
        Some(o) if o == c => None,
        _ => q,
    })
}

/// The options of a command prefix (`sudo`, `nice`, `xargs`…) that take the next word as their
/// value, so that word is not read as the program.
fn wrapper_value_opts(wrapper: &str) -> &'static [&'static str] {
    match wrapper {
        "sudo" => &["-u", "-g", "-C", "-p", "-h", "-U", "-r", "-t", "-D", "-R", "-T", "--user", "--group", "--prompt", "--host", "--chdir", "--other-user", "--close-from", "--role", "--type", "--chroot", "--command-timeout"],
        "doas" => &["-u", "-C"],
        "nice" => &["-n", "--adjustment"],
        "ionice" => &["-c", "-n", "-p", "-P", "-u", "--class", "--classdata"],
        "xargs" => &["-n", "-I", "-L", "-P", "-s", "-d", "-E", "-a", "--max-args", "--max-procs", "--delimiter", "--arg-file", "--max-lines", "--max-chars"],
        "env" => &["-u", "-C", "--unset", "--chdir"],
        "stdbuf" => &["-i", "-o", "-e", "--input", "--output", "--error"],
        "timeout" => &["-s", "-k", "--signal", "--kill-after"],
        "watch" => &["-n", "--interval", "-q", "--equexit"],
        "chroot" => &["--userspec", "--groups"],
        "time" => &["-f", "-o", "--format", "--output"],
        _ => &[],
    }
}

/// `q` is lowercase; matches a saved command's name or command.
fn snip_matches(s: &Snippet, q: &str) -> bool {
    q.is_empty() || s.name.to_lowercase().contains(q) || s.cmd.to_lowercase().contains(q)
}

/// How long a command took: "850 ms", "4.2 s", "2m 05s".
fn fmt_took(d: std::time::Duration) -> String {
    let ms = d.as_millis();
    if ms < 1000 {
        format!("{ms} ms")
    } else if ms < 60_000 {
        format!("{:.1} s", ms as f64 / 1000.0)
    } else {
        let s = d.as_secs();
        format!("{}m {:02}s", s / 60, s % 60)
    }
}

/// The name to put on a command's output when it ran on another server than the one shown (its id
/// if it has no name).
fn foreign_host<'a>(selected: Option<&str>, host: &'a str, name: &'a str) -> Option<&'a str> {
    (selected != Some(host)).then_some(if name.is_empty() { host } else { name })
}

/// Adds a command run to a server's history: newest last, no repeats, at most `CMD_HISTORY_MAX`.
fn push_history(h: &mut Vec<String>, cmd: &str) {
    let cmd = cmd.trim();
    if cmd.is_empty() {
        return;
    }
    h.retain(|c| c != cmd);
    h.push(cmd.to_string());
    if h.len() > CMD_HISTORY_MAX {
        h.drain(..h.len() - CMD_HISTORY_MAX);
    }
}

/// ↑ / ↓ in a history of `len` commands: None is the line being typed, below the newest.
fn hist_step(len: usize, pos: Option<usize>, up: bool) -> Option<usize> {
    match (pos, up) {
        (_, true) if len == 0 => None,
        (None, true) => Some(len - 1),
        (Some(i), true) => Some(i.min(len - 1).saturating_sub(1)),
        (None, false) => None,
        (Some(i), false) => (i + 1 < len).then_some(i + 1),
    }
}

/// Read-only commands to start the saved list with, on a click: name, command.
const STARTERS: [(&str, &str); 8] = [
    ("Dung lượng ổ đĩa", "df -h"),
    ("Bộ nhớ", "free -h"),
    ("Log lớn nhất", "du -ah /var/log 2>/dev/null | sort -rh | head -n 20"),
    ("Cổng đang nghe", "ss -ltnp"),
    ("Lịch chạy của systemd", "systemctl list-timers --all --no-pager"),
    ("Lịch cron của tôi", "crontab -l"),
    ("Tài nguyên container", "docker stats --no-stream"),
    ("Đăng nhập gần đây", "last -n 20"),
];

/// Adds the starter commands `list` does not have yet.
fn add_starters(list: &mut Vec<Snippet>) {
    for (name, cmd) in STARTERS {
        if !list.iter().any(|s| s.cmd == cmd) {
            upsert_snippet(list, None, crate::i18n::t(name), cmd);
        }
    }
}

/// Saves a snippet: replaces the one at `index`, or adds it. An empty name takes the command's
/// first line. Returns false (nothing saved) for an empty command.
fn upsert_snippet(list: &mut Vec<Snippet>, index: Option<usize>, name: &str, cmd: &str) -> bool {
    let cmd = cmd.trim();
    if cmd.is_empty() {
        return false;
    }
    let name = match name.trim() {
        "" => cmd.lines().next().unwrap_or(cmd).chars().take(40).collect(),
        n => n.to_string(),
    };
    let s = Snippet { name, cmd: cmd.to_string() };
    match index.filter(|&i| i < list.len()) {
        Some(i) => list[i] = s,
        None => list.push(s),
    }
    true
}

fn fmt_uptime(s: f64) -> String {
    let s = s as u64;
    let (d, h, m) = (s / 86400, s % 86400 / 3600, s % 3600 / 60);
    if d > 0 { format!("{d}d {h}h") } else if h > 0 { format!("{h}h {m}m") } else { format!("{m}m") }
}

/// Quotes `s` for a POSIX shell: nothing is special inside single quotes, and a `'` becomes `'\''`.
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// `systemctl <verb>` for a service listed by the overview (its name without ".service").
fn service_cmd(verb: &str, name: &str) -> String {
    format!("systemctl {verb} -- {}", sh_quote(&format!("{name}.service")))
}

/// Whether `typed` names another log than the one open.
fn other_log(open: Option<&str>, typed: &str) -> bool {
    open.map(str::trim) != Some(typed.trim())
}

/// The read-only command printing the last `n` lines of a log; None while a file or container
/// name is missing. An empty unit reads the whole journal.
fn log_cmd(kind: LogKind, target: &str, n: u32) -> Option<String> {
    log_cmd_since(kind, target, n, 0)
}

/// [`log_cmd`] limited to the last `mins` minutes (0: no limit) for the journal and Docker; a
/// file has no time to filter on and reads its last lines as before.
fn log_cmd_since(kind: LogKind, target: &str, n: u32, mins: u32) -> Option<String> {
    let t = target.trim();
    let since = |s: String| if mins == 0 { String::new() } else { s };
    match kind {
        LogKind::File if !t.is_empty() => Some(format!("tail -n {n} -- {}", sh_quote(t))),
        LogKind::Journal => {
            let since = since(format!(" --since '{mins} min ago'"));
            match t {
                "" => Some(format!("journalctl --no-pager -n {n}{since}")),
                _ => Some(format!("journalctl --no-pager -n {n}{since} -u {}", sh_quote(t))),
            }
        }
        // docker logs writes the container's stderr to stderr: merge to keep the order.
        LogKind::Docker if !t.is_empty() => Some(format!("docker logs{} --tail {n} -- {} 2>&1", since(format!(" --since {mins}m")), sh_quote(t))),
        _ => None,
    }
}

/// Time windows offered for the journal and Docker logs, in minutes (0: all).
const LOG_SINCE: [(u32, &str); 5] = [(0, "Mọi lúc"), (15, "15 phút qua"), (60, "1 giờ qua"), (360, "6 giờ qua"), (1440, "24 giờ qua")];

/// Choices under the target field: common log files, or this server's services / containers.
fn log_suggestions(kind: LogKind, o: &Value) -> Vec<String> {
    let names = |key: &str| -> Vec<String> { o[key].as_array().map(|a| a.iter().filter_map(|x| x["name"].as_str().map(str::to_string)).collect()).unwrap_or_default() };
    match kind {
        LogKind::File => LOG_FILES.iter().map(|s| s.to_string()).collect(),
        LogKind::Journal => names("services"),
        LogKind::Docker => names("docker"),
    }
}

/// 2 for an error line, 1 for a warning, 0 otherwise (colours the log viewer).
fn line_level(line: &str) -> u8 {
    let l = line.to_ascii_lowercase();
    if ["error", "fatal", "crit", "panic", "emerg", "fail"].iter().any(|w| l.contains(w)) {
        2
    } else if l.contains("warn") {
        1
    } else {
        0
    }
}

/// `s` without terminal escape codes (colours, cursor moves, window titles, links), CRLF line
/// ends as LF, and a line redrawn with `\r` (progress bars) as its last state. Borrowed when
/// there is nothing to change.
fn clean_output(s: &str) -> std::borrow::Cow<'_, str> {
    if !s.contains(['\x1b', '\r']) {
        return std::borrow::Cow::Borrowed(s);
    }
    let mut t = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\x1b' {
            t.push(c);
            continue;
        }
        match it.next() {
            // CSI: parameters up to a final byte `@`…`~` ("\x1b[1;32m").
            Some('[') => {
                for c in it.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            // OSC: up to BEL or ESC \ (titles, hyperlinks).
            Some(']') => {
                while let Some(c) = it.next() {
                    if c == '\x07' {
                        break;
                    }
                    if c == '\x1b' {
                        if it.peek() == Some(&'\\') {
                            it.next();
                        }
                        break;
                    }
                }
            }
            // Character set choice: ESC ( B.
            Some('('..='/') => {
                it.next();
            }
            _ => {}
        }
    }
    let mut out = String::with_capacity(t.len());
    for (i, line) in t.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let line = line.strip_suffix('\r').unwrap_or(line);
        out.push_str(line.rsplit('\r').find(|part| !part.is_empty()).unwrap_or(""));
    }
    std::borrow::Cow::Owned(out)
}

/// Byte ranges of `line` holding `q` (lowercase), case-insensitively and without overlaps;
/// always on character boundaries, also where lowercasing changes a character's length.
fn match_ranges(line: &str, q: &str) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    if q.is_empty() {
        return out;
    }
    // The length of the hit at the start of `rest`, if there is one.
    let hit = |rest: &str| -> Option<usize> {
        let mut want = q.chars().peekable();
        for (off, c) in rest.char_indices() {
            if want.peek().is_none() {
                return Some(off);
            }
            if !c.to_lowercase().all(|l| want.next() == Some(l)) {
                return None;
            }
        }
        want.peek().is_none().then_some(rest.len())
    };
    let mut start = 0;
    while let Some(c) = line[start..].chars().next() {
        match hit(&line[start..]) {
            Some(n) => {
                out.push(start..start + n);
                start += n;
            }
            None => start += c.len_utf8(),
        }
    }
    out
}

/// A log or command output laid out for the viewer: lines coloured by level when `levels`
/// (errors red, warnings amber), and every hit of the filter `q` (lowercase) marked.
fn output_job(text: &str, q: &str, levels: bool, font: egui::FontId, p: &Palette) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let hit_bg = Color32::from_rgba_unmultiplied(0xea, 0x5c, 0x00, if p.dark { 90 } else { 70 });
    for line in text.split_inclusive('\n') {
        let c = match if levels { line_level(line) } else { 0 } {
            2 => bad(p),
            1 => warn(p),
            _ => p.fg,
        };
        let plain = egui::text::TextFormat::simple(font.clone(), c);
        let mut at = 0;
        for r in match_ranges(line, q) {
            job.append(&line[at..r.start], 0.0, plain.clone());
            job.append(&line[r.clone()], 0.0, egui::text::TextFormat { background: hit_bg, ..plain.clone() });
            at = r.end;
        }
        job.append(&line[at..], 0.0, plain);
    }
    job
}

/// Bytes of command output drawn at most; the rest is cut from the start.
const OUT_SHOW_MAX: usize = 512 * 1024;

/// A command's stdout then its stderr, a line break between them when stdout does not end in one
/// (otherwise the first error line is glued to the last output line).
fn join_output(stdout: &str, stderr: &str) -> String {
    let mut s = String::with_capacity(stdout.len() + stderr.len() + 1);
    s.push_str(stdout);
    if !stdout.is_empty() && !stderr.is_empty() && !stdout.ends_with('\n') {
        s.push('\n');
    }
    s.push_str(stderr);
    s
}

/// The last `max` bytes of `text` at most, starting on a whole line when one begins in them (on a
/// character boundary otherwise), and whether anything was cut.
fn clip_tail(text: &str, max: usize) -> (&str, bool) {
    if text.len() <= max {
        return (text, false);
    }
    let mut start = text.len() - max;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    let rest = &text[start..];
    match rest.find('\n') {
        Some(nl) if nl + 1 < rest.len() => (&rest[nl + 1..], true),
        _ => (rest, true),
    }
}

/// The lines containing `q` (already lowercase), case-insensitively.
fn filter_lines(text: &str, q: &str) -> String {
    text.lines().filter(|l| l.to_lowercase().contains(q)).collect::<Vec<_>>().join("\n")
}

/// The lines containing `q` (lowercase; empty for any) at level `min` or above (`line_level`).
fn filter_log(text: &str, q: &str, min: u8) -> String {
    text.lines().filter(|l| line_level(l) >= min && (q.is_empty() || l.to_lowercase().contains(q))).collect::<Vec<_>>().join("\n")
}

/// A file name for saved output: "<server>-<what>.<ext>", each part reduced to letters, digits
/// and single dashes, at most 40 characters ("web-1-df-h.txt").
fn save_name(host: &str, what: &str, ext: &str) -> String {
    let slug = |s: &str| -> String {
        let mut out = String::new();
        for c in s.chars() {
            if c.is_ascii_alphanumeric() || c == '.' || c == '_' {
                out.push(c.to_ascii_lowercase());
            } else if !out.is_empty() && !out.ends_with('-') {
                out.push('-');
            }
        }
        let out: String = out.trim_matches(|c| c == '-' || c == '.').chars().take(40).collect();
        out.trim_end_matches(['-', '.']).to_string()
    };
    let parts: Vec<String> = [slug(host), slug(what)].into_iter().filter(|s| !s.is_empty()).collect();
    let base = if parts.is_empty() { "output".to_string() } else { parts.join("-") };
    format!("{base}.{ext}")
}

/// Asks where to save `text` on this PC (nothing is written on the server) and says how it went.
fn save_text(ctx: &egui::Context, name: &str, text: &str) {
    let ext = name.rsplit('.').next().unwrap_or("txt").to_string();
    let Some(path) = rfd::FileDialog::new().set_title(crate::i18n::t("Lưu thành")).set_file_name(name).add_filter(ext.as_str(), &[ext.as_str()]).add_filter(crate::i18n::t("Mọi file"), &["*"]).save_file() else { return };
    match std::fs::write(&path, text) {
        Ok(()) => crate::kit::toast(ctx, crate::kit::Kind::Ok, crate::i18n::tf(format!("Đã lưu: {}", path.display()))),
        Err(e) => crate::kit::toast(ctx, crate::kit::Kind::Error, crate::i18n::tf(format!("Không lưu được file: {e}"))),
    }
}

/// Things worth a look in an overview, worst first.
#[derive(Debug, PartialEq)]
enum Alert {
    /// Memory used, %.
    Mem(u8),
    /// Swap used, %.
    Swap(u8),
    /// A disk's mount and % used.
    Disk(String, u8),
    /// The 1-minute load and the number of cores.
    Load(f64, u64),
    /// Failed systemd units.
    Failed(Vec<String>),
    /// Containers that exited with an error.
    Crashed(Vec<String>),
}

impl Alert {
    /// 2 red, 1 amber.
    fn level(&self) -> u8 {
        match self {
            Alert::Mem(p) | Alert::Disk(_, p) => if *p >= 95 { 2 } else { 1 },
            Alert::Swap(_) => 1,
            Alert::Load(l, n) => if *l >= 2.0 * (*n).max(1) as f64 { 2 } else { 1 },
            Alert::Failed(_) | Alert::Crashed(_) => 2,
        }
    }
}

/// The alerts of an overview: memory ≥ 90 %, swap ≥ 80 %, a disk ≥ 90 %, a 1-minute load above
/// the core count, failed units, containers exited with an error. Red ones first.
fn health_alerts(o: &Value) -> Vec<Alert> {
    let pct = |used: u64, total: u64| if total == 0 { 0 } else { (used as f64 * 100.0 / total as f64).round().min(100.0) as u8 };
    let mut v = Vec::new();
    let mem = &o["mem"];
    let m = pct(mem["used"].as_u64().unwrap_or(0), mem["total"].as_u64().unwrap_or(0));
    if m >= 90 {
        v.push(Alert::Mem(m));
    }
    let s = pct(mem["swapUsed"].as_u64().unwrap_or(0), mem["swapTotal"].as_u64().unwrap_or(0));
    if s >= 80 {
        v.push(Alert::Swap(s));
    }
    for d in o["disks"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
        let p = d["pct"].as_u64().unwrap_or(0).min(100) as u8;
        if p >= 90 {
            v.push(Alert::Disk(d["mount"].as_str().unwrap_or("?").to_string(), p));
        }
    }
    let ncpu = o["ncpu"].as_u64().unwrap_or(0);
    let load1 = o["load"][0].as_f64().unwrap_or(0.0);
    if ncpu > 0 && load1 > ncpu as f64 {
        v.push(Alert::Load(load1, ncpu));
    }
    let failed: Vec<String> = o["services"].as_array().map(|a| a.iter().filter(|s| s["active"] == "failed").filter_map(|s| s["name"].as_str().map(str::to_string)).collect()).unwrap_or_default();
    if !failed.is_empty() {
        v.push(Alert::Failed(failed));
    }
    let crashed: Vec<String> = o["docker"].as_array().map(|a| a.iter().filter(|d| docker_level(&docker_state(d), d["status"].as_str().unwrap_or("")) == 2).filter_map(|d| d["name"].as_str().map(str::to_string)).collect()).unwrap_or_default();
    if !crashed.is_empty() {
        v.push(Alert::Crashed(crashed));
    }
    // Stable: same-level alerts keep the order above.
    v.sort_by_key(|a| std::cmp::Reverse(a.level()));
    v
}

/// `o[key]` as text, or "—" when it is missing or blank.
fn text_or_dash(o: &Value, key: &str) -> String {
    match o[key].as_str().map(str::trim) {
        Some(s) if !s.is_empty() => s.to_string(),
        _ => "—".to_string(),
    }
}

/// The kernel release with the machine architecture: "6.8.0-45-generic (x86_64)".
fn kernel_line(o: &Value) -> String {
    let k = text_or_dash(o, "kernel");
    match o["arch"].as_str().map(str::trim) {
        Some(a) if !a.is_empty() => format!("{k} ({a})"),
        _ => k,
    }
}

/// An overview as plain text to paste in a chat or a ticket: the server, system, CPU, memory,
/// swap, disks and what needs a look.
fn overview_summary(o: &Value, title: &str) -> String {
    let size = crate::onedrive::fmt_size;
    let pct = |used: u64, total: u64| if total == 0 { 0.0 } else { used as f64 * 100.0 / total as f64 };
    let mut out = vec![title.trim().to_string()];
    out.push(format!("Hostname: {} · OS: {} · Kernel: {}", text_or_dash(o, "hostname"), text_or_dash(o, "os"), kernel_line(o)));
    out.push(format!("Uptime: {}", fmt_uptime(o["uptime"].as_f64().unwrap_or(0.0))));
    let load: Vec<String> = o["load"].as_array().map(|a| a.iter().map(|x| format!("{:.2}", x.as_f64().unwrap_or(0.0))).collect()).unwrap_or_default();
    let ncpu = o["ncpu"].as_u64().map_or("?".to_string(), |n| n.to_string());
    let cpu = o["cpu"].as_f64().map_or("?".to_string(), |c| format!("{c:.0}%"));
    out.push(format!("CPU: {cpu} · {ncpu} cores · load {}", if load.is_empty() { "—".to_string() } else { load.join(" ") }));
    let mem = &o["mem"];
    let (used, total) = (mem["used"].as_u64().unwrap_or(0), mem["total"].as_u64().unwrap_or(0));
    out.push(format!("{}: {} / {} ({:.0}%)", crate::i18n::t("Bộ nhớ"), size(used), size(total), pct(used, total)));
    let (su, st) = (mem["swapUsed"].as_u64().unwrap_or(0), mem["swapTotal"].as_u64().unwrap_or(0));
    if st > 0 {
        out.push(format!("Swap: {} / {} ({:.0}%)", size(su), size(st), pct(su, st)));
    }
    for d in o["disks"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
        out.push(crate::i18n::tf(format!(
            "Ổ {}: {}% · trống {} / {}",
            d["mount"].as_str().unwrap_or("?"),
            d["pct"].as_u64().unwrap_or(0),
            size(d["avail"].as_u64().unwrap_or(0)),
            size(d["size"].as_u64().unwrap_or(0))
        )));
    }
    for a in health_alerts(o) {
        match a {
            Alert::Failed(v) => out.push(crate::i18n::tf(format!("Dịch vụ lỗi: {}", v.join(", ")))),
            Alert::Crashed(v) => out.push(crate::i18n::tf(format!("Container lỗi: {}", v.join(", ")))),
            _ => {}
        }
    }
    out.join("\n")
}

/// The listening ports as (protocol, local address), by port number then protocol, each once
/// (`ss` lists a port once per address family and sometimes twice).
fn port_list(o: &Value) -> Vec<(String, String)> {
    let port = |local: &str| local.rsplit(':').next().and_then(|p| p.parse::<u32>().ok()).unwrap_or(u32::MAX);
    let mut v: Vec<(String, String)> = o["ports"]
        .as_array()
        .map(|a| a.iter().map(|x| (x["proto"].as_str().unwrap_or("").to_string(), x["local"].as_str().unwrap_or("").to_string())).filter(|(_, l)| !l.is_empty()).collect())
        .unwrap_or_default();
    v.sort_by(|a, b| port(&a.1).cmp(&port(&b.1)).then_with(|| a.0.cmp(&b.0)).then_with(|| a.1.cmp(&b.1)));
    v.dedup();
    v
}

/// "vừa xong", "12 giây trước", "3 phút trước", "2 giờ trước".
fn ago_label(secs: u64) -> String {
    match secs {
        0..=4 => crate::i18n::t("vừa xong").to_string(),
        5..=59 => crate::i18n::tf(format!("{secs} giây trước")),
        60..=3599 => crate::i18n::tf(format!("{} phút trước", secs / 60)),
        _ => crate::i18n::tf(format!("{} giờ trước", secs / 3600)),
    }
}

/// The first `n` whitespace-separated fields of `line` and the rest, inner spacing kept.
fn fields(line: &str, n: usize) -> Option<(Vec<&str>, &str)> {
    let mut out = Vec::with_capacity(n);
    let mut rest = line.trim_start();
    while out.len() < n {
        if rest.is_empty() {
            return None;
        }
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        out.push(&rest[..end]);
        rest = rest[end..].trim_start();
    }
    Some((out, rest.trim_end()))
}

/// Parses `PS_CMD`'s output. The GNU form has no header: pid user pcpu pmem rss etime args.
/// Output starting with a "PID …" header is BusyBox's plain `ps` (the GNU flags failed): its
/// columns are found by name, and what it lacks (CPU, memory, often RSS) is None.
fn parse_ps(out: &str) -> Vec<Proc> {
    let first = out.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    if first.split_whitespace().next().is_some_and(|w| w.eq_ignore_ascii_case("PID")) {
        return parse_ps_header(out);
    }
    out.lines()
        .filter_map(|l| {
            let (f, cmd) = fields(l, 6)?;
            Some(Proc {
                pid: f[0].parse().ok()?,
                user: f[1].to_string(),
                cpu: f[2].parse().ok(),
                mem: f[3].parse().ok(),
                rss: f[4].parse::<u64>().ok().map(|k| k * 1024),
                time: f[5].to_string(),
                cmd: cmd.to_string(),
            })
        })
        .collect()
}

/// A `ps` table with a header ("PID USER TIME COMMAND", "PID USER VSZ STAT COMMAND", …); the
/// last column is the command and keeps its spaces.
fn parse_ps_header(out: &str) -> Vec<Proc> {
    let mut lines = out.lines().filter(|l| !l.trim().is_empty());
    let Some(head) = lines.next() else { return vec![] };
    let cols: Vec<String> = head.split_whitespace().map(str::to_ascii_uppercase).collect();
    let at = |names: &[&str]| cols.iter().position(|c| names.contains(&c.as_str()));
    let (pid, user, cpu, mem, rss, time) = (at(&["PID"]), at(&["USER", "UID"]), at(&["%CPU"]), at(&["%MEM"]), at(&["RSS"]), at(&["ELAPSED", "TIME"]));
    let Some(pid) = pid else { return vec![] };
    lines
        .filter_map(|l| {
            let (f, cmd) = fields(l, cols.len() - 1)?;
            let get = |i: Option<usize>| i.and_then(|i| f.get(i).copied());
            Some(Proc {
                pid: f.get(pid)?.parse().ok()?,
                user: get(user).unwrap_or("").to_string(),
                cpu: get(cpu).and_then(|x| x.parse().ok()),
                mem: get(mem).and_then(|x| x.parse().ok()),
                rss: get(rss).and_then(|x| x.parse::<u64>().ok()).map(|k| k * 1024),
                time: get(time).unwrap_or("").to_string(),
                cmd: cmd.to_string(),
            })
        })
        .filter(|p| !p.cmd.is_empty())
        .collect()
}

/// `q` is lowercase; matches the PID exactly, or part of the user or command line.
fn proc_matches(x: &Proc, q: &str) -> bool {
    q.is_empty() || x.pid.to_string() == q || x.user.to_lowercase().contains(q) || x.cmd.to_lowercase().contains(q)
}

/// CPU %, memory % and RSS bytes of `rows` added up (a missing value counts as 0).
fn proc_totals(rows: &[&Proc]) -> (f32, f32, u64) {
    rows.iter().fold((0.0, 0.0, 0), |(c, m, r), x| (c + x.cpu.unwrap_or(0.0), m + x.mem.unwrap_or(0.0), r.saturating_add(x.rss.unwrap_or(0))))
}

/// `rows` as tab-separated text with a header line: CPU and memory with one decimal, RSS in KiB
/// (as ps prints it), a missing value empty; tabs and line breaks inside a field become spaces.
fn procs_tsv(rows: &[&Proc]) -> String {
    let clean = |s: &str| s.replace(['\t', '\n', '\r'], " ");
    let num = |v: Option<f32>| v.map_or(String::new(), |v| format!("{v:.1}"));
    let mut out = String::from("PID\tUSER\tCPU%\tMEM%\tRSS KiB\tELAPSED\tCOMMAND\n");
    for x in rows {
        let rss = x.rss.map_or(String::new(), |b| (b / 1024).to_string());
        out += &format!("{}\t{}\t{}\t{}\t{rss}\t{}\t{}\n", x.pid, clean(&x.user), num(x.cpu), num(x.mem), clean(&x.time), clean(&x.cmd));
    }
    out
}

/// Sorts by `by`, ties by PID so rows do not jump between refreshes.
fn sort_procs(v: &mut [&Proc], by: PSort, desc: bool) {
    v.sort_by(|a, b| {
        let o = match by {
            PSort::Pid => a.pid.cmp(&b.pid),
            PSort::User => a.user.cmp(&b.user),
            PSort::Cpu => a.cpu.unwrap_or(-1.0).total_cmp(&b.cpu.unwrap_or(-1.0)),
            PSort::Mem => a.mem.unwrap_or(-1.0).total_cmp(&b.mem.unwrap_or(-1.0)),
            PSort::Rss => a.rss.cmp(&b.rss),
            PSort::Cmd => a.cmd.cmp(&b.cmd),
        };
        (if desc { o.reverse() } else { o }).then(a.pid.cmp(&b.pid))
    });
}

/// `q` is lowercase; matches the name or description, within the chosen state.
fn svc_matches(s: &Value, q: &str, st: SvcState) -> bool {
    let active = s["active"].as_str().unwrap_or("");
    let state_ok = match st {
        SvcState::All => true,
        SvcState::Active => active == "active",
        SvcState::Failed => active == "failed",
        SvcState::Inactive => active == "inactive",
    };
    state_ok && (q.is_empty() || ["name", "desc"].iter().any(|k| s[*k].as_str().unwrap_or("").to_lowercase().contains(q)))
}

/// Why a service row's action is off for a unit in `active` state, or None when it is offered.
fn svc_action_blocked(action: &str, active: &str) -> Option<&'static str> {
    match (action, active) {
        ("start", "active") => Some(crate::i18n::t("Dịch vụ đang chạy")),
        ("stop", "inactive") | ("reload", "inactive" | "failed") => Some(crate::i18n::t("Dịch vụ không chạy")),
        _ => None,
    }
}

/// `q` is lowercase; matches a server's name, address, user or group.
fn host_matches(h: &Value, q: &str) -> bool {
    q.is_empty() || ["name", "host", "user", "group"].iter().any(|k| h[*k].as_str().unwrap_or("").to_lowercase().contains(q))
}

/// % of swap in use; 0 without swap.
fn swap_pct(o: &Value) -> f32 {
    let total = o["mem"]["swapTotal"].as_u64().unwrap_or(0);
    if total > 0 { o["mem"]["swapUsed"].as_u64().unwrap_or(0) as f32 * 100.0 / total as f32 } else { 0.0 }
}

/// Adds one swap reading, keeping the last `HIST_MAX`.
fn push_swap(h: &mut Vec<f32>, o: &Value) {
    h.push(swap_pct(o));
    if h.len() > HIST_MAX {
        h.drain(..h.len() - HIST_MAX);
    }
}

/// Adds an overview's CPU %, memory % and load (`load_pct`) to a server's history, keeping the
/// last `HIST_MAX`.
fn push_sample(h: &mut Vec<[f32; 3]>, o: &Value) {
    let total = o["mem"]["total"].as_u64().unwrap_or(0);
    let mem = if total > 0 { o["mem"]["used"].as_u64().unwrap_or(0) as f32 * 100.0 / total as f32 } else { 0.0 };
    h.push([o["cpu"].as_f64().unwrap_or(0.0) as f32, mem, load_pct(o)]);
    if h.len() > HIST_MAX {
        h.drain(..h.len() - HIST_MAX);
    }
}

/// The 1-minute load as % of the cores (100 = every core busy; above 100 work is queued). 0
/// without a load or core count.
fn load_pct(o: &Value) -> f32 {
    let n = o["ncpu"].as_u64().unwrap_or(0);
    if n == 0 {
        return 0.0;
    }
    (o["load"][0].as_f64().unwrap_or(0.0) * 100.0 / n as f64) as f32
}

/// Sparkline points: `cap` slots across `rect`, the newest value on the right edge, 0 at the bottom.
fn spark_points(vals: &[f32], rect: egui::Rect, cap: usize) -> Vec<egui::Pos2> {
    let step = rect.width() / (cap.max(2) - 1) as f32;
    let n = vals.len().min(cap);
    vals[vals.len() - n..]
        .iter()
        .enumerate()
        .map(|(i, v)| egui::pos2(rect.right() - (n - 1 - i) as f32 * step, rect.bottom() - v.clamp(0.0, 100.0) / 100.0 * rect.height()))
        .collect()
}

/// The message of a failed `/linux/exec`: its stderr, the last line it printed, or the exit code.
fn exec_error(v: &Value) -> String {
    let e = v["stderr"].as_str().unwrap_or("").trim();
    // `docker logs … 2>&1` puts its error in stdout.
    let out = clean_output(v["stdout"].as_str().unwrap_or(""));
    let last = out.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    let e = if e.is_empty() { last } else { e };
    if e.is_empty() { format!("exit {}", v["code"].as_i64().map_or("?".to_string(), |c| c.to_string())) } else { e.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_for_the_shell() {
        assert_eq!(sh_quote("nginx"), "'nginx'");
        assert_eq!(sh_quote(""), "''");
        assert_eq!(sh_quote("a b; rm -rf /"), "'a b; rm -rf /'");
        assert_eq!(sh_quote("$(id) `id` \"x\""), "'$(id) `id` \"x\"'");
        assert_eq!(sh_quote("it's"), r"'it'\''s'");
    }

    #[test]
    fn service_commands_are_quoted() {
        assert_eq!(service_cmd("restart", "nginx"), "systemctl restart -- 'nginx.service'");
        assert_eq!(service_cmd("stop", "getty@tty1"), "systemctl stop -- 'getty@tty1.service'");
        assert_eq!(service_cmd("start", "x';reboot;'"), r"systemctl start -- 'x'\'';reboot;'\''.service'");
    }

    #[test]
    fn log_commands() {
        assert_eq!(log_cmd(LogKind::File, " /var/log/syslog ", 500).as_deref(), Some("tail -n 500 -- '/var/log/syslog'"));
        assert_eq!(log_cmd(LogKind::File, "/tmp/it's.log", 100).as_deref(), Some(r"tail -n 100 -- '/tmp/it'\''s.log'"));
        assert_eq!(log_cmd(LogKind::File, "  ", 100), None);
        assert_eq!(log_cmd(LogKind::Journal, "", 200).as_deref(), Some("journalctl --no-pager -n 200"));
        assert_eq!(log_cmd(LogKind::Journal, "nginx", 200).as_deref(), Some("journalctl --no-pager -n 200 -u 'nginx'"));
        assert_eq!(log_cmd(LogKind::Docker, "web", 1000).as_deref(), Some("docker logs --tail 1000 -- 'web' 2>&1"));
        assert_eq!(log_cmd(LogKind::Docker, "", 1000), None);
    }

    #[test]
    fn log_suggestions_from_overview() {
        let o = json!({ "services": [{ "name": "nginx" }, { "name": "ssh" }], "docker": [{ "name": "web", "image": "nginx:1" }] });
        assert_eq!(log_suggestions(LogKind::Journal, &o), vec!["nginx", "ssh"]);
        assert_eq!(log_suggestions(LogKind::Docker, &o), vec!["web"]);
        assert_eq!(log_suggestions(LogKind::Docker, &Value::Null), Vec::<String>::new());
        assert_eq!(log_suggestions(LogKind::File, &Value::Null)[0], "/var/log/syslog");
    }

    #[test]
    fn log_levels_and_filter() {
        assert_eq!(line_level("Dec 12 10:00:01 web nginx[1]: [error] 12#12: open() failed"), 2);
        assert_eq!(line_level("Failed to start Foo."), 2);
        assert_eq!(line_level("WARNING: low disk"), 1);
        assert_eq!(line_level("Started Daily apt download activities."), 0);
        assert_eq!(filter_lines("a Error\nb ok\nc error\n", "error"), "a Error\nc error");
        assert_eq!(filter_lines("a\nb\n", "zzz"), "");
    }

    #[test]
    fn splits_fields_keeping_the_rest() {
        assert_eq!(fields("  1  root   x  y", 2), Some((vec!["1", "root"], "x  y")));
        assert_eq!(fields("1 root", 2), Some((vec!["1", "root"], "")));
        assert_eq!(fields("1", 2), None);
    }

    #[test]
    fn parses_ps() {
        let out = "    1 root      0.0  0.1  11920 10-02:03:04 /sbin/init splash\n  523 www-data 12.5  3.2 204800    05:06 nginx: worker process\n    2 root 0.0 0.0 0 1-00:00:00 [kthreadd]\n   42 root\n\n";
        let p = parse_ps(out);
        assert_eq!(p.len(), 3);
        assert_eq!(p[0], Proc { pid: 1, user: "root".into(), cpu: Some(0.0), mem: Some(0.1), rss: Some(11920 * 1024), time: "10-02:03:04".into(), cmd: "/sbin/init splash".into() });
        assert_eq!(p[1].user, "www-data");
        assert_eq!(p[1].cpu, Some(12.5));
        assert_eq!(p[1].mem, Some(3.2));
        assert_eq!(p[1].rss, Some(204800 * 1024));
        assert_eq!(p[1].time, "05:06");
        assert_eq!(p[1].cmd, "nginx: worker process");
        assert_eq!(p[2].cmd, "[kthreadd]");
    }

    fn proc(pid: u32, user: &str, cpu: f32, mem: f32, cmd: &str) -> Proc {
        Proc { pid, user: user.into(), cpu: Some(cpu), mem: Some(mem), rss: Some((mem * 1000.0) as u64), time: "00:01".into(), cmd: cmd.into() }
    }

    #[test]
    fn sorts_and_filters_processes() {
        let all = vec![proc(30, "root", 5.0, 1.0, "sshd"), proc(10, "www", 50.0, 9.0, "nginx: worker"), proc(20, "root", 5.0, 3.0, "Postgres")];
        let ids = |v: &[&Proc]| v.iter().map(|p| p.pid).collect::<Vec<_>>();
        let mut v: Vec<&Proc> = all.iter().collect();
        sort_procs(&mut v, PSort::Cpu, true);
        assert_eq!(ids(&v), [10, 20, 30]); // the tie at 5 % goes by PID
        sort_procs(&mut v, PSort::Cpu, false);
        assert_eq!(ids(&v), [20, 30, 10]);
        sort_procs(&mut v, PSort::Mem, true);
        assert_eq!(ids(&v), [10, 20, 30]);
        sort_procs(&mut v, PSort::Rss, false);
        assert_eq!(ids(&v), [30, 20, 10]);
        sort_procs(&mut v, PSort::Pid, false);
        assert_eq!(ids(&v), [10, 20, 30]);
        sort_procs(&mut v, PSort::User, false);
        assert_eq!(ids(&v), [20, 30, 10]);
        sort_procs(&mut v, PSort::Cmd, false);
        assert_eq!(ids(&v), [20, 10, 30]);
        assert!(proc_matches(&all[0], ""));
        assert!(proc_matches(&all[0], "30"));
        assert!(!proc_matches(&all[0], "3"));
        assert!(proc_matches(&all[2], "postgres"));
        assert!(proc_matches(&all[1], "www"));
        assert!(!proc_matches(&all[1], "sshd"));
    }

    #[test]
    fn filters_services() {
        let s = json!({ "name": "nginx", "active": "failed", "sub": "failed", "desc": "A high performance web server" });
        assert!(svc_matches(&s, "", SvcState::All));
        assert!(svc_matches(&s, "ngi", SvcState::Failed));
        assert!(svc_matches(&s, "web server", SvcState::All));
        assert!(!svc_matches(&s, "", SvcState::Active));
        assert!(!svc_matches(&s, "", SvcState::Inactive));
        assert!(!svc_matches(&s, "ssh", SvcState::All));
    }

    #[test]
    fn finds_servers() {
        let h = json!({ "name": "Web 1", "host": "10.0.0.5", "user": "deploy", "group": "Production" });
        assert!(host_matches(&h, ""));
        assert!(host_matches(&h, "web"));
        assert!(host_matches(&h, "10.0.0"));
        assert!(host_matches(&h, "deploy"));
        assert!(host_matches(&h, "prod"));
        assert!(!host_matches(&h, "staging"));
    }

    #[test]
    fn keeps_recent_samples() {
        let mut h = Vec::new();
        push_sample(&mut h, &json!({ "cpu": 12.5, "mem": { "total": 1000, "used": 250 } }));
        assert_eq!(h, vec![[12.5, 25.0, 0.0]]);
        // A missing CPU (one /proc/stat read) or memory counts as 0.
        push_sample(&mut h, &json!({ "cpu": null, "mem": { "total": 0 } }));
        assert_eq!(h[1], [0.0, 0.0, 0.0]);
        for i in 0..200 {
            push_sample(&mut h, &json!({ "cpu": i as f64, "mem": { "total": 100, "used": 1 } }));
        }
        assert_eq!(h.len(), HIST_MAX);
        assert_eq!(h.last(), Some(&[199.0, 1.0, 0.0]));
        assert_eq!(h[0], [(200 - HIST_MAX) as f32, 1.0, 0.0]);
    }

    #[test]
    fn sparkline_points() {
        let r = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 50.0));
        assert_eq!(spark_points(&[0.0, 50.0, 100.0], r, 3), vec![egui::pos2(0.0, 50.0), egui::pos2(50.0, 25.0), egui::pos2(100.0, 0.0)]);
        // Fewer samples than slots sit on the right; more keep only the newest.
        assert_eq!(spark_points(&[100.0], r, 3), vec![egui::pos2(100.0, 0.0)]);
        assert_eq!(spark_points(&[1.0, 2.0, 0.0, 150.0], r, 2), vec![egui::pos2(0.0, 50.0), egui::pos2(100.0, 0.0)]);
        assert!(spark_points(&[], r, 3).is_empty());
    }

    #[test]
    fn parses_busybox_ps() {
        // BusyBox 1.3x (Alpine) after the GNU flags failed.
        let out = "PID   USER     TIME  COMMAND\n    1 root      0:00 /sbin/init\n   12 nginx     0:01 nginx: master process /usr/sbin/nginx -g daemon off;\n    2 root      0:00 [kthreadd]\n";
        let p = parse_ps(out);
        assert_eq!(p.len(), 3);
        assert_eq!(p[1], Proc { pid: 12, user: "nginx".into(), cpu: None, mem: None, rss: None, time: "0:01".into(), cmd: "nginx: master process /usr/sbin/nginx -g daemon off;".into() });
        assert_eq!(p[2].cmd, "[kthreadd]");
        // Older BusyBox: VSZ and STAT, no time.
        let old = "  PID USER       VSZ STAT COMMAND\n    1 root      1508 S    init\n  220 www-data   980 S<   httpd -f\n";
        let p = parse_ps(old);
        assert_eq!(p[0].pid, 1);
        assert_eq!(p[0].cmd, "init");
        assert_eq!(p[0].time, "");
        assert!(p.iter().all(|x| x.cpu.is_none() && x.rss.is_none()));
        // Unknown output gives nothing (the tab shows the error instead).
        assert!(parse_ps("ps: unrecognized option\nBusyBox v1.36.1 multi-call binary.\n").is_empty());
        assert!(parse_ps("").is_empty());
        // No CPU sorts below any CPU.
        let a = Proc { pid: 1, user: "a".into(), cpu: None, mem: None, rss: None, time: String::new(), cmd: "x".into() };
        let b = Proc { cpu: Some(0.0), pid: 2, ..a.clone() };
        let mut v = vec![&a, &b];
        sort_procs(&mut v, PSort::Cpu, true);
        assert_eq!(v[0].pid, 2);
    }

    #[test]
    fn process_columns_fit_the_width() {
        use PCol::*;
        assert_eq!(proc_cols(1000.0, false), vec![Pid, User, Cpu, Mem, Rss, Time, Cmd, Act]);
        assert_eq!(proc_cols(600.0, false), vec![Pid, User, Cpu, Mem, Cmd, Act]);
        assert_eq!(proc_cols(400.0, false), vec![Pid, Cpu, Cmd, Act]);
        assert_eq!(proc_cols(1000.0, true), vec![Pid, User, Time, Cmd, Act]);
        assert_eq!(proc_cols(400.0, true), vec![Pid, Cmd, Act]);
    }

    #[test]
    fn broken_snippets_file_is_kept() {
        let dir = std::env::temp_dir().join(format!("devsuite-linux-snips-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Missing: empty and free to write.
        let k: crate::theme::Kept<Snippets> = load_kept(&dir.join("none.json"), true);
        assert!(k.value.snippets.is_empty() && !k.blocked && k.problem.is_none());
        // Good, with a BOM.
        std::fs::write(dir.join("ok.json"), "\u{feff}{\"snippets\":[{\"name\":\"a\",\"cmd\":\"ls\"}]}").unwrap();
        let k: crate::theme::Kept<Snippets> = load_kept(&dir.join("ok.json"), true);
        assert_eq!((k.value.snippets.len(), k.blocked), (1, false));
        // Unreadable (a folder in its place): blocked, nothing copied.
        std::fs::create_dir_all(dir.join("locked.json")).unwrap();
        let k: crate::theme::Kept<Snippets> = load_kept(&dir.join("locked.json"), true);
        assert!(k.blocked && k.copy.is_none() && k.problem.is_some());
        // Broken: blocked, copied aside, and the file itself is left alone.
        let broken = "{\"snippets\":[{\"name\":\"a\"";
        std::fs::write(dir.join("bad.json"), broken).unwrap();
        let k: crate::theme::Kept<Snippets> = load_kept(&dir.join("bad.json"), true);
        assert!(k.blocked && k.value.snippets.is_empty());
        assert_eq!(std::fs::read_to_string(k.copy.expect("a copy")).unwrap(), broken);
        assert_eq!(std::fs::read_to_string(dir.join("bad.json")).unwrap(), broken);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn option_values_do_not_hide_the_subcommand() {
        let r = |c: &str| risky(c);
        assert_eq!(r("docker compose -f x.yml down -v").as_deref(), Some("docker down"));
        assert_eq!(r("docker compose -f a.yml -f b.yml --profile web down").as_deref(), Some("docker down"));
        assert_eq!(r("docker compose -p shop rm -f").as_deref(), Some("docker rm"));
        assert_eq!(r("docker compose --file=x.yml --project-name=shop down").as_deref(), Some("docker down"));
        assert_eq!(r("docker compose -f 'my compose file.yml' down").as_deref(), Some("docker down"));
        assert_eq!(r("docker compose -f \"it's.yml\" down").as_deref(), Some("docker down"));
        assert_eq!(r("docker compose -f my\\ file.yml down").as_deref(), Some("docker down"));
        assert_eq!(r("docker --context prod compose down").as_deref(), Some("docker down"));
        assert_eq!(r("docker -H ssh://a@b -l debug system prune").as_deref(), Some("docker prune"));
        assert_eq!(r("podman --log-level error rm web").as_deref(), Some("podman rm"));
        assert_eq!(r("docker-compose -f x.yml --env-file .env stop").as_deref(), Some("docker-compose stop"));
        assert_eq!(r("systemctl -H web -M box stop nginx").as_deref(), Some("systemctl stop"));
        assert_eq!(r("apt-get -o Dpkg::Use-Pty=0 -c my.conf remove nginx").as_deref(), Some("apt-get remove"));
        assert_eq!(r("dnf --enablerepo epel -x kernel remove nginx").as_deref(), Some("dnf remove"));
        assert_eq!(r("kubectl --context prod -n shop delete pod web").as_deref(), Some("kubectl delete"));
        assert_eq!(r("kubectl -n shop rollout restart deploy/web").as_deref(), Some("kubectl restart"));
        assert_eq!(r("git -C /srv/app reset --hard origin/main").as_deref(), Some("git reset --hard"));
        assert_eq!(r("git -c a.b=c clean -fdx").as_deref(), Some("git clean -f"));
        for c in ["docker compose -f down.yml ps", "docker compose -p rm logs web", "docker --context stop ps", "systemctl -p restart show nginx", "kubectl -n delete get pods", "git -C clean status", "git clean -n", "git reset file", "docker compose -f", "docker compose -f 'open quote"] {
            assert_eq!(r(c), None, "{c}");
        }
    }

    #[test]
    fn risky_commands_in_other_forms() {
        let r = |c: &str| risky(c);
        // Continued lines are one command; an escaped backslash ends its line.
        assert_eq!(r("docker compose \\\n  -f prod.yml \\\n  down -v").as_deref(), Some("docker down"));
        assert_eq!(r("systemctl \\\r\n stop nginx").as_deref(), Some("systemctl stop"));
        assert_eq!(r("echo a\\\\\nrm x").as_deref(), Some("rm"));
        // Options in one word, values with spaces, wrappers by path.
        assert_eq!(r("sudo -iu postgres rm -rf /x").as_deref(), Some("rm"));
        assert_eq!(r("sudo -nu app systemctl stop x").as_deref(), Some("systemctl stop"));
        assert_eq!(r("sudo -uapp rm x").as_deref(), Some("rm"));
        assert_eq!(r("sudo -p 'your password:' rm x").as_deref(), Some("rm"));
        assert_eq!(r("A=\"x y\" rm z").as_deref(), Some("rm"));
        assert_eq!(r("systemctl -qn 5 stop nginx").as_deref(), Some("systemctl stop"));
        assert_eq!(r("/usr/bin/sudo rm -rf x").as_deref(), Some("rm"));
        assert_eq!(r("/usr/bin/env rm x").as_deref(), Some("rm"));
        // Handed to a container, another server or another wrapper.
        assert_eq!(r("docker exec web rm -rf /data").as_deref(), Some("rm"));
        assert_eq!(r("docker exec -it -u root web sh -c 'rm -rf /data'").as_deref(), Some("rm"));
        assert_eq!(r("docker compose -f x.yml exec web /bin/rm x").as_deref(), Some("rm"));
        assert_eq!(r("docker run --rm -v /srv:/srv alpine rm -r /srv/x").as_deref(), Some("rm"));
        assert_eq!(r("docker-compose run web rm x").as_deref(), Some("rm"));
        assert_eq!(r("kubectl -n shop exec -it pod -- rm -rf /data").as_deref(), Some("rm"));
        assert_eq!(r("ssh -p 2222 -tt me@other rm x").as_deref(), Some("rm"));
        assert_eq!(r("ssh other 'sudo systemctl stop nginx'").as_deref(), Some("systemctl stop"));
        assert_eq!(r("chroot /mnt rm x").as_deref(), Some("rm"));
        assert_eq!(r("setsid -f rm x").as_deref(), Some("rm"));
        assert_eq!(r("watch -n 5 'docker rm web'").as_deref(), Some("docker rm"));
        assert_eq!(r("eval 'sudo rm x'").as_deref(), Some("rm"));
        assert_eq!(r("/etc/init.d/nginx stop").as_deref(), Some("nginx stop"));
        assert_eq!(r("find . -name a -exec /bin/rm {} +").as_deref(), Some("find -exec rm"));
        assert_eq!(r("find . -exec sh -c 'rm x' +").as_deref(), Some("find -exec rm"));
        assert_eq!(r("find . \\( -name a -o -name b \\) -exec rm {} +").as_deref(), Some("find -exec rm"));
        for c in ["docker exec web ls /data", "docker run --rm -it alpine sh", "docker compose exec db psql -l", "docker --context kill exec web ls", "kubectl exec pod -- cat /etc/hosts", "ssh -i rm other uptime", "ssh other", "ssh -p", "ssh", "sudo -iu", "sudo -iu rm", "chroot", "chroot rm", "watch -n 5 df -h", "eval", "/etc/init.d/nginx status", "find . -exec ls {} +", "find . -exec", "echo \\\n rm", "\\", "docker exec", "'"] {
            assert_eq!(r(c), None, "{c}");
        }
        // Quoted for another shell and split at a separator: the closing quote is still on the
        // last word.
        for (c, want) in [
            ("bash -c 'cd /app && git reset --hard'", "git reset --hard"),
            ("ssh web 'cd /etc; crontab -r'", "crontab -r"),
            ("sh -c 'cd /x && find . -name a -delete'", "find -delete"),
            ("sudo sh -c 'cd /; iptables -F'", "iptables -F"),
            ("bash -c 'x; service nginx stop'", "service stop"),
            ("bash -c 'sync; init 6'", "init 6"),
            ("bash -c \"cd /app && git clean --force\"", "git clean -f"),
            ("sh -c 'cd /srv; chmod 700 x -R'", "chmod -R"),
            ("sh -c 'cd /; /etc/init.d/nginx stop'", "nginx stop"),
            ("sh -c 'sync; pacman foo --remove'", "pacman -R"),
            ("bash -c 'cd /x; reboot'", "reboot"),
            ("bash -c \"sh -c \\\"cd /etc; crontab -r\\\"\"", "crontab -r"),
        ] {
            assert_eq!(r(c).as_deref(), Some(want), "{c}");
        }
        for c in ["bash -c 'cd /app && git status'", "ssh web 'cd /etc; crontab -l'", "sh -c 'cd /x && find . -name a'", "bash -c 'x; service nginx status'"] {
            assert_eq!(r(c), None, "{c}");
        }
        // Nested without end: answers, quickly.
        assert_eq!(r(&"docker exec ".repeat(300)), None);
        assert_eq!(r(&"sh -c ".repeat(300)), None);
        assert_eq!(r(&"find -exec ".repeat(300)), None);
    }

    #[test]
    fn logs_and_output_belong_to_what_is_named() {
        assert!(other_log(Some("/var/log/syslog"), "/var/log/secure"));
        assert!(!other_log(Some("/var/log/syslog"), " /var/log/syslog "));
        // The whole journal ("") is a log of its own.
        assert!(other_log(Some(""), "nginx") && !other_log(Some(""), "") && other_log(None, ""));
        assert_eq!(foreign_host(Some("a1"), "a1", "web-01"), None);
        assert_eq!(foreign_host(Some("b2"), "a1", "web-01"), Some("web-01"));
        assert_eq!(foreign_host(Some("b2"), "a1", ""), Some("a1"));
        assert_eq!(foreign_host(None, "a1", "web-01"), Some("web-01"));
    }

    #[test]
    fn sudo_is_repeated_only_when_it_never_ran() {
        let v = |code: Value, out: &str, err: &str| sudo_wants_password(&json!({ "code": code, "stdout": out, "stderr": err }));
        assert!(v(json!(1), "", "sudo: a terminal is required to read the password; either use the -S option to read from standard input\n"));
        assert!(v(json!(1), "\n", "sudo: a password is required\n"));
        assert!(v(json!(1), "", "sudo: no tty present and no askpass program specified\n"));
        // It ran, it failed for another reason, or it is a rule that refuses it.
        assert!(!v(json!(0), "", "sudo: a password is required\n"));
        assert!(!v(json!(1), "step 1 done\n", "sudo: a password is required\n"));
        assert!(!v(json!(1), "", "Sorry, user deploy is not allowed to execute this command\n"));
        assert!(!v(Value::Null, "", "sudo: a password is required\n"));
        assert!(!sudo_wants_password(&Value::Null));
        // The command ran and a sudo inside it failed.
        assert!(!v(json!(1), "", "Restarting x\nsudo: a terminal is required to read the password\n"));
        assert!(!v(json!(255), "", "sudo: a terminal is required to read the password\n"));
        assert!(v(json!(1), "", "sudo: a terminal is required to read the password\nsudo: a password is required\n"));
    }

    #[test]
    fn swap_history_and_paused_containers() {
        let mut h = Vec::new();
        push_swap(&mut h, &json!({ "mem": { "swapTotal": 400, "swapUsed": 100 } }));
        // No swap (or no data) is 0, not a division by zero.
        push_swap(&mut h, &json!({ "mem": { "swapTotal": 0, "swapUsed": 0 } }));
        push_swap(&mut h, &Value::Null);
        assert_eq!(h, [25.0, 0.0, 0.0]);
        for _ in 0..HIST_MAX {
            push_swap(&mut h, &json!({ "mem": { "swapTotal": 2, "swapUsed": 1 } }));
        }
        assert_eq!((h.len(), h[0]), (HIST_MAX, 50.0));
        // A paused container is unpaused, not started; both that and start are no danger.
        assert_eq!(docker_actions("paused"), ["unpause", "restart"]);
        assert_eq!(docker_buttons("paused"), 5);
        let d = json!({ "image": "redis:7", "state": "paused" });
        let c = docker_confirm("unpause", "cache", &d);
        assert_eq!((c.cmd.as_str(), c.danger), ("docker unpause -- 'cache'", false));
        assert!(docker_confirm("stop", "cache", &d).danger && !docker_confirm("start", "cache", &d).danger);
    }

    #[test]
    fn docker_commands_and_states() {
        assert_eq!(docker_cmd("start", "web"), "docker start -- 'web'");
        assert_eq!(docker_cmd("rm -f", "a b"), "docker rm -f -- 'a b'");
        assert_eq!(docker_cmd("stop", "x';reboot;'"), r"docker stop -- 'x'\'';reboot;'\'''");
        assert_eq!(exit_code("Exited (137) 3 days ago"), Some(137));
        assert_eq!(exit_code("Exited (0) 1 hour ago"), Some(0));
        assert_eq!(exit_code("Up 2 hours"), None);
        assert_eq!(docker_level("running", "Up 2 hours"), 0);
        assert_eq!(docker_level("paused", "Up 2 hours (Paused)"), 1);
        assert_eq!(docker_level("restarting", "Restarting (1) 5 seconds ago"), 1);
        assert_eq!(docker_level("exited", "Exited (137) 3 days ago"), 2);
        assert_eq!(docker_level("dead", "Dead"), 2);
        assert_eq!(docker_level("exited", "Exited (0) 1 hour ago"), 3);
        assert_eq!(docker_level("created", "Created"), 3);
        assert_eq!(docker_actions("running"), ["stop", "restart"]);
        assert_eq!(docker_actions("exited"), ["start"]);
        assert_eq!(docker_actions("created"), ["start"]);
        // An older backend row (no state) is read from the status.
        assert_eq!(docker_state(&json!({ "status": "Up 3 minutes" })), "running");
        assert_eq!(docker_state(&json!({ "status": "Exited (0) 1 hour ago" })), "");
        let up = json!({ "name": "web", "state": "running", "status": "Up 1 hour" });
        let down = json!({ "name": "db", "state": "exited", "status": "Exited (1) 2 hours ago" });
        assert!(docker_matches(&up, DockFilter::Running) && !docker_matches(&up, DockFilter::Stopped));
        assert!(docker_matches(&down, DockFilter::Stopped) && docker_matches(&down, DockFilter::All));
    }

    #[test]
    fn overview_cards_fit_the_width() {
        // Four gauges of 170 px with 8 px gaps need 704 px.
        assert_eq!(card_cols(704.0, 4, 170.0, 8.0), 4);
        assert_eq!(card_cols(703.0, 4, 170.0, 8.0), 2);
        assert_eq!(card_cols(550.0, 3, 170.0, 8.0), 3);
        assert_eq!(card_cols(400.0, 3, 170.0, 8.0), 2);
        assert_eq!(card_cols(50.0, 4, 170.0, 8.0), 1);
        assert_eq!(card_cols(500.0, 0, 170.0, 8.0), 1);
        assert_eq!(icons_width(5), 144.0);
    }

    #[test]
    fn docker_confirmations_show_the_exact_command() {
        let up = json!({ "name": "my web", "image": "nginx:1.27", "state": "running", "status": "Up 1 hour" });
        let c = docker_confirm("rm", "my web", &up);
        assert_eq!(c.cmd, "docker rm -- 'my web'");
        assert_eq!(c.detail, "nginx:1.27");
        assert!(!c.sudo);
        let (_, alt, on) = c.alt.unwrap();
        assert_eq!(alt, "docker rm -f -- 'my web'");
        assert!(!on);
        let down = json!({ "name": "db", "state": "exited", "status": "Exited (0) 1 hour ago" });
        assert!(docker_confirm("rm", "db", &down).alt.is_none());
        assert_eq!(docker_confirm("start", "db", &down).cmd, "docker start -- 'db'");
        assert_eq!(docker_confirm("stop", "my web", &up).cmd, "docker stop -- 'my web'");
        assert_eq!(docker_confirm("restart", "my web", &up).cmd, "docker restart -- 'my web'");
    }

    #[test]
    fn command_history() {
        let mut h = Vec::new();
        push_history(&mut h, " df -h ");
        push_history(&mut h, "uptime");
        push_history(&mut h, "  ");
        push_history(&mut h, "df -h");
        assert_eq!(h, ["uptime", "df -h"]);
        for i in 0..150 {
            push_history(&mut h, &format!("echo {i}"));
        }
        assert_eq!(h.len(), CMD_HISTORY_MAX);
        assert_eq!(h.last().unwrap(), "echo 149");
        assert_eq!(h[0], "echo 50");
        // ↑ from the typed line goes to the newest, stops at the oldest; ↓ walks back to the line.
        assert_eq!(hist_step(3, None, true), Some(2));
        assert_eq!(hist_step(3, Some(2), true), Some(1));
        assert_eq!(hist_step(3, Some(0), true), Some(0));
        assert_eq!(hist_step(3, Some(0), false), Some(1));
        assert_eq!(hist_step(3, Some(2), false), None);
        assert_eq!(hist_step(3, None, false), None);
        assert_eq!(hist_step(0, None, true), None);
        // A position past a shortened history is pulled back in.
        assert_eq!(hist_step(2, Some(5), true), Some(0));
    }

    #[test]
    fn snippets() {
        let mut v = Vec::new();
        assert!(!upsert_snippet(&mut v, None, "x", "   "));
        assert!(upsert_snippet(&mut v, None, "", "  du -sh /var/log/*\nls"));
        assert_eq!(v[0], Snippet { name: "du -sh /var/log/*".into(), cmd: "du -sh /var/log/*\nls".into() });
        assert!(upsert_snippet(&mut v, None, " Disk ", "df -h"));
        assert!(upsert_snippet(&mut v, Some(0), "Logs", "du -sh /var/log"));
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].name, "Logs");
        assert_eq!(v[1].name, "Disk");
        // A stale index adds instead.
        assert!(upsert_snippet(&mut v, Some(9), "New", "id"));
        assert_eq!(v.len(), 3);
        // The file round trip, and a file with only snippets.
        let mut s = Snippets { snippets: v.clone(), history: HashMap::new() };
        s.history.insert("abc".into(), vec!["uptime".into()]);
        let back: Snippets = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
        let only: Snippets = serde_json::from_str(r#"{"snippets":[{"name":"a","cmd":"b"}]}"#).unwrap();
        assert!(only.history.is_empty());
        let p: Prefs = serde_json::from_str("{}").unwrap();
        assert_eq!(p, Prefs::default());
        assert_eq!(p.refresh, 5);
    }

    #[test]
    fn server_list_rows() {
        use HostRow::*;
        let hosts = vec![
            json!({ "id": "c", "name": "c", "group": "" }),
            json!({ "id": "a", "name": "a", "group": "Prod" }),
            json!({ "id": "b", "name": "bravo", "group": "Prod" }),
            json!({ "id": "w", "name": "web", "group": "Dev" }),
        ];
        let none = HashSet::new();
        // No pins: the ungrouped server has no header, groups count their servers.
        assert_eq!(host_rows(&hosts, &[], &none, ""), vec![Host(0, false), Group("Prod".into(), 2, false), Host(1, false), Host(2, false), Group("Dev".into(), 1, false), Host(3, false)]);
        // A search counts only the matches.
        assert_eq!(host_rows(&hosts, &[], &none, "web"), vec![Group("Dev".into(), 1, false), Host(3, false)]);
        // Pinned first, in pin order, and left out of their group; the ungrouped one gets a header.
        let pins = vec!["w".to_string(), "a".to_string()];
        assert_eq!(host_rows(&hosts, &pins, &none, ""), vec![Pinned(2), Host(3, true), Host(1, true), Group("".into(), 1, false), Host(0, false), Group("Prod".into(), 1, false), Host(2, false)]);
        // A folded group keeps its header; searching opens it.
        let folded: HashSet<String> = ["Prod".to_string()].into();
        assert_eq!(host_rows(&hosts, &[], &folded, ""), vec![Host(0, false), Group("Prod".into(), 2, true), Group("Dev".into(), 1, false), Host(3, false)]);
        assert_eq!(host_rows(&hosts, &[], &folded, "bravo"), vec![Group("Prod".into(), 1, false), Host(2, false)]);
        // A pin of a deleted server and a pin not matching the search are skipped.
        assert_eq!(host_rows(&hosts, &["gone".to_string()], &none, "web"), vec![Group("Dev".into(), 1, false), Host(3, false)]);
        assert!(host_rows(&hosts, &pins, &none, "zzz").is_empty());
    }

    #[test]
    fn split_groups_get_one_header() {
        use HostRow::*;
        let hosts = vec![
            json!({ "id": "a", "group": "Prod" }),
            json!({ "id": "b", "group": "Dev" }),
            json!({ "id": "c", "group": "Prod" }),
            json!({ "id": "d", "group": "" }),
            json!({ "id": "e", "group": "Dev" }),
        ];
        let none = HashSet::new();
        // The ungrouped one first (no header), then each group once, in the order they appear.
        assert_eq!(host_rows(&hosts, &[], &none, ""), vec![Host(3, false), Group("Prod".into(), 2, false), Host(0, false), Host(2, false), Group("Dev".into(), 2, false), Host(1, false), Host(4, false)]);
        let folded: HashSet<String> = ["Prod".to_string()].into();
        assert_eq!(host_rows(&hosts, &[], &folded, ""), vec![Host(3, false), Group("Prod".into(), 2, true), Group("Dev".into(), 2, false), Host(1, false), Host(4, false)]);
    }

    #[test]
    fn processes_as_tsv() {
        let a = Proc { pid: 7, user: "www".into(), cpu: Some(12.5), mem: Some(2.0), rss: Some(2048 * 1024), time: "01:02".into(), cmd: "php-fpm: pool\tweb".into() };
        let b = Proc { pid: 9, user: "root".into(), cpu: None, mem: None, rss: None, time: String::new(), cmd: "init".into() };
        assert_eq!(procs_tsv(&[&a, &b]), "PID\tUSER\tCPU%\tMEM%\tRSS KiB\tELAPSED\tCOMMAND\n7\twww\t12.5\t2.0\t2048\t01:02\tphp-fpm: pool web\n9\troot\t\t\t\t\tinit\n");
        assert_eq!(procs_tsv(&[]), "PID\tUSER\tCPU%\tMEM%\tRSS KiB\tELAPSED\tCOMMAND\n");
    }

    #[test]
    fn log_commands_in_a_time_window() {
        assert_eq!(log_cmd_since(LogKind::Journal, "", 200, 60).as_deref(), Some("journalctl --no-pager -n 200 --since '60 min ago'"));
        assert_eq!(log_cmd_since(LogKind::Journal, "nginx", 500, 15).as_deref(), Some("journalctl --no-pager -n 500 --since '15 min ago' -u 'nginx'"));
        assert_eq!(log_cmd_since(LogKind::Docker, "web", 100, 1440).as_deref(), Some("docker logs --since 1440m --tail 100 -- 'web' 2>&1"));
        // A file has no time to filter on; no window is the plain command.
        assert_eq!(log_cmd_since(LogKind::File, "/var/log/syslog", 100, 60), log_cmd(LogKind::File, "/var/log/syslog", 100));
        for k in [LogKind::File, LogKind::Journal, LogKind::Docker] {
            assert_eq!(log_cmd_since(k, "x", 100, 0), log_cmd(k, "x", 100));
        }
        assert_eq!(log_cmd_since(LogKind::Docker, " ", 100, 60), None);
        assert!(LOG_SINCE.iter().any(|(m, _)| *m == 0));
    }

    #[test]
    fn pins_and_ssh_commands() {
        let mut v = Vec::new();
        toggle_pin(&mut v, "a");
        toggle_pin(&mut v, "b");
        assert_eq!(v, ["a", "b"]);
        toggle_pin(&mut v, "a");
        assert_eq!(v, ["b"]);
        assert_eq!(ssh_command(&json!({ "user": "root", "host": "10.0.0.5", "port": 22 })), "ssh root@10.0.0.5");
        assert_eq!(ssh_command(&json!({ "user": "u", "host": "h", "port": 2222, "auth": "key", "keyPath": "C:\\k\\id" })), "ssh -p 2222 -i C:\\k\\id u@h");
        assert_eq!(ssh_command(&json!({ "user": "u", "host": "h", "auth": "key", "keyPath": "C:\\My Keys\\id" })), "ssh -i \"C:\\My Keys\\id\" u@h");
        // A password login, or a key login without a file, has no -i.
        assert_eq!(ssh_command(&json!({ "user": "u", "host": "h", "auth": "password", "keyPath": "x" })), "ssh u@h");
        assert_eq!(ssh_command(&json!({ "user": "u", "host": "h", "auth": "key", "keyPath": " " })), "ssh u@h");
        let p: Prefs = serde_json::from_str(r#"{"refresh":2,"pinned":["x"]}"#).unwrap();
        assert_eq!(p.pinned, ["x"]);
        assert!(p.collapsed.is_empty());
    }

    #[test]
    fn risky_commands_are_caught() {
        let r = |c: &str| risky(c);
        assert_eq!(r("rm -rf /var/www/old").as_deref(), Some("rm"));
        assert_eq!(r("sudo rm file").as_deref(), Some("rm"));
        assert_eq!(r("sudo -u www-data /bin/rm x").as_deref(), Some("rm"));
        assert_eq!(r("LANG=C reboot").as_deref(), Some("reboot"));
        assert_eq!(r("cd /tmp && rm -r build").as_deref(), Some("rm"));
        assert_eq!(r("find . -name '*.log' | xargs rm").as_deref(), Some("rm"));
        assert_eq!(r("find /tmp -mtime +7 -delete").as_deref(), Some("find -delete"));
        assert_eq!(r("systemctl restart nginx").as_deref(), Some("systemctl restart"));
        assert_eq!(r("sudo systemctl --now disable foo").as_deref(), Some("systemctl disable"));
        assert_eq!(r("service mysql stop").as_deref(), Some("service stop"));
        assert_eq!(r("docker rm -f web").as_deref(), Some("docker rm"));
        assert_eq!(r("docker container stop web").as_deref(), Some("docker stop"));
        assert_eq!(r("docker system prune -af").as_deref(), Some("docker prune"));
        assert_eq!(r("docker compose down").as_deref(), Some("docker down"));
        assert_eq!(r("apt-get purge -y nginx").as_deref(), Some("apt-get purge"));
        assert_eq!(r("chmod -R 777 /var").as_deref(), Some("chmod -R"));
        assert_eq!(r("mkfs.ext4 /dev/sdb1").as_deref(), Some("mkfs.ext4"));
        assert_eq!(r("dd if=/dev/zero of=/dev/sda").as_deref(), Some("dd"));
        assert_eq!(r("echo x > /dev/sda").as_deref(), Some("> /dev/…"));
        assert_eq!(r("init 6").as_deref(), Some("init 6"));
        assert_eq!(r("crontab -r").as_deref(), Some("crontab -r"));
        assert_eq!(r("kill -9 1234").as_deref(), Some("kill"));
        assert_eq!(r("uptime; shutdown -h now").as_deref(), Some("shutdown"));
        // Reading, listing and searching run straight away.
        for c in ["df -h", "uptime", "ls -la /var/log", "grep -i reboot /var/log/syslog", "systemctl status nginx", "docker ps -a", "docker logs web", "journalctl -u ssh -n 50", "cat /etc/os-release", "chmod 644 file", "apt list --upgradable", "free -m", "ps aux | grep kill"] {
            assert_eq!(r(c), None, "{c}");
        }
    }

    #[test]
    fn risky_commands_behind_prefixes_and_shells() {
        let r = |c: &str| risky(c);
        // sudo -n takes no value: the next word is the program.
        assert_eq!(r("sudo -n rm -rf /tmp/x").as_deref(), Some("rm"));
        assert_eq!(r("sudo -E -H reboot").as_deref(), Some("reboot"));
        assert_eq!(r("sudo --user=www-data rm x").as_deref(), Some("rm"));
        assert_eq!(r("sudo --user www-data rm x").as_deref(), Some("rm"));
        assert_eq!(r("nice -n 10 rm -r build").as_deref(), Some("rm"));
        assert_eq!(r("ionice -c 3 rm -r build").as_deref(), Some("rm"));
        assert_eq!(r("timeout 5 rm -rf x").as_deref(), Some("rm"));
        assert_eq!(r("timeout -s KILL 30s reboot").as_deref(), Some("reboot"));
        assert_eq!(r("find . -name '*.tmp' | xargs -I {} rm {}").as_deref(), Some("rm"));
        assert_eq!(r("\\rm -f x").as_deref(), Some("rm"));
        assert_eq!(r("'rm' -f x").as_deref(), Some("rm"));
        assert_eq!(r("bash -c 'rm -rf /tmp/x'").as_deref(), Some("rm"));
        assert_eq!(r("sh -c \"systemctl stop nginx\"").as_deref(), Some("systemctl stop"));
        assert_eq!(r("bash -lc 'docker rm web'").as_deref(), Some("docker rm"));
        assert_eq!(r("su -c 'reboot' root").as_deref(), Some("reboot"));
        assert_eq!(r("sudo su - root -c 'shutdown -h now'").as_deref(), Some("shutdown"));
        assert_eq!(r("busybox rm x").as_deref(), Some("rm"));
        // After shell keywords, and onto a cloud VM's disk.
        assert_eq!(r("for f in *.log; do rm \"$f\"; done").as_deref(), Some("rm"));
        assert_eq!(r("if true; then reboot; fi").as_deref(), Some("reboot"));
        assert_eq!(r("while true; do sleep 1; done").as_deref(), None);
        assert_eq!(r("cat img > /dev/vda").as_deref(), Some("> /dev/…"));
        assert_eq!(r("echo x >/dev/xvdf").as_deref(), Some("> /dev/…"));
        assert_eq!(r("echo hi > /dev/null").as_deref(), None);
        for c in ["sudo -n true", "timeout 5 ping -c 1 host", "bash -c 'echo hi'", "sh script.sh", "nice -n 5 tar czf a.tgz dir", "su - deploy", "xargs -I {} echo {}", "bash", "timeout"] {
            assert_eq!(r(c), None, "{c}");
        }
    }

    #[test]
    fn command_output_is_joined_and_clipped() {
        assert_eq!(join_output("a\nb", "err"), "a\nb\nerr");
        assert_eq!(join_output("a\n", "err"), "a\nerr");
        assert_eq!(join_output("", "err"), "err");
        assert_eq!(join_output("out", ""), "out");
        assert_eq!(join_output("", ""), "");
        assert_eq!(clip_tail("short", 100), ("short", false));
        // Starts on a whole line inside the kept part.
        assert_eq!(clip_tail("line one\nline two\nline three", 15), ("line three", true));
        // One long line: cut on a character boundary, never inside "é".
        let s = "é".repeat(10);
        let (t, cut) = clip_tail(&s, 5);
        assert!(cut && t.chars().all(|c| c == 'é') && t.len() <= 5);
        // The kept part ending right after a line break keeps that tail.
        assert_eq!(clip_tail("aaaa\nbb\n", 3), ("bb\n", true));
        assert_eq!(clip_tail("", 0), ("", false));
    }

    #[test]
    fn terminal_codes_are_cleaned() {
        let c = |s: &str| clean_output(s).into_owned();
        assert_eq!(c("\x1b[32mINFO\x1b[0m ok\r\nnext"), "INFO ok\nnext");
        assert_eq!(c("10%\r50%\r100%\ndone"), "100%\ndone");
        assert_eq!(c("a\r\r\nb"), "a\nb");
        assert_eq!(c("\x1b]0;title\x07hi"), "hi");
        assert_eq!(c("\x1b]8;;http://x\x1b\\link\x1b]8;;\x1b\\ end"), "link end");
        assert_eq!(c("\x1b(Bx\x1b[1;31;40mé\x1b[K"), "xé");
        // A code cut off at the end is dropped, not kept half.
        assert_eq!(c("abc\x1b"), "abc");
        assert_eq!(c("abc\x1b["), "abc");
        assert!(matches!(clean_output("Tiếng Việt\nok"), std::borrow::Cow::Borrowed(_)));
    }

    #[test]
    fn filter_hits_are_found_on_char_boundaries() {
        assert_eq!(match_ranges("Error: an ERROR", "error"), vec![0..5, 10..15]);
        assert_eq!(match_ranges("aaaa", "aa"), vec![0..2, 2..4]);
        assert!(match_ranges("abc", "").is_empty());
        assert!(match_ranges("ab", "abc").is_empty());
        assert_eq!(match_ranges("Lỗi KẾT NỐI", "kết nối"), vec![6..17]);
        // "İ" lowercases to two characters: only a whole one is a hit.
        assert!(match_ranges("İx", "i").is_empty());
        assert_eq!(match_ranges("xİ", "i\u{307}"), vec![1..3]);
    }

    #[test]
    fn hosts_from_an_ssh_config() {
        let text = "\u{feff}# mine\nUser fallback\n\nHost web web-old\n  HostName = web.example.com\n  User deploy\n  Port 2222\n  IdentityFile \"~/.ssh/my key\"\nHost db-*  !db-test\n\tProxyJump web\nhost db-1\n  hostname %h.example.com\nHost db-test\n  Port none\n  ProxyJump none\nMatch host web\n  User other\nHost *\n  Port 2200\n  Include other\nHost\nbroken";
        let v = parse_ssh_config(text);
        assert_eq!(v.iter().map(|h| h.alias.as_str()).collect::<Vec<_>>(), ["web", "web-old", "db-1", "db-test"]);
        // What stands before the first Host is for every host, and the first value wins.
        assert_eq!(v[0], CfgHost { alias: "web".into(), host: "web.example.com".into(), user: Some("fallback".into()), port: Some(2222), key: Some("~/.ssh/my key".into()), proxy: false });
        assert_eq!(v[2], CfgHost { alias: "db-1".into(), host: "db-1.example.com".into(), user: Some("fallback".into()), port: Some(2200), key: None, proxy: true });
        assert_eq!((v[3].host.as_str(), v[3].port, v[3].proxy), ("db-test", None, false));
        assert!(parse_ssh_config("").is_empty() && parse_ssh_config("Host *\n User x\n").is_empty());
        assert!(glob_match("*", "") && glob_match("a*c?", "abbcd") && glob_match("web", "web") && !glob_match("web", "web1") && !glob_match("?", "") && !glob_match("a*b", "abc"));
        let mut f = Form { user: "me".into(), port: "22".into(), ..Default::default() };
        apply_cfg_host(&mut f, &v[0], "C:\\Users\\me");
        assert_eq!((f.name.as_str(), f.host.as_str(), f.user.as_str(), f.port.as_str()), ("web", "web.example.com", "fallback", "2222"));
        assert!(f.key && f.key_path == "C:\\Users\\me\\.ssh\\my key");
    }

    #[test]
    fn starter_commands_only_read() {
        let mut v = vec![Snippet { name: "Mine".into(), cmd: "df -h".into() }];
        add_starters(&mut v);
        assert_eq!(v.len(), STARTERS.len());
        assert_eq!(v[0].name, "Mine");
        add_starters(&mut v);
        assert_eq!(v.len(), STARTERS.len());
        assert!(STARTERS.iter().all(|(_, c)| risky(c).is_none()));
    }

    #[test]
    fn a_pid_is_checked_before_kill() {
        assert_eq!(
            kill_guard(42, 11),
            r#"awk '{sub(/.*\) /, ""); t[NR] = $20} END {exit !(NR == 2 && t[1] - t[2] >= 1000)}' /proc/self/stat /proc/42/stat 2>/dev/null || exit 97"#
        );
        assert!(kill_guard(42, 0).contains(">= 0)"));
    }

    #[test]
    fn containers_read_with_sudo() {
        let v = parse_dock("3f2a|web|nginx:1|Running|Up 3 days\n\njunk\n9b1c|job|a|exited|Exited (0) a|b\n");
        assert_eq!(v.len(), 2);
        assert_eq!((v[0]["name"].as_str(), v[0]["state"].as_str()), (Some("web"), Some("running")));
        assert_eq!(v[1]["status"], "Exited (0) a|b");
    }

    #[test]
    fn service_actions_by_state() {
        assert!(svc_action_blocked("start", "active").is_some());
        assert!(svc_action_blocked("start", "inactive").is_none());
        assert!(svc_action_blocked("start", "failed").is_none());
        assert!(svc_action_blocked("stop", "inactive").is_some());
        assert!(svc_action_blocked("stop", "active").is_none());
        assert!(svc_action_blocked("stop", "failed").is_none());
        assert!(svc_action_blocked("reload", "active").is_none());
        assert!(svc_action_blocked("reload", "inactive").is_some() && svc_action_blocked("reload", "failed").is_some());
        assert!(SVC_ROW.iter().all(|a| SVC_MENU.contains(a)));
        assert_eq!(service_cmd("disable --now", "nginx"), "systemctl disable --now -- 'nginx.service'");
        for a in ["restart", "status", "log"] {
            assert!(svc_action_blocked(a, "active").is_none() && svc_action_blocked(a, "inactive").is_none());
        }
    }

    #[test]
    fn server_form_from_a_host() {
        let h = json!({ "id": "abc", "name": "Web 1", "host": "10.0.0.5", "port": 2222, "user": "deploy", "auth": "key", "keyPath": "C:\\k\\id", "group": "Prod", "hasSecret": true });
        let e = form_from_host(&h, false);
        assert_eq!((e.id.as_str(), e.name.as_str(), e.host.as_str(), e.port.as_str(), e.user.as_str()), ("abc", "Web 1", "10.0.0.5", "2222", "deploy"));
        assert!(e.key && e.has_secret && e.secret.is_empty() && e.group == "Prod" && e.key_path == "C:\\k\\id");
        // A copy is a new server: no id, no saved password, the name marked.
        let c = form_from_host(&h, true);
        assert!(c.id.is_empty() && !c.has_secret && c.secret.is_empty());
        assert_eq!(c.name, crate::i18n::tf("Web 1 (bản sao)".to_string()));
        assert_eq!((c.host.as_str(), c.port.as_str(), c.user.as_str(), c.group.as_str()), ("10.0.0.5", "2222", "deploy", "Prod"));
        // No name stays empty; a missing port is 22.
        let c = form_from_host(&json!({ "id": "x", "host": "h", "user": "u" }), true);
        assert_eq!((c.name.as_str(), c.port.as_str(), c.key), ("", "22", false));
    }

    #[test]
    fn overview_text_and_ports() {
        assert_eq!(text_or_dash(&json!({ "os": "  " }), "os"), "—");
        assert_eq!(text_or_dash(&Value::Null, "os"), "—");
        assert_eq!(kernel_line(&json!({ "kernel": "6.8.0", "arch": "x86_64" })), "6.8.0 (x86_64)");
        assert_eq!(kernel_line(&json!({ "kernel": "6.8.0", "arch": "" })), "6.8.0");
        let o = json!({
            "hostname": "web-1", "os": "Ubuntu 24.04", "kernel": "6.8.0", "arch": "x86_64", "uptime": 90000.0,
            "cpu": 12.4, "ncpu": 4, "load": [0.5, 0.25, 0.1],
            "mem": { "total": 4096, "used": 1024, "swapTotal": 0 },
            "disks": [{ "mount": "/", "pct": 40, "avail": 10, "size": 20 }],
            "services": [{ "name": "nginx", "active": "failed" }],
        });
        let s = overview_summary(&o, " Web 1 (deploy@10.0.0.5) ");
        let lines: Vec<&str> = s.lines().collect();
        assert_eq!(lines[0], "Web 1 (deploy@10.0.0.5)");
        assert_eq!(lines[1], "Hostname: web-1 · OS: Ubuntu 24.04 · Kernel: 6.8.0 (x86_64)");
        assert_eq!(lines[2], "Uptime: 1d 1h");
        assert_eq!(lines[3], "CPU: 12% · 4 cores · load 0.50 0.25 0.10");
        assert!(lines[4].ends_with("(25%)"));
        assert!(!s.contains("Swap"));
        assert!(lines[5].contains("/") && lines[5].contains("40%"));
        assert!(lines[6].contains("nginx"));
        // Nothing known: still one line per part, no "null".
        let bare = overview_summary(&Value::Null, "x");
        assert!(bare.contains("CPU: ? · ? cores · load —") && !bare.contains("null"));
        let o = json!({ "ports": [
            { "proto": "tcp", "local": "0.0.0.0:443" }, { "proto": "tcp", "local": "[::]:22" }, { "proto": "tcp", "local": "0.0.0.0:22" },
            { "proto": "udp", "local": "127.0.0.53%lo:53" }, { "proto": "tcp", "local": "0.0.0.0:22" }, { "proto": "tcp", "local": "" }, { "proto": "tcp", "local": "weird" },
        ] });
        let v = port_list(&o);
        let locals: Vec<&str> = v.iter().map(|(_, l)| l.as_str()).collect();
        assert_eq!(locals, ["0.0.0.0:22", "[::]:22", "127.0.0.53%lo:53", "0.0.0.0:443", "weird"]);
        assert!(port_list(&Value::Null).is_empty());
    }

    #[test]
    fn snippet_filter_and_durations() {
        let s = Snippet { name: "Disk usage".into(), cmd: "du -sh /var/log/*".into() };
        assert!(snip_matches(&s, ""));
        assert!(snip_matches(&s, "disk"));
        assert!(snip_matches(&s, "/var/log"));
        assert!(!snip_matches(&s, "docker"));
        use std::time::Duration;
        assert_eq!(fmt_took(Duration::from_millis(850)), "850 ms");
        assert_eq!(fmt_took(Duration::from_millis(4210)), "4.2 s");
        assert_eq!(fmt_took(Duration::from_secs(125)), "2m 05s");
    }

    #[test]
    fn connection_problems() {
        assert_eq!(conn_problem("Đăng nhập SSH thất bại cho a@b"), ConnProblem::Login);
        assert_eq!(conn_problem("Chưa lưu mật khẩu cho host này"), ConnProblem::Login);
        assert_eq!(conn_problem("Host key của b:22 đã THAY ĐỔI (hiện tại SHA256:x)."), ConnProblem::HostKey);
        assert_eq!(conn_problem("Hết thời gian kết nối tới b:22"), ConnProblem::Network);
        assert!(needs_sudo("tail: cannot open '/x' for reading: Permission denied"));
        assert!(!needs_sudo("tail: cannot open '/x': No such file or directory"));
        assert!(!needs_sudo(""));
    }

    #[test]
    fn typed_sudo_uses_the_saved_password() {
        assert_eq!(plain_sudo("sudo apt-get update"), Some("apt-get update"));
        assert_eq!(plain_sudo("  sudo   systemctl status 'a b' "), Some("systemctl status 'a b'"));
        // Not the same command once everything runs as root, or sudo's own options.
        for c in ["sudo -u www ls", "sudo a && b", "sudo cat /x > /y", "sudo ls ~", "sudo ls $HOME", "sudo ls /root/*", "sudo ", "sudo", "sudoedit x", "ls"] {
            assert_eq!(plain_sudo(c), None, "{c}");
        }
        assert_eq!(big_dirs_cmd("/var/my data"), "du -xh --max-depth=2 '/var/my data' 2>/dev/null | sort -rh | head -n 25");
        assert!(risky(&big_dirs_cmd("/")).is_none());
    }

    #[test]
    fn terminal_arguments() {
        let h = json!({ "user": "me", "host": "db", "port": 2222, "auth": "key", "keyPath": "C:\\k\\id" });
        assert_eq!(ssh_args(&h, None).unwrap(), ["-p", "2222", "-i", "C:\\k\\id", "--", "me@db"]);
        assert_eq!(ssh_args(&h, Some("web_1.a")).unwrap(), ["-p", "2222", "-i", "C:\\k\\id", "-o", "RequestTTY=yes", "-o", "RemoteCommand=docker exec -it web_1.a sh", "--", "me@db"]);
        for bad in ["", "-x", "a b", "a;b", "a$(b)"] {
            assert!(ssh_args(&h, Some(bad)).is_none(), "{bad}");
        }
        assert_eq!(plain_key_path(&h).as_deref(), Some("C:\\k\\id"));
        assert_eq!(plain_key_path(&json!({ "auth": "key", "keyPath": "C:\\a;b" })), None);
        assert_eq!(plain_key_path(&json!({ "auth": "password", "keyPath": "C:\\k" })), None);
    }

    #[test]
    fn form_changes_and_kept_secret() {
        let h = json!({ "id": "abc", "name": "Web", "host": "h", "port": 22, "user": "u", "auth": "password", "hasSecret": true });
        let mut f = form_from_host(&h, false);
        assert!(!f.dirty() && f.keeps_secret());
        f.key = true;
        assert!(f.dirty() && !f.keeps_secret());
        f.key = false;
        assert!(!f.dirty() && f.keeps_secret());
        f.secret = "x".into();
        assert!(f.dirty());
        assert!(!Form::blank().dirty() && !Form::blank().keeps_secret());
    }

    #[test]
    fn disk_rows_fill_the_card() {
        let (n, b, t) = disk_widths(1000.0, 159.5, 210.2);
        assert_eq!((n, b, t), (161.0, 599.0, 212.0));
        // Long names and a narrow card: the bar keeps its share.
        assert_eq!(disk_widths(400.0, 900.0, 900.0), (120.0, 72.0, 180.0));
        assert_eq!(docker_buttons("running"), 6);
        assert_eq!(docker_buttons("exited"), 4);
    }

    #[test]
    fn exec_errors() {
        assert_eq!(exec_error(&json!({ "code": 1, "stderr": "", "stdout": "Error: No such container: x\n\n" })), "Error: No such container: x");
        assert_eq!(exec_error(&json!({ "code": 1, "stderr": " tail: cannot open 'x'\n" })), "tail: cannot open 'x'");
        assert_eq!(exec_error(&json!({ "code": 2, "stderr": "" })), "exit 2");
        assert_eq!(exec_error(&json!({ "code": null })), "exit ?");
    }

    #[test]
    fn load_as_share_of_cores() {
        assert_eq!(load_pct(&json!({ "ncpu": 4, "load": [2.0, 1.0, 0.5] })), 50.0);
        assert_eq!(load_pct(&json!({ "ncpu": 2, "load": [3.0] })), 150.0);
        assert_eq!(load_pct(&json!({ "load": [3.0] })), 0.0);
        assert_eq!(load_pct(&json!({ "ncpu": 2 })), 0.0);
        let mut h = Vec::new();
        push_sample(&mut h, &json!({ "cpu": 1.0, "ncpu": 4, "load": [1.0], "mem": { "total": 10, "used": 5 } }));
        assert_eq!(h, vec![[1.0, 50.0, 25.0]]);
    }

    #[test]
    fn health_alerts_of_an_overview() {
        let calm = json!({ "ncpu": 4, "load": [1.0], "mem": { "total": 100, "used": 50, "swapTotal": 0 }, "disks": [{ "mount": "/", "pct": 40 }], "services": [{ "name": "ssh", "active": "active" }], "docker": [{ "name": "web", "state": "running", "status": "Up 1 hour" }] });
        assert!(health_alerts(&calm).is_empty());
        assert!(health_alerts(&Value::Null).is_empty());
        let busy = json!({
            "ncpu": 2, "load": [3.0, 2.0, 1.0],
            "mem": { "total": 100, "used": 92, "swapTotal": 10, "swapUsed": 9 },
            "disks": [{ "mount": "/", "pct": 97 }, { "mount": "/data", "pct": 91 }, { "mount": "/boot", "pct": 30 }],
            "services": [{ "name": "nginx", "active": "failed" }, { "name": "ssh", "active": "active" }],
            "docker": [{ "name": "db", "state": "exited", "status": "Exited (1) 2 hours ago" }, { "name": "old", "state": "exited", "status": "Exited (0) 1 day ago" }]
        });
        let a = health_alerts(&busy);
        // Red first (disk ≥ 95, failed units, crashed containers), then amber, each in its own order.
        assert_eq!(
            a,
            vec![
                Alert::Disk("/".into(), 97),
                Alert::Failed(vec!["nginx".into()]),
                Alert::Crashed(vec!["db".into()]),
                Alert::Mem(92),
                Alert::Swap(90),
                Alert::Disk("/data".into(), 91),
                Alert::Load(3.0, 2),
            ]
        );
        assert_eq!(Alert::Load(4.0, 2).level(), 2);
        assert_eq!(Alert::Load(2.5, 2).level(), 1);
        assert_eq!(Alert::Mem(95).level(), 2);
    }

    #[test]
    fn log_level_filter() {
        let text = "boot ok\nWARNING: disk\nerror: x failed\nrequest done\n";
        assert_eq!(filter_log(text, "", 0), "boot ok\nWARNING: disk\nerror: x failed\nrequest done");
        assert_eq!(filter_log(text, "", 1), "WARNING: disk\nerror: x failed");
        assert_eq!(filter_log(text, "", 2), "error: x failed");
        assert_eq!(filter_log(text, "disk", 1), "WARNING: disk");
        assert_eq!(filter_log(text, "done", 2), "");
    }

    #[test]
    fn saved_file_names() {
        assert_eq!(save_name("Web 1", "df -h", "txt"), "web-1-df-h.txt");
        assert_eq!(save_name("", "/var/log/syslog", "log"), "var-log-syslog.log");
        assert_eq!(save_name("db", "nginx.service", "log"), "db-nginx.service.log");
        assert_eq!(save_name("Máy chủ", "", "txt"), "m-y-ch.txt");
        assert_eq!(save_name("", "   ", "txt"), "output.txt");
        assert_eq!(save_name("", "!!!", "txt"), "output.txt");
        let long = save_name("", &"a".repeat(100), "txt");
        assert_eq!(long, format!("{}.txt", "a".repeat(40)));
        // Never a path: slashes and backslashes become dashes.
        assert!(!save_name("a/b\\c", "..\\x", "txt").contains(['/', '\\']));
    }

    #[test]
    fn ago_labels() {
        assert_eq!(ago_label(0), crate::i18n::t("vừa xong"));
        assert_eq!(ago_label(30), crate::i18n::tf("30 giây trước".to_string()));
        assert_eq!(ago_label(125), crate::i18n::tf("2 phút trước".to_string()));
        assert_eq!(ago_label(7300), crate::i18n::tf("2 giờ trước".to_string()));
    }

    #[test]
    fn ports_are_checked() {
        assert_eq!(parse_port(""), Some(22));
        assert_eq!(parse_port("  2222 "), Some(2222));
        assert_eq!(parse_port("65535"), Some(65535));
        assert_eq!(parse_port("0"), None);
        assert_eq!(parse_port("65536"), None);
        assert_eq!(parse_port("22a"), None);
        assert_eq!(parse_port("-1"), None);
    }

    #[test]
    fn refresh_wakes_when_due() {
        use std::time::Duration;
        assert_eq!(due_in(None, 5), None);
        assert_eq!(due_in(Some(Duration::from_secs(5)), 5), None);
        assert_eq!(due_in(Some(Duration::from_secs(9)), 5), None);
        let left = due_in(Some(Duration::from_secs(2)), 5).unwrap();
        assert!(left >= Duration::from_secs(3) && left < Duration::from_millis(3100));
    }

    #[test]
    fn lost_servers_are_retried_less_often() {
        assert_eq!(retry_secs(5, 0), 5);
        assert_eq!(retry_secs(2, 1), 15);
        assert_eq!(retry_secs(5, 2), 30);
        assert_eq!(retry_secs(30, 1), 30);
        assert_eq!(retry_secs(30, 3), 120);
        assert_eq!(retry_secs(5, 6), 300);
        assert_eq!(retry_secs(5, u32::MAX), 300);
        // Never sooner than the chosen interval.
        assert_eq!(retry_secs(30, 1), 30);
    }

    #[test]
    fn pasted_addresses_and_ssh_commands() {
        let p = |s: &str| parse_ssh_paste(s);
        let sp = |u: Option<&str>, h: &str, port: Option<u16>, k: Option<&str>| Some(SshPaste { user: u.map(str::to_string), host: h.into(), port, key: k.map(str::to_string) });
        assert_eq!(p("root@10.0.0.5"), sp(Some("root"), "10.0.0.5", None, None));
        assert_eq!(p(" deploy@web-1.example.com:2222 "), sp(Some("deploy"), "web-1.example.com", Some(2222), None));
        assert_eq!(p("ssh://u@[fe80::1]:2200/"), sp(Some("u"), "fe80::1", Some(2200), None));
        assert_eq!(p("u@fe80::1"), sp(Some("u"), "fe80::1", None, None));
        assert_eq!(p("ssh -p 2222 -i \"C:\\My Keys\\id\" root@h"), sp(Some("root"), "h", Some(2222), Some("C:\\My Keys\\id")));
        assert_eq!(p("ssh -p2222 -l admin -o StrictHostKeyChecking=no box uptime"), sp(Some("admin"), "box", Some(2222), None));
        assert_eq!(p("ssh -v -- me@h"), sp(Some("me"), "h", None, None));
        assert_eq!(p("ssh h"), sp(None, "h", None, None));
        // A plain name, an unfinished command or a bad port is left as typed.
        for s in ["10.0.0.5", "server.example.com", "fe80::1", "ssh", "ssh -p", "ssh -p 2222", "ssh -p x h", "u@h:99999", "u@h:0", "@h", "u@", "a b@c", "", "u@[::1", "u@[::1]x"] {
            assert_eq!(p(s), None, "{s}");
        }
        assert_eq!(shell_words(" a  'b c' \"\" d"), ["a", "b c", "", "d"]);
        // The form takes what was found and keeps the rest.
        let mut f = Form { host: "ssh -p 2200 -i k ops@db".into(), user: "old".into(), port: "22".into(), ..Default::default() };
        assert!(apply_ssh_paste(&mut f));
        assert_eq!((f.host.as_str(), f.user.as_str(), f.port.as_str(), f.key, f.key_path.as_str()), ("db", "ops", "2200", true, "k"));
        let mut f = Form { host: "db.local".into(), user: "me".into(), ..Default::default() };
        assert!(!apply_ssh_paste(&mut f));
        assert_eq!((f.host.as_str(), f.user.as_str()), ("db.local", "me"));
    }

    #[test]
    fn filtered_process_totals() {
        let a = proc(1, "www", 12.5, 2.0, "php-fpm");
        let b = Proc { cpu: None, mem: None, rss: None, ..proc(2, "www", 0.0, 0.0, "php-fpm") };
        let c = proc(3, "www", 7.5, 1.5, "php-fpm");
        let (cpu, mem, rss) = proc_totals(&[&a, &b, &c]);
        assert_eq!((cpu, mem, rss), (20.0, 3.5, 2000 + 1500));
        assert_eq!(proc_totals(&[]), (0.0, 0.0, 0));
    }

    #[test]
    fn docker_text_filter() {
        let d = json!({ "name": "Web-API", "image": "nginx:1.27", "id": "3f2a9c" });
        assert!(docker_text_matches(&d, ""));
        assert!(docker_text_matches(&d, "web"));
        assert!(docker_text_matches(&d, "nginx"));
        assert!(docker_text_matches(&d, "3f2a"));
        assert!(!docker_text_matches(&d, "redis"));
        assert!(!docker_text_matches(&Value::Null, "x"));
    }

    #[test]
    fn ssh_targets_reject_shell_and_option_injection() {
        let t = |u: &str, h: &str| ssh_target(&json!({ "user": u, "host": h }));
        assert_eq!(t("root", "10.0.0.5").as_deref(), Some("root@10.0.0.5"));
        assert_eq!(t(" deploy ", "web-1.example.com").as_deref(), Some("deploy@web-1.example.com"));
        assert_eq!(t("u", "fe80::1").as_deref(), Some("u@fe80::1"));
        assert_eq!(t("CORP\\alice", "h").as_deref(), Some("CORP\\alice@h"));
        for bad in ["h&calc", "h|x", "h^x", "h\"x", "-oProxyCommand=calc", "h;x", "h x", "h%PATH%", "h!x", "h<x", "h>x", "h\nx", ""] {
            assert_eq!(t("u", bad), None, "{bad}");
            assert_eq!(t(bad, "h"), None, "{bad}");
        }
        assert_eq!(ssh_target(&Value::Null), None);
    }
}
