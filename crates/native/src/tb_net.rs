//! Toolbox page "Mạng": an IPv4 / IPv6 subnet calculator (network, broadcast, host range, masks,
//! bits, contains-check, split, address class), a DNS lookup (A / AAAA through the system
//! resolver), a TCP port check (only when asked, at most 1024 ports, 32 at a time) and this PC's
//! network adapters. Lookups, checks and the adapter list run on worker threads; recent inputs are
//! kept in native-tb-net.json.

use crate::i18n::{t, tf};
use crate::kit;
use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText, Stroke};
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

/// The most ports one check may try.
pub const MAX_PORTS: usize = 1024;
/// How many connections a check keeps in flight at once.
const CONCURRENCY: usize = 32;
/// The most subnets a split lists (the count says how many there are in all).
const MAX_SPLIT_ROWS: usize = 256;
/// How many recent inputs each field remembers.
const MAX_RECENT: usize = 8;

// ---------- addresses and networks ----------

/// An address with a prefix length: "10.1.2.3/8" keeps the host bits, `network()` drops them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Net {
    pub addr: IpAddr,
    pub prefix: u8,
}

fn ip_bits(ip: IpAddr) -> u8 {
    if ip.is_ipv4() { 32 } else { 128 }
}

fn ip_to_u128(ip: IpAddr) -> u128 {
    match ip {
        IpAddr::V4(a) => u32::from(a) as u128,
        IpAddr::V6(a) => u128::from(a),
    }
}

fn u128_to_ip(v: u128, v6: bool) -> IpAddr {
    if v6 { IpAddr::V6(Ipv6Addr::from(v)) } else { IpAddr::V4(Ipv4Addr::from(v as u32)) }
}

/// Parses one address: IPv4, IPv6 (brackets and a `%zone` are dropped).
pub fn parse_ip(s: &str) -> Result<IpAddr, String> {
    let s = s.trim();
    let s = s.strip_prefix('[').and_then(|x| x.strip_suffix(']')).unwrap_or(s);
    let s = s.split('%').next().unwrap_or(s);
    if s.is_empty() {
        return Err(t("Thiếu địa chỉ IP").to_string());
    }
    s.parse::<IpAddr>().map_err(|_| tf(format!("'{s}' không phải địa chỉ IPv4 hay IPv6 hợp lệ")))
}

/// "10" / "172.16" before a "/": the missing octets are zero (10/8 is 10.0.0.0/8).
fn pad_v4(s: &str) -> Option<String> {
    let parts: Vec<&str> = s.split('.').collect();
    if parts.len() >= 4 || parts.iter().any(|x| x.is_empty() || !x.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    let mut v: Vec<String> = parts.iter().map(|x| x.to_string()).collect();
    while v.len() < 4 {
        v.push("0".into());
    }
    Some(v.join("."))
}

/// The prefix length of a dotted IPv4 mask ("255.255.255.0" is 24); the ones must be contiguous.
pub fn mask_to_prefix(m: Ipv4Addr) -> Result<u8, String> {
    let v = u32::from(m);
    let ones = v.leading_ones();
    if v.count_ones() != ones {
        if (!v).count_ones() == (!v).leading_ones() {
            return Err(tf(format!("{m} giống wildcard mask; mặt nạ mạng là {}", Ipv4Addr::from(!v))));
        }
        return Err(tf(format!("Mặt nạ {m} không liên tục (các bit 1 phải liền nhau)")));
    }
    Ok(ones as u8)
}

/// Parses "10.0.0.0/8", "10/8", "192.168.1.7 255.255.255.0", "2001:db8::/32" or a bare address
/// (a /32 or /128).
pub fn parse_net(s: &str) -> Result<Net, String> {
    let s = s.trim();
    if s.is_empty() {
        return Err(t("Nhập một địa chỉ IP hoặc mạng, ví dụ 192.168.1.0/24").to_string());
    }
    let (a, b) = match s.split_once('/') {
        Some((a, b)) => (a.trim(), Some(b.trim())),
        None => match s.split_once(char::is_whitespace) {
            Some((a, b)) => (a.trim(), Some(b.trim())),
            None => (s, None),
        },
    };
    let addr = match (parse_ip(a), b.is_some()) {
        (Ok(ip), _) => ip,
        (Err(e), true) => match pad_v4(a).and_then(|x| x.parse::<Ipv4Addr>().ok()) {
            Some(ip) => IpAddr::V4(ip),
            None => return Err(e),
        },
        (Err(e), false) => return Err(e),
    };
    let w = ip_bits(addr);
    let prefix = match b {
        None => w,
        Some(b) => {
            let b = b.trim_start_matches('/');
            if let Ok(n) = b.parse::<u32>() {
                if n > w as u32 {
                    return Err(tf(format!("Độ dài tiền tố phải từ 0 đến {w}")));
                }
                n as u8
            } else if let (true, Ok(m)) = (addr.is_ipv4(), b.parse::<Ipv4Addr>()) {
                mask_to_prefix(m)?
            } else {
                return Err(tf(format!("'{b}' không phải độ dài tiền tố hay mặt nạ mạng")));
            }
        }
    };
    Ok(Net { addr, prefix })
}

impl Net {
    pub fn v6(&self) -> bool {
        self.addr.is_ipv6()
    }

    pub fn width(&self) -> u8 {
        ip_bits(self.addr)
    }

    fn full(&self) -> u128 {
        if self.width() == 128 { u128::MAX } else { (1u128 << self.width()) - 1 }
    }

    pub fn mask_u(&self) -> u128 {
        if self.prefix == 0 { 0 } else { (u128::MAX << (128 - self.prefix as u32)) >> (128 - self.width() as u32) }
    }

    pub fn host_mask_u(&self) -> u128 {
        !self.mask_u() & self.full()
    }

    pub fn host_bits(&self) -> u8 {
        self.width() - self.prefix
    }

    pub fn network(&self) -> IpAddr {
        u128_to_ip(ip_to_u128(self.addr) & self.mask_u(), self.v6())
    }

    /// The last address: the broadcast address of an IPv4 network.
    pub fn last(&self) -> IpAddr {
        u128_to_ip(ip_to_u128(self.addr) & self.mask_u() | self.host_mask_u(), self.v6())
    }

    pub fn mask(&self) -> IpAddr {
        u128_to_ip(self.mask_u(), self.v6())
    }

    pub fn wildcard(&self) -> IpAddr {
        u128_to_ip(self.host_mask_u(), self.v6())
    }

    /// True when the address has host bits set (it is not the network address).
    pub fn has_host_bits(&self) -> bool {
        ip_to_u128(self.addr) & self.host_mask_u() != 0
    }

    /// All addresses in the network, or None for 2^128 (::/0).
    pub fn total(&self) -> Option<u128> {
        let hb = self.host_bits() as u32;
        if hb >= 128 { None } else { Some(1u128 << hb) }
    }

    /// Usable hosts: IPv4 leaves out the network and broadcast addresses, except /31 (RFC 3021,
    /// point-to-point) and /32.
    pub fn hosts(&self) -> Option<u128> {
        let total = self.total()?;
        Some(if !self.v6() && self.prefix <= 30 { total - 2 } else { total })
    }

    pub fn first_host(&self) -> IpAddr {
        let n = ip_to_u128(self.network());
        if !self.v6() && self.prefix <= 30 { u128_to_ip(n + 1, false) } else { self.network() }
    }

    pub fn last_host(&self) -> IpAddr {
        let l = ip_to_u128(self.last());
        if !self.v6() && self.prefix <= 30 { u128_to_ip(l - 1, false) } else { self.last() }
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        ip.is_ipv4() == self.addr.is_ipv4() && ip_to_u128(ip) & self.mask_u() == ip_to_u128(self.network())
    }

    /// True when `other` lies wholly inside this network.
    pub fn contains_net(&self, other: &Net) -> bool {
        other.prefix >= self.prefix && self.contains(other.network())
    }

    /// The network in canonical form, "10.0.0.0/8".
    pub fn cidr(&self) -> String {
        format!("{}/{}", self.network(), self.prefix)
    }

    /// The `i`-th subnet of length `new_prefix` (which must be >= prefix and <= width).
    pub fn subnet(&self, new_prefix: u8, i: u128) -> Net {
        let step_bits = (self.width() - new_prefix) as u32;
        let base = ip_to_u128(self.network());
        let off = if step_bits >= 128 { 0 } else { i << step_bits };
        Net { addr: u128_to_ip(base + off, self.v6()), prefix: new_prefix }
    }

    /// How many subnets of `new_prefix` fit, or None past u128.
    pub fn subnet_count(&self, new_prefix: u8) -> Option<u128> {
        let d = (new_prefix - self.prefix) as u32;
        if d >= 128 { None } else { Some(1u128 << d) }
    }
}

/// Reads the split field: "4" (four subnets, rounded up to a power of two) or "/26" (subnets of
/// that length). Returns the new prefix length.
pub fn parse_split(s: &str, net: &Net) -> Result<u8, String> {
    let s = s.trim();
    let w = net.width();
    if let Some(p) = s.strip_prefix('/') {
        let n: u8 = p.trim().parse().map_err(|_| tf(format!("'{s}' không phải độ dài tiền tố")))?;
        if n < net.prefix || n > w {
            return Err(tf(format!("Tiền tố mới phải từ /{} đến /{w}", net.prefix)));
        }
        return Ok(n);
    }
    let n: u128 = s.parse().map_err(|_| t("Nhập số mạng con (ví dụ 4) hoặc tiền tố mới (ví dụ /26)").to_string())?;
    if n < 2 {
        return Err(t("Cần chia thành ít nhất 2 mạng con").to_string());
    }
    let bits = 128 - (n - 1).leading_zeros();
    let new = net.prefix as u32 + bits;
    if new > w as u32 {
        return Err(tf(format!("/{} không chia được thành {n} mạng con", net.prefix)));
    }
    Ok(new as u8)
}

/// The kind of address range an address falls in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Class {
    Public,
    Private,
    Loopback,
    LinkLocal,
    Cgnat,
    Multicast,
    Broadcast,
    Unspecified,
    Documentation,
    Benchmark,
    Reserved,
    UniqueLocal,
    Mapped,
    Nat64,
}

