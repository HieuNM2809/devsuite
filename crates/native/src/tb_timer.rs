//! Toolbox page "Hẹn giờ": a stopwatch with laps (lap time, split and the change against the lap
//! before), any number of labelled countdown timers (presets or a typed length such as "90s",
//! "1h 5m", "1:30") and a Pomodoro timer (work / short / long break, cycles, today's count).
//!
//! All clocks are `Instant`-based, so they keep running while the page is hidden. The host calls
//! [`State::tick`] every frame (whatever page is shown) so a timer that ends while hidden still
//! raises its toast, beeps and flashes the taskbar; `tick` only asks for a repaint at the next
//! deadline, never a busy loop. Settings, countdown presets, the alert sound and the Pomodoro
//! sessions of each day (last year) go to native-tb-timer.json; laps export to CSV.

use crate::i18n::{t, tf};
use crate::kit;
use crate::theme::Palette;
use eframe::egui::{self, Align, Color32, Key, Layout, Modifiers, RichText, Stroke, Vec2};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const ZERO: Duration = Duration::ZERO;
/// The longest timer one can set: 99 hours.
const MAX_SECS: f64 = 99.0 * 3600.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
enum Page {
    #[default]
    Stopwatch,
    Countdown,
    Pomodoro,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
enum Phase {
    #[default]
    Work,
    Short,
    Long,
}

/// What the page keeps between runs (native-tb-timer.json).
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    page: Page,
    work_min: u32,
    short_min: u32,
    long_min: u32,
    /// Work sessions before a long break.
    cycles: u32,
    /// Start a Pomodoro break by itself when a work session ends.
    auto_next: bool,
    /// Start the next work session by itself when a break ends; None (a file from before this
    /// setting) follows `auto_next`, which used to cover both.
    auto_work: Option<bool>,
    sound: bool,
    flash: bool,
    /// The day `today_done` counts (YYYY-MM-DD, local time).
    today: String,
    today_done: u32,
    /// The last length typed for a new countdown.
    last_len: String,
    /// Which system sound plays at the end.
    sound_kind: SoundKind,
    /// The user's countdown presets.
    presets: Vec<Preset>,
    /// Pomodoro work sessions done per day (YYYY-MM-DD), the last year.
    history: BTreeMap<String, DayStat>,
    /// The countdowns, so they survive a restart (a running one by its wall-clock end).
    timers: Vec<SavedTimer>,
    /// The Pomodoro in progress, so a restart does not lose it (None: not started).
    pomo: Option<SavedPomo>,
    /// The stopwatch with its laps (None: at zero).
    sw: Option<SavedSw>,
}

/// The stopwatch as saved: a running one by when it would have started without pauses (Unix ms),
/// a paused one by its time; the laps as their split times.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct SavedSw {
    elapsed_ms: u64,
    start_ms: Option<i64>,
    splits_ms: Vec<u64>,
}

/// The Pomodoro as saved: its phase and set, and a running phase by when it ends (Unix ms, whole
/// seconds), a paused one by how far it went.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct SavedPomo {
    phase: Phase,
    set_done: u32,
    elapsed_ms: u64,
    end_ms: Option<i64>,
}

/// A countdown as saved: a running one by when it ends (Unix ms, whole seconds), a paused one by
/// what is left.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct SavedTimer {
    label: String,
    total_ms: u64,
    /// The part of `total_ms` added with "+1 minute" (this round only).
    extra_ms: u64,
    left_ms: u64,
    end_ms: Option<i64>,
    repeat: bool,
    rounds: u32,
    done: bool,
}

/// Countdowns kept in the settings file.
const MAX_SAVED_TIMERS: usize = 100;

/// A system sound (the ones Windows plays for message boxes; no sound file).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
enum SoundKind {
    #[default]
    Exclamation,
    Asterisk,
    Hand,
    Question,
    Ok,
}

impl SoundKind {
    const ALL: [SoundKind; 5] = [SoundKind::Exclamation, SoundKind::Asterisk, SoundKind::Hand, SoundKind::Question, SoundKind::Ok];
    fn name(self) -> &'static str {
        match self {
            SoundKind::Exclamation => t("Cảnh báo"),
            SoundKind::Asterisk => t("Thông báo"),
            SoundKind::Hand => t("Lỗi hệ thống"),
            SoundKind::Question => t("Câu hỏi"),
            SoundKind::Ok => t("Âm mặc định"),
        }
    }
}

/// A saved countdown: a label and a length as typed.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Preset {
    label: String,
    len: String,
}

/// The Pomodoro work of one day.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct DayStat {
    sessions: u32,
    focus_min: u32,
}

/// Days of Pomodoro history kept.
const KEEP_DAYS: usize = 366;
/// Presets kept.
const MAX_PRESETS: usize = 16;

impl Default for Saved {
    fn default() -> Self {
        Saved { page: Page::Stopwatch, work_min: 25, short_min: 5, long_min: 15, cycles: 4, auto_next: false, auto_work: None, sound: true, flash: true, today: String::new(), today_done: 0, last_len: String::new(), sound_kind: SoundKind::default(), presets: Vec::new(), history: BTreeMap::new(), timers: Vec::new(), pomo: None, sw: None }
    }
}

impl Saved {
    /// Whether a break that ends starts the next work session by itself.
    fn auto_work(&self) -> bool {
        self.auto_work.unwrap_or(self.auto_next)
    }
}

fn saved_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-tb-timer.json")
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

/// Takes the presses of `key` without modifiers out of the input; true when one of them is a new
/// press. Holding a key repeats it: R would confirm its own question, S skip phase after phase.
fn take_press(i: &mut egui::InputState, key: Key) -> bool {
    let mut new = false;
    i.events.retain(|e| match e {
        egui::Event::Key { key: k, pressed: true, repeat, modifiers, .. } if *k == key && modifiers.matches_logically(Modifiers::NONE) => {
            new |= !*repeat;
            false
        }
        _ => true,
    });
    new
}

/// Shows (once) what went wrong loading the settings.
fn show_load_problems(ctx: &egui::Context) {
    let list = std::mem::take(&mut *LOAD_PROBLEMS.lock().unwrap_or_else(|e| e.into_inner()));
    for m in list {
        kit::toast(ctx, kit::Kind::Error, m);
    }
}

/// Set while the settings file could not be read or parsed: it is not written in this run.
static KEEP_SAVED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn load_saved() -> Saved {
    clean(load_kept(&saved_path(), &KEEP_SAVED))
}

fn store_saved(s: &Saved) -> Result<(), String> {
    // A screenshot run never writes the user's settings, nor is a broken file written over.
    if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() || KEEP_SAVED.load(std::sync::atomic::Ordering::Relaxed) {
        return Ok(());
    }
    let text = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
    crate::theme::write_atomic(&saved_path(), &text)
}

/// Keeps loaded settings in range (a hand-edited file).
fn clean(mut s: Saved) -> Saved {
    s.work_min = s.work_min.clamp(1, 180);
    s.short_min = s.short_min.clamp(1, 60);
    s.long_min = s.long_min.clamp(1, 120);
    s.cycles = s.cycles.clamp(1, 12);
    s.presets.retain(|x| parse_len(&x.len).is_some());
    s.timers.retain(|x| x.total_ms > 0 && x.total_ms as f64 <= MAX_SECS * 1000.0);
    s.timers.truncate(MAX_SAVED_TIMERS);
    for x in &mut s.timers {
        if x.extra_ms >= x.total_ms {
            x.extra_ms = 0;
        }
    }
    s.presets.truncate(MAX_PRESETS);
    s.history.retain(|k, v| chrono::NaiveDate::parse_from_str(k, "%Y-%m-%d").is_ok() && v.sessions > 0);
    prune_history(&mut s.history);
    s
}

/// Keeps the last `KEEP_DAYS` days (the keys sort by date).
fn prune_history(h: &mut BTreeMap<String, DayStat>) {
    while h.len() > KEEP_DAYS {
        h.pop_first();
    }
}

/// A file from before the history: today's count becomes today's history.
fn migrate_today(s: &mut Saved, today: &str) {
    if s.today == today && s.today_done > 0 && !s.history.contains_key(today) {
        s.history.insert(today.to_string(), DayStat { sessions: s.today_done, focus_min: s.today_done * s.work_min });
    }
}

/// Counts a finished work session of `mins` minutes on `day`.
fn record_session(s: &mut Saved, day: &str, mins: u32) {
    roll_day(s, day);
    s.today_done += 1;
    let d = s.history.entry(day.to_string()).or_default();
    d.sessions += 1;
    d.focus_min += mins;
    prune_history(&mut s.history);
}

/// The `n` days ending `today`, oldest first: (date, that day's work).
fn last_days(h: &BTreeMap<String, DayStat>, today: chrono::NaiveDate, n: u32) -> Vec<(chrono::NaiveDate, DayStat)> {
    (0..n)
        .rev()
        .map(|i| {
            let d = today - chrono::Duration::days(i64::from(i));
            (d, h.get(&d.format("%Y-%m-%d").to_string()).copied().unwrap_or_default())
        })
        .collect()
}

/// Days in a row with at least one session, up to today (a day without one yet today does not
/// break the streak).
fn streak(h: &BTreeMap<String, DayStat>, today: chrono::NaiveDate) -> u32 {
    let has = |d: chrono::NaiveDate| h.get(&d.format("%Y-%m-%d").to_string()).is_some_and(|x| x.sessions > 0);
    let mut d = if has(today) { today } else { today - chrono::Duration::days(1) };
    let mut n = 0;
    while has(d) {
        n += 1;
        d -= chrono::Duration::days(1);
    }
    n
}

/// Adds a preset (a same label and length is not added twice; the oldest goes past the limit).
/// False when the length cannot be read or it was there already.
fn add_preset(list: &mut Vec<Preset>, label: &str, len: &str) -> bool {
    let (label, len) = (label.trim().to_string(), len.trim().to_string());
    if parse_len(&len).is_none() {
        return false;
    }
    let d = parse_duration(&len);
    if list.iter().any(|x| x.label == label && (x.len.to_lowercase() == len.to_lowercase() || (d.is_some() && parse_duration(&x.len) == d))) {
        return false;
    }
    list.push(Preset { label, len });
    while list.len() > MAX_PRESETS {
        list.remove(0);
    }
    true
}

/// What a preset button reads: "Trà · 3m" or "1h 30m".
fn preset_text(x: &Preset) -> String {
    let len = parse_duration(&x.len).map(short_len).unwrap_or_else(|| x.len.clone());
    if x.label.is_empty() { len } else { format!("{} · {}", x.label, len) }
}

fn today_key() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// Starts a new day's count when the date changed.
fn roll_day(s: &mut Saved, today: &str) {
    if s.today != today {
        s.today = today.to_string();
        s.today_done = 0;
    }
}

// ---------- time math ----------

/// A clock that can be paused: the time banked so far plus the running stretch.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Run {
    acc: Duration,
    since: Option<Instant>,
}

impl Run {
    fn running(&self) -> bool {
        self.since.is_some()
    }
    fn elapsed(&self, now: Instant) -> Duration {
        self.acc + self.since.map_or(ZERO, |s| now.saturating_duration_since(s))
    }
    fn start(&mut self, now: Instant) {
        if self.since.is_none() {
            self.since = Some(now);
        }
    }
    fn pause(&mut self, now: Instant) {
        if let Some(s) = self.since.take() {
            self.acc += now.saturating_duration_since(s);
        }
    }
    fn toggle(&mut self, now: Instant) {
        if self.running() { self.pause(now) } else { self.start(now) }
    }
    /// Stops the clock at exactly `at` (a timer that reached its end).
    fn stop_at(&mut self, at: Duration) {
        self.since = None;
        self.acc = at;
    }
}

/// A unit word after a number: its length in seconds.
fn unit_secs(u: &str) -> Option<f64> {
    Some(match u {
        "h" | "hr" | "hrs" | "hour" | "hours" | "g" | "giờ" | "gio" | "tiếng" | "tieng" => 3600.0,
        "m" | "min" | "mins" | "minute" | "minutes" | "p" | "ph" | "phút" | "phut" => 60.0,
        "s" | "sec" | "secs" | "second" | "seconds" | "giây" | "giay" => 1.0,
        _ => return None,
    })
}

/// Reads a length: "90s", "1h 5m", "1h5m30s", "2m30" (30 s), "1.5h", "25" (minutes), "1:30"
/// (m:s), "1:02:03" (h:m:s), also Vietnamese units ("5 phút", "1 giờ 30"). None when it cannot
/// be read, is zero or is longer than 99 hours.
fn parse_duration(text: &str) -> Option<Duration> {
    let s = text.trim().to_lowercase().replace(',', ".");
    if s.is_empty() {
        return None;
    }
    let secs: f64 = if s.contains(':') {
        let parts: Vec<&str> = s.split(':').map(str::trim).collect();
        if parts.iter().any(|p| p.is_empty() || !p.chars().all(|c| c.is_ascii_digit())) {
            return None;
        }
        let n: Vec<f64> = parts.iter().map(|p| p.parse::<f64>().unwrap_or(0.0)).collect();
        match n.as_slice() {
            [m, s] if *s < 60.0 => m * 60.0 + s,
            [h, m, s] if *m < 60.0 && *s < 60.0 => h * 3600.0 + m * 60.0 + s,
            _ => return None,
        }
    } else if let Ok(v) = s.parse::<f64>() {
        v * 60.0
    } else {
        let mut total = 0.0;
        let mut last_unit: Option<f64> = None;
        let mut rest = s.as_str();
        loop {
            rest = rest.trim_start();
            if rest.is_empty() {
                break;
            }
            let nlen = rest.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(rest.len());
            if nlen == 0 {
                return None;
            }
            let v: f64 = rest[..nlen].parse().ok()?;
            rest = rest[nlen..].trim_start();
            let ulen = rest.find(|c: char| !c.is_alphabetic()).unwrap_or(rest.len());
            let unit = if ulen == 0 {
                // A bare trailing number takes the next smaller unit: "2m30" is 2 min 30 s.
                if !rest.is_empty() {
                    return None;
                }
                match last_unit {
                    Some(u) if u > 1.0 => u / 60.0,
                    _ => return None,
                }
            } else {
                unit_secs(&rest[..ulen])?
            };
            rest = &rest[ulen..];
            total += v * unit;
            last_unit = Some(unit);
        }
        total
    };
    if !secs.is_finite() || secs <= 0.0 || secs > MAX_SECS {
        return None;
    }
    let ms = (secs * 1000.0).round() as u64;
    (ms > 0).then(|| Duration::from_millis(ms))
}

/// A wall-clock time typed as a countdown's end: "@14:30", "lúc 14h30", "at 9", "đến 7:05:30".
/// The time from `now` until it next comes (tomorrow when it has passed today).
fn until_clock(text: &str, now: chrono::NaiveDateTime) -> Option<Duration> {
    let s = text.trim().to_lowercase();
    let rest = ["@", "lúc", "luc", "at", "đến", "den", "until"].iter().find_map(|p| s.strip_prefix(p))?.trim();
    let t = rest.replace('h', ":");
    let t = t.strip_suffix(':').unwrap_or(&t);
    let parts: Vec<&str> = t.split(':').collect();
    if parts.len() > 3 || parts.iter().any(|p| p.is_empty() || p.len() > 2 || !p.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    let n: Vec<u32> = parts.iter().map(|p| p.parse().unwrap_or(99)).collect();
    let at = chrono::NaiveTime::from_hms_opt(n[0], n.get(1).copied().unwrap_or(0), n.get(2).copied().unwrap_or(0))?;
    let mut end = now.date().and_time(at);
    if end <= now {
        end += chrono::Duration::days(1);
    }
    let ms = (end - now).num_milliseconds();
    (ms > 0).then(|| Duration::from_millis(ms as u64))
}

/// A countdown length as typed: a length ([`parse_duration`]) or a clock time to count down to
/// ([`until_clock`], from now).
fn parse_len(text: &str) -> Option<Duration> {
    parse_duration(text).or_else(|| until_clock(text, chrono::Local::now().naive_local()))
}

/// Whole seconds as "MM:SS", or "H:MM:SS" from an hour up.
fn fmt_hms(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m:02}:{s:02}") }
}

