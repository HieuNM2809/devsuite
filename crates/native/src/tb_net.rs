//! Toolbox page "Mạng": an IPv4 / IPv6 subnet calculator (network, broadcast, host range, masks,
//! bits, contains-check, split, address class), a DNS lookup (A / AAAA through the system
//! resolver), a TCP port check (only when asked, at most 1024 ports, 32 at a time) and this PC's
//! network adapters. Also, all local: merging networks / ranges into the fewest CIDR blocks (and
//! the smallest supernet), a URL inspector (parts, IDN / Punycode, disguised IPs, user@host and
//! homograph tricks) and an HTTP status code reference. Lookups, checks and the adapter list run
//! on worker threads, only on an explicit click; recent inputs are kept in native-tb-net.json.

use crate::i18n::{t, tf};
use crate::kit;
use crate::tb_env::{search_box, seg_w};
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
    s.parse::<IpAddr>().map_err(|_| {
        let s = clip(s, 60);
        tf(format!("'{s}' không phải địa chỉ IPv4 hay IPv6 hợp lệ"))
    })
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

/// The prefix length of an IPv6 mask written as an address ("ffff:ffff::" is 32).
pub fn mask_to_prefix_v6(m: Ipv6Addr) -> Result<u8, String> {
    let v = u128::from(m);
    let ones = v.leading_ones();
    if v.count_ones() != ones {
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
            } else if let (true, Ok(m)) = (addr.is_ipv6(), b.parse::<Ipv6Addr>()) {
                mask_to_prefix_v6(m)?
            } else if !b.is_empty() && b.bytes().all(|c| c.is_ascii_digit()) {
                // Digits that do not fit a u32 ("/99999999999").
                return Err(tf(format!("Độ dài tiền tố phải từ 0 đến {w}")));
            } else {
                let b = clip(b, 40);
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

    /// The network of the same size just before (`up` false) or after (`up` true) this one, or
    /// None past the first / last address (and for /0, which has no neighbours).
    pub fn neighbor(&self, up: bool) -> Option<Net> {
        let hb = self.host_bits() as u32;
        if hb >= self.width() as u32 {
            return None;
        }
        let size = 1u128 << hb;
        let base = ip_to_u128(self.network());
        let next = if up {
            let n = base.checked_add(size)?;
            if n > self.full() {
                return None;
            }
            n
        } else {
            base.checked_sub(size)?
        };
        Some(Net { addr: u128_to_ip(next, self.v6()), prefix: self.prefix })
    }
}

/// What an IPv6 address carries inside it: the IPv4 address of an IPv4-mapped, NAT64, 6to4 or
/// Teredo address, and the MAC address of a modified EUI-64 interface ID. Rows are (label, value);
/// the labels go through `t` when shown.
pub fn v6_embedded(a: Ipv6Addr) -> Vec<(&'static str, String)> {
    let v = u128::from(a);
    let o = a.octets();
    let v4_at = |i: usize| Ipv4Addr::new(o[i], o[i + 1], o[i + 2], o[i + 3]);
    let mut out: Vec<(&'static str, String)> = Vec::new();
    if in_v6(v, 0xffff_0000_0000, 96) {
        out.push(("IPv4 bên trong (IPv4-mapped)", v4_at(12).to_string()));
        return out;
    }
    if in_v6(v, 0x0064_ff9b << 96, 96) {
        out.push(("IPv4 bên trong (NAT64)", v4_at(12).to_string()));
        return out;
    }
    if in_v6(v, 0x2002 << 112, 16) {
        out.push(("IPv4 bên trong (6to4)", v4_at(2).to_string()));
    } else if in_v6(v, 0x2001_0000 << 96, 32) {
        // Teredo (RFC 4380): server at bits 32-63, flags, then the client's port and IPv4
        // address, both with every bit flipped.
        let port = !u16::from_be_bytes([o[10], o[11]]);
        let client = Ipv4Addr::new(!o[12], !o[13], !o[14], !o[15]);
        out.push(("Máy chủ Teredo", v4_at(4).to_string()));
        out.push(("Máy khách Teredo (IP:cổng sau NAT)", format!("{client}:{port}")));
        return out;
    }
    // Modified EUI-64: the interface ID is the MAC with ff:fe in the middle and the U/L bit flipped.
    if o[11] == 0xff && o[12] == 0xfe {
        let mac = [o[8] ^ 0x02, o[9], o[10], o[13], o[14], o[15]];
        out.push(("MAC (từ EUI-64)", mac.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")));
    }
    out
}

/// The IPv6 forms of an IPv4 address: IPv4-mapped and its 6to4 /48 prefix.
pub fn v4_as_v6(a: Ipv4Addr) -> (String, String) {
    let o = a.octets();
    let six = Ipv6Addr::new(0x2002, u16::from_be_bytes([o[0], o[1]]), u16::from_be_bytes([o[2], o[3]]), 0, 0, 0, 0, 0);
    (format!("::ffff:{a}"), format!("{six}/48"))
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
    SixToFour,
    Teredo,
    Discard,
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
            Class::SixToFour => t("6to4 (IPv6 qua IPv4)"),
            Class::Teredo => t("Teredo (IPv6 qua UDP / NAT)"),
            Class::Discard => t("Discard (RFC 6666, bị bỏ đi)"),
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
            } else if in_v4(v, [240, 0, 0, 0], 4) || in_v4(v, [192, 0, 0, 0], 24) || in_v4(v, [192, 88, 99, 0], 24) {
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
            } else if in_v6(v, 0x0100 << 112, 64) {
                Class::Discard
            } else if in_v6(v, 0x2001_0db8 << 96, 32) || in_v6(v, 0x3fff << 112, 20) {
                // 2001:db8::/32 and, since RFC 9637, 3fff::/20.
                Class::Documentation
            } else if in_v6(v, 0x2001_0002 << 96, 48) {
                Class::Benchmark
            } else if in_v6(v, 0x2001_0000 << 96, 32) {
                Class::Teredo
            } else if in_v6(v, 0x2002 << 112, 16) {
                Class::SixToFour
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

/// 2^128, which does not fit in a u128.
const TWO_POW_128: &str = "340,282,366,920,938,463,463,374,607,431,768,211,456";

/// A count of addresses: the digits, with "2^n = " in front when the count is exactly 2^bits and
/// big (32 bits or more). The usable hosts of 0.0.0.0/0 are 2^32 - 2, not 2^32, so they get only
/// the digits.
pub fn fmt_count(n: Option<u128>, bits: u8) -> String {
    match n {
        None => format!("2^128 = {TWO_POW_128}"),
        Some(v) if bits >= 32 && bits < 128 && v == 1u128 << bits => format!("2^{bits} = {}", group_digits(v)),
        Some(v) => group_digits(v),
    }
}

/// Cuts what the user typed for an error message ("abc…"), so a pasted page does not fill the view.
fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max { s.to_string() } else { format!("{}…", s.chars().take(max).collect::<String>()) }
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

/// Where the "://" after a scheme starts, or None. A "://" further on, inside a path, query or
/// user part ("a.com/?next=http://b"), does not make what comes before it a scheme.
fn scheme_end(s: &str) -> Option<usize> {
    let i = s.find("://")?;
    if s[..i].contains(['/', '?', '#', '@', '\\']) { None } else { Some(i) }
}

/// A web URL as browsers read it: (scheme as typed, what follows every "/" and "\" after the ":",
/// how many of those there were). "https:\\evil.com", "https:/evil.com" and "https:evil.com" all
/// open evil.com, so the "://" is not waited for. None for any other scheme.
fn web_scheme(s: &str) -> Option<(&str, &str, usize)> {
    let (sc, body) = s.split_once(':')?;
    if !["http", "https", "ws", "wss", "ftp"].iter().any(|x| sc.eq_ignore_ascii_case(x)) {
        return None;
    }
    let rest = body.trim_start_matches(['/', '\\']);
    Some((sc, rest, body.len() - rest.len()))
}

/// Splits what was typed in a host field into a host and an optional port: drops a scheme, a
/// path and user info, and reads "[v6]:port" / "host:port". A bare IPv6 address has no port.
pub fn parse_target(s: &str) -> (String, Option<u16>) {
    let mut s = s.trim();
    match web_scheme(s) {
        // "ftp:21" in a host field: a machine named ftp, and its port.
        Some((_, rest, 0)) if rest.starts_with(|c: char| c.is_ascii_digit()) && rest.split(['/', '?', '#', '\\']).next().is_some_and(|p| p.parse::<u16>().is_ok()) => {}
        Some((_, rest, _)) => s = rest,
        None => {
            if let Some(i) = scheme_end(s) {
                s = &s[i + 3..];
            }
        }
    }
    // Browsers read "\" as "/" here, as parse_url does: "good.com\@evil.com" goes to good.com.
    s = s.split(['/', '?', '#', '\\']).next().unwrap_or("");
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
            _ => Err(tf(format!("'{}' không phải cổng hợp lệ (1–65535)", clip(x.trim(), 30)))),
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

// ---------- merging networks ----------

const MERGE_SAMPLE: &str = "10.0.0.0/25\n10.0.0.128/25\n10.0.1.0/24\n10.0.1.77\n192.168.1.10 - 192.168.1.20\n2001:db8::/33\n2001:db8:8000::/33";

/// Links the URL tab offers as examples (each shows a different warning).
const URL_EXAMPLES: [&str; 3] = ["https://paypal.com@203.0.113.7/login", "http://0x7f.1:8080/admin", "https://gооgle.com/"];

/// The fewest CIDR blocks that cover exactly the addresses `start..=end` (both of one family).
pub fn range_to_cidrs(start: u128, end: u128, v6: bool) -> Vec<Net> {
    let w: u32 = if v6 { 128 } else { 32 };
    let mut out = Vec::new();
    if start > end {
        return out;
    }
    let last_of = |cur: u128, b: u32| if b >= 128 { u128::MAX } else { cur + ((1u128 << b) - 1) };
    let mut cur = start;
    loop {
        // The biggest block aligned at `cur` that does not run past `end`.
        let mut b = if cur == 0 { w } else { cur.trailing_zeros().min(w) };
        while last_of(cur, b) > end {
            b -= 1;
        }
        let last = last_of(cur, b);
        out.push(Net { addr: u128_to_ip(cur, v6), prefix: (w - b) as u8 });
        if last >= end {
            break;
        }
        cur = last + 1;
    }
    out
}

fn net_range(n: &Net) -> (u128, u128) {
    (ip_to_u128(n.network()), ip_to_u128(n.last()))
}

/// Merges networks into the fewest CIDR blocks covering the same addresses: overlaps and
/// repeats drop out, neighbours join ("10.0.0.0/25" + "10.0.0.128/25" = "10.0.0.0/24").
/// IPv4 comes first, then IPv6, each sorted.
pub fn merge_nets(nets: &[Net]) -> Vec<Net> {
    let mut out = Vec::new();
    for v6 in [false, true] {
        for (a, b) in merged_ranges(nets, v6) {
            out.extend(range_to_cidrs(a, b, v6));
        }
    }
    out
}

/// The address ranges of one family of `nets`, sorted, overlaps and neighbours joined.
fn merged_ranges(nets: &[Net], v6: bool) -> Vec<(u128, u128)> {
    let mut ranges: Vec<(u128, u128)> = nets.iter().filter(|n| n.v6() == v6).map(net_range).collect();
    ranges.sort();
    let mut merged: Vec<(u128, u128)> = Vec::new();
    for (a, b) in ranges {
        match merged.last_mut() {
            // Overlapping or touching (b + 1 == a) ranges join.
            Some(last) if a <= last.1.saturating_add(1) => last.1 = last.1.max(b),
            _ => merged.push((a, b)),
        }
    }
    merged
}

/// The addresses of `nets` without those of `minus`, as the fewest CIDR blocks: "0.0.0.0/0"
/// minus the private ranges is the classic VPN "AllowedIPs" list. IPv4 first, then IPv6.
pub fn exclude_nets(nets: &[Net], minus: &[Net]) -> Vec<Net> {
    let mut out = Vec::new();
    for v6 in [false, true] {
        let exc = merged_ranges(minus, v6);
        let mut j = 0;
        for (a, b) in merged_ranges(nets, v6) {
            // Exclusions that end before this range starts are done with for good.
            while j < exc.len() && exc[j].1 < a {
                j += 1;
            }
            let mut start = a;
            let mut left = true;
            let mut k = j;
            while k < exc.len() && exc[k].0 <= b {
                let (ea, eb) = exc[k];
                if ea > start {
                    out.extend(range_to_cidrs(start, ea - 1, v6));
                }
                if eb >= b {
                    left = false;
                    break;
                }
                // eb < b, so eb + 1 cannot overflow.
                start = start.max(eb + 1);
                k += 1;
            }
            if left {
                out.extend(range_to_cidrs(start, b, v6));
            }
        }
    }
    out
}

/// The smallest single network containing all of `nets` (one family only), or None.
pub fn supernet(nets: &[Net]) -> Option<Net> {
    let first = nets.first()?;
    let v6 = first.v6();
    if nets.iter().any(|n| n.v6() != v6) {
        return None;
    }
    let lo = nets.iter().map(|n| net_range(n).0).min()?;
    let hi = nets.iter().map(|n| net_range(n).1).max()?;
    let w = if v6 { 128u32 } else { 32 };
    let common = (lo ^ hi).leading_zeros().saturating_sub(128 - w).min(w);
    let n = Net { addr: u128_to_ip(lo, v6), prefix: common as u8 };
    Some(Net { addr: n.network(), prefix: n.prefix })
}

/// Reads a list of networks, one per line or separated by commas / semicolons: CIDR blocks,
/// bare addresses, masks ("10.0.0.0 255.0.0.0") and ranges ("10.0.0.1 - 10.0.0.9", turned
/// into blocks). Gives the networks and one error per line it could not read.
pub fn parse_net_list(text: &str) -> (Vec<Net>, Vec<String>) {
    let (nets, _, errs) = parse_net_list_ex(text);
    (nets, errs)
}

/// Like [`parse_net_list`], but an item written with a leading "!" ("!10.0.0.0/8") is a network
/// to leave out: gives (networks, networks to exclude, errors).
pub fn parse_net_list_ex(text: &str) -> (Vec<Net>, Vec<Net>, Vec<String>) {
    let mut nets = Vec::new();
    let mut minus = Vec::new();
    let mut errs = Vec::new();
    // A comment runs to the end of its line, commas included ("10.0.0.0/8  # office, floor 2").
    let items = text.lines().flat_map(|l| l.split('#').next().unwrap_or("").split([',', ';']));
    for raw in items.map(str::trim).filter(|s| !s.is_empty()) {
        let shown = clip(raw, 60);
        let (item, out) = match raw.strip_prefix('!') {
            Some(x) => (x.trim(), &mut minus),
            None => (raw, &mut nets),
        };
        if let Some(r) = parse_range(item) {
            match r {
                Ok(v) => out.extend(v),
                Err(e) => errs.push(format!("{shown}: {e}")),
            }
            continue;
        }
        match parse_net(item) {
            Ok(n) => out.push(Net { addr: n.network(), prefix: n.prefix }),
            Err(e) => errs.push(format!("{shown}: {e}")),
        }
    }
    (nets, minus, errs)
}

/// Reads an address range, "10.0.0.1 - 10.0.0.9" (also with "–" or a bare "-"), as the fewest
/// CIDR blocks covering it. None when `item` is not written as a range.
pub fn parse_range(item: &str) -> Option<Result<Vec<Net>, String>> {
    let item = item.trim();
    let (a, b) = item.split_once(" - ").or_else(|| item.split_once('–')).or_else(|| if item.contains('/') { None } else { item.split_once('-') })?;
    Some(match (parse_ip(a), parse_ip(b)) {
        (Ok(x), Ok(y)) if x.is_ipv4() == y.is_ipv4() => {
            let (s, e) = (ip_to_u128(x), ip_to_u128(y));
            if s > e {
                Err(t("Địa chỉ đầu lớn hơn địa chỉ cuối").to_string())
            } else {
                Ok(range_to_cidrs(s, e, x.is_ipv6()))
            }
        }
        (Ok(_), Ok(_)) => Err(t("Hai đầu khác họ địa chỉ (IPv4 / IPv6)").to_string()),
        (Err(e), _) | (_, Err(e)) => Err(e),
    })
}

/// How many addresses `nets` cover, per family (IPv4, IPv6); None when it passes u128.
pub fn address_total(nets: &[Net], v6: bool) -> Option<u128> {
    nets.iter().filter(|n| n.v6() == v6).try_fold(0u128, |acc, n| acc.checked_add(n.total()?))
}

/// The entries of a list that lie inside another entry (or repeat one), as (inner, outer) in
/// address order. CIDR blocks either nest or do not touch, so this is every overlap.
pub fn overlaps(nets: &[Net]) -> Vec<(Net, Net)> {
    let mut v: Vec<Net> = nets.iter().map(|n| Net { addr: n.network(), prefix: n.prefix }).collect();
    v.sort_by_key(|n| (n.v6(), ip_to_u128(n.addr), n.prefix));
    let mut out = Vec::new();
    // The blocks still open at this point of the sweep, widest at the bottom.
    let mut open: Vec<Net> = Vec::new();
    for n in v {
        while open.last().is_some_and(|o| !o.contains_net(&n)) {
            open.pop();
        }
        if let Some(o) = open.last() {
            out.push((n, *o));
        }
        open.push(n);
    }
    out
}

/// Reads the host counts of a VLSM plan: "50, 20 10" (numbers split by commas, semicolons or
/// spaces), at most `MAX_SPLIT_ROWS`.
pub fn parse_host_counts(s: &str) -> Result<Vec<u128>, String> {
    let mut out = Vec::new();
    for tok in s.split(|c: char| c == ',' || c == ';' || c.is_whitespace()).filter(|x| !x.is_empty()) {
        match tok.parse::<u128>() {
            Ok(n) if n > 0 => out.push(n),
            _ => {
                let tok = clip(tok, 30);
                return Err(tf(format!("'{tok}' không phải số host (số nguyên dương)")));
            }
        }
        if out.len() > MAX_SPLIT_ROWS {
            return Err(tf(format!("Tối đa {MAX_SPLIT_ROWS} mạng con mỗi lần")));
        }
    }
    if out.is_empty() {
        return Err(t("Nhập số host của từng mạng con, ví dụ 50, 20, 10").to_string());
    }
    Ok(out)
}

/// A VLSM plan: each host count gets the smallest subnet that holds it (IPv4 adds the network
/// and broadcast addresses), biggest first, packed from the start of `net`. Gives (index in
/// `needs`, hosts asked, subnet) in address order, or an error naming the first that does not fit.
pub fn vlsm(net: &Net, needs: &[u128]) -> Result<Vec<(usize, u128, Net)>, String> {
    let w = net.width() as u32;
    let mut order: Vec<(usize, u128, u32)> = Vec::new();
    for (i, &n) in needs.iter().enumerate() {
        let want = if net.v6() { Some(n) } else { n.checked_add(2) };
        // Bits for `want` addresses: ceil(log2(want)); u128::MAX + 2 has no answer.
        let bits = want.map(|x| if x <= 1 { 0 } else { 128 - (x - 1).leading_zeros() });
        match bits {
            Some(b) if b <= net.host_bits() as u32 => order.push((i, n, b)),
            _ => return Err(tf(format!("{} host không vừa trong {}", group_digits(n), net.cidr()))),
        }
    }
    // Biggest first: each block then starts on a boundary of its own size.
    order.sort_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(&b.0)));
    let end = ip_to_u128(net.last());
    let mut cur = Some(ip_to_u128(net.network()));
    let mut out = Vec::new();
    for (i, n, b) in order {
        let size_m1 = if b >= 128 { u128::MAX } else { (1u128 << b) - 1 };
        let start = match cur {
            Some(c) if c.checked_add(size_m1).is_some_and(|last| last <= end) => c,
            _ => return Err(tf(format!("Hết chỗ trong {} khi cấp mạng cho {} host", net.cidr(), group_digits(n)))),
        };
        out.push((i, n, Net { addr: u128_to_ip(start, net.v6()), prefix: (w - b) as u8 }));
        cur = (start + size_m1).checked_add(1);
    }
    Ok(out)
}

// ---------- HTTP status codes ----------

/// One HTTP status code: number, reason phrase, what it means (Vietnamese, through `t`).
pub struct HttpStatus {
    pub code: u16,
    pub reason: &'static str,
    pub desc: &'static str,
}

const fn hs(code: u16, reason: &'static str, desc: &'static str) -> HttpStatus {
    HttpStatus { code, reason, desc }
}

pub static HTTP_STATUS: &[HttpStatus] = &[
    hs(100, "Continue", "Máy chủ đã nhận phần đầu yêu cầu, client gửi tiếp phần thân"),
    hs(101, "Switching Protocols", "Đổi giao thức theo yêu cầu Upgrade, ví dụ sang WebSocket"),
    hs(103, "Early Hints", "Gợi ý sớm tài nguyên cần tải trước khi có phản hồi chính"),
    hs(200, "OK", "Thành công"),
    hs(201, "Created", "Đã tạo tài nguyên mới (thường kèm header Location)"),
    hs(202, "Accepted", "Đã nhận yêu cầu, sẽ xử lý sau (bất đồng bộ)"),
    hs(204, "No Content", "Thành công, không có nội dung trả về"),
    hs(206, "Partial Content", "Trả về một phần nội dung theo header Range"),
    hs(301, "Moved Permanently", "Chuyển hẳn sang URL khác; trình duyệt và máy tìm kiếm ghi nhớ"),
    hs(302, "Found", "Chuyển tạm sang URL khác"),
    hs(303, "See Other", "Xem kết quả ở URL khác bằng GET (sau khi gửi form)"),
    hs(304, "Not Modified", "Nội dung không đổi, dùng bản trong bộ nhớ đệm"),
    hs(307, "Temporary Redirect", "Chuyển tạm, giữ nguyên phương thức và thân yêu cầu"),
    hs(308, "Permanent Redirect", "Chuyển hẳn, giữ nguyên phương thức và thân yêu cầu"),
    hs(400, "Bad Request", "Yêu cầu sai cú pháp hoặc dữ liệu không hợp lệ"),
    hs(401, "Unauthorized", "Chưa xác thực: thiếu hoặc sai thông tin đăng nhập / token"),
    hs(402, "Payment Required", "Cần thanh toán (ít dùng)"),
    hs(403, "Forbidden", "Đã biết bạn là ai nhưng không có quyền truy cập"),
    hs(404, "Not Found", "Không tìm thấy tài nguyên"),
    hs(405, "Method Not Allowed", "Phương thức HTTP không được phép cho URL này"),
    hs(406, "Not Acceptable", "Không có định dạng nào khớp header Accept"),
    hs(407, "Proxy Authentication Required", "Proxy yêu cầu xác thực"),
    hs(408, "Request Timeout", "Client gửi yêu cầu quá chậm, máy chủ ngừng chờ"),
    hs(409, "Conflict", "Xung đột với trạng thái hiện tại (trùng, sửa đồng thời)"),
    hs(410, "Gone", "Tài nguyên đã bị xoá vĩnh viễn"),
    hs(411, "Length Required", "Thiếu header Content-Length"),
    hs(412, "Precondition Failed", "Điều kiện If-Match / If-Unmodified-Since không thoả"),
    hs(413, "Content Too Large", "Thân yêu cầu quá lớn"),
    hs(414, "URI Too Long", "URL quá dài"),
    hs(415, "Unsupported Media Type", "Content-Type của thân yêu cầu không được hỗ trợ"),
    hs(416, "Range Not Satisfiable", "Khoảng Range yêu cầu nằm ngoài nội dung"),
    hs(417, "Expectation Failed", "Không đáp ứng được header Expect"),
    hs(418, "I'm a teapot", "Ấm trà không pha cà phê (trò đùa RFC 2324)"),
    hs(421, "Misdirected Request", "Yêu cầu gửi nhầm máy chủ (thường do dùng chung kết nối TLS)"),
    hs(422, "Unprocessable Content", "Đúng cú pháp nhưng dữ liệu không hợp lệ (lỗi kiểm tra)"),
    hs(423, "Locked", "Tài nguyên đang bị khoá (WebDAV)"),
    hs(425, "Too Early", "Máy chủ không muốn xử lý yêu cầu có thể bị phát lại"),
    hs(426, "Upgrade Required", "Phải đổi sang giao thức khác"),
    hs(428, "Precondition Required", "Máy chủ yêu cầu gửi kèm điều kiện (If-Match)"),
    hs(429, "Too Many Requests", "Gửi quá nhiều yêu cầu, bị giới hạn tốc độ (xem Retry-After)"),
    hs(431, "Request Header Fields Too Large", "Header quá lớn (thường do cookie)"),
    hs(451, "Unavailable For Legal Reasons", "Bị chặn vì lý do pháp lý"),
    hs(499, "Client Closed Request", "Client đóng kết nối trước khi có phản hồi (nginx, không chuẩn)"),
    hs(500, "Internal Server Error", "Lỗi trong máy chủ, xem log phía máy chủ"),
    hs(501, "Not Implemented", "Máy chủ không hỗ trợ chức năng này"),
    hs(502, "Bad Gateway", "Proxy / cổng nhận phản hồi lỗi từ máy chủ phía sau"),
    hs(503, "Service Unavailable", "Máy chủ quá tải hoặc đang bảo trì (xem Retry-After)"),
    hs(504, "Gateway Timeout", "Proxy / cổng chờ máy chủ phía sau quá lâu"),
    hs(505, "HTTP Version Not Supported", "Phiên bản HTTP không được hỗ trợ"),
    hs(507, "Insufficient Storage", "Máy chủ hết chỗ lưu (WebDAV)"),
    hs(508, "Loop Detected", "Phát hiện vòng lặp khi xử lý (WebDAV)"),
    hs(511, "Network Authentication Required", "Cần đăng nhập mạng (captive portal, Wi-Fi khách sạn)"),
];

/// The class of a status code, for the group headers.
pub fn http_class(code: u16) -> &'static str {
    match code / 100 {
        1 => "1xx · Thông tin",
        2 => "2xx · Thành công",
        3 => "3xx · Chuyển hướng",
        4 => "4xx · Lỗi phía client",
        _ => "5xx · Lỗi phía máy chủ",
    }
}

/// The status codes matching `q`: a code or its start ("40", "4xx"), or words found in the
/// reason phrase or in the description as shown (`desc` translates it). Empty `q`: all.
pub fn http_search(q: &str, desc: impl Fn(&'static str) -> String) -> Vec<&'static HttpStatus> {
    let q = q.trim().to_lowercase();
    if q.is_empty() {
        return HTTP_STATUS.iter().collect();
    }
    let digits = q.trim_end_matches('x');
    if !digits.is_empty() && digits.len() <= 3 && digits.chars().all(|c| c.is_ascii_digit()) {
        return HTTP_STATUS.iter().filter(|s| s.code.to_string().starts_with(digits)).collect();
    }
    let terms: Vec<&str> = q.split_whitespace().collect();
    HTTP_STATUS
        .iter()
        .filter(|s| {
            let hay = format!("{} {} {}", s.code, s.reason.to_lowercase(), desc(s.desc).to_lowercase());
            terms.iter().all(|t| hay.contains(t))
        })
        .collect()
}

// ---------- URL and host checks (local only, no network) ----------

/// How a URL check reads.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
    Ok,
    Info,
    Warn,
    Bad,
}

/// A URL taken apart.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct UrlParts {
    /// Lowercase, without "://"; empty when none was typed.
    pub scheme: String,
    pub user: String,
    pub has_password: bool,
    pub host: String,
    pub port: Option<u16>,
    pub path: String,
    /// The query, decoded, in order.
    pub query: Vec<(String, String)>,
    pub fragment: String,
    /// A "\" before the query was read as "/", as browsers do for http(s), ws(s), ftp and file:
    /// "https://good.com\@evil.com" goes to good.com.
    pub backslash: bool,
    /// A web scheme not followed by exactly "//" ("https:\\evil.com", "https:evil.com").
    pub odd_slashes: bool,
}

/// Schemes whose "\" browsers read as "/" (WHATWG "special" schemes; "" is a URL typed without one).
const SPECIAL_SCHEMES: [&str; 7] = ["", "http", "https", "ws", "wss", "ftp", "file"];

/// Query keys that only track where a click came from ("utm_source", "fbclid"…).
pub fn is_tracking_param(key: &str) -> bool {
    let k = key.trim().to_ascii_lowercase();
    k.starts_with("utm_")
        || matches!(
            k.as_str(),
            "fbclid" | "gclid" | "gclsrc" | "dclid" | "gbraid" | "wbraid" | "msclkid" | "yclid" | "twclid" | "ttclid" | "igshid" | "li_fat_id" | "mc_cid" | "mc_eid" | "_hsenc" | "_hsmi" | "mkt_tok" | "vero_id" | "oly_anon_id" | "oly_enc_id" | "_openstat"
        )
}

/// The URL without its tracking parameters, and the keys taken out; None when it has none.
/// Works on the text as typed, so the rest of the URL keeps its exact spelling and escapes.
pub fn strip_tracking(input: &str) -> Option<(String, Vec<String>)> {
    let s = input.trim();
    let (before, frag) = match s.split_once('#') {
        Some((a, f)) => (a, Some(f)),
        None => (s, None),
    };
    let (base, query) = before.split_once('?')?;
    let mut kept: Vec<&str> = Vec::new();
    let mut removed: Vec<String> = Vec::new();
    for pair in query.split('&') {
        let key = percent_decode(pair.split_once('=').map_or(pair, |x| x.0), true);
        if !pair.is_empty() && is_tracking_param(&key) {
            if !removed.contains(&key) {
                removed.push(key);
            }
        } else if !pair.is_empty() {
            kept.push(pair);
        }
    }
    if removed.is_empty() {
        return None;
    }
    let mut out = base.to_string();
    if !kept.is_empty() {
        out.push('?');
        out.push_str(&kept.join("&"));
    }
    if let Some(f) = frag {
        out.push('#');
        out.push_str(f);
    }
    Some((out, removed))
}

/// The port a scheme uses when none is written.
pub fn default_port(scheme: &str) -> Option<u16> {
    Some(match scheme {
        "http" | "ws" => 80,
        "https" | "wss" => 443,
        "ftp" => 21,
        "ssh" | "sftp" => 22,
        "smtp" => 25,
        "ldap" => 389,
        "ldaps" => 636,
        "postgres" | "postgresql" => 5432,
        "mysql" => 3306,
        "redis" => 6379,
        "rediss" => 6380,
        "mongodb" => 27017,
        "amqp" => 5672,
        "amqps" => 5671,
        _ => return None,
    })
}

/// Decodes %XX escapes (and "+" as a space when `plus`); bad escapes stay as they are.
pub fn percent_decode(s: &str, plus: bool) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(if plus && b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Schemes written without "//" whose rest is not a host.
const OPAQUE_SCHEMES: [&str; 9] = ["javascript", "data", "vbscript", "mailto", "tel", "sms", "about", "blob", "urn"];

/// Takes a URL apart without touching the network. A missing scheme is allowed ("example.com/a").
pub fn parse_url(input: &str) -> Result<UrlParts, String> {
    let s = input.trim();
    if s.is_empty() {
        return Err(t("Nhập một URL hoặc tên máy").to_string());
    }
    if s.chars().any(|c| c.is_control()) {
        return Err(t("URL có ký tự điều khiển (xuống dòng, tab…)").to_string());
    }
    let mut u = UrlParts::default();
    // "javascript:alert(1)", "mailto:a@b.c", "data:text/html,…": no "//" and no host; the rest
    // is kept whole as the path (read as a host it would give nonsense like port "alert(1)").
    if let Some((sc, body)) = s.split_once(':') {
        let sc = sc.to_ascii_lowercase();
        if OPAQUE_SCHEMES.contains(&sc.as_str()) && !body.starts_with("//") {
            u.scheme = sc;
            u.path = body.to_string();
            return Ok(u);
        }
    }
    let mut rest = s;
    let file = s.split_once(':').filter(|(sc, _)| sc.eq_ignore_ascii_case("file")).map(|x| x.1);
    if let Some((sc, body, slashes)) = web_scheme(s) {
        u.scheme = sc.to_ascii_lowercase();
        if slashes > 2 {
            // Not a well-formed URL, but browsers open it all the same: say where it goes.
            let host = parse_url(&format!("{}://{body}", u.scheme))?.host;
            return Err(tf(format!("Thừa dấu / sau \"{}:\". Trình duyệt bỏ qua các dấu thừa và tới {host}", u.scheme)));
        }
        u.odd_slashes = !s[sc.len() + 1..].starts_with("//");
        rest = body;
    } else if let Some(body) = file {
        u.scheme = "file".into();
        // "file:/C:/x" and "file:C:/x" name a path, not a host called "file".
        if body.len() - body.trim_start_matches(['/', '\\']).len() < 2 {
            u.path = body.replace('\\', "/");
            return Ok(u);
        }
        rest = &body[2..];
    } else if let Some(i) = scheme_end(rest) {
        let sc = &rest[..i];
        if sc.is_empty() || !sc.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) || !sc.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) {
            let sc = clip(sc, 40);
            return Err(tf(format!("'{sc}' không phải scheme hợp lệ")));
        }
        u.scheme = sc.to_ascii_lowercase();
        rest = &rest[i + 3..];
    }
    if let Some(i) = rest.find('#') {
        u.fragment = percent_decode(&rest[i + 1..], false);
        rest = &rest[..i];
    }
    if let Some(i) = rest.find('?') {
        for pair in rest[i + 1..].split('&').filter(|x| !x.is_empty()) {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            u.query.push((percent_decode(k, true), percent_decode(v, true)));
        }
        rest = &rest[..i];
    }
    let fixed: String;
    if rest.contains('\\') && SPECIAL_SCHEMES.contains(&u.scheme.as_str()) {
        u.backslash = true;
        fixed = rest.replace('\\', "/");
        rest = &fixed;
    }
    let (auth, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    u.path = path.to_string();
    let mut hostport = auth;
    if let Some((info, h)) = auth.rsplit_once('@') {
        let (user, pass) = match info.split_once(':') {
            Some((a, _)) => (a, true),
            None => (info, false),
        };
        u.user = percent_decode(user, false);
        u.has_password = pass;
        hostport = h;
    }
    if let Some(r) = hostport.strip_prefix('[') {
        let (h, tail) = r.split_once(']').ok_or_else(|| t("Thiếu dấu ] sau địa chỉ IPv6").to_string())?;
        u.host = h.to_string();
        if let Some(p) = tail.strip_prefix(':') {
            u.port = Some(p.parse().map_err(|_| {
                let p = clip(p, 30);
                tf(format!("'{p}' không phải cổng hợp lệ"))
            })?);
        } else if !tail.is_empty() {
            let tail = clip(tail, 30);
            return Err(tf(format!("Thừa '{tail}' sau địa chỉ IPv6")));
        }
    } else {
        match hostport.rsplit_once(':') {
            Some((h, p)) if !h.contains(':') => {
                u.host = h.to_string();
                if !p.is_empty() {
                    u.port = Some(p.parse().map_err(|_| {
                        let p = clip(p, 30);
                        tf(format!("'{p}' không phải cổng hợp lệ"))
                    })?);
                }
            }
            Some(_) => u.host = hostport.to_string(),
            None => u.host = hostport.to_string(),
        }
    }
    u.host = percent_decode(&u.host, false).trim_end_matches('.').to_lowercase();
    // "file:///C:/x" has no host, and that is fine.
    if u.host.is_empty() && u.scheme != "file" {
        return Err(t("URL không có tên máy").to_string());
    }
    Ok(u)
}

/// Reads hosts written as one number or with hex / octal parts, as browsers and `inet_aton` do:
/// "3232235777", "0x7f.1", "0177.0.0.1". None for a normal dotted address or a name.
pub fn obfuscated_v4(host: &str) -> Option<Ipv4Addr> {
    let parts: Vec<&str> = host.split('.').collect();
    if parts.is_empty() || parts.len() > 4 || parts.iter().any(|x| x.is_empty()) {
        return None;
    }
    let num = |x: &str| -> Option<u64> {
        let l = x.to_ascii_lowercase();
        if let Some(h) = l.strip_prefix("0x") {
            if h.is_empty() { Some(0) } else { u64::from_str_radix(h, 16).ok() }
        } else if l.len() > 1 && l.starts_with('0') {
            u64::from_str_radix(&l[1..], 8).ok()
        } else {
            l.parse().ok()
        }
    };
    let v: Vec<u64> = parts.iter().map(|x| num(x)).collect::<Option<_>>()?;
    let plain = parts.len() == 4 && parts.iter().all(|x| x == &"0" || !x.starts_with('0')) && v.iter().all(|&x| x <= 255);
    if plain {
        return None;
    }
    let n = v.len();
    let mut out: u64 = 0;
    for (i, &x) in v.iter().enumerate() {
        if i + 1 < n {
            if x > 255 {
                return None;
            }
            out = out << 8 | x;
        } else {
            let bits = 8 * (4 - (n - 1)) as u32;
            if x >= 1u64 << bits {
                return None;
            }
            out = out << bits | x;
        }
    }
    Some(Ipv4Addr::from(out as u32))
}

/// Punycode (RFC 3492) of one label, without the "xn--" prefix.
pub fn punycode_encode(label: &str) -> Option<String> {
    const BASE: u32 = 36;
    const TMIN: u32 = 1;
    const TMAX: u32 = 26;
    fn adapt(mut delta: u32, num: u32, first: bool) -> u32 {
        delta = if first { delta / 700 } else { delta / 2 };
        delta += delta / num;
        let mut k = 0;
        while delta > ((BASE - TMIN) * TMAX) / 2 {
            delta /= BASE - TMIN;
            k += BASE;
        }
        k + (BASE - TMIN + 1) * delta / (delta + 38)
    }
    fn digit(d: u32) -> char {
        (if d < 26 { b'a' + d as u8 } else { b'0' + (d - 26) as u8 }) as char
    }
    let input: Vec<u32> = label.chars().map(|c| c as u32).collect();
    let mut out: String = label.chars().filter(|c| c.is_ascii()).collect();
    let b = out.len() as u32;
    let mut h = b;
    if b > 0 {
        out.push('-');
    }
    let (mut n, mut delta, mut bias) = (128u32, 0u32, 72u32);
    while (h as usize) < input.len() {
        let m = *input.iter().filter(|&&c| c >= n).min()?;
        delta = delta.checked_add((m - n).checked_mul(h + 1)?)?;
        n = m;
        for &c in &input {
            if c < n {
                delta = delta.checked_add(1)?;
            }
            if c == n {
                let mut q = delta;
                let mut k = BASE;
                loop {
                    let tk = if k <= bias { TMIN } else if k >= bias + TMAX { TMAX } else { k - bias };
                    if q < tk {
                        break;
                    }
                    out.push(digit(tk + (q - tk) % (BASE - tk)));
                    q = (q - tk) / (BASE - tk);
                    k += BASE;
                }
                out.push(digit(q));
                bias = adapt(delta, h + 1, h == b);
                delta = 0;
                h += 1;
            }
        }
        delta = delta.checked_add(1)?;
        n += 1;
    }
    Some(out)
}

/// The ASCII ("xn--") form of a host name: each non-ASCII label in Punycode.
pub fn host_to_ascii(host: &str) -> Option<String> {
    host.split('.')
        .map(|l| if l.is_ascii() { Some(l.to_string()) } else { punycode_encode(l).map(|p| format!("xn--{p}")) })
        .collect::<Option<Vec<_>>>()
        .map(|v| v.join("."))
}

/// The host as the resolver wants it: an internationalised name ("Bücher.example") in its
/// lowercase "xn--" form; anything else unchanged.
pub fn resolver_host(host: &str) -> String {
    if host.is_ascii() {
        return host.to_string();
    }
    let low = host.to_lowercase();
    host_to_ascii(&low).unwrap_or(low)
}

/// `ping <host>` for what was typed in a host field, safe to paste in any shell: a name of letters,
/// digits and `.` `-` `_` that is not an option, or an IP address. None for anything else.
fn ping_command(target: &str) -> Option<String> {
    let host = resolver_host(&parse_target(target).0);
    let name = host.len() <= 253 && host.starts_with(|c: char| c.is_ascii_alphanumeric()) && host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    (name || host.parse::<Ipv6Addr>().is_ok_and(|_| !host.contains('%'))).then(|| format!("ping {host}"))
}

/// The writing system of a letter, for the mixed-script check (None for digits, signs…).
fn script_of(c: char) -> Option<&'static str> {
    if !c.is_alphabetic() {
        return None;
    }
    Some(match c as u32 {
        0x0000..=0x024F | 0x1E00..=0x1EFF | 0x2C60..=0x2C7F | 0xA720..=0xA7FF => "Latin",
        0x0370..=0x03FF | 0x1F00..=0x1FFF => "Greek",
        0x0400..=0x052F | 0x2DE0..=0x2DFF | 0xA640..=0xA69F => "Cyrillic",
        0x0530..=0x058F => "Armenian",
        0x0590..=0x05FF => "Hebrew",
        0x0600..=0x06FF | 0x0750..=0x077F => "Arabic",
        0x0E00..=0x0E7F => "Thai",
        0x3040..=0x30FF => "Kana",
        0x4E00..=0x9FFF | 0x3400..=0x4DBF => "Han",
        0xAC00..=0xD7AF | 0x1100..=0x11FF => "Hangul",
        0xFF00..=0xFFEF => "Fullwidth",
        _ => "Other",
    })
}

/// The scripts of the letters in `s`, in order of first use.
pub fn scripts(s: &str) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for c in s.chars() {
        if let Some(sc) = script_of(c) {
            if !out.contains(&sc) {
                out.push(sc);
            }
        }
    }
    out
}

/// What the local checks of a URL found, worst first.
pub fn url_checks(u: &UrlParts) -> Vec<(Level, String)> {
    let mut out: Vec<(Level, String)> = Vec::new();
    let host = u.host.as_str();
    if !u.user.is_empty() || u.has_password {
        let user = clip(&u.user, 60);
        out.push((Level::Warn, tf(format!("Có phần \"{user}@\" trước tên máy: trình duyệt sẽ tới {host}, không phải {user}. Đây là mẹo hay gặp trong link lừa đảo."))));
    }
    if u.has_password {
        out.push((Level::Bad, t("URL chứa mật khẩu (user:pass@): ai thấy link cũng thấy mật khẩu").to_string()));
    }
    match u.scheme.as_str() {
        "" => out.push((Level::Info, t("Không có scheme: trình duyệt thường tự thêm https://").to_string())),
        "http" | "ws" | "ftp" => out.push((Level::Warn, tf(format!("{}:// không mã hoá: dữ liệu đi trên mạng ở dạng đọc được", u.scheme)))),
        "https" | "wss" => out.push((Level::Ok, t("Kết nối mã hoá (TLS)").to_string())),
        "javascript" | "data" | "vbscript" | "file" => out.push((Level::Bad, tf(format!("Scheme {}: có thể chạy mã hoặc mở tệp cục bộ", u.scheme)))),
        "mailto" | "tel" | "sms" => out.push((Level::Info, tf(format!("Liên kết {}: mở ứng dụng thư, gọi điện hoặc nhắn tin, không phải trang web", u.scheme)))),
        _ => {}
    }
    // Without a host (javascript:, mailto:, file:///…) the host checks below do not apply.
    if host.is_empty() {
        out.sort_by_key(|x| level_rank(x.0));
        return out;
    }
    if u.odd_slashes {
        out.push((Level::Warn, tf(format!("Sau \"{}:\" không phải đúng \"//\": trình duyệt vẫn mở {host}. Đây là cách giấu tên máy khỏi bộ lọc link.", u.scheme))));
    }
    if u.backslash {
        out.push((Level::Warn, tf(format!("URL có dấu \\: trình duyệt đọc nó như dấu /, nên tên máy thật là {host}"))));
    }
    if let (Some(p), Some(d)) = (u.port, default_port(&u.scheme)) {
        if p == d {
            out.push((Level::Info, tf(format!("Cổng {p} là cổng mặc định của {}, có thể bỏ", u.scheme))));
        } else {
            out.push((Level::Info, tf(format!("Cổng không mặc định: {p} (mặc định {d})"))));
        }
    }
    // parse_ip also takes an IPv6 zone ("fe80::1%eth0"), which is not a bad host name.
    if let Ok(ip) = parse_ip(host) {
        let c = classify(ip);
        let lvl = if c.is_public() { Level::Info } else { Level::Warn };
        out.push((lvl, tf(format!("Tên máy là địa chỉ IP: {}", c.label()))));
    } else if let Some(ip) = obfuscated_v4(host) {
        out.push((Level::Bad, tf(format!("Địa chỉ IP viết ngụy trang: {host} chính là {ip} ({})", classify(IpAddr::V4(ip)).label()))));
    } else {
        if !host.is_ascii() {
            let sc = scripts(host);
            let ascii = host_to_ascii(host).unwrap_or_default();
            if sc.len() > 1 {
                out.push((Level::Bad, tf(format!("Tên miền trộn nhiều hệ chữ ({}): dấu hiệu giả mạo tên miền (homograph). Dạng thật: {ascii}", sc.join(" + ")))));
            } else {
                out.push((Level::Info, tf(format!("Tên miền quốc tế (IDN), dạng ASCII: {ascii}"))));
            }
        }
        if host.split('.').any(|l| l.starts_with("xn--")) {
            out.push((Level::Info, t("Có nhãn Punycode (xn--): tên miền quốc tế đã mã hoá, hãy xem nó hiển thị thành chữ gì").to_string()));
        }
        let ascii = host_to_ascii(host).unwrap_or_else(|| host.to_string());
        if ascii.len() > 253 {
            out.push((Level::Bad, tf(format!("Tên máy dài {} ký tự, tối đa 253", ascii.len()))));
        }
        for l in ascii.split('.') {
            if l.is_empty() {
                out.push((Level::Bad, t("Có nhãn rỗng (hai dấu chấm liền nhau)").to_string()));
                break;
            }
            // A pasted label can be thousands of characters: the message shows its start only.
            let shown = clip(l, 40);
            if l.len() > 63 {
                out.push((Level::Bad, tf(format!("Nhãn \"{shown}\" dài {} ký tự, tối đa 63", l.len()))));
            }
            if l.starts_with('-') || l.ends_with('-') {
                out.push((Level::Bad, tf(format!("Nhãn \"{shown}\" không được bắt đầu hay kết thúc bằng dấu -"))));
            }
            if let Some(bad) = l.chars().find(|c| !(c.is_ascii_alphanumeric() || *c == '-' || *c == '_')) {
                out.push((Level::Bad, tf(format!("Ký tự \"{bad}\" không hợp lệ trong tên máy"))));
                break;
            }
        }
        let tld = ascii.rsplit('.').next().unwrap_or("");
        if !ascii.contains('.') {
            let lvl = if host == "localhost" { Level::Info } else { Level::Warn };
            let msg = if host == "localhost" { t("localhost: chính máy này (loopback)") } else { t("Tên không có dấu chấm: chỉ phân giải được trong mạng nội bộ hoặc tệp hosts") };
            out.push((lvl, msg.to_string()));
        } else if tld.chars().all(|c| c.is_ascii_digit()) {
            out.push((Level::Bad, tf(format!("Đuôi tên miền \"{tld}\" toàn chữ số"))));
        } else {
            match tld {
                "local" => out.push((Level::Info, t(".local: tên mDNS trong mạng nội bộ (Bonjour, Avahi)").to_string())),
                "localhost" => out.push((Level::Info, t(".localhost: luôn trỏ về chính máy này").to_string())),
                "test" | "example" | "invalid" => out.push((Level::Info, tf(format!(".{tld}: đuôi dành riêng (RFC 2606), không tồn tại trên Internet")))),
                "internal" | "lan" | "home" | "corp" => out.push((Level::Info, tf(format!(".{tld}: đuôi dùng trong mạng nội bộ")))),
                _ => {}
            }
        }
        let depth = ascii.split('.').count();
        if depth >= 5 {
            out.push((Level::Warn, tf(format!("{depth} cấp tên miền: link lừa đảo hay giấu tên thật ở cuối (…{})", ascii.rsplitn(3, '.').take(2).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join(".")))));
        }
    }
    if u.path.contains("//") || u.path.contains("/../") || u.path.ends_with("/..") {
        out.push((Level::Warn, t("Đường dẫn có // hoặc ../").to_string()));
    }
    out.sort_by_key(|x| level_rank(x.0));
    out
}

/// Worst first: Bad, Warn, Info, Ok.
fn level_rank(l: Level) -> u8 {
    match l {
        Level::Bad => 0,
        Level::Warn => 1,
        Level::Info => 2,
        Level::Ok => 3,
    }
}

// ---------- saved inputs ----------

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, Debug)]
enum Tab {
    #[default]
    Cidr,
    Dns,
    Port,
    Local,
    Merge,
    Url,
    Http,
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
    /// The list on the merge tab.
    merge: String,
    /// Never written: a pasted link may hold a password or a token. (Read, so that one an older
    /// version wrote is noticed and taken out of the file.)
    #[serde(skip_serializing)]
    url: String,
    http_q: String,
    /// The host counts of the VLSM plan on the CIDR tab ("50, 20, 10").
    vlsm: String,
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
            merge: String::new(),
            url: String::new(),
            http_q: String::new(),
            vlsm: String::new(),
        }
    }
}

