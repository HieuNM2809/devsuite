//! Tiện ích → System monitor: CPU and memory with sparklines, disks, a sortable / filterable
//! process list, the listening ports with their owning process ("what is using port 3000?"),
//! and End process behind a confirmation that refuses system-critical processes and DevSuite.
//! A Startup tab lists, read-only, what Windows starts at sign-in (the Run / RunOnce keys and the
//! Startup folders, with their on / off state from StartupApproved and the running process).
//!
//! A worker thread samples every 2 s (every 5 s while another window has the focus; Win32: GetSystemTimes, GlobalMemoryStatusEx, ToolHelp32,
//! GetProcessTimes, K32GetProcessMemoryInfo, GetExtendedTcpTable / GetExtendedUdpTable,
//! GetDiskFreeSpaceExW) while the page is drawn. Once it has not been drawn for a few seconds the
//! thread parks (woken when the page shows again) and after 30 s it ends; it restarts on view.
//! Per-core CPU comes from NtQuerySystemInformation (looked up in ntdll at run time), network
//! throughput from GetIfTable, disk throughput from IOCTL_DISK_PERFORMANCE on each physical drive
//! (opened with no access rights: it only reads counters).
//!
//! The sort columns, the list / tree choice and the open tab are kept in native-sysmon.json.

use crate::i18n::{t, tf};
use crate::kit;
use crate::tb_env::{search_box, seg_w};
use crate::tb_net::{bar_row, btn_w, trailing};
use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText};
use egui_extras::{Column, TableBuilder};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_secs(2);
/// The interval while the DevSuite window is on screen but another window has the focus.
const TICK_BG: Duration = Duration::from_secs(5);
/// The page counts as hidden when it has not been drawn for this long. Each sample repaints the
/// page, so this must stay well above the longest interval (TICK_BG).
const SEEN: Duration = Duration::from_secs(8);
/// Samples kept for the sparklines (2 minutes at 2 s).
const HIST: usize = 60;
const AMBER: Color32 = Color32::from_rgb(0xd2, 0x99, 0x22);
const PURPLE: Color32 = Color32::from_rgb(0x89, 0x57, 0xe5);
const TCP_LISTEN: u32 = 2;

// ---------- data ----------

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Proc {
    pub pid: u32,
    pub ppid: u32,
    pub name: String,
    pub path: String,
    pub threads: u32,
    /// Share of the whole machine (all cores), 0–100.
    pub cpu: f32,
    /// Working set, bytes.
    pub mem: u64,
    /// Creation time (FILETIME), so a reused PID is never mistaken for the old process.
    pub created: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Proto {
    Tcp,
    Udp,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Port {
    pub proto: Proto,
    pub v6: bool,
    pub addr: String,
    pub port: u16,
    /// The remote end of a connected TCP socket.
    pub remote: Option<(String, u16)>,
    /// MIB_TCP_STATE (0 for UDP).
    pub state: u32,
    pub pid: u32,
    pub name: String,
}

impl Port {
    /// Listening TCP sockets and every UDP socket (UDP has no "listen", a bound socket receives).
    fn listening(&self) -> bool {
        self.proto == Proto::Udp || self.state == TCP_LISTEN
    }
}

#[derive(Clone, Debug, Default)]
pub struct Disk {
    pub root: String,
    pub label: String,
    pub fs: String,
    pub removable: bool,
    pub total: u64,
    pub free: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Snap {
    pub cpu: f32,
    pub cores: usize,
    pub cpu_hist: Vec<f32>,
    /// Per logical processor, 0–100 (empty until two readings exist, or when unavailable).
    pub core_cpu: Vec<f32>,
    /// Bytes per second, newest last; None when the counters cannot be read.
    pub net: Option<Rates>,
    pub disk_io: Option<Rates>,
    pub mem_total: u64,
    pub mem_avail: u64,
    pub mem_hist: Vec<f32>,
    pub commit_total: u64,
    pub commit_avail: u64,
    pub uptime_ms: u64,
    pub procs: Vec<Proc>,
    pub ports: Vec<Port>,
    pub disks: Vec<Disk>,
    pub took_ms: u32,
    pub err: Option<String>,
    /// Why a socket table could not be read (`ports` is then not the whole list).
    pub ports_err: Option<String>,
}

/// Two throughput series (received / sent, or read / written), bytes per second.
#[derive(Clone, Debug, Default)]
pub struct Rates {
    pub a: Vec<f32>,
    pub b: Vec<f32>,
}

impl Rates {
    fn push(&mut self, a: f32, b: f32) {
        push_hist(&mut self.a, a);
        push_hist(&mut self.b, b);
    }
    fn last(&self) -> (f32, f32) {
        (self.a.last().copied().unwrap_or(0.0), self.b.last().copied().unwrap_or(0.0))
    }
}

// ---------- pure helpers (tested) ----------

/// One network interface row: its index, its hardware address and its 32-bit octet counters.
#[derive(Clone, Debug, PartialEq)]
pub struct IfSample {
    pub index: u32,
    pub mac: Vec<u8>,
    pub rx: u32,
    pub tx: u32,
}

/// Bytes received and sent since `prev`, over all adapters. Windows lists one physical adapter
/// several times (its filter layers share the hardware address), so per address only the largest
/// growth counts; rows without an address (loopback, tunnels) are left out. The 32-bit counters
/// wrap, which `wrapping_sub` absorbs. An interface new since `prev` counts from the next sample.
pub fn if_delta(prev: &HashMap<u32, (u32, u32)>, cur: &[IfSample]) -> (u64, u64) {
    let mut by_mac: HashMap<&[u8], (u64, u64)> = HashMap::new();
    for r in cur.iter().filter(|r| r.mac.iter().any(|b| *b != 0)) {
        let Some(&(prx, ptx)) = prev.get(&r.index) else { continue };
        let (d_rx, d_tx) = (r.rx.wrapping_sub(prx) as u64, r.tx.wrapping_sub(ptx) as u64);
        let e = by_mac.entry(r.mac.as_slice()).or_default();
        e.0 = e.0.max(d_rx);
        e.1 = e.1.max(d_tx);
    }
    by_mac.values().fold((0, 0), |acc, v| (acc.0 + v.0, acc.1 + v.1))
}

/// Bytes per second from a counter growth over `secs`.
pub fn per_sec(delta: u64, secs: f64) -> f32 {
    if secs <= 0.0 { 0.0 } else { (delta as f64 / secs) as f32 }
}

/// A throughput: "0 B/s", "12.3 KB/s", "4.5 MB/s".
pub fn fmt_rate(v: f32) -> String {
    const U: [&str; 4] = ["B/s", "KB/s", "MB/s", "GB/s"];
    let mut v = v.max(0.0) as f64;
    let mut u = 0;
    while v >= 1024.0 && u < U.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 { format!("{v:.0} {}", U[0]) } else { format!("{v:.1} {}", U[u]) }
}

/// Machine CPU % from two GetSystemTimes readings `(idle, kernel, user)`; kernel time includes idle.
pub fn sys_cpu_pct(prev: (u64, u64, u64), cur: (u64, u64, u64)) -> f32 {
    let idle = cur.0.saturating_sub(prev.0);
    let total = cur.1.saturating_sub(prev.1) + cur.2.saturating_sub(prev.2);
    if total == 0 {
        return 0.0;
    }
    (total.saturating_sub(idle) as f64 / total as f64 * 100.0).clamp(0.0, 100.0) as f32
}

/// A process's CPU % of the whole machine: its kernel+user time growth over `wall` (same unit,
/// 100 ns) on `cores` logical processors.
pub fn proc_cpu_pct(prev: u64, cur: u64, wall: u64, cores: usize) -> f32 {
    if wall == 0 || cores == 0 || cur < prev {
        return 0.0;
    }
    ((cur - prev) as f64 / (wall as f64 * cores as f64) * 100.0).clamp(0.0, 100.0) as f32
}

/// A port from a MIB row's DWORD: its first two bytes in memory, in network order.
pub fn port_from_dword(dw: u32) -> u16 {
    let b = dw.to_ne_bytes();
    u16::from_be_bytes([b[0], b[1]])
}

/// An IPv4 address from a MIB row's DWORD (its bytes in memory are a.b.c.d).
pub fn ipv4_from_dword(dw: u32) -> Ipv4Addr {
    Ipv4Addr::from(dw.to_ne_bytes())
}

/// `addr:port`, IPv6 in brackets.
pub fn endpoint(addr: &str, v6: bool, port: u16) -> String {
    if v6 { format!("[{addr}]:{port}") } else { format!("{addr}:{port}") }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Any,
    Loopback,
    Specific,
}

/// Who can reach a socket bound to `addr`.
pub fn bind_scope(addr: &str) -> Scope {
    match addr {
        "0.0.0.0" | "::" => Scope::Any,
        "::1" => Scope::Loopback,
        a if a.starts_with("127.") => Scope::Loopback,
        _ => Scope::Specific,
    }
}

/// The address a browser on this machine reaches a listening TCP socket at: `http://localhost:3000`
/// for every interface, the loopback or the specific address it is bound to otherwise. None for
/// UDP, for a socket that is not listening, and for port 0.
pub fn local_url(x: &Port) -> Option<String> {
    if x.proto != Proto::Tcp || x.state != TCP_LISTEN || x.port == 0 {
        return None;
    }
    let host = match bind_scope(&x.addr) {
        Scope::Any => "localhost".to_string(),
        Scope::Loopback | Scope::Specific if x.v6 => format!("[{}]", x.addr),
        Scope::Loopback | Scope::Specific => x.addr.clone(),
    };
    Some(format!("http://{host}:{}", x.port))
}

pub fn tcp_state(s: u32) -> &'static str {
    match s {
        1 => "CLOSED",
        2 => "LISTEN",
        3 => "SYN_SENT",
        4 => "SYN_RCVD",
        5 => "ESTABLISHED",
        6 => "FIN_WAIT1",
        7 => "FIN_WAIT2",
        8 => "CLOSE_WAIT",
        9 => "CLOSING",
        10 => "LAST_ACK",
        11 => "TIME_WAIT",
        12 => "DELETE_TCB",
        _ => "",
    }
}

pub fn proto_name(p: Proto, v6: bool) -> &'static str {
    match (p, v6) {
        (Proto::Tcp, false) => "TCP",
        (Proto::Tcp, true) => "TCPv6",
        (Proto::Udp, false) => "UDP",
        (Proto::Udp, true) => "UDPv6",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PSort {
    Name,
    Pid,
    Cpu,
    Mem,
    Threads,
}

/// `q` lower-cased and trimmed: a name / path substring, or a PID (exact; also as `pid:1234`).
pub fn proc_matches(x: &Proc, q: &str) -> bool {
    if let Some(pid) = pid_query(q) {
        return x.pid == pid;
    }
    q.is_empty() || x.pid.to_string() == q || x.name.to_lowercase().contains(q) || x.path.to_lowercase().contains(q)
}

/// The order of two processes by a column; ties keep PID order so rows do not jump between
/// refreshes.
pub fn proc_cmp(a: &Proc, b: &Proc, by: PSort, desc: bool) -> std::cmp::Ordering {
    let o = match by {
        PSort::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        PSort::Pid => a.pid.cmp(&b.pid),
        PSort::Cpu => a.cpu.total_cmp(&b.cpu),
        PSort::Mem => a.mem.cmp(&b.mem),
        PSort::Threads => a.threads.cmp(&b.threads),
    };
    (if desc { o.reverse() } else { o }).then(a.pid.cmp(&b.pid))
}

pub fn sort_procs(v: &mut [&Proc], by: PSort, desc: bool) {
    v.sort_by(|a, b| proc_cmp(a, b, by, desc));
}

/// A row of the process tree: the index into the process list, its depth, and how many children
/// it shows (0: a leaf).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TreeRow {
    pub idx: usize,
    pub depth: usize,
    pub kids: usize,
}

/// The processes as a tree (parents before their children, siblings in the sort order). A
/// process whose parent is gone, or whose "parent" was created after it (the PID was reused), is
/// a root. With a filter `q` (lower-cased, trimmed) a process shows when it or one of its
/// descendants matches, and collapsed branches open so the matches can be seen.
pub fn tree_rows(procs: &[Proc], by: PSort, desc: bool, collapsed: &HashSet<u32>, q: &str) -> Vec<TreeRow> {
    let at: HashMap<u32, usize> = procs.iter().enumerate().map(|(i, p)| (p.pid, i)).collect();
    let parent_of = |i: usize| -> Option<usize> {
        let c = &procs[i];
        if c.ppid == c.pid || c.pid == 0 {
            return None;
        }
        let j = *at.get(&c.ppid)?;
        let p = &procs[j];
        (p.created == 0 || c.created == 0 || p.created <= c.created).then_some(j)
    };
    let mut kids: Vec<Vec<usize>> = vec![Vec::new(); procs.len()];
    let mut roots = Vec::new();
    for i in 0..procs.len() {
        match parent_of(i) {
            Some(j) => kids[j].push(i),
            None => roots.push(i),
        }
    }
    let order = |v: &mut Vec<usize>| v.sort_by(|&a, &b| proc_cmp(&procs[a], &procs[b], by, desc));
    order(&mut roots);
    for k in kids.iter_mut() {
        order(k);
    }
    // Under a filter: the matches and their ancestors.
    let filtering = !q.is_empty();
    let mut keep = vec![!filtering; procs.len()];
    if filtering {
        for i in 0..procs.len() {
            if proc_matches(&procs[i], q) {
                let (mut cur, mut steps) = (Some(i), 0);
                while let Some(c) = cur {
                    if keep[c] || steps > procs.len() {
                        break;
                    }
                    keep[c] = true;
                    cur = parent_of(c);
                    steps += 1;
                }
            }
        }
    }
    let mut out = Vec::new();
    let mut seen = vec![false; procs.len()];
    let mut stack: Vec<(usize, usize)> = roots.iter().rev().filter(|&&r| keep[r]).map(|&r| (r, 0)).collect();
    while let Some((i, d)) = stack.pop() {
        if std::mem::replace(&mut seen[i], true) {
            continue;
        }
        let shown: Vec<usize> = kids[i].iter().copied().filter(|&k| keep[k] && !seen[k]).collect();
        out.push(TreeRow { idx: i, depth: d, kids: shown.len() });
        if filtering || !collapsed.contains(&procs[i].pid) {
            stack.extend(shown.into_iter().rev().map(|k| (k, d + 1)));
        }
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PortSort {
    Proto,
    Addr,
    Port,
    State,
    Pid,
    Name,
    /// The remote end (connected TCP sockets; none sorts first).
    Remote,
}

/// The sort the ports table uses: the remote and state columns exist only when every connection
/// is shown, so a saved sort on them falls back to the port in the "Đang nghe" view.
pub fn shown_port_sort(by: PortSort, all: bool) -> PortSort {
    match by {
        PortSort::Remote | PortSort::State if !all => PortSort::Port,
        o => o,
    }
}

/// The PID a search names with `pid:1234` (or `pid 1234`), any case.
pub fn pid_query(q: &str) -> Option<u32> {
    let q = q.trim();
    let rest = q.get(..3).filter(|h| h.eq_ignore_ascii_case("pid")).map(|_| &q[3..])?;
    let rest = rest.strip_prefix(':').or_else(|| rest.strip_prefix(' '))?.trim();
    if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    rest.parse().ok()
}

/// The port a search asks about: "3000" or ":3000".
pub fn exact_port(q: &str) -> Option<u16> {
    let q = q.trim();
    let q = q.strip_prefix(':').unwrap_or(q);
    if q.is_empty() || !q.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    q.parse().ok()
}

/// `q` lower-cased and trimmed. Digits match a port by prefix (as you type 3, 30, 3000) or a PID
/// exactly; `pid:1234` only that process's sockets; other text matches the process name, an
/// address, the protocol or the TCP state.
pub fn port_matches(x: &Port, q: &str) -> bool {
    if let Some(pid) = pid_query(q) {
        return x.pid == pid;
    }
    let q = q.trim();
    let q = q.strip_prefix(':').unwrap_or(q);
    if q.is_empty() {
        return true;
    }
    if q.bytes().all(|b| b.is_ascii_digit()) {
        return x.port.to_string().starts_with(q) || x.remote.as_ref().is_some_and(|r| r.1.to_string().starts_with(q)) || x.pid.to_string() == q;
    }
    x.name.to_lowercase().contains(q)
        || x.addr.contains(q)
        || endpoint(&x.addr, x.v6, x.port).contains(q)
        || x.remote.as_ref().is_some_and(|r| endpoint(&r.0, x.v6, r.1).contains(q))
        || proto_name(x.proto, x.v6).to_lowercase() == q
        || tcp_state(x.state).to_lowercase().contains(q)
}

pub fn sort_ports(v: &mut [&Port], by: PortSort, desc: bool) {
    v.sort_by(|a, b| {
        let o = match by {
            PortSort::Proto => proto_name(a.proto, a.v6).cmp(proto_name(b.proto, b.v6)),
            // As addresses (10.0.0.2 after 9.9.9.9), IPv4 before IPv6.
            PortSort::Addr => addr_key(&a.addr).cmp(&addr_key(&b.addr)).then_with(|| a.addr.cmp(&b.addr)),
            PortSort::Remote => a.remote.as_ref().map(|r| (addr_key(&r.0), r.1)).cmp(&b.remote.as_ref().map(|r| (addr_key(&r.0), r.1))),
            PortSort::Port => a.port.cmp(&b.port),
            PortSort::State => tcp_state(a.state).cmp(tcp_state(b.state)),
            PortSort::Pid => a.pid.cmp(&b.pid),
            PortSort::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        };
        (if desc { o.reverse() } else { o }).then(a.port.cmp(&b.port)).then(a.proto.cmp_key().cmp(&b.proto.cmp_key())).then(a.v6.cmp(&b.v6)).then(a.pid.cmp(&b.pid))
    });
}

fn addr_key(a: &str) -> Option<std::net::IpAddr> {
    a.parse().ok()
}

/// The processes of one program added up (Chrome, VS Code and Node run as many processes).
#[derive(Clone, Debug, PartialEq)]
pub struct AppGroup {
    pub name: String,
    pub count: usize,
    pub cpu: f32,
    pub mem: u64,
}

/// The processes grouped by executable name (without case), heaviest memory first, ties by name.
/// PID 0 (the idle process) is left out.
pub fn group_by_name(procs: &[Proc]) -> Vec<AppGroup> {
    let mut at: HashMap<String, usize> = HashMap::new();
    let mut out: Vec<AppGroup> = Vec::new();
    for x in procs.iter().filter(|x| x.pid != 0) {
        let key = x.name.to_lowercase();
        let i = *at.entry(key).or_insert_with(|| {
            out.push(AppGroup { name: x.name.clone(), count: 0, cpu: 0.0, mem: 0 });
            out.len() - 1
        });
        let g = &mut out[i];
        g.count += 1;
        g.cpu += x.cpu;
        g.mem = g.mem.saturating_add(x.mem);
    }
    out.sort_by(|a, b| b.mem.cmp(&a.mem).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    out
}

/// A cell of a tab-separated copy: tabs and line breaks become blanks.
pub fn tsv_cell(s: &str) -> String {
    s.replace(['\t', '\r', '\n'], " ")
}

/// The shown processes as tab-separated text (header first) for a spreadsheet: memory in bytes.
pub fn procs_tsv(rows: &[&Proc], header: &[&str]) -> String {
    let mut out = header.iter().map(|h| tsv_cell(h)).collect::<Vec<_>>().join("\t");
    for x in rows {
        out.push_str(&format!("\r\n{}\t{}\t{:.1}\t{}\t{}\t{}", tsv_cell(&x.name), x.pid, x.cpu, x.mem, x.threads, tsv_cell(&x.path)));
    }
    out
}

/// The shown sockets as tab-separated text (header first).
pub fn ports_tsv(rows: &[&Port], header: &[&str]) -> String {
    let mut out = header.iter().map(|h| tsv_cell(h)).collect::<Vec<_>>().join("\t");
    for x in rows {
        let remote = x.remote.as_ref().map_or_else(String::new, |r| endpoint(&r.0, x.v6, r.1));
        let state = if x.proto == Proto::Udp { "" } else { tcp_state(x.state) };
        out.push_str(&format!("\r\n{}\t{}\t{}\t{}\t{}\t{}\t{}", proto_name(x.proto, x.v6), x.addr, x.port, remote, state, x.pid, tsv_cell(&x.name)));
    }
    out
}

impl Proto {
    fn cmp_key(self) -> u8 {
        match self {
            Proto::Tcp => 0,
            Proto::Udp => 1,
        }
    }
}

/// Why a process must not be ended from here, or None. `own` is DevSuite's own PID.
pub fn protect_reason(pid: u32, name: &str, own: u32) -> Option<&'static str> {
    let n = name.to_lowercase();
    if pid == own || n.starts_with("devsuite") {
        return Some("Đây là DevSuite: không thể tự dừng từ trang này.");
    }
    const CRITICAL: &[&str] = &[
        "[system process]",
        "system",
        "system idle process",
        "idle",
        "registry",
        "secure system",
        "memory compression",
        "smss.exe",
        "csrss.exe",
        "wininit.exe",
        "winlogon.exe",
        "services.exe",
        "lsass.exe",
        "lsaiso.exe",
        "svchost.exe",
        "dwm.exe",
        "fontdrvhost.exe",
        "wudfhost.exe",
        "ntoskrnl.exe",
    ];
    if pid == 0 || pid == 4 || CRITICAL.contains(&n.as_str()) {
        return Some("Tiến trình hệ thống quan trọng: dừng nó có thể làm Windows treo, mất phiên đăng nhập hoặc khởi động lại.");
    }
    None
}

/// The process picked earlier (its PID, creation time and name), if it still runs: a PID alone may
/// belong to a new process by now. With an unknown creation time (0) the name has to match.
pub fn find_same<'a>(procs: &'a [Proc], pid: u32, created: u64, name: &str) -> Option<&'a Proc> {
    procs.iter().find(|x| x.pid == pid && x.name.eq_ignore_ascii_case(name) && (created == 0 || x.created == created))
}

/// The same question about an open process, asked right before it is ended: `now_created` and
/// `now_path` are what Windows says about it at this moment.
pub fn still_same(created: u64, name: &str, now_created: Option<u64>, now_path: &str) -> bool {
    if created != 0 {
        return now_created == Some(created);
    }
    let file = now_path.rsplit(['\\', '/']).next().unwrap_or("");
    !file.is_empty() && file.to_lowercase() == name.to_lowercase()
}

pub fn push_hist(h: &mut Vec<f32>, v: f32) {
    h.push(v);
    if h.len() > HIST {
        h.drain(..h.len() - HIST);
    }
}

/// Uptime as `3d 04:12` / `04:12:09`.
pub fn fmt_uptime(ms: u64) -> String {
    let s = ms / 1000;
    let (d, h, m) = (s / 86_400, s / 3600 % 24, s / 60 % 60);
    if d > 0 { format!("{d}d {h:02}:{m:02}") } else { format!("{h:02}:{m:02}:{:02}", s % 60) }
}

/// A time since the Unix epoch (ms) as a FILETIME (100 ns since 1601, what GetProcessTimes gives).
pub fn filetime_from_unix_ms(ms: u64) -> u64 {
    ms.saturating_add(11_644_473_600_000).saturating_mul(10_000)
}

/// How long (ms) a process created at FILETIME `created` has run at FILETIME `now`; None when the
/// creation time is unknown (0) or later than `now` (a clock change).
pub fn age_ms(created: u64, now: u64) -> Option<u64> {
    (created != 0 && now >= created).then(|| (now - created) / 10_000)
}

/// Now as a FILETIME.
fn filetime_now() -> u64 {
    filetime_from_unix_ms(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64))
}

fn pct(used: u64, total: u64) -> f32 {
    if total == 0 { 0.0 } else { (used as f64 / total as f64 * 100.0) as f32 }
}

fn size(n: u64) -> String {
    crate::onedrive::fmt_size(n)
}

// ---------- startup apps (read-only) ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartScope {
    User,
    Machine,
}