impl Class {
    pub fn label(self) -> &'static str {
        match self {
            Class::Public => t("Công cộng (Internet)"),
            Class::Private => t("Riêng (RFC 1918)"),
            Class::Loopback => t("Loopback"),
            Class::LinkLocal => t("Link-local"),
            Class::Cgnat => t("CGNAT (RFC 6598)"),
            Class::Multicast => t("Multicast"),
            Class::Broadcast => t("Broadcast"),
            Class::Unspecified => t("Không xác định / mạng này"),
            Class::Documentation => t("Dành cho tài liệu"),
            Class::Benchmark => t("Đo kiểm (RFC 2544)"),
            Class::Reserved => t("Dành riêng"),
            Class::UniqueLocal => t("Unique local (ULA, riêng)"),
            Class::Mapped => t("IPv4-mapped"),
            Class::Nat64 => t("NAT64"),
        }
    }

    /// True for ranges that are routed on the Internet.
    pub fn is_public(self) -> bool {
        self == Class::Public
    }
}

fn in_v4(ip: u32, net: [u8; 4], prefix: u32) -> bool {
    let n = u32::from(Ipv4Addr::from(net));
    let m = if prefix == 0 { 0 } else { u32::MAX << (32 - prefix) };
    ip & m == n
}

fn in_v6(ip: u128, net: u128, prefix: u32) -> bool {
    let m = if prefix == 0 { 0 } else { u128::MAX << (128 - prefix) };
    ip & m == net
}

pub fn classify(ip: IpAddr) -> Class {
    match ip {
        IpAddr::V4(a) => {
            let v = u32::from(a);
            if v == u32::MAX {
                Class::Broadcast
            } else if in_v4(v, [0, 0, 0, 0], 8) {
                Class::Unspecified
            } else if in_v4(v, [127, 0, 0, 0], 8) {
                Class::Loopback
            } else if in_v4(v, [10, 0, 0, 0], 8) || in_v4(v, [172, 16, 0, 0], 12) || in_v4(v, [192, 168, 0, 0], 16) {
                Class::Private
            } else if in_v4(v, [100, 64, 0, 0], 10) {
                Class::Cgnat
            } else if in_v4(v, [169, 254, 0, 0], 16) {
                Class::LinkLocal
            } else if in_v4(v, [192, 0, 2, 0], 24) || in_v4(v, [198, 51, 100, 0], 24) || in_v4(v, [203, 0, 113, 0], 24) {
                Class::Documentation
            } else if in_v4(v, [198, 18, 0, 0], 15) {
                Class::Benchmark
            } else if in_v4(v, [224, 0, 0, 0], 4) {
                Class::Multicast
            } else if in_v4(v, [240, 0, 0, 0], 4) || in_v4(v, [192, 0, 0, 0], 24) {
                Class::Reserved
            } else {
                Class::Public
            }
        }
        IpAddr::V6(a) => {
            let v = u128::from(a);
            if v == 0 {
                Class::Unspecified
            } else if v == 1 {
                Class::Loopback
            } else if in_v6(v, 0xffff_0000_0000, 96) {
                Class::Mapped
            } else if in_v6(v, 0x0064_ff9b << 96, 96) {
                Class::Nat64
            } else if in_v6(v, 0xfe80 << 112, 10) {
                Class::LinkLocal
            } else if in_v6(v, 0xfc00 << 112, 7) {
                Class::UniqueLocal
            } else if in_v6(v, 0xff00 << 112, 8) {
                Class::Multicast
            } else if in_v6(v, 0x2001_0db8 << 96, 32) {
                Class::Documentation
            } else if in_v6(v, 0x2000 << 112, 3) {
                Class::Public
            } else {
                Class::Reserved
            }
        }
    }
}

/// The class of a whole network, or None when its first and last addresses differ in class.
pub fn classify_net(n: &Net) -> Option<Class> {
    let a = classify(n.network());
    // A /32 broadcast is the address itself; a wider IPv4 network ending in .255 is not "broadcast".
    let b = classify(n.last());
    if a == b || (b == Class::Broadcast && a == Class::Reserved) { Some(a) } else { None }
}

/// "1,234,567".
pub fn group_digits(n: u128) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A count of addresses: the digits, and "2^n" for big IPv6 counts.
pub fn fmt_count(n: Option<u128>, bits: u8) -> String {
    match n {
        None => "2^128".into(),
        Some(v) if bits >= 32 => format!("2^{bits} = {}", group_digits(v)),
        Some(v) => group_digits(v),
    }
}

/// An IPv6 address with every group written out: "2001:0db8:0000:…".
pub fn v6_expanded(a: Ipv6Addr) -> String {
    a.segments().iter().map(|s| format!("{s:04x}")).collect::<Vec<_>>().join(":")
}

/// The address bits: IPv4 in dotted octets, IPv6 in 16-bit groups.
pub fn bit_string(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(a) => a.octets().iter().map(|o| format!("{o:08b}")).collect::<Vec<_>>().join("."),
        IpAddr::V6(a) => a.segments().iter().map(|s| format!("{s:016b}")).collect::<Vec<_>>().join(":"),
    }
}

/// The reverse-DNS name of an address ("3.2.1.10.in-addr.arpa").
pub fn ptr_name(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(a) => {
            let o = a.octets();
            format!("{}.{}.{}.{}.in-addr.arpa", o[3], o[2], o[1], o[0])
        }
        IpAddr::V6(a) => {
            let hex = format!("{:032x}", u128::from(a));
            let mut parts: Vec<String> = hex.chars().rev().map(|c| c.to_string()).collect();
            parts.push("ip6.arpa".into());
            parts.join(".")
        }
    }
}

// ---------- targets and ports ----------

/// Splits what was typed in a host field into a host and an optional port: drops a scheme, a
/// path and user info, and reads "[v6]:port" / "host:port". A bare IPv6 address has no port.
pub fn parse_target(s: &str) -> (String, Option<u16>) {
    let mut s = s.trim();
    if let Some(i) = s.find("://") {
        s = &s[i + 3..];
    }
    s = s.split(['/', '?', '#']).next().unwrap_or("");
    if let Some((_, h)) = s.rsplit_once('@') {
        s = h;
    }
    if let Some(rest) = s.strip_prefix('[') {
        if let Some((h, tail)) = rest.split_once(']') {
            let port = tail.strip_prefix(':').and_then(|p| p.parse().ok());
            return (h.to_string(), port);
        }
    }
    if s.matches(':').count() == 1 {
        let (h, p) = s.split_once(':').unwrap_or((s, ""));
        return (h.to_string(), p.parse().ok());
    }
    (s.to_string(), None)
}

/// Reads "80, 443 8000-8010": ports and ranges, in order, without repeats, at most `MAX_PORTS`.
pub fn parse_ports(s: &str) -> Result<Vec<u16>, String> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let num = |x: &str| -> Result<u16, String> {
        match x.trim().parse::<u32>() {
            Ok(n) if (1..=65535).contains(&n) => Ok(n as u16),
            _ => Err(tf(format!("'{}' không phải cổng hợp lệ (1–65535)", x.trim()))),
        }
    };
    for tok in s.split(|c: char| c == ',' || c == ';' || c.is_whitespace()).filter(|x| !x.is_empty()) {
        let (a, b) = match tok.split_once(['-', '–']) {
            Some((a, b)) => (num(a)?, num(b)?),
            None => {
                let n = num(tok)?;
                (n, n)
            }
        };
        if a > b {
            return Err(tf(format!("Khoảng {a}-{b} bị ngược")));
        }
        if (b - a) as usize + 1 > MAX_PORTS {
            return Err(tf(format!("Tối đa {MAX_PORTS} cổng mỗi lần")));
        }
        for p in a..=b {
            if seen.insert(p) {
                out.push(p);
                if out.len() > MAX_PORTS {
                    return Err(tf(format!("Tối đa {MAX_PORTS} cổng mỗi lần")));
                }
            }
        }
    }
    if out.is_empty() {
        return Err(t("Nhập cổng, ví dụ 80, 443 hoặc 8000-8010").to_string());
    }
    Ok(out)
}

/// The usual service on a well-known port.
pub fn service(port: u16) -> &'static str {
    match port {
        20 | 21 => "FTP",
        22 => "SSH",
        23 => "Telnet",
        25 | 587 | 465 => "SMTP",
        53 => "DNS",
        80 => "HTTP",
        110 => "POP3",
        135 => "MS RPC",
        139 | 445 => "SMB",
        143 | 993 => "IMAP",
        389 | 636 => "LDAP",
        443 => "HTTPS",
        1433 => "SQL Server",
        1521 => "Oracle",
        2181 => "ZooKeeper",
        2375 | 2376 => "Docker",
        3000 => "Dev server",
        3306 => "MySQL",
        3389 => "RDP",
        5000 | 8000 | 8080 | 8888 => "HTTP alt",
        5432 => "PostgreSQL",
        5601 => "Kibana",
        5672 => "AMQP",
        5900 => "VNC",
        6379 => "Redis",
        6443 => "Kubernetes API",
        8443 => "HTTPS alt",
        9000 => "MinIO / PHP-FPM",
        9092 => "Kafka",
        9200 | 9300 => "Elasticsearch",
        11211 => "Memcached",
        15672 => "RabbitMQ UI",
        27017 => "MongoDB",
        _ => "",
    }
}

