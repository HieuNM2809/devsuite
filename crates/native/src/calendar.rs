//! Calendar: Google Calendar, Tasks and Keep. Google renders these pages only in a browser engine
//! (a native port would need Google API keys), so this tab, and only this tab, hosts one WebView2
//! child window. It is created when the tab is first opened, hidden when you leave, and freed
//! after a few minutes hidden, or only suspended when something may have been typed in the page
//! (an unsaved event or note would be lost). Sign-ins are kept in its own profile folder.
//!
//! The webview is a native window on top of egui: egui cannot draw over it, and the screenshot
//! switch (DEVSUITE_NATIVE_SHOT) reads only egui's own frame. So egui draws every state itself
//! (loading, errors, the screenshot placeholder) while the webview is hidden, and the webview is
//! shown only when its page has loaded, the tab was drawn this pass and no egui menu, dialog or
//! panel is over it (checked at the end of each pass, see `end_pass`).
//!
//! While the page has the keyboard, egui sees no keys. The app's own shortcuts (Ctrl+1..9, Ctrl+K,
//! Ctrl+Tab, F1…) are taken from WebView2's AcceleratorKeyPressed event and handed to egui at the
//! start of the next pass (`begin_pass`); every other key stays with the page. Ctrl+= / Ctrl+- /
//! Ctrl+0 zoom the page, from either side, and the zoom is remembered.
//!
//! The header also shows today with its Vietnamese lunar date; clicking it opens a month with the
//! lunar days (computed here, no data needed): a click shows a day, a second one opens it in Google
//! Calendar. It marks days
//! off, lunar festivals, mùng 1 and rằm (with a legend), shows each day's Can Chi in its tooltip,
//! moves by keyboard (L opens it; arrows, PgUp/PgDn, Home, Enter) and has a solar ↔ lunar
//! converter. Under the grid the selected day (else today) is shown as an almanac prints it, with
//! its week, how far it is from today, its solar term (tiết khí), whether it is a good day (hoàng
//! đạo) and its auspicious hours, and the next holidays (or the whole year's) count down (beside the month where the
//! window has room). A day there, or a yearly lunar date (giỗ) in each of the next years, can be started as an
//! all-day event. Yearly lunar dates can be saved by name (kept in native-calendar.json): they are
//! marked in the month, counted down with the holidays, and exported for ten years as an .ics file
//! to import into Google Calendar; one due within three days puts a dot on the header button. The
//! month title opens a year of months to jump to. On the Calendar page it switches views (day, week, month, schedule), searches
//! events ("/") and starts a new event, by URL.

use crate::theme::Palette;
use chrono::{Datelike, NaiveDate, Timelike};
use eframe::egui::{self, RichText};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use wry::{dpi, NewWindowResponse, PageLoadEvent, Rect, WebContext, WebView, WebViewBuilder};

const PAGES: [(&str, &str); 3] = [
    ("Calendar", "https://calendar.google.com/calendar/u/0/r"),
    ("Tasks", "https://tasks.google.com/tasks/"),
    ("Keep", "https://keep.google.com/"),
];
/// A hidden webview is freed after this long (suspended, if its page was used: see `idle`).
const FREE_AFTER: Duration = Duration::from_secs(180);
/// Past this, the loading state offers Retry and the browser.
const SLOW: Duration = Duration::from_secs(8);
/// Past this without a finished load the page is shown anyway: it may be usable.
const REVEAL_AFTER: Duration = Duration::from_secs(20);
/// How long a loaded page waits for the error-page check before it is shown.
const PROBE_WAIT: Duration = Duration::from_millis(1500);
/// Tells WebView2's own error page (chrome-error://) from a real page, and whether we are offline.
const PROBE_JS: &str = "location.protocol + '|' + navigator.onLine";
// Results of the check.
const PENDING: u8 = 0;
const OK: u8 = 1;
const FAILED: u8 = 2;
const OFFLINE: u8 = 3;

/// What the webview's callbacks report. They run on this thread, from the message loop.
#[derive(Default)]
struct Nav {
    busy: Cell<bool>,
    /// Finished loads so far: `ui` checks each new one.
    done: Cell<u64>,
    url: RefCell<String>,
    /// Links that asked for a new window, for `ui` to open in the browser.
    popups: RefCell<Vec<String>>,
    /// The page's zoom factor, as WebView2 last reported it (Ctrl+wheel changes it too).
    zoom: Cell<f64>,
    /// The page has the keyboard: hiding it must hand the keyboard back to the app.
    focused: Cell<bool>,
    /// The page has had the keyboard since it was loaded: it may hold text not saved yet.
    used: Cell<bool>,
}

impl Nav {
    fn got_focus(&self) {
        self.focused.set(true);
        self.used.set(true);
    }

    /// A new document replaces the page, and what was typed in the old one is gone. The keyboard
    /// may already be in the page (a link clicked in it): no focus event would tell of typing in
    /// the new one.
    fn new_document(&self) {
        self.busy.set(true);
        self.used.set(self.focused.get());
    }
}

/// What to do with a webview that has been hidden for a while.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Idle {
    /// Look again after this long.
    Wait(Duration),
    Free,
    /// Keep the page with what was typed in it, but stop its scripts.
    Suspend,
}

fn idle(hidden: Duration, used: bool) -> Idle {
    match FREE_AFTER.checked_sub(hidden) {
        Some(d) if !d.is_zero() => Idle::Wait(d),
        _ if used => Idle::Suspend,
        _ => Idle::Free,
    }
}

/// The webview and what the end-of-pass hook needs to show or hide it.
struct Live {
    view: WebView,
    nav: Rc<Nav>,
    /// The area in points (for the overlap test) and the physical bounds last applied.
    rect: Cell<egui::Rect>,
    phys: Cell<(i32, i32, u32, u32)>,
    /// The pass in which the tab was last drawn.
    drawn: Cell<u64>,
    /// The page may be seen: loaded, and not an error page.
    ready: Cell<bool>,
    shown: Cell<bool>,
    /// Hidden since the tab was left; freed or suspended after `FREE_AFTER`.
    left: Cell<Option<Instant>>,
    /// Suspended by `tick`; `ui` wakes it.
    asleep: Cell<bool>,
    /// (covered, toasts) at the last end of pass, and the repaints still owed after a change.
    was: Cell<(bool, bool)>,
    follow: Cell<u8>,
}

thread_local! {
    /// The webview, for the end-of-pass hook: a `WebView` is not `Send`, the hook must be.
    static LIVE: RefCell<Weak<Live>> = RefCell::new(Weak::new());
    /// App shortcuts pressed in the page, for `begin_pass` to hand to egui.
    static FORWARD: RefCell<Vec<(egui::Key, egui::Modifiers)>> = const { RefCell::new(Vec::new()) };
}

/// The last chosen page and the page zoom, kept across restarts.
#[derive(serde::Serialize, serde::Deserialize)]
struct Saved {
    #[serde(default)]
    page: String,
    #[serde(default = "one")]
    zoom: f64,
    /// Yearly lunar dates kept by the user (giỗ, lunar birthdays).
    #[serde(default)]
    dates: Vec<Yearly>,
}

impl Default for Saved {
    fn default() -> Self {
        Self { page: String::new(), zoom: 1.0, dates: Vec::new() }
    }
}

/// A yearly lunar date the user keeps (a giỗ, a lunar birthday), marked in the lunar month and
/// counted down with the holidays.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq)]
struct Yearly {
    #[serde(default)]
    name: String,
    #[serde(default)]
    day: u32,
    #[serde(default)]
    month: u32,
}

/// At most this many saved dates, and this many characters in a name.
const YEARLY_MAX: usize = 100;
const NAME_MAX: usize = 80;

/// A name as it is kept: one line, single spaces, at most `NAME_MAX` characters.
fn clip_name(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(NAME_MAX).collect()
}

/// Saved dates as read from the file, kept to what can be shown: a name, a lunar day 1–30 and
/// month 1–12, no repeats, at most `YEARLY_MAX`, in lunar calendar order.
fn clean_yearly(v: Vec<Yearly>) -> Vec<Yearly> {
    let mut out: Vec<Yearly> = Vec::new();
    for mut y in v {
        y.name = clip_name(&y.name);
        if y.name.is_empty() || !(1..=30).contains(&y.day) || !(1..=12).contains(&y.month) || out.contains(&y) {
            continue;
        }
        out.push(y);
        if out.len() == YEARLY_MAX {
            break;
        }
    }
    sort_yearly(&mut out);
    out
}

/// Saved dates in lunar calendar order (month, day, then name), so a long list reads like the
/// year it covers.
fn sort_yearly(v: &mut [Yearly]) {
    v.sort_by(|a, b| (a.month, a.day).cmp(&(b.month, b.day)).then_with(|| a.name.cmp(&b.name)));
}

/// The saved dates kept on `date` (lunar date `l`): in the regular month (never the leap repeat),
/// a 30th on the 29th when the month has no 30th, as `lunar_anniversary` keeps them.
fn yearly_on<'a>(list: &'a [Yearly], date: NaiveDate, l: Lunar) -> Vec<&'a Yearly> {
    if list.is_empty() || l.leap {
        return Vec::new();
    }
    // The next day's lunar day, worked out only for a 30th on a 29th.
    let mut short: Option<bool> = None;
    list.iter()
        .filter(|y| {
            y.month == l.month
                && (y.day == l.day
                    || (y.day == 30 && l.day == 29 && *short.get_or_insert_with(|| date.succ_opt().is_some_and(|n| solar_to_lunar(n.day(), n.month(), n.year()).day == 1))))
        })
        .collect()
}

/// The next day of each saved date within a year from `from` (included), soonest first.
fn upcoming_yearly(list: &[Yearly], from: NaiveDate) -> Vec<(NaiveDate, String)> {
    let mut v: Vec<(NaiveDate, String)> = list
        .iter()
        .filter_map(|y| next_anniversaries(y.day, y.month, from, 1).first().map(|(_, d)| (*d, y.name.clone())))
        .filter(|(d, _)| (*d - from).num_days() <= 366)
        .collect();
    v.sort();
    v
}

/// Days ahead a saved date is pointed out on the header's date button.
const SOON_DAYS: i64 = 3;

/// The saved dates (as `upcoming_yearly` lists them) from today to `SOON_DAYS` ahead, with the
/// days left.
fn due_soon(list: &[(NaiveDate, String)], today: NaiveDate) -> Vec<(i64, String)> {
    list.iter().map(|(d, n)| ((*d - today).num_days(), n.clone())).filter(|(k, _)| (0..=SOON_DAYS).contains(k)).collect()
}

/// The saved lunar dates of today and the next `SOON_DAYS` days, with the days left (0 = today),
/// read from the file: for a reminder without the Calendar page. Writes nothing.
#[allow(dead_code)]
pub fn dates_due() -> Vec<(i64, String)> {
    std::fs::read_to_string(saved_path()).map(|s| dates_due_in(&s, chrono::Local::now().date_naive())).unwrap_or_default()
}

fn dates_due_in(json: &str, today: NaiveDate) -> Vec<(i64, String)> {
    let saved: Saved = serde_json::from_str(json.trim_start_matches('\u{feff}')).unwrap_or_default();
    due_soon(&upcoming_yearly(&clean_yearly(saved.dates), today), today)
}

/// How many lunar years of the saved dates the .ics export holds.
const ICS_YEARS: usize = 10;

/// Each saved date on each of its next `years` days from `from` (included), soonest first.
fn yearly_events(list: &[Yearly], from: NaiveDate, years: usize) -> Vec<(NaiveDate, &Yearly)> {
    let mut v: Vec<(NaiveDate, &Yearly)> = list.iter().flat_map(|y| next_anniversaries(y.day, y.month, from, years).into_iter().map(move |(_, d)| (d, y))).collect();
    v.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.cmp(&b.1.name)));
    v
}

/// An all-day event of the .ics export.
struct IcsEvent {
    date: NaiveDate,
    uid: String,
    summary: String,
    description: String,
}

/// A UID that stays the same for the same saved date on the same day, so importing a newer
/// export again updates the events instead of doubling them.
fn ics_uid(d: NaiveDate, y: &Yearly) -> String {
    // FNV-1a: stable across Rust versions, unlike `DefaultHasher`.
    let h = format!("{}|{}|{}", y.name, y.day, y.month).bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3));
    format!("{}-{h:016x}@devsuite-lunar", d.format("%Y%m%d"))
}

/// A TEXT value of iCalendar (RFC 5545): backslash, `;`, `,` and line breaks escaped.
fn ics_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' | ';' | ',' => {
                out.push('\\');
                out.push(c);
            }
            '\n' => out.push_str("\\n"),
            '\r' => {}
            _ => out.push(c),
        }
    }
    out
}

/// A content line folded at 75 octets (continuations start with a space), cut only between
/// characters so a Vietnamese letter is never split.
fn ics_fold(line: &str) -> String {
    let mut out = String::with_capacity(line.len() + line.len() / 70 * 3);
    let mut n = 0;
    for c in line.chars() {
        if n + c.len_utf8() > 75 {
            out.push_str("\r\n ");
            n = 1;
        }
        out.push(c);
        n += c.len_utf8();
    }
    out
}

/// An iCalendar file of all-day events; `stamp` is the DTSTAMP (UTC, "20261215T080000Z").
fn ics(events: &[IcsEvent], stamp: &str) -> String {
    let mut lines: Vec<String> = vec!["BEGIN:VCALENDAR".into(), "VERSION:2.0".into(), "PRODID:-//DevSuite//Lunar dates//VI".into(), "CALSCALE:GREGORIAN".into()];
    for e in events {
        let next = e.date.succ_opt().unwrap_or(e.date);
        lines.extend([
            "BEGIN:VEVENT".to_string(),
            format!("UID:{}", e.uid),
            format!("DTSTAMP:{stamp}"),
            format!("DTSTART;VALUE=DATE:{}", e.date.format("%Y%m%d")),
            format!("DTEND;VALUE=DATE:{}", next.format("%Y%m%d")),
            format!("SUMMARY:{}", ics_escape(&e.summary)),
            format!("DESCRIPTION:{}", ics_escape(&e.description)),
            "TRANSP:TRANSPARENT".to_string(),
            "END:VEVENT".to_string(),
        ]);
    }
    lines.push("END:VCALENDAR".into());
    lines.iter().map(|l| ics_fold(l) + "\r\n").collect()
}

fn one() -> f64 {
    1.0
}

/// What a key pressed in the page does instead of reaching it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Shortcut {
    /// An app shortcut: handed to egui as this key press.
    App(egui::Key, egui::Modifiers),
    Zoom(Zoom),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Zoom {
    In,
    Out,
    Reset,
}

/// The zoom steps of Ctrl+= / Ctrl+- (Chrome's, so they feel the same as in the browser).
const ZOOMS: [f64; 15] = [0.25, 0.33, 0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0];

// Windows virtual-key codes used below.
const VK_TAB: u32 = 0x09;
const VK_0: u32 = 0x30;
const VK_9: u32 = 0x39;
const VK_K: u32 = 0x4B;
const VK_L: u32 = 0x4C;
const VK_N: u32 = 0x4E;
const VK_NUMPAD0: u32 = 0x60;
const VK_ADD: u32 = 0x6B;
const VK_SUBTRACT: u32 = 0x6D;
const VK_F1: u32 = 0x70;
const VK_OEM_PLUS: u32 = 0xBB;
const VK_OEM_MINUS: u32 = 0xBD;
const VK_OEM_2: u32 = 0xBF;

/// egui's modifiers for these keys, as egui-winit reports them on Windows (Ctrl is also Command).
fn mods(ctrl: bool, shift: bool, alt: bool) -> egui::Modifiers {
    egui::Modifiers { alt, ctrl, shift, mac_cmd: false, command: ctrl }
}

/// The keys the page gives up: the app shortcuts handled in `main.rs` (tools, command palette,
/// shortcut sheet, notifications, lock) and the page zoom. Anything else, including AltGr
/// (Ctrl+Alt) characters, stays with the page.
fn shortcut_for(vk: u32, ctrl: bool, shift: bool, alt: bool) -> Option<Shortcut> {
    use egui::Key;
    let app = |k: Key| Some(Shortcut::App(k, mods(ctrl, shift, alt)));
    if alt {
        // Ctrl+Alt+L locks the app; other Ctrl+Alt keys may be AltGr characters.
        return if ctrl && !shift && vk == VK_L { app(Key::L) } else { None };
    }
    if !ctrl {
        return if !shift && vk == VK_F1 { app(Key::F1) } else { None };
    }
    match (vk, shift) {
        (VK_OEM_PLUS | VK_ADD, _) => Some(Shortcut::Zoom(Zoom::In)),
        (VK_OEM_MINUS | VK_SUBTRACT, false) => Some(Shortcut::Zoom(Zoom::Out)),
        (VK_0 | VK_NUMPAD0, false) => Some(Shortcut::Zoom(Zoom::Reset)),
        (VK_TAB, _) => app(Key::Tab),
        (0x31..=VK_9, false) => app([Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9][(vk - 0x31) as usize]),
        (VK_K, false) => app(Key::K),
        (VK_N, true) => app(Key::N),
        (VK_OEM_2, true) => app(Key::Slash),
        _ => None,
    }
}

/// The next zoom factor from `cur` (which may be off the steps, after Ctrl+wheel).
fn zoom_step(cur: f64, z: Zoom) -> f64 {
    const EPS: f64 = 0.005;
    match z {
        Zoom::Reset => 1.0,
        Zoom::In => ZOOMS.iter().copied().find(|s| *s > cur + EPS).unwrap_or(ZOOMS[ZOOMS.len() - 1]),
        Zoom::Out => ZOOMS.iter().rev().copied().find(|s| *s < cur - EPS).unwrap_or(ZOOMS[0]),
    }
}

/// A saved zoom, kept to what WebView2 accepts and to something readable.
fn sane_zoom(z: f64) -> f64 {
    if z.is_finite() { z.clamp(ZOOMS[0], ZOOMS[ZOOMS.len() - 1]) } else { 1.0 }
}

/// The part of `rect` the webview may cover while toasts show in `toast`: all of it when they do
/// not meet, the part above them when that keeps at least half the page, else nothing (hidden).
fn clip_for_toast(rect: egui::Rect, toast: Option<egui::Rect>) -> Option<egui::Rect> {
    let Some(t) = toast.filter(|t| t.intersects(rect)) else { return Some(rect) };
    let top = t.top() - 8.0;
    (top - rect.top() >= rect.height() / 2.0).then(|| egui::Rect::from_min_max(rect.min, egui::pos2(rect.right(), top)))
}

/// "110%".
fn zoom_label(z: f64) -> String {
    format!("{}%", (z * 100.0).round() as i64)
}

/// Google Calendar's home: `PAGES[0]`.
const CAL: &str = "https://calendar.google.com/calendar/u/0/r";
/// Google Calendar's new-event form.
const NEW_EVENT: &str = "https://calendar.google.com/calendar/u/0/r/eventedit";

/// Google Calendar's views, as its URLs name them.
#[derive(Clone, Copy, Debug, PartialEq)]
enum View {
    Day,
    Week,
    Month,
    Agenda,
}

impl View {
    fn path(self) -> &'static str {
        match self {
            View::Day => "day",
            View::Week => "week",
            View::Month => "month",
            View::Agenda => "agenda",
        }
    }
}

/// The view a Google Calendar URL shows, when it names one of `View`.
fn view_of(url: &str) -> Option<View> {
    if !url.starts_with("https://calendar.google.com/") {
        return None;
    }
    let (_, rest) = url.split_once("/r/")?;
    match rest.split(['/', '?', '#']).next()? {
        "day" => Some(View::Day),
        "week" => Some(View::Week),
        "month" => Some(View::Month),
        "agenda" => Some(View::Agenda),
        _ => None,
    }
}

/// Google Calendar in `view`, at `date` (y, m, d) or today.
fn view_url(view: View, date: Option<(i32, u32, u32)>) -> String {
    match date {
        Some((y, m, d)) => format!("{CAL}/{}/{y}/{m}/{d}", view.path()),
        None => format!("{CAL}/{}", view.path()),
    }
}

/// Google Calendar's search for `q`; `None` for a blank query.
fn search_url(q: &str) -> Option<String> {
    let q = q.trim();
    (!q.is_empty()).then(|| format!("{CAL}/search?q={}", crate::tb_encode::url_encode(q, false)))
}

/// Google Calendar's form for a new all-day event on `d`, with a title (may be empty) and notes.
fn all_day_event_url(d: NaiveDate, text: &str, details: &str) -> String {
    let enc = |s: &str| crate::tb_encode::url_encode(s, false);
    let next = d.succ_opt().unwrap_or(d);
    let mut u = format!("https://calendar.google.com/calendar/render?action=TEMPLATE&dates={}/{}", d.format("%Y%m%d"), next.format("%Y%m%d"));
    for (k, v) in [("text", text), ("details", details)] {
        if !v.is_empty() {
            u.push_str(&format!("&{k}={}", enc(v)));
        }
    }
    u
}

/// Monday first, as Vietnamese calendars are printed.
const WD_SHORT: [&str; 7] = ["T2", "T3", "T4", "T5", "T6", "T7", "CN"];
const WD_LONG: [&str; 7] = ["Thứ Hai", "Thứ Ba", "Thứ Tư", "Thứ Năm", "Thứ Sáu", "Thứ Bảy", "Chủ Nhật"];

/// The month `delta` months from (y, m).
fn shift_month((y, m): (i32, u32), delta: i32) -> (i32, u32) {
    let i = y * 12 + m as i32 - 1 + delta;
    (i.div_euclid(12), i.rem_euclid(12) as u32 + 1)
}

fn days_in_month(y: i32, m: u32) -> u32 {
    let (ny, nm) = shift_month((y, m), 1);
    NaiveDate::from_ymd_opt(ny, nm, 1).and_then(|d| d.pred_opt()).map_or(30, |d| d.day())
}

const MONTHS_EN: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

/// "Tháng 12", or "December" in English ("Month 12" is no English).
fn month_name(m: u32, english: bool) -> String {
    match MONTHS_EN.get((m as usize).wrapping_sub(1)) {
        Some(n) if english => n.to_string(),
        _ => format!("Tháng {m}"),
    }
}

/// "Tháng 12/2026" or "December 2026".
fn month_title(y: i32, m: u32, english: bool) -> String {
    format!("{}{}{y}", month_name(m, english), if english { " " } else { "/" })
}

/// The days of a month in whole weeks from Monday; `None` pads the first and last week.
fn month_cells(y: i32, m: u32) -> Vec<Option<u32>> {
    let pad = NaiveDate::from_ymd_opt(y, m, 1).map_or(0, |d| d.weekday().num_days_from_monday() as usize);
    let mut v = vec![None; pad];
    v.extend((1..=days_in_month(y, m)).map(Some));
    while v.len() % 7 != 0 {
        v.push(None);
    }
    v
}