/// A program Windows starts at sign-in: a Run / RunOnce registry value or a file in a Startup
/// folder. Only read; nothing here changes it.
#[derive(Clone, Debug, PartialEq)]
pub struct StartupItem {
    pub name: String,
    /// The command line as stored, or the file's path for a Startup folder entry.
    pub command: String,
    /// Where it is registered (a registry key or a folder).
    pub location: String,
    pub scope: StartScope,
    /// RunOnce: started at the next sign-in only, then removed by Windows.
    pub once: bool,
    /// Turned off in Task Manager / Settings (StartupApproved); enabled when Windows has no entry.
    pub enabled: bool,
    /// The program file, `%NAME%` expanded (empty when it cannot be told from the command).
    pub exe: String,
    pub exe_exists: bool,
}

/// Whether a StartupApproved value says "enabled": its first byte is even (02, 06); odd (03,
/// 07) is disabled. No data counts as enabled, as in Task Manager.
pub fn approved_enabled(data: &[u8]) -> bool {
    data.first().is_none_or(|b| b & 1 == 0)
}

/// `%NAME%` references expanded with `lookup`; unknown names and lone `%` stay as they are.
pub fn expand_pct(s: &str, lookup: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(a) = rest.find('%') {
        out.push_str(&rest[..a]);
        let after = &rest[a + 1..];
        match after.find('%') {
            Some(b) if b > 0 => match lookup(&after[..b]) {
                Some(v) => {
                    out.push_str(&v);
                    rest = &after[b + 1..];
                }
                None => {
                    out.push('%');
                    out.push_str(&after[..b]);
                    rest = &after[b..];
                }
            },
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// A command line split into (program, arguments): a quoted program, else the text up to the
/// first `.exe` / `.cmd` / `.bat` / `.com` that ends a word (unquoted paths with spaces are
/// common in Run keys), else up to the first blank.
pub fn split_command(cmd: &str) -> (String, String) {
    let c = cmd.trim();
    if let Some(rest) = c.strip_prefix('"') {
        return match rest.find('"') {
            Some(e) => (rest[..e].to_string(), rest[e + 1..].trim().to_string()),
            None => (rest.to_string(), String::new()),
        };
    }
    let lower = c.to_ascii_lowercase();
    let b = c.as_bytes();
    let mut best: Option<usize> = None;
    for ext in [".exe", ".cmd", ".bat", ".com"] {
        let mut from = 0;
        while let Some(i) = lower[from..].find(ext) {
            let end = from + i + ext.len();
            if end == c.len() || b[end].is_ascii_whitespace() {
                best = Some(best.map_or(end, |x: usize| x.min(end)));
                break;
            }
            from = end;
        }
    }
    if let Some(end) = best {
        return (c[..end].to_string(), c[end..].trim().to_string());
    }
    match c.find(char::is_whitespace) {
        Some(i) => (c[..i].to_string(), c[i..].trim().to_string()),
        None => (c.to_string(), String::new()),
    }
}

/// `q` lower-cased and trimmed: a part of the name, the command or the location.
pub fn startup_matches(x: &StartupItem, q: &str) -> bool {
    q.is_empty() || x.name.to_lowercase().contains(q) || x.command.to_lowercase().contains(q) || x.location.to_lowercase().contains(q)
}

/// Programs that only run something else: one that is running says nothing about the item.
const HOSTS: &[&str] = &["cmd.exe", "rundll32.exe", "regsvr32.exe", "powershell.exe", "pwsh.exe", "wscript.exe", "cscript.exe", "mshta.exe", "conhost.exe"];

/// The running process started from the item's program, if any.
pub fn startup_running<'a>(x: &StartupItem, procs: &'a [Proc]) -> Option<&'a Proc> {
    let file = x.exe.rsplit(['\\', '/']).next().unwrap_or("");
    if file.is_empty() || HOSTS.iter().any(|h| h.eq_ignore_ascii_case(file)) {
        return None;
    }
    procs.iter().find(|p| !p.path.is_empty() && p.path.eq_ignore_ascii_case(&x.exe))
}

/// The full path of a startup program: a bare name ("rundll32.exe", "cmd") is looked up with
/// `find`, as Windows does. Empty when it cannot be told: a relative path must not be looked for
/// in DevSuite's own working folder.
pub fn startup_exe(exe: &str, find: impl Fn(&str) -> Option<String>) -> String {
    if exe.is_empty() || std::path::Path::new(exe).is_absolute() {
        return exe.to_string();
    }
    if exe.contains(['\\', '/', ':']) {
        return String::new();
    }
    find(exe).unwrap_or_default()
}

/// Where Windows finds a program given by name: System32, the Windows folder, then PATH.
fn find_program(name: &str) -> Option<String> {
    let var = |n: &str| std::env::var(n).ok();
    let mut dirs: Vec<String> = var("SystemRoot").map(|r| vec![format!(r"{r}\System32"), r]).unwrap_or_default();
    dirs.extend(crate::tb_env::split_path(&var("PATH").unwrap_or_default()).iter().map(|d| expand_pct(d, var)));
    let pathext = crate::tb_env::parse_pathext(var("PATHEXT").as_deref());
    crate::tb_env::tool_program(name, &dirs, &pathext, crate::tb_env::file_exists).map(|h| h.path.display().to_string())
}

/// Builds an item from what was read.
fn startup_item(name: String, command: String, location: String, scope: StartScope, once: bool, enabled: bool, folder_file: bool) -> StartupItem {
    let expanded = expand_pct(&command, |n| std::env::var(n).ok());
    let exe = if folder_file { expanded.clone() } else { startup_exe(&split_command(&expanded).0, find_program) };
    let exe_exists = !exe.is_empty() && std::path::Path::new(&exe).exists();
    StartupItem { name, command, location, scope, once, enabled, exe, exe_exists }
}

/// Everything the Startup tab shows, read once off the UI thread.
pub struct StartupSnap {
    pub items: Vec<StartupItem>,
    pub errors: Vec<String>,
    pub at: String,
}

#[cfg(windows)]
mod startreg {
    type Hkey = isize;
    pub const HKCU: Hkey = 0x8000_0001u32 as i32 as isize;
    pub const HKLM: Hkey = 0x8000_0002u32 as i32 as isize;
    /// KEY_READ | KEY_WOW64_64KEY: read-only, the 64-bit view.
    const KEY_READ64: u32 = 0x2_0019 | 0x0100;
    const ERROR_SUCCESS: i32 = 0;
    const ERROR_FILE_NOT_FOUND: i32 = 2;
    const ERROR_MORE_DATA: i32 = 234;
    const ERROR_NO_MORE_ITEMS: i32 = 259;

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegOpenKeyExW(key: Hkey, sub: *const u16, options: u32, sam: u32, out: *mut Hkey) -> i32;
        fn RegEnumValueW(key: Hkey, index: u32, name: *mut u16, name_len: *mut u32, reserved: *mut u32, ty: *mut u32, data: *mut u8, data_len: *mut u32) -> i32;
        fn RegCloseKey(key: Hkey) -> i32;
    }

    /// Every value of `root\sub` as (name, type, data); a missing key is empty.
    pub fn values(root: Hkey, sub: &str) -> Result<Vec<(String, u32, Vec<u8>)>, String> {
        let wide: Vec<u16> = sub.encode_utf16().chain(Some(0)).collect();
        let mut key: Hkey = 0;
        // SAFETY: `wide` is NUL-terminated and `key` is a valid out pointer.
        let rc = unsafe { RegOpenKeyExW(root, wide.as_ptr(), 0, KEY_READ64, &mut key) };
        if rc == ERROR_FILE_NOT_FOUND {
            return Ok(Vec::new());
        }
        if rc != ERROR_SUCCESS {
            return Err(std::io::Error::from_raw_os_error(rc).to_string());
        }
        let mut out = Vec::new();
        let mut name = vec![0u16; 16_384];
        let mut data = vec![0u8; 16 * 1024];
        let mut index = 0u32;
        let result = loop {
            let mut name_len = name.len() as u32;
            let mut data_len = data.len() as u32;
            let mut ty = 0u32;
            // SAFETY: the buffers are as long as the lengths passed; the key is open.
            let rc = unsafe { RegEnumValueW(key, index, name.as_mut_ptr(), &mut name_len, std::ptr::null_mut(), &mut ty, data.as_mut_ptr(), &mut data_len) };
            match rc {
                ERROR_SUCCESS => {}
                ERROR_NO_MORE_ITEMS => break Ok(out),
                ERROR_MORE_DATA if data.len() < 4 * 1024 * 1024 => {
                    data.resize(data.len() * 4, 0);
                    continue;
                }
                rc => break Err(std::io::Error::from_raw_os_error(rc).to_string()),
            }
            index += 1;
            out.push((String::from_utf16_lossy(&name[..name_len as usize]), ty, data[..data_len as usize].to_vec()));
        };
        // SAFETY: `key` was opened above.
        unsafe { RegCloseKey(key) };
        result
    }

    /// A REG_SZ / REG_EXPAND_SZ value's text.
    pub fn text(data: &[u8]) -> String {
        let units: Vec<u16> = data.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
        String::from_utf16_lossy(&units[..end])
    }
}

/// Reads the Run / RunOnce keys, the two Startup folders and their StartupApproved state.
fn read_startup() -> StartupSnap {
    if demo::on() {
        return demo::startup();
    }
    let at = chrono::Local::now().format("%H:%M:%S").to_string();
    #[cfg(windows)]
    {
        use startreg::{text, values, HKCU, HKLM};
        const REG_SZ: u32 = 1;
        const REG_EXPAND_SZ: u32 = 2;
        const CV: &str = r"Software\Microsoft\Windows\CurrentVersion";
        const CV32: &str = r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion";
        let mut items = Vec::new();
        let mut errors = Vec::new();
        // StartupApproved: value name (lower case) → enabled.
        let approved = |root: isize, sub: &str, errors: &mut Vec<String>| -> HashMap<String, bool> {
            match values(root, &format!(r"{CV}\Explorer\StartupApproved\{sub}")) {
                Ok(v) => v.into_iter().map(|(n, _, d)| (n.to_lowercase(), approved_enabled(&d))).collect(),
                Err(e) => {
                    errors.push(format!("StartupApproved\\{sub}: {e}"));
                    HashMap::new()
                }
            }
        };
        let keys: [(isize, &str, &str, StartScope, bool, Option<&str>); 5] = [
            (HKCU, CV, r"HKCU\…\CurrentVersion\Run", StartScope::User, false, Some("Run")),
            (HKLM, CV, r"HKLM\…\CurrentVersion\Run", StartScope::Machine, false, Some("Run")),
            (HKLM, CV32, r"HKLM\…\WOW6432Node\…\Run", StartScope::Machine, false, Some("Run32")),
            (HKCU, CV, r"HKCU\…\CurrentVersion\RunOnce", StartScope::User, true, None),
            (HKLM, CV, r"HKLM\…\CurrentVersion\RunOnce", StartScope::Machine, true, None),
        ];
        for (root, base, label, scope, once, appr) in keys {
            let sub = format!(r"{base}\{}", if once { "RunOnce" } else { "Run" });
            let state = appr.map(|a| approved(root, a, &mut errors)).unwrap_or_default();
            match values(root, &sub) {
                Ok(vals) => {
                    for (name, ty, data) in vals {
                        if ty != REG_SZ && ty != REG_EXPAND_SZ {
                            continue;
                        }
                        let enabled = state.get(&name.to_lowercase()).copied().unwrap_or(true);
                        items.push(startup_item(name, text(&data), label.to_string(), scope, once, enabled, false));
                    }
                }
                Err(e) => errors.push(format!("{label}: {e}")),
            }
        }
        let folders = [
            (std::env::var("APPDATA").ok(), StartScope::User, HKCU),
            (std::env::var("ProgramData").ok(), StartScope::Machine, HKLM),
        ];
        for (base, scope, root) in folders {
            let Some(base) = base else { continue };
            let dir = std::path::Path::new(&base).join(r"Microsoft\Windows\Start Menu\Programs\Startup");
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            let state = approved(root, "StartupFolder", &mut errors);
            for e in rd.flatten() {
                let file = e.file_name().to_string_lossy().into_owned();
                if file.eq_ignore_ascii_case("desktop.ini") || e.file_type().is_ok_and(|t| t.is_dir()) {
                    continue;
                }
                let name = std::path::Path::new(&file).file_stem().map_or_else(|| file.clone(), |s| s.to_string_lossy().into_owned());
                let enabled = state.get(&file.to_lowercase()).copied().unwrap_or(true);
                items.push(startup_item(name, e.path().display().to_string(), dir.display().to_string(), scope, false, enabled, true));
            }
        }
        items.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.location.cmp(&b.location)));
        StartupSnap { items, errors, at }
    }
    #[cfg(not(windows))]
    {
        StartupSnap { items: Vec::new(), errors: vec![t("Trình giám sát hệ thống chỉ hỗ trợ Windows.").to_string()], at }
    }
}

// ---------- Win32 sampling ----------