/// A countdown shows the seconds rounded up: 0.3 s left reads 00:01, it reads 00:00 only at the end.
fn ceil_secs(d: Duration) -> u64 {
    d.as_secs() + u64::from(d.subsec_nanos() > 0)
}

/// Stopwatch time with hundredths: "MM:SS.cc", or "H:MM:SS.cc".
fn fmt_sw(d: Duration) -> String {
    let cs = d.as_millis() / 10;
    format!("{}.{:02}", fmt_hms((cs / 100) as u64), cs % 100)
}

/// A signed lap difference: "+0.52", "−1.30", "+1:02.31".
fn fmt_delta(ms: i64) -> String {
    let sign = if ms < 0 { '−' } else { '+' };
    let a = ms.unsigned_abs();
    let cs = a / 10;
    if a < 60_000 { format!("{sign}{}.{:02}", cs / 100, cs % 100) } else { format!("{sign}{}", fmt_sw(Duration::from_millis(a))) }
}

/// A length in a few letters: "25m", "1m 30s", "1h 5m", "45s".
fn short_len(d: Duration) -> String {
    let secs = d.as_secs();
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    let mut out = Vec::new();
    if h > 0 {
        out.push(format!("{h}h"));
    }
    if m > 0 {
        out.push(format!("{m}m"));
    }
    if s > 0 || out.is_empty() {
        out.push(format!("{s}s"));
    }
    out.join(" ")
}

/// The wall-clock time a timer with `rem` left ends: "14:35", with the date when not today. Rounded
/// to the second: `rem` is cut to milliseconds, so a countdown to 14:30 ended at 14:29:59.999.
fn end_clock(now: chrono::NaiveDateTime, rem: Duration) -> String {
    let end = now + chrono::Duration::milliseconds(rem.as_millis().min(i64::MAX as u128) as i64 + 500);
    if end.date() == now.date() { end.format("%H:%M").to_string() } else { end.format("%H:%M %d/%m").to_string() }
}

/// How long until the stopwatch digits on screen change. On its own page it shows hundredths:
/// 30 frames a second (10 while the window is in the background is plenty); elsewhere only its
/// whole seconds show, so the next second.
fn sw_wait(elapsed: Duration, on_page: bool, focused: bool) -> Duration {
    if on_page {
        Duration::from_millis(if focused { 33 } else { 100 })
    } else {
        Duration::from_secs(1) - Duration::from_nanos(u64::from(elapsed.subsec_nanos()))
    }
}