/// A day of the Vietnamese lunar calendar.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Lunar {
    day: u32,
    month: u32,
    year: i32,
    /// In the leap (repeated) month.
    leap: bool,
}

/// Vietnam's time zone (UTC+7), which fixes the Vietnamese lunar calendar.
const TZ: f64 = 7.0;

/// The Julian day number of a Gregorian date.
fn jd_from_date(d: i32, m: i32, y: i32) -> i64 {
    let a = (14 - m) / 12;
    let (y, m) = ((y + 4800 - a) as i64, (m + 12 * a - 3) as i64);
    d as i64 + (153 * m + 2) / 5 + 365 * y + y / 4 - y / 100 + y / 400 - 32045
}

/// The Julian day (with its fraction) of the k-th new moon after 1900-01-01.
fn new_moon(k: i64) -> f64 {
    use std::f64::consts::PI;
    let k = k as f64;
    let t = k / 1236.85;
    let (t2, t3) = (t * t, t * t * t);
    let dr = PI / 180.0;
    let mut jd1 = 2415020.75933 + 29.53058868 * k + 0.0001178 * t2 - 0.000000155 * t3;
    jd1 += 0.00033 * ((166.56 + 132.87 * t - 0.009173 * t2) * dr).sin();
    let m = 359.2242 + 29.10535608 * k - 0.0000333 * t2 - 0.00000347 * t3;
    let mpr = 306.0253 + 385.81691806 * k + 0.0107306 * t2 + 0.00001236 * t3;
    let f = 21.2964 + 390.67050646 * k - 0.0016528 * t2 - 0.00000239 * t3;
    let mut c1 = (0.1734 - 0.000393 * t) * (m * dr).sin() + 0.0021 * (2.0 * dr * m).sin();
    c1 = c1 - 0.4068 * (mpr * dr).sin() + 0.0161 * (dr * 2.0 * mpr).sin();
    c1 -= 0.0004 * (dr * 3.0 * mpr).sin();
    c1 = c1 + 0.0104 * (dr * 2.0 * f).sin() - 0.0051 * (dr * (m + mpr)).sin();
    c1 = c1 - 0.0074 * (dr * (m - mpr)).sin() + 0.0004 * (dr * (2.0 * f + m)).sin();
    c1 = c1 - 0.0004 * (dr * (2.0 * f - m)).sin() - 0.0006 * (dr * (2.0 * f + mpr)).sin();
    c1 = c1 + 0.0010 * (dr * (2.0 * f - mpr)).sin() + 0.0005 * (dr * (2.0 * mpr + m)).sin();
    let dt = if t < -11.0 { 0.001 + 0.000839 * t + 0.0002261 * t2 - 0.00000845 * t3 - 0.000000081 * t * t3 } else { -0.000278 + 0.000265 * t + 0.000262 * t2 };
    jd1 + c1 - dt
}

/// The day (in Vietnam) of the k-th new moon.
fn new_moon_day(k: i64) -> i64 {
    (new_moon(k) + 0.5 + TZ / 24.0).floor() as i64
}

/// The sun's longitude at the start of day `jdn` in Vietnam, as one of 12 sectors of 30°.
fn sun_sector(jdn: i64) -> i64 {
    (sun_longitude(jdn) / std::f64::consts::PI * 6.0).floor() as i64
}

/// The sun's longitude (radians, 0..2π) at the start of day `jdn` in Vietnam.
fn sun_longitude(jdn: i64) -> f64 {
    use std::f64::consts::PI;
    let t = (jdn as f64 - 0.5 - TZ / 24.0 - 2451545.0) / 36525.0;
    let t2 = t * t;
    let dr = PI / 180.0;
    let m = 357.52910 + 35999.05030 * t - 0.0001559 * t2 - 0.00000048 * t * t2;
    let l0 = 280.46645 + 36000.76983 * t + 0.0003032 * t2;
    let mut dl = (1.914600 - 0.004817 * t - 0.000014 * t2) * (dr * m).sin();
    dl += (0.019993 - 0.000101 * t) * (dr * 2.0 * m).sin() + 0.000290 * (dr * 3.0 * m).sin();
    let l = (l0 + dl) * dr;
    l - 2.0 * PI * (l / (2.0 * PI)).floor()
}

/// The 24 solar terms (tiết khí), 15° of the sun's longitude each, from 0° (the March equinox).
const TIET_KHI: [&str; 24] = [
    "Xuân phân", "Thanh minh", "Cốc vũ", "Lập hạ", "Tiểu mãn", "Mang chủng", "Hạ chí", "Tiểu thử", "Đại thử", "Lập thu", "Xử thử", "Bạch lộ", "Thu phân", "Hàn lộ", "Sương giáng", "Lập đông", "Tiểu tuyết", "Đại tuyết", "Đông chí", "Tiểu hàn", "Đại hàn", "Lập xuân", "Vũ thủy", "Kinh trập",
];

/// The solar term of day `jdn`: the one the sun is in at the day's end (as Vietnamese almanacs
/// print it, so a term starting during the day names that day).
fn tiet_khi(jdn: i64) -> &'static str {
    TIET_KHI[((sun_longitude(jdn + 1) / std::f64::consts::PI * 12.0).floor() as i64).rem_euclid(24) as usize]
}

/// The auspicious hours (giờ hoàng đạo) of day `jdn`: six of the twelve two-hour branches, which
/// depend on the day's branch. Each is (branch, first hour, last hour), "Tý" being 23–1.
fn gio_hoang_dao(jdn: i64) -> Vec<(&'static str, u32, u32)> {
    // Per day branch mod 6 (Tý/Ngọ, Sửu/Mùi, …), which of the 12 hours (from Tý) are auspicious.
    const HD: [&str; 6] = ["110100101100", "001101001011", "110011010010", "101100110100", "001011001101", "010010110011"];
    let chi = (jdn + 1).rem_euclid(12) as usize;
    HD[chi % 6].bytes().enumerate().filter(|(_, b)| *b == b'1').map(|(i, _)| (CHI[i], (2 * i as u32 + 23) % 24, 2 * i as u32 + 1)).collect()
}

/// The twelve stars that take the days of a lunar month in turn, and whether each makes the day
/// auspicious (hoàng đạo).
const DAY_STARS: [(&str, bool); 12] = [
    ("Thanh Long", true), ("Minh Đường", true), ("Thiên Hình", false), ("Chu Tước", false), ("Kim Quỹ", true), ("Kim Đường", true), ("Bạch Hổ", false), ("Ngọc Đường", true), ("Thiên Lao", false), ("Nguyên Vũ", false), ("Tư Mệnh", true), ("Câu Trận", false),
];

/// The star of day `jdn` in lunar `month`: Thanh Long falls on the Tý days of months 1 and 7, the
/// Dần days of months 2 and 8, and so on by two branches a month.
fn day_star(jdn: i64, month: u32) -> (&'static str, bool) {
    DAY_STARS[((jdn + 1) - 2 * (month as i64 - 1)).rem_euclid(12) as usize]
}

/// "Ngày hoàng đạo (Thanh Long)".
fn day_star_text(jdn: i64, month: u32) -> String {
    let (star, good) = day_star(jdn, month);
    if good { crate::i18n::tf(format!("Ngày hoàng đạo ({star})")) } else { crate::i18n::tf(format!("Ngày hắc đạo ({star})")) }
}

/// A lunar month as the grids print it: "6", or "6N" for the leap (nhuận) repeat.
fn month_mark(l: Lunar) -> String {
    if l.leap { format!("{}N", l.month) } else { l.month.to_string() }
}

/// The lunar months a solar month spans: "5–6", "6–6N", or "6".
fn months_span(y: i32, m: u32) -> String {
    let (a, b) = (month_mark(solar_to_lunar(1, m, y)), month_mark(solar_to_lunar(days_in_month(y, m), m, y)));
    if a == b { a } else { format!("{a}–{b}") }
}

/// Replaces `old` (when it is still there) by `new`, kept in order.
fn replace_yearly(v: &mut Vec<Yearly>, old: &Yearly, new: Yearly) {
    v.retain(|y| y != old);
    v.push(new);
    sort_yearly(v);
}

/// "Tý (23–1), Sửu (1–3), …".
fn gio_text(jdn: i64) -> String {
    gio_hoang_dao(jdn).iter().map(|(c, a, b)| format!("{c} ({a}–{b})")).collect::<Vec<_>>().join(", ")
}

/// The lunar month popup's range: the lunar maths is trusted (and the converter allows) 1900–2100.
const YEARS: std::ops::RangeInclusive<i32> = 1900..=2100;

/// The converter's years: `YEARS`, and the edge its answers reach (January 1900 is in lunar 1899,
/// the end of lunar 2100 in 2101). Kept to `YEARS`, the box moved such an answer by a year.
const CONV_SOLAR: std::ops::RangeInclusive<i32> = 1900..=2101;
const CONV_LUNAR: std::ops::RangeInclusive<i32> = 1899..=2100;

/// The lunar popup's day cells, and its column: seven of them, 2 px apart.
const CELL: egui::Vec2 = egui::vec2(40.0, 38.0);
const GAP: f32 = 2.0;
const POPUP_W: f32 = CELL.x * 7.0 + GAP * 6.0;
/// Right of a column's content, inside its scroll area: the floating scroll bar goes there, so the
/// content keeps the whole `POPUP_W` and lines up with the grid above it.
const BAR_LANE: f32 = 10.0;
/// Between the popup's two columns (after the first one's lane), and the popup's side margin.
const POPUP_GAP: f32 = 16.0;
const POPUP_PAD: i8 = 14;
/// The popup's whole width with two columns.
const POPUP_TWO: f32 = (POPUP_W + BAR_LANE) * 2.0 + POPUP_GAP + 2.0 * POPUP_PAD as f32 - BAR_LANE;

/// A month kept within `YEARS`.
fn clamp_month((y, m): (i32, u32)) -> (i32, u32) {
    if y < *YEARS.start() {
        (*YEARS.start(), 1)
    } else if y > *YEARS.end() {
        (*YEARS.end(), 12)
    } else {
        (y, m)
    }
}

/// Mouse-wheel travel that turns one month: a wheel notch (one line, 40 pt) or a touchpad swipe.
const WHEEL_STEP: f32 = 40.0;

/// Months to turn for a wheel `delta` (points, positive = content down = back in time), with
/// `acc` the travel left over from earlier events. Touchpads send many small deltas: without the
/// sum each of them turned a whole month.
fn wheel_months(acc: &mut f32, delta: f32) -> i32 {
    if delta == 0.0 {
        return 0;
    }
    if acc.signum() != delta.signum() {
        *acc = 0.0;
    }
    *acc += delta;
    let n = (*acc / WHEEL_STEP).trunc();
    *acc -= n * WHEEL_STEP;
    -(n as i32)
}

/// The next holidays and festivals from `from` (included), at most `n`, within a year.
/// Tết's second and third days are left out: its first day stands for it.
fn upcoming(from: NaiveDate, n: usize) -> Vec<(NaiveDate, Mark, &'static str)> {
    let mut v = Vec::new();
    if n == 0 {
        return v;
    }
    let mut d = from;
    for _ in 0..365 {
        let l = solar_to_lunar(d.day(), d.month(), d.year());
        for (k, name) in marks(d, l) {
            if k != Mark::Moon && !name.ends_with("(mùng 2)") && !name.ends_with("(mùng 3)") {
                v.push((d, k, name));
                if v.len() == n {
                    return v;
                }
            }
        }
        let Some(next) = d.succ_opt() else { break };
        d = next;
    }
    v
}

/// The holidays listed before the whole year is asked for.
const UPCOMING_SHORT: usize = 5;

/// "Hôm nay", "Ngày mai", "Còn 12 ngày".
fn countdown(days: i64) -> String {
    match days {
        0 => crate::i18n::t("Hôm nay").to_string(),
        1 => crate::i18n::t("Ngày mai").to_string(),
        n => crate::i18n::tf(format!("Còn {n} ngày")),
    }
}

/// A day relative to today: "Hôm qua", "5 ngày trước", or as `countdown`.
fn relative_days(days: i64) -> String {
    match days {
        -1 => crate::i18n::t("Hôm qua").to_string(),
        n if n < 0 => {
            let k = n.unsigned_abs();
            crate::i18n::tf(format!("{k} ngày trước"))
        }
        n => countdown(n),
    }
}

/// The first day of lunar month 11 (the one holding the winter solstice) in Gregorian year `y`.
fn lunar_month11(y: i32) -> i64 {
    let off = jd_from_date(31, 12, y) - 2415021;
    let k = (off as f64 / 29.530588853).floor() as i64;
    let nm = new_moon_day(k);
    if sun_sector(nm) >= 9 { new_moon_day(k - 1) } else { nm }
}

/// In a 13-month lunar year from month 11 at `a11`: how many months after it the leap month is.
fn leap_month_offset(a11: i64) -> i64 {
    let k = ((a11 as f64 - 2415021.076998695) / 29.530588853 + 0.5).floor() as i64;
    let mut i = 1;
    let mut arc = sun_sector(new_moon_day(k + i));
    loop {
        let last = arc;
        i += 1;
        arc = sun_sector(new_moon_day(k + i));
        if arc == last || i >= 14 {
            break;
        }
    }
    i - 1
}

/// The Vietnamese lunar date of a Gregorian date (Hồ Ngọc Đức's method, at UTC+7).
fn solar_to_lunar(d: u32, m: u32, y: i32) -> Lunar {
    let day = jd_from_date(d as i32, m as i32, y);
    let k = ((day as f64 - 2415021.076998695) / 29.530588853).floor() as i64;
    // The month holding `day`: the estimate `k` can be one month late near a new moon (May 2054
    // gave day 0 without the loop).
    let mut k = k + 1;
    let mut start = new_moon_day(k);
    while start > day {
        k -= 1;
        start = new_moon_day(k);
    }
    let this11 = lunar_month11(y);
    let (a11, b11, mut year) = if this11 >= start { (lunar_month11(y - 1), this11, y) } else { (this11, lunar_month11(y + 1), y + 1) };
    let diff = (start - a11) / 29;
    let mut month = diff + 11;
    let mut leap = false;
    if b11 - a11 > 365 {
        let lm = leap_month_offset(a11);
        if diff >= lm {
            month = diff + 10;
            leap = diff == lm;
        }
    }
    if month > 12 {
        month -= 12;
    }
    if month >= 11 && diff < 4 {
        year -= 1;
    }
    Lunar { day: (day - start + 1) as u32, month: month as u32, year, leap }
}

/// "Bính Ngọ": the heavenly stem and earthly branch of a lunar year.
fn can_chi(y: i32) -> String {
    format!("{} {}", CAN[(y + 6).rem_euclid(10) as usize], CHI[(y + 8).rem_euclid(12) as usize])
}

const CAN: [&str; 10] = ["Giáp", "Ất", "Bính", "Đinh", "Mậu", "Kỷ", "Canh", "Tân", "Nhâm", "Quý"];
const CHI: [&str; 12] = ["Tý", "Sửu", "Dần", "Mão", "Thìn", "Tỵ", "Ngọ", "Mùi", "Thân", "Dậu", "Tuất", "Hợi"];

/// The stem and branch of a day, from its Julian day number.
fn can_chi_day(jdn: i64) -> String {
    format!("{} {}", CAN[(jdn + 9).rem_euclid(10) as usize], CHI[(jdn + 1).rem_euclid(12) as usize])
}

/// The stem and branch of a lunar month (a leap month takes those of the month it repeats).
fn can_chi_month(month: u32, year: i32) -> String {
    format!("{} {}", CAN[(year as i64 * 12 + month as i64 + 3).rem_euclid(10) as usize], CHI[(month as i64 + 1).rem_euclid(12) as usize])
}

/// "Ngày Giáp Thìn, tháng Bính Dần, năm Giáp Thìn".
fn can_chi_text(date: NaiveDate, l: Lunar) -> String {
    let (d, m, y) = (can_chi_day(jd_from_date(date.day() as i32, date.month() as i32, date.year())), can_chi_month(l.month, l.year), can_chi(l.year));
    crate::i18n::tf(format!("Ngày {d}, tháng {m}, năm {y}"))
}

/// The Gregorian date of a Julian day number.
fn date_from_jd(jd: i64) -> Option<NaiveDate> {
    NaiveDate::from_num_days_from_ce_opt(i32::try_from(jd - 1_721_425).ok()?)
}

/// The Gregorian date of a Vietnamese lunar date; `None` when there is no such day (day 30 of a
/// 29-day month, a leap flag on a month that is not repeated that year, out of range).
fn lunar_to_solar(l: Lunar) -> Option<NaiveDate> {
    if !(1..=12).contains(&l.month) || !(1..=30).contains(&l.day) || !(1801..=2199).contains(&l.year) {
        return None;
    }
    let (a11, b11) = if l.month < 11 { (lunar_month11(l.year - 1), lunar_month11(l.year)) } else { (lunar_month11(l.year), lunar_month11(l.year + 1)) };
    let k = ((a11 as f64 - 2415021.076998695) / 29.530588853 + 0.5).floor() as i64;
    let mut off = (l.month as i64 - 11).rem_euclid(12);
    if b11 - a11 > 365 {
        let lo = leap_month_offset(a11);
        if l.leap || off >= lo {
            off += 1;
        }
    } else if l.leap {
        return None;
    }
    let date = date_from_jd(new_moon_day(k + off) + l.day as i64 - 1)?;
    // The round trip settles every edge (month lengths, which month is the leap one).
    (solar_to_lunar(date.day(), date.month(), date.year()) == l).then_some(date)
}

/// The leap (repeated) month of lunar year `y`, if it has one.
fn leap_month_of(y: i32) -> Option<u32> {
    (1..=12).find(|&m| lunar_to_solar(Lunar { day: 1, month: m, year: y, leap: true }).is_some())
}

/// The solar day of a yearly lunar date (a death anniversary, a lunar birthday) in lunar year
/// `y`, as it is kept: in the regular month (never the leap repeat), and on the 29th when the
/// month has no 30th that year.
fn lunar_anniversary(day: u32, month: u32, y: i32) -> Option<NaiveDate> {
    let on = |d: u32| lunar_to_solar(Lunar { day: d, month, year: y, leap: false });
    on(day).or_else(|| if day == 30 { on(29) } else { None })
}

/// The next `n` days (from `from`, included) of a yearly lunar date, with their lunar years.
fn next_anniversaries(day: u32, month: u32, from: NaiveDate, n: usize) -> Vec<(i32, NaiveDate)> {
    let start = solar_to_lunar(from.day(), from.month(), from.year()).year;
    (start..start + n as i32 + 2).filter_map(|y| lunar_anniversary(day, month, y).filter(|d| *d >= from).map(|d| (y, d))).take(n).collect()
}

/// How a day is marked in the lunar month.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Mark {
    /// A public holiday (a day off in Vietnam).
    DayOff,
    /// A lunar festival or a well-known observance.
    Festival,
    /// The first (mùng 1) or the full moon (rằm) of a lunar month.
    Moon,
}

/// The holidays and festivals of a day, days off first. Names are Vietnamese (`i18n::t` them).
fn marks(date: NaiveDate, l: Lunar) -> Vec<(Mark, &'static str)> {
    let mut v = Vec::new();
    match (date.day(), date.month()) {
        (1, 1) => v.push((Mark::DayOff, "Tết Dương lịch")),
        (30, 4) => v.push((Mark::DayOff, "Ngày Giải phóng miền Nam")),
        (1, 5) => v.push((Mark::DayOff, "Quốc tế Lao động")),
        (2, 9) => v.push((Mark::DayOff, "Quốc khánh")),
        // Days off by law since 2027 and 2026.
        (27, 7) => v.push((if date.year() >= 2027 { Mark::DayOff } else { Mark::Festival }, "Ngày Thương binh – Liệt sĩ")),
        (24, 11) if date.year() >= 2026 => v.push((Mark::DayOff, "Ngày Văn hoá Việt Nam")),
        (27, 2) => v.push((Mark::Festival, "Ngày Thầy thuốc Việt Nam")),
        (8, 3) => v.push((Mark::Festival, "Quốc tế Phụ nữ")),
        (1, 6) => v.push((Mark::Festival, "Quốc tế Thiếu nhi")),
        (20, 10) => v.push((Mark::Festival, "Ngày Phụ nữ Việt Nam")),
        (20, 11) => v.push((Mark::Festival, "Ngày Nhà giáo Việt Nam")),
        (22, 12) => v.push((Mark::Festival, "Ngày thành lập Quân đội Nhân dân")),
        _ => {}
    }
    // Tết Thanh minh: the day the Thanh minh solar term starts (4 or 5 April).
    if date.month() == 4 && (3..=6).contains(&date.day()) {
        let jd = jd_from_date(date.day() as i32, 4, date.year());
        if tiet_khi(jd) == "Thanh minh" && tiet_khi(jd - 1) != "Thanh minh" {
            v.push((Mark::Festival, "Tết Thanh minh"));
        }
    }
    // Giao thừa: the last day of month 12 (29 or 30; the leap repeat when there is one).
    if l.month == 12 && l.day >= 29 {
        let eve = date.succ_opt().is_some_and(|n| {
            let nl = solar_to_lunar(n.day(), n.month(), n.year());
            (nl.day, nl.month, nl.leap) == (1, 1, false)
        });
        if eve {
            v.push((Mark::DayOff, "Giao thừa"));
        }
    }
    if !l.leap {
        match (l.day, l.month) {
            (1, 1) => v.push((Mark::DayOff, "Tết Nguyên Đán (mùng 1)")),
            (2, 1) => v.push((Mark::DayOff, "Tết Nguyên Đán (mùng 2)")),
            (3, 1) => v.push((Mark::DayOff, "Tết Nguyên Đán (mùng 3)")),
            (15, 1) => v.push((Mark::Festival, "Tết Nguyên Tiêu (Rằm tháng Giêng)")),
            (3, 3) => v.push((Mark::Festival, "Tết Hàn thực")),
            (10, 3) => v.push((Mark::DayOff, "Giỗ Tổ Hùng Vương")),
            (15, 4) => v.push((Mark::Festival, "Lễ Phật Đản")),
            (5, 5) => v.push((Mark::Festival, "Tết Đoan Ngọ")),
            (7, 7) => v.push((Mark::Festival, "Lễ Thất tịch")),
            (15, 7) => v.push((Mark::Festival, "Lễ Vu Lan")),
            (15, 8) => v.push((Mark::Festival, "Tết Trung Thu")),
            (9, 9) => v.push((Mark::Festival, "Tết Trùng Cửu")),
            (23, 12) => v.push((Mark::Festival, "Ông Công Ông Táo")),
            _ => {}
        }
    }
    match l.day {
        1 => v.push((Mark::Moon, "Mùng 1")),
        15 => v.push((Mark::Moon, "Rằm")),
        _ => {}
    }
    v.sort_by_key(|(m, _)| *m as u8);
    v
}