const COMMON_PORTS: &str = "21, 22, 23, 25, 53, 80, 110, 143, 443, 445, 1433, 3306, 3389, 5432, 5672, 6379, 8080, 8443, 9200, 27017";

// ---------- saved inputs ----------

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, Debug)]
enum Tab {
    #[default]
    Cidr,
    Dns,
    Port,
    Local,
}

/// What the page keeps between runs (native-tb-net.json).
#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(default)]
struct Saved {
    tab: Tab,
    cidr: String,
    contains: String,
    split: String,
    dns_host: String,
    port_host: String,
    ports: String,
    timeout_ms: u32,
    open_only: bool,
    recent_cidr: Vec<String>,
    recent_dns: Vec<String>,
    recent_port_hosts: Vec<String>,
    recent_ports: Vec<String>,
}

impl Default for Saved {
    fn default() -> Self {
        Saved {
            tab: Tab::Cidr,
            cidr: "192.168.1.0/24".into(),
            contains: String::new(),
            split: String::new(),
            dns_host: String::new(),
            port_host: String::new(),
            ports: "80, 443".into(),
            timeout_ms: 1000,
            open_only: false,
            recent_cidr: Vec::new(),
            recent_dns: Vec::new(),
            recent_port_hosts: Vec::new(),
            recent_ports: Vec::new(),
        }
    }
}

fn saved_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-tb-net.json")
}

fn shot_mode() -> bool {
    std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some()
}

fn load_saved() -> Saved {
    if shot_mode() {
        return Saved::default();
    }
    std::fs::read_to_string(saved_path()).ok().and_then(|t| serde_json::from_str::<Saved>(t.trim_start_matches('\u{feff}')).ok()).unwrap_or_default()
}

/// How long the settings must stay unchanged before they are written (typing is not saved per key).
const SAVE_DEBOUNCE: Duration = Duration::from_millis(800);

/// Every save takes a number; a write whose number is not above the last one written is dropped,
/// so an older save that runs late never overwrites a newer file.
static SAVE_SEQ: AtomicU64 = AtomicU64::new(0);
static SAVE_LOCK: Mutex<u64> = Mutex::new(0);

fn next_save_seq() -> u64 {
    SAVE_SEQ.fetch_add(1, Ordering::SeqCst) + 1
}

/// Writes `text` atomically unless a save numbered `seq` or later already ran.
/// Returns whether it wrote.
fn write_if_newest(path: &std::path::Path, seq: u64, text: &str) -> bool {
    let mut last = SAVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if seq <= *last {
        return false;
    }
    *last = seq;
    crate::theme::write_atomic(path, text).is_ok()
}

/// Saves the settings: on a worker thread, or on this one when `wait` (closing the page).
fn save_saved(s: &Saved, wait: bool) {
    // A screenshot run never writes the user's settings.
    if shot_mode() {
        return;
    }
    let Ok(text) = serde_json::to_string_pretty(s) else { return };
    let seq = next_save_seq();
    let path = saved_path();
    if wait {
        write_if_newest(&path, seq, &text);
    } else {
        std::thread::spawn(move || {
            write_if_newest(&path, seq, &text);
        });
    }
}

/// When a change first seen at `dirty_since` is due to be saved: `None` if it is due now,
/// else how long to wait.
fn save_wait(dirty_since: Instant, now: Instant) -> Option<Duration> {
    let age = now.saturating_duration_since(dirty_since);
    if age >= SAVE_DEBOUNCE { None } else { Some(SAVE_DEBOUNCE - age) }
}

/// Puts `v` first in a recent list (no repeats, at most `MAX_RECENT`).
fn push_recent(list: &mut Vec<String>, v: &str) {
    let v = v.trim();
    if v.is_empty() {
        return;
    }
    list.retain(|x| x != v);
    list.insert(0, v.to_string());
    list.truncate(MAX_RECENT);
}

// ---------- jobs ----------

struct DnsResult {
    host: String,
    addrs: Vec<IpAddr>,
    ms: f64,
    err: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PortState {
    Open,
    Closed,
    Timeout,
    Error,
}

#[derive(Clone)]
struct PortRow {
    port: u16,
    state: Option<PortState>,
    ms: u32,
    err: String,
}

#[derive(Default)]
struct PortShared {
    ip: Option<IpAddr>,
    error: Option<String>,
    rows: Vec<PortRow>,
    done: usize,
    finished: bool,
    elapsed: Duration,
}

struct PortJob {
    host: String,
    shared: Arc<Mutex<PortShared>>,
    cancel: Arc<AtomicBool>,
    started: Instant,
}

#[derive(Clone, Default)]
struct Adapter {
    name: String,
    id: String,
    kind: &'static str,
    mac: String,
    dhcp: bool,
    ips: Vec<(String, String)>,
    gateways: Vec<String>,
    dhcp_server: String,
}

struct LocalInfo {
    hostname: String,
    out_v4: Option<IpAddr>,
    out_v6: Option<IpAddr>,
    adapters: Result<Vec<Adapter>, String>,
}

/// Resolves `host` through the system resolver (A and AAAA records), timed.
fn resolve(host: &str) -> DnsResult {
    let start = Instant::now();
    let r = (host, 0u16).to_socket_addrs();
    let ms = start.elapsed().as_secs_f64() * 1000.0;
    match r {
        Ok(it) => {
            let mut addrs: Vec<IpAddr> = Vec::new();
            for a in it {
                if !addrs.contains(&a.ip()) {
                    addrs.push(a.ip());
                }
            }
            // IPv4 first, then IPv6, each in the resolver's order.
            addrs.sort_by_key(|a| a.is_ipv6());
            let err = if addrs.is_empty() { Some(t("Không có bản ghi A / AAAA").to_string()) } else { None };
            DnsResult { host: host.to_string(), addrs, ms, err }
        }
        Err(e) => DnsResult { host: host.to_string(), addrs: Vec::new(), ms, err: Some(e.to_string()) },
    }
}

/// Tries one TCP connection.
fn probe(addr: SocketAddr, timeout: Duration) -> (PortState, u32, String) {
    let start = Instant::now();
    let r = TcpStream::connect_timeout(&addr, timeout);
    let ms = start.elapsed().as_millis().min(u32::MAX as u128) as u32;
    match r {
        Ok(s) => {
            let _ = s.shutdown(std::net::Shutdown::Both);
            (PortState::Open, ms, String::new())
        }
        Err(e) => match e.kind() {
            std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::ConnectionReset => (PortState::Closed, ms, String::new()),
            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => (PortState::Timeout, ms, String::new()),
            _ => (PortState::Error, ms, e.to_string()),
        },
    }
}

/// Starts a port check on worker threads: resolve, then `CONCURRENCY` workers share the list.
fn start_ports(ctx: &egui::Context, host: String, ports: Vec<u16>, timeout: Duration) -> PortJob {
    let shared = Arc::new(Mutex::new(PortShared {
        rows: ports.iter().map(|&port| PortRow { port, state: None, ms: 0, err: String::new() }).collect(),
        ..Default::default()
    }));
    let cancel = Arc::new(AtomicBool::new(false));
    let started = Instant::now();
    let (sh, cn, cx, h) = (shared.clone(), cancel.clone(), ctx.clone(), host.clone());
    std::thread::spawn(move || {
        let finish = |sh: &Arc<Mutex<PortShared>>| {
            if let Ok(mut s) = sh.lock() {
                s.finished = true;
                s.elapsed = started.elapsed();
            }
            cx.request_repaint();
        };
        let ip = match parse_ip(&h) {
            Ok(ip) => Some(ip),
            Err(_) => match (h.as_str(), 0u16).to_socket_addrs() {
                Ok(it) => {
                    let all: Vec<IpAddr> = it.map(|a| a.ip()).collect();
                    all.iter().find(|a| a.is_ipv4()).or(all.first()).copied()
                }
                Err(e) => {
                    if let Ok(mut s) = sh.lock() {
                        s.error = Some(tf(format!("Không phân giải được {h}: {e}")));
                    }
                    None
                }
            },
        };
        let Some(ip) = ip else {
            if let Ok(mut s) = sh.lock() {
                s.error.get_or_insert_with(|| tf(format!("{h} không có địa chỉ IP")));
            }
            finish(&sh);
            return;
        };
        if let Ok(mut s) = sh.lock() {
            s.ip = Some(ip);
        }
        cx.request_repaint();
        let next = Arc::new(AtomicUsize::new(0));
        let ports = Arc::new(ports);
        let workers: Vec<_> = (0..CONCURRENCY.min(ports.len()))
            .map(|_| {
                let (sh, cn, cx, next, ports) = (sh.clone(), cn.clone(), cx.clone(), next.clone(), ports.clone());
                std::thread::spawn(move || loop {
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    if i >= ports.len() || cn.load(Ordering::SeqCst) {
                        break;
                    }
                    let (state, ms, err) = probe(SocketAddr::new(ip, ports[i]), timeout);
                    if let Ok(mut s) = sh.lock() {
                        let row = &mut s.rows[i];
                        row.state = Some(state);
                        row.ms = ms;
                        row.err = err;
                        s.done += 1;
                    }
                    cx.request_repaint();
                })
            })
            .collect();
        for w in workers {
            let _ = w.join();
        }
        finish(&sh);
    });
    PortJob { host, shared, cancel, started }
}

/// The IP this PC uses to reach the Internet: a UDP "connect" only asks the routing table, it
/// sends nothing.
fn outbound(target: &str, bind: &str) -> Option<IpAddr> {
    let s = std::net::UdpSocket::bind(bind).ok()?;
    s.connect(target).ok()?;
    s.local_addr().ok().map(|a| a.ip())
}

fn local_info() -> LocalInfo {
    LocalInfo {
        hostname: std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_default(),
        out_v4: outbound("8.8.8.8:53", "0.0.0.0:0"),
        out_v6: outbound("[2001:4860:4860::8888]:53", "[::]:0"),
        adapters: adapters(),
    }
}

#[cfg(windows)]
fn adapters() -> Result<Vec<Adapter>, String> {
    use windows::Win32::NetworkManagement::IpHelper::{GetAdaptersInfo, IP_ADAPTER_INFO, IP_ADDR_STRING};
    const ERROR_BUFFER_OVERFLOW: u32 = 111;
    const ERROR_NO_DATA: u32 = 232;

    fn cstr(b: &[i8]) -> String {
        let bytes: Vec<u8> = b.iter().take_while(|c| **c != 0).map(|c| *c as u8).collect();
        String::from_utf8_lossy(&bytes).trim().to_string()
    }
    fn list(first: &IP_ADDR_STRING) -> Vec<(String, String)> {
        let mut out = Vec::new();
        let mut cur: *const IP_ADDR_STRING = first;
        while !cur.is_null() {
            // SAFETY: the list lives in the buffer GetAdaptersInfo filled, which outlives this walk.
            let a = unsafe { &*cur };
            let ip = cstr(&a.IpAddress.String);
            if !ip.is_empty() && ip != "0.0.0.0" {
                out.push((ip, cstr(&a.IpMask.String)));
            }
            cur = a.Next;
        }
        out
    }

    let mut size: u32 = 0;
    let r = unsafe { GetAdaptersInfo(None, &mut size) };
    if r == ERROR_NO_DATA {
        return Ok(Vec::new());
    }
    if r != ERROR_BUFFER_OVERFLOW && r != 0 {
        return Err(tf(format!("GetAdaptersInfo lỗi {r}")));
    }
    for _ in 0..4 {
        // u64 words keep the buffer aligned for IP_ADAPTER_INFO.
        let mut buf: Vec<u64> = vec![0; (size as usize).div_ceil(8) + 1];
        let head = buf.as_mut_ptr() as *mut IP_ADAPTER_INFO;
        let r = unsafe { GetAdaptersInfo(Some(head), &mut size) };
        if r == ERROR_BUFFER_OVERFLOW {
            continue;
        }
        if r == ERROR_NO_DATA {
            return Ok(Vec::new());
        }
        if r != 0 {
            return Err(tf(format!("GetAdaptersInfo lỗi {r}")));
        }
        let mut out = Vec::new();
        let mut cur: *const IP_ADAPTER_INFO = head;
        while !cur.is_null() {
            // SAFETY: a node of the list GetAdaptersInfo wrote into `buf`, alive until the loop ends.
            let a = unsafe { &*cur };
            let len = (a.AddressLength as usize).min(8);
            out.push(Adapter {
                name: cstr(&a.Description),
                id: cstr(&a.AdapterName),
                kind: match a.Type {
                    6 => "Ethernet",
                    71 => "Wi-Fi",
                    24 => "Loopback",
                    23 => "PPP",
                    131 => "Tunnel",
                    _ => "",
                },
                mac: a.Address[..len].iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join("-"),
                dhcp: a.DhcpEnabled != 0,
                ips: list(&a.IpAddressList),
                gateways: list(&a.GatewayList).into_iter().map(|x| x.0).collect(),
                dhcp_server: list(&a.DhcpServer).into_iter().map(|x| x.0).next().unwrap_or_default(),
            });
            cur = a.Next;
        }
        // Connected adapters (with an address) first.
        out.sort_by_key(|a| a.ips.is_empty());
        return Ok(out);
    }
    Err(t("Danh sách card mạng thay đổi liên tục, thử lại").to_string())
}

#[cfg(not(windows))]
fn adapters() -> Result<Vec<Adapter>, String> {
    Err(t("Chỉ có trên Windows").to_string())
}

// ---------- page ----------

pub struct State {
    s: Saved,
    last_saved: Saved,
    /// When the settings last changed without being written yet (debounced save).
    dirty_since: Option<Instant>,
    dns_rx: Option<(String, mpsc::Receiver<DnsResult>, Instant)>,
    dns: Option<DnsResult>,
    port: Option<PortJob>,
    port_err: Option<String>,
    local_rx: Option<mpsc::Receiver<LocalInfo>>,
    local: Option<LocalInfo>,
    focus_once: bool,
}

impl Default for State {
    fn default() -> Self {
        let s = load_saved();
        State { last_saved: s.clone(), s, dirty_since: None, dns_rx: None, dns: None, port: None, port_err: None, local_rx: None, local: None, focus_once: true }
    }
}

fn green(p: &Palette) -> Color32 {
    if p.dark { Color32::from_rgb(0x4c, 0xc3, 0x6a) } else { Color32::from_rgb(0x1a, 0x7f, 0x37) }
}

fn red(p: &Palette) -> Color32 {
    if p.dark { Color32::from_rgb(0xf0, 0x6a, 0x6a) } else { Color32::from_rgb(0xc4, 0x24, 0x2b) }
}

fn amber(p: &Palette) -> Color32 {
    if p.dark { Color32::from_rgb(0xe3, 0xa5, 0x3c) } else { Color32::from_rgb(0x9a, 0x60, 0x00) }
}

/// A bordered card.
fn card<R>(ui: &mut egui::Ui, p: &Palette, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(p.bg)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(8)
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

fn title(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).family(crate::theme::semibold()).size(13.0));
}