/// How long until a countdown showing `rem` (rounded up) changes its digits.
fn until_tick(rem: Duration) -> Duration {
    let n = rem.subsec_nanos();
    if n == 0 { Duration::from_secs(1) } else { Duration::from_nanos(n as u64) }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct LapRow {
    n: usize,
    lap: Duration,
    split: Duration,
    /// This lap minus the one before, in ms (none for the first).
    delta: Option<i64>,
}

/// The lap table from the splits (total time at each lap press), oldest first.
fn lap_rows(splits: &[Duration]) -> Vec<LapRow> {
    let mut prev_split = ZERO;
    let mut prev_lap: Option<Duration> = None;
    splits
        .iter()
        .enumerate()
        .map(|(i, &split)| {
            let lap = split.saturating_sub(prev_split);
            let delta = prev_lap.map(|p| lap.as_millis() as i64 - p.as_millis() as i64);
            prev_split = split;
            prev_lap = Some(lap);
            LapRow { n: i + 1, lap, split, delta }
        })
        .collect()
}

/// The fastest and slowest lap numbers, once there are two laps that differ.
fn best_worst(rows: &[LapRow]) -> Option<(usize, usize)> {
    if rows.len() < 2 {
        return None;
    }
    let best = rows.iter().min_by_key(|r| r.lap)?;
    let worst = rows.iter().max_by_key(|r| r.lap)?;
    (best.lap != worst.lap).then_some((best.n, worst.n))
}

/// The average lap (none without laps).
fn lap_mean(rows: &[LapRow]) -> Option<Duration> {
    let last = rows.last()?;
    Some(last.split / u32::try_from(rows.len()).ok()?)
}

/// The laps as tab-separated text with a header line.
fn laps_text(rows: &[LapRow]) -> String {
    let mut out = format!("#\t{}\t{}\t{}\n", t("Vòng"), t("Tổng"), t("Chênh lệch"));
    for r in rows {
        out.push_str(&format!("{}\t{}\t{}\t{}\n", r.n, fmt_sw(r.lap), fmt_sw(r.split), r.delta.map(fmt_delta).unwrap_or_default()));
    }
    out
}

/// The laps as CSV (comma separated, CRLF lines): the shown times plus the raw milliseconds, for
/// a spreadsheet.
fn laps_csv(rows: &[LapRow]) -> String {
    let q = |s: &str| if s.contains([',', '"', '\n']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_string() };
    let mut out = format!("#,{},{},{},lap_ms,split_ms,delta_ms\r\n", q(t("Vòng")), q(t("Tổng")), q(t("Chênh lệch")));
    for r in rows {
        out.push_str(&format!(
            "{},{},{},{},{},{},{}\r\n",
            r.n,
            fmt_sw(r.lap),
            fmt_sw(r.split),
            r.delta.map(|d| fmt_delta(d).replace('−', "-")).unwrap_or_default(),
            r.lap.as_millis(),
            r.split.as_millis(),
            r.delta.map(|d| d.to_string()).unwrap_or_default()
        ));
    }
    out
}

/// The Pomodoro phase after `phase` ends, and the work sessions done in the current set.
fn after(phase: Phase, set_done: u32, cycles: u32) -> (Phase, u32) {
    match phase {
        Phase::Work => {
            let n = set_done + 1;
            if n >= cycles.max(1) { (Phase::Long, n) } else { (Phase::Short, n) }
        }
        Phase::Short => (Phase::Work, set_done),
        Phase::Long => (Phase::Work, 0),
    }
}

/// The phase after skipping `phase`: a skipped work session is not counted as done.
fn skip_to(phase: Phase, set_done: u32, cycles: u32) -> (Phase, u32) {
    let (next, done) = after(phase, set_done, cycles);
    if phase == Phase::Work { (next, set_done.max(done.saturating_sub(1))) } else { (next, done) }
}

fn phase_len(s: &Saved, ph: Phase) -> Duration {
    Duration::from_secs(60 * u64::from(match ph {
        Phase::Work => s.work_min,
        Phase::Short => s.short_min,
        Phase::Long => s.long_min,
    }))
}

/// The shortest length (minutes) a phase already `el` in can be given without ending at once.
fn least_min(el: Duration) -> u32 {
    if el.is_zero() { 1 } else { u32::try_from(el.as_secs() / 60 + 1).unwrap_or(u32::MAX) }
}

/// `least_min` for the number field of a phase now `set` minutes long: never above `set`. The
/// field raises a value under its range, so a phase that reached its end after this frame's
/// `tick` had its length grow by a minute (and saved).
fn field_low(el: Duration, set: u32) -> u32 {
    least_min(el).min(set)
}

// ---------- state ----------

struct Timer {
    id: u64,
    label: String,
    /// The length of this round, `extra` included.
    total: Duration,
    /// Added with "+1 minute" to this round only: a reset or the next round drops it.
    extra: Duration,
    run: Run,
    done: bool,
    /// Starts again by itself at the end (an interval timer: "stand up every 30 minutes").
    repeat: bool,
    /// Rounds finished while repeating.
    rounds: u32,
}

/// A repeating timer `elapsed` into rounds of `total`: how many rounds have ended (at least one
/// when it is called at the end; more after a sleep) and how far the current round is, so the
/// rhythm does not drift by the frames it took to notice.
fn next_round(elapsed: Duration, total: Duration) -> (u32, Duration) {
    let (e, t) = (elapsed.as_nanos(), total.as_nanos().max(1));
    let n = (e / t).max(1);
    (u32::try_from(n).unwrap_or(u32::MAX), Duration::from_nanos((e.saturating_sub(n * t)).min(u64::MAX as u128) as u64))
}

/// A repeating timer at the end of a round of `total`, of which `extra` was added to that round
/// only: the rounds ended and how far the current one (without the extra) is, as [`next_round`].
fn end_round(elapsed: Duration, total: Duration, extra: Duration) -> (u32, Duration) {
    let base = total.saturating_sub(extra);
    next_round(base + elapsed.saturating_sub(total), base)
}

/// A countdown as it is saved; `wall_ms` is the Unix time now in ms.
fn snapshot(x: &Timer, now: Instant, wall_ms: i64) -> SavedTimer {
    let rem = i64::try_from(x.remaining(now).as_millis()).unwrap_or(i64::MAX);
    let running = x.run.running() && !x.done;
    SavedTimer {
        label: x.label.clone(),
        total_ms: u64::try_from(x.total.as_millis()).unwrap_or(u64::MAX),
        extra_ms: millis(x.extra),
        left_ms: if running || x.done { 0 } else { rem as u64 },
        // Whole seconds, so the value does not change from frame to frame (no rewrite each frame).
        end_ms: running.then(|| wall_ms.saturating_add(rem).saturating_add(500).div_euclid(1000) * 1000),
        repeat: x.repeat,
        rounds: x.rounds,
        done: x.done,
    }
}

/// A saved countdown brought back at `wall_ms` (Unix ms) / `now`: its clock, whether it is
/// done, and how many times it ended while the app was closed.
fn restore_run(st: &SavedTimer, wall_ms: i64, now: Instant) -> (Run, bool, u32) {
    let total = Duration::from_millis(st.total_ms);
    if st.done {
        return (Run { acc: total, since: None }, true, 0);
    }
    match st.end_ms {
        Some(end) => {
            let left = end.saturating_sub(wall_ms);
            if left > 0 {
                let rem = Duration::from_millis(left as u64).min(total);
                (Run { acc: total - rem, since: Some(now) }, false, 0)
            } else if st.repeat && !total.is_zero() {
                // The rounds that ended while closed are counted; the current one keeps its rhythm.
                let (n, into) = end_round(total + Duration::from_millis(left.unsigned_abs()), total, Duration::from_millis(st.extra_ms));
                (Run { acc: into, since: Some(now) }, false, n)
            } else {
                (Run { acc: total, since: None }, true, 1)
            }
        }
        None => {
            let rem = Duration::from_millis(st.left_ms).min(total);
            (Run { acc: total - rem, since: None }, false, 0)
        }
    }
}

/// Keeps the end saved the frame before when the new one moved by at most a second: the
/// rounding to whole seconds can flip with frame jitter, which would rewrite the file each frame.
fn steady_end(old: Option<i64>, new: Option<i64>) -> Option<i64> {
    match (old, new) {
        (Some(o), Some(n)) if (o - n).abs() <= 1000 => Some(o),
        _ => new,
    }
}

/// The Pomodoro as it is saved (None when it is at its start); `len` is the length of its phase
/// and `wall_ms` the Unix time now in ms.
fn snapshot_pomo(x: &Pomo, len: Duration, now: Instant, wall_ms: i64) -> Option<SavedPomo> {
    let el = x.run.elapsed(now);
    if x.phase == Phase::Work && x.set_done == 0 && el.is_zero() && !x.run.running() {
        return None;
    }
    let rem = i64::try_from(len.saturating_sub(el).as_millis()).unwrap_or(i64::MAX);
    let running = x.run.running();
    Some(SavedPomo {
        phase: x.phase,
        set_done: x.set_done,
        elapsed_ms: if running { 0 } else { u64::try_from(el.as_millis()).unwrap_or(u64::MAX) },
        end_ms: running.then(|| wall_ms.saturating_add(rem).saturating_add(500).div_euclid(1000) * 1000),
    })
}

/// A saved Pomodoro brought back at `wall_ms` / `now`, `len` being its phase's length; the end
/// (Unix ms) when that phase ran out while the app was closed.
fn restore_pomo(st: &SavedPomo, len: Duration, wall_ms: i64, now: Instant) -> (Pomo, Option<i64>) {
    let mut x = Pomo { phase: st.phase, run: Run::default(), set_done: st.set_done };
    match st.end_ms {
        Some(end) if end > wall_ms => {
            let rem = Duration::from_millis((end - wall_ms) as u64).min(len);
            x.run = Run { acc: len - rem, since: Some(now) };
            (x, None)
        }
        Some(end) => {
            x.run.stop_at(len);
            (x, Some(end))
        }
        None => {
            x.run.acc = Duration::from_millis(st.elapsed_ms).min(len);
            (x, None)
        }
    }
}

fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// The stopwatch as it is saved (None at zero); `old_start` is the start saved before, kept while
/// the new one is within 100 ms of it: the two clocks are not read at the same instant, and a
/// value that moves each frame would rewrite the file each frame.
fn snapshot_sw(run: &Run, splits: &[Duration], now: Instant, wall_ms: i64, old_start: Option<i64>) -> Option<SavedSw> {
    let el = run.elapsed(now);
    if !run.running() && el.is_zero() {
        return None;
    }
    let start = run.running().then(|| wall_ms.saturating_sub(i64::try_from(el.as_millis()).unwrap_or(i64::MAX)));
    let start_ms = match (old_start, start) {
        (Some(o), Some(n)) if o.abs_diff(n) <= 100 => Some(o),
        _ => start,
    };
    Some(SavedSw { elapsed_ms: if run.running() { 0 } else { millis(el) }, start_ms, splits_ms: splits.iter().map(|d| millis(*d)).collect() })
}

/// A saved stopwatch brought back at `wall_ms` / `now`; a running one kept counting meanwhile.
/// Never before its last lap (the system clock may have been set back).
fn restore_sw(st: &SavedSw, wall_ms: i64, now: Instant) -> (Run, Vec<Duration>) {
    let mut splits: Vec<Duration> = st.splits_ms.iter().map(|ms| Duration::from_millis(*ms)).collect();
    splits.sort_unstable();
    let ms = st.start_ms.map_or(st.elapsed_ms, |s| u64::try_from(wall_ms.saturating_sub(s)).unwrap_or(0));
    let acc = Duration::from_millis(ms).max(splits.last().copied().unwrap_or(ZERO));
    (Run { acc, since: st.start_ms.map(|_| now) }, splits)
}

impl Timer {
    fn remaining(&self, now: Instant) -> Duration {
        self.total.saturating_sub(self.run.elapsed(now))
    }
    /// The length as set, without the minutes added to this round.
    fn base(&self) -> Duration {
        self.total.saturating_sub(self.extra)
    }
    /// Back to its start as it was set, not running, no rounds counted.
    fn rewind(&mut self) {
        self.total = self.base();
        self.extra = ZERO;
        self.run = Run::default();
        self.done = false;
        self.rounds = 0;
    }
    /// One minute more, this round only; a finished one runs on for that minute.
    fn add_minute(&mut self, now: Instant) {
        let before = self.total;
        self.total = (self.total + Duration::from_secs(60)).min(Duration::from_secs(MAX_SECS as u64)).max(before);
        self.extra += self.total - before;
        if self.done && self.total > before {
            self.done = false;
            self.run.start(now);
        }
    }
    /// Stopped on its way: neither running, finished nor still at its start.
    fn paused(&self, now: Instant) -> bool {
        !self.done && !self.run.running() && !self.run.elapsed(now).is_zero()
    }

    /// Another length: this countdown starts over with it, running unless it was paused or not started.
    fn set_len(&mut self, len: Duration, now: Instant) {
        let go = self.run.running() || self.done;
        self.total = len;
        self.extra = ZERO;
        self.run = Run::default();
        self.done = false;
        if go {
            self.run.start(now);
        }
    }
    fn name(&self) -> String {
        if self.label.trim().is_empty() { short_len(self.base()) } else { self.label.trim().to_string() }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Pomo {
    phase: Phase,
    run: Run,
    set_done: u32,
}

pub struct State {
    loaded: bool,
    s: Saved,
    last_saved: Option<Saved>,
    dirty_at: Option<Instant>,
    /// The last save failed (said once): it is tried again every few seconds.
    save_failed: bool,
    // stopwatch
    sw: Run,
    splits: Vec<Duration>,
    // countdowns
    timers: Vec<Timer>,
    next_id: u64,
    new_label: String,
    new_len: String,
    // pomodoro
    pomo: Pomo,
    /// The first click of "clear the statistics" (the second one clears), with when.
    confirm_clear: Option<Instant>,
    /// The first "reset" of a stopwatch that has laps (the second one clears them).
    confirm_reset: Option<Instant>,
    /// The first click of "delete" on a countdown that was started (the second one deletes).
    confirm_del: Option<(u64, Instant)>,
    /// The countdown whose length is being typed again, the text, and whether to focus the field.
    edit_len: Option<(u64, String, bool)>,
    /// Messages for the next frame (countdowns that ended while the app was closed).
    pending: Vec<String>,
}

impl Default for State {
    fn default() -> Self {
        State {
            loaded: false,
            s: Saved::default(),
            last_saved: None,
            dirty_at: None,
            save_failed: false,
            sw: Run::default(),
            splits: Vec::new(),
            timers: Vec::new(),
            next_id: 1,
            new_label: String::new(),
            new_len: String::new(),
            pomo: Pomo::default(),
            confirm_clear: None,
            confirm_reset: None,
            confirm_del: None,
            edit_len: None,
            pending: Vec::new(),
        }
    }
}

impl Drop for State {
    fn drop(&mut self) {
        // A change made just before the app closes is not written yet.
        if !cfg!(test) && self.loaded && self.last_saved.as_ref() != Some(&self.s) {
            let _ = store_saved(&self.s);
        }
    }
}

// ---------- alerts ----------

/// The app's own top-level window (UI thread only): the active window, else the first visible
/// unowned window of this thread. Never a window found by title.
#[cfg(windows)]
fn own_window() -> Option<windows::Win32::Foundation::HWND> {
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
    use windows::Win32::UI::WindowsAndMessaging::{EnumThreadWindows, GetWindow, IsWindowVisible, GW_OWNER};
    use windows_core::BOOL;
    unsafe extern "system" fn each(h: HWND, lp: LPARAM) -> BOOL {
        unsafe {
            if IsWindowVisible(h).as_bool() && GetWindow(h, GW_OWNER).is_err() {
                *(lp.0 as *mut isize) = h.0 as isize;
                return BOOL(0);
            }
        }
        BOOL(1)
    }
    unsafe {
        let w = GetActiveWindow();
        if !w.0.is_null() {
            return Some(w);
        }
        let mut found = 0isize;
        let _ = EnumThreadWindows(GetCurrentThreadId(), Some(each), LPARAM(&mut found as *mut isize as isize));
        (found != 0).then_some(HWND(found as *mut _))
    }
}

/// Flashes the window caption and taskbar button until the user comes back to the app.
fn flash_window(ctx: &egui::Context) {
    #[cfg(windows)]
    {
        if let Some(hwnd) = own_window() {
            use windows::Win32::UI::WindowsAndMessaging::{FlashWindowEx, FLASHWINFO, FLASHW_ALL, FLASHW_TIMERNOFG};
            let fi = FLASHWINFO { cbSize: std::mem::size_of::<FLASHWINFO>() as u32, hwnd, dwFlags: FLASHW_ALL | FLASHW_TIMERNOFG, uCount: 6, dwTimeout: 0 };
            unsafe {
                let _ = FlashWindowEx(&fi);
            }
            return;
        }
    }
    ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Critical));
}

/// Plays a system sound (asynchronous, no sound file), the same way the rest of the app does.
fn beep(kind: SoundKind) {
    #[cfg(windows)]
    {
        use windows::Win32::System::Diagnostics::Debug::MessageBeep;
        use windows::Win32::UI::WindowsAndMessaging::{MB_ICONASTERISK, MB_ICONEXCLAMATION, MB_ICONHAND, MB_ICONQUESTION, MB_OK};
        let ty = match kind {
            SoundKind::Exclamation => MB_ICONEXCLAMATION,
            SoundKind::Asterisk => MB_ICONASTERISK,
            SoundKind::Hand => MB_ICONHAND,
            SoundKind::Question => MB_ICONQUESTION,
            SoundKind::Ok => MB_OK,
        };
        unsafe {
            let _ = MessageBeep(ty);
        }
    }
    #[cfg(not(windows))]
    let _ = kind;
}

impl State {
    fn ensure_loaded(&mut self) {
        if !self.loaded {
            self.loaded = true;
            self.s = load_saved();
            migrate_today(&mut self.s, &today_key());
            self.last_saved = Some(self.s.clone());
            if self.s.last_len.is_empty() {
                self.s.last_len = "5m".into();
            }
            self.new_len = self.s.last_len.clone();
            // The countdowns of the last run come back; one that ended meanwhile says so.
            let (now, wall) = (Instant::now(), chrono::Utc::now().timestamp_millis());
            for st in self.s.timers.clone() {
                let (run, done, ended) = restore_run(&st, wall, now);
                let (mut total, mut extra) = (Duration::from_millis(st.total_ms), Duration::from_millis(st.extra_ms));
                // A new round started meanwhile: the added minutes were for the old one.
                if st.repeat && ended > 0 {
                    total = total.saturating_sub(extra);
                    extra = ZERO;
                }
                let x = Timer { id: self.next_id, label: st.label, total, extra, run, done, repeat: st.repeat, rounds: st.rounds.saturating_add(if st.repeat { ended } else { 0 }) };
                self.next_id += 1;
                if ended > 0 {
                    self.pending.push(if x.repeat { tf(format!("{} lượt của \"{}\" đã xong khi ứng dụng đang đóng", ended, x.name())) } else { tf(format!("Hết giờ khi ứng dụng đang đóng: {}", x.name())) });
                }
                self.timers.push(x);
            }
            // Screenshots only: the first countdown with its length being typed.
            if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() && std::env::var_os("DEVSUITE_NATIVE_TIMER_EDIT").is_some() {
                self.edit_len = self.timers.first().map(|x| (x.id, short_len(x.base()), true));
            }
            if let Some(st) = &self.s.sw {
                (self.sw, self.splits) = restore_sw(st, wall, now);
            }
            // The Pomodoro of the last run; a phase that ran out meanwhile counts (a work session
            // on the day it ended) and the next phase waits, paused.
            if let Some(sp) = self.s.pomo.clone() {
                let (pomo, ended) = restore_pomo(&sp, phase_len(&self.s, sp.phase), wall, now);
                self.pomo = pomo;
                if let Some(end) = ended {
                    if pomo.phase == Phase::Work {
                        let day = chrono::DateTime::from_timestamp_millis(end).map_or_else(today_key, |d| d.with_timezone(&chrono::Local).format("%Y-%m-%d").to_string());
                        let mins = self.s.work_min;
                        record_session(&mut self.s, &day, mins);
                    }
                    let (next, done) = after(pomo.phase, pomo.set_done, self.s.cycles);
                    self.pomo = Pomo { phase: next, run: Run::default(), set_done: done };
                    self.pending.push(t("Pomodoro đã hết giờ khi ứng dụng đang đóng").to_string());
                }
            }
        }
    }

    fn alert(&self, ctx: &egui::Context, text: String) {
        kit::toast(ctx, kit::Kind::Ok, text);
        if self.s.sound {
            beep(self.s.sound_kind);
        }
        if self.s.flash {
            flash_window(ctx);
        }
    }

    fn running_timers(&self) -> usize {
        self.timers.iter().filter(|x| x.run.running()).count()
    }

    fn pomo_remaining(&self, now: Instant) -> Duration {
        phase_len(&self.s, self.pomo.phase).saturating_sub(self.pomo.run.elapsed(now))
    }

    /// Moves to the next Pomodoro phase without counting the current one (keeps running if it ran).
    fn skip_phase(&mut self) {
        let (next, done) = skip_to(self.pomo.phase, self.pomo.set_done, self.s.cycles);
        let was = self.pomo.run.running();
        self.pomo = Pomo { phase: next, run: Run::default(), set_done: done };
        if was {
            self.pomo.run.start(Instant::now());
        }
    }

    /// Ends what has reached its time and asks for a repaint at the next deadline. The host calls
    /// this every frame, whatever page is shown; `ui` calls it too, so calling both is fine.
    pub fn tick(&mut self, ctx: &egui::Context) {
        self.ensure_loaded();
        show_load_problems(ctx);
        for m in std::mem::take(&mut self.pending) {
            kit::toast(ctx, kit::Kind::Info, m);
        }
        let now = Instant::now();
        let mut msgs = Vec::new();
        for x in &mut self.timers {
            if x.run.running() && x.remaining(now).is_zero() {
                if x.repeat && !x.total.is_zero() {
                    let (n, into) = end_round(x.run.elapsed(now), x.total, x.extra);
                    x.total = x.base();
                    x.extra = ZERO;
                    x.run = Run { acc: ZERO, since: Some(now.checked_sub(into).unwrap_or(now)) };
                    x.rounds = x.rounds.saturating_add(n);
                    msgs.push(tf(format!("Hết giờ: {} (lượt {}, đã chạy lại)", x.name(), x.rounds)));
                } else {
                    x.run.stop_at(x.total);
                    x.done = true;
                    msgs.push(tf(format!("Hết giờ: {}", x.name())));
                }
            }
        }
        if self.pomo.run.running() && self.pomo_remaining(now).is_zero() {
            let ended = self.pomo.phase;
            if ended == Phase::Work {
                let mins = self.s.work_min;
                record_session(&mut self.s, &today_key(), mins);
            }
            let (next, done) = after(ended, self.pomo.set_done, self.s.cycles);
            self.pomo = Pomo { phase: next, run: Run::default(), set_done: done };
            let auto = if next == Phase::Work { self.s.auto_work() } else { self.s.auto_next };
            if auto {
                self.pomo.run.start(now);
            }
            msgs.push(match ended {
                Phase::Work => tf(format!("Xong một phiên tập trung (hôm nay: {}) — nghỉ một chút nhé", self.s.today_done)),
                _ => t("Hết giờ nghỉ — quay lại làm việc thôi").to_string(),
            });
        }
        // One alert sound / flash per frame, every message as its own toast.
        if let Some(last) = msgs.pop() {
            for m in msgs {
                kit::toast(ctx, kit::Kind::Ok, m);
            }
            self.alert(ctx, last);
        }
        // Wake up at the next deadline (nothing is asked when nothing runs).
        let mut next: Option<Duration> = None;
        let mut want = |d: Duration| next = Some(next.map_or(d, |n| n.min(d)));
        for x in self.timers.iter().filter(|x| x.run.running()) {
            want(x.remaining(now));
        }
        if self.pomo.run.running() {
            want(self.pomo_remaining(now));
        }
        if let Some(d) = next {
            ctx.request_repaint_after(d + Duration::from_millis(2));
        }
        self.persist(ctx);
    }

    fn persist(&mut self, ctx: &egui::Context) {
        let (now, wall) = (Instant::now(), chrono::Utc::now().timestamp_millis());
        let before = std::mem::take(&mut self.s.timers);
        self.s.timers = self
            .timers
            .iter()
            .take(MAX_SAVED_TIMERS)
            .enumerate()
            .map(|(i, x)| {
                let mut st = snapshot(x, now, wall);
                st.end_ms = steady_end(before.get(i).and_then(|b| b.end_ms), st.end_ms);
                st
            })
            .collect();
        let old_end = self.s.pomo.as_ref().and_then(|x| x.end_ms);
        self.s.pomo = snapshot_pomo(&self.pomo, phase_len(&self.s, self.pomo.phase), now, wall).map(|mut x| {
            x.end_ms = steady_end(old_end, x.end_ms);
            x
        });
        let old_start = self.s.sw.as_ref().and_then(|x| x.start_ms);
        self.s.sw = snapshot_sw(&self.sw, &self.splits, now, wall, old_start);
        if self.last_saved.as_ref() == Some(&self.s) {
            self.dirty_at = None;
            return;
        }
        let at = *self.dirty_at.get_or_insert_with(Instant::now);
        let wait = Duration::from_millis(if self.save_failed { 5000 } else { 700 });
        if at.elapsed() > wait {
            self.dirty_at = None;
            match store_saved(&self.s) {
                Ok(()) => {
                    self.last_saved = Some(self.s.clone());
                    self.save_failed = false;
                }
                Err(e) => {
                    if !self.save_failed {
                        kit::toast(ctx, kit::Kind::Error, tf(format!("Không lưu được tệp: {}", e)));
                    }
                    self.save_failed = true;
                    ctx.request_repaint_after(wait);
                }
            }
        } else {
            ctx.request_repaint_after(wait + Duration::from_millis(50));
        }
    }

    // ---------- the page ----------

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        self.tick(&ctx);
        let now = Instant::now();
        ui.spacing_mut().interact_size.y = 30.0;
        // What runs on the other pages.
        let mut chips: Vec<(&str, String, &str)> = Vec::new();
        if self.s.page != Page::Stopwatch && self.sw.running() {
            chips.push(("timer", fmt_hms(self.sw.elapsed(now).as_secs()), t("Đồng hồ bấm giờ đang chạy")));
        }
        let n = self.running_timers();
        if self.s.page != Page::Countdown && n > 0 {
            let soonest = self.timers.iter().filter(|x| x.run.running()).map(|x| x.remaining(now)).min().unwrap_or(ZERO);
            chips.push(("bell", format!("{} · {}", n, fmt_hms(ceil_secs(soonest))), t("Hẹn giờ đang chạy · cái sắp hết nhất")));
        }
        if self.s.page != Page::Pomodoro && self.pomo.run.running() {
            chips.push(("history", fmt_hms(ceil_secs(self.pomo_remaining(now))), t("Pomodoro đang chạy")));
        }
        // No spacing under the band, so its border sits on its edge.
        let gap = ui.spacing().item_spacing.y;
        ui.spacing_mut().item_spacing.y = 0.0;
        let band = egui::Frame::new().fill(p.panel).inner_margin(egui::Margin { left: 12, right: 12, top: 6, bottom: 6 }).show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
            ui.set_width(ui.available_width());
            // Rows are planned from measured widths: in a wrapping row `available_width` is the
            // width of the whole row, so the controls used to be drawn over the last chip.
            let chips_w: f32 = chips.iter().map(|c| chip_width(ui, &c.1) + 6.0).sum();
            let show_chips = |ui: &mut egui::Ui| {
                for (icon, text, tip) in &chips {
                    status_chip(ui, p, icon, text, tip);
                }
            };
            let (mut chips_done, mut controls_done) = (chips.is_empty(), false);
            ui.horizontal(|ui| {
                ui.set_min_height(30.0);
                kit::seg(ui, p, &mut self.s.page, &[(Page::Stopwatch, t("Bấm giờ")), (Page::Countdown, t("Đếm ngược")), (Page::Pomodoro, "Pomodoro")]);
                controls_done = ui.available_width() >= CONTROLS_W;
                if !chips_done && ui.available_width() >= chips_w + if controls_done { CONTROLS_W } else { 0.0 } {
                    show_chips(ui);
                    chips_done = true;
                }
                if controls_done {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| self.alert_controls(ui, p, SOUND_W));
                }
            });
            if !controls_done {
                ui.horizontal(|ui| {
                    // The sound list gives up some width to keep the chips on this row.
                    if !chips_done && ui.available_width() >= chips_w + CONTROLS_W - SOUND_W + SOUND_MIN_W {
                        show_chips(ui);
                        chips_done = true;
                    }
                    let sound_w = (ui.available_width() - (CONTROLS_W - SOUND_W)).clamp(SOUND_MIN_W, SOUND_W);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| self.alert_controls(ui, p, sound_w));
                });
            }
            if !chips_done {
                ui.horizontal_wrapped(show_chips);
            }
        });
        ui.painter().hline(ui.max_rect().x_range(), band.response.rect.bottom() - 0.5, Stroke::new(1.0, p.border));
        ui.spacing_mut().item_spacing.y = gap;
        egui::ScrollArea::vertical().id_salt("tb-timer-scroll").auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin::same(12)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                match self.s.page {
                    Page::Stopwatch => self.stopwatch_ui(ui, p),
                    Page::Countdown => self.countdown_ui(ui, p),
                    Page::Pomodoro => self.pomodoro_ui(ui, p),
                }
            });
        });
        // Keep the shown digits moving, only while something runs and only as often as they
        // change. A minimised window shows nothing: `tick` still wakes it at each deadline.
        let now = Instant::now();
        let (focused, minimized) = ctx.input(|i| (i.focused, i.viewport().minimized.unwrap_or(false)));
        let mut next: Option<Duration> = None;
        let mut want = |d: Duration| next = Some(next.map_or(d, |n| n.min(d)));
        if self.sw.running() {
            want(sw_wait(self.sw.elapsed(now), self.s.page == Page::Stopwatch, focused));
        }
        for x in self.timers.iter().filter(|x| x.run.running()) {
            want(until_tick(x.remaining(now)));
        }
        if self.pomo.run.running() {
            want(until_tick(self.pomo_remaining(now)));
        }
        if let (Some(d), false) = (next, minimized) {
            ctx.request_repaint_after(d + Duration::from_millis(5));
        }
        self.persist(&ctx);
    }

    /// Which sound, sound on / off, flash on / off and the shortcuts (in a right-to-left row).
    fn alert_controls(&mut self, ui: &mut egui::Ui, p: &Palette, sound_w: f32) {
        kit::icon_btn(ui, p, "keyboard", t("Phím tắt\nBấm giờ: Space bắt đầu / tạm dừng · L ghi vòng · R đặt lại (khi đã dừng)\nĐếm ngược: Enter trong ô thời lượng để thêm và chạy · Space tạm dừng / tiếp tục tất cả\nPomodoro: Space bắt đầu / tạm dừng · S bỏ qua phần hiện tại"));
        if kit::icon_btn_on(ui, p, "zap", t("Nháy cửa sổ và thanh tác vụ khi hết giờ"), self.s.flash).clicked() {
            self.s.flash = !self.s.flash;
        }
        if kit::icon_btn_on(ui, p, "bell", t("Phát tiếng bíp khi hết giờ"), self.s.sound).clicked() {
            self.s.sound = !self.s.sound;
        }
        // Which sound: picking one plays it.
        ui.add_enabled_ui(self.s.sound, |ui| {
            let mut picked = None;
            egui::ComboBox::from_id_salt("tb-timer-sound").selected_text(self.s.sound_kind.name()).width(sound_w).truncate().show_ui(ui, |ui| {
                for k in SoundKind::ALL {
                    if ui.selectable_label(self.s.sound_kind == k, k.name()).clicked() {
                        picked = Some(k);
                    }
                }
            })
            .response
            .on_hover_text(t("Âm báo khi hết giờ (âm thanh của Windows); chọn để nghe thử"));
            if let Some(k) = picked {
                self.s.sound_kind = k;
                beep(k);
            }
        });
    }

    // ---- stopwatch ----

    /// Back to zero. With laps the first call only asks: it would throw them away.
    fn reset_sw(&mut self, ctx: &egui::Context) {
        if !self.splits.is_empty() && self.confirm_reset.is_none() {
            self.confirm_reset = Some(Instant::now());
            ctx.request_repaint_after(Duration::from_millis(3050));
            return;
        }
        self.sw = Run::default();
        self.splits.clear();
        self.confirm_reset = None;
    }

    fn lap(&mut self, now: Instant) {
        if self.sw.running() {
            self.splits.push(self.sw.elapsed(now));
        }
    }

    fn stopwatch_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        let (page_top, view_h) = (ui.min_rect().top(), ui.clip_rect().height());
        let now = Instant::now();
        if self.sw.running() || self.confirm_reset.is_some_and(|at| at.elapsed() > Duration::from_secs(3)) {
            self.confirm_reset = None;
        }
        if !ctx.text_edit_focused() {
            // Space presses the button Tab went to, if any.
            let free = ctx.memory(|m| m.focused()).is_none();
            let (sp, l, r) = ctx.input_mut(|i| (free && take_press(i, Key::Space), take_press(i, Key::L), take_press(i, Key::R)));
            if sp {
                self.sw.toggle(now);
            }
            if l {
                self.lap(now);
            }
            if r && !self.sw.running() {
                self.reset_sw(&ctx);
            }
        }
        let el = self.sw.elapsed(now);
        let rows = lap_rows(&self.splits);
        card(ui, p, |ui| {
            ui.add_space(8.0);
            let size = (ui.available_width() / 6.2).clamp(30.0, 72.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(fmt_sw(el)).monospace().size(size).color(if self.sw.running() || el.is_zero() { p.fg } else { p.fg2 }));
                let cur = el.saturating_sub(self.splits.last().copied().unwrap_or(ZERO));
                let sub = if self.splits.is_empty() { t("Chưa có vòng nào").to_string() } else { format!("{} {} · {}", t("Vòng"), self.splits.len() + 1, fmt_sw(cur)) }; // not `tf`: a new text 30 times a second
                ui.label(RichText::new(sub).size(14.0).color(p.fg3));
            });
            ui.add_space(12.0);
            centered(ui, "sw-btns", |ui| {
                let label = if self.sw.running() { t("Tạm ngưng") } else if el.is_zero() { t("Bắt đầu") } else { t("Tiếp tục") };
                if ui.add(kit::primary(label, p).min_size(Vec2::new(110.0, 30.0))).on_hover_text(t("Phím Space")).clicked() {
                    self.sw.toggle(Instant::now());
                }
                if ui.add_enabled(self.sw.running(), |ui: &mut egui::Ui| kit::btn(ui, p, "pin", t("Ghi vòng"))).on_hover_text(t("Phím L")).clicked() {
                    self.lap(Instant::now());
                }
                let label = if self.confirm_reset.is_some() { t("Bấm lần nữa để xoá") } else { t("Đặt lại") };
                if ui.add_enabled(!self.sw.running() && !el.is_zero(), |ui: &mut egui::Ui| kit::btn(ui, p, "refresh", label)).on_hover_text(t("Phím R (khi đã tạm dừng)")).on_disabled_hover_text(t("Phím R (khi đã tạm dừng)")).clicked() {
                    self.reset_sw(&ctx);
                }
            });
            ui.add_space(6.0);
            ui.vertical_centered(|ui| ui.label(RichText::new(t("Space: bắt đầu / tạm dừng · L: ghi vòng · R: đặt lại")).size(11.5).color(p.fg3)));
        });
        card(ui, p, |ui| {
            head(ui, p, &tf(format!("Các vòng ({})", rows.len())), |ui| {
                if rows.is_empty() {
                    return;
                }
                if kit::btn(ui, p, "save", t("Xuất CSV")).on_hover_text(t("Lưu bảng vòng thành tệp CSV (mở được bằng Excel)")).clicked() {
                    export_laps(&ctx, &rows);
                }
                if kit::btn(ui, p, "copy", t("Chép")).on_hover_text(t("Chép bảng vòng (phân tách bằng tab)")).clicked() {
                    ctx.copy_text(laps_text(&rows));
                    kit::toast(&ctx, kit::Kind::Ok, t("Đã chép vào bộ nhớ tạm"));
                }
            });
            if rows.is_empty() {
                ui.label(RichText::new(t("Bấm \"Ghi vòng\" (hoặc phím L) khi đồng hồ chạy để lưu thời gian từng vòng.")).color(p.fg2));
                return;
            }
            let bw = best_worst(&rows);
            let w = ui.available_width();
            // Columns stay close together on a wide page; the last one names the fastest / slowest.
            let c0 = 44.0;
            let tag_w = if w >= 420.0 { 90.0 } else { 0.0 };
            let c = ((w - c0 - tag_w) / 3.0).clamp(60.0, 220.0);
            if let (Some((b, wo)), Some(mean)) = (bw, lap_mean(&rows)) {
                ui.label(RichText::new(tf(format!("Trung bình {} · nhanh nhất {} (vòng {}) · chậm nhất {} (vòng {})", fmt_sw(mean), fmt_sw(rows[b - 1].lap), b, fmt_sw(rows[wo - 1].lap), wo))).size(12.5).color(p.fg2));
                ui.add_space(4.0);
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                cell(ui, c0, RichText::new("#").size(11.5).color(p.fg3));
                cell(ui, c, RichText::new(t("Vòng")).size(11.5).color(p.fg3));
                cell(ui, c, RichText::new(t("Tổng")).size(11.5).color(p.fg3));
                cell(ui, c, RichText::new(t("Chênh lệch")).size(11.5).color(p.fg3));
            });
            let line = ui.cursor().top();
            ui.painter().hline(ui.min_rect().x_range(), line, Stroke::new(1.0, p.border));
            // Down to the end of the window, but always some rows. Measured from the top of the
            // page: a height taken from the screen position would grow while the page scrolls.
            let laps_h = (view_h - (line - page_top) - 58.0).max(260.0);
            egui::ScrollArea::vertical().id_salt("tb-timer-laps").max_height(laps_h).auto_shrink([false, true]).show_rows(ui, 26.0, rows.len(), |ui, range| {
                for i in range {
                    let r = rows[rows.len() - 1 - i];
                    let tag = match bw {
                        Some((b, _)) if b == r.n => Some((green(p), t("nhanh nhất"))),
                        Some((_, wo)) if wo == r.n => Some((red(p), t("chậm nhất"))),
                        _ => None,
                    };
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.set_min_height(26.0);
                        cell(ui, c0, RichText::new(r.n.to_string()).monospace().color(p.fg3));
                        let lap = RichText::new(fmt_sw(r.lap)).monospace().color(tag.map_or(p.fg, |x| x.0));
                        let resp = cell(ui, c, lap);
                        if let Some((_, tip)) = tag {
                            resp.on_hover_text(tip);
                        }
                        cell(ui, c, RichText::new(fmt_sw(r.split)).monospace().color(p.fg2));
                        let (d, col) = match r.delta {
                            Some(ms) if ms > 0 => (fmt_delta(ms), red(p)),
                            Some(ms) if ms < 0 => (fmt_delta(ms), green(p)),
                            Some(ms) => (fmt_delta(ms), p.fg3),
                            None => ("—".into(), p.fg3),
                        };
                        cell(ui, c, RichText::new(d).monospace().color(col));
                        if let (Some((col, name)), true) = (tag, tag_w > 0.0) {
                            cell(ui, tag_w, RichText::new(name).size(11.5).color(col));
                        }
                    });
                }
            });
        });
    }

    // ---- countdowns ----

    fn add_timer(&mut self, label: String, len: Duration, start: bool) {
        let mut run = Run::default();
        if start {
            run.start(Instant::now());
        }
        self.timers.push(Timer { id: self.next_id, label, total: len, extra: ZERO, run, done: false, repeat: false, rounds: 0 });
        self.next_id += 1;
    }

    /// Pauses every running countdown; when none runs, goes on with those paused on their way.
    fn toggle_timers(&mut self, now: Instant) {
        if self.running_timers() > 0 {
            self.timers.iter_mut().for_each(|x| x.run.pause(now));
        } else {
            self.timers.iter_mut().filter(|x| x.paused(now)).for_each(|x| x.run.start(now));
        }
    }

    fn countdown_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        // Space presses the button Tab went to, if any.
        if !ctx.text_edit_focused() && ctx.memory(|m| m.focused()).is_none() && ctx.input_mut(|i| take_press(i, Key::Space)) {
            self.toggle_timers(Instant::now());
        }
        let parsed = parse_len(&self.new_len);
        let to_clock = parsed.is_some() && parse_duration(&self.new_len).is_none();
        card(ui, p, |ui| {
            head(ui, p, t("Hẹn giờ mới"), |_| {});
            let narrow = ui.available_width() < 520.0;
            let mut submit = false;
            // Enter in either field adds; that field keeps the keyboard, for the next one.
            let entered = |ui: &egui::Ui, r: &egui::Response| {
                let hit = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                if hit {
                    r.request_focus();
                }
                hit
            };
            let label_box = |ui: &mut egui::Ui, text: &mut String, w: f32| {
                let r = ui.add(egui::TextEdit::singleline(text).hint_text(t("Nhãn (tuỳ chọn)")).desired_width(w).min_size(Vec2::new(0.0, 30.0)).align(egui::Align2::LEFT_CENTER));
                entered(ui, &r)
            };
            let len_box = |ui: &mut egui::Ui, text: &mut String, w: f32| {
                let r = ui.add(egui::TextEdit::singleline(text).font(egui::FontId::monospace(13.0)).hint_text(t("vd. 90s, 1h 5m, @14:30")).desired_width(w).min_size(Vec2::new(0.0, 30.0)).align(egui::Align2::LEFT_CENTER));
                let hit = entered(ui, &r);
                r.on_hover_text(t("Ví dụ: 90s · 5m · 1h 5m · 2m30 · 1.5h · 1:30 (phút:giây) · 1:02:03 · số trơn là phút · @14:30 hoặc lúc 14h30: đếm đến giờ đó"));
                hit
            };
            // The button's width from the frame before, so the fields end exactly where it starts.
            let key = ui.scope_id().with("tb-timer-add-w");
            let btn_w: f32 = ui.data(|d| d.get_temp(key)).unwrap_or(100.0);
            if narrow {
                let w = ui.available_width();
                submit |= label_box(ui, &mut self.new_label, w);
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let w = ui.available_width() - btn_w - 6.0;
                if narrow {
                    submit |= len_box(ui, &mut self.new_len, w.max(80.0));
                } else {
                    let label_w = ((w - 6.0) * 0.55).floor();
                    submit |= label_box(ui, &mut self.new_label, label_w);
                    submit |= len_box(ui, &mut self.new_len, w - 6.0 - label_w);
                }
                let r = ui.add_enabled(parsed.is_some(), kit::primary(t("Thêm và chạy"), p).min_size(Vec2::new(0.0, 30.0)));
                submit |= r.clicked();
                if (r.rect.width() - btn_w).abs() > 0.5 {
                    ui.data_mut(|d| d.insert_temp(key, r.rect.width()));
                    ui.ctx().request_repaint();
                }
            });
            ui.add_space(2.0);
            match (parsed, self.new_len.trim().is_empty()) {
                (Some(d), _) => {
                    let end = tf(format!("Xong lúc {}", end_clock(chrono::Local::now().naive_local(), d)));
                    ui.label(RichText::new(format!("= {} · {end}", fmt_hms(ceil_secs(d)))).size(12.5).color(p.fg2));
                }
                (None, false) => {
                    ui.label(RichText::new(t("Không đọc được thời lượng (tối đa 99 giờ)")).size(12.5).color(red(p)));
                }
                (None, true) => {}
            }
            if let (true, Some(d)) = (submit, parsed) {
                let mut label = std::mem::take(&mut self.new_label).trim().to_string();
                self.s.last_len = self.new_len.trim().to_string();
                // A countdown to a clock time is named after it.
                if label.is_empty() && to_clock {
                    label = self.s.last_len.clone();
                }
                self.add_timer(label, d, true);
            }
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(t("Nhanh:")).color(p.fg2));
                for m in [1u64, 5, 10, 25] {
                    if kit::btn(ui, p, "timer", &tf(format!("{m} phút"))).on_hover_text(t("Thêm một hẹn giờ và chạy ngay")).clicked() {
                        let label = std::mem::take(&mut self.new_label).trim().to_string();
                        self.add_timer(label, Duration::from_secs(m * 60), true);
                    }
                }
                ui.add_space(6.0);
                if ui.add_enabled(parsed.is_some(), |ui: &mut egui::Ui| kit::btn(ui, p, "save", t("Lưu làm mẫu"))).on_hover_text(t("Lưu nhãn và thời lượng đang gõ thành một mẫu")).clicked() {
                    let (label, len) = (self.new_label.clone(), self.new_len.clone());
                    if add_preset(&mut self.s.presets, &label, &len) {
                        kit::toast(&ctx, kit::Kind::Ok, t("Đã lưu mẫu"));
                    } else {
                        kit::toast(&ctx, kit::Kind::Info, t("Mẫu này đã có"));
                    }
                }
            });
            if !self.s.presets.is_empty() {
                ui.add_space(4.0);
                let mut run = None;
                let mut remove = None;
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(t("Mẫu của bạn:")).color(p.fg2));
                    for (i, x) in self.s.presets.iter().enumerate() {
                        // A long label is cut; the tooltip has it whole.
                        let full = preset_text(x);
                        let shown = kit::elide(ui, &full, (ui.available_width() - 60.0).clamp(80.0, 280.0), 13.0);
                        let tip = t("Bấm để chạy · chuột phải để xoá mẫu");
                        let r = kit::btn(ui, p, "pin", &shown);
                        let r = if shown == full { r.on_hover_text(tip) } else { r.on_hover_text(format!("{full}\n{tip}")) };
                        if r.clicked() {
                            run = Some(i);
                        }
                        r.context_menu(|ui| {
                            if ui.button(t("Xoá mẫu")).clicked() {
                                remove = Some(i);
                                ui.close();
                            }
                        });
                    }
                });
                if let Some(i) = run {
                    let x = self.s.presets[i].clone();
                    if let Some(d) = parse_len(&x.len) {
                        let label = if x.label.is_empty() && parse_duration(&x.len).is_none() { x.len } else { x.label };
                        self.add_timer(label, d, true);
                    }
                }
                if let Some(i) = remove {
                    self.s.presets.remove(i);
                    kit::toast(&ctx, kit::Kind::Info, t("Đã xoá mẫu"));
                }
            }
        });
        if self.timers.is_empty() {
            kit::empty_state(ui, p, "timer", RichText::new(t("Chưa có hẹn giờ nào")).size(15.0).color(p.fg), t("Chọn một mức có sẵn hoặc gõ thời lượng, có thể chạy nhiều hẹn giờ cùng lúc."), |_| {});
            return;
        }
        let done = self.timers.iter().filter(|x| x.done).count();
        let count = tf(format!("{} hẹn giờ · {} đang chạy", self.timers.len(), self.running_timers()));
        head_row(ui, &count, RichText::new(&count).color(p.fg2), |ui| {
            if done > 0 && kit::btn(ui, p, "trash", t("Xoá cái đã xong")).clicked() {
                self.timers.retain(|x| !x.done);
            }
            let now = Instant::now();
            if self.running_timers() > 0 {
                if kit::btn(ui, p, "pause", t("Tạm dừng tất cả")).on_hover_text(t("Phím Space")).clicked() {
                    self.toggle_timers(now);
                }
            } else if self.timers.iter().any(|x| x.paused(now)) && kit::btn(ui, p, "play", t("Tiếp tục tất cả")).on_hover_text(format!("{} · {}", t("Chạy tiếp các hẹn giờ đang tạm dừng"), t("Phím Space"))).clicked() {
                self.toggle_timers(now);
            }
        });
        ui.add_space(2.0);
        let now = Instant::now();
        let mut remove = None;
        // Deleting a countdown that was started asks for a second click within 3 s.
        let asking = self.confirm_del.filter(|(_, at)| at.elapsed() < Duration::from_secs(3)).map(|(id, _)| id);
        let mut ask = None;
        let edit_len = &mut self.edit_len;
        // As many cards side by side as fit, in rows, so a wide window shows more of them at once.
        let n = ((ui.available_width() / 520.0) as usize).clamp(1, 3);
        ui.spacing_mut().item_spacing.x = 10.0;
        for row in self.timers.chunks_mut(n) {
            ui.columns(n, |cols| {
                for (ui, x) in cols.iter_mut().zip(row) {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    match timer_card(ui, p, x, now, asking == Some(x.id), edit_len) {
                        Some(CardAct::Ask) => ask = Some(x.id),
                        Some(CardAct::Remove) => remove = Some(x.id),
                        None => {}
                    }
                }
            });
            ui.add_space(4.0);
        }
        if let Some(id) = ask {
            self.confirm_del = Some((id, Instant::now()));
            ctx.request_repaint_after(Duration::from_millis(3050));
        } else if asking.is_none() {
            self.confirm_del = None;
        }
        if let Some(id) = remove {
            self.timers.retain(|x| x.id != id);
            self.confirm_del = None;
            ctx.request_repaint();
        }
    }

    // ---- pomodoro ----

    fn pomodoro_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        let now = Instant::now();
        if !ctx.text_edit_focused() {
            let free = ctx.memory(|m| m.focused()).is_none();
            let (sp, skip) = ctx.input_mut(|i| (free && take_press(i, Key::Space), take_press(i, Key::S)));
            if sp {
                self.pomo.run.toggle(now);
            }
            if skip {
                self.skip_phase();
            }
        }
        roll_day(&mut self.s, &today_key());
        let len = phase_len(&self.s, self.pomo.phase);
        let el = self.pomo.run.elapsed(now);
        let rem = len.saturating_sub(el);
        let col = phase_color(p, self.pomo.phase);
        card(ui, p, |ui| {
            // Which phase, as three chips.
            centered(ui, "pomo-phases", |ui| {
                for (ph, name) in [(Phase::Work, t("Tập trung")), (Phase::Short, t("Nghỉ ngắn")), (Phase::Long, t("Nghỉ dài"))] {
                    let on = ph == self.pomo.phase;
                    let c = phase_color(p, ph);
                    egui::Frame::new().fill(if on { c.gamma_multiply(if p.dark { 0.25 } else { 0.14 }) } else { Color32::TRANSPARENT }).corner_radius(12).inner_margin(egui::Margin::symmetric(10, 3)).show(ui, |ui| {
                        ui.label(RichText::new(name).size(12.5).family(crate::theme::semibold()).color(if on { c } else { p.fg3 }));
                    });
                }
            });
            ui.add_space(8.0);
            // The ring: what is left of this phase, the digits in the middle.
            let d = (ui.available_width() - 20.0).clamp(150.0, 240.0);
            ui.vertical_centered(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(d), egui::Sense::hover());
                let c = rect.center();
                let r = d / 2.0 - 8.0;
                ui.painter().circle_stroke(c, r, Stroke::new(8.0, p.bg3));
                let frac = if len.is_zero() { 0.0 } else { rem.as_secs_f32() / len.as_secs_f32() };
                if frac > 0.0 {
                    let n = ((96.0 * frac).ceil() as usize).max(2);
                    let pts: Vec<egui::Pos2> = (0..=n)
                        .map(|i| {
                            let a = -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * frac * i as f32 / n as f32;
                            c + r * Vec2::new(a.cos(), a.sin())
                        })
                        .collect();
                    ui.painter().add(egui::Shape::line(pts, Stroke::new(8.0, col)));
                }
                ui.painter().text(c - Vec2::new(0.0, 6.0), egui::Align2::CENTER_CENTER, fmt_hms(ceil_secs(rem)), egui::FontId::monospace(d / 5.2), if self.pomo.run.running() { p.fg } else { p.fg2 });
                let sub = tf(format!("Phiên {}/{}", (self.pomo.set_done + u32::from(self.pomo.phase == Phase::Work)).min(self.s.cycles), self.s.cycles));
                ui.painter().text(c + Vec2::new(0.0, d / 7.0), egui::Align2::CENTER_CENTER, sub, egui::FontId::proportional(12.5), p.fg3);
            });
            ui.add_space(6.0);
            // Cycle dots: work sessions done in this set.
            centered(ui, "pomo-dots", |ui| {
                let n = self.s.cycles as usize;
                let (rect, _) = ui.allocate_exact_size(Vec2::new(n as f32 * 16.0, 12.0), egui::Sense::hover());
                for i in 0..n {
                    let ctr = egui::pos2(rect.left() + 8.0 + i as f32 * 16.0, rect.center().y);
                    if (i as u32) < self.pomo.set_done {
                        ui.painter().circle_filled(ctr, 4.5, phase_color(p, Phase::Work));
                    } else {
                        ui.painter().circle_stroke(ctr, 4.0, Stroke::new(1.2, p.fg3));
                    }
                }
            });
            ui.add_space(10.0);
            centered(ui, "pomo-btns", |ui| {
                let label = if self.pomo.run.running() { t("Tạm ngưng") } else if el.is_zero() { t("Bắt đầu") } else { t("Tiếp tục") };
                if ui.add(kit::primary(label, p).min_size(Vec2::new(110.0, 30.0))).on_hover_text(t("Phím Space")).clicked() {
                    self.pomo.run.toggle(Instant::now());
                }
                if kit::btn(ui, p, "arrow-right", t("Bỏ qua")).on_hover_text(t("Sang phần tiếp theo, không tính phiên này (phím S)")).clicked() {
                    self.skip_phase();
                }
                if ui.add_enabled(!el.is_zero() || self.pomo.set_done > 0 || self.pomo.phase != Phase::Work, |ui: &mut egui::Ui| kit::btn(ui, p, "refresh", t("Đặt lại"))).on_hover_text(t("Về phiên tập trung đầu tiên")).clicked() {
                    self.pomo = Pomo::default();
                }
            });
            ui.add_space(8.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(tf(format!("Hôm nay đã xong {} phiên tập trung", self.s.today_done))).color(p.fg2));
                if self.pomo.run.running() {
                    ui.label(RichText::new(tf(format!("Xong lúc {}", end_clock(chrono::Local::now().naive_local(), rem)))).size(12.0).color(p.fg3));
                }
            });
        });
        // Wide: the settings and the statistics side by side, so both show without scrolling.
        if ui.available_width() >= 900.0 {
            ui.spacing_mut().item_spacing.x = 10.0;
            ui.columns(2, |c| {
                c.iter_mut().for_each(|ui| ui.spacing_mut().item_spacing.x = 6.0);
                let bottom = self.pomo_settings_ui(&mut c[0], p);
                self.stats_ui(&mut c[1], p, Some(bottom));
            });
        } else {
            self.pomo_settings_ui(ui, p);
            self.stats_ui(ui, p, None);
        }
    }

    /// Returns where the card ends.
    fn pomo_settings_ui(&mut self, ui: &mut egui::Ui, p: &Palette) -> f32 {
        card(ui, p, |ui| {
            head(ui, p, t("Cài đặt"), |_| {});
            let running = self.pomo.run.running();
            // The phase under way cannot be made shorter than what has passed: it would end at once
            // and count as done. A typed number counts when finished ("30" is not 3 on the way).
            let cur = self.pomo.phase;
            let set = match cur {
                Phase::Work => self.s.work_min,
                Phase::Short => self.s.short_min,
                Phase::Long => self.s.long_min,
            };
            let least = field_low(self.pomo.run.elapsed(Instant::now()), set);
            let low = |ph: Phase| if ph == cur { least } else { 1 };
            egui::Grid::new("tb-timer-pomo-set").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
                for (ph, label, v, max) in [(Phase::Work, t("Tập trung (phút)"), &mut self.s.work_min, 180u32), (Phase::Short, t("Nghỉ ngắn (phút)"), &mut self.s.short_min, 60), (Phase::Long, t("Nghỉ dài (phút)"), &mut self.s.long_min, 120)] {
                    ui.label(RichText::new(label).color(p.fg2));
                    ui.add_sized([90.0, 30.0], egui::DragValue::new(v).range(low(ph)..=max).speed(0.2).update_while_editing(false));
                    ui.end_row();
                }
                ui.label(RichText::new(t("Số phiên trước nghỉ dài")).color(p.fg2));
                ui.add_sized([90.0, 30.0], egui::DragValue::new(&mut self.s.cycles).range(1..=12).speed(0.1).update_while_editing(false));
                ui.end_row();
                ui.label(RichText::new(t("Tự chạy giờ nghỉ")).color(p.fg2));
                // The two switches have the same labels: each in its own id scope.
                ui.push_id("auto-break", |ui| kit::seg(ui, p, &mut self.s.auto_next, &[(false, t("Tắt")), (true, t("Bật"))]));
                ui.end_row();
                ui.label(RichText::new(t("Tự chạy phiên tập trung")).color(p.fg2));
                let mut aw = self.s.auto_work();
                if ui.push_id("auto-work", |ui| kit::seg(ui, p, &mut aw, &[(false, t("Tắt")), (true, t("Bật"))])).inner {
                    self.s.auto_work = Some(aw);
                }
                ui.end_row();
            });
            if running {
                ui.add_space(4.0);
                ui.label(RichText::new(t("Đổi độ dài khi đang chạy sẽ áp dụng ngay cho phần hiện tại.")).size(11.5).color(p.fg3));
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if kit::btn(ui, p, "refresh", t("Về mặc định 25 / 5 / 15")).clicked() {
                    let d = Saved::default();
                    self.s.work_min = d.work_min.max(low(Phase::Work));
                    self.s.short_min = d.short_min.max(low(Phase::Short));
                    self.s.long_min = d.long_min.max(low(Phase::Long));
                    self.s.cycles = d.cycles;
                }
            });
        })
        .bottom()
    }

    /// The work sessions of the last two weeks as bars, with today, this week, the streak and the
    /// total. The card ends at `bottom` when it stands beside another one.
    fn stats_ui(&mut self, ui: &mut egui::Ui, p: &Palette, bottom: Option<f32>) {
        let ctx = ui.ctx().clone();
        let today = chrono::Local::now().date_naive();
        let days = last_days(&self.s.history, today, 14);
        let week: DayStat = days[7..].iter().fold(DayStat::default(), |a, (_, d)| DayStat { sessions: a.sessions + d.sessions, focus_min: a.focus_min + d.focus_min });
        let all: DayStat = self.s.history.values().fold(DayStat::default(), |a, d| DayStat { sessions: a.sessions + d.sessions, focus_min: a.focus_min + d.focus_min });
        let streak = streak(&self.s.history, today);
        if self.confirm_clear.is_some_and(|at| at.elapsed() > Duration::from_secs(4)) {
            self.confirm_clear = None;
        }
        card(ui, p, |ui| {
            head(ui, p, t("Thống kê"), |ui| {
                if self.s.history.is_empty() {
                    return;
                }
                let asking = self.confirm_clear.is_some();
                let label = if asking { t("Bấm lần nữa để xoá") } else { t("Xoá thống kê") };
                if kit::btn(ui, p, "trash", label).on_hover_text(t("Xoá số phiên đã lưu của mọi ngày")).clicked() {
                    if asking {
                        self.s.history.clear();
                        self.s.today_done = 0;
                        self.confirm_clear = None;
                        kit::toast(&ctx, kit::Kind::Info, t("Đã xoá thống kê Pomodoro"));
                    } else {
                        self.confirm_clear = Some(Instant::now());
                        ctx.request_repaint_after(Duration::from_secs(4));
                    }
                }
            });
            if all.sessions == 0 {
                ui.label(RichText::new(t("Chưa có phiên tập trung nào. Mỗi phiên chạy hết giờ sẽ được tính vào ngày hôm đó.")).color(p.fg2));
                if let Some(b) = bottom {
                    ui.set_min_height((b - 12.0 - ui.min_rect().top()).max(0.0));
                }
                return;
            }
            // The numbers.
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(18.0, 8.0);
                let today_s = days.last().map_or(DayStat::default(), |d| d.1);
                for (label, value) in [
                    (t("Hôm nay"), tf(format!("{} phiên · {}", today_s.sessions, fmt_mins(today_s.focus_min)))),
                    (t("7 ngày qua"), tf(format!("{} phiên · {}", week.sessions, fmt_mins(week.focus_min)))),
                    (t("Chuỗi ngày"), tf(format!("{} ngày", streak))),
                    (t("Tổng cộng"), tf(format!("{} phiên · {}", all.sessions, fmt_mins(all.focus_min)))),
                ] {
                    // Painted as one block of its exact size: a `vertical` in a wrapping row takes
                    // what is left of the row and folds its text instead of going to the next row.
                    let (a, b) = ui.fonts_mut(|f| (f.layout_no_wrap(label.to_string(), egui::FontId::proportional(11.5), p.fg3), f.layout_no_wrap(value, egui::FontId::new(13.0, crate::theme::semibold()), p.fg)));
                    let (r, _) = ui.allocate_exact_size(Vec2::new(a.size().x.max(b.size().x), a.size().y + 3.0 + b.size().y), egui::Sense::hover());
                    let below = r.min + Vec2::new(0.0, a.size().y + 3.0);
                    ui.painter().galley(r.min, a, p.fg3);
                    ui.painter().galley(below, b, p.fg);
                }
            });
            ui.add_space(10.0);
            // Bars: sessions per day, the last 14 days.
            let max = days.iter().map(|d| d.1.sessions).max().unwrap_or(0).max(1);
            let w = ui.available_width();
            let h = bottom.map_or(90.0, |b| b - 12.0 - 18.0 - ui.cursor().top()).clamp(90.0, 260.0);
            let (rect, _) = ui.allocate_exact_size(Vec2::new(w, h + 18.0), egui::Sense::hover());
            let slot = rect.width() / days.len() as f32;
            let bar_w = (slot * 0.6).clamp(6.0, 28.0);
            let col = phase_color(p, Phase::Work);
            ui.painter().hline(rect.x_range(), rect.top() + h, Stroke::new(1.0, p.border));
            for (i, (d, st)) in days.iter().enumerate() {
                let cx = rect.left() + slot * (i as f32 + 0.5);
                let bh = if st.sessions == 0 { 0.0 } else { (h - 14.0) * st.sessions as f32 / max as f32 };
                let bar = egui::Rect::from_min_max(egui::pos2(cx - bar_w / 2.0, rect.top() + h - bh.max(2.0)), egui::pos2(cx + bar_w / 2.0, rect.top() + h));
                ui.painter().rect_filled(bar, 3.0, if st.sessions == 0 { p.bg3 } else { col });
                if st.sessions > 0 {
                    ui.painter().text(egui::pos2(cx, bar.top() - 2.0), egui::Align2::CENTER_BOTTOM, st.sessions.to_string(), egui::FontId::proportional(10.5), p.fg2);
                }
                let is_today = *d == today;
                // Narrow: every other date, today always.
                if slot >= 32.0 || (days.len() - 1 - i) % 2 == 0 {
                    ui.painter().text(egui::pos2(cx, rect.top() + h + 3.0), egui::Align2::CENTER_TOP, d.format("%d/%m").to_string(), egui::FontId::proportional(10.0), if is_today { p.fg } else { p.fg3 });
                }
                let hit = egui::Rect::from_min_max(egui::pos2(cx - slot / 2.0, rect.top()), egui::pos2(cx + slot / 2.0, rect.bottom()));
                ui.interact(hit, ui.scope_id().with(("tb-timer-day", i)), egui::Sense::hover()).on_hover_text(tf(format!("{}: {} phiên · {}", d.format("%d/%m/%Y"), st.sessions, fmt_mins(st.focus_min))));
            }
        });
    }
}