/// A move of the selected day in the lunar month popup.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Days(i64),
    Months(i32),
}

/// `d` moved by `s`; a month move keeps the day, or the month's last day when it is shorter.
fn step_date(d: NaiveDate, s: Step) -> NaiveDate {
    match s {
        Step::Days(n) => d.checked_add_signed(chrono::Duration::days(n)).unwrap_or(d),
        Step::Months(n) => {
            let (y, m) = shift_month((d.year(), d.month()), n);
            NaiveDate::from_ymd_opt(y, m, d.day().min(days_in_month(y, m))).unwrap_or(d)
        }
    }
}

/// The "đổi ngày" converter in the lunar month popup.
struct Conv {
    open: bool,
    /// Solar to lunar (else lunar to solar).
    to_lunar: bool,
    solar: (i32, u32, u32),
    /// Day, month, year, leap.
    lunar: (u32, u32, i32, bool),
}

/// The popup's id: global, so the header keys can open it and know when it is open.
fn lunar_popup_id() -> egui::Id {
    egui::Id::unique("calendar-lunar")
}

/// "Âm lịch: ngày 5 tháng 11 năm Bính Ngọ".
fn lunar_text(l: Lunar) -> String {
    let (ld, lm, cc) = (l.day, l.month, can_chi(l.year));
    if l.leap {
        crate::i18n::tf(format!("Âm lịch: ngày {ld} tháng {lm} nhuận năm {cc}"))
    } else {
        crate::i18n::tf(format!("Âm lịch: ngày {ld} tháng {lm} năm {cc}"))
    }
}

/// "Thứ Bảy, 13/12/2026".
fn solar_text(d: NaiveDate) -> String {
    format!("{}, {}/{}/{}", crate::i18n::t(WD_LONG[d.weekday().num_days_from_monday() as usize]), d.day(), d.month(), d.year())
}

fn saved_path() -> std::path::PathBuf {
    devsuite_server::default_data_dir().join("native-calendar.json")
}