fn hint(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).size(12.0).color(p.fg3)).wrap());
}

/// A 30 px single-line monospace field.
fn field(ui: &mut egui::Ui, text: &mut String, hint: &str, width: f32) -> egui::Response {
    ui.add(
        egui::TextEdit::singleline(text)
            .font(egui::TextStyle::Monospace)
            .desired_width(width)
            .min_size(egui::vec2(0.0, 30.0))
            .align(egui::Align2::LEFT_CENTER)
            .hint_text(hint),
    )
}

fn enter(ui: &egui::Ui, r: &egui::Response) -> bool {
    r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
}

fn copy(ctx: &egui::Context, text: impl Into<String>) {
    ctx.copy_text(text.into());
    kit::toast(ctx, kit::Kind::Ok, t("Đã sao chép"));
}

/// A label / value row with a copy button; the value is monospace and cut with "…" when narrow.
fn kv(ui: &mut egui::Ui, p: &Palette, label: &str, value: &str, color: Option<Color32>) {
    ui.horizontal(|ui| {
        ui.set_min_height(26.0);
        let lw = (ui.available_width() * 0.34).clamp(88.0, 170.0);
        ui.allocate_ui_with_layout(egui::vec2(lw, 24.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_width(lw);
            ui.add(egui::Label::new(RichText::new(label).size(12.5).color(p.fg2)).truncate());
        });
        let vw = (ui.available_width() - 32.0).max(40.0);
        ui.allocate_ui_with_layout(egui::vec2(vw, 24.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_width(vw);
            let r = ui.add(egui::Label::new(RichText::new(value).monospace().color(color.unwrap_or(p.fg))).truncate());
            r.on_hover_text(value);
        });
        if kit::icon_btn(ui, p, "copy", t("Sao chép")).clicked() {
            copy(ui.ctx(), value);
        }
    });
}

/// "Gần đây:" and a chip per recent value; returns the one clicked.
fn recent_chips(ui: &mut egui::Ui, p: &Palette, list: &[String]) -> Option<String> {
    if list.is_empty() {
        return None;
    }
    let mut picked = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
        ui.label(RichText::new(t("Gần đây:")).size(12.0).color(p.fg3));
        for v in list {
            let short = kit::elide(ui, v, 220.0, 12.0);
            let b = egui::Button::new(RichText::new(short).size(12.0).monospace().color(p.fg2)).fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(10);
            if ui.add(b).on_hover_text(v).clicked() {
                picked = Some(v.clone());
            }
        }
    });
    picked
}

/// The bits of an address, network bits in the accent colour, host bits dimmed.
fn bits_view(ui: &mut egui::Ui, p: &Palette, ip: IpAddr, prefix: u8) {
    let s = bit_string(ip);
    let font = egui::FontId::monospace(12.5);
    let mut lines: Vec<egui::text::LayoutJob> = Vec::new();
    let mut job = egui::text::LayoutJob::default();
    let mut bit = 0u32;
    let mut groups = 0;
    for c in s.chars() {
        if c == ':' {
            groups += 1;
            // IPv6: four groups a line.
            if groups % 4 == 0 {
                lines.push(std::mem::take(&mut job));
                continue;
            }
        }
        let color = if c == '0' || c == '1' {
            bit += 1;
            if bit <= prefix as u32 { p.accent } else { p.fg2 }
        } else {
            p.fg3
        };
        job.append(&c.to_string(), 0.0, egui::TextFormat { font_id: font.clone(), color, ..Default::default() });
    }
    lines.push(job);
    for j in lines {
        ui.add(egui::Label::new(j).wrap());
    }
}