/// What a click on a countdown's card asks of the list.
enum CardAct {
    /// The first click of "delete" on a started one.
    Ask,
    Remove,
}

/// One countdown: its label and buttons, the digits, what it does, its progress.
fn timer_card(ui: &mut egui::Ui, p: &Palette, x: &mut Timer, now: Instant, confirm: bool, edit_len: &mut Option<(u64, String, bool)>) -> Option<CardAct> {
    let mut act = None;
    let stroke = if x.done { Stroke::new(1.0, p.accent) } else { Stroke::new(1.0, p.border) };
    egui::Frame::new().fill(if x.done { kit::accent_bg(p) } else { p.bg2 }).stroke(stroke).corner_radius(8).inner_margin(egui::Margin::same(12)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.push_id(x.id, |ui| {
            ui.horizontal(|ui| {
                crate::icons::show(ui, if x.done { "bell" } else { "timer" }, 15.0, if x.done { p.accent } else { p.fg3 });
                let w = (ui.available_width() - 104.0).max(60.0);
                let base = short_len(x.base());
                let font = egui::FontId::new(14.0, crate::theme::semibold());
                let id = ui.make_persistent_id("label");
                // Not being edited, a label too long for the field ends in "…": it is drawn over
                // the field, whose own text would be cut through a letter.
                let short = (!ui.memory(|m| m.has_focus(id))).then(|| kit::elide_with(&x.label, w - 8.0, |s| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), font.clone(), p.fg).size().x))).filter(|s| *s != x.label);
                let mut edit = egui::TextEdit::singleline(&mut x.label).id(id).hint_text(base).frame(egui::Frame::NONE).desired_width(w).min_size(Vec2::new(0.0, 24.0)).align(egui::Align2::LEFT_CENTER).font(font.clone());
                if short.is_some() {
                    edit = edit.text_color(egui::Color32::TRANSPARENT);
                }
                let out = edit.show(ui);
                if let Some(s) = short {
                    ui.painter().text(egui::pos2(out.text_clip_rect.left(), out.response.rect.center().y), egui::Align2::LEFT_CENTER, s, font, p.fg);
                    out.response.response.clone().on_hover_text(x.label.as_str());
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let started = !x.done && !x.run.elapsed(now).is_zero();
                    if kit::icon_btn_on(ui, p, "trash", if confirm { t("Bấm lần nữa để xoá hẹn giờ") } else { t("Xoá hẹn giờ") }, confirm).clicked() {
                        if confirm || !started {
                            act = Some(CardAct::Remove);
                        } else {
                            act = Some(CardAct::Ask);
                        }
                    }
                    let editing = edit_len.as_ref().is_some_and(|e| e.0 == x.id);
                    if kit::icon_btn_on(ui, p, "edit", t("Đổi thời lượng"), editing).clicked() {
                        *edit_len = if editing { None } else { Some((x.id, short_len(x.base()), true)) };
                    }
                    if kit::icon_btn_on(ui, p, "swap", t("Lặp lại: hết giờ thì báo rồi tự chạy lại từ đầu"), x.repeat).clicked() {
                        x.repeat = !x.repeat;
                        // A finished timer set to repeat starts its next round.
                        if x.repeat && x.done {
                            x.rewind();
                            x.run.start(Instant::now());
                        }
                    }
                });
            });
            if edit_len.as_ref().is_some_and(|e| e.0 == x.id) {
                if let Some(d) = len_editor(ui, p, edit_len) {
                    x.set_len(d, Instant::now());
                }
            }
            let rem = x.remaining(now);
            let size = (ui.available_width() / 7.0).clamp(28.0, 46.0);
            ui.horizontal_wrapped(|ui| {
                let col = if x.done { p.accent } else if x.run.running() { p.fg } else { p.fg2 };
                digits(ui, &fmt_hms(ceil_secs(rem)), size, col);
                ui.add_space(8.0);
                if x.done {
                    ui.label(RichText::new(t("Hết giờ!")).family(crate::theme::semibold()).size(15.0).color(p.accent));
                    ui.add_space(8.0);
                }
                // The buttons are one group, as wide as last frame, so the row wraps them under
                // the digits when narrow instead of running past the right edge.
                let key = ui.scope_id().with("tb-timer-btns");
                let bw: f32 = ui.data(|d| d.get_temp(key)).unwrap_or(0.0);
                let group = ui.allocate_ui_with_layout(Vec2::new(bw, size + 6.0), Layout::left_to_right(Align::Center), |ui| {
                    if x.done {
                        // Both start over: the rounds of an earlier repeat are not carried on.
                        if ui.add(kit::primary(t("Chạy lại"), p).min_size(Vec2::new(0.0, 30.0))).clicked() {
                            x.rewind();
                            x.run.start(Instant::now());
                        }
                        if kit::btn(ui, p, "check", t("Tắt chuông")).on_hover_text(t("Đưa về lúc đầu, không chạy")).clicked() {
                            x.rewind();
                        }
                    } else {
                        let (icon, tip) = if x.run.running() { ("pause", t("Tạm ngưng")) } else { ("play", if rem == x.total { t("Bắt đầu") } else { t("Tiếp tục") }) };
                        if kit::btn(ui, p, icon, "").on_hover_text(tip).clicked() {
                            x.run.toggle(Instant::now());
                        }
                        if kit::btn(ui, p, "refresh", "").on_hover_text(t("Đặt lại")).clicked() {
                            let was = x.run.running();
                            x.rewind();
                            if was {
                                x.run.start(Instant::now());
                            }
                        }
                    }
                    if kit::btn(ui, p, "plus", &tf(format!("{} phút", 1))).on_hover_text(t("Thêm 1 phút cho lượt này")).clicked() {
                        x.add_minute(Instant::now());
                    }
                });
                let used = group.response.rect.width();
                if (used - bw).abs() > 0.5 {
                    ui.data_mut(|d| d.insert_temp(key, used));
                    ui.ctx().request_repaint();
                }
            });
            // Always there, so the cards of one row are equally high.
            let mut line = vec![short_len(x.total)];
            if x.run.running() {
                line.push(tf(format!("Xong lúc {}", end_clock(chrono::Local::now().naive_local(), rem))));
            }
            if x.repeat || x.rounds > 0 {
                line.push(tf(format!("Lặp lại · đã xong {} lượt", x.rounds)));
            }
            let line = line.join(" · ");
            ui.add(egui::Label::new(RichText::new(line).size(12.0).color(p.fg3)).truncate());
            let frac = if x.total.is_zero() { 0.0 } else { 1.0 - rem.as_secs_f32() / x.total.as_secs_f32() };
            progress(ui, p, frac, if x.done { p.accent } else if x.run.running() { p.accent } else { p.fg3 });
        });
    });
    act
}