pub struct Calendar {
    page: usize,
    /// The page zoom last saved.
    zoom: f64,
    web_ctx: WebContext,
    live: Option<Rc<Live>>,
    nav: Rc<Nav>,
    probe: Arc<AtomicU8>,
    /// The `Nav::done` count last checked, and when that check was sent.
    probed: u64,
    probe_at: Option<Instant>,
    /// When the current first load began (creation or Retry).
    opened: Instant,
    /// The first page has loaded (or took too long): the webview may be shown.
    ready: bool,
    /// The loading state was drawn once: building the webview blocks this thread for a moment.
    armed: bool,
    /// The webview could not be created; tried again only on Retry.
    error: Option<String>,
    /// Screenshot run: the webview would not be in the picture, draw a placeholder instead.
    shot: bool,
    /// The settings file could be read (or a broken one was kept aside): saving over it is safe.
    save_ok: bool,
    /// The Calendar view on screen, read from the page's URL each pass.
    view: Option<View>,
    /// The month shown in the lunar calendar popup.
    month: (i32, u32),
    /// Today and its lunar date, worked out once a day.
    today: Option<(NaiveDate, Lunar)>,
    /// The day picked with the keyboard in the lunar month popup.
    sel: Option<NaiveDate>,
    conv: Conv,
    /// Mouse-wheel travel over the popup not yet turned into months.
    wheel: f32,
    /// The next holidays from the day they were worked out (a year of lunar dates: once a day).
    upcoming: Option<(NaiveDate, Vec<(NaiveDate, Mark, &'static str)>)>,
    /// The list of coming holidays shows the whole year, not the next few.
    whole_year: bool,
    /// The event search box in the header, whether it was shown last pass ("/" focuses it), and
    /// a focus asked for by "/".
    search: String,
    search_shown: bool,
    focus_search: bool,
    /// A page the lunar popup asked to open in Google Calendar (a new event on a day).
    go_url: Option<String>,
    /// The user's saved yearly lunar dates, and their next days from the day worked out.
    dates: Vec<Yearly>,
    mine: Option<(NaiveDate, Vec<(NaiveDate, String)>)>,
    /// The name typed for a new saved date, a focus asked for on that box, and the saved date
    /// whose delete button was pressed once (a second press deletes it).
    new_name: String,
    focus_name: bool,
    del_armed: Option<usize>,
    /// The saved date the name box is changing, instead of adding one.
    editing: Option<Yearly>,
    /// Scroll to the day's details: a day was just clicked.
    show_day: bool,
    /// The year whose twelve months the lunar popup shows instead of a month's days.
    pick_year: Option<i32>,
    /// Scroll the popup to the converter: it was just opened, and it opens under the fold.
    show_conv: bool,
    /// Screenshot runs: the states asked for by DEVSUITE_NATIVE_CALENDAR, and whether the popups
    /// among them were opened.
    demo: Vec<String>,
    demo_open: bool,
}

impl Calendar {
    pub fn new() -> Self {
        let dir = devsuite_server::default_data_dir().join("native-webview");
        let shot = std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some();
        let (saved, save_ok): (Saved, bool) = crate::toolbox::load_settings(&saved_path(), !shot);
        let page = PAGES.iter().position(|(l, _)| l.eq_ignore_ascii_case(&saved.page)).unwrap_or(0);
        Self {
            page,
            zoom: sane_zoom(saved.zoom),
            web_ctx: WebContext::new(Some(dir)),
            live: None,
            nav: Rc::default(),
            probe: Arc::default(),
            probed: 0,
            probe_at: None,
            opened: Instant::now(),
            ready: false,
            armed: false,
            error: None,
            shot,
            save_ok,
            view: None,
            month: (2000, 1),
            today: None,
            sel: None,
            conv: Conv { open: false, to_lunar: true, solar: (2000, 1, 1), lunar: (1, 1, 2000, false) },
            wheel: 0.0,
            upcoming: None,
            whole_year: false,
            search: String::new(),
            search_shown: false,
            focus_search: false,
            go_url: None,
            dates: clean_yearly(saved.dates),
            mine: None,
            new_name: String::new(),
            focus_name: false,
            del_armed: None,
            editing: None,
            show_day: false,
            pick_year: None,
            show_conv: false,
            demo: if shot { std::env::var("DEVSUITE_NATIVE_CALENDAR").unwrap_or_default().split(',').map(|s| s.trim().to_string()).collect() } else { Vec::new() },
            demo_open: false,
        }
    }

    /// Test switch, in screenshot runs only: DEVSUITE_NATIVE_CALENDAR=<states>, a comma list of
    /// page (the header as with a loaded page), signin, busy, lunar, months, conv, edit (the first
    /// saved date being changed), year (the whole year of holidays listed), day:YYYY-MM-DD (that day selected), keys, error, loading and slow, which a run without the webview cannot reach.
    fn demo(&self, state: &str) -> bool {
        self.demo.iter().any(|s| s == state)
    }

    /// The saved dates' next days, worked out once a day and after a change.
    fn fill_mine(&mut self, today: NaiveDate) {
        if self.mine.as_ref().is_none_or(|(d, _)| *d != today) {
            self.mine = Some((today, upcoming_yearly(&self.dates, today)));
        }
    }

    /// Called when another tab is shown.
    pub fn hide(&mut self) {
        if let Some(l) = &self.live {
            l.drawn.set(0);
            if l.shown.replace(false) {
                set_hidden(l);
            }
            if l.left.get().is_none() {
                l.left.set(Some(Instant::now()));
            }
        }
    }

    /// Called every frame: frees the webview once it has been hidden long enough, or suspends it
    /// when its page may hold unsaved text.
    pub fn tick(&mut self, ctx: &egui::Context) {
        let Some(l) = self.live.as_ref().filter(|l| !l.asleep.get()) else { return };
        let Some(t) = l.left.get() else { return };
        match idle(t.elapsed(), l.nav.used.get()) {
            Idle::Wait(d) => ctx.request_repaint_after(d + Duration::from_millis(50)),
            Idle::Suspend => {
                l.asleep.set(true);
                #[cfg(windows)]
                win::suspend(&l.view);
            }
            Idle::Free => {
                self.live = None;
                self.ready = false;
                self.armed = false;
            }
        }
    }

    /// Writes the settings; false when they could not be written (the screenshot run writes
    /// nothing and counts as done).
    fn save(&self) -> bool {
        if self.shot {
            return true;
        }
        if !self.save_ok {
            return false;
        }
        let s = Saved { page: PAGES[self.page].0.to_string(), zoom: self.zoom, dates: self.dates.clone() };
        serde_json::to_string_pretty(&s).is_ok_and(|t| crate::theme::write_atomic(&saved_path(), &t).is_ok())
    }

    /// After a change to the saved dates: they are counted again and written, with a toast when
    /// the file could not be written (they stay until the app closes). True when written.
    fn dates_changed(&mut self, ctx: &egui::Context) -> bool {
        self.mine = None;
        self.del_armed = None;
        let ok = self.save();
        if !ok {
            crate::kit::toast(ctx, crate::kit::Kind::Error, crate::i18n::t("Không ghi được tệp cài đặt lịch: ngày đã lưu chỉ giữ đến khi đóng ứng dụng."));
        }
        ok
    }

    /// The page to open in the browser: the one shown, unless it is Google's sign-in.
    fn browser_url(&self) -> String {
        let home = PAGES[self.page].1.to_string();
        match self.live.as_ref().map(|l| l.view.url()) {
            Some(Ok(u)) if u.starts_with("https://") && !u.contains("accounts.google.com") => u,
            _ => home,
        }
    }

    /// Loads `url` as a first load again: hidden behind the loading state until it is checked.
    fn restart(&mut self, url: &str) {
        self.ready = false;
        self.opened = Instant::now();
        self.probe.store(PENDING, Ordering::Relaxed);
        self.probe_at = None;
        self.probed = self.nav.done.get();
        self.nav.busy.set(true);
        if let Some(l) = &self.live {
            l.ready.set(false);
            let _ = l.view.load_url(url);
        }
    }

    /// Opens `url` in the page: as a first load when the page is not up (loading or failed).
    fn navigate(&mut self, url: &str) {
        if self.probe.load(Ordering::Relaxed) >= FAILED || !self.ready {
            self.restart(url);
        } else if let Some(l) = &self.live {
            // A load that did not start never reports its end: the spinner would turn for good.
            self.nav.busy.set(l.view.load_url(url).is_ok());
        }
    }

    /// Today and its lunar date (local date; the lunar calendar itself is Vietnam's).
    fn today(&mut self) -> (NaiveDate, Lunar) {
        let now = chrono::Local::now().date_naive();
        match self.today {
            Some(t) if t.0 == now => t,
            _ => {
                let t = (now, solar_to_lunar(now.day(), now.month(), now.year()));
                self.today = Some(t);
                t
            }
        }
    }

    /// Today, with its lunar date, as a button opening the lunar month. Returns a day picked there.
    fn date_chip(&mut self, ui: &mut egui::Ui, p: &Palette, (today, lunar): (NaiveDate, Lunar), short: bool) -> Option<(i32, u32, u32)> {
        let (ld, lm) = (lunar.day, lunar.month);
        let text = if short {
            crate::i18n::tf(format!("ÂL {ld}/{lm}"))
        } else {
            let (wd, d, m) = (crate::i18n::t(WD_SHORT[today.weekday().num_days_from_monday() as usize]), today.day(), today.month());
            crate::i18n::tf(format!("{wd} {d}/{m} · ÂL {ld}/{lm}"))
        };
        let resp = crate::kit::btn(ui, p, "calendar", &text);
        // A saved date today or in the next days: a dot on the button, named in its tooltip.
        self.fill_mine(today);
        let soon: Vec<(i64, String)> = self.mine.as_ref().map_or(Vec::new(), |(_, v)| due_soon(v, today));
        if !soon.is_empty() {
            let c = resp.rect.right_top() + egui::vec2(-3.0, 3.0);
            ui.painter().circle(c, 4.5, mine_color(p), egui::Stroke::new(1.5, p.panel));
        }
        let id = lunar_popup_id();
        let was_open = egui::Popup::is_id_open(ui.ctx(), id);
        if !was_open {
            let mut t = egui::Tooltip::for_enabled(&resp);
            t.popup = t.popup.align(egui::RectAlign::RIGHT);
            let _ = t.show(|ui| {
                ui.label(solar_text(today));
                ui.label(lunar_text(lunar));
                ui.label(RichText::new(can_chi_text(today, lunar)).color(p.fg2));
                for (_, name) in marks(today, lunar) {
                    ui.label(RichText::new(crate::i18n::t(name)).color(p.accent));
                }
                for (days, name) in &soon {
                    ui.label(RichText::new(format!("{}: {name}", countdown(*days))).color(mine_color(p)));
                }
                ui.label(RichText::new(crate::i18n::t("Phím tắt: L")).size(11.5).color(p.fg3));
            });
        }
        if resp.clicked() && !was_open {
            self.month = (today.year(), today.month());
            self.sel = None;
            self.del_armed = None;
            self.stop_edit();
            self.pick_year = None;
        }
        let mut picked = None;
        // Two columns where the window has room for them (egui moves the popup left when it would
        // pass the right edge): in one, the lists were a slit under the month in a low window.
        let two = POPUP_TWO + 80.0 <= ui.ctx().content_rect().width();
        egui::Popup::from_toggle_button_response(&resp)
            .id(id)
            .align(egui::RectAlign::BOTTOM_START)
            .gap(4.0)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            // The lane right of the content is part of its right margin.
            .frame(popup_frame(ui).inner_margin(egui::Margin { left: POPUP_PAD, right: POPUP_PAD - BAR_LANE as i8, top: 10, bottom: 10 }))
            .show(|ui| picked = self.month_ui(ui, p, today, two));
        if picked.is_some() || self.go_url.is_some() {
            egui::Popup::close_id(ui.ctx(), id);
        }
        picked
    }

    /// Leaves the change of a saved date, with its name out of the box.
    fn stop_edit(&mut self) {
        if self.editing.take().is_some() {
            self.new_name.clear();
        }
    }

    /// The popup's arrows and wheel: `n` months on, or years while its months are shown.
    fn turn(&mut self, n: i32) {
        match self.pick_year {
            Some(y) => self.pick_year = Some((y + n).clamp(*YEARS.start(), *YEARS.end())),
            None => self.month = clamp_month(shift_month(self.month, n)),
        }
    }

    /// The lunar calendar popup: a month of solar days with their lunar days, the selected day in
    /// full, then the next holidays, the converter and the saved dates: under it, or in a second
    /// column (`two`). Returns a day to open in Google Calendar.
    fn month_ui(&mut self, ui: &mut egui::Ui, p: &Palette, today: NaiveDate, two: bool) -> Option<(i32, u32, u32)> {
        let mut picked = self.month_keys(ui, today);
        if !two {
            ui.set_width(POPUP_W + BAR_LANE);
            ui.scope(|ui| {
                ui.set_max_width(POPUP_W);
                picked = self.grid_ui(ui, p, today).or(picked);
            });
            popup_scroll(ui, "calendar-lunar-more", |ui| {
                picked = self.day_ui(ui, p, today).or(picked);
                hint_ui(ui, p);
                ui.add_space(6.0);
                self.lists_ui(ui, p, today);
            });
            return picked;
        }
        ui.set_width((POPUP_W + BAR_LANE) * 2.0 + POPUP_GAP);
        let row = ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = POPUP_GAP;
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.set_width(POPUP_W + BAR_LANE);
                ui.scope(|ui| {
                    ui.set_max_width(POPUP_W);
                    picked = self.grid_ui(ui, p, today).or(picked);
                });
                popup_scroll(ui, "calendar-lunar-day", |ui| {
                    picked = self.day_ui(ui, p, today).or(picked);
                    hint_ui(ui, p);
                });
            });
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.set_width(POPUP_W + BAR_LANE);
                popup_scroll(ui, "calendar-lunar-lists", |ui| self.lists_ui(ui, p, today));
            });
        });
        let r = row.response.rect;
        ui.painter().vline(r.left() + POPUP_W + (BAR_LANE + POPUP_GAP) / 2.0, r.y_range(), egui::Stroke::new(1.0, p.border));
        picked
    }

    /// The month's title, its days (or the year's months) and the legend. Returns a day to open in
    /// Google Calendar: the selected one, clicked again.
    fn grid_ui(&mut self, ui: &mut egui::Ui, p: &Palette, today: NaiveDate) -> Option<(i32, u32, u32)> {
        let width = POPUP_W;
        let mut picked = None;
        // A leap month is in the grid: the legend says what its "N" means.
        let mut leap = false;
        self.month = clamp_month(self.month);
        let (y, m) = self.month;
        let pick = self.pick_year;
        // Where the wheel turns months: the title and the grid, not the lists below (which scroll).
        let grid_top = ui.cursor().top();
        // As high as its tallest button: a plain row grew with the title and left the first arrow high.
        ui.allocate_ui_with_layout(egui::vec2(width, 28.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_width(width);
            let back = if pick.is_some() { crate::i18n::t("Năm trước") } else { crate::i18n::t("Tháng trước") };
            if crate::kit::icon_btn(ui, p, "chevron-left", back).clicked() {
                self.turn(-1);
            }
            let (title, tip) = match pick {
                // The lunar year that covers most of it (from Tết on).
                Some(py) => (format!("{py} · {}", can_chi(py)), crate::i18n::t("Về các ngày trong tháng")),
                None => (month_title(y, m, crate::i18n::english()), crate::i18n::t("Chọn tháng khác")),
            };
            if title_btn(ui, p, &title, pick.is_some()).on_hover_text(tip).clicked() {
                self.pick_year = if pick.is_some() { None } else { Some(y) };
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let next = if pick.is_some() { crate::i18n::t("Năm sau") } else { crate::i18n::t("Tháng sau") };
                if crate::kit::icon_btn(ui, p, "chevron-right", next).clicked() {
                    self.turn(1);
                }
                if (pick.is_some() || (y, m) != (today.year(), today.month())) && crate::kit::flat_btn(ui, p, "home", crate::i18n::t("Hôm nay")).clicked() {
                    self.month = (today.year(), today.month());
                    self.pick_year = None;
                }
            });
        });
        ui.add_space(4.0);
        let (sunday, festival) = mark_colors(p);
        let spacing_y = ui.spacing().item_spacing.y;
        ui.spacing_mut().item_spacing.y = GAP;
        if let Some(py) = pick {
            if let Some(pm) = months_ui(ui, p, py, width, (y, m), (today.year(), today.month()), &mut leap) {
                self.month = (py, pm);
                self.pick_year = None;
            }
        } else {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = GAP;
                for (i, wd) in WD_SHORT.iter().enumerate() {
                    let (r, _) = ui.allocate_exact_size(egui::vec2(CELL.x, 18.0), egui::Sense::hover());
                    ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, crate::i18n::t(wd), egui::FontId::proportional(11.5), if i == 6 { sunday } else { p.fg3 });
                }
            });
        }
        let cells = if pick.is_some() { Vec::new() } else { month_cells(y, m) };
        let sel = self.sel.filter(|s| (s.year(), s.month()) == (y, m));
        for week in cells.chunks(7) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = GAP;
                for (i, c) in week.iter().enumerate() {
                    let Some(d) = *c else {
                        ui.allocate_exact_size(CELL, egui::Sense::hover());
                        continue;
                    };
                    let (r, resp) = ui.allocate_exact_size(CELL, egui::Sense::click());
                    let l = solar_to_lunar(d, m, y);
                    leap |= l.leap;
                    let date = NaiveDate::from_ymd_opt(y, m, d).unwrap_or(today);
                    let ms = marks(date, l);
                    let mine = yearly_on(&self.dates, date, l);
                    let day_off = ms.iter().any(|(k, _)| *k == Mark::DayOff);
                    let fest = ms.iter().any(|(k, _)| *k == Mark::Festival);
                    let is_today = date == today;
                    if is_today {
                        ui.painter().rect(r, 6.0, crate::kit::accent_bg(p), egui::Stroke::new(1.0, p.accent), egui::StrokeKind::Inside);
                    } else if resp.hovered() {
                        ui.painter().rect_filled(r, 6.0, p.bg3);
                    }
                    if sel == Some(date) {
                        ui.painter().rect_stroke(r, 6.0, egui::Stroke::new(2.0, if is_today { p.fg } else { p.accent }), egui::StrokeKind::Inside);
                    }
                    let fg = if is_today { p.accent } else if i == 6 || day_off { sunday } else { p.fg };
                    ui.painter().text(egui::pos2(r.center().x, r.top() + 13.0), egui::Align2::CENTER_CENTER, d.to_string(), egui::FontId::proportional(14.0), fg);
                    // A holiday or festival: a dot in the corner.
                    if day_off || fest {
                        ui.painter().circle_filled(egui::pos2(r.right() - 6.0, r.top() + 6.0), 2.5, if day_off { sunday } else { festival });
                    }
                    // A saved date (giỗ, lunar birthday): a dot there too, under the other one. In the
                    // left corner it read as the day before's.
                    if !mine.is_empty() {
                        let dy = if day_off || fest { 14.0 } else { 6.0 };
                        ui.painter().circle_filled(egui::pos2(r.right() - 6.0, r.top() + dy), 2.5, mine_color(p));
                    }
                    // The first of a lunar month (or of the grid) shows its month too; mùng 1 and
                    // rằm are in the accent.
                    crate::kit::focus_ring(ui, p, &resp, r, 6.0);
                    let moon = if l.day == 1 || l.day == 15 { p.accent } else { p.fg3 };
                    let lt = if l.day == 1 || d == 1 { format!("{}/{}", l.day, month_mark(l)) } else { l.day.to_string() };
                    ui.painter().text(egui::pos2(r.center().x, r.bottom() - 9.0), egui::Align2::CENTER_CENTER, lt, egui::FontId::proportional(10.5), moon);
                    let resp = resp.on_hover_ui(|ui| {
                        ui.label(RichText::new(solar_text(date)).strong());
                        ui.label(lunar_text(l));
                        ui.label(RichText::new(can_chi_text(date, l)).color(p.fg2));
                        let tk = tiet_khi(jd_from_date(d as i32, m as i32, y));
                        ui.label(RichText::new(crate::i18n::tf(format!("Tiết khí: {tk}"))).color(p.fg2));
                        for (k, name) in &ms {
                            ui.label(RichText::new(crate::i18n::t(name)).color(match k {
                                Mark::DayOff => sunday,
                                Mark::Festival => festival,
                                Mark::Moon => p.accent,
                            }));
                        }
                        for y in &mine {
                            ui.label(RichText::new(&y.name).color(mine_color(p)));
                        }
                    });
                    // The first click shows the day below (its almanac, save, new event), the second
                    // opens it: only the keyboard could select a day before.
                    if resp.clicked() {
                        if sel == Some(date) {
                            picked = Some((y, m, d));
                        } else {
                            self.sel = Some(date);
                            self.show_day = true;
                        }
                    }
                }
            });
        }
        ui.spacing_mut().item_spacing.y = spacing_y;
        // Mouse wheel over the title or the grid turns the months: a notch each, a touchpad by its
        // travel. The lists below scroll instead (they used to turn the month as well).
        let grid = egui::Rect::from_min_max(egui::pos2(ui.min_rect().left(), grid_top), egui::pos2(ui.min_rect().left() + width, ui.cursor().top()));
        if ui.rect_contains_pointer(grid) {
            let dy: f32 = ui.input(|i| {
                i.events
                    .iter()
                    .map(|e| match e {
                        egui::Event::MouseWheel { unit, delta, .. } => {
                            delta.y * match unit {
                                egui::MouseWheelUnit::Point => 1.0,
                                egui::MouseWheelUnit::Line => WHEEL_STEP,
                                egui::MouseWheelUnit::Page => WHEEL_STEP * 3.0,
                            }
                        }
                        _ => 0.0,
                    })
                    .sum()
            });
            let n = wheel_months(&mut self.wheel, dy);
            if n != 0 {
                self.turn(n);
                ui.ctx().request_repaint();
            }
        }
        ui.add_space(6.0);
        ui.scope(|ui| {
            // A wrapping row is as high as `interact_size` at least: too far apart for small text.
            ui.spacing_mut().interact_size.y = 18.0;
            legend_ui(ui, p, sunday, festival, (!self.dates.is_empty()).then(|| mine_color(p)), leap);
        });
        ui.add_space(4.0);
        ui.separator();
        picked
    }

    /// The next holidays, the converter and the saved dates.
    fn lists_ui(&mut self, ui: &mut egui::Ui, p: &Palette, today: NaiveDate) {
        if let Some(d) = self.upcoming_ui(ui, p, today) {
            self.month = (d.year(), d.month());
            self.sel = Some(d);
            self.show_day = true;
            self.pick_year = None;
        }
        ui.add_space(4.0);
        let t = crate::kit::btn(ui, p, if self.conv.open { "chevron-up" } else { "swap" }, crate::i18n::t("Đổi ngày âm ↔ dương"));
        if t.clicked() {
            self.conv.open = !self.conv.open;
            if self.conv.open {
                self.show_conv = true;
                let d = self.sel.unwrap_or(today);
                let l = solar_to_lunar(d.day(), d.month(), d.year());
                self.conv.solar = (d.year(), d.month(), d.day());
                self.conv.lunar = (l.day, l.month, l.year, l.leap);
            }
            // The converter is on another date now (or closed): a later save must not land there.
            self.stop_edit();
        }
        if !ui.is_sizing_pass() && std::mem::take(&mut self.show_conv) {
            t.scroll_to_me(Some(egui::Align::Min));
        }
        if self.conv.open {
            self.conv_ui(ui, p);
        }
        // Always here: they could be seen and deleted only with the converter open, and only
        // in its lunar direction.
        self.saved_ui(ui, p);
        ui.add_space(2.0);
    }

    /// The selected day (else today) in full, as an almanac prints it (dates, Can Chi, solar term,
    /// good or bad day, auspicious hours, holidays), with its buttons. Returns it when it is to be
    /// opened in Google Calendar.
    fn day_ui(&mut self, ui: &mut egui::Ui, p: &Palette, today: NaiveDate) -> Option<(i32, u32, u32)> {
        let day = self.sel.filter(|d| YEARS.contains(&d.year())).unwrap_or(today);
        let mut open = false;
        let l = solar_to_lunar(day.day(), day.month(), day.year());
        let jdn = jd_from_date(day.day() as i32, day.month() as i32, day.year());
        let (sunday, festival) = mark_colors(p);
        let (tk, gio) = (tiet_khi(jdn), gio_text(jdn));
        let (cc, tk_line, gio_line) = (can_chi_text(day, l), crate::i18n::tf(format!("Tiết khí: {tk}")), crate::i18n::tf(format!("Giờ hoàng đạo: {gio}")));
        let star_line = day_star_text(jdn, l.month);
        let head = ui.horizontal(|ui| {
            // Elided (whole on hover) so the four buttons always fit beside it.
            let st = solar_text(day);
            let room = ui.available_width() - 4.0 * 30.0 - 4.0;
            let title = egui::FontId::new(14.0, crate::theme::semibold());
            let shown = crate::kit::elide_with(&st, room, |s| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), title.clone(), p.fg).size().x));
            let r = ui.label(RichText::new(&shown).font(title).color(p.fg));
            if shown != st {
                r.on_hover_text(&st);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if crate::kit::icon_btn(ui, p, "copy", crate::i18n::t("Sao chép ngày này")).clicked() {
                    ui.ctx().copy_text([solar_text(day), lunar_text(l), cc.clone(), tk_line.clone(), star_line.clone(), gio_line.clone()].join("\n"));
                    crate::kit::toast(ui.ctx(), crate::kit::Kind::Ok, crate::i18n::t("Đã sao chép ngày"));
                }
                if crate::kit::icon_btn(ui, p, "plus", crate::i18n::t("Tạo sự kiện cả ngày vào ngày này")).clicked() {
                    self.go_url = Some(all_day_event_url(day, "", &lunar_text(l)));
                }
                if crate::kit::icon_btn(ui, p, "external", crate::i18n::t("Mở ngày này trong Google Calendar (Enter)")).clicked() {
                    open = true;
                }
                // Keep this lunar day every year: the converter opens on it, with the name box.
                if !l.leap && crate::kit::icon_btn(ui, p, "bell", crate::i18n::t("Lưu ngày âm này để nhắc hằng năm (giỗ, sinh nhật âm lịch)")).clicked() {
                    self.conv.open = true;
                    self.conv.to_lunar = false;
                    self.conv.lunar = (l.day, l.month, l.year, false);
                    self.focus_name = true;
                    // A new date: not the saved one that was being changed, nor the name of one looked at.
                    self.stop_edit();
                    if self.dates.iter().any(|y| y.name == self.new_name) {
                        self.new_name.clear();
                    }
                }
            });
        });
        if !ui.is_sizing_pass() && std::mem::take(&mut self.show_day) {
            head.response.scroll_to_me(Some(egui::Align::Min));
        }
        // Its week, and how far it is from today ("Hôm nay" in the accent).
        let week = day.iso_week().week();
        let when = format!("{} · {}", crate::i18n::tf(format!("Tuần {week}")), relative_days((day - today).num_days()));
        ui.label(RichText::new(when).size(12.0).color(if day == today { p.accent } else { p.fg3 }));
        ui.label(RichText::new(lunar_text(l)).color(p.fg2));
        ui.label(RichText::new(&cc).size(12.0).color(p.fg3));
        ui.label(RichText::new(&tk_line).size(12.0).color(p.fg3));
        ui.label(RichText::new(&star_line).size(12.0).color(p.fg3));
        ui.label(RichText::new(&gio_line).size(12.0).color(p.fg3));
        for (k, name) in marks(day, l) {
            ui.label(RichText::new(crate::i18n::t(name)).size(12.0).color(match k {
                Mark::DayOff => sunday,
                Mark::Festival => festival,
                Mark::Moon => p.accent,
            }));
        }
        let mine_c = mine_color(p);
        for y in yearly_on(&self.dates, day, l) {
            ui.label(RichText::new(&y.name).size(12.0).color(mine_c));
        }
        ui.add_space(6.0);
        open.then(|| (day.year(), day.month(), day.day()))
    }

    /// The next holidays and saved dates, with a countdown. Returns one clicked, to show in the grid.
    fn upcoming_ui(&mut self, ui: &mut egui::Ui, p: &Palette, today: NaiveDate) -> Option<NaiveDate> {
        let (sunday, festival) = mark_colors(p);
        let mine_c = mine_color(p);
        // The next holidays and saved dates, from today: worked out once a day (a year of lunar
        // dates), the saved ones again when they change.
        if self.upcoming.as_ref().is_none_or(|(d, _)| *d != today) {
            self.upcoming = Some((today, upcoming(today, usize::MAX)));
        }
        self.fill_mine(today);
        let mut list: Vec<(NaiveDate, egui::Color32, String)> = self.upcoming.as_ref().map_or(Vec::new(), |(_, v)| v.iter().map(|(d, k, n)| (*d, if *k == Mark::DayOff { sunday } else { festival }, crate::i18n::t(n).to_string())).collect());
        if let Some((_, v)) = &self.mine {
            list.extend(v.iter().map(|(d, n)| (*d, mine_c, n.clone())));
        }
        // Soonest first; on one day, holidays first (the sort is stable).
        list.sort_by_key(|x| x.0);
        if list.is_empty() {
            return None;
        }
        // The next few, or the whole year (to plan days off), behind the arrow beside the title.
        let more = list.len() > UPCOMING_SHORT;
        if !self.whole_year {
            list.truncate(UPCOMING_SHORT);
        }
        list_head(ui, p, crate::i18n::t("Sắp tới"), |ui| {
            let (icon, tip) = if self.whole_year { ("chevron-up", crate::i18n::t("Thu gọn")) } else { ("chevron-down", crate::i18n::t("Xem cả năm tới")) };
            if more && crate::kit::icon_btn(ui, p, icon, tip).clicked() {
                self.whole_year = !self.whole_year;
            }
        });
        let mut jump = None;
        let font = egui::FontId::proportional(12.0);
        for (d, color, name) in list {
            let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 22.0), egui::Sense::click());
            if resp.hovered() {
                ui.painter().rect_filled(r.expand2(egui::vec2(4.0, 0.0)), 4.0, p.bg3);
            }
            ui.painter().circle_filled(egui::pos2(r.left() + 3.0, r.center().y), 3.0, color);
            let full = format!("{}/{} · {}", d.day(), d.month(), name);
            let right = countdown((d - today).num_days());
            let rw = ui.fonts_mut(|f| f.layout_no_wrap(right.clone(), font.clone(), p.fg3).size().x);
            let left = crate::kit::elide(ui, &full, r.width() - rw - 24.0, 12.0);
            let cut = left != full;
            let day = solar_text(d);
            ui.painter().text(egui::pos2(r.left() + 12.0, r.center().y), egui::Align2::LEFT_CENTER, left, font.clone(), p.fg);
            ui.painter().text(egui::pos2(r.right() - 4.0, r.center().y), egui::Align2::RIGHT_CENTER, right, font.clone(), p.fg3);
            // The weekday too: what a day off is worth depends on it.
            let tip = if cut { format!("{name}\n{day}\n{}", crate::i18n::t("Xem trong lịch")) } else { format!("{day}\n{}", crate::i18n::t("Xem trong lịch")) };
            crate::kit::focus_ring(ui, p, &resp, r, 4.0);
            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip).clicked() {
                jump = Some(d);
            }
        }
        jump
    }

    /// The popup's keys, while no text field or widget has the keyboard: arrows move the selected
    /// day, PgUp/PgDn the month (with Shift the year), Home goes to today, Enter picks the day.
    fn month_keys(&mut self, ui: &mut egui::Ui, today: NaiveDate) -> Option<(i32, u32, u32)> {
        let ctx = ui.ctx().clone();
        if ctx.text_edit_focused() || ctx.memory(|m| m.focused()).is_some() {
            return None;
        }
        use egui::{Key, Modifiers as M};
        #[derive(PartialEq)]
        enum Act {
            Step(Step),
            Home,
            Enter,
        }
        let act = ui.input_mut(|i| {
            let keys = [
                (M::NONE, Key::ArrowLeft, Act::Step(Step::Days(-1))),
                (M::NONE, Key::ArrowRight, Act::Step(Step::Days(1))),
                (M::NONE, Key::ArrowUp, Act::Step(Step::Days(-7))),
                (M::NONE, Key::ArrowDown, Act::Step(Step::Days(7))),
                (M::SHIFT, Key::PageUp, Act::Step(Step::Months(-12))),
                (M::SHIFT, Key::PageDown, Act::Step(Step::Months(12))),
                (M::NONE, Key::PageUp, Act::Step(Step::Months(-1))),
                (M::NONE, Key::PageDown, Act::Step(Step::Months(1))),
                (M::NONE, Key::Home, Act::Home),
                (M::NONE, Key::Enter, Act::Enter),
            ];
            keys.into_iter().find(|(m, k, _)| i.consume_key(*m, *k)).map(|(_, _, a)| a)
        })?;
        let shown = |d: &NaiveDate| (d.year(), d.month()) == self.month;
        // Where the keys start: the selected day if it is in the month shown, else today if it is,
        // else the month's first day.
        let base = self.sel.filter(shown).or_else(|| Some(today).filter(shown)).or_else(|| NaiveDate::from_ymd_opt(self.month.0, self.month.1, 1)).unwrap_or(today);
        let had = self.sel.is_some_and(|s| shown(&s));
        let next = match act {
            Act::Home => today,
            Act::Enter => return Some((base.year(), base.month(), base.day())),
            // The first arrow press only shows where the selection is.
            Act::Step(Step::Days(_)) if !had => base,
            Act::Step(s) => Some(step_date(base, s)).filter(|d| YEARS.contains(&d.year())).unwrap_or(base),
        };
        self.sel = Some(next);
        self.month = (next.year(), next.month());
        self.pick_year = None;
        None
    }

    /// The "đổi ngày" converter: solar to lunar or back, with the Can Chi and the holidays.
    fn conv_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        ui.add_space(4.0);
        let mut dir = self.conv.to_lunar;
        if crate::kit::seg(ui, p, &mut dir, &[(true, crate::i18n::t("Dương → Âm")), (false, crate::i18n::t("Âm → Dương"))]) {
            // The other side starts from this side's answer, when there is one.
            if dir {
                let (d, m, y, leap) = self.conv.lunar;
                if let Some(s) = lunar_to_solar(Lunar { day: d, month: m, year: y, leap }).filter(|s| CONV_SOLAR.contains(&s.year())) {
                    self.conv.solar = (s.year(), s.month(), s.day());
                }
            } else {
                let (y, m, d) = self.conv.solar;
                let l = NaiveDate::from_ymd_opt(y, m, d).map(|_| solar_to_lunar(d, m, y));
                if let Some(l) = l.filter(|l| CONV_LUNAR.contains(&l.year)) {
                    self.conv.lunar = (l.day, l.month, l.year, l.leap);
                }
            }
            self.conv.to_lunar = dir;
        }
        ui.add_space(4.0);
        let num = |ui: &mut egui::Ui, w: f32, v: &mut u32, max: u32, tip: &str| {
            ui.add_sized([w, 30.0], egui::DragValue::new(v).range(1..=max).speed(0.1)).on_hover_text(tip);
        };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let slash = |ui: &mut egui::Ui| ui.label(RichText::new("/").color(p.fg3));
            if self.conv.to_lunar {
                let (y, m, d) = &mut self.conv.solar;
                num(ui, 44.0, d, 31, crate::i18n::t("Ngày"));
                slash(ui);
                num(ui, 44.0, m, 12, crate::i18n::t("Tháng"));
                slash(ui);
                ui.add_sized([64.0, 30.0], egui::DragValue::new(y).range(CONV_SOLAR).speed(0.2)).on_hover_text(crate::i18n::t("Năm"));
            } else {
                let (d, m, y, leap) = &mut self.conv.lunar;
                num(ui, 44.0, d, 30, crate::i18n::t("Ngày âm"));
                slash(ui);
                num(ui, 44.0, m, 12, crate::i18n::t("Tháng âm"));
                slash(ui);
                ui.add_sized([64.0, 30.0], egui::DragValue::new(y).range(CONV_LUNAR).speed(0.2)).on_hover_text(crate::i18n::t("Năm âm lịch"));
                ui.checkbox(leap, crate::i18n::t("Nhuận"));
            }
        });
        // The answer: its text, the date it names, and why there is none.
        let (date, lunar, err) = if self.conv.to_lunar {
            let (y, m, d) = self.conv.solar;
            match NaiveDate::from_ymd_opt(y, m, d) {
                Some(s) => (Some(s), Some(solar_to_lunar(d, m, y)), None),
                None => (None, None, Some(crate::i18n::tf(format!("Tháng {m}/{y} không có ngày {d}.")))),
            }
        } else {
            let (d, m, y, leap) = self.conv.lunar;
            let l = Lunar { day: d, month: m, year: y, leap };
            match lunar_to_solar(l) {
                Some(s) => (Some(s), Some(l), None),
                None => {
                    // A leap flag on the right month fails only on the 30th of a 29-day month.
                    let why = if leap {
                        match leap_month_of(y) {
                            Some(n) if n == m => crate::i18n::tf(format!("Tháng {m} nhuận năm {y} chỉ có 29 ngày.")),
                            Some(n) => crate::i18n::tf(format!("Năm âm lịch {y} nhuận tháng {n}, không phải tháng {m}.")),
                            None => crate::i18n::tf(format!("Năm âm lịch {y} không có tháng nhuận.")),
                        }
                    } else {
                        crate::i18n::tf(format!("Tháng {m} âm lịch năm {y} chỉ có 29 ngày."))
                    };
                    (None, None, Some(why))
                }
            }
        };
        ui.add_space(2.0);
        match (date, lunar) {
            (Some(s), Some(l)) => {
                let main = if self.conv.to_lunar { lunar_text(l) } else { { let st = solar_text(s); crate::i18n::tf(format!("Dương lịch: {st}")) } };
                let sub = can_chi_text(s, l);
                ui.label(RichText::new(&main).font(egui::FontId::new(13.0, crate::theme::semibold())).color(p.fg));
                ui.label(RichText::new(&sub).size(12.0).color(p.fg2));
                let (sunday, festival) = mark_colors(p);
                for (k, name) in marks(s, l) {
                    ui.label(RichText::new(crate::i18n::t(name)).size(12.0).color(match k {
                        Mark::DayOff => sunday,
                        Mark::Festival => festival,
                        Mark::Moon => p.accent,
                    }));
                }
                ui.horizontal(|ui| {
                    // The grid shows only `YEARS` (lunar 11-12/2100 fall in 2101).
                    let shown = YEARS.contains(&s.year());
                    let r = ui.add_enabled(shown, |ui: &mut egui::Ui| crate::kit::btn(ui, p, "calendar", crate::i18n::t("Xem trong lịch")));
                    if r.on_disabled_hover_text(crate::i18n::t("Lịch chỉ hiện các năm 1900–2100")).clicked() {
                        self.month = (s.year(), s.month());
                        self.sel = Some(s);
                        self.pick_year = None;
                    }
                    if crate::kit::btn(ui, p, "copy", crate::i18n::t("Sao chép")).clicked() {
                        let text = format!("{}\n{}\n{}", solar_text(s), lunar_text(l), sub);
                        ui.ctx().copy_text(text);
                        crate::kit::toast(ui.ctx(), crate::kit::Kind::Ok, crate::i18n::t("Đã sao chép ngày"));
                    }
                });
            }
            _ => {
                let red = mark_colors(p).0;
                ui.label(RichText::new(err.unwrap_or_default()).size(12.0).color(red));
            }
        }
        if !self.conv.to_lunar {
            self.anniversaries_ui(ui, p);
        }
    }

    /// A yearly lunar date (giỗ, a lunar birthday) on the solar calendar of the next years, each
    /// with a button that starts it as an all-day event in Google Calendar (which repeats events
    /// only by solar dates).
    fn anniversaries_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let (ld, lm) = (self.conv.lunar.0, self.conv.lunar.1);
        let today = self.today().0;
        let list = next_anniversaries(ld, lm, today, 5);
        if list.is_empty() {
            return;
        }
        ui.add_space(6.0);
        let head_text = crate::i18n::tf(format!("Ngày {ld}/{lm} âm lịch các năm tới"));
        let head = list_head(ui, p, &head_text, |ui| {
            if crate::kit::icon_btn(ui, p, "copy", crate::i18n::t("Sao chép danh sách")).clicked() {
                // Headed by the lunar date, so the pasted list says what it lists.
                let rows = list.iter().map(|(y, d)| format!("{} · {}", can_chi(*y), solar_text(*d)));
                let text = std::iter::once(head_text.clone()).chain(rows).collect::<Vec<_>>().join("\n");
                ui.ctx().copy_text(text);
                crate::kit::toast(ui.ctx(), crate::kit::Kind::Ok, crate::i18n::t("Đã sao chép danh sách"));
            }
        });
        head.on_hover_text(crate::i18n::t("Cho ngày giỗ, sinh nhật âm lịch: tính theo tháng thường (không theo tháng nhuận); tháng thiếu không có ngày 30 thì lấy ngày 29."));
        // Events take the name in the box (a saved date's, or one being typed), else the date.
        let name = clip_name(&self.new_name);
        let title = if name.is_empty() { crate::i18n::tf(format!("Ngày {ld}/{lm} âm lịch")) } else { name };
        for (y, d) in list {
            ui.horizontal(|ui| {
                let text = format!("{} · {}", can_chi(y), solar_text(d));
                let fg = if d == today { p.accent } else { p.fg };
                let r = ui.label(RichText::new(text).size(12.0).color(fg));
                r.on_hover_text(countdown((d - today).num_days()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if crate::kit::icon_btn(ui, p, "plus", crate::i18n::t("Tạo sự kiện cả ngày trong Google Calendar")).clicked() {
                        let l = solar_to_lunar(d.day(), d.month(), d.year());
                        self.go_url = Some(all_day_event_url(d, &title, &lunar_text(l)));
                    }
                });
            });
        }
        // Keep this lunar date, by a name: it is then marked in the month and counted down.
        ui.add_space(4.0);
        let editing = self.editing.clone();
        if let Some(e) = &editing {
            let full = { let name = &e.name; crate::i18n::tf(format!("Đang sửa: {name}")) };
            let shown = crate::kit::elide(ui, &full, ui.available_width(), 12.0);
            let r = ui.label(RichText::new(&shown).size(12.0).color(mine_color(p)));
            if shown != full {
                r.on_hover_text(&full);
            }
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let label = if editing.is_some() { crate::i18n::t("Cập nhật") } else { crate::i18n::t("Lưu") };
            let bw = ui.fonts_mut(|f| f.layout_no_wrap(label.to_string(), egui::FontId::proportional(13.0), p.fg).size().x) + 46.0;
            let cancel_w = if editing.is_some() { 30.0 } else { 0.0 };
            let w = (ui.available_width() - bw - 6.0 - cancel_w).max(80.0);
            let r = ui.add(egui::TextEdit::singleline(&mut self.new_name).id(egui::Id::unique("calendar-date-name")).hint_text(crate::i18n::t("Tên, vd: Giỗ ông")).char_limit(NAME_MAX).desired_width(w).min_size(egui::vec2(0.0, 30.0)).align(egui::Align2::LEFT_CENTER).margin(egui::Margin::symmetric(8, 5)));
            // Not in the popup's first pass, laid out at another size: the box ended up cut off below.
            if !ui.is_sizing_pass() && std::mem::take(&mut self.focus_name) {
                r.request_focus();
                r.scroll_to_me(Some(egui::Align::Center));
            }
            let item = Yearly { name: clip_name(&self.new_name), day: ld, month: lm };
            let why = if item.name.is_empty() {
                Some(crate::i18n::t("Nhập tên trước"))
            } else if self.dates.contains(&item) {
                Some(crate::i18n::t("Đã lưu ngày này với tên này"))
            } else if editing.is_none() && self.dates.len() >= YEARLY_MAX {
                Some(crate::i18n::t("Đã đủ 100 ngày: xoá bớt để lưu thêm"))
            } else {
                None
            };
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let b = ui.add_enabled(why.is_none(), |ui: &mut egui::Ui| crate::kit::btn(ui, p, if editing.is_some() { "check" } else { "bell" }, label));
            let b = match why {
                Some(w) => b.on_disabled_hover_text(w),
                None => b.on_hover_text(crate::i18n::t("Nhắc ngày này hằng năm trong lịch âm")),
            };
            if why.is_none() && (b.clicked() || enter) {
                match &editing {
                    Some(old) => replace_yearly(&mut self.dates, old, item),
                    None => {
                        self.dates.push(item);
                        sort_yearly(&mut self.dates);
                    }
                }
                self.editing = None;
                self.new_name.clear();
                // Not after a failed write: "saved" would cover the error.
                if self.dates_changed(ui.ctx()) {
                    crate::kit::toast(ui.ctx(), crate::kit::Kind::Ok, crate::i18n::t("Đã lưu ngày âm lịch"));
                }
            }
            if editing.is_some() && crate::kit::icon_btn(ui, p, "x", crate::i18n::t("Thôi sửa")).clicked() {
                self.stop_edit();
            }
        });
    }

    /// The saved yearly lunar dates: a click loads one into the converter, the pencil changes it,
    /// delete takes two clicks. They scroll with the rest: a scroll area of their own cut the last
    /// one shown, inside another that scrolled too.
    fn saved_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        if self.dates.is_empty() {
            return;
        }
        ui.add_space(6.0);
        let n = self.dates.len();
        let mut export = false;
        list_head(ui, p, &crate::i18n::tf(format!("Ngày âm lịch đã lưu ({n})")), |ui| {
            let tip = crate::i18n::tf(format!("Xuất tệp .ics: các ngày này trong {ICS_YEARS} năm tới, để nhập vào Google Calendar (Cài đặt › Nhập)"));
            export = crate::kit::icon_btn(ui, p, "export", &tip).clicked();
        });
        if export {
            self.export_ics(ui.ctx());
        }
        let (mut load, mut edit, mut arm, mut remove) = (None, false, None, None);
        let font = egui::FontId::proportional(12.0);
        let color = mine_color(p);
        ui.vertical(|ui| {
            // The rows are as high as the armed delete button already.
            ui.spacing_mut().item_spacing.y = 0.0;
            for (i, y) in self.dates.iter().enumerate() {
                let armed = self.del_armed == Some(i);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let del_label = crate::i18n::t("Xoá?");
                    let del_w = if armed { ui.fonts_mut(|f| f.layout_no_wrap(del_label.to_string(), egui::FontId::new(13.0, crate::theme::semibold()), p.fg).size().x) + 48.0 } else { 24.0 + 4.0 + 24.0 };
                    let (r, resp) = ui.allocate_exact_size(egui::vec2((ui.available_width() - del_w - 4.0).max(40.0), 30.0), egui::Sense::click());
                    if resp.hovered() {
                        ui.painter().rect_filled(egui::Rect::from_min_max(egui::pos2(r.left() - 4.0, r.top()), r.max), 4.0, p.bg3);
                    }
                    ui.painter().circle_filled(egui::pos2(r.left() + 3.0, r.center().y), 3.0, color);
                    let (d, m) = (y.day, y.month);
                    // The date at the right, apart from the name: a long name cut it off.
                    let when = crate::i18n::tf(format!("{d}/{m} âm lịch"));
                    let ww = ui.fonts_mut(|f| f.layout_no_wrap(when.clone(), font.clone(), p.fg3).size().x);
                    let full = y.name.clone();
                    let shown = crate::kit::elide(ui, &full, r.width() - ww - 24.0, 12.0);
                    let tip = if shown != full { format!("{full}\n{}", crate::i18n::t("Bấm để xem các năm tới")) } else { crate::i18n::t("Bấm để xem các năm tới").to_string() };
                    ui.painter().text(egui::pos2(r.left() + 12.0, r.center().y), egui::Align2::LEFT_CENTER, shown, font.clone(), p.fg);
                    ui.painter().text(egui::pos2(r.right() - 4.0, r.center().y), egui::Align2::RIGHT_CENTER, when, font.clone(), p.fg3);
                    crate::kit::focus_ring(ui, p, &resp, r, 4.0);
                    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip).clicked() {
                        load = Some(i);
                    }
                    if armed {
                        if crate::kit::danger_btn(ui, p, "trash", del_label).on_hover_text(crate::i18n::t("Bấm lần nữa để xoá ngày này")).clicked() {
                            remove = Some(i);
                        }
                    } else {
                        if crate::kit::icon_btn(ui, p, "edit", crate::i18n::t("Sửa tên hoặc ngày")).clicked() {
                            load = Some(i);
                            edit = true;
                        }
                        if crate::kit::icon_btn(ui, p, "trash", crate::i18n::t("Xoá ngày này")).clicked() {
                            arm = Some(i);
                        }
                    }
                });
            }
        });
        if let Some(i) = arm {
            self.del_armed = Some(i);
        }
        if let Some(i) = load {
            self.load_saved(i, edit);
        }
        if let Some(i) = remove.filter(|i| *i < self.dates.len()) {
            let y = self.dates.remove(i);
            // Its change goes with it: saving would bring it back.
            if self.editing.as_ref() == Some(&y) {
                self.stop_edit();
            }
            if self.dates_changed(ui.ctx()) {
                crate::kit::toast(ui.ctx(), crate::kit::Kind::Info, crate::i18n::tf(format!("Đã xoá: {}", y.name)));
            }
        }
    }

    /// Puts saved date `i` in the converter, to look at or (`edit`) to change.
    fn load_saved(&mut self, i: usize, edit: bool) {
        if let Some(y) = self.dates.get(i).cloned() {
            // In the lunar year of its next day, so the answer is that day.
            let today = self.today().0;
            let year = next_anniversaries(y.day, y.month, today, 1).first().map_or(today.year(), |n| n.0);
            self.conv.open = true;
            self.conv.to_lunar = false;
            self.conv.lunar = (y.day, y.month, year, false);
            // The name box scrolls itself into view when it takes the keyboard.
            self.show_conv = !edit;
            self.focus_name = edit;
            self.new_name = y.name.clone();
            self.editing = edit.then_some(y);
            self.del_armed = None;
        }
    }

    /// Writes the saved dates of the next `ICS_YEARS` years to an .ics file the user picks:
    /// Google Calendar repeats events only by solar dates, so a lunar date is imported year by year.
    fn export_ics(&mut self, ctx: &egui::Context) {
        let today = self.today().0;
        let events: Vec<IcsEvent> = yearly_events(&self.dates, today, ICS_YEARS)
            .into_iter()
            .map(|(d, y)| IcsEvent { date: d, uid: ics_uid(d, y), summary: y.name.clone(), description: lunar_text(solar_to_lunar(d.day(), d.month(), d.year())) })
            .collect();
        if events.is_empty() {
            return;
        }
        let Some(path) = rfd::FileDialog::new().set_title(crate::i18n::t("Xuất ngày âm lịch")).set_file_name("ngay-am-lich.ics").add_filter("iCalendar", &["ics"]).save_file() else { return };
        let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
        match crate::theme::write_atomic(&path, &ics(&events, &stamp)) {
            Ok(()) => {
                let n = events.len();
                crate::kit::toast(ctx, crate::kit::Kind::Ok, crate::i18n::tf(format!("Đã xuất {n} sự kiện. Nhập tệp trong Google Calendar: Cài đặt › Nhập và xuất.")));
            }
            Err(e) => crate::kit::toast(ctx, crate::kit::Kind::Error, crate::i18n::tf(format!("Không ghi được tệp: {e}"))),
        }
    }

    fn build(&mut self, frame: &eframe::Frame, ctx: &egui::Context, rect: egui::Rect, phys: (i32, i32, u32, u32)) -> wry::Result<Rc<Live>> {
        let nav = Rc::new(Nav::default());
        nav.busy.set(true);
        nav.zoom.set(self.zoom);
        let (n1, c1) = (nav.clone(), ctx.clone());
        let (n2, c2) = (nav.clone(), ctx.clone());
        let view = WebViewBuilder::new_with_web_context(&mut self.web_ctx)
            .with_url(PAGES[self.page].1)
            .with_bounds(bounds(phys))
            // Hidden until its page has loaded: a new WebView2 is a white page meanwhile.
            .with_visible(false)
            // The keyboard stays with egui (app shortcuts); a click in the page moves it there.
            .with_focused(false)
            .with_on_page_load_handler(move |ev, url| {
                match ev {
                    PageLoadEvent::Started => n1.new_document(),
                    PageLoadEvent::Finished => {
                        n1.busy.set(false);
                        n1.done.set(n1.done.get() + 1);
                        *n1.url.borrow_mut() = url;
                    }
                }
                c1.request_repaint();
            })
            // Links that want a new window (Meet, Drive, attachments) go to the browser; without a
            // handler WebView2 would drop them.
            .with_new_window_req_handler(move |url, _| {
                if url.starts_with("https://") || url.starts_with("http://") {
                    n2.popups.borrow_mut().push(url);
                    c2.request_repaint();
                }
                NewWindowResponse::Deny
            })
            .build_as_child(frame)?;
        if (self.zoom - 1.0).abs() > 1e-3 {
            let _ = view.zoom(self.zoom);
        }
        #[cfg(windows)]
        win::attach(&view, &nav, ctx);
        self.nav = nav.clone();
        self.probed = 0;
        self.probe_at = None;
        self.probe.store(PENDING, Ordering::Relaxed);
        self.ready = false;
        let live = Rc::new(Live { view, nav, rect: Cell::new(rect), phys: Cell::new(phys), drawn: Cell::new(0), ready: Cell::new(false), shown: Cell::new(false), left: Cell::new(None), asleep: Cell::new(false), was: Cell::new((false, false)), follow: Cell::new(0) });
        LIVE.with(|l| *l.borrow_mut() = Rc::downgrade(&live));
        Ok(live)
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette, frame: &eframe::Frame) {
        let ctx = ui.ctx().clone();
        hook(&ctx);
        if let Some(l) = self.live.as_ref().filter(|l| l.asleep.replace(false)) {
            #[cfg(windows)]
            win::resume(&l.view);
            // Awake from here on: `tick` must not count from the old time again.
            l.left.set(None);
        }
        let mut go: Option<usize> = None;
        // R, F5 or Ctrl+R reload while egui has the keyboard (a click in the page takes it).
        let mut reload = !ctx.text_edit_focused() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::R) || i.consume_key(egui::Modifiers::NONE, egui::Key::F5) || i.consume_key(egui::Modifiers::NONE, egui::Key::R));
        let mut open = false;
        let busy = self.ready && self.live.is_some() && self.nav.busy.get() || self.demo("busy");
        let signin = self.ready && self.live.is_some() && self.nav.url.borrow().contains("accounts.google.com") || self.demo("signin");
        // The page is up (loaded, not an error page): its views may be switched.
        let demo_page = self.demo("page") || self.demo("signin");
        let up = self.ready && self.live.is_some() && self.error.is_none() && self.probe.load(Ordering::Relaxed) < FAILED || demo_page;
        let cal = self.page == 0 && (!self.shot || demo_page);
        // Google switches views in place (no page load), so the URL is read each pass.
        self.view = if cal && up { self.live.as_ref().and_then(|l| l.view.url().ok()).and_then(|u| view_of(&u)) } else { None };
        if demo_page {
            self.view = Some(View::Week);
        }
        // While egui has the keyboard: Google Calendar's own letters, by URL.
        let mut to: Option<String> = None;
        // L opens (or closes) the lunar month; while it is open its keys are its own.
        let lunar_open = egui::Popup::is_id_open(&ctx, lunar_popup_id());
        if !ctx.text_edit_focused() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::L)) {
            if lunar_open {
                egui::Popup::close_id(&ctx, lunar_popup_id());
            } else {
                let now = self.today().0;
                self.month = (now.year(), now.month());
                self.sel = Some(now);
                // A delete armed before the popup closed must not stay one click away.
                self.del_armed = None;
                self.stop_edit();
                self.pick_year = None;
                egui::Popup::open_id(&ctx, lunar_popup_id());
            }
        }
        if cal && self.live.is_some() && self.error.is_none() && !ctx.text_edit_focused() && !lunar_open {
            let cur = self.view;
            to = ctx.input_mut(|i| {
                use egui::{Key, Modifiers as M};
                let views = [(Key::D, View::Day), (Key::W, View::Week), (Key::M, View::Month), (Key::A, View::Agenda)];
                if let Some(&(_, v)) = views.iter().find(|(k, _)| i.consume_key(M::NONE, *k)) {
                    Some(view_url(v, None))
                } else if i.consume_key(M::NONE, Key::T) {
                    Some(cur.map_or(CAL.to_string(), |v| view_url(v, None)))
                } else if i.consume_key(M::NONE, Key::N) || i.consume_key(M::NONE, Key::C) {
                    Some(NEW_EVENT.to_string())
                } else {
                    None
                }
            });
            // "/" (Google's own search key) goes to the search box.
            if self.search_shown && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Slash)) {
                self.focus_search = true;
            }
        }
        // The page zoom, from Ctrl+= / Ctrl+- / Ctrl+0 or Ctrl+wheel: remembered.
        if self.live.is_some() {
            let z = sane_zoom(self.nav.zoom.get());
            if (z - self.zoom).abs() > 1e-3 {
                self.zoom = z;
                self.save();
            }
        }
        let today = self.today();
        let demo_open = !self.demo.is_empty() && !std::mem::replace(&mut self.demo_open, true);
        if demo_open && self.demo.iter().any(|s| matches!(s.as_str(), "lunar" | "months" | "conv" | "edit" | "year") || s.starts_with("day:")) {
            self.sel = self.demo.iter().find_map(|s| s.strip_prefix("day:")?.parse().ok());
            let at = self.sel.unwrap_or(today.0);
            self.month = (at.year(), at.month());
            self.pick_year = self.demo("months").then_some(at.year());
            if self.demo("conv") {
                let l = today.1;
                self.conv.open = true;
                self.conv.to_lunar = false;
                self.conv.lunar = (l.day, l.month, l.year, l.leap);
                self.show_conv = true;
            }
            self.whole_year = self.demo("year");
            if self.demo("edit") {
                self.load_saved(0, true);
            }
            egui::Popup::open_id(&ctx, lunar_popup_id());
        }
        // Repaint at midnight, for the new date.
        let secs = chrono::Local::now().time().num_seconds_from_midnight() as u64;
        ctx.request_repaint_after(Duration::from_secs(86_400u64.saturating_sub(secs).max(1)));
        let mut zoom_reset = false;
        let mut picked: Option<(i32, u32, u32)> = None;
        crate::kit::app_header(ui, p, "calendar", crate::i18n::t("Lịch"), egui::Color32::from_rgb(0x1e, 0x88, 0xe5), |ui| {
            // Narrow windows: icon-only buttons (with tooltips), then a shorter date, then no views.
            let w = ui.available_width();
            let (icons, short, views) = (w < 1300.0, w < 1000.0, w >= 850.0);
            {
                let mut page = self.page;
                let items: Vec<(usize, &str)> = PAGES.iter().enumerate().map(|(i, (l, _))| (i, *l)).collect();
                if crate::kit::seg(ui, p, &mut page, &items) {
                    go = Some(page);
                }
                if cal && up && !signin && views {
                    let mut v = self.view;
                    let items = [(Some(View::Day), crate::i18n::t("Theo ngày")), (Some(View::Week), crate::i18n::t("Theo tuần")), (Some(View::Month), crate::i18n::t("Theo tháng")), (Some(View::Agenda), crate::i18n::t("Lịch biểu"))];
                    if crate::kit::seg(ui, p, &mut v, &items) {
                        if let Some(v) = v {
                            to = Some(view_url(v, None));
                        }
                    }
                }
                picked = self.date_chip(ui, p, today, short);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let label = |s: &'static str| if icons { "" } else { crate::i18n::t(s) };
                    let ext = crate::kit::btn(ui, p, "external", label("Mở trong trình duyệt"));
                    if icons {
                        tip(&ext, crate::i18n::t("Mở trong trình duyệt"));
                    }
                    if ext.clicked() {
                        open = true;
                    }
                    let home = crate::kit::btn(ui, p, "home", label("Trang chủ"));
                    tip(&home, crate::i18n::t("Về trang đầu"));
                    if home.clicked() {
                        go = Some(self.page);
                    }
                    // Labelled like its neighbours, so its icon and height match theirs.
                    let r = crate::kit::btn(ui, p, "refresh", label("Làm mới"));
                    tip(&r, crate::i18n::t("Phím tắt: R hoặc F5"));
                    if r.clicked() {
                        reload = true;
                    }
                    let k = crate::kit::btn(ui, p, "keyboard", "");
                    let kid = ui.make_persistent_id("calendar-keys");
                    if demo_open && self.demo("keys") {
                        egui::Popup::open_id(ui.ctx(), kid);
                    }
                    if !egui::Popup::is_id_open(ui.ctx(), kid) {
                        tip(&k, crate::i18n::t("Phím tắt"));
                    }
                    egui::Popup::from_toggle_button_response(&k).id(kid).align(egui::RectAlign::BOTTOM_END).gap(4.0).frame(popup_frame(ui)).show(|ui| keys_ui(ui, p, cal));
                    if cal && !signin && (self.live.is_some() || demo_page) && self.error.is_none() {
                        let n = crate::kit::btn(ui, p, "plus", label("Sự kiện mới"));
                        tip(&n, &if icons { format!("{} (N)", crate::i18n::t("Sự kiện mới")) } else { crate::i18n::t("Phím tắt: N").to_string() });
                        if n.clicked() {
                            to = Some(NEW_EVENT.to_string());
                        }
                    }
                    if (self.zoom - 1.0).abs() > 1e-3 {
                        let z = crate::kit::btn(ui, p, "", &zoom_label(self.zoom));
                        tip(&z, crate::i18n::t("Thu phóng trang. Bấm hoặc Ctrl+0 để về 100%"));
                        if z.clicked() {
                            zoom_reset = true;
                        }
                    }
                    // Event search (Google Calendar's own search page), in what room is left.
                    let mut shown = false;
                    // 24 px of it stay free for the spinner, so the box does not move while pages load.
                    let w = (ui.available_width() - 8.0 - 24.0).min(220.0);
                    if cal && up && !signin && w >= 120.0 {
                        shown = true;
                        let r = ui.add(egui::TextEdit::singleline(&mut self.search).id(egui::Id::unique("calendar-search")).hint_text(crate::i18n::t("Tìm sự kiện…")).desired_width(w).min_size(egui::vec2(0.0, 30.0)).align(egui::Align2::LEFT_CENTER).margin(egui::Margin::symmetric(8, 5)));
                        if !r.has_focus() {
                            tip(&r, crate::i18n::t("Tìm trong Google Calendar: gõ rồi Enter. Phím tắt: /"));
                        }
                        if std::mem::take(&mut self.focus_search) {
                            r.request_focus();
                        }
                        // The page may hold the keyboard: typing must reach this box.
                        if r.gained_focus() || r.clicked() {
                            if let Some(l) = &self.live {
                                if l.nav.focused.replace(false) {
                                    let _ = l.view.focus_parent();
                                }
                            }
                        }
                        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            if let Some(u) = search_url(&self.search) {
                                to = Some(u);
                            }
                        }
                    }
                    self.search_shown = shown;
                    if !shown {
                        self.focus_search = false;
                    }
                    // Left of the whole group: between the buttons it kept an empty hole when idle.
                    if busy {
                        crate::kit::spinner(ui, 14.0, p.accent);
                    }
                    if signin {
                        ui.add_space(6.0);
                        ui.add(egui::Label::new(RichText::new(crate::i18n::t("Đăng nhập Google ở khung bên dưới; phiên được lưu riêng cho DevSuite.")).color(p.fg2)).truncate());
                    }
                });
            }
        });
        // Keep the header's bottom line clear of the webview.
        ui.add_space(1.0);
        if zoom_reset {
            if let Some(l) = &self.live {
                set_zoom(l, 1.0);
            } else {
                self.zoom = 1.0;
                self.save();
            }
        }
        if open {
            ctx.open_url(egui::OpenUrl::new_tab(self.browser_url()));
        }
        for u in self.nav.popups.take() {
            ctx.open_url(egui::OpenUrl::new_tab(u));
        }
        // A day picked in the lunar calendar opens in Google Calendar, in the view on screen.
        if let Some(d) = picked.filter(|_| self.error.is_some() && !self.shot) {
            // No page to show it in (WebView2 failed): the browser shows it instead of nothing.
            ctx.open_url(egui::OpenUrl::new_tab(view_url(View::Day, Some(d))));
        } else if let Some(d) = picked {
            to = Some(view_url(self.view.unwrap_or(View::Day), Some(d)));
            if self.page != 0 {
                self.page = 0;
                self.save();
            }
        }
        // A new event asked for in the lunar popup: in the page, or the browser when there is none.
        if let Some(u) = self.go_url.take() {
            if self.error.is_some() && !self.shot {
                ctx.open_url(egui::OpenUrl::new_tab(u));
            } else {
                to = Some(u);
                if self.page != 0 {
                    self.page = 0;
                    self.save();
                }
            }
        }
        if let Some(i) = go {
            if i != self.page {
                self.page = i;
                self.save();
            }
        }
        if go.is_some() || reload {
            if self.error.is_some() {
                self.error = None;
                self.armed = false;
            } else if self.live.is_some() {
                if go.is_some() {
                    self.navigate(PAGES[self.page].1);
                } else if !up {
                    self.restart(PAGES[self.page].1);
                } else if let Some(l) = &self.live {
                    self.nav.busy.set(l.view.reload().is_ok());
                }
            }
        } else if let Some(u) = to {
            self.navigate(&u);
        }

        let rect = ui.available_rect_before_wrap();
        let mut area = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::top_down(egui::Align::Min)));
        ui.allocate_rect(rect, egui::Sense::hover());
        let phys = phys_rect(rect, ctx.pixels_per_point());
        let name = format!("Google {}", PAGES[self.page].0);

        if self.shot && self.demo("error") {
            self.error = Some("WebView2: 0x80070002".into());
        } else if self.demo("loading") || self.demo("slow") {
            loading_ui(&mut area, p, &name, self.demo("slow"));
            return;
        } else if self.shot {
            crate::kit::empty_state(&mut area, p, "calendar", crate::i18n::t("Nội dung web không có trong ảnh chụp"), crate::i18n::t("Google Calendar, Tasks và Keep hiện trong một cửa sổ WebView2 riêng mà ảnh chụp thử nghiệm không chụp được."), |_| {});
            return;
        }
        if self.live.is_none() && self.error.is_none() {
            if !self.armed {
                // Paint the loading state first: the build below blocks for a moment.
                self.armed = true;
                self.opened = Instant::now();
                loading_ui(&mut area, p, &name, false);
                ctx.request_repaint();
                return;
            }
            match self.build(frame, &ctx, rect, phys) {
                Ok(l) => self.live = Some(l),
                Err(e) => self.error = Some(crate::i18n::tf(format!("Không khởi động được WebView2: {e}"))),
            }
        }
        if let Some(e) = self.error.clone() {
            let (mut retry, mut open) = (false, false);
            crate::kit::empty_state(&mut area, p, "alert", crate::i18n::t("Không hiện được trang web"), &e, |ui| {
                ui.label(RichText::new(crate::i18n::t("Cài Microsoft Edge WebView2 Runtime rồi bấm Thử lại, hoặc mở trong trình duyệt.")).color(p.fg2));
                ui.add_space(12.0);
                (retry, open) = actions(ui, p);
            });
            if retry {
                self.error = None;
                self.armed = false;
                ctx.request_repaint();
            }
            if open {
                ctx.open_url(egui::OpenUrl::new_tab(PAGES[self.page].1));
            }
            return;
        }
        let Some(live) = self.live.clone() else { return };

        // Check each finished load for WebView2's error page.
        let done = self.nav.done.get();
        if done != self.probed {
            self.probed = done;
            self.probe_at = Some(Instant::now());
            self.probe.store(PENDING, Ordering::Relaxed);
            let (flag, c) = (self.probe.clone(), ctx.clone());
            let sent = live.view.evaluate_script_with_callback(PROBE_JS, move |r| {
                let v = if !r.contains("chrome-error") { OK } else if r.contains("false") { OFFLINE } else { FAILED };
                flag.store(v, Ordering::Relaxed);
                c.request_repaint();
            });
            if sent.is_err() {
                self.probe.store(OK, Ordering::Relaxed);
            }
        }
        let probe = self.probe.load(Ordering::Relaxed);
        let failed = probe >= FAILED;
        if !self.ready {
            let checked = self.probe_at.is_some_and(|t| probe != PENDING || t.elapsed() >= PROBE_WAIT);
            if checked || self.opened.elapsed() >= REVEAL_AFTER {
                self.ready = true;
            } else if self.probe_at.is_some() {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }

        // The bounds are applied in `end_pass`, once this pass's toasts are known.
        live.rect.set(rect);
        live.drawn.set(ctx.cumulative_pass_nr());
        live.left.set(None);
        live.ready.set(self.ready && !failed);

        let (mut retry, mut open) = (false, false);
        if failed {
            let help = if probe == OFFLINE { crate::i18n::t("Không có kết nối mạng.") } else { crate::i18n::t("Không kết nối được tới Google. Kiểm tra mạng, proxy hoặc tường lửa.") };
            crate::kit::empty_state(&mut area, p, "alert", crate::i18n::tf(format!("Không tải được {name}")), help, |ui| (retry, open) = actions(ui, p));
        } else if !self.ready {
            (retry, open) = loading_ui(&mut area, p, &name, self.opened.elapsed() >= SLOW);
        }
        if retry {
            self.restart(PAGES[self.page].1);
        }
        if open {
            ctx.open_url(egui::OpenUrl::new_tab(self.browser_url()));
        }
    }
}