#[cfg(windows)]
mod sys {
    use super::*;
    use windows::core::{HSTRING, PWSTR};
    use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
    use windows::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, GetExtendedUdpTable, GetIfTable, MIB_IFROW, MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID, MIB_UDP6ROW_OWNER_PID, MIB_UDPROW_OWNER_PID, TCP_TABLE_OWNER_PID_ALL, UDP_TABLE_OWNER_PID,
    };
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW};
    use windows::Win32::System::Diagnostics::Debug::{SetThreadErrorMode, SEM_FAILCRITICALERRORS, SEM_NOOPENFILEERRORBOX};
    use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
    use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::SystemInformation::{GetTickCount64, GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows::Win32::System::Threading::{
        GetProcessTimes, GetSystemTimes, OpenProcess, QueryFullProcessImageNameW, TerminateProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, PROCESS_VM_READ,
    };

    const AF_INET: u32 = 2;
    const AF_INET6: u32 = 23;
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
    const ERROR_NOT_SUPPORTED: u32 = 50;

    fn ft(f: FILETIME) -> u64 {
        (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64
    }

    struct Handle(HANDLE);
    impl Drop for Handle {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    /// (created, kernel + user) of an open process.
    fn times(h: HANDLE) -> Option<(u64, u64)> {
        let (mut c, mut e, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        unsafe { GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u) }.ok()?;
        Some((ft(c), ft(k) + ft(u)))
    }

    fn image_path(h: HANDLE) -> String {
        let mut buf = vec![0u16; 1024];
        let mut n = buf.len() as u32;
        match unsafe { QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n) } {
            Ok(()) => String::from_utf16_lossy(&buf[..n as usize]),
            Err(_) => String::new(),
        }
    }

    fn wide_str(w: &[u16]) -> String {
        let end = w.iter().position(|c| *c == 0).unwrap_or(w.len());
        String::from_utf16_lossy(&w[..end])
    }

    /// NtQuerySystemInformation.
    type NtQsi = unsafe extern "system" fn(u32, *mut core::ffi::c_void, u32, *mut u32) -> i32;
    const SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION: u32 = 8;
    /// SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION (kernel time includes idle time).
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct CoreTimes {
        idle: i64,
        kernel: i64,
        user: i64,
        dpc: i64,
        interrupt: i64,
        count: u32,
    }

    /// DISK_PERFORMANCE.
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct DiskPerf {
        bytes_read: i64,
        bytes_written: i64,
        read_time: i64,
        write_time: i64,
        idle_time: i64,
        read_count: u32,
        write_count: u32,
        queue_depth: u32,
        split_count: u32,
        query_time: i64,
        device_number: u32,
        manager: [u16; 8],
    }
    const IOCTL_DISK_PERFORMANCE: u32 = 0x0007_0020;
    const FILE_SHARE_READ_WRITE: u32 = 3;
    const OPEN_EXISTING: u32 = 3;

    mod k32 {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            pub fn CreateFileW(name: *const u16, access: u32, share: u32, sa: *const core::ffi::c_void, disposition: u32, flags: u32, template: isize) -> isize;
            pub fn DeviceIoControl(h: isize, code: u32, inb: *const core::ffi::c_void, insz: u32, outb: *mut core::ffi::c_void, outsz: u32, ret: *mut u32, ov: *mut core::ffi::c_void) -> i32;
        }
    }

    fn ntqsi() -> Option<NtQsi> {
        unsafe {
            let m = GetModuleHandleW(windows::core::w!("ntdll.dll")).ok()?;
            let f = GetProcAddress(m, windows::core::s!("NtQuerySystemInformation"))?;
            Some(std::mem::transmute::<unsafe extern "system" fn() -> isize, NtQsi>(f))
        }
    }

    /// Idle / kernel / user times of each logical processor (of the current processor group).
    fn core_times(f: NtQsi, cores: usize) -> Option<Vec<(u64, u64, u64)>> {
        let mut buf = vec![CoreTimes::default(); cores.clamp(1, 256)];
        let mut ret = 0u32;
        let size = (buf.len() * std::mem::size_of::<CoreTimes>()) as u32;
        let st = unsafe { f(SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION, buf.as_mut_ptr() as _, size, &mut ret) };
        if st < 0 {
            return None;
        }
        let n = (ret as usize / std::mem::size_of::<CoreTimes>()).min(buf.len());
        Some(buf[..n].iter().map(|c| (c.idle as u64, c.kernel as u64, c.user as u64)).collect())
    }

    /// (bytes read, bytes written) summed over the physical drives that answer, or None.
    fn disk_bytes() -> Option<(u64, u64)> {
        let (mut r, mut w, mut any) = (0u64, 0u64, false);
        let mut misses = 0;
        for i in 0..32 {
            let name: Vec<u16> = format!("\\\\.\\PhysicalDrive{i}").encode_utf16().chain(Some(0)).collect();
            // No access rights asked: enough for this query, and it cannot read or write data.
            let h = unsafe { k32::CreateFileW(name.as_ptr(), 0, FILE_SHARE_READ_WRITE, std::ptr::null(), OPEN_EXISTING, 0, 0) };
            if h == -1 || h == 0 {
                misses += 1;
                if misses >= 4 {
                    break;
                }
                continue;
            }
            misses = 0;
            let mut dp: DiskPerf = unsafe { std::mem::zeroed() };
            let mut ret = 0u32;
            let ok = unsafe { k32::DeviceIoControl(h, IOCTL_DISK_PERFORMANCE, std::ptr::null(), 0, &mut dp as *mut _ as _, std::mem::size_of::<DiskPerf>() as u32, &mut ret, std::ptr::null_mut()) };
            unsafe {
                let _ = CloseHandle(HANDLE(h as *mut core::ffi::c_void));
            }
            if ok != 0 {
                r += dp.bytes_read.max(0) as u64;
                w += dp.bytes_written.max(0) as u64;
                any = true;
            }
        }
        any.then_some((r, w))
    }

    fn if_samples() -> Option<Vec<IfSample>> {
        let b = table(|p, s| unsafe { GetIfTable(Some(p as _), s, false) }).ok()?;
        Some(
            rows::<MIB_IFROW>(&b)
                .into_iter()
                .filter(|r| r.dwType != 24)
                .map(|r| IfSample { index: r.dwIndex, mac: r.bPhysAddr[..(r.dwPhysAddrLen as usize).min(8)].to_vec(), rx: r.dwInOctets, tx: r.dwOutOctets })
                .collect(),
        )
    }

    pub struct Sampler {
        cores: usize,
        prev_sys: Option<(u64, u64, u64)>,
        prev_cpu: HashMap<(u32, u64), u64>,
        paths: HashMap<(u32, u64), String>,
        last: Option<Instant>,
        tick: u64,
        disks: Vec<Disk>,
        cpu_hist: Vec<f32>,
        mem_hist: Vec<f32>,
        qsi: Option<NtQsi>,
        prev_cores: Vec<(u64, u64, u64)>,
        io_at: Option<Instant>,
        prev_if: Option<HashMap<u32, (u32, u32)>>,
        prev_disk: Option<(u64, u64)>,
        net: Option<Rates>,
        disk_io: Option<Rates>,
    }

    impl Sampler {
        pub fn new() -> Self {
            // No "There is no disk in the drive" boxes from an empty card reader.
            unsafe {
                let _ = SetThreadErrorMode(SEM_FAILCRITICALERRORS | SEM_NOOPENFILEERRORBOX, None);
            }
            Sampler {
                cores: std::thread::available_parallelism().map_or(1, |n| n.get()),
                prev_sys: None,
                prev_cpu: HashMap::new(),
                paths: HashMap::new(),
                last: None,
                tick: 0,
                disks: Vec::new(),
                cpu_hist: Vec::new(),
                mem_hist: Vec::new(),
                qsi: ntqsi(),
                prev_cores: Vec::new(),
                io_at: None,
                prev_if: None,
                prev_disk: None,
                net: None,
                disk_io: None,
            }
        }

        /// Per-core CPU, network and disk throughput since the previous sample.
        fn rates(&mut self, s: &mut Snap) {
            if let Some(cur) = self.qsi.and_then(|f| core_times(f, self.cores)) {
                if self.prev_cores.len() == cur.len() {
                    s.core_cpu = self.prev_cores.iter().zip(&cur).map(|(a, b)| sys_cpu_pct(*a, *b)).collect();
                }
                self.prev_cores = cur;
            }
            let now = Instant::now();
            let secs = self.io_at.map_or(0.0, |t| (now - t).as_secs_f64());
            self.io_at = Some(now);
            match if_samples() {
                Some(rows) => {
                    if let Some(prev) = &self.prev_if {
                        let (rx, tx) = if_delta(prev, &rows);
                        self.net.get_or_insert_with(Rates::default).push(per_sec(rx, secs), per_sec(tx, secs));
                    }
                    self.prev_if = Some(rows.iter().map(|r| (r.index, (r.rx, r.tx))).collect());
                }
                None => self.prev_if = None,
            }
            match disk_bytes() {
                Some(cur) => {
                    if let Some(prev) = self.prev_disk {
                        let (r, w) = (cur.0.saturating_sub(prev.0), cur.1.saturating_sub(prev.1));
                        self.disk_io.get_or_insert_with(Rates::default).push(per_sec(r, secs), per_sec(w, secs));
                    }
                    self.prev_disk = Some(cur);
                }
                None => self.prev_disk = None,
            }
            s.net = self.net.clone();
            s.disk_io = self.disk_io.clone();
        }

        pub fn sample(&mut self) -> Snap {
            let mut s = Snap { cores: self.cores, ..Default::default() };
            let now = Instant::now();
            let wall = self.last.map_or(0, |l| (now - l).as_nanos() as u64 / 100);
            self.last = Some(now);

            let (mut i, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
            if unsafe { GetSystemTimes(Some(&mut i as *mut _), Some(&mut k as *mut _), Some(&mut u as *mut _)) }.is_ok() {
                let cur = (ft(i), ft(k), ft(u));
                if let Some(prev) = self.prev_sys {
                    s.cpu = sys_cpu_pct(prev, cur);
                    push_hist(&mut self.cpu_hist, s.cpu);
                }
                self.prev_sys = Some(cur);
            }

            let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
            if unsafe { GlobalMemoryStatusEx(&mut m) }.is_ok() {
                s.mem_total = m.ullTotalPhys;
                s.mem_avail = m.ullAvailPhys;
                s.commit_total = m.ullTotalPageFile;
                s.commit_avail = m.ullAvailPageFile;
                push_hist(&mut self.mem_hist, pct(m.ullTotalPhys.saturating_sub(m.ullAvailPhys), m.ullTotalPhys));
            }
            s.uptime_ms = unsafe { GetTickCount64() };
            self.rates(&mut s);

            match self.processes(wall) {
                Ok(p) => s.procs = p,
                Err(e) => s.err = Some(e),
            }
            let names: HashMap<u32, &str> = s.procs.iter().map(|p| (p.pid, p.name.as_str())).collect();
            (s.ports, s.ports_err) = ports(&names);

            // Disks change slowly: every 5th sample (10 s).
            if self.tick % 5 == 0 {
                self.disks = disks();
            }
            self.tick += 1;
            s.disks = self.disks.clone();
            s.cpu_hist = self.cpu_hist.clone();
            s.mem_hist = self.mem_hist.clone();
            s
        }

        fn processes(&mut self, wall: u64) -> Result<Vec<Proc>, String> {
            let snap = Handle(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.map_err(|e| e.message())?);
            let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            let mut out = Vec::with_capacity(400);
            let mut next_cpu = HashMap::with_capacity(400);
            let mut ok = unsafe { Process32FirstW(snap.0, &mut e) }.is_ok();
            while ok {
                let pid = e.th32ProcessID;
                let mut p = Proc { pid, ppid: e.th32ParentProcessID, name: wide_str(&e.szExeFile), threads: e.cntThreads, ..Default::default() };
                if pid != 0 {
                    let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, false, pid) }.or_else(|_| unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) });
                    if let Ok(h) = h {
                        let h = Handle(h);
                        if let Some((created, used)) = times(h.0) {
                            p.created = created;
                            if let Some(prev) = self.prev_cpu.get(&(pid, created)) {
                                p.cpu = proc_cpu_pct(*prev, used, wall, self.cores);
                            }
                            next_cpu.insert((pid, created), used);
                        }
                        let mut mc = PROCESS_MEMORY_COUNTERS { cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32, ..Default::default() };
                        if unsafe { K32GetProcessMemoryInfo(h.0, &mut mc, mc.cb) }.as_bool() {
                            p.mem = mc.WorkingSetSize as u64;
                        }
                        p.path = self.paths.entry((pid, p.created)).or_insert_with(|| image_path(h.0)).clone();
                    }
                }
                out.push(p);
                ok = unsafe { Process32NextW(snap.0, &mut e) }.is_ok();
            }
            self.paths.retain(|k, _| next_cpu.contains_key(k));
            self.prev_cpu = next_cpu;
            Ok(out)
        }
    }

    /// One IP Helper table in a u32-aligned buffer, grown until it fits; else the error code.
    fn table(f: impl Fn(*mut core::ffi::c_void, *mut u32) -> u32) -> Result<Vec<u32>, u32> {
        let mut size = 4096u32;
        for _ in 0..5 {
            let mut buf = vec![0u32; size as usize / 4 + 1];
            let mut sz = (buf.len() * 4) as u32;
            match f(buf.as_mut_ptr() as _, &mut sz) {
                0 => return Ok(buf),
                ERROR_INSUFFICIENT_BUFFER => size = sz + 4096,
                e => return Err(e),
            }
        }
        Err(ERROR_INSUFFICIENT_BUFFER)
    }

    /// The rows after a table's dwNumEntries.
    fn rows<T: Copy>(buf: &[u32]) -> Vec<T> {
        let n = buf.first().copied().unwrap_or(0) as usize;
        let room = (buf.len().saturating_sub(1) * 4) / std::mem::size_of::<T>().max(1);
        let ptr = buf[1..].as_ptr() as *const T;
        (0..n.min(room)).map(|i| unsafe { std::ptr::read_unaligned(ptr.add(i)) }).collect()
    }

    /// Every socket, and what could not be read: a missing table must not look like free ports.
    fn ports(names: &HashMap<u32, &str>) -> (Vec<Port>, Option<String>) {
        let name = |pid: u32| names.get(&pid).map_or_else(String::new, |s| s.to_string());
        let mut out = Vec::new();
        let mut errs: Vec<String> = Vec::new();
        let mut read = |what: &str, v6: bool, r: Result<Vec<u32>, u32>| match r {
            Ok(b) => Some(b),
            // A PC without IPv6 has no such table.
            Err(ERROR_NOT_SUPPORTED) if v6 => None,
            Err(e) => {
                errs.push(format!("{what}: {}", std::io::Error::from_raw_os_error(e as i32)));
                None
            }
        };
        if let Some(b) = read("TCP", false, table(|p, s| unsafe { GetExtendedTcpTable(Some(p), s, false, AF_INET, TCP_TABLE_OWNER_PID_ALL, 0) })) {
            for r in rows::<MIB_TCPROW_OWNER_PID>(&b) {
                let listen = r.dwState == TCP_LISTEN;
                out.push(Port {
                    proto: Proto::Tcp,
                    v6: false,
                    addr: ipv4_from_dword(r.dwLocalAddr).to_string(),
                    port: port_from_dword(r.dwLocalPort),
                    remote: (!listen).then(|| (ipv4_from_dword(r.dwRemoteAddr).to_string(), port_from_dword(r.dwRemotePort))),
                    state: r.dwState,
                    pid: r.dwOwningPid,
                    name: name(r.dwOwningPid),
                });
            }
        }
        if let Some(b) = read("TCPv6", true, table(|p, s| unsafe { GetExtendedTcpTable(Some(p), s, false, AF_INET6, TCP_TABLE_OWNER_PID_ALL, 0) })) {
            for r in rows::<MIB_TCP6ROW_OWNER_PID>(&b) {
                let listen = r.dwState == TCP_LISTEN;
                out.push(Port {
                    proto: Proto::Tcp,
                    v6: true,
                    addr: std::net::Ipv6Addr::from(r.ucLocalAddr).to_string(),
                    port: port_from_dword(r.dwLocalPort),
                    remote: (!listen).then(|| (std::net::Ipv6Addr::from(r.ucRemoteAddr).to_string(), port_from_dword(r.dwRemotePort))),
                    state: r.dwState,
                    pid: r.dwOwningPid,
                    name: name(r.dwOwningPid),
                });
            }
        }
        if let Some(b) = read("UDP", false, table(|p, s| unsafe { GetExtendedUdpTable(Some(p), s, false, AF_INET, UDP_TABLE_OWNER_PID, 0) })) {
            for r in rows::<MIB_UDPROW_OWNER_PID>(&b) {
                out.push(Port { proto: Proto::Udp, v6: false, addr: ipv4_from_dword(r.dwLocalAddr).to_string(), port: port_from_dword(r.dwLocalPort), remote: None, state: 0, pid: r.dwOwningPid, name: name(r.dwOwningPid) });
            }
        }
        if let Some(b) = read("UDPv6", true, table(|p, s| unsafe { GetExtendedUdpTable(Some(p), s, false, AF_INET6, UDP_TABLE_OWNER_PID, 0) })) {
            for r in rows::<MIB_UDP6ROW_OWNER_PID>(&b) {
                out.push(Port {
                    proto: Proto::Udp,
                    v6: true,
                    addr: std::net::Ipv6Addr::from(r.ucLocalAddr).to_string(),
                    port: port_from_dword(r.dwLocalPort),
                    remote: None,
                    state: 0,
                    pid: r.dwOwningPid,
                    name: name(r.dwOwningPid),
                });
            }
        }
        (out, (!errs.is_empty()).then(|| errs.join("; ")))
    }

    /// Fixed, removable and RAM disks. Network drives are left out: a disconnected one can block
    /// GetDiskFreeSpaceExW for many seconds.
    fn disks() -> Vec<Disk> {
        let mask = unsafe { GetLogicalDrives() };
        let mut out = Vec::new();
        for i in 0..26u32 {
            if mask & (1 << i) == 0 {
                continue;
            }
            let root = format!("{}:\\", (b'A' + i as u8) as char);
            let h = HSTRING::from(root.as_str());
            let kind = unsafe { GetDriveTypeW(&h) };
            if !matches!(kind, 2 | 3 | 6) {
                continue;
            }
            let (mut free, mut total) = (0u64, 0u64);
            if unsafe { GetDiskFreeSpaceExW(&h, Some(&mut free as *mut u64), Some(&mut total as *mut u64), None) }.is_err() || total == 0 {
                continue;
            }
            let (mut label, mut fs) = ([0u16; 261], [0u16; 64]);
            let _ = unsafe { GetVolumeInformationW(&h, Some(&mut label), None, None, None, Some(&mut fs)) };
            out.push(Disk { root, label: wide_str(&label), fs: wide_str(&fs), removable: kind == 2, total, free });
        }
        out
    }

    fn err_text(e: &windows::core::Error) -> String {
        match e.code().0 as u32 {
            0x8007_0005 => t("Không đủ quyền: tiến trình này chạy với quyền cao hơn (thử chạy DevSuite bằng quyền Administrator).").to_string(),
            0x8007_0057 => t("Tiến trình không còn chạy.").to_string(),
            _ => e.message(),
        }
    }

    /// Ends `pid`, after checking it is still the process created at `created` (PIDs are reused),
    /// or, when that time is unknown (0), still a process of the program `name`. The open handle
    /// keeps the PID from being reused between the check and the end.
    pub fn kill(pid: u32, created: u64, name: &str) -> Result<(), String> {
        let h = Handle(unsafe { OpenProcess(PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.map_err(|e| err_text(&e))?);
        let path = image_path(h.0);
        if created == 0 && path.is_empty() {
            return Err(t("Không kiểm tra được đây có còn là tiến trình đã chọn hay không, nên không dừng.").to_string());
        }
        if !still_same(created, name, times(h.0).map(|t| t.0), &path) {
            return Err(t("Tiến trình đã thoát; PID này nay thuộc một tiến trình khác.").to_string());
        }
        unsafe { TerminateProcess(h.0, 1) }.map_err(|e| err_text(&e))
    }
}

#[cfg(not(windows))]
mod sys {
    use super::*;
    pub struct Sampler;
    impl Sampler {
        pub fn new() -> Self {
            Sampler
        }
        pub fn sample(&mut self) -> Snap {
            Snap { err: Some(t("Trình giám sát hệ thống chỉ hỗ trợ Windows.").to_string()), ..Default::default() }
        }
    }
    pub fn kill(_pid: u32, _created: u64, _name: &str) -> Result<(), String> {
        Err(t("Trình giám sát hệ thống chỉ hỗ trợ Windows.").to_string())
    }
}

// ---------- made-up numbers for screenshots ----------

/// `DEVSUITE_NATIVE_SYSMON_DEMO=<state>`, honoured only together with DEVSUITE_NATIVE_SHOT, fills
/// the page with a made-up machine. While it is on nothing is read from this PC (no process,
/// socket, disk or registry key) and no process can be ended.
mod demo {
    use super::*;
    use std::sync::OnceLock;

    pub fn state() -> Option<&'static str> {
        static STATE: OnceLock<Option<String>> = OnceLock::new();
        STATE
            .get_or_init(|| {
                std::env::var_os("DEVSUITE_NATIVE_SHOT")?;
                std::env::var("DEVSUITE_NATIVE_SYSMON_DEMO").ok()
            })
            .as_deref()
    }

    pub fn on() -> bool {
        state().is_some()
    }

    /// One snapshot for the whole run, so a process keeps its creation time.
    pub fn snap() -> Arc<Snap> {
        static SNAP: OnceLock<Arc<Snap>> = OnceLock::new();
        SNAP.get_or_init(|| Arc::new(build(filetime_now()))).clone()
    }

    /// (pid, parent, name, folder, threads, CPU %, MB, minutes since it started)
    type Row = (u32, u32, &'static str, &'static str, u32, f32, u64, u64);

    const PROCS: &[Row] = &[
        (0, 0, "System Idle Process", "", 16, 0.0, 0, 4000),
        (4, 0, "System", "", 212, 0.4, 1, 4000),
        (812, 4, "services.exe", r"C:\Windows\System32", 9, 0.0, 11, 4000),
        (1204, 812, "svchost.exe", r"C:\Windows\System32", 22, 0.1, 38, 4000),
        (1388, 812, "svchost.exe", r"C:\Windows\System32", 14, 0.0, 24, 4000),
        (2960, 812, "postgres.exe", r"C:\Program Files\PostgreSQL\17\bin", 6, 0.3, 96, 3100),
        (3012, 2960, "postgres.exe", r"C:\Program Files\PostgreSQL\17\bin", 4, 0.0, 21, 3100),
        (4100, 1, "explorer.exe", r"C:\Windows", 88, 0.6, 214, 3990),
        (5120, 4100, "chrome.exe", r"C:\Program Files\Google\Chrome\Application", 41, 2.1, 388, 610),
        (5204, 5120, "chrome.exe", r"C:\Program Files\Google\Chrome\Application", 19, 17.4, 742, 610),
        (5288, 5120, "chrome.exe", r"C:\Program Files\Google\Chrome\Application", 17, 0.2, 265, 95),
        (5316, 5120, "chrome.exe", r"C:\Program Files\Google\Chrome\Application", 16, 0.0, 131, 40),
        (6400, 4100, "Code.exe", r"C:\Users\demo\AppData\Local\Programs\Microsoft VS Code", 36, 1.3, 312, 480),
        (6512, 6400, "Code.exe", r"C:\Users\demo\AppData\Local\Programs\Microsoft VS Code", 23, 0.8, 655, 480),
        (7040, 6512, "pwsh.exe", r"C:\Program Files\PowerShell\7", 27, 0.0, 88, 300),
        (7312, 7040, "node.exe", r"C:\Program Files\nodejs", 12, 52.8, 431, 55),
        (7388, 7312, "node.exe", r"C:\Program Files\nodejs", 11, 0.1, 97, 55),
        (8080, 4100, "a-program-with-a-very-long-executable-name-for-narrow-windows.exe", r"D:\Tools\A folder with a long name\bin", 5, 0.0, 33, 12),
        (8844, 4100, "python.exe", r"C:\Python312", 3, 0.0, 58, 7),
        (9900, 4100, "OneDrive.exe", r"C:\Program Files\Microsoft OneDrive", 30, 0.0, 121, 3980),
    ];

    /// (TCP, IPv6, address, port, remote end, state, pid)
    type Sock = (bool, bool, &'static str, u16, Option<(&'static str, u16)>, u32, u32);

    const SOCKS: &[Sock] = &[
        (true, false, "0.0.0.0", 135, None, 2, 1204),
        (true, true, "::", 135, None, 2, 1204),
        (true, false, "0.0.0.0", 445, None, 2, 4),
        (true, false, "127.0.0.1", 3000, None, 2, 7312),
        (true, true, "::1", 3000, None, 2, 7312),
        (true, false, "127.0.0.1", 5432, None, 2, 2960),
        (true, true, "::1", 5432, None, 2, 2960),
        (true, false, "192.168.1.24", 8000, None, 2, 8844),
        (true, false, "0.0.0.0", 9229, None, 2, 7388),
        (true, false, "127.0.0.1", 3000, Some(("127.0.0.1", 52144)), 5, 7312),
        (true, false, "192.168.1.24", 52201, Some(("203.0.113.40", 443)), 5, 5204),
        (true, false, "192.168.1.24", 52207, Some(("198.51.100.7", 443)), 8, 5204),
        (true, true, "2001:db8:1::24", 52310, Some(("2001:db8:85a3::8a2e:370:7334", 443)), 5, 5120),
        (true, false, "192.168.1.24", 52330, Some(("203.0.113.9", 443)), 11, 0),
        (false, false, "0.0.0.0", 5353, None, 0, 5120),
        (false, true, "::", 5353, None, 0, 5120),
        (false, false, "192.168.1.24", 137, None, 0, 4),
    ];

    /// A smooth made-up history between `low` and `high`.
    fn wave(low: f32, high: f32, turns: f32) -> Vec<f32> {
        (0..HIST).map(|i| low + (high - low) * (0.5 + 0.5 * (i as f32 / HIST as f32 * turns * std::f32::consts::TAU).sin())).collect()
    }

    pub fn build(now: u64) -> Snap {
        const MB: u64 = 1 << 20;
        const GB: u64 = 1 << 30;
        // 100 ns units, as FILETIME.
        const MINUTE: u64 = 600_000_000;
        let procs: Vec<Proc> = PROCS
            .iter()
            .map(|&(pid, ppid, name, dir, threads, cpu, mb, age)| Proc { pid, ppid, name: name.to_string(), path: if dir.is_empty() { String::new() } else { format!("{dir}\\{name}") }, threads, cpu, mem: mb * MB, created: now.saturating_sub(age * MINUTE) })
            .collect();
        let ports = SOCKS
            .iter()
            .map(|&(tcp, v6, addr, port, remote, state, pid)| Port {
                proto: if tcp { Proto::Tcp } else { Proto::Udp },
                v6,
                addr: addr.to_string(),
                port,
                remote: remote.map(|(a, n)| (a.to_string(), n)),
                state,
                pid,
                // A socket whose process is gone has no name.
                name: PROCS.iter().find(|x| x.0 == pid && pid != 0).map(|x| x.2.to_string()).unwrap_or_default(),
            })
            .collect();
        let disk = |root: &str, label: &str, fs: &str, removable: bool, total: u64, free: u64| Disk { root: root.to_string(), label: label.to_string(), fs: fs.to_string(), removable, total: total * GB, free: free * GB };
        Snap {
            cpu: 78.0,
            cores: 16,
            cpu_hist: wave(12.0, 84.0, 3.0),
            core_cpu: (0..16).map(|i| ((i * 37 + 11) % 101) as f32).collect(),
            net: Some(Rates { a: wave(20_000.0, 6_400_000.0, 2.0), b: wave(4_000.0, 900_000.0, 4.0) }),
            disk_io: Some(Rates { a: wave(0.0, 48_000_000.0, 1.5), b: wave(100_000.0, 21_000_000.0, 2.5) }),
            mem_total: 32 * GB,
            mem_avail: 9 * GB,
            mem_hist: wave(61.0, 72.0, 1.0),
            commit_total: 48 * GB,
            commit_avail: 14 * GB,
            uptime_ms: 4000 * 60_000,
            procs,
            ports,
            disks: vec![disk("C:\\", "Windows", "NTFS", false, 476, 31), disk("D:\\", "A data disk with a long label", "NTFS", false, 1863, 402), disk("E:\\", "", "exFAT", true, 58, 44)],
            took_ms: 14,
            err: None,
            ports_err: None,
        }
    }

    pub fn startup() -> StartupSnap {
        let item = |name: &str, command: &str, exe: &str, location: &str, scope: StartScope, once: bool, enabled: bool, exe_exists: bool| StartupItem { name: name.to_string(), command: command.to_string(), location: location.to_string(), scope, once, enabled, exe: exe.to_string(), exe_exists };
        let (run_u, run_m) = (r"HKCU\…\CurrentVersion\Run", r"HKLM\…\CurrentVersion\Run");
        StartupSnap {
            items: vec![
                item("Chrome helper", r#""C:\Program Files\Google\Chrome\Application\chrome.exe" --no-startup-window"#, r"C:\Program Files\Google\Chrome\Application\chrome.exe", run_u, StartScope::User, false, true, true),
                item("Cleanup after update", r"C:\Windows\System32\cmd.exe /c del C:\Temp\old.tmp", r"C:\Windows\System32\cmd.exe", r"HKCU\…\CurrentVersion\RunOnce", StartScope::User, true, true, true),
                item("Old tray tool", r"C:\OldTools\tray.exe -silent", r"C:\OldTools\tray.exe", run_m, StartScope::Machine, false, true, false),
                item("OneDrive", r#""C:\Program Files\Microsoft OneDrive\OneDrive.exe" /background"#, r"C:\Program Files\Microsoft OneDrive\OneDrive.exe", run_u, StartScope::User, false, false, true),
                item("Python notes server", r"C:\Users\demo\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Startup\notes.lnk", r"C:\Users\demo\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Startup\notes.lnk", r"C:\Users\demo\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Startup", StartScope::User, false, true, true),
            ],
            errors: Vec::new(),
            at: "09:41:00".to_string(),
        }
    }
}

// ---------- worker ----------

struct Shared {
    snap: Mutex<Option<Arc<Snap>>>,
    seen: Mutex<Instant>,
    force: AtomicBool,
    paused: AtomicBool,
    /// The DevSuite window has the keyboard focus; when it has not, samples are further apart.
    focused: AtomicBool,
    stop: AtomicBool,
    /// Cleared when the worker thread has ended (page hidden for IDLE_EXIT, or dropped).
    alive: AtomicBool,
    /// The worker, to wake it from its idle sleep when the page shows again.
    thread: Mutex<Option<std::thread::Thread>>,
}

impl Shared {
    fn wake(&self) {
        if let Ok(g) = self.thread.lock() {
            if let Some(t) = g.as_ref() {
                t.unpark();
            }
        }
    }
}

/// The worker thread ends once the page has not been drawn for this long; it is started again
/// (keeping the last numbers on screen) when the page shows.
const IDLE_EXIT: Duration = Duration::from_secs(30);

fn start(ctx: &egui::Context, last: Option<Arc<Snap>>) -> Arc<Shared> {
    // A demo run shows its made-up numbers and starts no worker: nothing is sampled.
    let last = if demo::on() { Some(demo::snap()) } else { last };
    let sh = Arc::new(Shared { snap: Mutex::new(last), seen: Mutex::new(Instant::now()), force: AtomicBool::new(false), paused: AtomicBool::new(false), focused: AtomicBool::new(true), stop: AtomicBool::new(false), alive: AtomicBool::new(true), thread: Mutex::new(None) });
    if demo::on() {
        return sh;
    }
    let (s2, ctx) = (sh.clone(), ctx.clone());
    match std::thread::Builder::new().name("tb-sysmon".into()).spawn(move || worker(s2, ctx)) {
        Ok(h) => {
            if let Ok(mut g) = sh.thread.lock() {
                *g = Some(h.thread().clone());
            }
        }
        Err(_) => sh.alive.store(false, Ordering::Relaxed),
    }
    sh
}

/// How long to wait after sample `n` (0-based count of samples taken): the first two 0.5 s apart,
/// then TICK, or TICK_BG while another window has the focus.
pub fn sample_every(n: u32, focused: bool) -> Duration {
    if n < 2 {
        Duration::from_millis(500)
    } else if focused {
        TICK
    } else {
        TICK_BG
    }
}

/// Samples every TICK while the page is drawn (the first two 0.5 s apart, so per-process CPU
/// shows at once); idles when the page is hidden or paused; ends when the page is dropped.
fn worker(sh: Arc<Shared>, ctx: egui::Context) {
    let mut sampler = sys::Sampler::new();
    let mut last: Option<Instant> = None;
    let mut n = 0u32;
    while !sh.stop.load(Ordering::Relaxed) {
        let hidden_for = sh.seen.lock().map(|s| s.elapsed()).unwrap_or(IDLE_EXIT);
        if hidden_for >= IDLE_EXIT {
            break;
        }
        let visible = hidden_for < SEEN;
        let every = sample_every(n, sh.focused.load(Ordering::Relaxed));
        let due = last.is_none_or(|l| l.elapsed() >= every);
        let force = sh.force.swap(false, Ordering::Relaxed);
        if visible && (force || (due && !sh.paused.load(Ordering::Relaxed))) {
            let t0 = Instant::now();
            let mut s = sampler.sample();
            s.took_ms = t0.elapsed().as_millis() as u32;
            if let Ok(mut g) = sh.snap.lock() {
                *g = Some(Arc::new(s));
            }
            last = Some(Instant::now());
            n += 1;
            ctx.request_repaint();
        }
        if visible {
            std::thread::sleep(Duration::from_millis(100));
        } else {
            // Hidden: nothing is sampled. Sleep until the page is drawn again (the UI unparks
            // this thread), or until it is time to end.
            std::thread::park_timeout(IDLE_EXIT.saturating_sub(hidden_for).max(Duration::from_millis(50)));
        }
    }
    sh.alive.store(false, Ordering::Relaxed);
}

// ---------- page ----------

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
enum Tab {
    Overview,
    Procs,
    Ports,
    Startup,
}

/// What native-sysmon.json keeps: how the lists are sorted and shown.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    tab: Tab,
    psort: PSort,
    pdesc: bool,
    tree: bool,
    port_sort: PortSort,
    port_desc: bool,
}