impl State {
    pub fn ui(&mut self, ui: &mut eframe::egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        self.poll();

        kit::toolbar_frame(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add_space(3.0);
            egui::ScrollArea::horizontal().id_salt("tb-net-tabs").show(ui, |ui| {
                ui.horizontal(|ui| {
                    let items = [(Tab::Cidr, t("IP / CIDR")), (Tab::Dns, t("Tra DNS")), (Tab::Port, t("Kiểm tra cổng")), (Tab::Local, t("Máy này"))];
                    if kit::seg(ui, p, &mut self.s.tab, &items) {
                        self.focus_once = true;
                    }
                });
            });
            ui.add_space(3.0);
        });
        let y = ui.cursor().top();
        ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, p.border));

        egui::ScrollArea::vertical().id_salt("tb-net-body").auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin::same(12)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 8.0;
                match self.s.tab {
                    Tab::Cidr => self.cidr_ui(ui, p, &ctx),
                    Tab::Dns => self.dns_ui(ui, p, &ctx),
                    Tab::Port => self.port_ui(ui, p, &ctx),
                    Tab::Local => self.local_ui(ui, p, &ctx),
                }
            });
        });
        self.focus_once = false;

        // Debounced: each change restarts the clock; the write happens off the UI thread once the
        // settings have been still for SAVE_DEBOUNCE.
        let now = Instant::now();
        if self.s != self.last_saved {
            self.last_saved = self.s.clone();
            self.dirty_since = Some(now);
        }
        if let Some(since) = self.dirty_since {
            match save_wait(since, now) {
                None => {
                    self.dirty_since = None;
                    save_saved(&self.s, false);
                }
                Some(wait) => ctx.request_repaint_after(wait),
            }
        }
    }

    fn poll(&mut self) {
        if let Some((_, rx, _)) = &self.dns_rx {
            if let Ok(r) = rx.try_recv() {
                self.dns = Some(r);
                self.dns_rx = None;
            }
        }
        if let Some(rx) = &self.local_rx {
            if let Ok(r) = rx.try_recv() {
                self.local = Some(r);
                self.local_rx = None;
            }
        }
    }

    // ----- IP / CIDR -----

    fn cidr_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        card(ui, p, |ui| {
            title(ui, t("Địa chỉ hoặc mạng"));
            let r = field(ui, &mut self.s.cidr, "192.168.1.10/24  ·  10.0.0.0 255.0.0.0  ·  2001:db8::/48", ui.available_width());
            if self.focus_once {
                r.request_focus();
            }
            if r.lost_focus() && parse_net(&self.s.cidr).is_ok() {
                push_recent(&mut self.s.recent_cidr, &self.s.cidr.clone());
            }
            if let Some(v) = recent_chips(ui, p, &self.s.recent_cidr) {
                self.s.cidr = v;
            }
        });

        let net = match parse_net(&self.s.cidr) {
            Ok(n) => n,
            Err(e) => {
                if self.s.cidr.trim().is_empty() {
                    kit::empty_state(ui, p, "globe", t("Máy tính IP / CIDR"), t("Nhập IPv4 hoặc IPv6, có tiền tố (/24) hoặc mặt nạ (255.255.255.0)."), |_| {});
                } else {
                    ui.horizontal(|ui| {
                        crate::icons::paint(ui, egui::Rect::from_min_size(ui.cursor().min, egui::vec2(16.0, 16.0)), "alert", 16.0, red(p));
                        ui.add_space(22.0);
                        ui.label(RichText::new(e).color(red(p)));
                    });
                }
                return;
            }
        };

        // Details.
        card(ui, p, |ui| {
            ui.horizontal_wrapped(|ui| {
                title(ui, &net.cidr());
                kit::badge(ui, p, if net.v6() { "IPv6" } else { "IPv4" });
                let class = classify_net(&net);
                let (label, col) = match class {
                    Some(c) => (c.label().to_string(), if c.is_public() { amber(p) } else { green(p) }),
                    None => (t("Nhiều loại địa chỉ").to_string(), p.fg2),
                };
                egui::Frame::new().fill(col.gamma_multiply(0.15)).corner_radius(9).inner_margin(egui::Margin::symmetric(7, 1)).show(ui, |ui| {
                    ui.label(RichText::new(label).size(11.5).color(col));
                });
            });
            if net.has_host_bits() {
                hint(ui, p, &tf(format!("{} là một địa chỉ trong mạng {}", net.addr, net.cidr())));
            }
            ui.add_space(2.0);
            let w = net.width();
            if net.addr != net.network() || net.prefix == w {
                kv(ui, p, t("Địa chỉ"), &net.addr.to_string(), None);
            }
            kv(ui, p, t("Mạng"), &net.network().to_string(), None);
            if net.v6() {
                kv(ui, p, t("Địa chỉ cuối"), &net.last().to_string(), None);
            } else {
                kv(ui, p, t("Broadcast"), &net.last().to_string(), None);
            }
            kv(ui, p, t("Host đầu tiên"), &net.first_host().to_string(), None);
            kv(ui, p, t("Host cuối cùng"), &net.last_host().to_string(), None);
            kv(ui, p, t("Số host dùng được"), &fmt_count(net.hosts(), net.host_bits()), None);
            kv(ui, p, t("Tổng số địa chỉ"), &fmt_count(net.total(), net.host_bits()), None);
            kv(ui, p, t("Mặt nạ mạng"), &format!("{}  (/{})", net.mask(), net.prefix), None);
            kv(ui, p, t("Wildcard mask"), &net.wildcard().to_string(), None);
            match net.addr {
                IpAddr::V4(a) => {
                    let v = u32::from(a);
                    kv(ui, p, t("Dạng số / hex"), &format!("{v}  ·  0x{v:08X}"), None);
                }
                IpAddr::V6(a) => kv(ui, p, t("Viết đầy đủ"), &v6_expanded(a), None),
            }
            kv(ui, p, t("Tên PTR"), &ptr_name(net.addr), None);
            if !net.v6() && net.prefix == 31 {
                hint(ui, p, t("/31: cả hai địa chỉ dùng được cho liên kết điểm-điểm (RFC 3021)."));
            }
            if net.v6() {
                hint(ui, p, t("IPv6 không có broadcast: mọi địa chỉ trong mạng đều tính là host."));
            }
        });

        // Bits.
        card(ui, p, |ui| {
            ui.horizontal(|ui| {
                title(ui, t("Dạng nhị phân"));
                ui.label(RichText::new(tf(format!("{} bit mạng · {} bit host", net.prefix, net.host_bits()))).size(11.5).color(p.fg3));
            });
            for (label, ip) in [(t("Địa chỉ"), net.addr), (t("Mặt nạ"), net.mask())] {
                ui.label(RichText::new(label).size(12.0).color(p.fg2));
                bits_view(ui, p, ip, net.prefix);
            }
        });

        // Contains.
        card(ui, p, |ui| {
            title(ui, t("Kiểm tra thuộc mạng"));
            field(ui, &mut self.s.contains, t("10.1.2.3  ·  10.1.0.0/16  ·  10.1.2.3 in 10.0.0.0/8"), ui.available_width());
            let q = self.s.contains.trim().to_string();
            if q.is_empty() {
                hint(ui, p, &tf(format!("Nhập một địa chỉ hoặc mạng để xem nó có nằm trong {} không.", net.cidr())));
                return;
            }
            // "X in Y" checks against Y instead of the network above.
            let (what, outer) = match q.split_once(" in ").or_else(|| q.split_once(" trong ")) {
                Some((a, b)) => (a.trim().to_string(), parse_net(b)),
                None => (q.clone(), Ok(net)),
            };
            let res = outer.and_then(|o| parse_net(&what).map(|w| (o, w)));
            match res {
                Err(e) => {
                    ui.label(RichText::new(e).color(red(p)));
                }
                Ok((outer, inner)) => {
                    let whole = inner.prefix < inner.width();
                    let shown = if whole { inner.cidr() } else { inner.addr.to_string() };
                    if outer.v6() != inner.v6() {
                        ui.label(RichText::new(tf(format!("✗ {shown} và {} khác họ địa chỉ (IPv4 / IPv6)", outer.cidr()))).color(red(p)));
                    } else if outer.contains_net(&inner) {
                        ui.label(RichText::new(tf(format!("✓ {shown} thuộc {}", outer.cidr()))).color(green(p)));
                    } else if whole && inner.contains_net(&outer) {
                        ui.label(RichText::new(tf(format!("✗ {shown} rộng hơn và chứa {}", outer.cidr()))).color(amber(p)));
                    } else if whole && outer.contains(inner.network()) {
                        ui.label(RichText::new(tf(format!("✗ {shown} chỉ giao một phần với {}", outer.cidr()))).color(amber(p)));
                    } else {
                        ui.label(RichText::new(tf(format!("✗ {shown} không thuộc {}", outer.cidr()))).color(red(p)));
                    }
                }
            }
        });

        // Split.
        card(ui, p, |ui| {
            ui.horizontal(|ui| {
                title(ui, t("Chia mạng con"));
                ui.label(RichText::new(t("số mạng con (4) hoặc tiền tố mới (/26)")).size(11.5).color(p.fg3));
            });
            let w = ui.available_width().min(220.0);
            field(ui, &mut self.s.split, "4  ·  /26", w);
            if self.s.split.trim().is_empty() {
                return;
            }
            let np = match parse_split(&self.s.split, &net) {
                Ok(n) => n,
                Err(e) => {
                    ui.label(RichText::new(e).color(red(p)));
                    return;
                }
            };
            let count = net.subnet_count(np);
            let sub0 = net.subnet(np, 0);
            let per = fmt_count(sub0.hosts(), sub0.host_bits());
            let asked: Option<u128> = self.s.split.trim().parse().ok();
            let mut info = tf(format!("{} mạng con /{np}, mỗi mạng {per} host", fmt_count(count, np - net.prefix)));
            if let (Some(a), Some(c)) = (asked, count) {
                if a != c {
                    info = tf(format!("{info} (làm tròn {a} lên {c})"));
                }
            }
            let shown = count.map(|c| c.min(MAX_SPLIT_ROWS as u128)).unwrap_or(MAX_SPLIT_ROWS as u128) as usize;
            let rows: Vec<Net> = (0..shown as u128).map(|i| net.subnet(np, i)).collect();
            ui.horizontal(|ui| {
                ui.label(RichText::new(info).size(12.5).color(p.fg2));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if kit::btn(ui, p, "copy", t("Sao chép danh sách")).clicked() {
                        copy(ctx, rows.iter().map(|n| n.cidr()).collect::<Vec<_>>().join("\n"));
                    }
                });
            });
            egui::Grid::new("tb-net-split").striped(true).num_columns(3).spacing(egui::vec2(14.0, 4.0)).show(ui, |ui| {
                for h in ["#", t("Mạng"), t("Dải host")] {
                    ui.label(RichText::new(h).size(12.0).color(p.fg3));
                }
                ui.end_row();
                for (i, n) in rows.iter().enumerate() {
                    ui.label(RichText::new((i + 1).to_string()).size(12.0).color(p.fg3));
                    let c = ui.add(egui::Label::new(RichText::new(n.cidr()).monospace()).sense(egui::Sense::click())).on_hover_text(t("Bấm để sao chép"));
                    if c.clicked() {
                        copy(ctx, n.cidr());
                    }
                    ui.label(RichText::new(format!("{} – {}", n.first_host(), n.last_host())).monospace().color(p.fg2));
                    ui.end_row();
                }
            });
            if let Some(c) = count {
                if c > shown as u128 {
                    hint(ui, p, &tf(format!("Hiện {shown} mạng con đầu, còn {} mạng con nữa.", group_digits(c - shown as u128))));
                }
            } else {
                hint(ui, p, &tf(format!("Hiện {shown} mạng con đầu.")));
            }
        });
    }

    // ----- DNS -----

    fn start_dns(&mut self, ctx: &egui::Context) {
        let (host, _) = parse_target(&self.s.dns_host);
        if host.is_empty() {
            return;
        }
        push_recent(&mut self.s.recent_dns, &host);
        let (tx, rx) = mpsc::channel();
        let (h, cx) = (host.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(resolve(&h));
            cx.request_repaint();
        });
        self.dns_rx = Some((host, rx, Instant::now()));
    }

    fn dns_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        let busy = self.dns_rx.is_some();
        card(ui, p, |ui| {
            title(ui, t("Tên miền"));
            ui.horizontal(|ui| {
                let w = (ui.available_width() - 110.0).max(120.0);
                let r = field(ui, &mut self.s.dns_host, "example.com", w);
                if self.focus_once {
                    r.request_focus();
                }
                let go = ui.add_enabled(!busy && !self.s.dns_host.trim().is_empty(), kit::primary(t("Tra cứu"), p).min_size(egui::vec2(96.0, 30.0)));
                if (go.clicked() || enter(ui, &r)) && !busy {
                    self.start_dns(ctx);
                }
            });
            if let Some(v) = recent_chips(ui, p, &self.s.recent_dns) {
                self.s.dns_host = v;
                if !busy {
                    self.start_dns(ctx);
                }
            }
            hint(ui, p, t("Dùng trình phân giải của hệ điều hành (kể cả tệp hosts và bộ nhớ đệm DNS): chỉ trả về bản ghi A và AAAA, không có MX, TXT, CNAME hay tra ngược."));
        });

        if let Some((host, _, since)) = &self.dns_rx {
            card(ui, p, |ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(14.0).color(p.accent));
                    ui.label(RichText::new(tf(format!("Đang phân giải {host}… {:.1} s", since.elapsed().as_secs_f32()))).color(p.fg2));
                });
            });
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        }
        let Some(r) = &self.dns else {
            kit::empty_state(ui, p, "search", t("Tra địa chỉ IP của một tên miền"), t("Nhập tên miền rồi nhấn Enter; có thể dán cả URL."), |_| {});
            return;
        };
        card(ui, p, |ui| {
            ui.horizontal_wrapped(|ui| {
                title(ui, &r.host);
                ui.label(RichText::new(format!("{:.1} ms", r.ms)).size(11.5).color(p.fg3));
                if !r.addrs.is_empty() {
                    let v4 = r.addrs.iter().filter(|a| a.is_ipv4()).count();
                    kit::badge(ui, p, &format!("A {v4}"));
                    kit::badge(ui, p, &format!("AAAA {}", r.addrs.len() - v4));
                }
                if !r.addrs.is_empty() {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if kit::btn(ui, p, "copy", t("Sao chép tất cả")).clicked() {
                            copy(ctx, r.addrs.iter().map(|a| a.to_string()).collect::<Vec<_>>().join("\n"));
                        }
                    });
                }
            });
            if let Some(e) = &r.err {
                ui.label(RichText::new(tf(format!("Không phân giải được: {e}"))).color(red(p)));
            }
            if parse_ip(&r.host).is_ok() {
                hint(ui, p, t("Đây đã là một địa chỉ IP nên không cần phân giải."));
            }
            for a in &r.addrs {
                let kind = if a.is_ipv4() { "A" } else { "AAAA" };
                let class = classify(*a);
                kv(ui, p, &format!("{kind} · {}", class.label()), &a.to_string(), None);
            }
        });
    }

    // ----- ports -----

    fn start_port_check(&mut self, ctx: &egui::Context) {
        self.port_err = None;
        let (host, embedded) = parse_target(&self.s.port_host);
        if host.is_empty() {
            self.port_err = Some(t("Nhập máy chủ cần kiểm tra").to_string());
            return;
        }
        if self.s.ports.trim().is_empty() {
            if let Some(port) = embedded {
                self.s.ports = port.to_string();
            }
        }
        let ports = match parse_ports(&self.s.ports) {
            Ok(v) => v,
            Err(e) => {
                self.port_err = Some(e);
                return;
            }
        };
        push_recent(&mut self.s.recent_port_hosts, &host);
        push_recent(&mut self.s.recent_ports, &self.s.ports.clone());
        let timeout = Duration::from_millis(self.s.timeout_ms.clamp(100, 10_000) as u64);
        if let Some(j) = &self.port {
            j.cancel.store(true, Ordering::SeqCst);
        }
        self.port = Some(start_ports(ctx, host, ports, timeout));
    }

    fn port_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        let running = self.port.as_ref().is_some_and(|j| !j.shared.lock().map(|s| s.finished).unwrap_or(true));
        card(ui, p, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
                ui.vertical(|ui| {
                    ui.label(RichText::new(t("Máy chủ")).size(12.0).color(p.fg2));
                    let w = (ui.available_width()).clamp(160.0, 280.0);
                    let r = field(ui, &mut self.s.port_host, "example.com  ·  10.0.0.5", w);
                    if self.focus_once {
                        r.request_focus();
                    }
                    if enter(ui, &r) && !running {
                        self.start_port_check(ctx);
                    }
                });
                ui.vertical(|ui| {
                    ui.label(RichText::new(t("Cổng")).size(12.0).color(p.fg2));
                    let w = (ui.available_width()).clamp(160.0, 320.0);
                    let r = field(ui, &mut self.s.ports, "80, 443, 8000-8010", w);
                    if enter(ui, &r) && !running {
                        self.start_port_check(ctx);
                    }
                });
            });
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
                ui.label(RichText::new(t("Chờ tối đa")).size(12.0).color(p.fg2));
                kit::seg(ui, p, &mut self.s.timeout_ms, &[(300, "0,3 s"), (1000, "1 s"), (3000, "3 s")]);
                if kit::btn(ui, p, "list", t("Cổng phổ biến")).on_hover_text(COMMON_PORTS).clicked() {
                    self.s.ports = COMMON_PORTS.into();
                }
                if running {
                    if kit::btn(ui, p, "stop", t("Dừng kiểm tra")).clicked() {
                        if let Some(j) = &self.port {
                            j.cancel.store(true, Ordering::SeqCst);
                        }
                    }
                } else {
                    let ok = !self.s.port_host.trim().is_empty();
                    if ui.add_enabled(ok, kit::primary(t("Kiểm tra"), p).min_size(egui::vec2(96.0, 30.0))).clicked() {
                        self.start_port_check(ctx);
                    }
                }
            });
            if let Some(v) = recent_chips(ui, p, &self.s.recent_port_hosts) {
                self.s.port_host = v;
            }
            if let Some(v) = recent_chips(ui, p, &self.s.recent_ports) {
                self.s.ports = v;
            }
            if let Some(e) = &self.port_err {
                ui.label(RichText::new(e).color(red(p)));
            }
            hint(ui, p, &tf(format!("Thử kết nối TCP tới từng cổng (tối đa {MAX_PORTS} cổng, {CONCURRENCY} kết nối cùng lúc). Chỉ chạy khi bạn bấm Kiểm tra; chỉ kiểm tra máy bạn được phép.")));
        });

        let Some(job) = &self.port else {
            kit::empty_state(ui, p, "zap", t("Kiểm tra cổng TCP"), t("Nhập máy chủ và cổng rồi bấm Kiểm tra."), |_| {});
            return;
        };
        let (ip, error, rows, done, finished, elapsed) = {
            let Ok(s) = job.shared.lock() else { return };
            (s.ip, s.error.clone(), s.rows.clone(), s.done, s.finished, s.elapsed)
        };
        let host = job.host.clone();
        let cancelled = job.cancel.load(Ordering::SeqCst);
        let since = job.started.elapsed();
        card(ui, p, |ui| {
            let open = rows.iter().filter(|r| r.state == Some(PortState::Open)).count();
            let closed = rows.iter().filter(|r| r.state == Some(PortState::Closed)).count();
            let tout = rows.iter().filter(|r| r.state == Some(PortState::Timeout)).count();
            ui.horizontal_wrapped(|ui| {
                title(ui, &host);
                if let Some(ip) = ip {
                    if ip.to_string() != host {
                        ui.label(RichText::new(ip.to_string()).monospace().size(12.0).color(p.fg3));
                    }
                }
                ui.label(RichText::new(tf(format!("{open} mở"))).color(green(p)));
                ui.label(RichText::new(tf(format!("{closed} đóng"))).color(p.fg2));
                ui.label(RichText::new(tf(format!("{tout} hết giờ"))).color(amber(p)));
            });
            if let Some(e) = &error {
                ui.label(RichText::new(e).color(red(p)));
                return;
            }
            if !finished {
                let f = if rows.is_empty() { 0.0 } else { done as f32 / rows.len() as f32 };
                ui.add(egui::ProgressBar::new(f).desired_width(ui.available_width()).text(format!("{done} / {} · {:.1} s", rows.len(), since.as_secs_f32())));
                ctx.request_repaint_after(Duration::from_millis(100));
            } else {
                let what = if cancelled { t("Đã dừng") } else { t("Xong") };
                ui.label(RichText::new(tf(format!("{what}: {done} / {} cổng trong {:.1} s", rows.len(), elapsed.as_secs_f32()))).size(12.0).color(p.fg3));
            }
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.s.open_only, t("Chỉ hiện cổng mở"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if open > 0 && kit::btn(ui, p, "copy", t("Sao chép cổng mở")).clicked() {
                        copy(ctx, rows.iter().filter(|r| r.state == Some(PortState::Open)).map(|r| r.port.to_string()).collect::<Vec<_>>().join(", "));
                    }
                });
            });
            egui::Grid::new("tb-net-ports").striped(true).num_columns(4).spacing(egui::vec2(16.0, 4.0)).show(ui, |ui| {
                for h in [t("Cổng"), t("Trạng thái"), t("Thời gian"), t("Dịch vụ")] {
                    ui.label(RichText::new(h).size(12.0).color(p.fg3));
                }
                ui.end_row();
                for r in &rows {
                    if self.s.open_only && r.state != Some(PortState::Open) {
                        continue;
                    }
                    ui.label(RichText::new(r.port.to_string()).monospace());
                    let (label, col) = match r.state {
                        None => (if cancelled { t("bỏ qua") } else { t("đang chờ…") }, p.fg3),
                        Some(PortState::Open) => (t("mở"), green(p)),
                        Some(PortState::Closed) => (t("đóng"), p.fg2),
                        Some(PortState::Timeout) => (t("hết giờ (bị lọc?)"), amber(p)),
                        Some(PortState::Error) => (t("lỗi"), red(p)),
                    };
                    let l = ui.label(RichText::new(label).color(col));
                    if !r.err.is_empty() {
                        l.on_hover_text(&r.err);
                    }
                    ui.label(RichText::new(if r.state.is_some() { format!("{} ms", r.ms) } else { String::new() }).size(12.0).color(p.fg3));
                    ui.label(RichText::new(service(r.port)).size(12.0).color(p.fg2));
                    ui.end_row();
                }
            });
            if self.s.open_only && open == 0 && finished {
                hint(ui, p, t("Không có cổng nào mở."));
            }
        });
    }

    // ----- this PC -----

    fn load_local(&mut self, ctx: &egui::Context) {
        let (tx, rx) = mpsc::channel();
        let cx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(local_info());
            cx.request_repaint();
        });
        self.local_rx = Some(rx);
    }

    fn local_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        if self.local.is_none() && self.local_rx.is_none() {
            self.load_local(ctx);
        }
        ui.horizontal(|ui| {
            title(ui, t("Card mạng của máy này"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add_enabled_ui(self.local_rx.is_none(), |ui| kit::btn(ui, p, "refresh", t("Làm mới"))).inner.clicked() && self.local_rx.is_none() {
                    self.load_local(ctx);
                }
            });
        });
        let Some(info) = &self.local else {
            kit::loading(ui, p, t("Đang đọc card mạng…"));
            return;
        };
        let mut open_cidr: Option<String> = None;
        card(ui, p, |ui| {
            if !info.hostname.is_empty() {
                kv(ui, p, t("Tên máy"), &info.hostname, None);
            }
            match info.out_v4 {
                Some(ip) => kv(ui, p, t("IPv4 ra Internet"), &ip.to_string(), None),
                None => kv(ui, p, t("IPv4 ra Internet"), t("không có tuyến"), Some(p.fg3)),
            }
            if let Some(ip) = info.out_v6 {
                kv(ui, p, t("IPv6 ra Internet"), &ip.to_string(), None);
            }
            hint(ui, p, t("Địa chỉ cục bộ mà máy dùng để ra ngoài, theo bảng định tuyến (không gửi gói tin nào). IP công cộng sau NAT có thể khác."));
        });
        match &info.adapters {
            Err(e) => {
                ui.label(RichText::new(e).color(red(p)));
            }
            Ok(list) if list.is_empty() => {
                kit::empty_state(ui, p, "globe", t("Không có card mạng"), t("Windows không báo card mạng IPv4 nào."), |_| {});
            }
            Ok(list) => {
                for a in list {
                    card(ui, p, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            let dim = a.ips.is_empty();
                            ui.label(RichText::new(&a.name).family(crate::theme::semibold()).size(13.0).color(if dim { p.fg2 } else { p.fg }));
                            if !a.kind.is_empty() {
                                kit::badge(ui, p, a.kind);
                            }
                            if dim {
                                kit::badge(ui, p, t("chưa có IP"));
                            }
                            kit::badge(ui, p, if a.dhcp { "DHCP" } else { t("IP tĩnh") });
                        });
                        for (ip, mask) in &a.ips {
                            let cidr = match mask.parse::<Ipv4Addr>().ok().and_then(|m| mask_to_prefix(m).ok()) {
                                Some(pfx) => format!("{ip}/{pfx}"),
                                None => ip.clone(),
                            };
                            ui.horizontal(|ui| {
                                ui.set_min_height(26.0);
                                let lw = (ui.available_width() * 0.34).clamp(88.0, 170.0);
                                ui.allocate_ui_with_layout(egui::vec2(lw, 24.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                    ui.set_min_width(lw);
                                    ui.label(RichText::new("IPv4").size(12.5).color(p.fg2));
                                });
                                ui.label(RichText::new(&cidr).monospace());
                                if let Ok(ipa) = ip.parse::<IpAddr>() {
                                    ui.label(RichText::new(classify(ipa).label()).size(11.5).color(p.fg3));
                                }
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if kit::icon_btn(ui, p, "copy", t("Sao chép")).clicked() {
                                        copy(ctx, ip.clone());
                                    }
                                    if kit::icon_btn(ui, p, "calculator", t("Mở trong máy tính CIDR")).clicked() {
                                        open_cidr = Some(cidr.clone());
                                    }
                                });
                            });
                        }
                        if !a.gateways.is_empty() {
                            kv(ui, p, t("Cổng mặc định"), &a.gateways.join(", "), None);
                        }
                        if a.dhcp && !a.dhcp_server.is_empty() {
                            kv(ui, p, t("Máy chủ DHCP"), &a.dhcp_server, None);
                        }
                        if !a.mac.is_empty() {
                            kv(ui, p, t("Địa chỉ MAC"), &a.mac, None);
                        }
                        ui.label(RichText::new(&a.id).size(11.0).color(p.fg3));
                    });
                }
            }
        }
        hint(ui, p, t("Danh sách lấy từ GetAdaptersInfo nên chỉ có IPv4. IPv6 của từng card cần GetAdaptersAddresses, mà bản build này chưa bật tính năng Win32_Networking_WinSock và Win32_NetworkManagement_Ndis của crate windows."));
        if let Some(c) = open_cidr {
            push_recent(&mut self.s.recent_cidr, &c);
            self.s.cidr = c;
            self.s.tab = Tab::Cidr;
            self.focus_once = true;
        }
    }
}