/// What is kept of a host field: the host only. A pasted URL may hold a password or a token.
fn kept_host(s: &str) -> String {
    let h = parse_target(s).0;
    if h.contains(':') && parse_ip(&h).is_err() {
        // "admin:S3:cret", a URL still being typed: not an IPv6 address.
        return h.split(':').next().unwrap_or("").to_string();
    }
    h
}

impl Saved {
    /// Drops what must not be written.
    fn scrub(&mut self) {
        self.url.clear();
        self.dns_host = kept_host(&self.dns_host);
        self.port_host = kept_host(&self.port_host);
    }

    /// Runs `f` on the settings as they are written, without copying the (maybe long) lists.
    fn as_written<R>(&mut self, f: impl FnOnce(&Saved) -> R) -> R {
        let raw = (std::mem::take(&mut self.url), self.dns_host.clone(), self.port_host.clone());
        self.scrub();
        let r = f(self);
        (self.url, self.dns_host, self.port_host) = raw;
        r
    }
}

fn saved_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-tb-net.json")
}

fn shot_mode() -> bool {
    std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some()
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

fn load_saved() -> Saved {
    if shot_mode() {
        return Saved::default();
    }
    load_kept(&saved_path(), &KEEP_SAVED)
}

/// Set while the settings file could not be read or parsed: it is not written in this run.
static KEEP_SAVED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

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
    // A screenshot run never writes the user's settings, nor is a broken file written over.
    if shot_mode() || KEEP_SAVED.load(Ordering::Relaxed) {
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

/// How a port row reads ("mở", "hết giờ (bị lọc?)"…); a row with no answer yet was skipped when
/// the check was stopped, else it is still waiting.
fn port_state_label(state: Option<PortState>, cancelled: bool) -> &'static str {
    match state {
        None => {
            if cancelled { t("bỏ qua") } else { t("đang chờ…") }
        }
        Some(PortState::Open) => t("mở"),
        Some(PortState::Closed) => t("đóng"),
        Some(PortState::Timeout) => t("hết giờ (bị lọc?)"),
        Some(PortState::Error) => t("lỗi"),
    }
}

/// The results as tab-separated text with a header row, for a spreadsheet or a ticket.
fn ports_tsv(host: &str, ip: Option<IpAddr>, rows: &[PortRow], cancelled: bool) -> String {
    let ip = ip.map(|a| a.to_string()).unwrap_or_default();
    let mut out = format!("{}\t{}\t{}\t{}\t{}\t{}\n", t("Máy chủ"), "IP", t("Cổng"), t("Trạng thái"), "ms", t("Tên dịch vụ"));
    for r in rows {
        let ms = if r.state.is_some() { r.ms.to_string() } else { String::new() };
        let mut state = port_state_label(r.state, cancelled).to_string();
        if !r.err.is_empty() {
            state = format!("{state}: {}", r.err.replace(['\t', '\n', '\r'], " "));
        }
        out.push_str(&format!("{host}\t{ip}\t{}\t{state}\t{ms}\t{}\n", r.port, service(r.port)));
    }
    out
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
    /// The wait per port this check ran with (the switch above may have been changed since).
    timeout: Duration,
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
    if demo::on() {
        return demo::dns(host);
    }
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
    if demo::on() {
        return demo::ports(host, &ports, timeout);
    }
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
        // Stopped while the name was being looked up: no connection is made.
        if cn.load(Ordering::SeqCst) {
            finish(&sh);
            return;
        }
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
    PortJob { host, shared, cancel, started, timeout }
}

/// The IP this PC uses to reach the Internet: a UDP "connect" only asks the routing table, it
/// sends nothing.
fn outbound(target: &str, bind: &str) -> Option<IpAddr> {
    let s = std::net::UdpSocket::bind(bind).ok()?;
    s.connect(target).ok()?;
    s.local_addr().ok().map(|a| a.ip())
}

fn local_info() -> LocalInfo {
    if demo::on() {
        return demo::local();
    }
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

/// An adapter's address as CIDR ("192.168.1.24/24"), or the bare address when the mask is odd.
fn adapter_cidr(ip: &str, mask: &str) -> String {
    match mask.parse::<Ipv4Addr>().ok().and_then(|m| mask_to_prefix(m).ok()) {
        Some(pfx) => format!("{ip}/{pfx}"),
        None => ip.to_string(),
    }
}

/// The "this PC" tab as plain text, for a ticket or a chat: the addresses used to go out, then a
/// block per adapter. Adapters without an address are left out.
fn local_report(info: &LocalInfo) -> String {
    let mut out = Vec::new();
    let mut line = |label: &str, value: &str| {
        if !value.is_empty() {
            out.push(format!("{label}: {value}"));
        }
    };
    line(t("Tên máy"), &info.hostname);
    line(t("IPv4 ra Internet"), &info.out_v4.map(|a| a.to_string()).unwrap_or_default());
    line(t("IPv6 ra Internet"), &info.out_v6.map(|a| a.to_string()).unwrap_or_default());
    let mut text = out.join("\n");
    for a in info.adapters.as_deref().unwrap_or(&[]).iter().filter(|a| !a.ips.is_empty()) {
        text.push_str(&format!("\n\n{}", a.name));
        if !a.kind.is_empty() {
            text.push_str(&format!(" ({})", a.kind));
        }
        for (ip, mask) in &a.ips {
            text.push_str(&format!("\nIPv4: {}", adapter_cidr(ip, mask)));
        }
        let dhcp = if a.dhcp { a.dhcp_server.as_str() } else { "" };
        for (label, value) in [(t("Cổng mặc định"), a.gateways.join(", ")), (t("Máy chủ DHCP"), dhcp.to_string()), (t("Địa chỉ MAC"), a.mac.clone())] {
            if !value.is_empty() {
                text.push_str(&format!("\n{label}: {value}"));
            }
        }
    }
    text.trim_start().to_string()
}

/// Windows tries a refused connection again for about 2 s before it says "refused": with a shorter
/// wait a closed port ends as a timeout, like a filtered one.
fn short_wait(timeout: Duration) -> bool {
    timeout < Duration::from_millis(2500)
}

// ---------- made-up answers for screenshots ----------

/// `DEVSUITE_NATIVE_NET_DEMO=<state>`, honoured only together with DEVSUITE_NATIVE_SHOT, fills the
/// page with made-up answers. While it is on nothing is looked up, connected to or read from this
/// PC. The addresses are the ones reserved for documentation (RFC 5737, RFC 3849) and private ones.
mod demo {
    use super::*;
    use std::sync::OnceLock;

    pub fn state() -> Option<&'static str> {
        static STATE: OnceLock<Option<String>> = OnceLock::new();
        STATE
            .get_or_init(|| {
                std::env::var_os("DEVSUITE_NATIVE_SHOT")?;
                std::env::var("DEVSUITE_NATIVE_NET_DEMO").ok()
            })
            .as_deref()
    }

    pub fn on() -> bool {
        state().is_some()
    }

    pub fn dns(host: &str) -> DnsResult {
        if host.ends_with(".invalid") {
            return DnsResult { host: host.to_string(), addrs: Vec::new(), ms: 31.4, err: Some("No such host is known. (os error 11001)".to_string()) };
        }
        let addrs = ["192.0.2.10", "198.51.100.24", "2001:db8:85a3::8a2e:370:7334"].iter().filter_map(|a| a.parse().ok()).collect();
        DnsResult { host: host.to_string(), addrs, ms: 18.2, err: None }
    }

    /// A finished check: every state a row can have.
    pub fn ports(host: String, ports: &[u16], timeout: Duration) -> PortJob {
        let rows: Vec<PortRow> = ports
            .iter()
            .map(|&port| {
                let (state, ms, err) = match port {
                    22 | 80 | 443 | 5432 => (PortState::Open, 14 + port as u32 % 9, ""),
                    25 | 445 | 3389 => (PortState::Timeout, timeout.as_millis() as u32, ""),
                    53 => (PortState::Error, 3, "A socket operation was attempted to an unreachable network. (os error 10051)"),
                    _ => (PortState::Closed, 21, ""),
                };
                PortRow { port, state: Some(state), ms, err: err.to_string() }
            })
            .collect();
        let shared = PortShared { ip: "192.0.2.10".parse().ok(), error: None, done: rows.len(), rows, finished: true, elapsed: Duration::from_millis(1240) };
        PortJob { host, shared: Arc::new(Mutex::new(shared)), cancel: Arc::new(AtomicBool::new(false)), started: Instant::now(), timeout }
    }

    pub fn local() -> LocalInfo {
        let s = |x: &str| x.to_string();
        let adapter = |name: &str, kind: &'static str, mac: &str| Adapter { name: s(name), id: s("{00000000-0000-0000-0000-000000000000}"), kind, mac: s(mac), ..Default::default() };
        LocalInfo {
            hostname: s("DEMO-PC"),
            out_v4: "192.168.1.24".parse().ok(),
            out_v6: "2001:db8:1::24".parse().ok(),
            adapters: Ok(vec![
                Adapter { dhcp: true, dhcp_server: s("192.168.1.1"), gateways: vec![s("192.168.1.1")], ips: vec![(s("192.168.1.24"), s("255.255.255.0"))], ..adapter("Demo Wi-Fi 6E 160MHz Wireless Network Adapter with a long name", "Wi-Fi", "02-00-00-00-00-01") },
                Adapter { ips: vec![(s("172.20.0.1"), s("255.255.240.0")), (s("10.8.0.6"), s("255.255.255.252"))], ..adapter("Demo Virtual Ethernet Adapter", "Ethernet", "02-00-00-00-00-02") },
                Adapter { dhcp: true, ..adapter("Demo Ethernet Controller", "Ethernet", "02-00-00-00-00-03") },
            ]),
        }
    }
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
    /// The merge list before "clear" or "replace with result", for undo.
    merge_undo: Option<String>,
    /// The merge tab's result for the list as it was last read: (list, networks, errors, merged,
    /// how many blocks were excluded with "!", entries inside another entry).
    /// A pasted list of many thousand lines is parsed once, not on every frame.
    merge_cache: Option<MergeCache>,
}

type MergeCache = (String, Arc<(Vec<Net>, Vec<String>, Vec<Net>, usize, Vec<(Net, Net)>)>);

impl Default for State {
    fn default() -> Self {
        let mut s = load_saved();
        let loaded = s.clone();
        s.scrub();
        // An older version wrote whole URLs: the file is written again without them.
        let dirty_since = (s != loaded).then(Instant::now);
        let mut st = State { last_saved: s.clone(), s, dirty_since, dns_rx: None, dns: None, port: None, port_err: None, local_rx: None, local: None, focus_once: true, merge_undo: None, merge_cache: None };
        if let Some(name) = demo::state() {
            st.open_demo(name);
        }
        st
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

/// The width `kit::btn` gives a button with an icon and `label` (may be empty).
pub(crate) fn btn_w(ui: &egui::Ui, label: &str) -> f32 {
    if label.is_empty() {
        return 30.0;
    }
    let tw = ui.fonts_mut(|f| f.layout_no_wrap(label.to_string(), egui::FontId::proportional(13.0), Color32::WHITE).size().x);
    tw + 15.0 + 7.0 + 24.0
}

/// A row for 30 px controls (wrapping or not). A plain `horizontal` row is 26 px tall, so the
/// labels before the first button sat 2 px above the labels on the buttons.
pub(crate) fn bar_row<R>(ui: &mut egui::Ui, wrap: bool, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let h = std::mem::replace(&mut ui.spacing_mut().interact_size.y, 30.0);
    let inner = |ui: &mut egui::Ui| {
        ui.spacing_mut().interact_size.y = h;
        add(ui)
    };
    let r = if wrap { ui.horizontal_wrapped(inner).inner } else { ui.horizontal(inner).inner };
    ui.spacing_mut().interact_size.y = h;
    r
}

/// A 30 px place `w` wide for `add`, taken in one piece: in a wrapping row it moves to the next
/// line as a whole when it does not fit. A child Ui made directly in such a row (`with_layout`,
/// `add_enabled_ui`, a Frame) never moves: it is squeezed into what is left or runs off the edge.
pub(crate) fn slot<R>(ui: &mut egui::Ui, w: f32, layout: egui::Layout, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 30.0), egui::Sense::hover());
    add(&mut ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(layout)))
}