impl Default for Saved {
    fn default() -> Self {
        Saved { tab: Tab::Overview, psort: PSort::Cpu, pdesc: true, tree: false, port_sort: PortSort::Port, port_desc: false }
    }
}

fn saved_path() -> std::path::PathBuf {
    devsuite_server::default_data_dir().join("native-sysmon.json")
}

fn parse_saved(text: &str) -> Saved {
    serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap_or_default()
}

fn load_saved() -> Saved {
    if demo::on() {
        return Saved::default();
    }
    std::fs::read_to_string(saved_path()).map(|t| parse_saved(&t)).unwrap_or_default()
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum PortView {
    Listen,
    All,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum ScopeFilter {
    All,
    User,
    Machine,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum ProtoFilter {
    Any,
    Tcp,
    Udp,
}

/// The End process dialog.
struct Confirm {
    pid: u32,
    name: String,
    path: String,
    created: u64,
    mem: u64,
    cpu: f32,
    ports: Vec<String>,
    refuse: Option<&'static str>,
    err: Option<String>,
}

pub struct State {
    tab: Tab,
    shared: Option<Arc<Shared>>,
    paused: bool,
    pfilter: String,
    psort: PSort,
    pdesc: bool,
    sel: Option<u32>,
    scroll_sel: bool,
    qport: String,
    port_sort: PortSort,
    port_desc: bool,
    port_view: PortView,
    proto: ProtoFilter,
    confirm: Option<Confirm>,
    focus_search: bool,
    /// Processes as a parent / child tree instead of a flat list.
    tree: bool,
    /// Tree nodes (PIDs) whose children are hidden.
    collapsed: HashSet<u32>,
    /// What was last written to (or read from) native-sysmon.json.
    saved: Saved,
    /// The Startup tab: read when first shown and on refresh.
    startup: Option<Arc<StartupSnap>>,
    startup_rx: Option<std::sync::mpsc::Receiver<StartupSnap>>,
    qstart: String,
    start_scope: ScopeFilter,
    start_sel: Option<usize>,
    /// What was right-clicked. egui ties an open menu to the row number, and a new sample puts
    /// another process in that row: the menus act on these, never on the row.
    menu_proc: Option<Proc>,
    /// The socket, and the process that owned it at that moment.
    menu_port: Option<(Port, Option<Proc>)>,
    menu_start: Option<StartupItem>,
}

impl Default for State {
    fn default() -> Self {
        let sv = load_saved();
        let mut st = State {
            tab: sv.tab,
            shared: None,
            paused: false,
            pfilter: String::new(),
            psort: sv.psort,
            pdesc: sv.pdesc,
            sel: None,
            scroll_sel: false,
            qport: String::new(),
            port_sort: sv.port_sort,
            port_desc: sv.port_desc,
            port_view: PortView::Listen,
            proto: ProtoFilter::Any,
            confirm: None,
            focus_search: false,
            tree: sv.tree,
            collapsed: HashSet::new(),
            saved: sv,
            startup: None,
            startup_rx: None,
            qstart: String::new(),
            start_scope: ScopeFilter::All,
            start_sel: None,
            menu_proc: None,
            menu_port: None,
            menu_start: None,
        };
        if let Some(name) = demo::state() {
            st.open_demo(name);
        }
        st
    }
}

impl Drop for State {
    fn drop(&mut self) {
        if let Some(s) = &self.shared {
            s.stop.store(true, Ordering::Relaxed);
            s.wake();
        }
    }
}

/// The space between cards.
const CARD_GAP: f32 = 10.0;

/// Cards in a row `avail` wide and the content width of each (12 px padding and a 1 px border at
/// both sides): three when they fit, else two, else one.
fn card_grid(avail: f32) -> (usize, f32) {
    let n = if avail >= 750.0 { 3 } else if avail >= 500.0 { 2 } else { 1 };
    (n, ((avail - CARD_GAP * (n - 1) as f32) / n as f32 - 26.0).max(60.0))
}

/// Draws `items` as cards, `grid.0` a row, those of a row equally tall.
/// The rows are built here: a Frame inside a wrapping row neither moves to the next line (the
/// network and disk cards were drawn past the right edge) nor stacks its own content (it inherits
/// the row's layout, so "45%" sat beside "CPU").
fn cards(ui: &mut egui::Ui, p: &Palette, id: &str, grid: (usize, f32), items: Vec<Box<dyn FnOnce(&mut egui::Ui) + '_>>) {
    let (n, w) = grid;
    let mut items = items.into_iter();
    for row in 0.. {
        let line: Vec<_> = items.by_ref().take(n.max(1)).collect();
        if line.is_empty() {
            break;
        }
        // The height of the tallest card, measured as the row is drawn and kept for the next frame.
        let hid = egui::Id::NULL.with(("sysmon-cards", id, row, n));
        let min = ui.data(|d| d.get_temp::<f32>(hid)).unwrap_or(0.0);
        let mut tallest = 0.0f32;
        if row > 0 {
            ui.add_space(CARD_GAP - ui.spacing().item_spacing.y);
        }
        ui.horizontal_top(|ui| {
            let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.x, CARD_GAP);
            for add in line {
                egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(12).show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        ui.set_width(w);
                        ui.set_min_height(min);
                        let top = ui.cursor().top();
                        add(ui);
                        tallest = tallest.max(ui.cursor().top() - top - ui.spacing().item_spacing.y);
                    });
                });
            }
        });
        if (tallest - min).abs() > 0.5 && !ui.is_sizing_pass() {
            ui.data_mut(|d| d.insert_temp(hid, tallest));
            ui.ctx().request_discard("sysmon cards measured their height");
        }
    }
}

fn load_color(p: &Palette, pct: f32) -> Color32 {
    if pct > 90.0 {
        kit::RED
    } else if pct > 75.0 {
        AMBER
    } else {
        p.accent
    }
}

/// `load_color` for text: the red and amber kept readable on the page background.
fn load_text(p: &Palette, pct: f32) -> Color32 {
    if pct > 90.0 {
        kit::bad_text(p)
    } else if pct > 75.0 {
        kit::warn_text(p)
    } else {
        p.accent
    }
}

/// The history as a line with a light fill, newest on the right, 0–100 % high.
fn sparkline(ui: &mut egui::Ui, p: &Palette, vals: &[f32], color: Color32) {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 4.0, p.bg2);
    let r = rect.shrink(1.0);
    let step = r.width() / (HIST - 1) as f32;
    let n = vals.len().min(HIST);
    let pts: Vec<egui::Pos2> = vals[vals.len() - n..].iter().enumerate().map(|(i, v)| egui::pos2(r.right() - (n - 1 - i) as f32 * step, r.bottom() - v.clamp(0.0, 100.0) / 100.0 * r.height())).collect();
    if pts.len() >= 2 {
        let fill = color.gamma_multiply(0.18);
        let mut mesh = egui::Mesh::default();
        for w in pts.windows(2) {
            let i = mesh.vertices.len() as u32;
            mesh.colored_vertex(w[0], fill);
            mesh.colored_vertex(w[1], fill);
            mesh.colored_vertex(egui::pos2(w[1].x, r.bottom()), fill);
            mesh.colored_vertex(egui::pos2(w[0].x, r.bottom()), fill);
            mesh.add_triangle(i, i + 1, i + 2);
            mesh.add_triangle(i, i + 2, i + 3);
        }
        ui.painter().add(egui::Shape::mesh(mesh));
        ui.painter().line(pts, egui::Stroke::new(1.5, color));
    }
    if !vals.is_empty() {
        let avg = vals.iter().sum::<f32>() / vals.len() as f32;
        let max = vals.iter().copied().fold(0.0f32, f32::max);
        resp.on_hover_text(tf(format!("{} lần đo gần nhất: trung bình {avg:.0}%, cao nhất {max:.0}%", vals.len())));
    }
}

/// Two throughput lines scaled to the larger of their maxima (at least 1 KB/s), the scale written
/// in the corner.
fn rate_chart(ui: &mut egui::Ui, p: &Palette, r: &Rates, ca: Color32, cb: Color32, la: &str, lb: &str) {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 4.0, p.bg2);
    let inner = rect.shrink(1.0);
    let max = r.a.iter().chain(&r.b).copied().fold(1024.0f32, f32::max);
    let step = inner.width() / (HIST - 1) as f32;
    let line = |vals: &[f32]| -> Vec<egui::Pos2> {
        let n = vals.len().min(HIST);
        vals[vals.len() - n..].iter().enumerate().map(|(i, v)| egui::pos2(inner.right() - (n - 1 - i) as f32 * step, inner.bottom() - (v / max).clamp(0.0, 1.0) * inner.height())).collect()
    };
    let (pa, pb) = (line(&r.a), line(&r.b));
    if pa.len() >= 2 {
        ui.painter().line(pa, egui::Stroke::new(1.5, ca));
    }
    if pb.len() >= 2 {
        ui.painter().line(pb, egui::Stroke::new(1.2, cb));
    }
    if !r.a.is_empty() {
        let peak = |v: &[f32]| v.iter().copied().fold(0.0f32, f32::max);
        resp.on_hover_text(tf(format!("{} lần đo gần nhất · cao nhất: {la} {}, {lb} {}", r.a.len(), fmt_rate(peak(&r.a)), fmt_rate(peak(&r.b)))));
    }
    // The legend, with the height of the chart at its right end.
    ui.horizontal(|ui| {
        for (label, c) in [(la, ca), (lb, cb)] {
            let (k, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
            ui.painter().rect_filled(egui::Rect::from_center_size(k.center(), egui::vec2(10.0, 3.0)), 1.5, c);
            ui.label(RichText::new(label).size(12.0).color(p.fg2));
        }
        right_label(ui, RichText::new(tf(format!("đỉnh {}", fmt_rate(max)))).size(12.0).color(p.fg3));
    });
}

/// The width a table needs, scrolled sideways when the pane is narrower: in a split view the last
/// columns (the process name) were drawn past the right edge, out of reach.
fn table_min(ui: &mut egui::Ui, id: &str, min: f32, add: impl FnOnce(&mut egui::Ui)) {
    if ui.available_width() >= min {
        add(ui);
        return;
    }
    egui::ScrollArea::horizontal().id_salt(("sysmon-table", id)).auto_shrink([false, false]).show(ui, |ui| {
        ui.set_width(min);
        add(ui);
    });
}

/// The width of a search box that shares its line with `rest` px of controls: what they leave, at
/// most `max`, or the whole line when that is too little.
fn search_w(line: f32, rest: f32, max: f32) -> f32 {
    let left = line - rest - 1.0;
    if left < 200.0 { line } else { left.min(max) }
}

/// One small vertical bar per logical processor, wrapped into rows.
fn core_bars(ui: &mut egui::Ui, p: &Palette, cores: &[f32]) {
    if cores.is_empty() {
        return;
    }
    let w = ui.available_width();
    let gap = 2.0;
    let per_row = cores.len().min(((w + gap) / (8.0 + gap)).floor().max(1.0) as usize);
    let bw = ((w + gap) / per_row as f32 - gap).min(22.0);
    let h = if cores.len() > per_row { 16.0 } else { 22.0 };
    for (ci, chunk) in cores.chunks(per_row).enumerate() {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(w, h), egui::Sense::hover());
        for (k, v) in chunk.iter().enumerate() {
            let i = ci * per_row + k;
            let x = rect.left() + k as f32 * (bw + gap);
            let r = egui::Rect::from_min_size(egui::pos2(x, rect.top()), egui::vec2(bw, h));
            ui.painter().rect_filled(r, 2.0, p.bg3);
            let fh = h * (v / 100.0).clamp(0.0, 1.0);
            if fh > 0.5 {
                ui.painter().rect_filled(egui::Rect::from_min_max(egui::pos2(r.left(), r.bottom() - fh), r.right_bottom()), 2.0, load_color(p, *v));
            }
            ui.interact(r, egui::Id::NULL.with(("sysmon-core", i)), egui::Sense::hover()).on_hover_text(tf(format!("Lõi {}: {v:.0}%", i)));
        }
        ui.add_space(2.0);
    }
}

fn bar(ui: &mut egui::Ui, p: &Palette, frac: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 6.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 3.0, p.bg3);
    let mut f = rect;
    f.set_width(rect.width() * frac.clamp(0.0, 1.0));
    if f.width() > 0.5 {
        ui.painter().rect_filled(f, 3.0, color);
    }
}

/// A sortable header cell; returns true when clicked.
fn head(ui: &mut egui::Ui, p: &Palette, label: &str, on: bool, desc: bool, right: bool) -> bool {
    let text = if on { format!("{label} {}", if desc { "↓" } else { "↑" }) } else { label.to_string() };
    let lbl = egui::Label::new(RichText::new(text).size(12.5).family(crate::theme::semibold()).color(if on { p.accent } else { p.fg2 })).sense(egui::Sense::click()).selectable(false);
    let r = if right { ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.add(lbl)).inner } else { ui.add(lbl) };
    r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn right_label(ui: &mut egui::Ui, text: RichText) {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.add(egui::Label::new(text).selectable(false));
    });
}

impl State {
    /// The state a screenshot asked for: overview, procs, tree, filter, ports, conns, port, free,
    /// startup, end or refuse.
    fn open_demo(&mut self, name: &str) {
        match name {
            "procs" => {
                self.tab = Tab::Procs;
                self.sel = Some(5204);
            }
            "tree" => {
                self.tab = Tab::Procs;
                self.tree = true;
                self.sel = Some(7312);
            }
            "filter" => {
                self.tab = Tab::Procs;
                self.pfilter = "no such process".to_string();
            }
            "ports" => self.tab = Tab::Ports,
            "conns" => {
                self.tab = Tab::Ports;
                self.port_view = PortView::All;
            }
            "port" | "free" => {
                self.tab = Tab::Ports;
                self.qport = if name == "port" { "3000" } else { "4000" }.to_string();
            }
            "startup" => {
                self.tab = Tab::Startup;
                self.start_sel = Some(1);
            }
            "end" | "refuse" => {
                self.tab = Tab::Procs;
                self.ask_end(&demo::snap(), if name == "end" { 8080 } else { 1204 });
            }
            _ => {}
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        // The worker ends after the page was hidden a while: start it again, keeping the numbers.
        if self.shared.as_ref().is_some_and(|s| !s.alive.load(Ordering::Relaxed)) {
            let last = self.shared.take().and_then(|s| s.snap.lock().ok().and_then(|g| g.clone()));
            self.shared = Some(start(&ctx, last));
        }
        let sh = self.shared.get_or_insert_with(|| start(&ctx, None)).clone();
        // A minimised window counts as hidden: the worker stops sampling after SEEN.
        let (focused, minimized) = ctx.input(|i| (i.viewport().focused.unwrap_or(i.focused), i.viewport().minimized.unwrap_or(false)));
        sh.focused.store(focused, Ordering::Relaxed);
        let was_hidden = !minimized && sh.seen.lock().map(|mut s| std::mem::replace(&mut *s, Instant::now()).elapsed() >= SEEN).unwrap_or(false);
        if was_hidden {
            // The worker sleeps while the page is hidden: wake it now.
            sh.wake();
        }
        sh.paused.store(self.paused, Ordering::Relaxed);
        let snap = sh.snap.lock().ok().and_then(|g| g.clone());

        if self.confirm.is_none() && ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::F)) {
            if self.tab == Tab::Overview {
                self.tab = Tab::Procs;
            }
            self.focus_search = true;
        }

        // F5 measures now on every tab, also while paused; the Startup tab reads its list again too.
        if self.confirm.is_none() && ui.input(|i| i.key_pressed(egui::Key::F5)) {
            sh.force.store(true, Ordering::Relaxed);
        }