/// The big digits of a countdown, centred by their ink in a row of `size` + 6: the line box of a
/// large font is not centred on its digits, which stood 5 px above the buttons beside them.
fn digits(ui: &mut egui::Ui, text: &str, size: f32, col: Color32) {
    let g = ui.fonts_mut(|f| f.layout_no_wrap(text.to_string(), egui::FontId::monospace(size), col));
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(g.size().x, size + 6.0), egui::Sense::hover());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
    let y = rect.center().y - g.mesh_bounds.center().y;
    ui.painter().galley(egui::pos2(rect.left(), y), g, col);
}

/// The row that types a countdown's length again; the new length when it is applied. Closes
/// itself then, and on Esc or "Huỷ".
fn len_editor(ui: &mut egui::Ui, p: &Palette, edit: &mut Option<(u64, String, bool)>) -> Option<Duration> {
    let (_, text, focus) = edit.as_mut()?;
    let (mut apply, mut close) = (false, false);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let r = ui.add(egui::TextEdit::singleline(text).font(egui::FontId::monospace(13.0)).hint_text(t("vd. 90s, 1h 5m, @14:30")).desired_width(150.0).min_size(Vec2::new(0.0, 30.0)).align(egui::Align2::LEFT_CENTER));
        if std::mem::take(focus) {
            r.request_focus();
        }
        // Enter with a length that cannot be read keeps the field for a correction.
        if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            apply = true;
            r.request_focus();
        }
        close = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Escape));
        let ok = parse_len(text).is_some();
        apply |= ui.add_enabled(ok, kit::primary(t("Áp dụng"), p)).on_hover_text(t("Đếm lại từ đầu với thời lượng này (Enter)")).on_disabled_hover_text(t("Không đọc được thời lượng (tối đa 99 giờ)")).clicked();
        close |= kit::btn(ui, p, "close", t("Huỷ")).on_hover_text("Esc").clicked();
    });
    ui.add_space(4.0);
    let len = parse_len(text).filter(|_| apply);
    if close || len.is_some() {
        *edit = None;
    }
    len
}