/// Right-aligned widgets (added right to left) at the end of a row, `need` px wide: on the same
/// line when that much is left, else at the right end of a line of their own.
/// Not `available_width`: in a wrapping row that is the whole line, not what is left of it.
pub(crate) fn trailing<R>(ui: &mut egui::Ui, need: f32, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let left = ui.available_size_before_wrap().x;
    let w = if left < need && ui.layout().main_wrap() { ui.max_rect().width() } else { left };
    // A hair less, so rounding never makes it too wide for the line.
    slot(ui, (w - 0.1).max(0.0), egui::Layout::right_to_left(egui::Align::Center), add)
}

/// `kit::btn` that may be disabled, safe in a wrapping row (see [`slot`]).
pub(crate) fn btn_on(ui: &mut egui::Ui, p: &Palette, on: bool, icon: &str, label: &str) -> egui::Response {
    let w = btn_w(ui, label);
    slot(ui, w, egui::Layout::left_to_right(egui::Align::Center), |ui| ui.add_enabled(on, |ui: &mut egui::Ui| kit::btn(ui, p, icon, label)))
}

/// A small tinted label; painted, so it wraps as a whole like a button.
fn pill(ui: &mut egui::Ui, text: &str, col: Color32) {
    let g = ui.painter().layout_no_wrap(text.to_string(), egui::FontId::proportional(11.5), col);
    let (r, _) = ui.allocate_exact_size(g.size() + egui::vec2(14.0, 2.0), egui::Sense::hover());
    ui.painter().rect_filled(r, 9.0, col.gamma_multiply(0.15));
    ui.painter().galley(r.center() - g.size() / 2.0, g, col);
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
    kv_with(ui, p, label, value, value, color, None);
}