        self.toolbar(ui, p, &sh, snap.as_deref());
        let body = egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 10));
        body.show(ui, |ui| {
            if self.tab == Tab::Startup {
                self.startup_ui(ui, p, snap.as_deref());
                return;
            }
            let Some(s) = snap.as_deref() else {
                kit::loading(ui, p, t("Đang đọc số liệu hệ thống…"));
                return;
            };
            if let Some(e) = &s.err {
                if s.procs.is_empty() {
                    kit::empty_state(ui, p, "alert", t("Không đọc được số liệu hệ thống"), e, |_| {});
                    return;
                }
                ui.label(RichText::new(e).color(kit::bad_text(p)));
            }
            match self.tab {
                Tab::Overview => self.overview_ui(ui, p, s),
                Tab::Procs => self.procs_ui(ui, p, s),
                Tab::Ports => self.ports_ui(ui, p, s),
                Tab::Startup => {}
            }
        });
        if let Some(s) = snap.as_deref() {
            self.confirm_ui(&ctx, p, &sh, s);
        }
        self.persist();
    }

    /// Writes native-sysmon.json when the sort or view changed (never during a screenshot run).
    fn persist(&mut self) {
        let now = Saved { tab: self.tab, psort: self.psort, pdesc: self.pdesc, tree: self.tree, port_sort: self.port_sort, port_desc: self.port_desc };
        if now == self.saved {
            return;
        }
        self.saved = now;
        if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() {
            return;
        }
        if let Ok(text) = serde_json::to_string_pretty(&self.saved) {
            let _ = crate::theme::write_atomic(&saved_path(), &text);
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, p: &Palette, sh: &Shared, s: Option<&Snap>) {
        let np = s.map_or(0, |s| s.procs.len());
        let nl = s.map_or(0, |s| s.ports.iter().filter(|x| x.listening()).count());
        let (l0, l1, l2) = (t("Tổng quan").to_string(), tf(format!("Tiến trình ({np})")), tf(format!("Cổng ({nl})")));
        // No count: it is only known once the tab was opened, and the tab grew at that moment.
        let l3 = t("Mục khởi động").to_string();
        // In a narrow pane the Auto / Paused switch becomes one button, so the tabs keep their room.
        let narrow = ui.available_width() < 640.0;
        kit::toolbar_frame(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.set_min_height(32.0);
                // The tabs shrink to what the two buttons leave: in a split view they ran under them.
                let right = if narrow { 2.0 * 30.0 + 18.0 } else { 0.0 };
                ui.scope(|ui| {
                    ui.set_max_width((ui.available_width() - right).max(120.0));
                    kit::tabs(ui, p, &mut self.tab, &[(Tab::Overview, l0.as_str()), (Tab::Procs, l1.as_str()), (Tab::Ports, l2.as_str()), (Tab::Startup, l3.as_str())]);
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if kit::btn(ui, p, "refresh", "").on_hover_text(t("Làm mới (F5)")).clicked() {
                        sh.force.store(true, Ordering::Relaxed);
                    }
                    if narrow {
                        let (icon, tip) = if self.paused { ("play", t("Tự động")) } else { ("pause", t("Tạm dừng")) };
                        if kit::btn(ui, p, icon, "").on_hover_text(tip).clicked() {
                            self.paused = !self.paused;
                        }
                    } else {
                        let mut live = !self.paused;
                        if kit::seg(ui, p, &mut live, &[(true, t("Tự động")), (false, t("Tạm dừng"))]) {
                            self.paused = !live;
                        }
                    }
                    if let Some(s) = s {
                        if ui.available_width() > 120.0 {
                            let txt = if self.paused {
                                t("Đã tạm dừng").to_string()
                            } else if sh.focused.load(Ordering::Relaxed) {
                                tf(format!("Mỗi 2 giây · {} ms", s.took_ms))
                            } else {
                                tf(format!("Mỗi 5 giây · {} ms", s.took_ms))
                            };
                            ui.add(egui::Label::new(RichText::new(txt).size(11.5).color(p.fg3)).truncate()).on_hover_text(t("Thời gian của lần đo gần nhất. Chỉ đo khi trang này đang mở; mỗi 5 giây khi cửa sổ khác được chọn."));
                        }
                    }
                });
            });
        });
        let y = ui.min_rect().bottom();
        ui.painter().hline(ui.max_rect().x_range(), y, egui::Stroke::new(1.0, p.border));
    }

    // ----- overview -----

    fn overview_ui(&mut self, ui: &mut egui::Ui, p: &Palette, s: &Snap) {
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let avail = ui.available_width();
            let grid = card_grid(avail);
            {
                let mut list: Vec<Box<dyn FnOnce(&mut egui::Ui) + '_>> = Vec::new();
                list.push(Box::new(|ui: &mut egui::Ui| {
                    ui.label(RichText::new("CPU").size(11.5).color(p.fg3));
                    ui.label(RichText::new(format!("{:.0}%", s.cpu)).size(24.0).family(crate::theme::semibold()).color(load_text(p, s.cpu)));
                    sparkline(ui, p, &s.cpu_hist, p.accent);
                    if !s.core_cpu.is_empty() {
                        ui.add_space(4.0);
                        core_bars(ui, p, &s.core_cpu);
                    }
                    ui.label(RichText::new(tf(format!("{} bộ xử lý logic", s.cores))).size(12.0).color(p.fg3));
                }));
                let used = s.mem_total.saturating_sub(s.mem_avail);
                let mp = pct(used, s.mem_total);
                list.push(Box::new(move |ui: &mut egui::Ui| {
                    ui.label(RichText::new(t("BỘ NHỚ")).size(11.5).color(p.fg3));
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{mp:.0}%")).size(24.0).family(crate::theme::semibold()).color(load_text(p, mp)));
                        ui.label(RichText::new(format!("{} / {}", size(used), size(s.mem_total))).size(12.5).color(p.fg2));
                    });
                    sparkline(ui, p, &s.mem_hist, PURPLE);
                    let cu = s.commit_total.saturating_sub(s.commit_avail);
                    ui.label(RichText::new(tf(format!("Còn trống {} · Commit {} / {}", size(s.mem_avail), size(cu), size(s.commit_total)))).size(12.0).color(p.fg3));
                }));
                list.push(Box::new(|ui: &mut egui::Ui| {
                    ui.label(RichText::new(t("HỆ THỐNG")).size(11.5).color(p.fg3));
                    ui.add_space(2.0);
                    let threads: u64 = s.procs.iter().map(|x| x.threads as u64).sum();
                    egui::Grid::new("sysmon-sys").num_columns(2).spacing([14.0, 5.0]).show(ui, |ui| {
                        for (k, v) in [
                            (t("Thời gian hoạt động"), fmt_uptime(s.uptime_ms)),
                            (t("Tiến trình"), s.procs.len().to_string()),
                            (t("Luồng"), threads.to_string()),
                        ] {
                            ui.label(RichText::new(k).color(p.fg2));
                            ui.label(RichText::new(v).family(crate::theme::semibold()));
                            ui.end_row();
                        }
                    });
                }));
                let (rx_l, tx_l, rd_l, wr_l) = (t("Tải xuống"), t("Tải lên"), t("Đọc"), t("Ghi"));
                for (title, rates, la, lb, empty) in [
                    (t("MẠNG"), s.net.as_ref(), rx_l, tx_l, t("Không đọc được bộ đếm mạng.")),
                    (t("Ổ ĐĨA ĐỌC / GHI"), s.disk_io.as_ref(), rd_l, wr_l, t("Không đọc được bộ đếm ổ đĩa.")),
                ] {
                    list.push(Box::new(move |ui: &mut egui::Ui| {
                        ui.label(RichText::new(title).size(11.5).color(p.fg3));
                        match rates {
                            Some(r) => {
                                let (a, b) = r.last();
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("↓").size(16.0).color(p.accent));
                                    ui.label(RichText::new(fmt_rate(a)).size(17.0).family(crate::theme::semibold()));
                                    ui.add_space(8.0);
                                    ui.label(RichText::new("↑").size(16.0).color(PURPLE));
                                    ui.label(RichText::new(fmt_rate(b)).size(17.0).family(crate::theme::semibold()));
                                });
                                rate_chart(ui, p, r, p.accent, PURPLE, la, lb);
                            }
                            None if s.cpu_hist.len() < 2 => {
                                ui.label(RichText::new(t("Đang đo…")).color(p.fg3));
                            }
                            None => {
                                ui.label(RichText::new(empty).size(12.0).color(p.fg3));
                            }
                        }
                    }));
                }
                // The sixth card fills the grid at three and at two a row.
                list.push(Box::new(|ui: &mut egui::Ui| {
                    ui.label(RichText::new(t("CỔNG VÀ KẾT NỐI")).size(11.5).color(p.fg3));
                    ui.add_space(2.0);
                    let tcp = |state: u32| s.ports.iter().filter(|x| x.proto == Proto::Tcp && x.state == state).count();
                    let udp = s.ports.iter().filter(|x| x.proto == Proto::Udp).count();
                    egui::Grid::new("sysmon-net-counts").num_columns(2).spacing([14.0, 5.0]).show(ui, |ui| {
                        for (k, v) in [(t("Cổng TCP đang nghe"), tcp(TCP_LISTEN)), (t("Kết nối TCP"), tcp(5)), (t("Socket UDP"), udp)] {
                            ui.label(RichText::new(k).color(p.fg2));
                            ui.label(RichText::new(v.to_string()).family(crate::theme::semibold()));
                            ui.end_row();
                        }
                    });
                }));
                cards(ui, p, "top", grid, list);
            }

            ui.add_space(16.0);
            ui.label(RichText::new(t("Ổ đĩa")).family(crate::theme::semibold()).size(14.0));
            ui.add_space(6.0);
            if s.disks.is_empty() {
                ui.label(RichText::new(t("Không có ổ đĩa cục bộ nào.")).color(p.fg3));
            }
            {
                let mut list: Vec<Box<dyn FnOnce(&mut egui::Ui) + '_>> = Vec::new();
                for d in &s.disks {
                    let used = d.total.saturating_sub(d.free);
                    let dp = pct(used, d.total);
                    list.push(Box::new(move |ui: &mut egui::Ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(d.root.trim_end_matches('\\')).family(crate::theme::semibold()).size(14.0));
                            let mut sub = d.label.clone();
                            if !d.fs.is_empty() {
                                sub = if sub.is_empty() { d.fs.clone() } else { format!("{sub} · {}", d.fs) };
                            }
                            if d.removable {
                                sub = if sub.is_empty() { t("Ổ rời").to_string() } else { format!("{sub} · {}", t("Ổ rời")) };
                            }
                            ui.add(egui::Label::new(RichText::new(sub).color(p.fg2)).truncate());
                        });
                        ui.add_space(4.0);
                        bar(ui, p, dp / 100.0, load_color(p, dp));
                        ui.add_space(4.0);
                        ui.label(RichText::new(tf(format!("Trống {} / {} ({:.0}% đã dùng)", size(d.free), size(d.total), dp))).size(12.0).color(p.fg3));
                    }));
                }
                cards(ui, p, "disks", grid, list);
            }

            ui.add_space(16.0);
            // Cells: several cards write them.
            let go: std::cell::Cell<Option<u32>> = Default::default();
            let go_name: std::cell::Cell<Option<String>> = Default::default();
            {
                let (go, go_name) = (&go, &go_name);
                let mut cards_list: Vec<Box<dyn FnOnce(&mut egui::Ui) + '_>> = Vec::new();
                let mut by_cpu: Vec<&Proc> = s.procs.iter().filter(|x| x.pid != 0).collect();
                sort_procs(&mut by_cpu, PSort::Cpu, true);
                let mut by_mem: Vec<&Proc> = s.procs.iter().collect();
                sort_procs(&mut by_mem, PSort::Mem, true);
                for (title, list, cpu) in [(t("Dùng CPU nhiều nhất"), by_cpu, true), (t("Dùng bộ nhớ nhiều nhất"), by_mem, false)] {
                    cards_list.push(Box::new(move |ui: &mut egui::Ui| {
                        ui.label(RichText::new(title).family(crate::theme::semibold()));
                        ui.add_space(4.0);
                        for x in list.iter().take(6) {
                            let val = if cpu { format!("{:.1}%", x.cpu) } else { size(x.mem) };
                            let r = ui
                                .horizontal(|ui| {
                                    ui.set_min_height(24.0);
                                    // A long name is cut before the value, not over it.
                                    let room = (ui.available_width() - 76.0).max(40.0);
                                    ui.scope(|ui| {
                                        ui.set_max_width(room);
                                        ui.add(egui::Label::new(RichText::new(&x.name)).truncate().selectable(false));
                                    });
                                    right_label(ui, RichText::new(val).monospace().color(p.fg2));
                                })
                                .response
                                .interact(egui::Sense::click());
                            if r.on_hover_text(tf(format!("PID {} · bấm để xem trong danh sách tiến trình", x.pid))).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                go.set(Some(x.pid));
                            }
                        }
                    }));
                }
                // Programs that run as many processes (browsers, editors, Node) added up.
                cards_list.push(Box::new(move |ui: &mut egui::Ui| {
                    ui.label(RichText::new(t("Theo ứng dụng (gộp tiến trình cùng tên)")).family(crate::theme::semibold()));
                    ui.add_space(4.0);
                    for g in group_by_name(&s.procs).iter().take(6) {
                        let r = ui
                            .horizontal(|ui| {
                                ui.set_min_height(24.0);
                                // The name leaves room for the count and the size.
                                let room = (ui.available_width() - 110.0).max(40.0);
                                ui.scope(|ui| {
                                    ui.set_max_width(room);
                                    ui.add(egui::Label::new(RichText::new(&g.name)).truncate().selectable(false));
                                });
                                if g.count > 1 {
                                    ui.label(RichText::new(format!("×{}", g.count)).size(12.0).color(p.fg3));
                                }
                                right_label(ui, RichText::new(size(g.mem)).monospace().color(p.fg2));
                            })
                            .response
                            .interact(egui::Sense::click());
                        let tip = tf(format!("{} tiến trình · CPU {:.1}% · bấm để lọc danh sách tiến trình theo tên này", g.count, g.cpu));
                        if r.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            go_name.set(Some(g.name.clone()));
                        }
                    }
                }));
                cards(ui, p, "tops", grid, cards_list);
            }
            if let Some(name) = go_name.take() {
                self.tab = Tab::Procs;
                self.pfilter = name.to_lowercase();
                self.collapsed.clear();
                self.scroll_sel = true;
            }
            if let Some(pid) = go.take() {
                self.tab = Tab::Procs;
                self.pfilter.clear();
                self.collapsed.clear();
                self.sel = Some(pid);
                self.scroll_sel = true;
            }
        });
    }

    // ----- processes -----

    fn procs_ui(&mut self, ui: &mut egui::Ui, p: &Palette, s: &Snap) {
        let q = self.pfilter.trim().to_lowercase();
        // In the tree: (depth, shown children) of each row.
        let mut shape: Vec<(usize, usize)> = Vec::new();
        let rows: Vec<&Proc> = if self.tree {
            let tr = tree_rows(&s.procs, self.psort, self.pdesc, &self.collapsed, &q);
            shape = tr.iter().map(|r| (r.depth, r.kids)).collect();
            tr.iter().map(|r| &s.procs[r.idx]).collect()
        } else {
            let mut v: Vec<&Proc> = s.procs.iter().filter(|x| proc_matches(x, &q)).collect();
            sort_procs(&mut v, self.psort, self.pdesc);
            v
        };
        let search_id = egui::Id::NULL.with("sysmon-proc-search");
        let mut end: Option<u32> = None;
        let now_ft = filetime_now();
        bar_row(ui, true, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            let gap = ui.spacing().item_spacing.x;
            let count = tf(format!("{} / {} tiến trình", rows.len(), s.procs.len()));
            let need = btn_w(ui, t("Dừng tiến trình")) + 24.0 + gap;
            // About 7 px a letter for the count.
            let rest = seg_w(ui, &[t("Danh sách"), t("Cây")]) + count.chars().count() as f32 * 7.0 + 14.0 + need + 4.0 * gap;
            let w = search_w(ui.available_width(), rest, 360.0);
            let focus = std::mem::take(&mut self.focus_search);
            let r = search_box(ui, p, Some(search_id), &mut self.pfilter, t("Lọc theo tên, đường dẫn hoặc PID… (Ctrl+F)"), w, focus);
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && rows.len() == 1 {
                self.sel = Some(rows[0].pid);
            }
            if kit::seg(ui, p, &mut self.tree, &[(false, t("Danh sách")), (true, t("Cây"))]) {
                self.scroll_sel = true;
            }
            ui.label(RichText::new(count).size(12.0).color(p.fg3));
            crate::icons::show(ui, "keyboard", 14.0, p.fg3).on_hover_text(t(
                "Phím tắt:\nCtrl+F  tìm tiến trình (tên, đường dẫn, PID hoặc pid:1234) · Esc  xoá ô tìm\n↑ / ↓  chọn dòng trên / dưới\n← / →  thu gọn / mở nhánh (dạng cây)\nDelete  dừng tiến trình đang chọn (có hỏi lại)\nBấm tiêu đề cột để sắp xếp (được ghi nhớ)",
            ));
            trailing(ui, need, |ui| {
                let has = self.sel.is_some_and(|pid| rows.iter().any(|x| x.pid == pid));
                let r = ui.add_enabled(has, |ui: &mut egui::Ui| kit::btn(ui, p, "stop", t("Dừng tiến trình")));
                let r = if has { r.on_hover_text(t("Dừng tiến trình đang chọn (Delete)")) } else { r.on_disabled_hover_text(t("Chọn một tiến trình trong danh sách trước")) };
                if r.clicked() {
                    end = self.sel;
                }
                if !rows.is_empty() && kit::icon_btn(ui, p, "copy", t("Sao chép dạng TSV để dán vào bảng tính")).clicked() {
                    let text = procs_tsv(&rows, &[t("Tên"), "PID", "CPU %", t("Bộ nhớ"), t("Luồng"), t("Đường dẫn")]);
                    ui.ctx().copy_text(text);
                    kit::toast(ui.ctx(), kit::Kind::Ok, tf(format!("Đã sao chép {} dòng", rows.len())));
                }
            });
        });
        ui.add_space(6.0);

        // Keyboard: ↑/↓ move the selection (also while typing in the filter), Delete ends it.
        if self.confirm.is_none() && !rows.is_empty() {
            let (up, down, del) = ui.input(|i| (i.key_pressed(egui::Key::ArrowUp), i.key_pressed(egui::Key::ArrowDown), i.key_pressed(egui::Key::Delete)));
            let focus = ui.ctx().memory(|m| m.focused());
            if (up || down) && focus.is_none_or(|f| f == search_id) {
                let cur = self.sel.and_then(|pid| rows.iter().position(|x| x.pid == pid));
                let i = match (cur, down) {
                    (None, _) => 0,
                    (Some(i), true) => (i + 1).min(rows.len() - 1),
                    (Some(i), false) => i.saturating_sub(1),
                };
                self.sel = Some(rows[i].pid);
                self.scroll_sel = true;
            }
            // Only a selection the user can see: a process hidden by the filter (or folded away in
            // the tree) is never offered for ending by a stray Delete.
            if del && focus.is_none() {
                end = self.sel.filter(|pid| rows.iter().any(|x| x.pid == *pid));
            }
            // ← / → fold and unfold the selected branch of the tree.
            if self.tree && focus.is_none_or(|f| f == search_id) && self.pfilter.is_empty() {
                let (left, right) = ui.input(|i| (i.key_pressed(egui::Key::ArrowLeft), i.key_pressed(egui::Key::ArrowRight)));
                if let Some(k) = self.sel.and_then(|pid| rows.iter().position(|x| x.pid == pid)) {
                    let pid = rows[k].pid;
                    if left && shape[k].1 > 0 && !self.collapsed.contains(&pid) {
                        self.collapsed.insert(pid);
                    } else if left && shape[k].0 > 0 {
                        // Already folded or a leaf: go to the parent.
                        if let Some(par) = (0..k).rev().find(|&j| shape[j].0 < shape[k].0) {
                            self.sel = Some(rows[par].pid);
                            self.scroll_sel = true;
                        }
                    } else if right {
                        self.collapsed.remove(&pid);
                    }
                }
            }
        }

        if rows.is_empty() {
            kit::empty_state(ui, p, "search", t("Không có tiến trình nào khớp"), t("Thử tên khác, một phần đường dẫn hoặc đúng số PID."), |ui| {
                if kit::btn(ui, p, "x", t("Xoá bộ lọc")).clicked() {
                    self.pfilter.clear();
                }
            });
        } else {
            let wide = ui.available_width() >= 700.0;
            let (by, desc) = (self.psort, self.pdesc);
            let mut sort_click = None;
            let mut click: Option<u32> = None;
            let mut menu: Option<MenuAct> = None;
            let mut target = self.menu_proc.take();
            let mut fold: Option<u32> = None;
            let sel_idx = if std::mem::take(&mut self.scroll_sel) { self.sel.and_then(|pid| rows.iter().position(|x| x.pid == pid)) } else { None };
            let max_cpu_col = p.fg;
            let collapsed = &self.collapsed;
            let sel = self.sel;
            table_min(ui, "procs", 440.0, |ui| {
            let mut tb = TableBuilder::new(ui)
                .id_salt("sysmon-procs")
                .striped(true)
                .sense(egui::Sense::click())
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                .column(Column::initial(if wide { 220.0 } else { 160.0 }).at_least(110.0).resizable(true).clip(true))
                .column(Column::exact(70.0))
                .column(Column::exact(64.0))
                .column(Column::exact(86.0));
            if wide {
                tb = tb.column(Column::exact(60.0)).column(Column::remainder().at_least(80.0).clip(true));
            } else {
                tb = tb.column(Column::remainder().at_least(10.0));
            }
            if let Some(i) = sel_idx {
                tb = tb.scroll_to_row(i, Some(egui::Align::Center));
            }
            tb.header(28.0, |mut h| {
                let cols: Vec<(&str, PSort, bool)> = if wide {
                    vec![(t("Tên"), PSort::Name, false), ("PID", PSort::Pid, true), ("CPU", PSort::Cpu, true), (t("Bộ nhớ"), PSort::Mem, true), (t("Luồng"), PSort::Threads, true)]
                } else {
                    vec![(t("Tên"), PSort::Name, false), ("PID", PSort::Pid, true), ("CPU", PSort::Cpu, true), (t("Bộ nhớ"), PSort::Mem, true)]
                };
                for (label, key, right) in cols {
                    h.col(|ui| {
                        if head(ui, p, label, by == key, desc, right) {
                            sort_click = Some(key);
                        }
                    });
                }
                h.col(|ui| {
                    if wide {
                        // Clear of the right-aligned title before it, as its cells are.
                        ui.add_space(8.0);
                        ui.label(RichText::new(t("Đường dẫn")).size(12.5).family(crate::theme::semibold()).color(p.fg2));
                    }
                });
            })
            .body(|body| {
                body.rows(28.0, rows.len(), |mut row| {
                    let x = rows[row.index()];
                    row.set_selected(sel == Some(x.pid));
                    let tree_at = shape.get(row.index()).copied();
                    row.col(|ui| {
                        if let Some((depth, kids)) = tree_at {
                            ui.add_space(depth.min(24) as f32 * 14.0);
                            let (r, resp) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), if kids > 0 { egui::Sense::click() } else { egui::Sense::hover() });
                            if kids > 0 {
                                let open = !collapsed.contains(&x.pid) || !q.is_empty();
                                crate::icons::paint(ui, r, if open { "chevron-down" } else { "chevron-right" }, 12.0, if resp.hovered() { p.fg } else { p.fg3 });
                                if resp.on_hover_text(tf(format!("{kids} tiến trình con"))).clicked() {
                                    fold = Some(x.pid);
                                }
                            }
                        }
                        let r = ui.add(egui::Label::new(RichText::new(&x.name)).truncate().selectable(false));
                        if let Some(age) = age_ms(x.created, now_ft) {
                            r.on_hover_text(tf(format!("{} · đã chạy {}", x.name, fmt_uptime(age))));
                        }
                    });
                    row.col(|ui| right_label(ui, RichText::new(x.pid.to_string()).monospace().color(p.fg2)));
                    row.col(|ui| {
                        let c = if x.cpu >= 50.0 { kit::bad_text(p) } else if x.cpu >= 15.0 { kit::warn_text(p) } else if x.cpu < 0.05 { p.fg3 } else { max_cpu_col };
                        right_label(ui, RichText::new(format!("{:.1}", x.cpu)).monospace().color(c));
                    });
                    row.col(|ui| right_label(ui, RichText::new(if x.mem == 0 { "—".to_string() } else { size(x.mem) }).monospace()));
                    if wide {
                        row.col(|ui| right_label(ui, RichText::new(x.threads.to_string()).monospace().color(p.fg2)));
                        row.col(|ui| {
                            ui.add_space(8.0);
                            ui.add(egui::Label::new(RichText::new(&x.path).size(12.0).color(p.fg3)).truncate().selectable(false));
                        });
                    } else {
                        row.col(|_| {});
                    }
                    let r = row.response();
                    if r.clicked() {
                        click = Some(x.pid);
                    }
                    if r.secondary_clicked() {
                        target = Some(x.clone());
                    }
                    r.context_menu(|ui| {
                        if let Some(a) = target.as_ref().and_then(|x| proc_menu(ui, p, x)) {
                            menu = Some(a);
                        }
                    });
                });
            });
            });
            if let Some(pid) = fold {
                if !self.collapsed.remove(&pid) {
                    self.collapsed.insert(pid);
                }
            } else if let Some(pid) = click {
                self.sel = Some(pid);
            }
            if let Some(k) = sort_click {
                if k == self.psort {
                    self.pdesc = !self.pdesc;
                } else {
                    self.psort = k;
                    // Numbers start biggest first, names A to Z.
                    self.pdesc = !matches!(k, PSort::Name | PSort::Pid);
                }
            }
            if let (Some(a), Some(x)) = (menu, &target) {
                match find_same(&s.procs, x.pid, x.created, &x.name).map(|x| x.pid) {
                    None => kit::toast(ui.ctx(), kit::Kind::Info, t("Tiến trình không còn chạy.")),
                    Some(pid) => {
                        self.sel = Some(pid);
                        match a {
                            MenuAct::End => end = Some(pid),
                            MenuAct::Ports => {
                                self.tab = Tab::Ports;
                                self.port_view = PortView::All;
                                // pid: so the search is not also read as a port number.
                                self.qport = format!("pid:{pid}");
                            }
                        }
                    }
                }
            }
            self.menu_proc = target;
        }
        if let Some(pid) = end {
            self.ask_end(s, pid);
        }
    }

    // ----- ports -----

    fn ports_ui(&mut self, ui: &mut egui::Ui, p: &Palette, s: &Snap) {
        let q = self.qport.trim().to_lowercase();
        let mut rows: Vec<&Port> = s
            .ports
            .iter()
            .filter(|x| self.port_view == PortView::All && x.proto == Proto::Tcp || x.listening())
            .filter(|x| match self.proto {
                ProtoFilter::Any => true,
                ProtoFilter::Tcp => x.proto == Proto::Tcp,
                ProtoFilter::Udp => x.proto == Proto::Udp,
            })
            .filter(|x| port_matches(x, &q))
            .collect();
        // The remote and state columns are only shown in "Mọi kết nối".
        let all = self.port_view == PortView::All;
        let by = shown_port_sort(self.port_sort, all);
        sort_ports(&mut rows, by, self.port_desc);
        let search_id = egui::Id::NULL.with("sysmon-port-search");
        bar_row(ui, true, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            // The two switches, the count (up to 70 px), the two icons and the gaps.
            let rest = seg_w(ui, &[t("Đang nghe"), t("Mọi kết nối")]) + seg_w(ui, &[t("Tất cả"), "TCP", "UDP"]) + 70.0 + 38.0 + 5.0 * ui.spacing().item_spacing.x;
            let w = search_w(ui.available_width(), rest, 380.0);
            let focus = std::mem::take(&mut self.focus_search);
            search_box(ui, p, Some(search_id), &mut self.qport, t("Cổng, tiến trình hoặc pid:1234… vd: 3000 (Ctrl+F)"), w, focus);
            kit::seg(ui, p, &mut self.port_view, &[(PortView::Listen, t("Đang nghe")), (PortView::All, t("Mọi kết nối"))]);
            kit::seg(ui, p, &mut self.proto, &[(ProtoFilter::Any, t("Tất cả")), (ProtoFilter::Tcp, "TCP"), (ProtoFilter::Udp, "UDP")]);
            ui.label(RichText::new(tf(format!("{} hàng", rows.len()))).size(12.0).color(p.fg3));
            crate::icons::show(ui, "keyboard", 14.0, p.fg3).on_hover_text(t(
                "Tìm kiếm:\n3000 hoặc :3000  ai đang dùng cổng 3000\npid:1234  mọi socket của tiến trình 1234\nnode, 127.0.0.1, udp, established  theo tên, địa chỉ, giao thức, trạng thái\nCtrl+F  tới ô tìm · Esc  xoá ô tìm\nChuột phải một dòng để sao chép hoặc dừng tiến trình",
            ));
            if !rows.is_empty() && kit::icon_btn(ui, p, "copy", t("Sao chép dạng TSV để dán vào bảng tính")).clicked() {
                let text = ports_tsv(&rows, &[t("Giao thức"), t("Địa chỉ"), t("Cổng"), t("Đầu xa"), t("Trạng thái"), "PID", t("Tên tiến trình")]);
                ui.ctx().copy_text(text);
                kit::toast(ui.ctx(), kit::Kind::Ok, tf(format!("Đã sao chép {} dòng", rows.len())));
            }
        });
        ui.add_space(6.0);

        if let Some(e) = &s.ports_err {
            ui.label(RichText::new(tf(format!("Không đọc được đủ bảng cổng của Windows ({e}): danh sách có thể thiếu."))).size(12.0).color(kit::bad_text(p)));
            ui.add_space(4.0);
        }
        let mut end: Option<u32> = None;
        // "What is using port 3000?": the answer above the table.
        if let Some(port) = exact_port(&self.qport) {
            let mut users: Vec<&Port> = s.ports.iter().filter(|x| x.port == port && x.listening()).collect();
            users.sort_by_key(|x| (x.pid, x.proto.cmp_key(), x.v6));
            let mut seen = Vec::new();
            users.retain(|x| {
                let k = (x.pid, x.proto);
                if seen.contains(&k) {
                    false
                } else {
                    seen.push(k);
                    true
                }
            });
            // Nobody found in a list that is not whole: not an answer.
            let unsure = users.is_empty() && s.ports_err.is_some();
            let (fill, stroke) = if unsure { (AMBER.gamma_multiply(0.12), AMBER) } else if users.is_empty() { (kit::GREEN.gamma_multiply(0.12), kit::GREEN) } else { (kit::accent_bg(p), p.accent) };
            egui::Frame::new().fill(fill).stroke(egui::Stroke::new(1.0, stroke.gamma_multiply(0.6))).corner_radius(8).inner_margin(egui::Margin::symmetric(12, 8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if unsure {
                    ui.label(RichText::new(tf(format!("Chưa biết cổng {port} có trống hay không."))).family(crate::theme::semibold()));
                } else if users.is_empty() {
                    ui.label(RichText::new(tf(format!("Cổng {port} đang trống: không có tiến trình nào đang nghe."))).family(crate::theme::semibold()));
                } else {
                    ui.label(RichText::new(tf(format!("Cổng {port} đang được dùng bởi:"))).family(crate::theme::semibold()));
                    for x in users {
                        bar_row(ui, true, |ui| {
                            let name = if x.name.is_empty() { t("(không rõ)") } else { x.name.as_str() };
                            ui.label(RichText::new(name).family(crate::theme::semibold()).size(14.0));
                            ui.label(RichText::new(format!("PID {}", x.pid)).monospace().color(p.fg2));
                            ui.label(RichText::new(format!("{} {}", proto_name(x.proto, x.v6), endpoint(&x.addr, x.v6, x.port))).monospace().size(12.0).color(p.fg3));
                            // The path is cut to leave the buttons their room (else they draw over it).
                            // What is left of this line: `available_width` is the whole line here.
                            let gap = ui.spacing().item_spacing.x;
                            let need = btn_w(ui, t("Dừng…")) + 2.0 * (30.0 + gap);
                            let room = ui.available_size_before_wrap().x - need - 2.0 * gap;
                            if let Some(path) = s.procs.iter().find(|pr| pr.pid == x.pid).map(|pr| pr.path.as_str()).filter(|s| !s.is_empty() && room > 40.0) {
                                ui.scope(|ui| {
                                    ui.set_max_width(room);
                                    ui.add(egui::Label::new(RichText::new(path).size(12.0).color(p.fg3)).truncate());
                                });
                            }
                            trailing(ui, need, |ui| {
                                if kit::btn(ui, p, "stop", t("Dừng…")).clicked() {
                                    end = Some(x.pid);
                                }
                                if kit::btn(ui, p, "copy", "").on_hover_text(t("Sao chép PID")).clicked() {
                                    ui.ctx().copy_text(x.pid.to_string());
                                    kit::toast(ui.ctx(), kit::Kind::Ok, t("Đã sao chép PID"));
                                }
                                if let Some(url) = local_url(x) {
                                    if kit::btn(ui, p, "external", "").on_hover_text(tf(format!("Mở {url} trong trình duyệt"))).clicked() {
                                        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                                    }
                                }
                            });
                        });
                    }
                }
            });
            ui.add_space(6.0);
        }

        if rows.is_empty() {
            if exact_port(&self.qport).is_none() && s.ports_err.is_none() {
                let (title, help) = if q.is_empty() { (t("Không có cổng nào"), t("Chưa có tiến trình nào đang nghe cổng.")) } else { (t("Không có cổng nào khớp"), t("Thử số cổng, tên tiến trình hoặc PID.")) };
                kit::empty_state(ui, p, "search", title, help, |_| {});
            }
        } else {
            let desc = self.port_desc;
            let mut sort_click = None;
            let mut menu: Option<MenuAct> = None;
            let mut target = self.menu_port.take();
            let mut copy: Option<String> = None;
            let mut browse: Option<String> = None;
            // Narrower address columns below ~760 px so the process name keeps its room.
            let wide = ui.available_width() >= 760.0;
            // With every connection listed, seven columns are wider than the smallest window: the
            // protocol one goes (a UDP row says so in its state column, which is empty otherwise).
            let show_proto = wide || !all;
            // Room for "127.0.0.1 this machine only" when the other columns leave it.
            let addr_w = if !wide { 104.0 } else if all && ui.available_width() < 900.0 { 150.0 } else { 200.0 };
            let show_scope = addr_w >= 200.0;
            table_min(ui, "ports", if all { 570.0 } else { 420.0 }, |ui| {
            let mut tb = TableBuilder::new(ui)
                .id_salt(("sysmon-ports", wide, all))
                .striped(true)
                .sense(egui::Sense::click())
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center));
            if show_proto {
                tb = tb.column(Column::exact(62.0));
            }
            tb = tb
                .column(Column::initial(addr_w).at_least(80.0).resizable(true).clip(true))
                .column(Column::exact(64.0));
            if all {
                tb = tb.column(Column::initial(if wide { 170.0 } else { 120.0 }).at_least(80.0).resizable(true).clip(true)).column(Column::exact(if wide { 104.0 } else { 80.0 }));
            }
            tb = tb.column(Column::exact(70.0)).column(Column::remainder().at_least(80.0).clip(true));
            tb.header(28.0, |mut h| {
                let mut cols: Vec<(&str, PortSort, bool)> = vec![(t("Địa chỉ"), PortSort::Addr, false), (t("Cổng"), PortSort::Port, true)];
                if show_proto {
                    cols.insert(0, (t("Giao thức"), PortSort::Proto, false));
                }
                if all {
                    cols.push((t("Đầu xa"), PortSort::Remote, false));
                    cols.push((t("Trạng thái"), PortSort::State, false));
                }
                cols.push(("PID", PortSort::Pid, true));
                cols.push((t("Tên tiến trình"), PortSort::Name, false));
                for (label, key, right) in cols {
                    h.col(|ui| {
                        // Clear of the right-aligned column before it, as the cells are.
                        if matches!(key, PortSort::Remote | PortSort::Name) {
                            ui.add_space(8.0);
                        }
                        if head(ui, p, label, by == key, desc, right) {
                            sort_click = Some(key);
                        }
                    });
                }
            })
            .body(|body| {
                body.rows(28.0, rows.len(), |mut row| {
                    let x = rows[row.index()];
                    if show_proto {
                        row.col(|ui| {
                            ui.label(RichText::new(proto_name(x.proto, x.v6)).size(12.0).color(if x.proto == Proto::Tcp { p.accent } else { PURPLE }));
                        });
                    }
                    row.col(|ui| {
                        let r = ui.add(egui::Label::new(RichText::new(&x.addr).monospace().size(12.5)).truncate().selectable(false));
                        let scope = match bind_scope(&x.addr) {
                            Scope::Any => t("mọi giao diện"),
                            Scope::Loopback => t("chỉ máy này"),
                            Scope::Specific => "",
                        };
                        // The narrow column has no room for it: it was cut in the middle of a word.
                        if show_scope && !scope.is_empty() {
                            ui.label(RichText::new(scope).size(11.0).color(p.fg3));
                        } else if !scope.is_empty() {
                            r.on_hover_text(format!("{} · {scope}", x.addr));
                        }
                    });
                    row.col(|ui| right_label(ui, RichText::new(x.port.to_string()).monospace().family(crate::theme::semibold())));
                    if all {
                        row.col(|ui| {
                            let r = x.remote.as_ref().map_or_else(String::new, |r| endpoint(&r.0, x.v6, r.1));
                            ui.add_space(8.0);
                            ui.add(egui::Label::new(RichText::new(r).monospace().size(12.5).color(p.fg2)).truncate().selectable(false));
                        });
                        row.col(|ui| {
                            let st = if x.proto != Proto::Udp { tcp_state(x.state) } else if show_proto { "" } else { "UDP" };
                            ui.label(RichText::new(st).size(11.5).color(if x.state == TCP_LISTEN { kit::ok_text(p) } else { p.fg2 }));
                        });
                    }
                    row.col(|ui| right_label(ui, RichText::new(x.pid.to_string()).monospace().color(p.fg2)));
                    row.col(|ui| {
                        ui.add_space(8.0);
                        let name = if x.name.is_empty() { t("(không rõ)") } else { x.name.as_str() };
                        ui.add(egui::Label::new(name).truncate().selectable(false));
                    });
                    let r = row.response();
                    if r.secondary_clicked() {
                        target = Some((x.clone(), s.procs.iter().find(|o| o.pid == x.pid).cloned()));
                    }
                    r.context_menu(|ui| {
                        let Some((x, _)) = &target else { return };
                        if ui.button(t("Sao chép địa chỉ")).clicked() {
                            copy = Some(endpoint(&x.addr, x.v6, x.port));
                            ui.close();
                        }
                        if ui.button(t("Sao chép PID")).clicked() {
                            copy = Some(x.pid.to_string());
                            ui.close();
                        }
                        if let Some(url) = local_url(x) {
                            ui.separator();
                            if ui.button(tf(format!("Mở {url} trong trình duyệt"))).clicked() {
                                browse = Some(url.clone());
                                ui.close();
                            }
                            if ui.button(t("Sao chép URL")).clicked() {
                                copy = Some(url);
                                ui.close();
                            }
                        }
                        ui.separator();
                        if ui.button(t("Xem tiến trình")).clicked() {
                            menu = Some(MenuAct::Ports);
                            ui.close();
                        }
                        if ui.button(RichText::new(t("Dừng tiến trình…")).color(kit::bad_text(p))).clicked() {
                            menu = Some(MenuAct::End);
                            ui.close();
                        }
                    });
                });
            });
            });
            if let Some(c) = copy {
                ui.ctx().copy_text(c);
                kit::toast(ui.ctx(), kit::Kind::Ok, t("Đã sao chép"));
            }
            if let Some(url) = browse {
                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            }
            if let Some(k) = sort_click {
                if k == by {
                    self.port_sort = k;
                    self.port_desc = !self.port_desc;
                } else {
                    self.port_sort = k;
                    self.port_desc = false;
                }
            }
            let owner = target.as_ref().and_then(|t| t.1.as_ref()).and_then(|o| find_same(&s.procs, o.pid, o.created, &o.name)).map(|o| o.pid);
            self.menu_port = target;
            match (menu, owner) {
                (Some(_), None) => kit::toast(ui.ctx(), kit::Kind::Info, t("Tiến trình không còn chạy.")),
                (Some(MenuAct::End), Some(pid)) => end = Some(pid),
                (Some(MenuAct::Ports), Some(pid)) => {
                    // From a port to its process.
                    self.tab = Tab::Procs;
                    self.pfilter.clear();
                    self.collapsed.clear();
                    self.sel = Some(pid);
                    self.scroll_sel = true;
                }
                (None, _) => {}
            }
        }
        if let Some(pid) = end {
            self.ask_end(s, pid);
        }
    }

    // ----- startup apps -----

    fn reload_startup(&mut self, ctx: &egui::Context) {
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        let _ = std::thread::Builder::new().name("tb-sysmon-startup".into()).spawn(move || {
            let _ = tx.send(read_startup());
            ctx.request_repaint();
        });
        self.startup_rx = Some(rx);
    }

    /// The programs Windows starts at sign-in. Read-only: turning one on or off is left to
    /// Windows' own Settings page.
    fn startup_ui(&mut self, ui: &mut egui::Ui, p: &Palette, s: Option<&Snap>) {
        let ctx = ui.ctx().clone();
        if let Some(rx) = &self.startup_rx {
            match rx.try_recv() {
                Ok(v) => {
                    self.startup = Some(Arc::new(v));
                    self.startup_rx = None;
                    self.start_sel = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.startup_rx = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        if self.startup.is_none() && self.startup_rx.is_none() {
            self.reload_startup(&ctx);
        }
        if self.confirm.is_none() && ui.input(|i| i.key_pressed(egui::Key::F5)) && self.startup_rx.is_none() {
            self.reload_startup(&ctx);
        }
        let busy = self.startup_rx.is_some();
        let search_id = egui::Id::NULL.with("sysmon-startup-search");
        let q = self.qstart.trim().to_lowercase();
        let snap = self.startup.clone();
        let rows: Vec<&StartupItem> = snap
            .as_ref()
            .map(|sn| {
                sn.items
                    .iter()
                    .filter(|x| match self.start_scope {
                        ScopeFilter::All => true,
                        ScopeFilter::User => x.scope == StartScope::User,
                        ScopeFilter::Machine => x.scope == StartScope::Machine,
                    })
                    .filter(|x| startup_matches(x, &q))
                    .collect()
            })
            .unwrap_or_default();
        let shown_by = (self.qstart.clone(), self.start_scope);
        bar_row(ui, true, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            let gap = ui.spacing().item_spacing.x;
            let need = btn_w(ui, t("Cài đặt khởi động")) + 30.0 + 14.0 + 2.0 * gap;
            let rest = seg_w(ui, &[t("Tất cả"), t("Người dùng"), t("Toàn máy")]) + 240.0 + 14.0 + need + 4.0 * gap;
            let w = search_w(ui.available_width(), rest, 340.0);
            let focus = std::mem::take(&mut self.focus_search);
            search_box(ui, p, Some(search_id), &mut self.qstart, t("Tên, lệnh hoặc nơi đăng ký… (Ctrl+F)"), w, focus);
            kit::seg(ui, p, &mut self.start_scope, &[(ScopeFilter::All, t("Tất cả")), (ScopeFilter::User, t("Người dùng")), (ScopeFilter::Machine, t("Toàn máy"))]);
            if let Some(sn) = &snap {
                let off = sn.items.iter().filter(|x| !x.enabled).count();
                ui.label(RichText::new(tf(format!("{} / {} mục · {off} đang tắt · đọc lúc {}", rows.len(), sn.items.len(), sn.at))).size(12.0).color(p.fg3));
            }
            crate::icons::show(ui, "keyboard", 14.0, p.fg3).on_hover_text(t("Phím tắt:\nCtrl+F  tìm\n↑ / ↓  chọn dòng\nCtrl+C  sao chép lệnh của dòng đang chọn\nF5  đọc lại\nChuột phải một dòng để sao chép hoặc mở thư mục"));
            trailing(ui, need, |ui| {
                ui.add_enabled_ui(!busy, |ui| {
                    if kit::btn(ui, p, "refresh", "").on_hover_text(t("Đọc lại (F5)")).clicked() {
                        self.reload_startup(&ctx);
                    }
                });
                if kit::btn(ui, p, "external", t("Cài đặt khởi động"))
                    .on_hover_text(t("Trang này chỉ xem. Bật / tắt ứng dụng khởi động trong Cài đặt Windows › Ứng dụng › Khởi động."))
                    .clicked()
                {
                    if let Err(e) = std::process::Command::new("explorer.exe").arg("ms-settings:startupapps").spawn() {
                        kit::toast(&ctx, kit::Kind::Error, tf(format!("Không mở được Cài đặt: {e}")));
                    }
                }
                if busy {
                    ui.add(egui::Spinner::new().size(14.0).color(p.accent));
                }
            });
        });
        // The selection is a row number: under another filter it would be another program, and
        // Ctrl+C would copy that one's command.
        if shown_by != (self.qstart.clone(), self.start_scope) {
            self.start_sel = None;
        }
        ui.add_space(6.0);
        let Some(sn) = snap.as_ref() else {
            kit::loading(ui, p, t("Đang đọc danh sách khởi động…"));
            return;
        };
        for e in &sn.errors {
            ui.label(RichText::new(tf(format!("Không đọc được: {e}"))).size(12.0).color(kit::bad_text(p)));
        }
        if rows.is_empty() {
            if sn.items.is_empty() {
                kit::empty_state(ui, p, "ok", t("Không có ứng dụng khởi động nào"), t("Không có mục nào trong Run, RunOnce hay thư mục Startup."), |_| {});
            } else {
                kit::empty_state(ui, p, "search", t("Không có mục nào khớp"), t("Thử từ khoá khác hoặc chọn \"Tất cả\"."), |ui| {
                    if kit::btn(ui, p, "x", t("Xoá bộ lọc")).clicked() {
                        self.qstart.clear();
                        self.start_scope = ScopeFilter::All;
                    }
                });
            }
            return;
        }
        // Keyboard: ↑/↓ move the selection, Ctrl+C copies its command.
        let focus = ui.ctx().memory(|m| m.focused());
        let mut scroll_to = None;
        if focus.is_none_or(|f| f == search_id) {
            let (up, down) = ui.input(|i| (i.key_pressed(egui::Key::ArrowUp), i.key_pressed(egui::Key::ArrowDown)));
            if up || down {
                let i = match (self.start_sel.filter(|&i| i < rows.len()), down) {
                    (None, _) => 0,
                    (Some(i), true) => (i + 1).min(rows.len() - 1),
                    (Some(i), false) => i.saturating_sub(1),
                };
                self.start_sel = Some(i);
                scroll_to = Some(i);
            }
        }
        if focus.is_none() && ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy))) {
            if let Some(x) = self.start_sel.and_then(|i| rows.get(i)) {
                ctx.copy_text(x.command.clone());
                kit::toast(&ctx, kit::Kind::Ok, t("Đã sao chép lệnh"));
            }
        }
        let procs: &[Proc] = s.map_or(&[], |s| s.procs.as_slice());
        let wide = ui.available_width() >= 760.0;
        let mut click = None;
        let mut copy: Option<(String, &'static str)> = None;
        let mut reveal: Option<String> = None;
        let start_sel = self.start_sel;
        let mut target = self.menu_start.take();
        table_min(ui, "startup", 470.0, |ui| {
        let mut tb = TableBuilder::new(ui)
            .id_salt("sysmon-startup")
            .striped(true)
            .sense(egui::Sense::click())
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .column(Column::initial(if wide { 200.0 } else { 150.0 }).at_least(100.0).resizable(true).clip(true))
            .column(Column::exact(64.0))
            .column(Column::exact(96.0));
        if wide {
            tb = tb.column(Column::initial(190.0).at_least(90.0).resizable(true).clip(true));
        }
        tb = tb.column(Column::remainder().at_least(80.0).clip(true));
        if let Some(i) = scroll_to {
            tb = tb.scroll_to_row(i, Some(egui::Align::Center));
        }
        tb.header(28.0, |mut h| {
            let mut cols = vec![t("Tên"), t("Trạng thái"), t("Đang chạy")];
            if wide {
                cols.push(t("Nơi đăng ký"));
            }
            cols.push(t("Lệnh"));
            for c in cols {
                h.col(|ui| {
                    ui.label(RichText::new(c).size(12.5).family(crate::theme::semibold()).color(p.fg2));
                });
            }
        })
        .body(|body| {
            body.rows(28.0, rows.len(), |mut row| {
                let i = row.index();
                let x = rows[i];
                row.set_selected(start_sel == Some(i));
                row.col(|ui| {
                    ui.add(egui::Label::new(RichText::new(&x.name)).truncate().selectable(false));
                    if x.once {
                        ui.label(RichText::new(t("một lần")).size(11.0).color(kit::warn_text(p))).on_hover_text(t("RunOnce: chạy ở lần đăng nhập tới rồi Windows tự xoá."));
                    }
                });
                row.col(|ui| {
                    let (txt, c) = if x.enabled { (t("Bật"), kit::ok_text(p)) } else { (t("Tắt"), p.fg3) };
                    ui.label(RichText::new(txt).size(12.0).color(c));
                });
                row.col(|ui| match startup_running(x, procs) {
                    Some(pr) => {
                        ui.label(RichText::new(format!("PID {}", pr.pid)).monospace().size(12.0).color(p.accent)).on_hover_text(tf(format!("Đang chạy · CPU {:.1}% · {}", pr.cpu, size(pr.mem))));
                    }
                    None => {
                        ui.label(RichText::new("—").color(p.fg3));
                    }
                });
                if wide {
                    row.col(|ui| {
                        let sc = match x.scope {
                            StartScope::User => t("Người dùng"),
                            StartScope::Machine => t("Toàn máy"),
                        };
                        ui.add(egui::Label::new(RichText::new(format!("{sc} · {}", x.location)).size(12.0).color(p.fg2)).truncate().selectable(false));
                    });
                }
                row.col(|ui| {
                    ui.add_space(4.0);
                    let col = if x.exe_exists || x.exe.is_empty() { p.fg3 } else { kit::bad_text(p) };
                    let r = ui.add(egui::Label::new(RichText::new(&x.command).monospace().size(11.5).color(col)).truncate().selectable(false));
                    if !x.exe_exists && !x.exe.is_empty() {
                        r.on_hover_text(tf(format!("Không tìm thấy tệp: {}", x.exe)));
                    }
                });
                let r = row.response();
                if r.clicked() {
                    click = Some(i);
                }
                if r.secondary_clicked() {
                    target = Some(x.clone());
                }
                r.context_menu(|ui| {
                    let Some(x) = &target else { return };
                    if ui.button(t("Sao chép tên")).clicked() {
                        copy = Some((x.name.clone(), t("Đã sao chép tên")));
                        ui.close();
                    }
                    if ui.button(t("Sao chép lệnh")).clicked() {
                        copy = Some((x.command.clone(), t("Đã sao chép lệnh")));
                        ui.close();
                    }
                    if ui.button(t("Sao chép nơi đăng ký")).clicked() {
                        copy = Some((x.location.clone(), t("Đã sao chép")));
                        ui.close();
                    }
                    if x.exe_exists {
                        ui.separator();
                        if ui.button(t("Mở thư mục chứa")).clicked() {
                            reveal = Some(x.exe.clone());
                            ui.close();
                        }
                    }
                });
            });
        });
        });
        self.menu_start = target;
        if let Some(i) = click {
            self.start_sel = Some(i);
        }
        if let Some((text, msg)) = copy {
            ctx.copy_text(text);
            kit::toast(&ctx, kit::Kind::Ok, msg);
        }
        if let Some(path) = reveal {
            reveal_in_explorer(&ctx, &path);
        }
    }

    // ----- End process -----

    fn ask_end(&mut self, s: &Snap, pid: u32) {
        let Some(x) = s.procs.iter().find(|x| x.pid == pid) else { return };
        let mut ports: Vec<String> = s.ports.iter().filter(|o| o.pid == pid && o.listening()).map(|o| format!("{} {}", proto_name(o.proto, false), o.port)).collect();
        ports.sort();
        ports.dedup();
        self.confirm = Some(Confirm {
            pid,
            name: x.name.clone(),
            path: x.path.clone(),
            created: x.created,
            mem: x.mem,
            cpu: x.cpu,
            ports,
            refuse: protect_reason(pid, &x.name, std::process::id()),
            err: None,
        });
    }

    fn confirm_ui(&mut self, ctx: &egui::Context, p: &Palette, sh: &Shared, s: &Snap) {
        let Some(c) = self.confirm.as_mut() else { return };
        // The process may be gone by itself meanwhile.
        let alive = find_same(&s.procs, c.pid, c.created, &c.name).is_some();
        let mut answer = None;
        let m = egui::Modal::new(egui::Id::NULL.with("sysmon-end")).frame(egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18)).show(ctx, |ui| {
            ui.set_width(460.0_f32.min(ctx.content_rect().width() - 60.0));
            ui.label(RichText::new(if c.refuse.is_some() { t("Không thể dừng tiến trình này") } else { t("Dừng tiến trình?") }).family(crate::theme::semibold()).size(15.0));
            ui.add_space(8.0);
            egui::Frame::new().fill(p.bg2).corner_radius(6).inner_margin(10).show(ui, |ui| {
                ui.set_width(ui.available_width());
                // Wrapped: a long name pushed the PID out of the dialog.
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&c.name).family(crate::theme::semibold()).size(14.0));
                    ui.label(RichText::new(format!("PID {}", c.pid)).monospace().color(p.fg2));
                });
                if !c.path.is_empty() {
                    ui.add(egui::Label::new(RichText::new(&c.path).monospace().size(11.5).color(p.fg3)).wrap());
                }
                ui.label(RichText::new(tf(format!("CPU {:.1}% · Bộ nhớ {}", c.cpu, size(c.mem)))).size(12.0).color(p.fg2));
                // A process started seconds ago is likely the one just launched; one that has run
                // for days may hold work.
                if let Some(age) = age_ms(c.created, filetime_now()) {
                    ui.label(RichText::new(tf(format!("Đã chạy {}", fmt_uptime(age)))).size(12.0).color(p.fg2));
                }
                if !c.ports.is_empty() {
                    ui.label(RichText::new(tf(format!("Đang nghe: {}", c.ports.join(", ")))).size(12.0).color(p.fg2));
                }
            });
            ui.add_space(10.0);
            if let Some(why) = c.refuse {
                ui.label(RichText::new(t(why)).color(kit::bad_text(p)));
            } else if !alive {
                ui.label(RichText::new(t("Tiến trình này đã thoát.")).color(p.fg2));
            } else {
                ui.label(RichText::new(t("Tiến trình bị dừng ngay lập tức; dữ liệu chưa lưu của nó sẽ mất.")).color(p.fg2));
            }
            if let Some(e) = &c.err {
                ui.add_space(4.0);
                ui.label(RichText::new(e).color(kit::bad_text(p)));
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if c.refuse.is_none() && alive {
                    if kit::danger_btn(ui, p, "stop", t("Dừng tiến trình")).clicked() {
                        answer = Some(true);
                    }
                }
                let close = if c.refuse.is_some() || !alive { t("Đóng") } else { t("Huỷ") };
                if kit::btn(ui, p, "", close).clicked() {
                    answer = Some(false);
                }
            });
        });
        if m.should_close() && answer.is_none() {
            answer = Some(false);
        }
        match answer {
            Some(true) => {
                // `kill` first makes sure the PID is still the process this dialog names.
                if let Some(why) = protect_reason(c.pid, &c.name, std::process::id()) {
                    c.refuse = Some(why);
                    return;
                }
                // Never from a screenshot run.
                let res = if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() { Err(t("Không ghi trong chế độ chụp màn hình.").to_string()) } else { sys::kill(c.pid, c.created, &c.name) };
                match res {
                    Ok(()) => {
                        kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã dừng {} (PID {})", c.name, c.pid)));
                        if self.sel == Some(c.pid) {
                            self.sel = None;
                        }
                        self.confirm = None;
                        sh.force.store(true, Ordering::Relaxed);
                    }
                    Err(e) => c.err = Some(e),
                }
            }
            Some(false) => self.confirm = None,
            None => {}
        }
    }
}