/// Minutes as "45 phút" or "2 giờ 5 phút".
fn fmt_mins(m: u32) -> String {
    if m < 60 { tf(format!("{} phút", m)) } else { tf(format!("{} giờ {} phút", m / 60, m % 60)) }
}

/// Asks where to save the laps and writes them as CSV (with a BOM so Excel reads UTF-8).
fn export_laps(ctx: &egui::Context, rows: &[LapRow]) {
    let name = format!("laps-{}.csv", chrono::Local::now().format("%Y%m%d-%H%M"));
    let Some(path) = rfd::FileDialog::new().set_title(t("Xuất bảng vòng")).set_file_name(name).add_filter("CSV", &["csv"]).save_file() else { return };
    match crate::theme::write_atomic(&path, &format!("\u{feff}{}", laps_csv(rows))) {
        Ok(()) => kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã lưu {}", path.display()))),
        Err(e) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không lưu được tệp: {}", e))),
    }
}

// ---------- small widgets ----------

fn green(p: &Palette) -> Color32 {
    if p.dark { Color32::from_rgb(0x3f, 0xb9, 0x50) } else { Color32::from_rgb(0x1a, 0x7f, 0x37) }
}

fn red(p: &Palette) -> Color32 {
    if p.dark { Color32::from_rgb(0xf8, 0x51, 0x49) } else { Color32::from_rgb(0xcf, 0x22, 0x2e) }
}

fn phase_color(p: &Palette, ph: Phase) -> Color32 {
    match ph {
        Phase::Work => red(p),
        Phase::Short => green(p),
        Phase::Long => p.accent,
    }
}

/// A bordered card filling the width; returns where it is.
fn card(ui: &mut egui::Ui, p: &Palette, add: impl FnOnce(&mut egui::Ui)) -> egui::Rect {
    let r = egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(egui::Margin::same(12)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui);
    });
    ui.add_space(10.0);
    r.response.rect
}

/// A card title with actions on the right.
fn head(ui: &mut egui::Ui, p: &Palette, title: &str, right: impl FnOnce(&mut egui::Ui)) {
    head_row(ui, title, RichText::new(title).family(crate::theme::semibold()).size(13.5).color(p.fg), right);
}

/// A text with actions on the right. When both did not fit on one line (measured when last
/// drawn), the actions go on their own line under the text instead of over it.
fn head_row(ui: &mut egui::Ui, name: &str, title: RichText, right: impl FnOnce(&mut egui::Ui)) {
    // Keyed without digits, so a count in the title does not lose the measure.
    let key = ui.scope_id().with(("tb-timer-head", name.chars().filter(|c| !c.is_ascii_digit()).collect::<String>()));
    let need: f32 = ui.data(|d| d.get_temp(key)).unwrap_or(0.0);
    let (tw, rw);
    if need > ui.available_width() {
        tw = ui
            .horizontal(|ui| {
                ui.set_min_height(30.0);
                ui.label(title).rect.width()
            })
            .inner;
        rw = ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 30.0), Layout::right_to_left(Align::Center), right).response.rect.width();
    } else {
        (tw, rw) = ui
            .horizontal(|ui| {
                ui.set_min_height(30.0);
                let tw = ui.label(title).rect.width();
                (tw, ui.with_layout(Layout::right_to_left(Align::Center), right).response.rect.width())
            })
            .inner;
    }
    let w = tw + rw + 2.0 * ui.spacing().item_spacing.x;
    if (w - need).abs() > 0.5 {
        ui.data_mut(|d| d.insert_temp(key, w));
        ui.ctx().request_repaint();
    }
    ui.add_space(4.0);
}

/// A text that takes exactly `w` and cuts with "…" (full text on hover).
fn cell(ui: &mut egui::Ui, w: f32, text: RichText) -> egui::Response {
    ui.allocate_ui_with_layout(Vec2::new(w, 24.0), Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_width(w);
        ui.add(egui::Label::new(text).truncate())
    })
    .inner
}

/// A row centred in the available width (its width is measured on the frame before).
fn centered(ui: &mut egui::Ui, id: &str, add: impl FnOnce(&mut egui::Ui)) {
    let key = ui.scope_id().with(("tb-timer-center", id));
    let w: f32 = ui.data(|d| d.get_temp(key)).unwrap_or(0.0);
    ui.horizontal(|ui| {
        ui.add_space(((ui.available_width() - w) / 2.0).max(0.0));
        let start = ui.cursor().left();
        add(ui);
        let used = ui.min_rect().right() - start;
        if (used - w).abs() > 0.5 {
            ui.data_mut(|d| d.insert_temp(key, used));
            ui.ctx().request_repaint();
        }
    });
}