/// Registers the end-of-pass hook, once.
fn hook(ctx: &egui::Context) {
    static ON: AtomicBool = AtomicBool::new(false);
    if !ON.swap(true, Ordering::Relaxed) {
        ctx.on_begin_pass("calendar-keys", Arc::new(|ui: &mut egui::Ui| begin_pass(ui.ctx())));
        ctx.on_end_pass("calendar-webview", Arc::new(|ui: &mut egui::Ui| end_pass(ui.ctx())));
    }
}

/// Before the app reads its shortcuts: hands it the ones pressed in the page, as if pressed in
/// egui. While the tab is on screen and egui has the keyboard, Ctrl+= / Ctrl+- / Ctrl+0 zoom the
/// page instead of the app (so here Ctrl+0 is not the tenth tool).
fn begin_pass(ctx: &egui::Context) {
    if ctx.viewport_id() != egui::ViewportId::ROOT {
        return;
    }
    let keys = FORWARD.with(|f| f.take());
    if !keys.is_empty() {
        ctx.input_mut(|i| {
            for (key, modifiers) in keys {
                i.modifiers = i.modifiers | modifiers;
                i.events.push(egui::Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers });
            }
        });
    }
    let Some(live) = LIVE.with(|l| l.borrow().upgrade()) else { return };
    if live.drawn.get() + 1 != ctx.cumulative_pass_nr() || ctx.text_edit_focused() {
        return;
    }
    let ops = ctx.input_mut(|i| {
        let mut ops = Vec::new();
        i.events.retain(|e| {
            let egui::Event::Key { key, pressed: true, modifiers, .. } = e else { return true };
            if !modifiers.command || modifiers.alt {
                return true;
            }
            let op = match (key, modifiers.shift) {
                (egui::Key::Equals | egui::Key::Plus, _) => Zoom::In,
                (egui::Key::Minus, false) => Zoom::Out,
                (egui::Key::Num0, false) => Zoom::Reset,
                _ => return true,
            };
            ops.push(op);
            false
        });
        ops
    });
    for op in ops {
        set_zoom(&live, zoom_step(live.nav.zoom.get(), op));
    }
}