/// [`kv`] with its own text to copy and one more icon button before the copy button (icon,
/// tooltip); true when that one is clicked. The copy buttons of a card share one column.
fn kv_with(ui: &mut egui::Ui, p: &Palette, label: &str, value: &str, copied: &str, color: Option<Color32>, extra: Option<(&str, &str)>) -> bool {
    let mut hit = false;
    ui.horizontal(|ui| {
        ui.set_min_height(26.0);
        let lw = (ui.available_width() * 0.34).clamp(88.0, 170.0);
        ui.allocate_ui_with_layout(egui::vec2(lw, 24.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_width(lw);
            ui.add(egui::Label::new(RichText::new(label).size(12.5).color(p.fg2)).truncate());
        });
        let buttons = if extra.is_some() { 2.0 } else { 1.0 } * (24.0 + ui.spacing().item_spacing.x);
        let vw = (ui.available_width() - buttons).max(40.0);
        ui.allocate_ui_with_layout(egui::vec2(vw, 24.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_width(vw);
            let r = ui.add(egui::Label::new(RichText::new(value).monospace().color(color.unwrap_or(p.fg))).truncate());
            r.on_hover_text(value);
        });
        if let Some((icon, tip)) = extra {
            hit = kit::icon_btn(ui, p, icon, tip).clicked();
        }
        if kit::icon_btn(ui, p, "copy", t("Sao chép")).clicked() {
            copy(ui.ctx(), copied);
        }
    });
    hit
}