impl Drop for State {
    fn drop(&mut self) {
        if let Some(j) = &self.port {
            j.cancel.store(true, Ordering::SeqCst);
        }
        // Flush a save still waiting out the debounce (on this thread, so it lands before exit).
        if self.dirty_since.take().is_some() || self.s != self.last_saved {
            save_saved(&self.s, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(s: &str) -> Net {
        parse_net(s).unwrap()
    }

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn v4_basics() {
        let x = n("192.168.1.77/24");
        assert_eq!(x.network(), ip("192.168.1.0"));
        assert_eq!(x.last(), ip("192.168.1.255"));
        assert_eq!(x.first_host(), ip("192.168.1.1"));
        assert_eq!(x.last_host(), ip("192.168.1.254"));
        assert_eq!(x.hosts(), Some(254));
        assert_eq!(x.total(), Some(256));
        assert_eq!(x.mask(), ip("255.255.255.0"));
        assert_eq!(x.wildcard(), ip("0.0.0.255"));
        assert!(x.has_host_bits());
        assert_eq!(x.cidr(), "192.168.1.0/24");
    }

    #[test]
    fn v4_edges() {
        let a = n("10.0.0.5/32");
        assert_eq!((a.hosts(), a.first_host(), a.last_host()), (Some(1), ip("10.0.0.5"), ip("10.0.0.5")));
        let b = n("10.0.0.4/31");
        assert_eq!((b.hosts(), b.first_host(), b.last_host()), (Some(2), ip("10.0.0.4"), ip("10.0.0.5")));
        let c = n("0.0.0.0/0");
        assert_eq!(c.mask(), ip("0.0.0.0"));
        assert_eq!(c.last(), ip("255.255.255.255"));
        assert_eq!(c.hosts(), Some((1u128 << 32) - 2));
        let d = n("10.0.0.1");
        assert_eq!(d.prefix, 32);
    }

    #[test]
    fn parse_forms() {
        assert_eq!(n("10/8"), Net { addr: ip("10.0.0.0"), prefix: 8 });
        assert_eq!(n("172.16/12").network(), ip("172.16.0.0"));
        assert_eq!(n("192.168.1.7 255.255.255.0").prefix, 24);
        assert_eq!(n(" 10.0.0.0 / 16 ").prefix, 16);
        assert_eq!(n("10.0.0.0/255.255.0.0").prefix, 16);
        assert!(parse_net("10.0.0.0/33").is_err());
        assert!(parse_net("10.0.0.0 255.0.255.0").is_err());
        assert!(parse_net("10.0.0.0 0.0.0.255").unwrap_err().contains("wildcard"));
        assert!(parse_net("300.1.1.1").is_err());
        assert!(parse_net("").is_err());
        assert!(parse_net("10").is_err());
        assert_eq!(n("[fe80::1%12]").addr, ip("fe80::1"));
    }

    #[test]
    fn v6_basics() {
        let x = n("2001:db8:abcd:12::1/64");
        assert_eq!(x.network(), ip("2001:db8:abcd:12::"));
        assert_eq!(x.last(), ip("2001:db8:abcd:12:ffff:ffff:ffff:ffff"));
        assert_eq!(x.first_host(), x.network());
        assert_eq!(x.total(), Some(1u128 << 64));
        assert_eq!(x.mask(), ip("ffff:ffff:ffff:ffff::"));
        assert_eq!(n("::/0").total(), None);
        assert_eq!(n("::/0").mask(), ip("::"));
        assert_eq!(n("::1").prefix, 128);
        assert_eq!(n("::1").total(), Some(1));
        assert_eq!(v6_expanded("2001:db8::1".parse().unwrap()), "2001:0db8:0000:0000:0000:0000:0000:0001");
    }

    #[test]
    fn contains_checks() {
        let x = n("10.0.0.0/8");
        assert!(x.contains(ip("10.1.2.3")));
        assert!(!x.contains(ip("11.0.0.0")));
        assert!(!x.contains(ip("::a01:203")));
        assert!(x.contains_net(&n("10.1.0.0/16")));
        assert!(!x.contains_net(&n("10.0.0.0/7")));
        assert!(n("0.0.0.0/0").contains(ip("8.8.8.8")));
        assert!(n("2001:db8::/32").contains(ip("2001:db8:ffff::1")));
        assert!(!n("2001:db8::/32").contains(ip("2001:db9::1")));
    }

    #[test]
    fn splits() {
        let x = n("192.168.0.0/24");
        assert_eq!(parse_split("4", &x), Ok(26));
        assert_eq!(parse_split("3", &x), Ok(26));
        assert_eq!(parse_split("2", &x), Ok(25));
        assert_eq!(parse_split("/28", &x), Ok(28));
        assert!(parse_split("1", &x).is_err());
        assert!(parse_split("/23", &x).is_err());
        assert!(parse_split("512", &x).is_err());
        assert_eq!(x.subnet_count(26), Some(4));
        assert_eq!(x.subnet(26, 0).cidr(), "192.168.0.0/26");
        assert_eq!(x.subnet(26, 3).cidr(), "192.168.0.192/26");
        assert_eq!(x.subnet(26, 1).last_host(), ip("192.168.0.126"));
        let y = n("2001:db8::/32");
        assert_eq!(y.subnet(48, 1).cidr(), "2001:db8:1::/48");
        assert_eq!(n("::/0").subnet_count(128), None);
    }

    #[test]
    fn classes() {
        assert_eq!(classify(ip("10.1.2.3")), Class::Private);
        assert_eq!(classify(ip("172.31.255.1")), Class::Private);
        assert_eq!(classify(ip("172.32.0.1")), Class::Public);
        assert_eq!(classify(ip("192.168.0.1")), Class::Private);
        assert_eq!(classify(ip("127.0.0.1")), Class::Loopback);
        assert_eq!(classify(ip("169.254.10.1")), Class::LinkLocal);
        assert_eq!(classify(ip("100.64.0.1")), Class::Cgnat);
        assert_eq!(classify(ip("100.128.0.1")), Class::Public);
        assert_eq!(classify(ip("224.0.0.251")), Class::Multicast);
        assert_eq!(classify(ip("255.255.255.255")), Class::Broadcast);
        assert_eq!(classify(ip("0.0.0.0")), Class::Unspecified);
        assert_eq!(classify(ip("203.0.113.9")), Class::Documentation);
        assert_eq!(classify(ip("8.8.8.8")), Class::Public);
        assert_eq!(classify(ip("::1")), Class::Loopback);
        assert_eq!(classify(ip("fe80::1")), Class::LinkLocal);
        assert_eq!(classify(ip("fd12::1")), Class::UniqueLocal);
        assert_eq!(classify(ip("ff02::1")), Class::Multicast);
        assert_eq!(classify(ip("2001:db8::1")), Class::Documentation);
        assert_eq!(classify(ip("2606:4700::1111")), Class::Public);
        assert_eq!(classify(ip("::ffff:10.0.0.1")), Class::Mapped);
        assert_eq!(classify(ip("64:ff9b::808:808")), Class::Nat64);
        assert_eq!(classify_net(&n("10.0.0.0/8")), Some(Class::Private));
        assert_eq!(classify_net(&n("240.0.0.0/4")), Some(Class::Reserved));
        assert_eq!(classify_net(&n("0.0.0.0/0")), None);
    }

    #[test]
    fn formatting() {
        assert_eq!(group_digits(0), "0");
        assert_eq!(group_digits(1234567), "1,234,567");
        assert_eq!(group_digits(100), "100");
        assert_eq!(fmt_count(Some(254), 8), "254");
        assert_eq!(fmt_count(None, 128), "2^128");
        assert_eq!(fmt_count(Some(1 << 64), 64), "2^64 = 18,446,744,073,709,551,616");
        assert_eq!(bit_string(ip("10.0.0.255")), "00001010.00000000.00000000.11111111");
        assert_eq!(ptr_name(ip("10.1.2.3")), "3.2.1.10.in-addr.arpa");
        assert!(ptr_name(ip("2001:db8::1")).starts_with("1.0.0.0.") && ptr_name(ip("2001:db8::1")).ends_with("8.b.d.0.1.0.0.2.ip6.arpa"));
        assert_eq!(mask_to_prefix("255.255.255.252".parse().unwrap()), Ok(30));
        assert_eq!(mask_to_prefix("0.0.0.0".parse().unwrap()), Ok(0));
    }

    #[test]
    fn targets_and_ports() {
        assert_eq!(parse_target("https://user@example.com:8443/a?b"), ("example.com".into(), Some(8443)));
        assert_eq!(parse_target("example.com"), ("example.com".into(), None));
        assert_eq!(parse_target("[::1]:22"), ("::1".into(), Some(22)));
        assert_eq!(parse_target("fe80::1"), ("fe80::1".into(), None));
        assert_eq!(parse_target("  10.0.0.1:80 "), ("10.0.0.1".into(), Some(80)));
        assert_eq!(parse_ports("80, 443 22;80"), Ok(vec![80, 443, 22]));
        assert_eq!(parse_ports("8000-8003"), Ok(vec![8000, 8001, 8002, 8003]));
        assert!(parse_ports("0").is_err());
        assert!(parse_ports("65536").is_err());
        assert!(parse_ports("10-5").is_err());
        assert!(parse_ports("").is_err());
        assert!(parse_ports("1-65535").is_err());
        assert_eq!(parse_ports("1-1024").map(|v| v.len()), Ok(1024));
        assert!(parse_ports("1-1024, 2000").is_err());
        assert_eq!(service(5432), "PostgreSQL");
    }

    #[test]
    fn recent_list() {
        let mut v = Vec::new();
        for i in 0..10 {
            push_recent(&mut v, &format!("h{i}"));
        }
        push_recent(&mut v, "h5");
        push_recent(&mut v, "  ");
        assert_eq!(v.len(), MAX_RECENT);
        assert_eq!(v[0], "h5");
        assert_eq!(v.iter().filter(|x| *x == "h5").count(), 1);
    }

    #[test]
    fn save_debounce_timing() {
        let t0 = Instant::now();
        assert_eq!(save_wait(t0, t0), Some(SAVE_DEBOUNCE));
        assert_eq!(save_wait(t0, t0 + Duration::from_millis(300)), Some(Duration::from_millis(500)));
        assert_eq!(save_wait(t0, t0 + SAVE_DEBOUNCE), None);
        assert_eq!(save_wait(t0, t0 + Duration::from_secs(5)), None);
    }

    #[test]
    fn older_save_never_overwrites_newer() {
        let dir = std::env::temp_dir().join(format!("devsuite-tb-net-test-{}", std::process::id()));
        let path = dir.join("native-tb-net.json");
        let old = next_save_seq();
        let new = next_save_seq();
        assert!(write_if_newest(&path, new, "new"));
        assert!(!write_if_newest(&path, old, "old"));
        assert!(!write_if_newest(&path, new, "again"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
        let newer = next_save_seq();
        assert!(write_if_newest(&path, newer, "newer"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "newer");
        // No temp file is left next to it.
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saved_round_trip() {
        let mut s = Saved::default();
        s.tab = Tab::Port;
        s.recent_cidr = vec!["10.0.0.0/8".into()];
        let back: Saved = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
        let partial: Saved = serde_json::from_str(r#"{"cidr":"1.2.3.4"}"#).unwrap();
        assert_eq!(partial.cidr, "1.2.3.4");
        assert_eq!(partial.timeout_ms, 1000);
    }

    #[test]
    fn probe_closed_port_locally() {
        // A listener we just closed: its port refuses connections on loopback.
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        assert_eq!(probe(addr, Duration::from_secs(2)).0, PortState::Open);
        drop(l);
        let st = probe(addr, Duration::from_secs(2)).0;
        assert!(st == PortState::Closed || st == PortState::Timeout, "{st:?}");
    }
}