/// Sets the page zoom; `ui` saves it when it sees the change.
fn set_zoom(live: &Live, z: f64) {
    live.nav.zoom.set(z);
    let _ = live.view.zoom(z);
}

/// Hides the webview, handing the keyboard back to the app if the page had it (a hidden window
/// keeps the focus, and then no key would reach anything).
fn set_hidden(live: &Live) {
    let _ = live.view.set_visible(false);
    if live.nav.focused.replace(false) {
        let _ = live.view.focus_parent();
    }
}

/// Shows the webview only if the tab was drawn in this pass, its page is ready and no egui menu,
/// dialog or panel is over it. Hides it otherwise: a native child window covers whatever egui
/// draws there, even the lock screen, which does not draw the tools (nor call `hide`). Toasts
/// shorten it from below, or hide it when that would leave too little of the page.
fn end_pass(ctx: &egui::Context) {
    if ctx.viewport_id() != egui::ViewportId::ROOT {
        return;
    }
    let Some(live) = LIVE.with(|l| l.borrow().upgrade()) else { return };
    let drawn = live.drawn.get() == ctx.cumulative_pass_nr();
    if !drawn && live.left.get().is_none() {
        live.left.set(Some(Instant::now()));
    }
    let rect = live.rect.get();
    let covered = drawn && live.ready.get() && covered(ctx, rect);
    let toast = if drawn { crate::kit::toast_area(ctx) } else { None };
    let area = clip_for_toast(rect, toast);
    let show = drawn && live.ready.get() && !covered && area.is_some();
    if let Some(a) = area.filter(|_| drawn) {
        let phys = phys_rect(a, ctx.pixels_per_point());
        if live.phys.get() != phys {
            let _ = live.view.set_bounds(bounds(phys));
            live.phys.set(phys);
        }
    }
    if show != live.shown.get() {
        if show {
            let _ = live.view.set_visible(true);
        } else {
            set_hidden(&live);
        }
        live.shown.set(show);
    }
    // Shown again (full size) once the overlay or the toasts are gone. No polling while something
    // stays open (the notes panel can stay up for hours): a pass follows only a change, or input
    // while covered, since `covered` still sees last pass's layers for one pass after one closes.
    // Toasts repaint by themselves until they are gone.
    let state = (covered, toast.is_some());
    let input = covered && ctx.input(|i| !i.events.is_empty() || i.pointer.is_moving());
    let left = follow_ups(live.was.replace(state) != state, input, live.follow.get());
    live.follow.set(left.saturating_sub(1));
    if left > 0 {
        ctx.request_repaint_after(Duration::from_millis(100));
    }
}

/// The passes still to run after this one so the webview catches an overlay closing: two after a
/// change of the covered/toast state or input while covered (the pass that closes an overlay, then
/// the one where it has left last pass's layers too), else what was left.
fn follow_ups(changed: bool, input: bool, left: u8) -> u8 {
    if changed || input { 2 } else { left }
}

/// An egui menu, dialog, panel or window over `rect`, this pass or the last. Tooltips and
/// toasts do not count: hiding the page for each of them would flicker.
fn covered(ctx: &egui::Context, rect: egui::Rect) -> bool {
    let layers = ctx.memory(|m| m.areas().visible_layer_ids());
    layers.into_iter().any(|l| matches!(l.order, egui::Order::Middle | egui::Order::Foreground) && egui::AreaState::load(ctx, l.id).is_some_and(|s| s.rect().intersects(rect)))
}

/// The shortcuts popup: the keys egui takes while it has the keyboard, and those that work from
/// the page too. `cal`: the Calendar page, which has its own letters.
fn keys_ui(ui: &mut egui::Ui, p: &Palette, cal: bool) {
    ui.set_min_width(330.0);
    // The same first column in both lists, so their texts line up.
    let rows = |ui: &mut egui::Ui, id: &str, rows: &[(&str, &str)]| {
        egui::Grid::new(id).num_columns(2).min_col_width(168.0).spacing(egui::vec2(14.0, 6.0)).show(ui, |ui| {
            for (k, d) in rows {
                crate::kit::badge(ui, p, k);
                ui.label(RichText::new(*d).color(p.fg));
                ui.end_row();
            }
        });
    };
    let head = |ui: &mut egui::Ui, s: &str| {
        ui.label(RichText::new(s).font(egui::FontId::new(12.5, crate::theme::semibold())).color(p.fg));
        ui.add_space(2.0);
    };
    head(ui, crate::i18n::t("Khi DevSuite giữ bàn phím"));
    let mut own = vec![("R · F5", crate::i18n::t("Làm mới")), ("L", crate::i18n::t("Mở lịch âm")), ("← ↑ → ↓ · Enter", crate::i18n::t("Lịch âm: chọn ngày, mở ngày đó")), ("PgUp · PgDn · Home", crate::i18n::t("Lịch âm: đổi tháng (Shift: năm), về hôm nay"))];
    if cal {
        own.extend([("D · W · M · A", crate::i18n::t("Xem theo ngày, tuần, tháng, lịch biểu")), ("T", crate::i18n::t("Về hôm nay")), ("N · C", crate::i18n::t("Tạo sự kiện mới")), ("/", crate::i18n::t("Tìm sự kiện"))]);
    }
    rows(ui, "calendar-keys-own", &own);
    ui.add_space(8.0);
    head(ui, crate::i18n::t("Cả khi trang giữ bàn phím"));
    rows(ui, "calendar-keys-page", &[("Ctrl + = · − · 0", crate::i18n::t("Thu phóng trang")), ("Ctrl+1…9 · Ctrl+K · Ctrl+Tab · F1", crate::i18n::t("Phím tắt của ứng dụng"))]);
    ui.add_space(8.0);
    ui.label(RichText::new(crate::i18n::t("Bấm vào trang để gõ vào đó; khi ấy các phím tắt riêng của Google hoạt động.")).size(11.5).color(p.fg3));
}

/// The colours of days off (and Sundays) and of festivals, readable on the popup in both themes.
fn mark_colors(p: &Palette) -> (egui::Color32, egui::Color32) {
    let red = crate::theme::readable(egui::Color32::from_rgb(0xe5, 0x48, 0x4d), p.bg2, p.fg, 3.0);
    let amber = crate::theme::readable(egui::Color32::from_rgb(0xf5, 0x9e, 0x0b), p.bg2, p.fg, 3.0);
    (red, amber)
}

/// The colour of the user's saved dates, readable on the popup in both themes.
fn mine_color(p: &Palette) -> egui::Color32 {
    crate::theme::readable(egui::Color32::from_rgb(0x8b, 0x5c, 0xf6), p.bg2, p.fg, 3.0)
}

/// A part of the lunar popup that scrolls within the window: with the converter, the next years
/// and the saved dates open, the popup was taller than the screen and its end was cut off.
/// `min_scrolled_height` too: egui caps a popup at 400 px (`default_area_size`), which left this
/// part a slit three lines high on any screen.
fn popup_scroll(ui: &mut egui::Ui, id: &str, add: impl FnOnce(&mut egui::Ui)) {
    let room = (ui.ctx().content_rect().bottom() - ui.cursor().top() - 20.0).max(160.0);
    egui::ScrollArea::vertical().id_salt(id).max_height(room).min_scrolled_height(room).auto_shrink([false, true]).show(ui, |ui| {
        // Clear of the scroll bar, which floats over the content: it covered the row buttons.
        ui.set_max_width(POPUP_W);
        add(ui);
    });
}

/// A list's title in the popup, with its button at the right: as high as the month's title, so the
/// two columns start on one line.
fn list_head(ui: &mut egui::Ui, p: &Palette, text: &str, add: impl FnOnce(&mut egui::Ui)) -> egui::Response {
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 28.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_min_height(28.0);
        let r = ui.label(RichText::new(text).font(egui::FontId::new(12.5, crate::theme::semibold())).color(p.fg));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), add);
        r
    })
    .inner
}

/// How the lunar month is used, under it.
fn hint_ui(ui: &mut egui::Ui, p: &Palette) {
    ui.add_space(2.0);
    ui.label(RichText::new(crate::i18n::t("Bấm một ngày để xem, bấm lần nữa hoặc Enter để mở trong Google Calendar.")).size(11.5).color(p.fg3));
}

/// What the dots and colours of the lunar month mean (`mine`: the saved dates' colour, when
/// there are some; `leap`: a leap month is shown).
fn legend_ui(ui: &mut egui::Ui, p: &Palette, red: egui::Color32, amber: egui::Color32, mine: Option<egui::Color32>, leap: bool) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(12.0, 2.0);
        let font = egui::FontId::proportional(11.5);
        // Each entry is one widget, so a line breaks between entries, never inside one.
        let mut entry = |color: egui::Color32, mark: Option<&str>, text: &str| {
            let mg = mark.map(|m| ui.painter().layout_no_wrap(m.to_string(), font.clone(), color));
            let tg = ui.painter().layout_no_wrap(text.to_string(), font.clone(), p.fg2);
            let mw = mg.as_ref().map_or(7.0, |g| g.size().x) + 5.0;
            let (r, _) = ui.allocate_exact_size(egui::vec2(mw + tg.size().x, 18.0), egui::Sense::hover());
            match mg {
                Some(g) => {
                    let y = r.center().y - g.size().y / 2.0;
                    ui.painter().galley(egui::pos2(r.left(), y), g, color);
                }
                None => {
                    ui.painter().circle_filled(egui::pos2(r.left() + 3.5, r.center().y + 0.5), 3.0, color);
                }
            }
            let y = r.center().y - tg.size().y / 2.0;
            ui.painter().galley(egui::pos2(r.left() + mw, y), tg, p.fg2);
        };
        entry(red, None, crate::i18n::t("Nghỉ lễ"));
        entry(amber, None, crate::i18n::t("Lễ hội, kỷ niệm"));
        if let Some(c) = mine {
            entry(c, None, crate::i18n::t("Ngày đã lưu"));
        }
        entry(p.accent, Some("1 · 15"), crate::i18n::t("Mùng 1, Rằm"));
        if leap {
            entry(p.fg2, Some("N"), crate::i18n::t("Tháng nhuận"));
        }
    });
}

/// The frame of the header's popups: egui's, with room around the content (a menu's 4 px put
/// text against the border).
fn popup_frame(ui: &egui::Ui) -> egui::Frame {
    egui::Frame::popup(ui.style()).inner_margin(10)
}

/// A tooltip beside the button: one below it would fall under the webview.
fn tip(resp: &egui::Response, text: &str) {
    let mut t = egui::Tooltip::for_enabled(resp);
    t.popup = t.popup.align(egui::RectAlign::LEFT);
    let _ = t.show(|ui| ui.label(text));
}

/// The loading state; past `SLOW` it offers Retry and the browser too. Returns (retry, open).
fn loading_ui(ui: &mut egui::Ui, p: &Palette, name: &str, slow: bool) -> (bool, bool) {
    crate::kit::loading(ui, p, &crate::i18n::tf(format!("Đang mở {name}…")));
    if !slow {
        return (false, false);
    }
    ui.add_space(14.0);
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(crate::i18n::t("Trang tải lâu hơn bình thường. Kiểm tra mạng, hoặc mở trong trình duyệt.")).color(p.fg2));
        ui.add_space(10.0);
        actions(ui, p)
    })
    .inner
}

/// The popup's title as a button: its text and a small chevron, `open` while the months show.
fn title_btn(ui: &mut egui::Ui, p: &Palette, text: &str, open: bool) -> egui::Response {
    let font = egui::FontId::new(14.0, crate::theme::semibold());
    let tw = ui.fonts_mut(|f| f.layout_no_wrap(text.to_string(), font.clone(), p.fg).size().x);
    let (r, resp) = ui.allocate_exact_size(egui::vec2(tw + 30.0, 26.0), egui::Sense::click());
    if resp.hovered() || open {
        ui.painter().rect_filled(r, 6.0, p.bg3);
    }
    ui.painter().text(egui::pos2(r.left() + 7.0, r.center().y), egui::Align2::LEFT_CENTER, text, font, p.fg);
    let c = egui::Rect::from_center_size(egui::pos2(r.right() - 12.0, r.center().y), egui::Vec2::splat(12.0));
    crate::icons::paint(ui, c, if open { "chevron-up" } else { "chevron-down" }, 12.0, p.fg2);
    crate::kit::focus_ring(ui, p, &resp, r, 6.0);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The twelve months of `y` in the lunar popup, each with the lunar months it spans. `cur` is the
/// month the popup shows, `now` today's; `leap` is set when one spans a leap month. Returns the
/// month clicked.
fn months_ui(ui: &mut egui::Ui, p: &Palette, y: i32, width: f32, cur: (i32, u32), now: (i32, u32), leap: &mut bool) -> Option<u32> {
    let gap = 4.0;
    let cell = egui::vec2((width - gap * 2.0) / 3.0, 51.0);
    ui.spacing_mut().item_spacing.y = gap;
    let mut picked = None;
    for row in 0..4u32 {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for m in row * 3 + 1..=row * 3 + 3 {
                let (r, resp) = ui.allocate_exact_size(cell, egui::Sense::click());
                if (y, m) == now {
                    ui.painter().rect(r, 6.0, crate::kit::accent_bg(p), egui::Stroke::new(1.0, p.accent), egui::StrokeKind::Inside);
                } else if resp.hovered() || (y, m) == cur {
                    ui.painter().rect_filled(r, 6.0, p.bg3);
                }
                crate::kit::focus_ring(ui, p, &resp, r, 6.0);
                let fg = if (y, m) == now { p.accent } else { p.fg };
                ui.painter().text(egui::pos2(r.center().x, r.top() + 18.0), egui::Align2::CENTER_CENTER, month_name(m, crate::i18n::english()), egui::FontId::proportional(13.5), fg);
                let lm = months_span(y, m);
                *leap |= lm.contains('N');
                ui.painter().text(egui::pos2(r.center().x, r.bottom() - 14.0), egui::Align2::CENTER_CENTER, crate::i18n::tf(format!("ÂL {lm}")), egui::FontId::proportional(11.0), p.fg3);
                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    picked = Some(m);
                }
            }
        });
    }
    picked
}

/// Retry and "Open in browser", centred. Returns (retry, open).
fn actions(ui: &mut egui::Ui, p: &Palette) -> (bool, bool) {
    let (retry, open) = (crate::i18n::t("Thử lại"), crate::i18n::t("Mở trong trình duyệt"));
    let font = egui::FontId::proportional(13.0);
    // kit::btn is its text plus 46 px (icon, gap, padding).
    let w: f32 = [retry, open].iter().map(|s| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), font.clone(), p.fg).size().x) + 46.0).sum::<f32>() + 8.0;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.add_space(((ui.available_width() - w) / 2.0).max(0.0));
        let r = crate::kit::btn(ui, p, "refresh", retry).clicked();
        let o = crate::kit::btn(ui, p, "external", open).clicked();
        (r, o)
    })
    .inner
}

/// `rect` in physical pixels of the window's client area. The edges are rounded, not the size,
/// so the webview meets the toolbar without a gap at any scale; recomputed every frame, so a
/// move to a monitor with another DPI or a zoom change also moves the webview.
fn phys_rect(rect: egui::Rect, ppp: f32) -> (i32, i32, u32, u32) {
    let (x0, y0) = ((rect.min.x * ppp).round() as i32, (rect.min.y * ppp).round() as i32);
    let (x1, y1) = ((rect.max.x * ppp).round() as i32, (rect.max.y * ppp).round() as i32);
    (x0, y0, (x1 - x0).max(0) as u32, (y1 - y0).max(0) as u32)
}

fn bounds((x, y, w, h): (i32, i32, u32, u32)) -> Rect {
    Rect { position: dpi::Position::Physical(dpi::PhysicalPosition::new(x, y)), size: dpi::Size::Physical(dpi::PhysicalSize::new(w, h)) }
}