/// Opens Explorer with `path` selected. The path goes in quotes after `/select,` as Explorer
/// expects (a whole quoted `"/select,C:\Program Files\…"` opens the Documents folder instead).
fn reveal_in_explorer(ctx: &egui::Context, path: &str) {
    #[cfg(windows)]
    let r = {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{}\"", path.replace('"', ""))).spawn()
    };
    #[cfg(not(windows))]
    let r = std::process::Command::new("xdg-open").arg(std::path::Path::new(path).parent().unwrap_or(std::path::Path::new(path))).spawn();
    if let Err(e) = r {
        kit::toast(ctx, kit::Kind::Error, tf(format!("Không mở được thư mục: {e}")));
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum MenuAct {
    End,
    Ports,
}

/// The right-click menu of a process row; copies happen here, other actions are returned.
fn proc_menu(ui: &mut egui::Ui, p: &Palette, x: &Proc) -> Option<MenuAct> {
    let mut act = None;
    if ui.button(t("Sao chép tên")).clicked() {
        ui.ctx().copy_text(x.name.clone());
        kit::toast(ui.ctx(), kit::Kind::Ok, t("Đã sao chép tên"));
        ui.close();
    }
    if ui.button(t("Sao chép PID")).clicked() {
        ui.ctx().copy_text(x.pid.to_string());
        kit::toast(ui.ctx(), kit::Kind::Ok, t("Đã sao chép PID"));
        ui.close();
    }
    if !x.path.is_empty() {
        if ui.button(t("Sao chép đường dẫn")).clicked() {
            ui.ctx().copy_text(x.path.clone());
            kit::toast(ui.ctx(), kit::Kind::Ok, t("Đã sao chép đường dẫn"));
            ui.close();
        }
        #[cfg(windows)]
        if ui.button(t("Mở thư mục chứa")).clicked() {
            reveal_in_explorer(ui.ctx(), &x.path);
            ui.close();
        }
    }
    ui.separator();
    if ui.button(t("Xem cổng và kết nối")).clicked() {
        act = Some(MenuAct::Ports);
        ui.close();
    }
    if ui.button(RichText::new(t("Dừng tiến trình…")).color(kit::bad_text(p))).clicked() {
        act = Some(MenuAct::End);
        ui.close();
    }
    act
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pr(pid: u32, name: &str, cpu: f32, mem: u64) -> Proc {
        Proc { pid, name: name.into(), path: format!("C:\\bin\\{name}"), cpu, mem, threads: pid % 7, ..Default::default() }
    }

    #[test]
    fn demo_numbers_hold_together() {
        assert!(!demo::on());
        let s = demo::build(filetime_from_unix_ms(1_700_000_000_000));
        let pids: HashSet<u32> = s.procs.iter().map(|x| x.pid).collect();
        assert_eq!(pids.len(), s.procs.len());
        assert!(s.ports.iter().all(|x| pids.contains(&x.pid)));
        assert!(s.disks.iter().all(|d| d.free < d.total));
        assert_eq!(s.cpu_hist.len(), HIST);
        // The states open on what they promise: a used port, a free one, an end that is allowed
        // and one that is refused.
        assert!(s.ports.iter().any(|x| x.port == 3000 && x.listening()) && !s.ports.iter().any(|x| x.port == 4000));
        let name = |pid: u32| s.procs.iter().find(|x| x.pid == pid).map(|x| x.name.clone()).unwrap();
        assert_eq!(protect_reason(8080, &name(8080), 1), None);
        assert!(protect_reason(1204, &name(1204), 1).is_some());
        assert_eq!(demo::startup().items.iter().filter(|x| !x.enabled).count(), 1);
    }

    fn po(proto: Proto, port: u16, pid: u32, name: &str, state: u32) -> Port {
        Port { proto, v6: false, addr: "0.0.0.0".into(), port, remote: None, state, pid, name: name.into() }
    }

    #[test]
    fn cards_fill_the_row_exactly() {
        for (avail, n) in [(1596.0f32, 3usize), (750.0, 3), (749.0, 2), (500.0, 2), (499.0, 1)] {
            let (k, w) = card_grid(avail);
            assert_eq!(k, n, "{avail}");
            let total = (w + 26.0) * n as f32 + CARD_GAP * (n - 1) as f32;
            assert!((total - avail).abs() < 0.01, "{avail}: {total}");
        }
        assert_eq!(card_grid(0.0), (1, 60.0));
    }

    #[test]
    fn startup_command_split() {
        let s = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(split_command(r#""C:\Program Files\App\app.exe" --min"#), s(r"C:\Program Files\App\app.exe", "--min"));
        assert_eq!(split_command(r"C:\Program Files\App\app.exe --tray"), s(r"C:\Program Files\App\app.exe", "--tray"));
        assert_eq!(split_command(r"C:\Tools\run.CMD"), s(r"C:\Tools\run.CMD", ""));
        assert_eq!(split_command("rundll32 shell32.dll,Control_RunDLL"), s("rundll32", "shell32.dll,Control_RunDLL"));
        assert_eq!(split_command(r#""C:\unterminated"#), s(r"C:\unterminated", ""));
        // ".exe" inside a folder name does not end the program.
        assert_eq!(split_command(r"C:\a.exed\b.exe -x"), s(r"C:\a.exed\b.exe", "-x"));
        // The earliest extension wins.
        assert_eq!(split_command(r"C:\x\go.bat C:\y\other.exe"), s(r"C:\x\go.bat", r"C:\y\other.exe"));
        assert_eq!(split_command("   "), s("", ""));
    }

    #[test]
    fn a_menu_keeps_its_process_when_the_rows_change() {
        let mut node = pr(100, "node.exe", 1.0, 1);
        node.created = 5;
        let mut chrome = pr(200, "chrome.exe", 9.0, 1);
        chrome.created = 6;
        let procs = vec![chrome.clone(), node.clone()];
        assert_eq!(find_same(&procs, 100, 5, "node.exe"), Some(&node));
        // The PID was given to a new process: neither its time nor its name match.
        let mut other = pr(100, "chrome.exe", 0.0, 1);
        other.created = 9;
        assert_eq!(find_same(&[other.clone()], 100, 5, "node.exe"), None);
        assert_eq!(find_same(&[other], 100, 0, "node.exe"), None);
        let mut newer = node.clone();
        newer.created = 9;
        assert_eq!(find_same(&[newer], 100, 5, "node.exe"), None);
        assert_eq!(find_same(&[chrome], 100, 5, "node.exe"), None);
        // Time unknown when it was picked: the name decides.
        assert_eq!(find_same(&procs, 100, 0, "NODE.EXE"), Some(&node));
    }

    #[test]
    fn a_process_is_checked_again_before_it_is_ended() {
        assert!(still_same(5, "node.exe", Some(5), ""));
        assert!(!still_same(5, "node.exe", Some(6), r"C:\n\node.exe"));
        assert!(!still_same(5, "node.exe", None, r"C:\n\node.exe"));
        assert!(still_same(0, "node.exe", Some(6), r"C:\n\Node.exe"));
        assert!(!still_same(0, "node.exe", Some(6), r"C:\n\chrome.exe"));
        assert!(!still_same(0, "node.exe", Some(6), ""));
        assert!(!still_same(0, "", None, ""));
    }

    #[cfg(windows)]
    #[test]
    fn startup_programs_without_a_folder() {
        let find = |n: &str| n.eq_ignore_ascii_case("cmd").then(|| r"C:\Windows\System32\cmd.exe".to_string());
        assert_eq!(startup_exe("cmd", find), r"C:\Windows\System32\cmd.exe");
        assert_eq!(startup_exe("nowhere.exe", find), "", "unknown, not missing");
        assert_eq!(startup_exe(r"bin\x.exe", find), "");
        assert_eq!(startup_exe(r"%NOPE%\x.exe", find), "");
        assert_eq!(startup_exe(r"C:\Gone\x.exe", find), r"C:\Gone\x.exe");
        assert_eq!(startup_exe("", find), "");
    }

    #[test]
    fn a_running_cmd_is_not_the_startup_item() {
        let mut cmd = pr(10, "cmd.exe", 0.0, 1);
        cmd.path = r"C:\Windows\System32\cmd.exe".into();
        let it = StartupItem { name: "x".into(), command: "cmd /c start y".into(), location: String::new(), scope: StartScope::User, once: false, enabled: true, exe: cmd.path.clone(), exe_exists: true };
        assert!(startup_running(&it, &[cmd]).is_none());
    }

    #[test]
    fn startup_approved_and_expand() {
        assert!(approved_enabled(&[]));
        assert!(approved_enabled(&[2, 0, 0, 0]));
        assert!(approved_enabled(&[6]));
        assert!(!approved_enabled(&[3, 0, 0, 0, 1, 2]));
        assert!(!approved_enabled(&[7]));
        let look = |n: &str| n.eq_ignore_ascii_case("LOCALAPPDATA").then(|| r"C:\Users\me\AppData\Local".to_string());
        assert_eq!(expand_pct(r"%LocalAppData%\x.exe", look), r"C:\Users\me\AppData\Local\x.exe");
        assert_eq!(expand_pct("%NOPE%\\a 100%", look), "%NOPE%\\a 100%");
    }

    #[test]
    fn startup_search_and_running() {
        let it = StartupItem {
            name: "OneDrive".into(),
            command: r#""C:\Apps\OneDrive.exe" /background"#.into(),
            location: r"HKCU\…\Run".into(),
            scope: StartScope::User,
            once: false,
            enabled: true,
            exe: r"C:\Apps\OneDrive.exe".into(),
            exe_exists: true,
        };
        assert!(startup_matches(&it, ""));
        assert!(startup_matches(&it, "onedrive"));
        assert!(startup_matches(&it, "/background"));
        assert!(startup_matches(&it, "hkcu"));
        assert!(!startup_matches(&it, "slack"));
        let mut a = pr(10, "OneDrive.exe", 0.0, 1);
        a.path = r"c:\apps\onedrive.exe".into();
        let procs = vec![pr(9, "x.exe", 0.0, 1), a];
        assert_eq!(startup_running(&it, &procs).map(|p| p.pid), Some(10));
        let none = StartupItem { exe: String::new(), ..it };
        assert!(startup_running(&none, &procs).is_none());
    }

    #[test]
    fn system_cpu_percent() {
        // 1000 ticks passed (kernel 800 of which 750 idle, user 200): 250 busy = 25 %.
        assert_eq!(sys_cpu_pct((0, 0, 0), (750, 800, 200)), 25.0);
        assert_eq!(sys_cpu_pct((100, 100, 100), (100, 100, 100)), 0.0);
        assert_eq!(sys_cpu_pct((0, 0, 0), (0, 500, 500)), 100.0);
        // Counters never run backwards, but a bad reading must not panic or go negative.
        assert_eq!(sys_cpu_pct((900, 900, 900), (0, 1000, 1000)), 100.0);
    }

    #[test]
    fn process_cpu_percent() {
        // 1 s of CPU in 1 s of wall time on 4 cores = 25 % of the machine.
        assert_eq!(proc_cpu_pct(0, 10_000_000, 10_000_000, 4), 25.0);
        assert_eq!(proc_cpu_pct(5, 5, 10_000_000, 4), 0.0);
        assert_eq!(proc_cpu_pct(10, 5, 10_000_000, 4), 0.0);
        assert_eq!(proc_cpu_pct(0, 100, 0, 4), 0.0);
        assert_eq!(proc_cpu_pct(0, 100, 10, 0), 0.0);
        assert_eq!(proc_cpu_pct(0, 1_000, 10, 1), 100.0);
    }

    #[test]
    fn port_and_address_from_mib_dwords() {
        assert_eq!(port_from_dword(u32::from_ne_bytes([0x0b, 0xb8, 0, 0])), 3000);
        assert_eq!(port_from_dword(u32::from_ne_bytes([0x00, 0x50, 0, 0])), 80);
        assert_eq!(port_from_dword(u32::from_ne_bytes([0xff, 0xff, 0, 0])), 65535);
        assert_eq!(ipv4_from_dword(u32::from_ne_bytes([127, 0, 0, 1])).to_string(), "127.0.0.1");
        assert_eq!(ipv4_from_dword(0).to_string(), "0.0.0.0");
    }

    #[test]
    fn endpoints_and_names() {
        assert_eq!(endpoint("0.0.0.0", false, 3000), "0.0.0.0:3000");
        assert_eq!(endpoint("::1", true, 5173), "[::1]:5173");
        assert_eq!(proto_name(Proto::Tcp, true), "TCPv6");
        assert_eq!(proto_name(Proto::Udp, false), "UDP");
        assert_eq!(tcp_state(2), "LISTEN");
        assert_eq!(tcp_state(5), "ESTABLISHED");
        assert_eq!(tcp_state(99), "");
        assert_eq!(bind_scope("0.0.0.0"), Scope::Any);
        assert_eq!(bind_scope("::"), Scope::Any);
        assert_eq!(bind_scope("127.0.0.1"), Scope::Loopback);
        assert_eq!(bind_scope("::1"), Scope::Loopback);
        assert_eq!(bind_scope("192.168.1.5"), Scope::Specific);
    }

    #[test]
    fn process_filter() {
        let x = pr(1234, "node.exe", 1.0, 10);
        assert!(proc_matches(&x, ""));
        assert!(proc_matches(&x, "node"));
        assert!(proc_matches(&x, "bin\\"));
        assert!(proc_matches(&x, "1234"));
        assert!(!proc_matches(&x, "123"));
        assert!(!proc_matches(&x, "python"));
    }

    #[test]
    fn process_sort() {
        let a = pr(30, "b.exe", 5.0, 100);
        let b = pr(10, "A.exe", 5.0, 300);
        let c = pr(20, "c.exe", 50.0, 200);
        let mut v = vec![&a, &b, &c];
        sort_procs(&mut v, PSort::Cpu, true);
        // Ties (a, b at 5 %) stay in PID order.
        assert_eq!(v.iter().map(|x| x.pid).collect::<Vec<_>>(), [20, 10, 30]);
        sort_procs(&mut v, PSort::Name, false);
        assert_eq!(v.iter().map(|x| x.pid).collect::<Vec<_>>(), [10, 30, 20]);
        sort_procs(&mut v, PSort::Mem, true);
        assert_eq!(v.iter().map(|x| x.pid).collect::<Vec<_>>(), [10, 20, 30]);
        sort_procs(&mut v, PSort::Pid, false);
        assert_eq!(v.iter().map(|x| x.pid).collect::<Vec<_>>(), [10, 20, 30]);
    }

    #[test]
    fn port_search() {
        let x = po(Proto::Tcp, 3000, 42, "node.exe", 2);
        assert_eq!(exact_port("3000"), Some(3000));
        assert_eq!(exact_port(" :3000 "), Some(3000));
        assert_eq!(exact_port("70000"), None);
        assert_eq!(exact_port("node"), None);
        assert_eq!(exact_port(""), None);
        assert!(port_matches(&x, ""));
        assert!(port_matches(&x, "30"));
        assert!(port_matches(&x, ":3000"));
        assert!(!port_matches(&x, "3001"));
        assert!(port_matches(&x, "42"));
        assert!(!port_matches(&x, "4"));
        assert!(port_matches(&x, "node"));
        assert!(port_matches(&x, "tcp"));
        assert!(port_matches(&x, "listen"));
        assert!(port_matches(&x, "0.0.0.0:3000"));
        let mut y = po(Proto::Tcp, 51000, 7, "chrome.exe", 5);
        y.remote = Some(("127.0.0.1".into(), 5432));
        assert!(port_matches(&y, "5432"));
        assert!(port_matches(&y, "127.0.0.1:5432"));
        assert!(!port_matches(&y, "udp"));
    }

    #[test]
    fn port_sort() {
        let a = po(Proto::Udp, 53, 9, "dns.exe", 0);
        let b = po(Proto::Tcp, 3000, 2, "node.exe", 2);
        let c = po(Proto::Tcp, 53, 5, "Alpha.exe", 2);
        let mut v = vec![&a, &b, &c];
        sort_ports(&mut v, PortSort::Port, false);
        // Same port: TCP before UDP.
        assert_eq!(v.iter().map(|x| x.pid).collect::<Vec<_>>(), [5, 9, 2]);
        sort_ports(&mut v, PortSort::Port, true);
        assert_eq!(v[0].port, 3000);
        sort_ports(&mut v, PortSort::Name, false);
        assert_eq!(v.iter().map(|x| x.pid).collect::<Vec<_>>(), [5, 9, 2]);
        sort_ports(&mut v, PortSort::Pid, false);
        assert_eq!(v.iter().map(|x| x.pid).collect::<Vec<_>>(), [2, 5, 9]);
    }

    #[test]
    fn protected_processes() {
        let own = 777;
        assert!(protect_reason(own, "anything.exe", own).is_some());
        assert!(protect_reason(10, "DevSuite.exe", own).is_some());
        assert!(protect_reason(11, "devsuite-native.exe", own).is_some());
        assert!(protect_reason(0, "[System Process]", own).is_some());
        assert!(protect_reason(4, "System", own).is_some());
        assert!(protect_reason(600, "csrss.exe", own).is_some());
        assert!(protect_reason(601, "LSASS.EXE", own).is_some());
        assert!(protect_reason(602, "svchost.exe", own).is_some());
        assert!(protect_reason(603, "node.exe", own).is_none());
        assert!(protect_reason(604, "explorer.exe", own).is_none());
    }

    #[test]
    fn history_and_uptime() {
        let mut h = Vec::new();
        for i in 0..(HIST + 5) {
            push_hist(&mut h, i as f32);
        }
        assert_eq!(h.len(), HIST);
        assert_eq!(h[0], 5.0);
        assert_eq!(*h.last().unwrap(), (HIST + 4) as f32);
        assert_eq!(fmt_uptime(3_723_000), "01:02:03");
        assert_eq!(fmt_uptime((2 * 86_400 + 4 * 3600 + 12 * 60) * 1000), "2d 04:12");
        assert_eq!(pct(1, 4), 25.0);
        assert_eq!(pct(1, 0), 0.0);
    }

    fn ifs(index: u32, mac: &[u8], rx: u32, tx: u32) -> IfSample {
        IfSample { index, mac: mac.to_vec(), rx, tx }
    }

    #[test]
    fn network_delta_counts_each_adapter_once_and_survives_wrap() {
        let mac = [1, 2, 3, 4, 5, 6];
        let prev: HashMap<u32, (u32, u32)> = [(1, (1000, 500)), (2, (1000, 500)), (3, (u32::MAX - 99, 0)), (9, (0, 0))].into_iter().collect();
        let cur = vec![
            // Two filter-layer rows of one adapter: counted once (the larger growth).
            ifs(1, &mac, 3000, 700),
            ifs(2, &mac, 2500, 900),
            // A second adapter whose rx counter wrapped: 100 + 50 bytes.
            ifs(3, &[9, 9, 9, 9, 9, 9], 50, 10),
            // No hardware address (loopback, tunnel): left out.
            ifs(9, &[], 9999, 9999),
            // New since the last sample: counts next time.
            ifs(4, &[7, 7, 7, 7, 7, 7], 5000, 5000),
        ];
        assert_eq!(if_delta(&prev, &cur), (2000 + 150, 400 + 10));
        assert_eq!(if_delta(&HashMap::new(), &cur), (0, 0));
    }

    #[test]
    fn rates_and_formatting() {
        assert_eq!(per_sec(2048, 2.0), 1024.0);
        assert_eq!(per_sec(100, 0.0), 0.0);
        assert_eq!(fmt_rate(0.0), "0 B/s");
        assert_eq!(fmt_rate(512.0), "512 B/s");
        assert_eq!(fmt_rate(1536.0), "1.5 KB/s");
        assert_eq!(fmt_rate(5.0 * 1024.0 * 1024.0), "5.0 MB/s");
        assert_eq!(fmt_rate(-3.0), "0 B/s");
        let mut r = Rates::default();
        assert_eq!(r.last(), (0.0, 0.0));
        r.push(1.0, 2.0);
        r.push(3.0, 4.0);
        assert_eq!(r.last(), (3.0, 4.0));
    }

    fn tp(pid: u32, ppid: u32, name: &str, cpu: f32, created: u64) -> Proc {
        Proc { pid, ppid, name: name.into(), cpu, created, ..Default::default() }
    }

    #[test]
    fn process_tree() {
        let procs = vec![
            tp(4, 0, "System", 0.0, 1),
            tp(100, 4, "smss.exe", 0.0, 2),
            tp(200, 999, "explorer.exe", 1.0, 10), // parent gone: a root
            tp(300, 200, "code.exe", 9.0, 20),
            tp(301, 200, "cmd.exe", 2.0, 21),
            tp(400, 300, "node.exe", 5.0, 30),
            // Its "parent" 301 started later: the PID was reused, so it is a root.
            tp(500, 301, "old.exe", 0.5, 5),
        ];
        let names = |rows: &[TreeRow]| rows.iter().map(|r| (procs[r.idx].name.as_str(), r.depth)).collect::<Vec<_>>();
        let all = tree_rows(&procs, PSort::Cpu, true, &HashSet::new(), "");
        assert_eq!(
            names(&all),
            vec![("explorer.exe", 0), ("code.exe", 1), ("node.exe", 2), ("cmd.exe", 1), ("old.exe", 0), ("System", 0), ("smss.exe", 1)]
        );
        assert_eq!(all[0].kids, 2);
        assert_eq!(all[2].kids, 0);
        // Folding code.exe hides node.exe.
        let folded = tree_rows(&procs, PSort::Cpu, true, &[300].into_iter().collect(), "");
        assert_eq!(folded.len(), all.len() - 1);
        assert!(!names(&folded).iter().any(|n| n.0 == "node.exe"));
        // A filter keeps the match and its ancestors, even through a folded branch.
        let f = tree_rows(&procs, PSort::Name, false, &[300].into_iter().collect(), "node");
        assert_eq!(names(&f), vec![("explorer.exe", 0), ("code.exe", 1), ("node.exe", 2)]);
        assert_eq!(f[0].kids, 1);
        // A self-parented process (PID 0 style) does not loop.
        let odd = vec![tp(7, 7, "loop.exe", 0.0, 1)];
        assert_eq!(tree_rows(&odd, PSort::Pid, false, &HashSet::new(), "").len(), 1);
    }

    #[test]
    fn pid_search_is_not_read_as_a_port() {
        assert_eq!(pid_query("pid:80"), Some(80));
        assert_eq!(pid_query(" PID: 80 "), Some(80));
        assert_eq!(pid_query("pid 4"), Some(4));
        assert_eq!(pid_query("pid"), None);
        assert_eq!(pid_query("pid:"), None);
        assert_eq!(pid_query("pid:x1"), None);
        assert_eq!(pid_query("pidgin"), None);
        assert_eq!(pid_query("80"), None);
        assert_eq!(pid_query("pid:99999999999"), None);
        assert_eq!(exact_port("pid:80"), None);
        let by_port = po(Proto::Tcp, 8080, 5, "java.exe", 2);
        let by_pid = po(Proto::Tcp, 443, 80, "svc.exe", 2);
        // Plain 80 matches the port prefix and the PID; pid:80 only the process.
        assert!(port_matches(&by_port, "80") && port_matches(&by_pid, "80"));
        assert!(!port_matches(&by_port, "pid:80"));
        assert!(port_matches(&by_pid, "pid:80"));
        let x = pr(1234, "node.exe", 1.0, 10);
        assert!(proc_matches(&x, "pid:1234"));
        assert!(!proc_matches(&x, "pid:123"));
    }

    #[test]
    fn ports_sort_by_address_value_and_remote() {
        let mut a = po(Proto::Tcp, 1, 1, "a", 5);
        a.addr = "10.0.0.2".into();
        let mut b = po(Proto::Tcp, 2, 2, "b", 5);
        b.addr = "9.9.9.9".into();
        let mut c = po(Proto::Tcp, 3, 3, "c", 5);
        c.addr = "::1".into();
        c.v6 = true;
        let mut v = vec![&a, &b, &c];
        sort_ports(&mut v, PortSort::Addr, false);
        assert_eq!(v.iter().map(|x| x.pid).collect::<Vec<_>>(), [2, 1, 3]);
        a.remote = Some(("192.168.1.20".into(), 443));
        b.remote = Some(("192.168.1.3".into(), 80));
        let mut v = vec![&a, &b, &c];
        sort_ports(&mut v, PortSort::Remote, false);
        // No remote first, then by address value.
        assert_eq!(v.iter().map(|x| x.pid).collect::<Vec<_>>(), [3, 2, 1]);
    }

    #[test]
    fn listen_view_falls_back_from_hidden_sort_columns() {
        assert_eq!(shown_port_sort(PortSort::Remote, false), PortSort::Port);
        assert_eq!(shown_port_sort(PortSort::State, false), PortSort::Port);
        assert_eq!(shown_port_sort(PortSort::Remote, true), PortSort::Remote);
        assert_eq!(shown_port_sort(PortSort::State, true), PortSort::State);
        for k in [PortSort::Proto, PortSort::Addr, PortSort::Port, PortSort::Pid, PortSort::Name] {
            assert_eq!(shown_port_sort(k, false), k);
        }
    }

    #[test]
    fn pid_query_is_safe_on_vietnamese_text() {
        // Multi-byte letters around byte 3 must not panic the prefix check.
        for q in ["đ", "đi", "pí:1", "ổ cứng", "píd:1", "tiến trình"] {
            assert_eq!(pid_query(q), None, "{q}");
            let x = pr(1, "a.exe", 0.0, 0);
            let _ = proc_matches(&x, q);
            let _ = port_matches(&po(Proto::Tcp, 80, 1, "a.exe", 2), q);
        }
    }

    #[test]
    fn tsv_copies() {
        let mut x = pr(7, "a\tb.exe", 12.345, 2048);
        x.path = "C:\\x\ny".into();
        let t = procs_tsv(&[&x], &["Name", "PID", "CPU", "Mem", "Threads", "Path"]);
        assert_eq!(t, "Name\tPID\tCPU\tMem\tThreads\tPath\r\na b.exe\t7\t12.3\t2048\t0\tC:\\x y");
        let mut q = po(Proto::Tcp, 5000, 9, "node.exe", 5);
        q.remote = Some(("1.2.3.4".into(), 443));
        let u = po(Proto::Udp, 53, 4, "dns.exe", 0);
        let t = ports_tsv(&[&q, &u], &["P", "A", "Port", "R", "S", "PID", "N"]);
        assert_eq!(t, "P\tA\tPort\tR\tS\tPID\tN\r\nTCP\t0.0.0.0\t5000\t1.2.3.4:443\tESTABLISHED\t9\tnode.exe\r\nUDP\t0.0.0.0\t53\t\t\t4\tdns.exe");
        assert_eq!(procs_tsv(&[], &["A", "B"]), "A\tB");
    }

    #[test]
    fn browser_urls_for_listening_ports() {
        let any = po(Proto::Tcp, 3000, 1, "node.exe", TCP_LISTEN);
        assert_eq!(local_url(&any).as_deref(), Some("http://localhost:3000"));
        let mut lo = po(Proto::Tcp, 5173, 1, "node.exe", TCP_LISTEN);
        lo.addr = "127.0.0.1".into();
        assert_eq!(local_url(&lo).as_deref(), Some("http://127.0.0.1:5173"));
        let mut v6 = po(Proto::Tcp, 8080, 1, "java.exe", TCP_LISTEN);
        (v6.addr, v6.v6) = ("::1".into(), true);
        assert_eq!(local_url(&v6).as_deref(), Some("http://[::1]:8080"));
        (v6.addr, v6.v6) = ("::".into(), true);
        assert_eq!(local_url(&v6).as_deref(), Some("http://localhost:8080"));
        let mut lan = po(Proto::Tcp, 80, 1, "x.exe", TCP_LISTEN);
        lan.addr = "192.168.1.5".into();
        assert_eq!(local_url(&lan).as_deref(), Some("http://192.168.1.5:80"));
        // Not a web server to open: UDP, connected sockets, port 0.
        assert_eq!(local_url(&po(Proto::Udp, 53, 1, "dns.exe", 0)), None);
        assert_eq!(local_url(&po(Proto::Tcp, 51000, 1, "chrome.exe", 5)), None);
        assert_eq!(local_url(&po(Proto::Tcp, 0, 1, "x.exe", TCP_LISTEN)), None);
    }

    #[test]
    fn processes_grouped_by_program() {
        let procs = vec![pr(0, "Idle", 90.0, 8), pr(10, "chrome.exe", 1.0, 100), pr(11, "Chrome.exe", 2.5, 300), pr(12, "code.exe", 4.0, 350), pr(13, "a.exe", 0.0, 350)];
        let g = group_by_name(&procs);
        assert_eq!(g.len(), 3, "the idle process is left out");
        assert_eq!(g[0], AppGroup { name: "chrome.exe".into(), count: 2, cpu: 3.5, mem: 400 });
        // Equal memory: by name.
        assert_eq!((g[1].name.as_str(), g[2].name.as_str()), ("a.exe", "code.exe"));
        assert!(group_by_name(&[]).is_empty());
        let huge = vec![pr(1, "x", 0.0, u64::MAX), pr(2, "x", 0.0, 5)];
        assert_eq!(group_by_name(&huge)[0].mem, u64::MAX);
    }

    #[test]
    fn sampling_slows_down_without_focus() {
        assert_eq!(sample_every(0, false), Duration::from_millis(500));
        assert_eq!(sample_every(1, true), Duration::from_millis(500));
        assert_eq!(sample_every(2, true), TICK);
        assert_eq!(sample_every(9, false), TICK_BG);
        // A sample repaints the page; the page must not count as hidden between two samples.
        assert!(TICK_BG > TICK && TICK_BG + Duration::from_secs(2) <= SEEN);
    }

    #[test]
    fn process_age_from_filetimes() {
        // 1970-01-01 is 11 644 473 600 s after 1601-01-01.
        assert_eq!(filetime_from_unix_ms(0), 116_444_736_000_000_000);
        assert_eq!(filetime_from_unix_ms(1), 116_444_736_000_010_000);
        let now = filetime_from_unix_ms(1_700_000_000_000);
        let created = filetime_from_unix_ms(1_700_000_000_000 - 3_723_000);
        assert_eq!(age_ms(created, now), Some(3_723_000));
        assert_eq!(fmt_uptime(age_ms(created, now).unwrap()), "01:02:03");
        assert_eq!(age_ms(0, now), None, "creation time unknown");
        assert_eq!(age_ms(now + 1, now), None, "created after now (clock change)");
        assert_eq!(age_ms(now, now), Some(0));
        assert_eq!(filetime_from_unix_ms(u64::MAX), u64::MAX, "no overflow panic");
    }

    #[test]
    fn saved_settings_parse() {
        let s = Saved { tab: Tab::Procs, psort: PSort::Mem, pdesc: false, tree: true, port_sort: PortSort::Pid, port_desc: true };
        let text = serde_json::to_string(&s).unwrap();
        assert_eq!(parse_saved(&text), s);
        // Missing fields take the defaults; junk is the default.
        assert_eq!(parse_saved(r#"{"tree":true}"#), Saved { tree: true, ..Saved::default() });
        assert_eq!(parse_saved("not json"), Saved::default());
        assert_eq!(parse_saved("\u{feff}{}"), Saved::default());
    }
}