/// The detail rows of a network, (label, value), as the CIDR tab shows and copies them.
fn net_rows(net: &Net) -> Vec<(&'static str, String)> {
    let mut rows: Vec<(&'static str, String)> = Vec::new();
    if net.addr != net.network() || net.prefix == net.width() {
        rows.push((t("Địa chỉ"), net.addr.to_string()));
    }
    rows.push((t("Mạng"), net.network().to_string()));
    rows.push((if net.v6() { t("Địa chỉ cuối") } else { t("Broadcast") }, net.last().to_string()));
    rows.push((t("Host đầu tiên"), net.first_host().to_string()));
    rows.push((t("Host cuối cùng"), net.last_host().to_string()));
    rows.push((t("Số host dùng được"), fmt_count(net.hosts(), net.host_bits())));
    rows.push((t("Tổng số địa chỉ"), fmt_count(net.total(), net.host_bits())));
    rows.push((t("Mặt nạ mạng"), format!("{}  (/{})", net.mask(), net.prefix)));
    rows.push((t("Wildcard mask"), net.wildcard().to_string()));
    match net.addr {
        IpAddr::V4(a) => {
            let v = u32::from(a);
            rows.push((t("Dạng số / hex"), format!("{v}  ·  0x{v:08X}")));
        }
        IpAddr::V6(a) => rows.push((t("Viết đầy đủ"), v6_expanded(a))),
    }
    rows.push((t("Tên PTR"), ptr_name(net.addr)));
    match net.addr {
        IpAddr::V6(a) => {
            for (label, value) in v6_embedded(a) {
                rows.push((t(label), value));
            }
        }
        IpAddr::V4(a) if net.prefix == 32 || net.addr != net.network() => {
            let (mapped, six) = v4_as_v6(a);
            rows.push((t("Dạng IPv4-mapped"), mapped));
            rows.push((t("Tiền tố 6to4"), six));
        }
        IpAddr::V4(_) => {}
    }
    rows
}

/// The whole detail card as plain text ("Mạng: 10.0.0.0" a line), for a ticket or a chat.
fn net_summary(net: &Net) -> String {
    let mut out = net.cidr();
    if let Some(c) = classify_net(net) {
        out.push_str(&format!(" · {}", c.label()));
    }
    for (label, value) in net_rows(net) {
        out.push_str(&format!("\n{label}: {value}"));
    }
    out
}

/// A table in a card, scrolled sideways when it is wider: two IPv6 addresses in a row stretched the
/// card past the right edge of the page.
fn table_scroll(ui: &mut egui::Ui, id: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::ScrollArea::horizontal().id_salt(("tb-net-table", id)).show(ui, |ui| {
        // The stripes reach past the text at both ends; without this the scroll area cut them
        // right at the first letter.
        egui::Frame::new().inner_margin(egui::Margin::symmetric(4, 2)).show(ui, add);
    });
}

/// `label` ("Gần đây:") and a chip per recent value; returns the one clicked.
fn recent_chips(ui: &mut egui::Ui, p: &Palette, label: &str, list: &[String]) -> Option<String> {
    if list.is_empty() {
        return None;
    }
    let mut picked = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
        ui.label(RichText::new(label).size(12.0).color(p.fg3));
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
    /// The state a screenshot asked for: cidr, range, cidrerr, merge, excluded, dns, dnserr, port,
    /// url, http or local.
    fn open_demo(&mut self, name: &str) {
        match name {
            "range" => self.s.cidr = "192.168.1.10 - 192.168.1.77".into(),
            "cidrerr" => self.s.cidr = "192.168.1.300/24".into(),
            "merge" => {
                self.s.tab = Tab::Merge;
                self.s.merge = format!("{MERGE_SAMPLE}\nnot a network");
            }
            "excluded" => {
                self.s.tab = Tab::Merge;
                self.s.merge = "10.0.0.0/24\n!10.0.0.0/8".into();
            }
            "dns" | "dnserr" => {
                self.s.tab = Tab::Dns;
                self.s.dns_host = if name == "dns" { "example.com" } else { "no-such-name.invalid" }.into();
                self.s.recent_dns = vec!["example.com".into(), "api.example.org".into()];
                self.dns = Some(demo::dns(&self.s.dns_host));
            }
            "port" => {
                self.s.tab = Tab::Port;
                self.s.port_host = "example.com".into();
                self.s.ports = COMMON_PORTS.into();
                self.s.recent_port_hosts = vec!["example.com".into(), "192.0.2.10".into()];
                self.s.recent_ports = vec!["80, 443".into(), "8000-8010".into()];
                self.s.timeout_ms = 1000;
                if let Ok(list) = parse_ports(COMMON_PORTS) {
                    self.port = Some(demo::ports("example.com".into(), &list, Duration::from_secs(1)));
                }
            }
            "url" => {
                self.s.tab = Tab::Url;
                self.s.url = "https://bank.example.com@203.0.113.9:8443/login?next=%2Fhome&utm_source=mail&id=42#top".into();
            }
            "http" => self.s.tab = Tab::Http,
            "local" => {
                self.s.tab = Tab::Local;
                self.local = Some(demo::local());
            }
            _ => {
                self.s.cidr = "192.168.1.77/26".into();
                self.s.recent_cidr = vec!["192.168.1.77/26".into(), "2001:db8::/48".into()];
                self.s.contains = "192.168.1.0/24".into();
                self.s.split = "4".into();
                self.s.vlsm = "20, 10, 2".into();
            }
        }
    }

    pub fn ui(&mut self, ui: &mut eframe::egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        show_load_problems(&ctx);
        self.poll();

        kit::toolbar_frame(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let room = ui.available_width();
            egui::ScrollArea::horizontal().id_salt("tb-net-tabs").show(ui, |ui| {
                ui.horizontal(|ui| {
                    // As tall as the bars of the other system pages.
                    ui.set_min_height(32.0);
                    let items = [
                        (Tab::Cidr, t("IP / CIDR")),
                        (Tab::Merge, t("Gộp mạng")),
                        (Tab::Dns, t("Tra DNS")),
                        (Tab::Port, t("Kiểm tra cổng")),
                        (Tab::Url, t("Soi URL")),
                        (Tab::Http, t("Mã HTTP")),
                        (Tab::Local, t("Máy này")),
                    ];
                    if kit::seg(ui, p, &mut self.s.tab, &items) {
                        self.focus_once = true;
                    }
                    // Alt+1…7 switch tabs, also from a text field (each tab focuses its field, so a
                    // "no field focused" rule made the keys work once). Ctrl+digits belong to the
                    // app's tool switcher, which used to switch away at the same time.
                    let keys = [egui::Key::Num1, egui::Key::Num2, egui::Key::Num3, egui::Key::Num4, egui::Key::Num5, egui::Key::Num6, egui::Key::Num7];
                    for (k, (tab, _)) in keys.iter().zip(items.iter()) {
                        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::ALT, *k)) {
                            self.s.tab = *tab;
                            self.focus_once = true;
                        }
                    }
                    // Without room the tabs take the whole line; the icon would sit past its end.
                    let labels: Vec<&str> = items.iter().map(|x| x.1).collect();
                    if room >= seg_w(ui, &labels) + 15.0 + 8.0 {
                        crate::icons::show(ui, "keyboard", 15.0, p.fg3).on_hover_text(t("Phím tắt:\nAlt+1…7: chuyển thẻ\nEnter trong ô nhập: chạy\nEsc: huỷ tra DNS / dừng kiểm tra cổng / xoá ô tìm mã HTTP\nAlt+↑ / Alt+↓: mạng liền trước / kế tiếp (thẻ IP / CIDR)\nTra DNS và kiểm tra cổng chỉ chạy khi bạn bấm."));
                    }
                });
            });
        });
        let y = ui.min_rect().bottom();
        ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, p.border));

        let tab_before = self.s.tab;
        egui::ScrollArea::vertical().id_salt("tb-net-body").auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin::same(12)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 8.0;
                match self.s.tab {
                    Tab::Cidr => self.cidr_ui(ui, p, &ctx),
                    Tab::Dns => self.dns_ui(ui, p, &ctx),
                    Tab::Port => self.port_ui(ui, p, &ctx),
                    Tab::Local => self.local_ui(ui, p, &ctx),
                    Tab::Merge => self.merge_ui(ui, p, &ctx),
                    Tab::Url => self.url_ui(ui, p, &ctx),
                    Tab::Http => self.http_ui(ui, p, &ctx),
                }
            });
        });
        // A tab switched from inside a page (URL → ports, adapter → CIDR) focuses its field on
        // the next frame; clearing the flag outright here used to swallow that request.
        self.focus_once = self.s.tab != tab_before;

        // Debounced: each change restarts the clock; the write happens off the UI thread once the
        // settings have been still for SAVE_DEBOUNCE.
        let now = Instant::now();
        if self.note_change() {
            self.dirty_since = Some(now);
        }
        if let Some(since) = self.dirty_since {
            match save_wait(since, now) {
                None => {
                    self.dirty_since = None;
                    save_saved(&self.last_saved, false);
                }
                Some(wait) => ctx.request_repaint_after(wait),
            }
        }
    }

    /// Whether what gets written changed since the last look; `last_saved` is then the new state.
    fn note_change(&mut self) -> bool {
        let last = &self.last_saved;
        let Some(now) = self.s.as_written(|s| (s != last).then(|| s.clone())) else { return false };
        self.last_saved = now;
        true
    }

    fn poll(&mut self) {
        // A worker that died without an answer (a panic in the resolver or the adapter walk)
        // drops its sender: show an error instead of a spinner that never ends.
        if let Some((host, rx, since)) = &self.dns_rx {
            match rx.try_recv() {
                Ok(r) => {
                    self.dns = Some(r);
                    self.dns_rx = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    let ms = since.elapsed().as_secs_f64() * 1000.0;
                    self.dns = Some(DnsResult { host: host.clone(), addrs: Vec::new(), ms, err: Some(t("Tiến trình tra cứu dừng đột ngột").to_string()) });
                    self.dns_rx = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.local_rx {
            match rx.try_recv() {
                Ok(r) => {
                    self.local = Some(r);
                    self.local_rx = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.local = Some(LocalInfo { hostname: String::new(), out_v4: None, out_v6: None, adapters: Err(t("Tiến trình tra cứu dừng đột ngột").to_string()) });
                    self.local_rx = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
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
            if r.lost_focus() && (parse_net(&self.s.cidr).is_ok() || matches!(parse_range(&self.s.cidr), Some(Ok(_)))) {
                push_recent(&mut self.s.recent_cidr, &self.s.cidr.clone());
            }
            if let Some(v) = recent_chips(ui, p, t("Gần đây:"), &self.s.recent_cidr) {
                self.s.cidr = v;
            }
        });

        let net = match parse_net(&self.s.cidr) {
            Ok(n) => n,
            Err(e) => {
                if self.s.cidr.trim().is_empty() {
                    kit::empty_state(ui, p, "globe", t("Máy tính IP / CIDR"), t("Nhập IPv4 hoặc IPv6, có tiền tố (/24) hoặc mặt nạ (255.255.255.0), hoặc một khoảng \"đầu - cuối\"."), |_| {});
                } else if let Some(r) = parse_range(&self.s.cidr) {
                    self.range_ui(ui, p, ctx, r);
                } else {
                    ui.horizontal_wrapped(|ui| {
                        crate::icons::show(ui, "alert", 16.0, red(p));
                        ui.label(RichText::new(e).color(red(p)));
                    });
                }
                return;
            }
        };

        // Previous / next network of the same size: buttons and Alt+↑ / Alt+↓.
        let (prev, next) = (net.neighbor(false), net.neighbor(true));
        let mut nav: Option<Net> = None;
        if let Some(n) = prev.filter(|_| ctx.input_mut(|i| i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowUp))) {
            nav = Some(n);
        }
        if let Some(n) = next.filter(|_| ctx.input_mut(|i| i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowDown))) {
            nav = Some(n);
        }

        // Details.
        card(ui, p, |ui| {
            bar_row(ui, true, |ui| {
                title(ui, &net.cidr());
                kit::badge(ui, p, if net.v6() { "IPv6" } else { "IPv4" });
                let class = classify_net(&net);
                let (label, col) = match class {
                    Some(c) => (c.label().to_string(), if c.is_public() { amber(p) } else { green(p) }),
                    None => (t("Nhiều loại địa chỉ").to_string(), p.fg2),
                };
                pill(ui, &label, col);
                let need = 3.0 * 24.0 + 3.0 * ui.spacing().item_spacing.x;
                trailing(ui, need, |ui| {
                    for (n, icon, tip) in [(next, "arrow-down", t("Mạng kế tiếp cùng cỡ (Alt+↓)")), (prev, "arrow-up", t("Mạng liền trước cùng cỡ (Alt+↑)"))] {
                        let r = ui.add_enabled(n.is_some(), |ui: &mut egui::Ui| kit::icon_btn(ui, p, icon, tip));
                        let r = match n {
                            Some(n) => r.on_hover_text(n.cidr()),
                            None => r.on_disabled_hover_text(t("Đã tới đầu hoặc cuối dải địa chỉ")),
                        };
                        if r.clicked() {
                            nav = n;
                        }
                    }
                    if kit::icon_btn(ui, p, "copy", t("Sao chép toàn bộ thông tin dạng văn bản")).clicked() {
                        copy(ctx, net_summary(&net));
                    }
                });
            });
            if net.has_host_bits() {
                hint(ui, p, &tf(format!("{} là một địa chỉ trong mạng {}", net.addr, net.cidr())));
            }
            ui.add_space(2.0);
            // Rows of one table, not separate paragraphs: closer together.
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                for (label, value) in net_rows(&net) {
                    kv(ui, p, label, &value, None);
                }
            });
            if !net.v6() && net.prefix == 31 {
                hint(ui, p, t("/31: cả hai địa chỉ dùng được cho liên kết điểm-điểm (RFC 3021)."));
            }
            if net.v6() {
                hint(ui, p, t("IPv6 không có broadcast: mọi địa chỉ trong mạng đều tính là host."));
            }
        });
        if let Some(n) = nav {
            self.s.cidr = n.cidr();
            push_recent(&mut self.s.recent_cidr, &self.s.cidr.clone());
        }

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
            ui.horizontal_wrapped(|ui| {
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
            bar_row(ui, true, |ui| {
                ui.label(RichText::new(info).size(12.5).color(p.fg2));
                let need = btn_w(ui, t("Sao chép danh sách")) + 4.0;
                trailing(ui, need, |ui| {
                    if kit::btn(ui, p, "copy", t("Sao chép danh sách")).clicked() {
                        copy(ctx, rows.iter().map(|n| n.cidr()).collect::<Vec<_>>().join("\n"));
                    }
                });
            });
            table_scroll(ui, "split", |ui| {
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
            });
            if let Some(c) = count {
                if c > shown as u128 {
                    hint(ui, p, &tf(format!("Hiện {shown} mạng con đầu, còn {} mạng con nữa.", group_digits(c - shown as u128))));
                }
            } else {
                hint(ui, p, &tf(format!("Hiện {shown} mạng con đầu.")));
            }
        });

        // VLSM: subnets sized to host counts.
        card(ui, p, |ui| {
            ui.horizontal_wrapped(|ui| {
                title(ui, t("Chia theo số host (VLSM)"));
                ui.label(RichText::new(t("số host từng mạng con, ví dụ 50, 20, 10")).size(11.5).color(p.fg3));
            });
            field(ui, &mut self.s.vlsm, "50, 20, 10, 2", ui.available_width().min(320.0));
            if self.s.vlsm.trim().is_empty() {
                return;
            }
            let plan = parse_host_counts(&self.s.vlsm).and_then(|needs| vlsm(&net, &needs));
            let plan = match plan {
                Ok(v) => v,
                Err(e) => {
                    ui.label(RichText::new(e).color(red(p)));
                    return;
                }
            };
            let used: u128 = plan.iter().map(|x| x.2.total().unwrap_or(0)).fold(0u128, |a, b| a.saturating_add(b));
            let free = net.total().map(|all| all.saturating_sub(used));
            let rows_text = || plan.iter().map(|(i, n, s)| format!("{}\t{n}\t{}\t{} – {}", i + 1, s.cidr(), s.first_host(), s.last_host())).collect::<Vec<_>>().join("\n");
            bar_row(ui, true, |ui| {
                let info = match free {
                    Some(f) => tf(format!("{} mạng con, còn trống {} địa chỉ", plan.len(), group_digits(f))),
                    None => tf(format!("{} mạng con", plan.len())),
                };
                ui.label(RichText::new(info).size(12.5).color(p.fg2));
                let need = btn_w(ui, t("Sao chép bảng")) + 4.0;
                trailing(ui, need, |ui| {
                    if kit::btn(ui, p, "table", t("Sao chép bảng")).on_hover_text(t("Sao chép dạng bảng (TSV), dán được vào Excel")).clicked() {
                        copy(ctx, rows_text());
                    }
                });
            });
            table_scroll(ui, "vlsm", |ui| {
                egui::Grid::new("tb-net-vlsm").striped(true).num_columns(4).spacing(egui::vec2(14.0, 4.0)).show(ui, |ui| {
                    for h in ["#", t("Cần"), t("Mạng"), t("Dải host")] {
                        ui.label(RichText::new(h).size(12.0).color(p.fg3));
                    }
                    ui.end_row();
                    for (i, n, s) in &plan {
                        ui.label(RichText::new((i + 1).to_string()).size(12.0).color(p.fg3));
                        let room = fmt_count(s.hosts(), s.host_bits());
                        ui.label(RichText::new(group_digits(*n)).size(12.0).color(p.fg2)).on_hover_text(tf(format!("Dùng được {room} host")));
                        let c = ui.add(egui::Label::new(RichText::new(s.cidr()).monospace()).sense(egui::Sense::click())).on_hover_text(t("Bấm để sao chép"));
                        if c.clicked() {
                            copy(ctx, s.cidr());
                        }
                        ui.label(RichText::new(format!("{} – {}", s.first_host(), s.last_host())).monospace().color(p.fg2));
                        ui.end_row();
                    }
                });
            });
            if !net.v6() {
                hint(ui, p, t("Mỗi mạng IPv4 cộng thêm địa chỉ mạng và broadcast rồi làm tròn lên lũy thừa của 2; mạng lớn được cấp trước để không lệch ranh giới."));
            }
        });
    }

    /// An address range typed in the CIDR field: the CIDR blocks that cover it exactly.
    fn range_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, r: Result<Vec<Net>, String>) {
        let blocks = match r {
            Ok(v) => v,
            Err(e) => {
                ui.label(RichText::new(e).color(red(p)));
                return;
            }
        };
        let (Some(first), Some(last)) = (blocks.first(), blocks.last()) else { return };
        let (lo, hi) = (first.network(), last.last());
        let v6 = first.v6();
        let total = address_total(&blocks, v6);
        let mut pick: Option<String> = None;
        card(ui, p, |ui| {
            bar_row(ui, true, |ui| {
                title(ui, t("Khoảng địa chỉ"));
                kit::badge(ui, p, if v6 { "IPv6" } else { "IPv4" });
                let need = btn_w(ui, t("Sao chép danh sách")) + 4.0;
                trailing(ui, need, |ui| {
                    if kit::btn(ui, p, "copy", t("Sao chép danh sách")).clicked() {
                        copy(ctx, blocks.iter().map(|n| n.cidr()).collect::<Vec<_>>().join("\n"));
                    }
                });
            });
            kv(ui, p, t("Từ"), &lo.to_string(), None);
            kv(ui, p, t("Đến"), &hi.to_string(), None);
            let count = match total {
                Some(c) => group_digits(c),
                None => format!("2^128 = {TWO_POW_128}"),
            };
            kv(ui, p, t("Số địa chỉ"), &count, None);
            hint(ui, p, &tf(format!("Cần {} khối CIDR để phủ đúng khoảng này. Bấm một khối để xem chi tiết.", blocks.len())));
            table_scroll(ui, "range", |ui| {
                egui::Grid::new("tb-net-range").striped(true).num_columns(2).spacing(egui::vec2(14.0, 4.0)).show(ui, |ui| {
                    for n in &blocks {
                        let c = ui.add(egui::Label::new(RichText::new(n.cidr()).monospace()).sense(egui::Sense::click())).on_hover_text(t("Bấm để xem chi tiết"));
                        if c.clicked() {
                            pick = Some(n.cidr());
                        }
                        ui.label(RichText::new(fmt_count(n.total(), n.host_bits())).size(12.0).color(p.fg2));
                        ui.end_row();
                    }
                });
            });
        });
        if let Some(c) = pick {
            self.s.cidr = c;
        }
    }

    // ----- DNS -----

    fn start_dns(&mut self, ctx: &egui::Context) {
        let (host, _) = parse_target(&self.s.dns_host);
        if host.is_empty() {
            return;
        }
        // The system resolver does not take Unicode names reliably: "bücher.example" goes out
        // as "xn--bcher-kva.example".
        push_recent(&mut self.s.recent_dns, &host);
        let host = resolver_host(&host);
        // A cancelled lookup must not leave the answer for the previous name on show.
        self.dns = None;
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
                let bw = btn_w(ui, if busy { t("Huỷ") } else { t("Tra DNS") });
                let bw = if busy { bw } else { bw.max(96.0) };
                let w = (ui.available_width() - bw - ui.spacing().item_spacing.x).max(120.0);
                let r = field(ui, &mut self.s.dns_host, "example.com", w);
                if self.focus_once {
                    r.request_focus();
                }
                if busy {
                    // The system resolver cannot be interrupted: cancelling drops the pending
                    // answer, and the worker thread ends on its own when the resolver returns.
                    let stop = kit::btn(ui, p, "stop", t("Huỷ")).on_hover_text(t("Huỷ tra cứu (Esc)"));
                    if stop.clicked() || ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
                        self.dns_rx = None;
                    }
                } else {
                    let empty = self.s.dns_host.trim().is_empty();
                    let go = ui.add_enabled(!empty, kit::primary(t("Tra DNS"), p).min_size(egui::vec2(bw, 30.0)));
                    let go = if empty { go.on_disabled_hover_text(t("Nhập tên miền trước")) } else { go };
                    if go.clicked() || enter(ui, &r) {
                        self.start_dns(ctx);
                    }
                }
            });
            if let Some(v) = recent_chips(ui, p, t("Gần đây:"), &self.s.recent_dns) {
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
        let mut open_cidr: Option<String> = None;
        card(ui, p, |ui| {
            bar_row(ui, true, |ui| {
                title(ui, &r.host);
                ui.label(RichText::new(format!("{:.1} ms", r.ms)).size(11.5).color(p.fg3));
                if !r.addrs.is_empty() {
                    let v4 = r.addrs.iter().filter(|a| a.is_ipv4()).count();
                    kit::badge(ui, p, &format!("A {v4}"));
                    kit::badge(ui, p, &format!("AAAA {}", r.addrs.len() - v4));
                }
                if !r.addrs.is_empty() {
                    let need = btn_w(ui, t("Sao chép tất cả")) + 4.0;
                    trailing(ui, need, |ui| {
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
                if kv_with(ui, p, &format!("{kind} · {}", class.label()), &a.to_string(), &a.to_string(), None, Some(("calculator", t("Mở trong máy tính CIDR")))) {
                    open_cidr = Some(a.to_string());
                }
            }
        });
        if let Some(c) = open_cidr {
            push_recent(&mut self.s.recent_cidr, &c);
            self.s.cidr = c;
            self.s.tab = Tab::Cidr;
        }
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
        let host = resolver_host(&host);
        let timeout = Duration::from_millis(self.s.timeout_ms.clamp(100, 10_000) as u64);
        if let Some(j) = &self.port {
            j.cancel.store(true, Ordering::SeqCst);
        }
        self.port = Some(start_ports(ctx, host, ports, timeout));
    }

    fn port_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        // A stopped check counts as done at once: the name lookup and the connections already in
        // flight cannot be interrupted, and waiting on them used to leave "Dừng" stuck for up to
        // the resolver's own timeout.
        let running = self.port.as_ref().is_some_and(|j| !j.cancel.load(Ordering::SeqCst) && !j.shared.lock().map(|s| s.finished).unwrap_or(true));
        if running && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            if let Some(j) = &self.port {
                j.cancel.store(true, Ordering::SeqCst);
            }
        }
        card(ui, p, |ui| {
            // The two columns share the width: a column in a wrapping row never moves to the next
            // line, so in a narrow pane the second one ran off the right edge.
            let whole = ui.available_width();
            let col_w = ((whole - 8.0) / 2.0).clamp(80.0, 320.0);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
                ui.vertical(|ui| {
                    ui.label(RichText::new(t("Máy chủ")).size(12.0).color(p.fg2));
                    let r = field(ui, &mut self.s.port_host, "example.com  ·  10.0.0.5", col_w);
                    if self.focus_once {
                        r.request_focus();
                    }
                    if enter(ui, &r) && !running {
                        self.start_port_check(ctx);
                    }
                });
                ui.vertical(|ui| {
                    ui.label(RichText::new(t("Cổng")).size(12.0).color(p.fg2));
                    // The list of ports is the long one: it takes the room left.
                    let r = field(ui, &mut self.s.ports, "80, 443, 8000-8010", (whole - col_w - 8.0).clamp(80.0, 760.0));
                    if enter(ui, &r) && !running {
                        self.start_port_check(ctx);
                    }
                });
            });
            bar_row(ui, true, |ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
                ui.label(RichText::new(t("Chờ tối đa")).size(12.0).color(p.fg2));
                kit::seg(ui, p, &mut self.s.timeout_ms, &[(300, t("0,3 s")), (1000, "1 s"), (3000, "3 s")]);
                if kit::btn(ui, p, "list", t("Cổng phổ biến")).on_hover_text(COMMON_PORTS).clicked() {
                    self.s.ports = COMMON_PORTS.into();
                }
                if running {
                    if kit::btn(ui, p, "stop", t("Dừng kiểm tra")).on_hover_text(t("Dừng (Esc)")).clicked() {
                        if let Some(j) = &self.port {
                            j.cancel.store(true, Ordering::SeqCst);
                        }
                    }
                } else {
                    let ok = !self.s.port_host.trim().is_empty();
                    let go = ui.add_enabled(ok, kit::primary(t("Kiểm tra"), p).min_size(egui::vec2(96.0, 30.0)));
                    let go = if ok { go } else { go.on_disabled_hover_text(t("Nhập máy chủ cần kiểm tra")) };
                    if go.clicked() {
                        self.start_port_check(ctx);
                    }
                }
                // This page opens TCP connections only: ping itself is run in a terminal.
                let ping = ping_command(&self.s.port_host);
                let b = btn_on(ui, p, ping.is_some(), "terminal", t("Sao chép lệnh ping"));
                match ping {
                    Some(cmd) => {
                        let tip = format!("{cmd}\n{}", t("Trang này chỉ thử cổng TCP: dán lệnh vào Terminal để ping."));
                        if b.on_hover_text(tip).clicked() {
                            ctx.copy_text(cmd.clone());
                            kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã sao chép: {cmd}")));
                        }
                    }
                    None => {
                        b.on_disabled_hover_text(if self.s.port_host.trim().is_empty() { t("Nhập máy chủ cần kiểm tra") } else { t("Tên máy chủ chỉ gồm chữ, số và . - _, hoặc một địa chỉ IP") });
                    }
                }
            });
            // Two rows of chips, two fields: each row says which one it fills.
            if let Some(v) = recent_chips(ui, p, t("Máy chủ gần đây:"), &self.s.recent_port_hosts) {
                self.s.port_host = v;
            }
            if let Some(v) = recent_chips(ui, p, t("Cổng gần đây:"), &self.s.recent_ports) {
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
            let errs = rows.iter().filter(|r| r.state == Some(PortState::Error)).count();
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
                if errs > 0 {
                    ui.label(RichText::new(tf(format!("{errs} lỗi"))).color(red(p)));
                }
            });
            if let Some(e) = &error {
                ui.label(RichText::new(e).color(red(p)));
                return;
            }
            if !finished && cancelled {
                ui.label(RichText::new(tf(format!("Đã dừng: {done} / {} cổng", rows.len()))).size(12.0).color(p.fg3));
            } else if !finished {
                let f = if rows.is_empty() { 0.0 } else { done as f32 / rows.len() as f32 };
                ui.add(egui::ProgressBar::new(f).desired_width(ui.available_width()).text(format!("{done} / {} · {:.1} s", rows.len(), since.as_secs_f32())));
                ctx.request_repaint_after(Duration::from_millis(100));
            } else {
                let what = if cancelled { t("Đã dừng") } else { t("Xong") };
                ui.label(RichText::new(tf(format!("{what}: {done} / {} cổng trong {:.1} s", rows.len(), elapsed.as_secs_f32()))).size(12.0).color(p.fg3));
            }
            if cfg!(windows) && tout > 0 && short_wait(job.timeout) {
                hint(ui, p, t("Windows cần khoảng 2 giây mới báo một cổng bị từ chối: với thời gian chờ ngắn, cổng đóng cũng hiện \"hết giờ\". Chọn 3 s để phân biệt cổng đóng với cổng bị lọc."));
            }
            bar_row(ui, true, |ui| {
                ui.checkbox(&mut self.s.open_only, t("Chỉ hiện cổng mở"));
                let need = btn_w(ui, t("Sao chép bảng")) + btn_w(ui, t("Sao chép cổng mở")) + 12.0;
                trailing(ui, need, |ui| {
                    if done > 0 && kit::btn(ui, p, "table", t("Sao chép bảng")).on_hover_text(t("Sao chép toàn bộ kết quả dạng bảng (TSV), dán được vào Excel")).clicked() {
                        copy(ctx, ports_tsv(&host, ip, &rows, cancelled));
                    }
                    if open > 0 && kit::btn(ui, p, "copy", t("Sao chép cổng mở")).clicked() {
                        copy(ctx, rows.iter().filter(|r| r.state == Some(PortState::Open)).map(|r| r.port.to_string()).collect::<Vec<_>>().join(", "));
                    }
                });
            });
            table_scroll(ui, "ports", |ui| {
            egui::Grid::new("tb-net-ports").striped(true).num_columns(4).spacing(egui::vec2(16.0, 4.0)).show(ui, |ui| {
                for h in [t("Cổng"), t("Trạng thái"), t("Thời gian"), t("Tên dịch vụ")] {
                    ui.label(RichText::new(h).size(12.0).color(p.fg3));
                }
                ui.end_row();
                for r in &rows {
                    if self.s.open_only && r.state != Some(PortState::Open) {
                        continue;
                    }
                    ui.label(RichText::new(r.port.to_string()).monospace());
                    let label = port_state_label(r.state, cancelled);
                    let col = match r.state {
                        None => p.fg3,
                        Some(PortState::Open) => green(p),
                        Some(PortState::Closed) => p.fg2,
                        Some(PortState::Timeout) => amber(p),
                        Some(PortState::Error) => red(p),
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
            });
            if self.s.open_only && open == 0 && finished {
                hint(ui, p, t("Không có cổng nào mở."));
            }
        });
    }

    // ----- merge -----

    fn merge_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        card(ui, p, |ui| {
            bar_row(ui, true, |ui| {
                title(ui, t("Danh sách mạng"));
                let need = 30.0 + btn_w(ui, t("Ví dụ")) + btn_w(ui, t("Hoàn tác")) + 16.0;
                trailing(ui, need, |ui| {
                    if !self.s.merge.is_empty() && kit::btn(ui, p, "trash", "").on_hover_text(t("Xoá danh sách")).clicked() {
                        self.merge_undo = Some(std::mem::take(&mut self.s.merge));
                    }
                    if kit::btn(ui, p, "note", t("Ví dụ")).clicked() {
                        if !self.s.merge.trim().is_empty() && self.s.merge != MERGE_SAMPLE {
                            self.merge_undo = Some(self.s.merge.clone());
                        }
                        self.s.merge = MERGE_SAMPLE.into();
                    }
                    if let Some(old) = self.merge_undo.clone() {
                        if kit::btn(ui, p, "history", t("Hoàn tác")).on_hover_text(t("Trả lại danh sách trước lần xoá hoặc thay gần nhất")).clicked() {
                            self.s.merge = old;
                            self.merge_undo = None;
                        }
                    }
                });
            });
            let r = ui.add(
                egui::TextEdit::multiline(&mut self.s.merge)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(f32::INFINITY)
                    .desired_rows(6)
                    .margin(egui::Margin::symmetric(10, 8))
                    .hint_text("10.0.0.0/25\n10.0.0.128/25\n192.168.1.10 - 192.168.1.20"),
            );
            if self.focus_once {
                r.request_focus();
            }
            if r.changed() {
                // Typing makes the list the user's again: an old undo would throw that away.
                self.merge_undo = None;
            }
            hint(ui, p, t("Mỗi dòng một mạng (hoặc cách nhau bởi dấu phẩy): CIDR, địa chỉ đơn, địa chỉ + mặt nạ, hoặc khoảng \"đầu - cuối\". Phần sau dấu # là ghi chú, được bỏ qua."));
            hint(ui, p, t("Thêm ! trước một dòng để loại trừ mạng đó, ví dụ 0.0.0.0/0 rồi !10.0.0.0/8 (danh sách AllowedIPs cho VPN)."));
        });
        if self.s.merge.trim().is_empty() {
            kit::empty_state(ui, p, "merge", t("Gộp và tóm tắt mạng"), t("Dán các dải IP để gộp thành ít khối CIDR nhất, hoặc đổi một khoảng địa chỉ thành CIDR."), |_| {});
            return;
        }
        let cached = match &self.merge_cache {
            Some((text, r)) if *text == self.s.merge => r.clone(),
            _ => {
                let (nets, minus, errs) = parse_net_list_ex(&self.s.merge);
                let merged = if minus.is_empty() { merge_nets(&nets) } else { exclude_nets(&nets, &minus) };
                let ov = overlaps(&nets);
                let r = Arc::new((nets, errs, merged, minus.len(), ov));
                self.merge_cache = Some((self.s.merge.clone(), r.clone()));
                r
            }
        };
        let (nets, errs, merged, excluded, ov) = (&cached.0, &cached.1, &cached.2, cached.3, &cached.4);
        if !errs.is_empty() {
            card(ui, p, |ui| {
                ui.label(RichText::new(tf(format!("{} dòng không đọc được", errs.len()))).color(red(p)));
                for e in errs.iter().take(6) {
                    ui.add(egui::Label::new(RichText::new(e).size(12.0).color(p.fg2)).truncate()).on_hover_text(e);
                }
                if errs.len() > 6 {
                    hint(ui, p, &tf(format!("… và {} dòng nữa", errs.len() - 6)));
                }
            });
        }
        if !ov.is_empty() {
            card(ui, p, |ui| {
                ui.horizontal_wrapped(|ui| {
                    crate::icons::show(ui, "alert", 15.0, amber(p));
                    ui.label(RichText::new(tf(format!("Mạng thừa, nằm trong mạng khác hoặc lặp lại: {}", ov.len()))).color(amber(p)));
                });
                for (inner, outer) in ov.iter().take(6) {
                    let msg = if inner == outer { tf(format!("{} lặp lại", inner.cidr())) } else { tf(format!("{} nằm trong {}", inner.cidr(), outer.cidr())) };
                    ui.add(egui::Label::new(RichText::new(&msg).monospace().size(12.0).color(p.fg2)).truncate()).on_hover_text(&msg);
                }
                if ov.len() > 6 {
                    hint(ui, p, &tf(format!("… và {} mạng nữa", ov.len() - 6)));
                }
                hint(ui, p, t("Thường là tuyến hoặc luật tường lửa thừa; kết quả gộp bên dưới đã bỏ chúng."));
            });
        }
        if nets.is_empty() {
            return;
        }
        card(ui, p, |ui| {
            bar_row(ui, true, |ui| {
                title(ui, t("Sau khi gộp"));
                ui.label(RichText::new(tf(format!("{} khối → {} khối", nets.len(), merged.len()))).size(12.0).color(p.fg3));
                if excluded > 0 {
                    ui.label(RichText::new(tf(format!("(đã trừ {excluded} khối)"))).size(12.0).color(amber(p)));
                }
                if merged.is_empty() {
                    return;
                }
                let need = btn_w(ui, t("Sao chép danh sách")) + btn_w(ui, t("Thay danh sách")) + 12.0;
                trailing(ui, need, |ui| {
                    if kit::btn(ui, p, "copy", t("Sao chép danh sách")).clicked() {
                        copy(ctx, merged.iter().map(|n| n.cidr()).collect::<Vec<_>>().join("\n"));
                    }
                    let tip = if errs.is_empty() { t("Thay danh sách ở trên bằng kết quả gộp") } else { t("Thay danh sách ở trên bằng kết quả gộp (các dòng lỗi sẽ mất; có thể hoàn tác)") };
                    if kit::btn(ui, p, "arrow-up", t("Thay danh sách")).on_hover_text(tip).clicked() {
                        let new = merged.iter().map(|n| n.cidr()).collect::<Vec<_>>().join("\n");
                        self.merge_undo = Some(std::mem::replace(&mut self.s.merge, new));
                    }
                });
            });
            if merged.is_empty() {
                hint(ui, p, t("Không còn địa chỉ nào sau khi loại trừ."));
                return;
            }
            table_scroll(ui, "merge", |ui| {
                egui::Grid::new("tb-net-merge").striped(true).num_columns(3).spacing(egui::vec2(14.0, 4.0)).show(ui, |ui| {
                    for h in [t("Mạng"), t("Số địa chỉ"), t("Dải")] {
                        ui.label(RichText::new(h).size(12.0).color(p.fg3));
                    }
                    ui.end_row();
                    for n in merged.iter().take(MAX_SPLIT_ROWS) {
                        let c = ui.add(egui::Label::new(RichText::new(n.cidr()).monospace()).sense(egui::Sense::click())).on_hover_text(t("Bấm để sao chép"));
                        if c.clicked() {
                            copy(ctx, n.cidr());
                        }
                        ui.label(RichText::new(fmt_count(n.total(), n.host_bits())).size(12.0).color(p.fg2));
                        ui.label(RichText::new(format!("{} – {}", n.network(), n.last())).monospace().color(p.fg2));
                        ui.end_row();
                    }
                });
            });
            if merged.len() > MAX_SPLIT_ROWS {
                hint(ui, p, &tf(format!("Hiện {MAX_SPLIT_ROWS} khối đầu, còn {} khối nữa.", merged.len() - MAX_SPLIT_ROWS)));
            }
        });
        // Everything was excluded: there is no network to name, only an empty card.
        if merged.is_empty() {
            return;
        }
        card(ui, p, |ui| {
            title(ui, t("Mạng nhỏ nhất chứa tất cả"));
            for v6 in [false, true] {
                let fam: Vec<Net> = merged.iter().copied().filter(|n| n.v6() == v6).collect();
                let Some(sup) = supernet(&fam) else { continue };
                let covered = address_total(&fam, v6);
                kv(ui, p, if v6 { "IPv6" } else { "IPv4" }, &sup.cidr(), None);
                if let (Some(all), Some(c)) = (sup.total(), covered) {
                    if all > c {
                        hint(ui, p, &tf(format!("Gồm thêm {} địa chỉ không có trong danh sách.", group_digits(all - c))));
                    } else {
                        hint(ui, p, t("Đúng bằng danh sách, không thừa địa chỉ nào."));
                    }
                }
            }
        });
    }

    // ----- URL -----

    fn url_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        card(ui, p, |ui| {
            title(ui, t("URL hoặc tên máy"));
            let r = field(ui, &mut self.s.url, "https://user@example.com:8443/path?q=1#top", ui.available_width());
            if self.focus_once {
                r.request_focus();
            }
            hint(ui, p, t("Chỉ phân tích trên máy, không gửi gì ra mạng: scheme, tên máy, cổng, tham số, tên miền quốc tế (Punycode), IP viết ngụy trang, mẹo user@host."));
        });
        if self.s.url.trim().is_empty() {
            kit::empty_state(ui, p, "link", t("Soi một URL"), t("Dán một đường link để xem nó thật sự trỏ tới đâu trước khi mở."), |ui| {
                for ex in URL_EXAMPLES {
                    if kit::btn(ui, p, "", ex).clicked() {
                        self.s.url = ex.to_string();
                    }
                }
            });
            return;
        }
        let u = match parse_url(&self.s.url) {
            Ok(u) => u,
            Err(e) => {
                ui.label(RichText::new(e).color(red(p)));
                return;
            }
        };
        let mut checks = url_checks(&u);
        let clean = strip_tracking(&self.s.url);
        if let Some((_, keys)) = &clean {
            let list = clip(&keys.join(", "), 120);
            checks.push((Level::Info, tf(format!("Có tham số theo dõi ({list}): bấm \"Link sạch\" để sao chép link đã bỏ chúng"))));
            checks.sort_by_key(|x| level_rank(x.0));
        }
        card(ui, p, |ui| {
            title(ui, t("Kết quả kiểm tra"));
            for (lvl, msg) in &checks {
                ui.horizontal_top(|ui| {
                    let (icon, col) = match lvl {
                        Level::Ok => ("ok", green(p)),
                        Level::Info => ("info", p.fg3),
                        Level::Warn => ("alert", amber(p)),
                        Level::Bad => ("alert", red(p)),
                    };
                    crate::icons::show(ui, icon, 15.0, col);
                    ui.add(egui::Label::new(RichText::new(msg).color(if *lvl == Level::Info { p.fg2 } else { col })).wrap());
                });
            }
        });
        let mut go_dns = false;
        let mut go_port = false;
        let has_host = !u.host.is_empty();
        card(ui, p, |ui| {
            bar_row(ui, true, |ui| {
                title(ui, t("Các phần"));
                let mut need = 4.0;
                if has_host {
                    need += btn_w(ui, t("Kiểm tra cổng…")) + btn_w(ui, t("Tra DNS")) + 16.0;
                }
                if clean.is_some() {
                    need += btn_w(ui, t("Link sạch")) + 8.0;
                }
                trailing(ui, need, |ui| {
                    if has_host {
                        go_port = kit::btn(ui, p, "zap", t("Kiểm tra cổng…")).on_hover_text(t("Điền sẵn sang thẻ Kiểm tra cổng; chỉ chạy khi bạn bấm Kiểm tra")).clicked();
                        go_dns = kit::btn(ui, p, "search", t("Tra DNS")).on_hover_text(t("Phân giải tên máy này qua DNS (gửi truy vấn ra mạng)")).clicked();
                    }
                    if let Some((url, _)) = &clean {
                        let tip = tf(format!("Sao chép link đã bỏ tham số theo dõi:\n{}", clip(url, 300)));
                        if kit::btn(ui, p, "filter", t("Link sạch")).on_hover_text(tip).clicked() {
                            copy(ctx, url.clone());
                        }
                    }
                });
            });
            ui.spacing_mut().item_spacing.y = 2.0;
            if !u.scheme.is_empty() {
                kv(ui, p, "Scheme", &u.scheme, None);
            }
            if !u.user.is_empty() {
                kv(ui, p, t("Người dùng"), &u.user, Some(amber(p)));
            }
            if has_host {
                kv(ui, p, t("Tên máy"), &u.host, None);
                if !u.host.is_ascii() {
                    if let Some(a) = host_to_ascii(&u.host) {
                        kv(ui, p, t("Dạng ASCII (Punycode)"), &a, None);
                    }
                }
                if let Some(ip) = obfuscated_v4(&u.host) {
                    kv(ui, p, t("IP thật"), &ip.to_string(), Some(red(p)));
                }
                let port = match (u.port, default_port(&u.scheme)) {
                    (Some(x), _) => x.to_string(),
                    (None, Some(d)) => tf(format!("{d} (mặc định)")),
                    (None, None) => "—".into(),
                };
                kv(ui, p, t("Cổng"), &port, None);
            }
            if !u.path.is_empty() {
                let label = if has_host || u.scheme == "file" { t("Đường dẫn") } else { t("Nội dung") };
                kv(ui, p, label, &percent_decode(&u.path, false), None);
            }
            for (k, v) in &u.query {
                kv(ui, p, &format!("?{k}"), v, None);
            }
            if !u.fragment.is_empty() {
                kv(ui, p, "#", &u.fragment, None);
            }
        });
        let ascii = host_to_ascii(&u.host).unwrap_or_else(|| u.host.clone());
        if go_dns {
            self.s.dns_host = ascii.clone();
            self.s.tab = Tab::Dns;
            self.start_dns(ctx);
        }
        if go_port {
            self.s.port_host = ascii;
            if let Some(port) = u.port.or_else(|| default_port(&u.scheme)) {
                self.s.ports = port.to_string();
            }
            self.s.tab = Tab::Port;
            self.focus_once = true;
        }
    }

    // ----- HTTP status codes -----

    fn http_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        let w = ui.available_width();
        search_box(ui, p, None, &mut self.s.http_q, t("404, 5xx, timeout, redirect, quyền…"), w, self.focus_once);
        let list = http_search(&self.s.http_q, |d| t(d).to_string());
        if list.is_empty() {
            kit::empty_state(ui, p, "search", t("Không có mã nào khớp"), t("Thử số (404, 5xx) hoặc một từ trong tên hay mô tả."), |_| {});
            return;
        }
        // One card a class, one row a code: a card for each code showed five at a time.
        for group in list.chunk_by(|a, b| a.code / 100 == b.code / 100) {
            let class = group[0].code / 100;
            ui.add_space(4.0);
            ui.label(RichText::new(t(http_class(group[0].code))).family(crate::theme::semibold()).size(12.5).color(p.fg2));
            let col = match class {
                2 => green(p),
                3 => p.accent,
                4 => amber(p),
                5 => red(p),
                _ => p.fg2,
            };
            card(ui, p, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                let wide = ui.available_width() >= 760.0;
                for (i, s) in group.iter().enumerate() {
                    if i > 0 {
                        let (line, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 5.0), egui::Sense::hover());
                        ui.painter().hline(line.x_range(), line.center().y, Stroke::new(1.0, p.border.gamma_multiply(0.6)));
                    }
                    ui.horizontal(|ui| {
                        ui.set_min_height(26.0);
                        let cell = |ui: &mut egui::Ui, w: f32, text: RichText| {
                            ui.allocate_ui_with_layout(egui::vec2(w, 24.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                ui.set_min_width(w);
                                ui.add(egui::Label::new(text).truncate());
                            });
                        };
                        cell(ui, 34.0, RichText::new(s.code.to_string()).monospace().strong().color(col));
                        let rest = ui.available_width() - 24.0 - ui.spacing().item_spacing.x;
                        let reason = if wide { 250.0 } else { rest };
                        cell(ui, reason, RichText::new(s.reason).family(crate::theme::semibold()).size(13.0));
                        if wide {
                            cell(ui, rest - reason - ui.spacing().item_spacing.x, RichText::new(t(s.desc)).size(12.5).color(p.fg2));
                        }
                        if kit::icon_btn(ui, p, "copy", t("Sao chép mã và tên")).clicked() {
                            copy(ctx, format!("{} {}", s.code, s.reason));
                        }
                    });
                    if !wide {
                        ui.add(egui::Label::new(RichText::new(t(s.desc)).size(12.5).color(p.fg2)).wrap());
                    }
                }
            });
        }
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
        let busy = self.local_rx.is_some();
        let f5 = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F5));
        bar_row(ui, true, |ui| {
            title(ui, t("Card mạng của máy này"));
            let need = btn_w(ui, t("Làm mới")) + btn_w(ui, t("Sao chép tất cả")) + 14.0 + 24.0;
            trailing(ui, need, |ui| {
                let r = ui.add_enabled(!busy, |ui: &mut egui::Ui| kit::btn(ui, p, "refresh", t("Làm mới"))).on_hover_text(t("Làm mới (F5)"));
                if (r.clicked() || f5) && !busy {
                    self.load_local(ctx);
                }
                if let Some(info) = &self.local {
                    if kit::btn(ui, p, "copy", t("Sao chép tất cả")).on_hover_text(t("Tên máy và địa chỉ của mọi card mạng dạng văn bản, để dán vào phiếu hỗ trợ")).clicked() {
                        copy(ctx, local_report(info));
                    }
                }
                if busy && self.local.is_some() {
                    ui.add(egui::Spinner::new().size(14.0).color(p.accent));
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
                        ui.spacing_mut().item_spacing.y = 2.0;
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
                            let cidr = adapter_cidr(ip, mask);
                            let label = match ip.parse::<IpAddr>() {
                                Ok(a) => format!("IPv4 · {}", classify(a).label()),
                                Err(_) => "IPv4".to_string(),
                            };
                            if kv_with(ui, p, &label, &cidr, ip, None, Some(("calculator", t("Mở trong máy tính CIDR")))) {
                                open_cidr = Some(cidr);
                            }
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
        hint(ui, p, t("Chỉ liệt kê địa chỉ IPv4 của từng card (theo GetAdaptersInfo của Windows); IPv6 ra Internet ở khung trên."));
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
        if self.note_change() || self.dirty_since.take().is_some() {
            save_saved(&self.last_saved, true);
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
    fn local_report_lists_connected_adapters() {
        assert!(!demo::on());
        let text = local_report(&demo::local());
        assert!(text.contains("DEMO-PC"));
        // Masks become prefixes; an adapter without an address is left out.
        for want in ["IPv4: 192.168.1.24/24", "IPv4: 172.20.0.1/20", "IPv4: 10.8.0.6/30", "02-00-00-00-00-01", "(Wi-Fi)"] {
            assert!(text.contains(want), "{want}");
        }
        assert!(!text.contains("Demo Ethernet Controller"));
        assert_eq!(adapter_cidr("10.0.0.1", "255.0.255.0"), "10.0.0.1");
        // Nothing readable: no stray blank lines.
        let none = LocalInfo { hostname: String::new(), out_v4: None, out_v6: None, adapters: Err("x".into()) };
        assert_eq!(local_report(&none), "");
    }

    #[test]
    fn ping_commands_hold_nothing_but_a_host() {
        let c = |s: &str| ping_command(s);
        assert_eq!(c(" example.com ").as_deref(), Some("ping example.com"));
        assert_eq!(c("https://example.com:8443/a?b").as_deref(), Some("ping example.com"));
        assert_eq!(c("192.0.2.10:22").as_deref(), Some("ping 192.0.2.10"));
        assert_eq!(c("2001:db8::1").as_deref(), Some("ping 2001:db8::1"));
        assert_eq!(c("[2001:db8::1]:443").as_deref(), Some("ping 2001:db8::1"));
        for bad in ["", "-t", "a b", "a&calc", "a|b", "a;b", "a$(b)", "a`b", "a%PATH%", "a\nb", "a\"b", "a>b", "fe80::1%12"] {
            assert_eq!(c(bad), None, "{bad}");
        }
    }

    #[test]
    fn short_waits_are_the_ones_below_windows_retry_time() {
        assert!(short_wait(Duration::from_millis(300)) && short_wait(Duration::from_millis(1000)));
        assert!(!short_wait(Duration::from_millis(3000)));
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
        assert_eq!(fmt_count(None, 128), format!("2^128 = {TWO_POW_128}"));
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
    fn odd_slashes_open_the_same_host() {
        // As browsers do: every "/" and "\" after a web scheme is skipped.
        for s in [r"https:\\evil.com/login", "https:/evil.com/login", "https:evil.com/login", r"HTTPS:\/evil.com\login"] {
            let u = parse_url(s).unwrap();
            assert_eq!((u.scheme.as_str(), u.host.as_str(), u.path.as_str(), u.port), ("https", "evil.com", "/login", None), "{s}");
            assert!(u.odd_slashes, "{s}");
            assert!(url_checks(&u).iter().any(|c| c.0 == Level::Warn && c.1.contains("evil.com")), "{s}");
            assert_eq!(parse_target(s), ("evil.com".into(), None), "{s}");
        }
        assert!(!parse_url("https://evil.com/login").unwrap().odd_slashes);
        // Extra slashes: refused, but the message names the host they lead to.
        assert!(parse_url("https:///evil.com/login").unwrap_err().contains("evil.com"));
        assert_eq!(parse_target("https:///evil.com:8443/login"), ("evil.com".into(), Some(8443)));
        assert_eq!(parse_target(r"https:\\u:p@evil.com"), ("evil.com".into(), None));
        // A host field may name a machine like a scheme.
        assert_eq!(parse_target("ftp:21"), ("ftp".into(), Some(21)));
        assert_eq!(parse_target("ftp"), ("ftp".into(), None));
        // file: with fewer than two slashes has no host.
        for s in ["file:/C:/x", r"file:\C:\x"] {
            let u = parse_url(s).unwrap();
            assert_eq!((u.scheme.as_str(), u.host.as_str(), u.path.as_str()), ("file", "", "/C:/x"), "{s}");
        }
        assert_eq!(parse_url(r"file:\\server\share").unwrap().host, "server");
    }

    #[test]
    fn urls_and_passwords_are_not_saved() {
        let link = "https://admin:S3cret@host.example:8443/?token=abc";
        let mut s = Saved { url: link.into(), dns_host: link.into(), port_host: link.into(), ..Default::default() };
        let text = s.as_written(|s| serde_json::to_string(s).unwrap());
        assert!(!text.contains("S3cret") && !text.contains("token") && !text.contains("\"url\""), "{text}");
        let back: Saved = serde_json::from_str(&text).unwrap();
        assert_eq!((back.url.as_str(), back.dns_host.as_str(), back.port_host.as_str()), ("", "host.example", "host.example"));
        // The fields on screen keep what was typed.
        assert_eq!((s.url.as_str(), s.dns_host.as_str(), s.port_host.as_str()), (link, link, link));
        // A file of an older version is read, so its link can be taken out.
        let old: Saved = serde_json::from_str(r#"{"url":"https://u:p@h/"}"#).unwrap();
        assert_eq!(old.url, "https://u:p@h/");
        assert_eq!(kept_host("https://admin:S3:cret"), "admin");
        assert_eq!(kept_host("fe80::1"), "fe80::1");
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

    fn cidrs(v: &[Net]) -> Vec<String> {
        v.iter().map(|n| n.cidr()).collect()
    }

    #[test]
    fn ranges_to_cidrs() {
        let r = |a: &str, b: &str| cidrs(&range_to_cidrs(ip_to_u128(ip(a)), ip_to_u128(ip(b)), ip(a).is_ipv6()));
        assert_eq!(r("10.0.0.0", "10.0.0.255"), vec!["10.0.0.0/24"]);
        assert_eq!(r("192.168.1.10", "192.168.1.20"), vec!["192.168.1.10/31", "192.168.1.12/30", "192.168.1.16/30", "192.168.1.20/32"]);
        assert_eq!(r("10.0.0.1", "10.0.0.1"), vec!["10.0.0.1/32"]);
        assert_eq!(r("0.0.0.0", "255.255.255.255"), vec!["0.0.0.0/0"]);
        assert_eq!(r("::", "ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff"), vec!["::/0"]);
        assert_eq!(r("2001:db8::", "2001:db8::3"), vec!["2001:db8::/126"]);
        assert!(range_to_cidrs(5, 4, false).is_empty());
    }

    #[test]
    fn merging() {
        let m = |v: &[&str]| cidrs(&merge_nets(&v.iter().map(|s| n(s)).collect::<Vec<_>>()));
        assert_eq!(m(&["10.0.0.0/25", "10.0.0.128/25"]), vec!["10.0.0.0/24"]);
        assert_eq!(m(&["10.0.0.0/24", "10.0.0.0/16", "10.0.5.0/24"]), vec!["10.0.0.0/16"]);
        assert_eq!(m(&["10.0.1.0/24", "10.0.0.0/24", "10.0.2.0/24"]), vec!["10.0.0.0/23", "10.0.2.0/24"]);
        assert_eq!(m(&["10.0.0.5", "10.0.0.4"]), vec!["10.0.0.4/31"]);
        // The families stay apart, IPv4 first.
        assert_eq!(m(&["2001:db8::/33", "10.0.0.0/8", "2001:db8:8000::/33"]), vec!["10.0.0.0/8", "2001:db8::/32"]);
        // Host bits are dropped first.
        assert_eq!(m(&["10.0.0.77/24"]), vec!["10.0.0.0/24"]);
        assert_eq!(m(&["0.0.0.0/1", "128.0.0.0/1"]), vec!["0.0.0.0/0"]);
        assert!(merge_nets(&[]).is_empty());
    }

    #[test]
    fn supernets() {
        let s = |v: &[&str]| supernet(&v.iter().map(|s| n(s)).collect::<Vec<_>>()).map(|x| x.cidr());
        assert_eq!(s(&["10.0.0.0/24", "10.0.3.0/24"]), Some("10.0.0.0/22".into()));
        assert_eq!(s(&["192.168.1.7"]), Some("192.168.1.7/32".into()));
        assert_eq!(s(&["10.0.0.0/8", "11.0.0.0/8"]), Some("10.0.0.0/7".into()));
        assert_eq!(s(&["1.0.0.0/8", "200.0.0.0/8"]), Some("0.0.0.0/0".into()));
        assert_eq!(s(&["2001:db8::/48", "2001:db8:1::/48"]), Some("2001:db8::/47".into()));
        assert_eq!(s(&["10.0.0.0/8", "::1"]), None);
        assert_eq!(s(&[]), None);
        let v = [n("10.0.0.0/24"), n("10.0.1.0/25")];
        assert_eq!(address_total(&v, false), Some(384));
        assert_eq!(address_total(&[n("::/0")], true), None);
    }

    #[test]
    fn net_lists() {
        let (nets, errs) = parse_net_list("10.0.0.0/24, 10.0.1.5\n# note\n192.168.0.1 - 192.168.0.2\n\n10.0.0.0 255.255.0.0;bad\n10.0.0.9-10.0.0.1\n10.0.0.1 - ::1");
        assert_eq!(cidrs(&nets), vec!["10.0.0.0/24", "10.0.1.5/32", "192.168.0.1/32", "192.168.0.2/32", "10.0.0.0/16"]);
        assert_eq!(errs.len(), 3, "{errs:?}");
        assert!(errs[0].starts_with("bad"));
        let (nets, errs) = parse_net_list("fe80::1 - fe80::2");
        assert!(errs.is_empty());
        assert_eq!(cidrs(&nets), vec!["fe80::1/128", "fe80::2/128"]);
    }

    #[test]
    fn list_comments_run_to_the_end_of_the_line() {
        let (nets, errs) = parse_net_list("# office, floor 2\n10.0.0.0/8  # all; of it, really\r\n1.1.1.1, 2.2.2.2#dns");
        assert!(errs.is_empty(), "{errs:?}");
        assert_eq!(cidrs(&nets), vec!["10.0.0.0/8", "1.1.1.1/32", "2.2.2.2/32"]);
    }

    #[test]
    fn http_codes() {
        let id = |d: &'static str| d.to_string();
        assert_eq!(http_search("", id).len(), HTTP_STATUS.len());
        assert_eq!(http_search("404", id).iter().map(|s| s.code).collect::<Vec<_>>(), vec![404]);
        assert!(http_search("4xx", id).iter().all(|s| (400..500).contains(&s.code)));
        assert!(http_search("50", id).iter().all(|s| (500..510).contains(&s.code)));
        assert!(http_search("too many", id).iter().any(|s| s.code == 429));
        assert!(http_search("TIMEOUT", id).iter().any(|s| s.code == 504));
        assert!(http_search("zzzz", id).is_empty());
        // Sorted, no repeats, every class has a header.
        assert!(HTTP_STATUS.windows(2).all(|w| w[0].code < w[1].code));
        assert_eq!(http_class(503), "5xx · Lỗi phía máy chủ");
        assert_eq!(http_class(101), "1xx · Thông tin");
    }

    #[test]
    fn urls_parse() {
        let u = parse_url("HTTPS://User:pw@Example.COM:8443/a%20b/c?q=1+2&x=%C3%A9&flag#top").unwrap();
        assert_eq!(u.scheme, "https");
        assert_eq!((u.user.as_str(), u.has_password), ("User", true));
        assert_eq!(u.host, "example.com");
        assert_eq!(u.port, Some(8443));
        assert_eq!(u.path, "/a%20b/c");
        assert_eq!(u.query, vec![("q".into(), "1 2".into()), ("x".into(), "é".into()), ("flag".into(), String::new())]);
        assert_eq!(u.fragment, "top");
        let u = parse_url("example.com/x").unwrap();
        assert_eq!((u.scheme.as_str(), u.host.as_str(), u.path.as_str()), ("", "example.com", "/x"));
        let u = parse_url("http://[::1]:8080/").unwrap();
        assert_eq!((u.host.as_str(), u.port), ("::1", Some(8080)));
        assert_eq!(parse_url("http://[fe80::1]").unwrap().port, None);
        assert!(parse_url("").is_err());
        assert!(parse_url("http://").is_err());
        assert!(parse_url("http://a.com:99999/").is_err());
        assert!(parse_url("http://[::1/").is_err());
        assert!(parse_url("1http://x").is_err());
        assert_eq!(parse_url("Example.com.").unwrap().host, "example.com");
        assert_eq!(percent_decode("%41%zz%4", false), "A%zz%4");
        assert_eq!(default_port("wss"), Some(443));
    }

    #[test]
    fn urls_without_host() {
        // Read as host:port these used to fail ("alert(1)" is not a port) or invent a user.
        let u = parse_url("javascript:alert(1)").unwrap();
        assert_eq!((u.scheme.as_str(), u.host.as_str(), u.path.as_str()), ("javascript", "", "alert(1)"));
        let u = parse_url("MAILTO:a@b.com?subject=hi").unwrap();
        assert_eq!((u.scheme.as_str(), u.user.as_str(), u.has_password), ("mailto", "", false));
        assert_eq!(u.path, "a@b.com?subject=hi");
        let u = parse_url("file:///C:/x.txt").unwrap();
        assert_eq!((u.scheme.as_str(), u.host.as_str(), u.path.as_str()), ("file", "", "/C:/x.txt"));
        assert!(parse_url("http:///x").is_err());
        // A host that only looks like a scheme still parses as host:port.
        assert_eq!(parse_url("localhost:8080").unwrap().port, Some(8080));
        let lv = |s: &str| url_checks(&parse_url(s).unwrap());
        let js = lv("javascript:alert(1)");
        assert_eq!(js[0].0, Level::Bad, "{js:?}");
        assert!(lv("data:text/html,<b>x</b>").iter().any(|c| c.0 == Level::Bad));
        let mail = lv("mailto:a@b.com");
        assert!(mail.iter().all(|c| c.0 == Level::Info), "{mail:?}");
    }

    #[test]
    fn obfuscated_ips() {
        assert_eq!(obfuscated_v4("3232235777"), Some(Ipv4Addr::new(192, 168, 1, 1)));
        assert_eq!(obfuscated_v4("0x7f.1"), Some(Ipv4Addr::new(127, 0, 0, 1)));
        assert_eq!(obfuscated_v4("0177.0.0.1"), Some(Ipv4Addr::new(127, 0, 0, 1)));
        assert_eq!(obfuscated_v4("127.1"), Some(Ipv4Addr::new(127, 0, 0, 1)));
        assert_eq!(obfuscated_v4("10.0.0.1"), None);
        assert_eq!(obfuscated_v4("0.0.0.0"), None);
        assert_eq!(obfuscated_v4("example.com"), None);
        assert_eq!(obfuscated_v4("1.2.3.4.5"), None);
        assert_eq!(obfuscated_v4("99999999999"), None);
        assert_eq!(obfuscated_v4("1.300"), Some(Ipv4Addr::new(1, 0, 1, 44)));
        assert_eq!(obfuscated_v4("256.1.1.1"), None);
    }

    #[test]
    fn punycode() {
        assert_eq!(punycode_encode("bücher").as_deref(), Some("bcher-kva"));
        assert_eq!(punycode_encode("münchen").as_deref(), Some("mnchen-3ya"));
        assert_eq!(punycode_encode("abc").as_deref(), Some("abc-"));
        assert_eq!(host_to_ascii("bücher.example").as_deref(), Some("xn--bcher-kva.example"));
        assert_eq!(host_to_ascii("example.com").as_deref(), Some("example.com"));
        assert_eq!(scripts("g\u{043e}\u{043e}gle"), vec!["Latin", "Cyrillic"]);
        assert_eq!(scripts("bücher-1"), vec!["Latin"]);
    }

    #[test]
    fn url_warnings() {
        let lv = |s: &str| url_checks(&parse_url(s).unwrap());
        let has = |s: &str, l: Level| lv(s).iter().any(|c| c.0 == l);
        assert!(has("https://paypal.com@203.0.113.7/login", Level::Warn));
        assert!(has("https://u:p@example.com/", Level::Bad));
        assert!(has("http://0x7f.1:8080/", Level::Bad));
        assert!(has("https://g\u{043e}\u{043e}gle.com/", Level::Bad));
        assert!(has("https://bücher.example/", Level::Info));
        assert!(has("https://-bad-.com/", Level::Bad));
        assert!(has("https://a..com/", Level::Bad));
        assert!(has("http://example.com/", Level::Warn));
        // A plain https link has nothing worse than info, and checks come worst first.
        let ok = lv("https://example.com/");
        assert!(ok.iter().all(|c| c.0 == Level::Ok || c.0 == Level::Info), "{ok:?}");
        let mixed = lv("http://u:p@a.b.c.d.example.com:81//x");
        assert_eq!(mixed[0].0, Level::Bad);
        let rank = |l: Level| match l {
            Level::Bad => 0,
            Level::Warn => 1,
            Level::Info => 2,
            Level::Ok => 3,
        };
        assert!(mixed.windows(2).all(|w| rank(w[0].0) <= rank(w[1].0)), "{mixed:?}");
        assert!(mixed.iter().any(|c| c.0 == Level::Warn && c.1.contains("6")));
    }

    #[test]
    fn counts_are_not_mislabelled() {
        // 0.0.0.0/0 has 2^32 - 2 usable hosts: not "2^32 = …".
        let all = n("0.0.0.0/0");
        assert_eq!(fmt_count(all.hosts(), all.host_bits()), "4,294,967,294");
        assert_eq!(fmt_count(all.total(), all.host_bits()), "2^32 = 4,294,967,296");
        assert_eq!(TWO_POW_128.replace(',', ""), "340282366920938463463374607431768211456");
        assert_eq!(fmt_count(Some(3), 40), "3");
    }

    #[test]
    fn v6_masks_and_long_input() {
        assert_eq!(n("2001:db8:: ffff:ffff::").prefix, 32);
        assert_eq!(n("2001:db8::/ffff:ffff:ffff:ffff::").prefix, 64);
        assert!(parse_net("2001:db8::/ffff:0:ffff::").unwrap_err().contains("ffff:0:ffff::"));
        assert!(parse_net("10.0.0.0/99999999999").unwrap_err().contains("32"));
        assert!(parse_net("2001:db8::/129").is_err());
        let long = "x".repeat(10_000);
        assert!(parse_net(&long).unwrap_err().chars().count() < 200);
        assert_eq!(clip("abcdef", 3), "abc…");
        assert_eq!(clip("ạbc", 3), "ạbc");
    }

    #[test]
    fn neighbours() {
        let x = n("192.168.1.77/24");
        assert_eq!(x.neighbor(true).map(|n| n.cidr()), Some("192.168.2.0/24".into()));
        assert_eq!(x.neighbor(false).map(|n| n.cidr()), Some("192.168.0.0/24".into()));
        assert_eq!(n("0.0.0.0/24").neighbor(false), None);
        assert_eq!(n("255.255.255.0/24").neighbor(true), None);
        assert_eq!(n("0.0.0.0/0").neighbor(true), None);
        assert_eq!(n("128.0.0.0/1").neighbor(false).map(|n| n.cidr()), Some("0.0.0.0/1".into()));
        assert_eq!(n("255.255.255.255").neighbor(true), None);
        assert_eq!(n("2001:db8::/32").neighbor(true).map(|n| n.cidr()), Some("2001:db9::/32".into()));
        assert_eq!(n("ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff").neighbor(true), None);
        assert_eq!(n("::/0").neighbor(false), None);
        assert_eq!(n("::/1").neighbor(true).map(|n| n.cidr()), Some("8000::/1".into()));
    }

    #[test]
    fn v6_embedded_addresses() {
        let e = |s: &str| v6_embedded(s.parse().unwrap()).into_iter().map(|x| x.1).collect::<Vec<_>>();
        assert_eq!(e("::ffff:10.0.0.1"), vec!["10.0.0.1"]);
        assert_eq!(e("64:ff9b::808:808"), vec!["8.8.8.8"]);
        assert_eq!(e("2002:c000:204::1"), vec!["192.0.2.4"]);
        // RFC 4380's example.
        assert_eq!(e("2001:0:4136:e378:8000:63bf:3fff:fdd2"), vec!["65.54.227.120", "192.0.2.45:40000"]);
        assert_eq!(e("fe80::21a:2bff:fe3c:4d5e"), vec!["00:1A:2B:3C:4D:5E"]);
        assert!(e("2001:db8::1").is_empty());
        assert!(e("::1").is_empty());
        assert_eq!(v4_as_v6("192.0.2.1".parse().unwrap()), ("::ffff:192.0.2.1".into(), "2002:c000:201::/48".into()));
    }

    #[test]
    fn more_classes() {
        assert_eq!(classify(ip("2001:0:4136:e378::1")), Class::Teredo);
        assert_eq!(classify(ip("2002::1")), Class::SixToFour);
        assert_eq!(classify(ip("100::1")), Class::Discard);
        assert_eq!(classify(ip("100:0:0:1::1")), Class::Reserved);
        assert_eq!(classify(ip("3fff::1")), Class::Documentation);
        assert_eq!(classify(ip("3fff:1000::1")), Class::Public);
        assert_eq!(classify(ip("2001:2::1")), Class::Benchmark);
        assert_eq!(classify(ip("2001:db8::1")), Class::Documentation);
        assert_eq!(classify(ip("2001:4860::1")), Class::Public);
        assert_eq!(classify(ip("192.88.99.1")), Class::Reserved);
    }

    #[test]
    fn ranges() {
        let r = |s: &str| parse_range(s).map(|x| x.map(|v| cidrs(&v)));
        assert_eq!(r("10.0.0.0 - 10.0.0.255"), Some(Ok(vec!["10.0.0.0/24".to_string()])));
        assert_eq!(r("10.0.0.1-10.0.0.2"), Some(Ok(vec!["10.0.0.1/32".to_string(), "10.0.0.2/32".to_string()])));
        assert_eq!(r("0.0.0.0 – 255.255.255.255"), Some(Ok(vec!["0.0.0.0/0".to_string()])));
        assert_eq!(r("::-ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff"), Some(Ok(vec!["::/0".to_string()])));
        assert_eq!(r("10.0.0.0/24"), None);
        assert_eq!(r("10.0.0.0"), None);
        assert!(matches!(r("10.0.0.9 - 10.0.0.1"), Some(Err(_))));
        assert!(matches!(r("10.0.0.1 - ::1"), Some(Err(_))));
        assert!(matches!(r("abc - 10.0.0.1"), Some(Err(_))));
    }
    #[test]
    fn backslash_is_a_slash() {
        // Browsers read "\\" as "/" here: the real host is good.com, not evil.com.
        let u = parse_url("https://good.com\\@evil.com/x").unwrap();
        assert_eq!((u.host.as_str(), u.user.as_str(), u.backslash), ("good.com", "", true));
        assert_eq!(u.path, "/@evil.com/x");
        assert!(url_checks(&u).iter().any(|c| c.0 == Level::Warn && c.1.contains("good.com")));
        // Not in the query, and not for schemes browsers do not treat that way.
        let u = parse_url("https://a.com/p?x=a\\b").unwrap();
        assert!(!u.backslash);
        assert_eq!(u.query, vec![("x".into(), "a\\b".into())]);
        assert!(!parse_url("ssh://h\\x").unwrap().backslash);
        // An IPv6 host with a zone is an address, not a bad name.
        let z = url_checks(&parse_url("http://[fe80::1%25eth0]/").unwrap());
        assert!(!z.iter().any(|c| c.0 == Level::Bad), "{z:?}");
    }

    #[test]
    fn tracking_params() {
        let (u, keys) = strip_tracking("https://shop.vn/p?id=7&utm_source=fb&UTM_Medium=x&fbclid=abc#top").unwrap();
        assert_eq!(u, "https://shop.vn/p?id=7#top");
        assert_eq!(keys, vec!["utm_source", "UTM_Medium", "fbclid"]);
        assert_eq!(strip_tracking("https://a.com/?gclid=1&gclid=2").unwrap().0, "https://a.com/");
        // The kept part keeps its spelling, escapes included.
        assert_eq!(strip_tracking("a.com/?q=a%20b+c&utm_x=1").unwrap().0, "a.com/?q=a%20b+c");
        assert_eq!(strip_tracking("https://a.com/?id=1"), None);
        assert_eq!(strip_tracking("https://a.com/#utm_source=x"), None);
        assert_eq!(strip_tracking(""), None);
        assert!(!is_tracking_param("utm"));
    }

    #[test]
    fn exclusions() {
        let v = |s: &[&str]| s.iter().map(|x| n(x)).collect::<Vec<_>>();
        let r = exclude_nets(&v(&["0.0.0.0/0"]), &v(&["10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16"]));
        let total = address_total(&r, false).unwrap();
        assert_eq!(total, (1u128 << 32) - (1 << 24) - (1 << 20) - (1 << 16));
        assert!(r.iter().all(|x| classify_net(x) != Some(Class::Private)));
        assert_eq!(cidrs(&r[..3]), vec!["0.0.0.0/5", "8.0.0.0/7", "11.0.0.0/8"]);
        assert_eq!(r.last().map(|x| x.cidr()), Some("224.0.0.0/3".into()));
        // Edges: the whole range, its first and last address, nothing, other family.
        assert!(exclude_nets(&v(&["10.0.0.0/24"]), &v(&["10.0.0.0/16"])).is_empty());
        assert_eq!(cidrs(&exclude_nets(&v(&["10.0.0.0/30"]), &v(&["10.0.0.0", "10.0.0.3"]))), vec!["10.0.0.1/32", "10.0.0.2/32"]);
        assert_eq!(cidrs(&exclude_nets(&v(&["10.0.0.0/24"]), &v(&["::/0"]))), vec!["10.0.0.0/24"]);
        assert_eq!(cidrs(&exclude_nets(&v(&["::/0"]), &v(&["8000::/1"]))), vec!["::/1"]);
        assert_eq!(cidrs(&exclude_nets(&v(&["::/0"]), &v(&["ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff"]))).len(), 128);
        // One exclusion spanning two ranges.
        assert_eq!(cidrs(&exclude_nets(&v(&["10.0.0.0/24", "10.0.2.0/24"]), &v(&["10.0.0.128/25", "10.0.1.0/24", "10.0.2.0/25"]))), vec!["10.0.0.0/25", "10.0.2.128/25"]);
        let (inc, minus, errs) = parse_net_list_ex("0.0.0.0/0\n! 10.0.0.0/8\n!192.168.1.1 - 192.168.1.2\n!bad");
        assert_eq!((cidrs(&inc), cidrs(&minus)), (vec!["0.0.0.0/0".to_string()], vec!["10.0.0.0/8".to_string(), "192.168.1.1/32".into(), "192.168.1.2/32".into()]));
        assert_eq!(errs.len(), 1);
        assert!(errs[0].starts_with("!bad"));
    }

    #[test]
    fn port_table_and_summary() {
        let rows = vec![
            PortRow { port: 443, state: Some(PortState::Open), ms: 12, err: String::new() },
            PortRow { port: 81, state: Some(PortState::Error), ms: 3, err: "x\ty".into() },
            PortRow { port: 22, state: None, ms: 0, err: String::new() },
        ];
        let tsv = ports_tsv("h", Some(ip("10.0.0.1")), &rows, true);
        let lines: Vec<&str> = tsv.lines().collect();
        assert_eq!(lines.len(), 4);
        assert!(lines.iter().all(|l| l.split('\t').count() == 6), "{tsv}");
        assert!(lines[1].starts_with("h\t10.0.0.1\t443\t") && lines[1].ends_with("\t12\tHTTPS"));
        assert!(lines[3].contains("\t22\t") && lines[3].ends_with("\t\tSSH"));
        let s = net_summary(&n("192.168.1.77/24"));
        assert!(s.starts_with("192.168.1.0/24"));
        assert!(s.contains(": 192.168.1.255") && s.contains(": 254") && s.contains(": 0.0.0.255"));
        assert_eq!(s.lines().count(), net_rows(&n("192.168.1.77/24")).len() + 1);
        assert_eq!(resolver_host("Bücher.example"), "xn--bcher-kva.example");
        assert_eq!(resolver_host("Example.com"), "Example.com");
    }

    #[test]
    fn vlsm_plans() {
        let plan = |net: &str, needs: &[u128]| vlsm(&n(net), needs).map(|v| v.into_iter().map(|(i, k, s)| (i, k, s.cidr())).collect::<Vec<_>>());
        assert_eq!(plan("192.168.1.0/24", &[50, 20, 10, 2]), Ok(vec![(0, 50, "192.168.1.0/26".to_string()), (1, 20, "192.168.1.64/27".into()), (2, 10, "192.168.1.96/28".into()), (3, 2, "192.168.1.112/30".into())]));
        assert_eq!(plan("192.168.1.0/24", &[2, 50]), Ok(vec![(1, 50, "192.168.1.0/26".to_string()), (0, 2, "192.168.1.64/30".into())]));
        assert_eq!(plan("192.168.1.0/24", &[126, 126]), Ok(vec![(0, 126, "192.168.1.0/25".to_string()), (1, 126, "192.168.1.128/25".into())]));
        assert!(plan("192.168.1.0/24", &[126, 126, 1]).unwrap_err().contains("Hết chỗ"));
        assert!(plan("192.168.1.0/24", &[300]).unwrap_err().contains("không vừa"));
        assert_eq!(plan("192.168.1.0/24", &[254]), Ok(vec![(0, 254, "192.168.1.0/24".to_string())]));
        assert_eq!(plan("10.1.2.3/24", &[1]), Ok(vec![(0, 1, "10.1.2.0/30".to_string())]));
        assert_eq!(plan("2001:db8::/64", &[1, 1u128 << 63]), Ok(vec![(1, 1u128 << 63, "2001:db8::/65".to_string()), (0, 1, "2001:db8:0:0:8000::/128".into())]));
        assert_eq!(plan("::/0", &[u128::MAX]), Ok(vec![(0, u128::MAX, "::/0".to_string())]));
        assert!(plan("::/0", &[u128::MAX, 1]).is_err());
        assert!(plan("0.0.0.0/0", &[u128::MAX]).is_err());
        assert!(plan("10.0.0.1", &[1]).is_err());
    }
    #[test]
    fn host_counts() {
        assert_eq!(parse_host_counts("50, 20 10;2"), Ok(vec![50, 20, 10, 2]));
        assert!(parse_host_counts("0").is_err());
        assert!(parse_host_counts("abc").is_err());
        assert!(parse_host_counts(" ").is_err());
        assert!(parse_host_counts(&"1 ".repeat(257)).is_err());
        assert_eq!(parse_host_counts(&"1 ".repeat(256)).map(|v| v.len()), Ok(256));
        assert!(parse_host_counts(&"x".repeat(500)).unwrap_err().chars().count() < 80);
    }
    #[test]
    fn overlapping_entries_and_clipped_errors() {
        let v: Vec<Net> = ["10.0.0.0/8", "10.1.0.0/16", "10.1.2.0/24", "192.168.0.0/24", "10.1.0.5/16", "11.0.0.0/8", "::/0"].iter().map(|s| n(s)).collect();
        let o: Vec<(String, String)> = overlaps(&v).into_iter().map(|(a, b)| (a.cidr(), b.cidr())).collect();
        assert_eq!(o, vec![("10.1.0.0/16".to_string(), "10.0.0.0/8".to_string()), ("10.1.0.0/16".into(), "10.1.0.0/16".into()), ("10.1.2.0/24".into(), "10.1.0.0/16".into())]);
        assert!(overlaps(&[n("10.0.0.0/25"), n("10.0.0.128/25"), n("::1")]).is_empty());
        assert!(parse_ports(&"9".repeat(1000)).unwrap_err().chars().count() < 80);
        assert!(parse_url(&format!("http://a.com:{}", "x".repeat(1000))).unwrap_err().chars().count() < 80);
        assert!(parse_url(&format!("{}://a.com", "é".repeat(1000))).unwrap_err().chars().count() < 80);
    }

    #[test]
    fn scheme_only_at_the_start() {
        // A "://" inside the query or path used to be read as the end of a scheme: the whole
        // link was refused ("'example.com/r?next=https' không phải scheme").
        let u = parse_url("example.com/r?next=https://evil.com").unwrap();
        assert_eq!((u.scheme.as_str(), u.host.as_str(), u.path.as_str()), ("", "example.com", "/r"));
        assert_eq!(u.query, vec![("next".into(), "https://evil.com".into())]);
        let u = parse_url("a.com/go/http://b.com").unwrap();
        assert_eq!((u.host.as_str(), u.path.as_str()), ("a.com", "/go/http://b.com"));
        let u = parse_url("https://a.com/x#go=http://b.com").unwrap();
        assert_eq!((u.scheme.as_str(), u.host.as_str(), u.fragment.as_str()), ("https", "a.com", "go=http://b.com"));
        assert_eq!(parse_target("example.com/?u=http://x"), ("example.com".into(), None));
        assert_eq!(parse_target("user@host.com:22/?r=ssh://x"), ("host.com".into(), Some(22)));
        assert_eq!(parse_target("good.com\\@evil.com"), ("good.com".into(), None));
        assert_eq!(parse_target("https://good.com\\@evil.com:8443"), ("good.com".into(), None));
        assert!(parse_url("1http://x").is_err());
    }

    #[test]
    fn long_labels_and_users_are_clipped() {
        let long = "a".repeat(5000);
        let checks = url_checks(&parse_url(&format!("https://{long}.com/")).unwrap());
        assert!(checks.iter().any(|c| c.0 == Level::Bad), "{checks:?}");
        assert!(checks.iter().all(|c| c.1.chars().count() < 200), "{checks:?}");
        let checks = url_checks(&parse_url(&format!("https://{long}@example.com/")).unwrap());
        assert!(checks.iter().any(|c| c.0 == Level::Warn && c.1.contains("example.com")));
        assert!(checks.iter().all(|c| c.1.chars().count() < 300), "{checks:?}");
    }
}