/// WebView2 events wry does not expose: keys the page gives back, zoom and focus changes. All
/// of them run on this (the UI) thread, from the message loop.
#[cfg(windows)]
mod win {
    use super::{shortcut_for, zoom_step, Nav, Shortcut, FORWARD};
    use eframe::egui;
    use std::rc::Rc;
    use webview2_com::Microsoft::Web::WebView2::Win32::{ICoreWebView2_3, COREWEBVIEW2_KEY_EVENT_KIND, COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN, COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN, COREWEBVIEW2_PHYSICAL_KEY_STATUS};
    use webview2_com::{AcceleratorKeyPressedEventHandler, FocusChangedEventHandler, TrySuspendCompletedHandler, ZoomFactorChangedEventHandler};
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_MENU, VK_SHIFT};
    use windows_core::Interface;
    use wry::WebViewExtWindows;

    fn down(vk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY) -> bool {
        // SAFETY: reads this thread's keyboard state, which WebView2 keeps in step for this event.
        unsafe { GetKeyState(vk.0 as i32) < 0 }
    }

    fn core3(view: &wry::WebView) -> Option<ICoreWebView2_3> {
        // SAFETY: a COM call on the controller wry created, on its own thread.
        unsafe { view.controller().CoreWebView2() }.ok()?.cast().ok()
    }

    /// Stops the hidden page's scripts and timers; the page stays as it is. WebView2 may refuse
    /// (a download is running, say): then it just stays hidden.
    pub(super) fn suspend(view: &wry::WebView) {
        if let Some(core) = core3(view) {
            let done = TrySuspendCompletedHandler::create(Box::new(|_, _| Ok(())));
            // SAFETY: as in `core3`; WebView2 holds the handler until it is called.
            let _ = unsafe { core.TrySuspend(&done) };
        }
    }

    /// Wakes a suspended page; nothing happens to one that is awake.
    pub(super) fn resume(view: &wry::WebView) {
        if let Some(core) = core3(view) {
            // SAFETY: as in `core3`.
            let _ = unsafe { core.Resume() };
        }
    }

    pub(super) fn attach(view: &wry::WebView, nav: &Rc<Nav>, ctx: &egui::Context) {
        let controller = view.controller();
        let mut token = 0i64;
        let (n, c) = (nav.clone(), ctx.clone());
        let keys = AcceleratorKeyPressedEventHandler::create(Box::new(move |controller, args| {
            let Some(args) = args else { return Ok(()) };
            let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
            let mut vk = 0u32;
            let mut status = COREWEBVIEW2_PHYSICAL_KEY_STATUS::default();
            // SAFETY: out-pointers to locals, on the thread that owns the webview.
            unsafe {
                args.KeyEventKind(&mut kind)?;
                if kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN && kind != COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN {
                    return Ok(());
                }
                args.VirtualKey(&mut vk)?;
                args.PhysicalKeyStatus(&mut status)?;
            }
            let Some(s) = shortcut_for(vk, down(VK_CONTROL), down(VK_SHIFT), down(VK_MENU)) else { return Ok(()) };
            // SAFETY: as above.
            unsafe { args.SetHandled(true)? };
            match s {
                // A held key repeats: the app takes one press.
                Shortcut::App(key, mods) => {
                    if !status.WasKeyDown.as_bool() {
                        FORWARD.with(|f| f.borrow_mut().push((key, mods)));
                    }
                }
                Shortcut::Zoom(z) => {
                    let next = zoom_step(n.zoom.get(), z);
                    n.zoom.set(next);
                    if let Some(controller) = controller {
                        // SAFETY: the controller this event came from.
                        unsafe { controller.SetZoomFactor(next)? };
                    }
                }
            }
            c.request_repaint();
            Ok(())
        }));
        let (n, c) = (nav.clone(), ctx.clone());
        let zoom = ZoomFactorChangedEventHandler::create(Box::new(move |controller, _| {
            let mut z = 1.0f64;
            if let Some(controller) = controller {
                // SAFETY: out-pointer to a local.
                if unsafe { controller.ZoomFactor(&mut z) }.is_ok() {
                    n.zoom.set(z);
                    c.request_repaint();
                }
            }
            Ok(())
        }));
        let n = nav.clone();
        let got = FocusChangedEventHandler::create(Box::new(move |_, _| {
            n.got_focus();
            Ok(())
        }));
        let n = nav.clone();
        let lost = FocusChangedEventHandler::create(Box::new(move |_, _| {
            n.focused.set(false);
            Ok(())
        }));
        // SAFETY: COM calls on the controller wry created, on its own thread. The handlers live as
        // long as the controller (it holds them); failures only lose the feature.
        unsafe {
            let _ = controller.add_AcceleratorKeyPressed(&keys, &mut token);
            let _ = controller.add_ZoomFactorChanged(&zoom, &mut token);
            let _ = controller.add_GotFocus(&got, &mut token);
            let _ = controller.add_LostFocus(&lost, &mut token);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Key;

    const CTRL: (bool, bool, bool) = (true, false, false);

    fn sc(vk: u32, (c, s, a): (bool, bool, bool)) -> Option<Shortcut> {
        shortcut_for(vk, c, s, a)
    }

    #[test]
    fn a_page_that_was_typed_in_is_never_freed() {
        let long = FREE_AFTER * 100;
        assert_eq!(idle(Duration::ZERO, false), Idle::Wait(FREE_AFTER));
        assert_eq!(idle(FREE_AFTER - Duration::from_secs(1), true), Idle::Wait(Duration::from_secs(1)));
        assert_eq!((idle(FREE_AFTER, false), idle(long, false)), (Idle::Free, Idle::Free));
        assert_eq!((idle(FREE_AFTER, true), idle(long, true)), (Idle::Suspend, Idle::Suspend));

        let nav = Nav::default();
        nav.new_document();
        assert!(!nav.used.get(), "only looked at");
        // Typed in, then the tab is left: the keyboard goes, the text stays.
        nav.got_focus();
        nav.focused.set(false);
        assert!(nav.used.get());
        // Loaded again: nothing typed is left.
        nav.new_document();
        assert!(!nav.used.get());
        // A link clicked in the page: the new page has the keyboard from the start.
        nav.got_focus();
        nav.new_document();
        assert!(nav.used.get());
    }

    #[test]
    fn tools_palette_and_tabs_go_to_the_app() {
        let ctrl = mods(true, false, false);
        assert_eq!(sc(0x31, CTRL), Some(Shortcut::App(Key::Num1, ctrl)));
        assert_eq!(sc(0x35, CTRL), Some(Shortcut::App(Key::Num5, ctrl)));
        assert_eq!(sc(0x39, CTRL), Some(Shortcut::App(Key::Num9, ctrl)));
        assert_eq!(sc(VK_K, CTRL), Some(Shortcut::App(Key::K, ctrl)));
        assert_eq!(sc(VK_TAB, CTRL), Some(Shortcut::App(Key::Tab, ctrl)));
        assert_eq!(sc(VK_TAB, (true, true, false)), Some(Shortcut::App(Key::Tab, mods(true, true, false))));
        assert_eq!(sc(VK_F1, (false, false, false)), Some(Shortcut::App(Key::F1, egui::Modifiers::NONE)));
        assert_eq!(sc(VK_N, (true, true, false)), Some(Shortcut::App(Key::N, mods(true, true, false))));
        assert_eq!(sc(VK_OEM_2, (true, true, false)), Some(Shortcut::App(Key::Slash, mods(true, true, false))));
        assert_eq!(sc(VK_L, (true, false, true)), Some(Shortcut::App(Key::L, mods(true, false, true))));
    }

    #[test]
    fn forwarded_keys_match_the_apps_checks() {
        // main.rs: consume_key(CTRL, …) / consume_key(CTRL | ALT, L) / i.modifiers.ctrl.
        let Some(Shortcut::App(_, m)) = sc(VK_K, CTRL) else { panic!() };
        assert!(m.ctrl && m.command && m.matches_logically(egui::Modifiers::CTRL));
        let Some(Shortcut::App(_, m)) = sc(VK_L, (true, false, true)) else { panic!() };
        assert!(m.matches_logically(egui::Modifiers::CTRL | egui::Modifiers::ALT));
    }

    #[test]
    fn zoom_keys() {
        for vk in [VK_OEM_PLUS, VK_ADD] {
            assert_eq!(sc(vk, CTRL), Some(Shortcut::Zoom(Zoom::In)));
        }
        assert_eq!(sc(VK_OEM_PLUS, (true, true, false)), Some(Shortcut::Zoom(Zoom::In)));
        for vk in [VK_OEM_MINUS, VK_SUBTRACT] {
            assert_eq!(sc(vk, CTRL), Some(Shortcut::Zoom(Zoom::Out)));
        }
        for vk in [VK_0, VK_NUMPAD0] {
            assert_eq!(sc(vk, CTRL), Some(Shortcut::Zoom(Zoom::Reset)));
        }
    }

    #[test]
    fn other_keys_stay_with_the_page() {
        // Plain typing, the page's own Ctrl shortcuts, AltGr characters, F-keys but F1.
        assert_eq!(sc(VK_K, (false, false, false)), None);
        assert_eq!(sc(0x31, (false, false, false)), None);
        assert_eq!(sc(0x43, CTRL), None); // Ctrl+C
        assert_eq!(sc(0x56, CTRL), None); // Ctrl+V
        assert_eq!(sc(0x5A, CTRL), None); // Ctrl+Z
        assert_eq!(sc(0x46, CTRL), None); // Ctrl+F
        assert_eq!(sc(0x31, (true, true, false)), None); // Ctrl+Shift+1
        assert_eq!(sc(VK_K, (true, true, false)), None);
        assert_eq!(sc(0x45, (true, false, true)), None); // AltGr+E (€)
        assert_eq!(sc(VK_L, (true, true, true)), None);
        assert_eq!(sc(VK_F1, (true, false, false)), None);
        assert_eq!(sc(VK_F1, (false, true, false)), None);
        assert_eq!(sc(0x74, (false, false, false)), None); // F5: the page reloads itself
        assert_eq!(sc(VK_TAB, (false, false, false)), None);
        assert_eq!(sc(VK_TAB, (false, true, false)), None);
        assert_eq!(sc(VK_OEM_MINUS, (true, true, false)), None);
        assert_eq!(sc(VK_0, (true, true, false)), None);
    }

    #[test]
    fn zoom_steps() {
        assert_eq!(zoom_step(1.0, Zoom::In), 1.1);
        assert_eq!(zoom_step(1.0, Zoom::Out), 0.9);
        assert_eq!(zoom_step(1.73, Zoom::Reset), 1.0);
        // Off the steps (Ctrl+wheel): to the next step each way.
        assert_eq!(zoom_step(1.04, Zoom::In), 1.1);
        assert_eq!(zoom_step(1.04, Zoom::Out), 1.0);
        assert_eq!(zoom_step(0.6666, Zoom::In), 0.75);
        // Ends stay put.
        assert_eq!(zoom_step(3.0, Zoom::In), 3.0);
        assert_eq!(zoom_step(0.25, Zoom::Out), 0.25);
        let mut z = 1.0;
        for _ in 0..30 {
            z = zoom_step(z, Zoom::In);
        }
        assert_eq!(z, 3.0);
    }

    #[test]
    fn saved_zoom() {
        assert_eq!(sane_zoom(1.25), 1.25);
        assert_eq!(sane_zoom(9.0), 3.0);
        assert_eq!(sane_zoom(0.0), 0.25);
        assert_eq!(sane_zoom(f64::NAN), 1.0);
        let s: Saved = serde_json::from_str(r#"{"page":"Tasks"}"#).unwrap();
        assert_eq!((s.page.as_str(), s.zoom), ("Tasks", 1.0));
        let s: Saved = serde_json::from_str(r#"{"page":"Keep","zoom":1.5}"#).unwrap();
        assert_eq!(s.zoom, 1.5);
        assert_eq!(zoom_label(1.1), "110%");
        assert_eq!(zoom_label(0.67), "67%");
    }

    #[test]
    fn toasts_shorten_or_hide_the_page() {
        let page = egui::Rect::from_min_max(egui::pos2(60.0, 50.0), egui::pos2(1200.0, 850.0));
        assert_eq!(clip_for_toast(page, None), Some(page));
        // Elsewhere (another monitor area, or above the page): untouched.
        let away = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(40.0, 40.0));
        assert_eq!(clip_for_toast(page, Some(away)), Some(page));
        // One toast at the bottom right: the page ends 8 pt above it.
        let low = egui::Rect::from_min_max(egui::pos2(780.0, 780.0), egui::pos2(1184.0, 830.0));
        assert_eq!(clip_for_toast(page, Some(low)), Some(egui::Rect::from_min_max(page.min, egui::pos2(1200.0, 772.0))));
        // A stack reaching past the middle: hidden.
        let tall = egui::Rect::from_min_max(egui::pos2(780.0, 300.0), egui::pos2(1184.0, 830.0));
        assert_eq!(clip_for_toast(page, Some(tall)), None);
    }

    fn lunar(d: u32, m: u32, y: i32) -> (u32, u32, i32, bool) {
        let l = solar_to_lunar(d, m, y);
        (l.day, l.month, l.year, l.leap)
    }

    #[test]
    fn lunar_new_years() {
        // Tết Nguyên Đán.
        assert_eq!(lunar(22, 1, 2023), (1, 1, 2023, false));
        assert_eq!(lunar(10, 2, 2024), (1, 1, 2024, false));
        assert_eq!(lunar(29, 1, 2025), (1, 1, 2025, false));
        assert_eq!(lunar(17, 2, 2026), (1, 1, 2026, false));
        // The eve belongs to the year before.
        assert_eq!(lunar(16, 2, 2026), (29, 12, 2025, false));
        // Early January is still in month 11 of the year before.
        assert_eq!(lunar(1, 1, 2026), (13, 11, 2025, false));
    }

    #[test]
    fn lunar_new_years_2020_2030() {
        // Tết in Vietnam. In 2030 it is a day before China's (3 February): the new moon falls at
        // 23:07 in Hanoi, past midnight in Beijing.
        for (y, m, d) in [(2020, 1, 25), (2021, 2, 12), (2022, 2, 1), (2023, 1, 22), (2024, 2, 10), (2025, 1, 29), (2026, 2, 17), (2027, 2, 6), (2028, 1, 26), (2029, 2, 13), (2030, 2, 2)] {
            assert_eq!(lunar(d, m, y), (1, 1, y, false), "{y}");
            assert_eq!(lunar_to_solar(lun(1, 1, y, false)), Some(ymd(y, m, d)));
        }
        // The only leap months of those years.
        let leaps: Vec<(i32, u32)> = (2020..=2030).filter_map(|y| leap_month_of(y).map(|m| (y, m))).collect();
        assert_eq!(leaps, [(2020, 4), (2023, 2), (2025, 6), (2028, 5)]);
    }

    #[test]
    fn leap_months_are_marked() {
        // Lunar 6 of 2025 repeats from 25 July to 22 August.
        assert_eq!(month_mark(solar_to_lunar(24, 7, 2025)), "6");
        assert_eq!(month_mark(solar_to_lunar(25, 7, 2025)), "6N");
        assert_eq!(months_span(2025, 7), "6–6N");
        assert_eq!(months_span(2025, 8), "6N–7");
        assert_eq!(months_span(2026, 12), "10–11");
    }

    #[test]
    fn day_stars() {
        let star = |y, m, d| {
            let l = solar_to_lunar(d, m, y);
            day_star(jd_from_date(d as i32, m as i32, y), l.month)
        };
        // 10/2/2024 is a Thìn day of month 1 (Kim Quỹ), 18/2/2024 a Tý day (Thanh Long).
        assert_eq!(star(2024, 2, 10), ("Kim Quỹ", true));
        assert_eq!(star(2024, 2, 18), ("Thanh Long", true));
        // Any twelve days in a row have six good ones.
        for m in 1..=12 {
            assert_eq!((0..12).filter(|j| day_star(2_460_000 + j, m).1).count(), 6);
        }
    }

    #[test]
    fn converter_years_hold_its_answers() {
        // Every day of the popup's years has its lunar year in the converter's range, and back.
        assert!(CONV_LUNAR.contains(&solar_to_lunar(1, 1, 1900).year));
        assert!(CONV_LUNAR.contains(&solar_to_lunar(31, 12, 2100).year));
        let last = lunar_to_solar(lun(29, 12, 2100, false)).unwrap();
        assert!(last.year() == 2101 && CONV_SOLAR.contains(&last.year()));
    }

    #[test]
    fn saved_date_is_replaced() {
        let mut v = vec![yd("Giỗ bà", 10, 3), yd("Giỗ ông", 5, 5)];
        replace_yearly(&mut v, &yd("Giỗ bà", 10, 3), yd("Giỗ bà ngoại", 12, 8));
        assert_eq!(v, [yd("Giỗ ông", 5, 5), yd("Giỗ bà ngoại", 12, 8)]);
        // Already gone: kept as a new one.
        replace_yearly(&mut v, &yd("x", 1, 1), yd("y", 1, 1));
        assert_eq!(v.len(), 3);
        assert_eq!(v[0], yd("y", 1, 1));
    }

    #[test]
    fn lunar_leap_months() {
        // 2023 repeats month 2, 2025 repeats month 6.
        assert_eq!(lunar(21, 3, 2023), (30, 2, 2023, false));
        assert_eq!(lunar(22, 3, 2023), (1, 2, 2023, true));
        assert_eq!(lunar(21, 4, 2023), (2, 3, 2023, false));
        assert_eq!(lunar(25, 7, 2025), (1, 6, 2025, true));
        assert_eq!(lunar(23, 8, 2025), (1, 7, 2025, false));
    }

    #[test]
    fn lunar_days_run_on() {
        // Every day of 2026 is the day before's next lunar day, or the 1st of a new month.
        let mut d = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
        let mut prev = solar_to_lunar(d.day(), d.month(), d.year());
        while d.year() == 2026 {
            d = d.succ_opt().unwrap();
            let l = solar_to_lunar(d.day(), d.month(), d.year());
            assert!(l.day == prev.day + 1 || (l.day == 1 && (prev.day == 29 || prev.day == 30)), "{d}: {prev:?} -> {l:?}");
            prev = l;
        }
    }

    #[test]
    fn year_names() {
        assert_eq!(can_chi(2026), "Bính Ngọ");
        assert_eq!(can_chi(2025), "Ất Tỵ");
        assert_eq!(can_chi(2024), "Giáp Thìn");
        assert_eq!(can_chi(1984), "Giáp Tý");
    }

    #[test]
    fn months() {
        assert_eq!(shift_month((2026, 12), 1), (2027, 1));
        assert_eq!(shift_month((2026, 1), -1), (2025, 12));
        assert_eq!(shift_month((2026, 5), -17), (2024, 12));
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2026, 2), 28);
        assert_eq!(days_in_month(2026, 12), 31);
        // December 2026 starts on a Tuesday: one blank, 31 days, padded to 5 weeks.
        let c = month_cells(2026, 12);
        assert_eq!(c.len(), 35);
        assert_eq!((c[0], c[1], c[31], c[32]), (None, Some(1), Some(31), None));
        // February 2021 starts on a Monday and fills exactly 4 weeks.
        assert_eq!(month_cells(2021, 2).len(), 28);
    }

    #[test]
    fn calendar_views() {
        assert_eq!(view_of("https://calendar.google.com/calendar/u/0/r/week/2026/12/13"), Some(View::Week));
        assert_eq!(view_of("https://calendar.google.com/calendar/u/0/r/month"), Some(View::Month));
        assert_eq!(view_of("https://calendar.google.com/calendar/u/0/r/day?pli=1"), Some(View::Day));
        assert_eq!(view_of("https://calendar.google.com/calendar/u/0/r/agenda#x"), Some(View::Agenda));
        assert_eq!(view_of("https://calendar.google.com/calendar/u/0/r"), None);
        assert_eq!(view_of("https://calendar.google.com/calendar/u/0/r/eventedit"), None);
        assert_eq!(view_of("https://calendar.google.com/calendar/u/0/r/customweek"), None);
        assert_eq!(view_of("https://tasks.google.com/r/week"), None);
        assert_eq!(view_url(View::Week, None), "https://calendar.google.com/calendar/u/0/r/week");
        assert_eq!(view_url(View::Day, Some((2026, 2, 17))), "https://calendar.google.com/calendar/u/0/r/day/2026/2/17");
        assert_eq!(CAL, PAGES[0].1);
        for v in [View::Day, View::Week, View::Month, View::Agenda] {
            assert_eq!(view_of(&view_url(v, Some((2026, 12, 13)))), Some(v));
        }
    }

    fn ymd(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    fn lun(day: u32, month: u32, year: i32, leap: bool) -> Lunar {
        Lunar { day, month, year, leap }
    }

    #[test]
    fn lunar_to_solar_known_days() {
        assert_eq!(lunar_to_solar(lun(1, 1, 2024, false)), Some(ymd(2024, 2, 10)));
        assert_eq!(lunar_to_solar(lun(1, 1, 2026, false)), Some(ymd(2026, 2, 17)));
        assert_eq!(lunar_to_solar(lun(15, 8, 2025, false)), Some(ymd(2025, 10, 6))); // Trung Thu
        assert_eq!(lunar_to_solar(lun(1, 2, 2023, true)), Some(ymd(2023, 3, 22)));
        assert_eq!(lunar_to_solar(lun(1, 6, 2025, true)), Some(ymd(2025, 7, 25)));
        assert_eq!(lunar_to_solar(lun(13, 11, 2025, false)), Some(ymd(2026, 1, 1)));
        // No such day: a leap flag on a month that is not repeated, a 30th of a 29-day month.
        assert_eq!(lunar_to_solar(lun(1, 3, 2023, true)), None);
        assert_eq!(lunar_to_solar(lun(1, 1, 2026, true)), None);
        assert_eq!(lunar_to_solar(lun(30, 2, 2023, true)), None); // leap 2/2023 has 29 days
        assert_eq!(lunar_to_solar(lun(0, 1, 2026, false)), None);
        assert_eq!(lunar_to_solar(lun(1, 13, 2026, false)), None);
        assert_eq!(leap_month_of(2023), Some(2));
        assert_eq!(leap_month_of(2025), Some(6));
        assert_eq!(leap_month_of(2024), None);
        assert_eq!(leap_month_of(2026), None);
    }

    #[test]
    fn lunar_round_trip() {
        // The month estimate was one late here (day 0).
        assert_ne!(solar_to_lunar(7, 5, 2054).day, 0);
        // Every day from 1990 to 2060: solar → lunar → solar gives the same day.
        let mut d = ymd(1990, 1, 1);
        while d.year() <= 2060 {
            let l = solar_to_lunar(d.day(), d.month(), d.year());
            assert_eq!(lunar_to_solar(l), Some(d), "{d}: {l:?}");
            d = d.succ_opt().unwrap();
        }
        // And lunar → solar → lunar for every lunar day that exists in a few years.
        for y in [2020, 2023, 2025, 2033] {
            for m in 1..=12 {
                for leap in [false, true] {
                    for day in 1..=30 {
                        let l = lun(day, m, y, leap);
                        if let Some(s) = lunar_to_solar(l) {
                            assert_eq!(solar_to_lunar(s.day(), s.month(), s.year()), l);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn can_chi_of_days_and_months() {
        // Mùng 1 Tết Giáp Thìn: ngày Giáp Thìn, tháng Bính Dần.
        let d = ymd(2024, 2, 10);
        assert_eq!(can_chi_day(jd_from_date(10, 2, 2024)), "Giáp Thìn");
        assert_eq!(can_chi_month(1, 2024), "Bính Dần");
        assert_eq!(solar_to_lunar(d.day(), d.month(), d.year()).year, 2024);
        // Mùng 1 Tết Ất Tỵ: ngày Mậu Tuất, tháng Mậu Dần.
        assert_eq!(can_chi_day(jd_from_date(29, 1, 2025)), "Mậu Tuất");
        assert_eq!(can_chi_month(1, 2025), "Mậu Dần");
        // Mùng 1 Tết Bính Ngọ: tháng Canh Dần.
        assert_eq!(can_chi_month(1, 2026), "Canh Dần");
        // Consecutive days run through the 60.
        assert_eq!(can_chi_day(jd_from_date(11, 2, 2024)), "Ất Tỵ");
        assert_eq!(can_chi_day(jd_from_date(10, 2, 2024) + 60), "Giáp Thìn");
    }

    fn names(d: NaiveDate) -> Vec<(Mark, &'static str)> {
        marks(d, solar_to_lunar(d.day(), d.month(), d.year()))
    }

    #[test]
    fn holidays_and_festivals() {
        assert_eq!(names(ymd(2026, 9, 2)), vec![(Mark::DayOff, "Quốc khánh")]);
        assert!(names(ymd(2026, 11, 24)).contains(&(Mark::DayOff, "Ngày Văn hoá Việt Nam")));
        assert!(names(ymd(2027, 7, 27)).contains(&(Mark::DayOff, "Ngày Thương binh – Liệt sĩ")));
        assert!(names(ymd(2026, 7, 27)).contains(&(Mark::Festival, "Ngày Thương binh – Liệt sĩ")));
        assert!(names(ymd(2026, 2, 17)).contains(&(Mark::DayOff, "Tết Nguyên Đán (mùng 1)")));
        assert!(names(ymd(2026, 2, 17)).contains(&(Mark::Moon, "Mùng 1")));
        // Giao thừa: 29 tháng Chạp in 2025 (month 12 had 29 days).
        assert!(names(ymd(2026, 2, 16)).contains(&(Mark::DayOff, "Giao thừa")));
        assert!(!names(ymd(2026, 2, 15)).iter().any(|(_, n)| *n == "Giao thừa"));
        assert!(names(ymd(2025, 10, 6)).contains(&(Mark::Festival, "Tết Trung Thu")));
        assert_eq!(names(ymd(2025, 10, 6))[0].0, Mark::Festival);
        let vu_lan = lunar_to_solar(lun(15, 7, 2026, false)).unwrap();
        assert!(names(vu_lan).contains(&(Mark::Festival, "Lễ Vu Lan")));
        let hung = lunar_to_solar(lun(10, 3, 2026, false)).unwrap();
        assert_eq!(names(hung)[0], (Mark::DayOff, "Giỗ Tổ Hùng Vương"));
        // Days off sort first; an ordinary day has nothing.
        let tet_duong = names(ymd(2026, 1, 1));
        assert_eq!(tet_duong[0], (Mark::DayOff, "Tết Dương lịch"));
        assert_eq!(solar_to_lunar(13, 12, 2026).day, 5);
        assert!(names(ymd(2026, 12, 13)).is_empty());
        // Festivals are not repeated in a leap month: rằm of leap 6/2025 is only a rằm.
        let leap_ram = lunar_to_solar(lun(15, 6, 2025, true)).unwrap();
        assert_eq!(names(leap_ram), vec![(Mark::Moon, "Rằm")]);
    }

    fn tk(y: i32, m: u32, d: u32) -> &'static str {
        tiet_khi(jd_from_date(d as i32, m as i32, y))
    }

    #[test]
    fn solar_terms() {
        // The day a term starts (in Vietnam) carries it; the day before has the last one.
        assert_eq!((tk(2026, 2, 3), tk(2026, 2, 4)), ("Đại hàn", "Lập xuân"));
        assert_eq!((tk(2026, 3, 19), tk(2026, 3, 20)), ("Kinh trập", "Xuân phân"));
        assert_eq!((tk(2026, 12, 21), tk(2026, 12, 22)), ("Đại tuyết", "Đông chí"));
        assert_eq!(tk(2026, 6, 25), "Hạ chí");
        // Every term comes round once a year, in order.
        let mut seen = Vec::new();
        let mut d = ymd(2026, 1, 1);
        while d.year() == 2026 {
            let t = tk(d.year(), d.month(), d.day());
            if seen.last() != Some(&t) {
                seen.push(t);
            }
            d = d.succ_opt().unwrap();
        }
        assert_eq!(seen.len(), 25); // Đông chí of 2025 runs into January, then 24 starts.
        assert_eq!((seen[0], seen[24]), ("Đông chí", "Đông chí"));
    }

    #[test]
    fn auspicious_hours() {
        let names = |d: NaiveDate| gio_hoang_dao(jd_from_date(d.day() as i32, d.month() as i32, d.year())).iter().map(|g| g.0).collect::<Vec<_>>();
        // 10/2/2024 is a Thìn day, 18/2/2024 a Tý day.
        assert_eq!(names(ymd(2024, 2, 10)), ["Dần", "Thìn", "Tỵ", "Thân", "Dậu", "Hợi"]);
        assert_eq!(names(ymd(2024, 2, 18)), ["Tý", "Sửu", "Mão", "Ngọ", "Thân", "Dậu"]);
        let tys = gio_hoang_dao(jd_from_date(18, 2, 2024));
        assert_eq!((tys[0].1, tys[0].2), (23, 1));
        assert_eq!((tys[3].1, tys[3].2), (11, 13));
        assert_eq!(gio_text(jd_from_date(18, 2, 2024)), "Tý (23–1), Sửu (1–3), Mão (5–7), Ngọ (11–13), Thân (15–17), Dậu (17–19)");
        // Always six.
        for j in 0..24 {
            assert_eq!(gio_hoang_dao(2_460_000 + j).len(), 6);
        }
    }

    #[test]
    fn wheel_turns_months() {
        let mut acc = 0.0;
        // A wheel notch back (content down): one month back.
        assert_eq!(wheel_months(&mut acc, 40.0), -1);
        assert_eq!(wheel_months(&mut acc, -120.0), 3);
        // A touchpad: small deltas add up to one month, not one each.
        acc = 0.0;
        assert_eq!((0..3).map(|_| wheel_months(&mut acc, -12.0)).sum::<i32>(), 0);
        assert_eq!(wheel_months(&mut acc, -12.0), 1);
        // Turning back drops what was left the other way.
        assert_eq!(wheel_months(&mut acc, 30.0), 0);
        assert_eq!(wheel_months(&mut acc, 10.0), -1);
        assert_eq!(wheel_months(&mut acc, 0.0), 0);
    }

    #[test]
    fn popup_month_range() {
        assert_eq!(clamp_month((2026, 12)), (2026, 12));
        assert_eq!(clamp_month((1899, 12)), (1900, 1));
        assert_eq!(clamp_month((2101, 1)), (2100, 12));
    }

    #[test]
    fn upcoming_holidays() {
        let u = upcoming(ymd(2026, 12, 13), 2);
        assert_eq!(u, vec![(ymd(2026, 12, 22), Mark::Festival, "Ngày thành lập Quân đội Nhân dân"), (ymd(2027, 1, 1), Mark::DayOff, "Tết Dương lịch")]);
        // Around Tết: its first day only, then Nguyên Tiêu; today counts.
        let u = upcoming(ymd(2026, 2, 16), 4);
        assert_eq!(u.iter().map(|x| x.2).collect::<Vec<_>>(), ["Giao thừa", "Tết Nguyên Đán (mùng 1)", "Ngày Thầy thuốc Việt Nam", "Tết Nguyên Tiêu (Rằm tháng Giêng)"]);
        assert!(upcoming(ymd(2026, 1, 1), 0).is_empty());
        // The whole year: a fixed holiday once, not again on the same day next year.
        let all = upcoming(ymd(2026, 1, 1), usize::MAX);
        assert_eq!(all.iter().filter(|x| x.2 == "Tết Dương lịch").count(), 1);
        assert!(all.last().is_some_and(|x| x.0 <= ymd(2026, 12, 31)));
    }

    #[test]
    fn month_words() {
        assert_eq!((month_name(1, false), month_name(12, true)), ("Tháng 1".into(), "December".into()));
        assert_eq!((month_title(2026, 12, false), month_title(2026, 2, true)), ("Tháng 12/2026".into(), "February 2026".into()));
        // Out of range: no panic.
        assert_eq!((month_name(0, true), month_name(13, true)), ("Tháng 0".into(), "Tháng 13".into()));
    }

    #[test]
    fn new_years_eve_every_year() {
        // The day before Tết, and only that day, is Giao thừa (month 12 of 29 or 30 days).
        for y in 1990..=2060 {
            let tet = lunar_to_solar(lun(1, 1, y, false)).unwrap();
            let eve = tet.pred_opt().unwrap();
            assert!(names(eve).contains(&(Mark::DayOff, "Giao thừa")), "{y}");
            assert!(!names(eve.pred_opt().unwrap()).iter().any(|(_, n)| *n == "Giao thừa"), "{y}");
        }
    }

    #[test]
    fn more_festivals() {
        // Thanh minh: one day each year, early April.
        for y in 2000..=2050 {
            let days: Vec<u32> = (1..=10).filter(|&d| names(ymd(y, 4, d)).contains(&(Mark::Festival, "Tết Thanh minh"))).collect();
            assert_eq!(days.len(), 1, "{y}: {days:?}");
            assert!((4..=5).contains(&days[0]), "{y}: {days:?}");
        }
        assert!(names(ymd(2026, 2, 27)).contains(&(Mark::Festival, "Ngày Thầy thuốc Việt Nam")));
        let that_tich = lunar_to_solar(lun(7, 7, 2026, false)).unwrap();
        assert!(names(that_tich).contains(&(Mark::Festival, "Lễ Thất tịch")));
        let trung_cuu = lunar_to_solar(lun(9, 9, 2026, false)).unwrap();
        assert!(names(trung_cuu).contains(&(Mark::Festival, "Tết Trùng Cửu")));
    }

    #[test]
    fn lunar_anniversaries() {
        // 10/3 âm from mid-December 2026: this lunar year's has passed, the next three follow.
        let from = ymd(2026, 12, 14);
        let v = next_anniversaries(10, 3, from, 3);
        assert_eq!(v.iter().map(|x| x.0).collect::<Vec<_>>(), [2027, 2028, 2029]);
        for (y, d) in &v {
            assert!(*d > from);
            assert_eq!(solar_to_lunar(d.day(), d.month(), d.year()), lun(10, 3, *y, false));
        }
        // A date later in this lunar year still counts (and today itself).
        let v = next_anniversaries(20, 11, from, 1);
        assert_eq!(v[0].0, 2026);
        assert_eq!(solar_to_lunar(14, 12, 2026), lun(6, 11, 2026, false));
        assert_eq!(next_anniversaries(6, 11, from, 1), vec![(2026, from)]);
        // A leap year keeps the regular month, not its repeat.
        assert_eq!(lunar_anniversary(1, 6, 2025), lunar_to_solar(lun(1, 6, 2025, false)));
        assert_ne!(lunar_anniversary(1, 6, 2025), Some(ymd(2025, 7, 25)));
        // The 30th of a month falls on the 29th in the years that month is short.
        for y in 2020..=2040 {
            for m in 1..=12 {
                let d = lunar_anniversary(30, m, y).unwrap();
                let l = solar_to_lunar(d.day(), d.month(), d.year());
                assert!((l.month, l.year, l.leap) == (m, y, false) && (l.day == 30 || l.day == 29), "{y}/{m}: {l:?}");
                assert_eq!(l.day == 29, lunar_to_solar(lun(30, m, y, false)).is_none());
            }
        }
        assert!(next_anniversaries(10, 3, from, 0).is_empty());
    }

    #[test]
    fn google_urls() {
        assert_eq!(search_url("  "), None);
        assert_eq!(search_url(" họp nhóm & 1/2 ").as_deref(), Some("https://calendar.google.com/calendar/u/0/r/search?q=h%E1%BB%8Dp%20nh%C3%B3m%20%26%201%2F2"));
        assert_eq!(all_day_event_url(ymd(2026, 12, 31), "", "x y"), "https://calendar.google.com/calendar/render?action=TEMPLATE&dates=20261231/20270101&details=x%20y");
        assert_eq!(all_day_event_url(ymd(2024, 2, 28), "Giỗ", ""), "https://calendar.google.com/calendar/render?action=TEMPLATE&dates=20240228/20240229&text=Gi%E1%BB%97");
    }

    #[test]
    fn popup_key_steps() {
        assert_eq!(step_date(ymd(2026, 12, 31), Step::Days(1)), ymd(2027, 1, 1));
        assert_eq!(step_date(ymd(2026, 12, 3), Step::Days(-7)), ymd(2026, 11, 26));
        assert_eq!(step_date(ymd(2026, 1, 31), Step::Months(1)), ymd(2026, 2, 28));
        assert_eq!(step_date(ymd(2024, 2, 29), Step::Months(12)), ymd(2025, 2, 28));
        assert_eq!(step_date(ymd(2026, 3, 15), Step::Months(-12)), ymd(2025, 3, 15));
    }

    #[test]
    fn overlay_repaints_stop() {
        // A change owes two passes; they run down; a steady overlay costs nothing.
        let mut left = follow_ups(true, false, 0);
        assert_eq!(left, 2);
        left = follow_ups(false, false, left - 1);
        assert_eq!(left, 1);
        left = follow_ups(false, false, left - 1);
        assert_eq!(left, 0);
        assert_eq!(follow_ups(false, false, 0), 0);
        // Input while covered (a click that may close the overlay) owes two again.
        assert_eq!(follow_ups(false, true, 0), 2);
    }

    fn yd(name: &str, day: u32, month: u32) -> Yearly {
        Yearly { name: name.to_string(), day, month }
    }

    #[test]
    fn saved_dates_are_cleaned() {
        let v = clean_yearly(vec![yd("  Giỗ\nông   nội ", 10, 3), yd("", 1, 1), yd("x", 0, 1), yd("x", 31, 1), yd("x", 1, 13), yd("Giỗ ông nội", 10, 3), yd("Giỗ ông nội", 11, 3)]);
        assert_eq!(v, vec![yd("Giỗ ông nội", 10, 3), yd("Giỗ ông nội", 11, 3)]);
        assert_eq!(clip_name(&"ệ".repeat(200)).chars().count(), NAME_MAX);
        let many: Vec<Yearly> = (0..300).map(|i| yd(&format!("n{i}"), 1, 1)).collect();
        assert_eq!(clean_yearly(many).len(), YEARLY_MAX);
        // Old files have no dates; broken entries keep their defaults and are dropped.
        let s: Saved = serde_json::from_str(r#"{"page":"Tasks","zoom":1.1}"#).unwrap();
        assert!(s.dates.is_empty());
        let s: Saved = serde_json::from_str(r#"{"dates":[{"name":"Sinh nhật mẹ","day":5,"month":8},{"day":2}]}"#).unwrap();
        assert_eq!(clean_yearly(s.dates), vec![yd("Sinh nhật mẹ", 5, 8)]);
    }

    #[test]
    fn saved_dates_fall_where_anniversaries_do() {
        // Each saved date is marked on exactly the day `lunar_anniversary` gives, every year,
        // the 30th of short months included, and never in a leap repeat.
        let list: Vec<Yearly> = (1..=12).flat_map(|m| [yd("a", 30, m), yd("b", 1, m), yd("c", 15, m)]).collect();
        let mut d = ymd(2024, 1, 1);
        while d.year() <= 2026 {
            let l = solar_to_lunar(d.day(), d.month(), d.year());
            for y in &list {
                let on = yearly_on(std::slice::from_ref(y), d, l).len() == 1;
                assert_eq!(on, lunar_anniversary(y.day, y.month, l.year) == Some(d), "{d} {y:?} {l:?}");
            }
            d = d.succ_opt().unwrap();
        }
        assert!(yearly_on(&[], ymd(2026, 1, 1), solar_to_lunar(1, 1, 2026)).is_empty());
    }

    #[test]
    fn saved_dates_count_down() {
        let from = ymd(2026, 12, 14); // 6/11/2026 âm
        let v = upcoming_yearly(&[yd("Giỗ", 10, 3), yd("Hôm nay", 6, 11), yd("Sắp", 20, 11)], from);
        assert_eq!(v.iter().map(|x| x.1.as_str()).collect::<Vec<_>>(), ["Hôm nay", "Sắp", "Giỗ"]);
        assert_eq!(v[0].0, from);
        assert_eq!(v[2].0, lunar_to_solar(lun(10, 3, 2027, false)).unwrap());
        assert!(v.iter().all(|(d, _)| (*d - from).num_days() <= 366));
        assert!(upcoming_yearly(&[], from).is_empty());
    }

    #[test]
    fn saved_dates_due_soon() {
        let t = ymd(2026, 12, 16);
        let l = [(ymd(2026, 12, 16), "a".to_string()), (ymd(2026, 12, 19), "b".to_string()), (ymd(2026, 12, 20), "c".to_string())];
        assert_eq!(due_soon(&l, t), [(0, "a".to_string()), (3, "b".to_string())]);
        // A list left from yesterday never shows a past day.
        assert_eq!(due_soon(&l, ymd(2026, 12, 17)), [(2, "b".to_string()), (3, "c".to_string())]);
        assert!(due_soon(&[], t).is_empty());
    }

    #[test]
    fn saved_dates_due_are_read_from_the_file_text() {
        let from = ymd(2026, 12, 14); // 6/11/2026 âm
        let json = r#"{"page":"Tasks","dates":[{"name":"Xa","day":20,"month":11},{"name":"Mai kia","day":8,"month":11},{"name":"Nay","day":6,"month":11}]}"#;
        assert_eq!(dates_due_in(json, from), [(0, "Nay".to_string()), (2, "Mai kia".to_string())]);
        assert!(dates_due_in("not json", from).is_empty() && dates_due_in("{}", from).is_empty());
    }

    #[test]
    fn relative_day_words() {
        assert_eq!(relative_days(0), countdown(0));
        assert_eq!(relative_days(5), countdown(5));
        assert_eq!(relative_days(-1), crate::i18n::t("Hôm qua"));
        assert_eq!(relative_days(-3), crate::i18n::tf("3 ngày trước".to_string()));
    }

    #[test]
    fn saved_dates_in_lunar_order() {
        let v = clean_yearly(vec![yd("Giỗ bà", 10, 3), yd("Sinh nhật", 5, 8), yd("Giỗ ông", 10, 3), yd("Tết", 1, 1), yd("Rằm", 15, 1)]);
        assert_eq!(v, vec![yd("Tết", 1, 1), yd("Rằm", 15, 1), yd("Giỗ bà", 10, 3), yd("Giỗ ông", 10, 3), yd("Sinh nhật", 5, 8)]);
        let mut w = v.clone();
        w.push(yd("A", 1, 2));
        sort_yearly(&mut w);
        assert_eq!(w[2], yd("A", 1, 2));
        assert_eq!(w.len(), 6);
    }

    #[test]
    fn lunar_anniversaries_every_start() {
        // From any day of a few years, every lunar date gets its n next days: one per lunar year,
        // in a row, each on or after the start and in that year's regular month.
        let mut from = ymd(2023, 1, 1);
        while from < ymd(2027, 1, 1) {
            for (day, month) in [(1, 1), (30, 12), (15, 6), (30, 2), (29, 11)] {
                let v = next_anniversaries(day, month, from, 5);
                assert_eq!(v.len(), 5, "{from} {day}/{month}");
                for w in v.windows(2) {
                    assert_eq!(w[1].0, w[0].0 + 1, "{from} {day}/{month}: {v:?}");
                }
                for (y, d) in &v {
                    assert!(*d >= from);
                    let l = solar_to_lunar(d.day(), d.month(), d.year());
                    assert_eq!((l.month, l.year, l.leap), (month, *y, false), "{from} {day}/{month}");
                }
                // The lunar year before the first one: already past.
                let before = lunar_anniversary(day, month, v[0].0 - 1).unwrap();
                assert!(before < from, "{from} {day}/{month}");
            }
            from += chrono::Duration::days(17);
        }
    }

    #[test]
    fn saved_dates_for_export() {
        let from = ymd(2026, 12, 14); // 6/11/2026 âm
        let list = [yd("Giỗ", 10, 3), yd("Hôm nay", 6, 11)];
        let v = yearly_events(&list, from, 2);
        assert_eq!(v.iter().map(|x| x.1.name.as_str()).collect::<Vec<_>>(), ["Hôm nay", "Giỗ", "Hôm nay", "Giỗ"]);
        assert_eq!(v[0].0, from);
        assert_eq!(v[1].0, lunar_anniversary(10, 3, 2027).unwrap());
        assert_eq!(v[2].0, lunar_anniversary(6, 11, 2027).unwrap());
        assert_eq!(v[3].0, lunar_anniversary(10, 3, 2028).unwrap());
        assert!(yearly_events(&[], from, 10).is_empty());
        assert!(yearly_events(&list, from, 0).is_empty());
        // The UID is stable for one saved date on one day, and differs otherwise.
        let u = ics_uid(ymd(2026, 12, 31), &list[0]);
        assert_eq!(u, ics_uid(ymd(2026, 12, 31), &yd("Giỗ", 10, 3)));
        assert_ne!(u, ics_uid(ymd(2026, 12, 31), &yd("Giỗ bà", 10, 3)));
        assert_ne!(u, ics_uid(ymd(2027, 12, 31), &list[0]));
        assert!(u.starts_with("20261231-") && u.ends_with("@devsuite-lunar") && u.len() == 9 + 16 + 15, "{u}");
    }

    #[test]
    fn ics_file() {
        assert_eq!(ics_escape("a,b;c\\d\r\ne"), "a\\,b\\;c\\\\d\\ne");
        let e = IcsEvent { date: ymd(2026, 12, 31), uid: "u".into(), summary: "Giỗ ông, bà".into(), description: "a\nb".into() };
        assert_eq!(
            ics(&[e], "20261215T000000Z"),
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//DevSuite//Lunar dates//VI\r\nCALSCALE:GREGORIAN\r\nBEGIN:VEVENT\r\nUID:u\r\nDTSTAMP:20261215T000000Z\r\nDTSTART;VALUE=DATE:20261231\r\nDTEND;VALUE=DATE:20270101\r\nSUMMARY:Giỗ ông\\, bà\r\nDESCRIPTION:a\\nb\r\nTRANSP:TRANSPARENT\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
        );
        assert_eq!(ics(&[], "x"), "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//DevSuite//Lunar dates//VI\r\nCALSCALE:GREGORIAN\r\nEND:VCALENDAR\r\n");
    }

    #[test]
    fn ics_lines_fold_between_chars() {
        let a = "A".repeat(160);
        let f = ics_fold(&a);
        assert_eq!(f.split("\r\n").map(str::len).collect::<Vec<_>>(), [75, 75, 12]);
        assert_eq!(f.replace("\r\n ", ""), a);
        assert_eq!(ics_fold("SUMMARY:x"), "SUMMARY:x");
        for line in ["SUMMARY:".to_string() + &"ệ".repeat(40), "DESCRIPTION:".to_string() + &"Giỗ ông nội · ".repeat(20)] {
            let f = ics_fold(&line);
            assert!(f.split("\r\n").all(|l| l.len() <= 75), "{f}");
            assert_eq!(f.replace("\r\n ", ""), line);
        }
    }

    #[test]
    fn phys_rect_rounds_edges() {
        assert_eq!(phys_rect(egui::Rect::from_min_max(egui::pos2(10.2, 20.6), egui::pos2(100.4, 200.5)), 1.5), (15, 31, 136, 270));
    }
}