/// A thin rounded progress bar.
fn progress(ui: &mut egui::Ui, p: &Palette, frac: f32, col: Color32) {
    ui.add_space(6.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 4.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 2.0, p.bg3);
    let f = frac.clamp(0.0, 1.0);
    if f > 0.0 {
        let r = egui::Rect::from_min_size(rect.min, Vec2::new(rect.width() * f, rect.height()));
        ui.painter().rect_filled(r, 2.0, col);
    }
}

/// The room of `alert_controls`: the sound list (120), three 24 px buttons and the gaps.
const CONTROLS_W: f32 = 214.0;
/// The width of the sound list, and the least it shrinks to.
const SOUND_W: f32 = 120.0;
const SOUND_MIN_W: f32 = 84.0;

/// How wide `status_chip` draws `text`: its margins, the icon, the gap and the text.
fn chip_width(ui: &egui::Ui, text: &str) -> f32 {
    ui.fonts_mut(|f| f.layout_no_wrap(text.to_string(), egui::FontId::monospace(12.0), Color32::WHITE).size().x) + 16.0 + 12.0 + 4.0
}

/// A small pill in the toolbar for what runs on another page.
fn status_chip(ui: &mut egui::Ui, p: &Palette, icon: &str, text: &str, tip: &str) {
    egui::Frame::new().fill(p.bg3).corner_radius(10).inner_margin(egui::Margin::symmetric(8, 3)).show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        crate::icons::show(ui, icon, 12.0, p.accent);
        ui.label(RichText::new(text).monospace().size(12.0).color(p.fg));
    })
    .response
    .on_hover_text(tip);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_held_key_is_one_press() {
        use egui::Event;
        let ev = |key, repeat, modifiers| Event::Key { key, physical_key: None, pressed: true, repeat, modifiers };
        let mut i = egui::InputState::default();
        i.events = vec![ev(Key::R, false, Modifiers::NONE), ev(Key::R, true, Modifiers::NONE), ev(Key::S, true, Modifiers::NONE), ev(Key::L, false, Modifiers::CTRL)];
        assert!(take_press(&mut i, Key::R));
        // The repeats are taken too, and do nothing.
        assert!(!take_press(&mut i, Key::R) && !take_press(&mut i, Key::S));
        assert!(!take_press(&mut i, Key::L), "Ctrl+L is another key");
        assert_eq!(i.events.len(), 1);
    }

    #[test]
    fn a_phase_at_its_end_keeps_its_length_in_the_field() {
        assert_eq!(field_low(Duration::from_secs(25 * 60), 25), 25);
        assert_eq!(field_low(Duration::from_millis(25 * 60_000 + 40), 25), 25);
        assert_eq!(field_low(Duration::from_secs(10 * 60), 25), 11);
        assert_eq!(field_low(ZERO, 25), 1);
    }

    #[test]
    fn only_a_countdown_stopped_on_its_way_is_paused() {
        let t0 = Instant::now();
        let at = |n: u64| t0 + Duration::from_secs(n);
        let mut x = Timer { id: 1, label: String::new(), total: Duration::from_secs(120), extra: ZERO, run: Run::default(), done: false, repeat: false, rounds: 0 };
        assert!(!x.paused(at(5)), "not started");
        x.run.start(t0);
        assert!(!x.paused(at(5)), "running");
        x.run.pause(at(10));
        assert!(x.paused(at(20)));
        x.done = true;
        assert!(!x.paused(at(20)), "finished");
    }

    #[test]
    fn a_new_length_starts_the_countdown_over() {
        let t0 = Instant::now();
        let at = |n: u64| t0 + Duration::from_secs(n);
        let new = Duration::from_secs(600);
        let mut x = Timer { id: 1, label: String::new(), total: Duration::from_secs(120), extra: Duration::from_secs(60), run: Run { acc: ZERO, since: Some(t0) }, done: false, repeat: false, rounds: 0 };
        x.set_len(new, at(30));
        assert_eq!((x.total, x.extra, x.remaining(at(40))), (new, ZERO, Duration::from_secs(590)));
        // A paused one stays paused, a finished one runs.
        x.run.pause(at(40));
        x.set_len(new, at(50));
        assert!(!x.run.running());
        assert_eq!(x.remaining(at(90)), new);
        x.run.stop_at(new);
        x.done = true;
        x.set_len(new, at(100));
        assert!(x.run.running() && !x.done);
    }

    fn secs(s: &str) -> Option<f64> {
        parse_duration(s).map(|d| d.as_secs_f64())
    }

    #[test]
    fn parses_units() {
        assert_eq!(secs("90s"), Some(90.0));
        assert_eq!(secs("1h 5m"), Some(3900.0));
        assert_eq!(secs("1h5m30s"), Some(3930.0));
        assert_eq!(secs("2m30"), Some(150.0));
        assert_eq!(secs("1h 30"), Some(5400.0));
        assert_eq!(secs("1h 2m 3"), Some(3723.0));
        assert_eq!(secs("1.5h"), Some(5400.0));
        assert_eq!(secs("1,5 h"), Some(5400.0));
        assert_eq!(secs("  25 min "), Some(1500.0));
        assert_eq!(secs("2 Hours 3 Minutes"), Some(7380.0));
        assert_eq!(secs("5 phút"), Some(300.0));
        assert_eq!(secs("1 giờ 30 phút 15 giây"), Some(5415.0));
        assert_eq!(secs("1 tiếng"), Some(3600.0));
        assert_eq!(secs("0.5s"), Some(0.5));
    }

    #[test]
    fn parses_bare_and_colon_forms() {
        assert_eq!(secs("25"), Some(1500.0));
        assert_eq!(secs("0.5"), Some(30.0));
        assert_eq!(secs("1:30"), Some(90.0));
        assert_eq!(secs("90:00"), Some(5400.0));
        assert_eq!(secs("1:02:03"), Some(3723.0));
        assert_eq!(secs("0:00:05"), Some(5.0));
    }

    #[test]
    fn rejects_bad_lengths() {
        for s in ["", "   ", "abc", "5x", "1:", ":30", "1:60", "1:60:00", "1:2:3:4", "0", "0s", "0:00", "-5m", "100h", "1m 30s 5", "5 5", "m5", "1.2.3m", "1:3a"] {
            assert_eq!(parse_duration(s), None, "{s:?}");
        }
        assert!(parse_duration("99h").is_some());
    }

    #[test]
    fn formats_times() {
        assert_eq!(fmt_hms(0), "00:00");
        assert_eq!(fmt_hms(65), "01:05");
        assert_eq!(fmt_hms(3599), "59:59");
        assert_eq!(fmt_hms(3600), "1:00:00");
        assert_eq!(fmt_hms(36_000 + 61), "10:01:01");
        assert_eq!(fmt_sw(Duration::from_millis(0)), "00:00.00");
        assert_eq!(fmt_sw(Duration::from_millis(61_239)), "01:01.23");
        assert_eq!(fmt_sw(Duration::from_millis(3_723_456)), "1:02:03.45");
        assert_eq!(fmt_delta(520), "+0.52");
        assert_eq!(fmt_delta(-1305), "−1.30");
        assert_eq!(fmt_delta(0), "+0.00");
        assert_eq!(fmt_delta(62_310), "+01:02.31");
        assert_eq!(short_len(Duration::from_secs(1500)), "25m");
        assert_eq!(short_len(Duration::from_secs(90)), "1m 30s");
        assert_eq!(short_len(Duration::from_secs(3900)), "1h 5m");
        assert_eq!(short_len(Duration::from_millis(400)), "0s");
    }

    #[test]
    fn countdown_rounds_up_and_ticks_on_seconds() {
        assert_eq!(ceil_secs(Duration::from_millis(300)), 1);
        assert_eq!(ceil_secs(Duration::from_secs(5)), 5);
        assert_eq!(ceil_secs(Duration::from_millis(5001)), 6);
        assert_eq!(ceil_secs(ZERO), 0);
        assert_eq!(until_tick(Duration::from_millis(4250)), Duration::from_millis(250));
        assert_eq!(until_tick(Duration::from_secs(4)), Duration::from_secs(1));
    }

    #[test]
    fn run_pauses_and_resumes() {
        let t0 = Instant::now();
        let s = |n: u64| t0 + Duration::from_secs(n);
        let mut r = Run::default();
        assert_eq!(r.elapsed(s(5)), ZERO);
        r.start(s(0));
        r.start(s(3)); // a second start changes nothing
        assert_eq!(r.elapsed(s(4)), Duration::from_secs(4));
        r.pause(s(10));
        assert!(!r.running());
        assert_eq!(r.elapsed(s(50)), Duration::from_secs(10));
        r.toggle(s(60));
        assert_eq!(r.elapsed(s(65)), Duration::from_secs(15));
        // A clock read before its start (clock skew) never goes negative.
        assert_eq!(r.elapsed(s(59)), Duration::from_secs(10));
        r.stop_at(Duration::from_secs(12));
        assert_eq!(r.elapsed(s(100)), Duration::from_secs(12));
    }

    #[test]
    fn repeating_timer_rounds_keep_their_rhythm() {
        let m = |x: u64| Duration::from_millis(x);
        // Noticed 40 ms late: one round, and the next one is already 40 ms in.
        assert_eq!(next_round(m(60_040), m(60_000)), (1, m(40)));
        // Exactly at the end.
        assert_eq!(next_round(m(60_000), m(60_000)), (1, ZERO));
        // After a sleep of three and a half rounds.
        assert_eq!(next_round(m(210_000), m(60_000)), (3, m(30_000)));
        // Called early (should not happen) still counts one round and never underflows.
        assert_eq!(next_round(m(10), m(60_000)), (1, ZERO));
        // A zero length does not divide by zero.
        assert_eq!(next_round(m(5), ZERO).0, 5_000_000);
    }

    #[test]
    fn timer_remaining_and_name() {
        let t0 = Instant::now();
        let mut x = Timer { id: 1, label: "  ".into(), total: Duration::from_secs(90), extra: ZERO, run: Run::default(), done: false, repeat: false, rounds: 0 };
        assert_eq!(x.name(), "1m 30s");
        x.run.start(t0);
        assert_eq!(x.remaining(t0 + Duration::from_secs(30)), Duration::from_secs(60));
        assert_eq!(x.remaining(t0 + Duration::from_secs(200)), ZERO);
        x.label = " Trà ".into();
        assert_eq!(x.name(), "Trà");
    }

    #[test]
    fn an_added_minute_is_for_one_round() {
        let t0 = Instant::now();
        let s = Duration::from_secs;
        let mut x = Timer { id: 1, label: String::new(), total: s(300), extra: ZERO, run: Run::default(), done: false, repeat: true, rounds: 2 };
        x.run.start(t0);
        x.add_minute(t0);
        x.add_minute(t0);
        assert_eq!((x.total, x.extra, x.base()), (s(420), s(120), s(300)));
        assert_eq!(x.name(), "5m");
        // The longer round ends at 420 s; the next ones are 300 s again.
        assert_eq!(end_round(s(420), x.total, x.extra), (1, ZERO));
        assert_eq!(end_round(s(420 + 300 + 10), x.total, x.extra), (2, s(10)));
        // Saved with it, and restored after the longer round ended.
        let st = snapshot(&x, t0, 1_800_000_000_000);
        assert_eq!((st.total_ms, st.extra_ms), (420_000, 120_000));
        let (run, done, ended) = restore_run(&st, 1_800_000_430_000, t0);
        assert_eq!((run.elapsed(t0), done, ended), (s(10), false, 1));
        x.rewind();
        assert_eq!((x.total, x.extra, x.rounds, x.run.running()), (s(300), ZERO, 0, false));
        // A finished one runs on for that minute.
        x.run.stop_at(x.total);
        x.done = true;
        x.add_minute(t0);
        assert!(!x.done && x.run.running());
        assert_eq!(x.remaining(t0), s(60));
        // At the limit nothing changes.
        x.total = Duration::from_secs(MAX_SECS as u64);
        x.extra = ZERO;
        x.add_minute(t0);
        assert_eq!(x.extra, ZERO);
    }

    #[test]
    fn a_running_phase_is_not_cut_short() {
        assert_eq!(least_min(ZERO), 1);
        assert_eq!(least_min(Duration::from_secs(59)), 1);
        assert_eq!(least_min(Duration::from_secs(60)), 2);
        assert_eq!(least_min(Duration::from_secs(1799)), 30);
    }

    #[test]
    fn a_countdown_to_a_time_ends_at_that_time() {
        // 14:29:59.999 once the length was cut to milliseconds.
        let now = chrono::NaiveDate::from_ymd_opt(2026, 12, 13).unwrap().and_hms_nano_opt(14, 10, 30, 123_999_999).unwrap();
        assert_eq!(end_clock(now, until_clock("@14:30", now).unwrap()), "14:30");
        assert_eq!(end_clock(now, until_clock("@0:00", now).unwrap()), "00:00 14/12");
    }

    #[test]
    fn laps_have_splits_and_deltas() {
        let ms = Duration::from_millis;
        let rows = lap_rows(&[ms(10_000), ms(22_000), ms(31_500)]);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0], LapRow { n: 1, lap: ms(10_000), split: ms(10_000), delta: None });
        assert_eq!(rows[1], LapRow { n: 2, lap: ms(12_000), split: ms(22_000), delta: Some(2000) });
        assert_eq!(rows[2], LapRow { n: 3, lap: ms(9_500), split: ms(31_500), delta: Some(-2500) });
        assert_eq!(best_worst(&rows), Some((3, 2)));
        assert_eq!(lap_mean(&rows), Some(ms(10_500)));
        assert_eq!(lap_mean(&[]), None);
        assert_eq!(best_worst(&rows[..1]), None);
        assert_eq!(best_worst(&lap_rows(&[ms(5), ms(10)])), None);
        let text = laps_text(&rows);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[1], "1\t00:10.00\t00:10.00\t");
        assert_eq!(lines[3], "3\t00:09.50\t00:31.50\t−2.50");
    }

    #[test]
    fn pomodoro_cycle() {
        let mut ph = Phase::Work;
        let mut done = 0;
        let mut seq = Vec::new();
        for _ in 0..9 {
            (ph, done) = after(ph, done, 4);
            seq.push(ph);
        }
        use Phase::*;
        assert_eq!(seq, vec![Short, Work, Short, Work, Short, Work, Long, Work, Short]);
        assert_eq!(after(Work, 0, 1), (Long, 1));
        assert_eq!(after(Work, 0, 0), (Long, 1));
        let s = Saved::default();
        assert_eq!(phase_len(&s, Work), Duration::from_secs(1500));
        assert_eq!(phase_len(&s, Short), Duration::from_secs(300));
        assert_eq!(phase_len(&s, Long), Duration::from_secs(900));
    }

    #[test]
    fn day_rolls_over() {
        let mut s = Saved { today: "2026-12-11".into(), today_done: 7, ..Saved::default() };
        roll_day(&mut s, "2026-12-11");
        assert_eq!(s.today_done, 7);
        roll_day(&mut s, "2026-12-12");
        assert_eq!((s.today.as_str(), s.today_done), ("2026-12-12", 0));
    }

    #[test]
    fn saved_round_trip_and_clean() {
        let s = Saved { page: Page::Pomodoro, work_min: 50, auto_next: true, today: "2026-12-12".into(), today_done: 3, ..Saved::default() };
        let back: Saved = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
        let old: Saved = serde_json::from_str(r#"{"work_min":0,"cycles":99}"#).unwrap();
        let c = clean(old);
        assert_eq!((c.work_min, c.cycles, c.short_min), (1, 12, 5));
    }

    fn day(s: &str) -> chrono::NaiveDate {
        chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    #[test]
    fn sessions_are_recorded_per_day() {
        let mut s = Saved { today: "2026-12-12".into(), today_done: 2, ..Saved::default() };
        record_session(&mut s, "2026-12-13", 25);
        record_session(&mut s, "2026-12-13", 50);
        assert_eq!((s.today.as_str(), s.today_done), ("2026-12-13", 2));
        assert_eq!(s.history["2026-12-13"], DayStat { sessions: 2, focus_min: 75 });
        // Only the last year is kept.
        let mut d = day("2024-01-01");
        for _ in 0..400 {
            record_session(&mut s, &d.format("%Y-%m-%d").to_string(), 25);
            d += chrono::Duration::days(1);
        }
        assert_eq!(s.history.len(), KEEP_DAYS);
        assert!(!s.history.contains_key("2024-01-01"));
    }

    #[test]
    fn old_files_move_today_into_history() {
        let mut s = Saved { today: "2026-12-13".into(), today_done: 3, work_min: 30, ..Saved::default() };
        migrate_today(&mut s, "2026-12-13");
        assert_eq!(s.history["2026-12-13"], DayStat { sessions: 3, focus_min: 90 });
        // Not twice, and not a stale day.
        migrate_today(&mut s, "2026-12-13");
        assert_eq!(s.history["2026-12-13"].sessions, 3);
        let mut old = Saved { today: "2026-12-01".into(), today_done: 3, ..Saved::default() };
        migrate_today(&mut old, "2026-12-13");
        assert!(old.history.is_empty());
    }

    #[test]
    fn last_days_and_streak() {
        let mut h = BTreeMap::new();
        for (k, n) in [("2026-12-10", 1), ("2026-12-11", 2), ("2026-12-12", 4)] {
            h.insert(k.to_string(), DayStat { sessions: n, focus_min: n * 25 });
        }
        let d = last_days(&h, day("2026-12-13"), 4);
        assert_eq!(d.iter().map(|x| x.1.sessions).collect::<Vec<_>>(), vec![1, 2, 4, 0]);
        assert_eq!(d[0].0, day("2026-12-10"));
        assert_eq!(d[3].0, day("2026-12-13"));
        // Nothing yet today: the streak up to yesterday still counts.
        assert_eq!(streak(&h, day("2026-12-13")), 3);
        assert_eq!(streak(&h, day("2026-12-12")), 3);
        assert_eq!(streak(&h, day("2026-12-14")), 0);
        h.insert("2026-12-13".into(), DayStat { sessions: 1, focus_min: 25 });
        assert_eq!(streak(&h, day("2026-12-13")), 4);
        assert_eq!(streak(&BTreeMap::new(), day("2026-12-13")), 0);
    }

    #[test]
    fn presets_are_checked_and_deduplicated() {
        let mut v = Vec::new();
        assert!(add_preset(&mut v, " Trà ", " 3m "));
        assert_eq!(v[0], Preset { label: "Trà".into(), len: "3m".into() });
        // The same length written another way is the same preset.
        assert!(!add_preset(&mut v, "Trà", "3:00"));
        assert!(add_preset(&mut v, "", "3m"));
        assert!(!add_preset(&mut v, "x", "abc"));
        assert_eq!(preset_text(&v[0]), "Trà · 3m");
        assert_eq!(preset_text(&v[1]), "3m");
        for i in 0..30 {
            add_preset(&mut v, &format!("p{i}"), "1m");
        }
        assert_eq!(v.len(), MAX_PRESETS);
        assert_eq!(v.last().unwrap().label, "p29");
    }

    #[test]
    fn clean_drops_bad_presets_and_days() {
        let mut s = Saved::default();
        s.presets = vec![Preset { label: "a".into(), len: "5m".into() }, Preset { label: "b".into(), len: "nope".into() }];
        s.history.insert("2026-12-13".into(), DayStat { sessions: 1, focus_min: 25 });
        s.history.insert("garbage".into(), DayStat { sessions: 1, focus_min: 25 });
        s.history.insert("2026-12-12".into(), DayStat::default());
        let c = clean(s);
        assert_eq!(c.presets.len(), 1);
        assert_eq!(c.history.keys().collect::<Vec<_>>(), vec!["2026-12-13"]);
        // Old files without the new fields load with defaults.
        let old: Saved = serde_json::from_str(r#"{"work_min":25,"sound":true}"#).unwrap();
        assert_eq!(old.sound_kind, SoundKind::Exclamation);
        assert!(old.presets.is_empty() && old.history.is_empty());
        let s = Saved { sound_kind: SoundKind::Question, ..Saved::default() };
        let back: Saved = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.sound_kind, SoundKind::Question);
    }

    #[test]
    fn end_clock_shows_time_and_date_past_midnight() {
        let now = chrono::NaiveDate::from_ymd_opt(2026, 12, 13).unwrap().and_hms_opt(14, 10, 30).unwrap();
        assert_eq!(end_clock(now, Duration::from_secs(25 * 60)), "14:35");
        assert_eq!(end_clock(now, ZERO), "14:10");
        assert_eq!(end_clock(now, Duration::from_secs(10 * 3600)), "00:10 14/12");
    }

    #[test]
    fn stopwatch_repaints_only_as_fast_as_its_digits() {
        let el = Duration::from_millis(5_250);
        assert_eq!(sw_wait(el, true, true), Duration::from_millis(33));
        assert_eq!(sw_wait(el, true, false), Duration::from_millis(100));
        // Off its page only whole seconds show: wait for the next one.
        assert_eq!(sw_wait(el, false, true), Duration::from_millis(750));
        assert_eq!(sw_wait(Duration::from_secs(3), false, false), Duration::from_secs(1));
    }

    #[test]
    fn skipping_work_does_not_count_it() {
        use Phase::*;
        assert_eq!(skip_to(Work, 0, 4), (Short, 0));
        assert_eq!(skip_to(Work, 2, 4), (Short, 2));
        assert_eq!(skip_to(Work, 3, 4), (Long, 3));
        assert_eq!(skip_to(Short, 2, 4), (Work, 2));
        assert_eq!(skip_to(Long, 4, 4), (Work, 0));
    }

    #[test]
    fn auto_start_work_follows_the_old_setting() {
        let old: Saved = serde_json::from_str(r#"{"auto_next":true}"#).unwrap();
        assert!(old.auto_next && old.auto_work());
        let s = Saved { auto_next: true, auto_work: Some(false), ..Saved::default() };
        assert!(!s.auto_work());
        let back: Saved = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.auto_work, Some(false));
        assert!(!Saved::default().auto_work());
    }

    #[test]
    fn laps_export_as_csv() {
        let ms = Duration::from_millis;
        let rows = lap_rows(&[ms(10_000), ms(22_000), ms(31_500)]);
        let csv = laps_csv(&rows);
        let lines: Vec<&str> = csv.split("\r\n").collect();
        assert_eq!(lines.len(), 5);
        assert!(lines[0].starts_with("#,") && lines[0].ends_with(",lap_ms,split_ms,delta_ms"));
        assert_eq!(lines[1], "1,00:10.00,00:10.00,,10000,10000,");
        assert_eq!(lines[3], "3,00:09.50,00:31.50,-2.50,9500,31500,-2500");
        assert_eq!(lines[4], "");
    }

    #[test]
    fn countdown_to_a_clock_time() {
        let now = chrono::NaiveDate::from_ymd_opt(2026, 12, 13).unwrap().and_hms_opt(14, 10, 30).unwrap();
        let secs = |x: &str| until_clock(x, now).map(|d| d.as_secs());
        assert_eq!(secs("@14:30"), Some(19 * 60 + 30));
        assert_eq!(secs(" Lúc 14h30 "), Some(19 * 60 + 30));
        assert_eq!(secs("at 15"), Some(49 * 60 + 30));
        assert_eq!(secs("đến 15h"), Some(49 * 60 + 30));
        assert_eq!(secs("@14:10:45"), Some(15));
        // Passed today: tomorrow.
        assert_eq!(secs("@9:00"), Some(24 * 3600 - (5 * 3600 + 10 * 60 + 30)));
        assert_eq!(secs("@14:10:30"), Some(24 * 3600));
        for bad in ["14:30", "@", "@24:00", "@12:60", "@1:2:3:4", "@ab", "lúc 7pm", "@123", "at"] {
            assert_eq!(until_clock(bad, now), None, "{bad:?}");
        }
        // A plain length is still a length.
        assert_eq!(parse_len("1:30"), Some(Duration::from_secs(90)));
        assert!(parse_len("@7:00").is_some());
    }

    #[test]
    fn clock_presets_are_kept() {
        let mut v = Vec::new();
        assert!(add_preset(&mut v, "Họp", "@14:30"));
        assert!(!add_preset(&mut v, "Họp", " @14:30 "));
        assert!(!add_preset(&mut v, "x", "@25:00"));
        assert_eq!(preset_text(&v[0]), "Họp · @14:30");
        let c = clean(Saved { presets: v, ..Saved::default() });
        assert_eq!(c.presets.len(), 1);
    }

    #[test]
    fn countdowns_survive_a_restart() {
        let t0 = Instant::now();
        let wall = 1_800_000_000_000i64;
        let s = Duration::from_secs;
        let mut x = Timer { id: 1, label: "Trà".into(), total: s(300), extra: ZERO, run: Run::default(), done: false, repeat: false, rounds: 0 };
        // Running, 60 s in: it ends 240 s from now, on a whole second.
        x.run.start(t0);
        let st = snapshot(&x, t0 + s(60), wall + 400);
        assert_eq!(st.end_ms, Some(wall + 240_000));
        assert_eq!(st.left_ms, 0);
        // The same frame after frame, so it is not written again and again.
        assert_eq!(snapshot(&x, t0 + Duration::from_millis(60_016), wall + 416), st);
        // Back 100 s later: 140 s left, running.
        let (run, done, ended) = restore_run(&st, wall + 100_000, t0);
        assert!(run.running() && !done && ended == 0);
        assert_eq!(s(300).saturating_sub(run.elapsed(t0)), s(140));
        // Back after its end: done, and said once.
        let (run, done, ended) = restore_run(&st, wall + 900_000, t0);
        assert!(!run.running() && done && ended == 1);
        // A repeating one counts the rounds missed and keeps its rhythm.
        let rep = SavedTimer { repeat: true, ..st.clone() };
        let (run, done, ended) = restore_run(&rep, wall + 240_000 + 650_000, t0);
        assert!(run.running() && !done);
        assert_eq!(ended, 3);
        assert_eq!(run.elapsed(t0), s(50));
        // Paused: what was left stays left.
        x.run.pause(t0 + s(100));
        let st = snapshot(&x, t0 + s(500), wall);
        assert_eq!((st.end_ms, st.left_ms), (None, 200_000));
        let (run, done, _) = restore_run(&st, wall + 5_000_000, t0);
        assert!(!run.running() && !done);
        assert_eq!(run.elapsed(t0), s(100));
        // Done stays done.
        let st = SavedTimer { total_ms: 1000, done: true, ..SavedTimer::default() };
        assert_eq!(restore_run(&st, wall, t0), (Run { acc: s(1), since: None }, true, 0));
        // Saved and read back; a bad entry is dropped.
        let sv = Saved { timers: vec![snapshot(&x, t0, wall), SavedTimer::default()], ..Saved::default() };
        let back: Saved = serde_json::from_str(&serde_json::to_string(&sv).unwrap()).unwrap();
        assert_eq!(clean(back).timers.len(), 1);
    }

    #[test]
    fn the_stopwatch_survives_a_restart() {
        let now = Instant::now();
        let secs = Duration::from_secs;
        assert_eq!(snapshot_sw(&Run::default(), &[], now, 1_000_000, None), None);
        // Paused at 90 s with two laps: the same after any time away.
        let st = snapshot_sw(&Run { acc: secs(90), since: None }, &[secs(30), secs(70)], now, 1_000_000, None).unwrap();
        assert_eq!(st, SavedSw { elapsed_ms: 90_000, start_ms: None, splits_ms: vec![30_000, 70_000] });
        let (run, splits) = restore_sw(&st, 9_000_000, now);
        assert_eq!((run.acc, run.since, splits), (secs(90), None, vec![secs(30), secs(70)]));
        // Running for 90 s, the app closed for 10 s more.
        let st = snapshot_sw(&Run { acc: secs(90), since: Some(now) }, &[secs(30)], now, 1_000_000, None).unwrap();
        assert_eq!(st.start_ms, Some(910_000));
        let (run, _) = restore_sw(&st, 1_010_000, now);
        assert!(run.running());
        assert_eq!(run.acc, secs(100));
        // A system clock set back never goes before the last lap.
        assert_eq!(restore_sw(&st, 0, now).0.acc, secs(30));
        // Jitter between frames keeps the saved start; a real pause moves it.
        let run = Run { acc: secs(90), since: Some(now) };
        assert_eq!(snapshot_sw(&run, &[], now, 1_000_040, Some(910_000)).unwrap().start_ms, Some(910_000));
        assert_eq!(snapshot_sw(&run, &[], now, 1_000_500, Some(910_000)).unwrap().start_ms, Some(910_500));
    }

    #[test]
    fn saved_ends_do_not_flap_by_a_second() {
        assert_eq!(steady_end(Some(5000), Some(6000)), Some(5000));
        assert_eq!(steady_end(Some(5000), Some(4000)), Some(5000));
        assert_eq!(steady_end(Some(5000), Some(7000)), Some(7000));
        assert_eq!(steady_end(None, Some(7000)), Some(7000));
        assert_eq!(steady_end(Some(5000), None), None);
    }

    #[test]
    fn pomodoro_survives_a_restart() {
        let t0 = Instant::now();
        let wall = 1_800_000_000_000i64;
        let s = Duration::from_secs;
        let len = s(1500);
        // At its start nothing is saved.
        assert_eq!(snapshot_pomo(&Pomo::default(), len, t0, wall), None);
        // Running, 100 s in: it ends 1400 s from now, on a whole second.
        let mut x = Pomo { phase: Phase::Work, run: Run::default(), set_done: 2 };
        x.run.start(t0);
        let st = snapshot_pomo(&x, len, t0 + s(100), wall + 300).unwrap();
        assert_eq!(st, SavedPomo { phase: Phase::Work, set_done: 2, elapsed_ms: 0, end_ms: Some(wall + 1_400_000) });
        // Back 400 s later: 1000 s left, running.
        let (back, ended) = restore_pomo(&st, len, wall + 400_000, t0);
        assert!(back.run.running() && ended.is_none());
        assert_eq!((back.phase, back.set_done), (Phase::Work, 2));
        assert_eq!(len - back.run.elapsed(t0), s(1000));
        // Back after its end: stopped at the end, and when it ended is told.
        let (back, ended) = restore_pomo(&st, len, wall + 2_000_000, t0);
        assert_eq!(ended, Some(wall + 1_400_000));
        assert!(!back.run.running());
        assert_eq!(back.run.elapsed(t0), len);
        // Paused: how far it went stays.
        x.run.pause(t0 + s(100));
        let st = snapshot_pomo(&x, len, t0 + s(900), wall).unwrap();
        assert_eq!((st.elapsed_ms, st.end_ms), (100_000, None));
        let (back, ended) = restore_pomo(&st, len, wall + 9_000_000, t0);
        assert!(!back.run.running() && ended.is_none());
        assert_eq!(back.run.elapsed(t0), s(100));
        // A phase made shorter than what was saved does not underflow.
        let (back, _) = restore_pomo(&st, s(60), wall, t0);
        assert_eq!(back.run.elapsed(t0), s(60));
        // Saved and read back; an old file without it loads as not started.
        let sv = Saved { pomo: Some(SavedPomo { phase: Phase::Long, ..st }), ..Saved::default() };
        let read: Saved = serde_json::from_str(&serde_json::to_string(&sv).unwrap()).unwrap();
        assert_eq!(read.pomo, sv.pomo);
        let old: Saved = serde_json::from_str(r#"{"work_min":25}"#).unwrap();
        assert_eq!(old.pomo, None);
    }
}
