//! Gõ Việt: a Vietnamese input method for every app, like the small typing tools Vietnamese
//! Windows users keep in the tray, built into DevSuite.
//!
//! A low-level keyboard hook (on its own thread, with a message loop) feeds letters to the
//! engine in `vnengine`; when a key changes the word it is swallowed and the difference is typed
//! with SendInput (backspaces, then Unicode characters). A tray icon shows V / E: click to switch,
//! right-click for the menu. Ctrl+Shift (or Alt+Z) switches from any app. A watchdog puts the
//! hook in again when Windows takes it away; a hook Windows refuses is shown in the tab.
//!
//! The settings tab: on/off, Telex / VNI, tone place, spell check, switch key, apps left out,
//! per-app memory, abbreviations, a box to try typing and a text converter.

use crate::theme::Palette;
use crate::vnengine::{self, Method, Opts, Typer};
use eframe::egui::{self, Color32, RichText};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
pub enum Hotkey {
    #[default]
    CtrlShift,
    AltZ,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct Config {
    /// Vietnamese on (V) or off (E).
    pub on: bool,
    pub method: Method,
    pub modern: bool,
    pub spell: bool,
    pub hotkey: Hotkey,
    pub beep: bool,
    /// Remember on / off for each app.
    pub per_app: bool,
    /// Start the input method with DevSuite.
    pub autostart: bool,
    /// Apps (exe names, lower case) where it never types.
    pub excluded: Vec<String>,
    pub macros_on: bool,
    /// Abbreviation → text, expanded when the word ends.
    pub macros: Vec<(String, String)>,
    /// An abbreviation typed with a capital or in capitals expands that way too ("Vn", "VN").
    pub macro_case: bool,
    /// The first letter of a sentence becomes a capital (off by default).
    pub auto_cap: bool,
    /// A word that is not Vietnamese goes back to the keys typed when it ends ("keep", not "kêp").
    pub restore: bool,
    /// Words that always stay as typed though their keys spell a Vietnamese one ("test" → "tét").
    pub keep: Vec<String>,
    pub app_state: HashMap<String, bool>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            on: true,
            method: Method::Telex,
            modern: true,
            spell: true,
            hotkey: Hotkey::CtrlShift,
            beep: false,
            per_app: false,
            autostart: true,
            excluded: vec![],
            macros_on: true,
            macros: vec![("vn".into(), "Việt Nam".into()), ("ko".into(), "không".into())],
            macro_case: false,
            auto_cap: false,
            restore: true,
            keep: vec![],
            app_state: HashMap::new(),
        }
    }
}

impl Config {
    fn opts(&self) -> Opts {
        Opts { method: self.method, modern: self.modern, spell: self.spell, auto_cap: self.auto_cap, restore: self.restore }
    }

    /// The app `exe` (lower case) is one the input method does not touch.
    fn leaves_out(&self, exe: &str) -> bool {
        self.excluded.iter().any(|x| x == exe)
    }
}

fn config_path() -> std::path::PathBuf {
    devsuite_server::default_data_dir().join("native-vietkey.json")
}

/// The settings file was there at the start but could not be read: what it holds (abbreviations)
/// is not in memory, so it must not be replaced before a copy of it is kept.
static UNREAD: AtomicBool = AtomicBool::new(false);

fn load() -> Config {
    let path = config_path();
    // A file that is there but cannot be read now (held open by a backup or an antivirus) is tried
    // a few times; if it stays shut, the first save keeps a copy of it (see `write_cfg`).
    let mut tries = 0;
    let bytes = loop {
        match std::fs::read(&path) {
            Ok(b) => break b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Config::default(),
            Err(_) if tries < 5 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(40));
            }
            Err(_) => {
                UNREAD.store(true, Ordering::SeqCst);
                return Config::default();
            }
        }
    };
    let text = String::from_utf8_lossy(&bytes);
    serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap_or_else(|_| {
        // Unreadable settings are kept aside: the next save would replace them for good, and
        // the abbreviations in them may still be picked out by hand. (An empty file has nothing
        // to keep and must not replace an older copy.)
        if !text.trim().is_empty() && !no_writes() {
            let _ = std::fs::copy(&path, path.with_extension("json.bak"));
        }
        Config::default()
    })
}

/// Writes the settings as they are now. One writer at a time and always the newest settings:
/// two saves at once (a switch by hotkey while the tab saves) could leave a mixed, unreadable
/// file, and with it the abbreviations. Written beside the file first and then swapped in, so a
/// crash or a full disk keeps the old file whole. Never written in place: when the swap fails
/// (something holds the file open) the old file stays, the write is tried once more a moment
/// later, and if that fails too the tab shows why.
fn save_now() {
    if no_writes() {
        return;
    }
    if write_cfg().is_err() {
        later(|| {
            std::thread::sleep(std::time::Duration::from_millis(800));
            if let Err(e) = write_cfg() {
                let ctx = lock().ctx.clone();
                if let Some(ctx) = ctx {
                    crate::kit::toast(&ctx, crate::kit::Kind::Error, crate::i18n::tf(format!("Không lưu được cài đặt Gõ Việt (tệp cũ được giữ nguyên): {e}")));
                }
            }
        });
    }
}

/// A save asked by the tab is waiting (see `save_soon`).
static SAVE_DUE: AtomicBool = AtomicBool::new(false);

/// Saves a moment later, off the UI thread: the tab commits on every keystroke in its boxes, and
/// a synced write per key made typing in the abbreviation table lag. Several asks in a row make
/// one write, of the newest settings. `stop` (also run when the app closes) writes what waits.
fn save_soon() {
    if no_writes() || SAVE_DUE.swap(true, Ordering::SeqCst) {
        return;
    }
    later(|| {
        std::thread::sleep(std::time::Duration::from_millis(400));
        if SAVE_DUE.swap(false, Ordering::SeqCst) {
            save_now();
        }
    });
}

/// Writes a save that `save_soon` still holds, now.
fn flush_save() {
    if SAVE_DUE.swap(false, Ordering::SeqCst) {
        save_now();
    }
}

/// Writes the settings as they are now, swapped in whole (see `save_now`).
fn write_cfg() -> Result<(), String> {
    if no_writes() {
        return Ok(());
    }
    static WRITING: Mutex<()> = Mutex::new(());
    let _one = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    let c = lock().cfg.clone();
    let t = serde_json::to_string_pretty(&c).map_err(|e| e.to_string())?;
    let path = config_path();
    if UNREAD.load(Ordering::SeqCst) {
        if path.exists() {
            std::fs::copy(&path, path.with_extension("json.bak")).map_err(|e| e.to_string())?;
        }
        UNREAD.store(false, Ordering::SeqCst);
    }
    crate::theme::write_atomic(&path, &t)
}

/// Screenshot and test runs never write the user's settings.
fn no_writes() -> bool {
    cfg!(test) || std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some()
}

/// Runs slow work (a file, a sound, the UI's own locks, Explorer) on a short-lived thread. The
/// hook thread must never wait: Windows drops a keyboard hook that answers late, without a word.
fn later(f: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new().name("vietkey-bg".into()).spawn(f);
}

struct Shared {
    cfg: Config,
    typer: Typer,
    fg: isize,
    exe: String,
    /// Apps seen in front lately, newest first (to pick from when leaving one out).
    recent: Vec<String>,
    /// The word being typed is stuck to a character before it ("hasaki.vn", "a@vn"): it is part
    /// of an address or a name, not an abbreviation.
    glued: bool,
    /// `glued` of the word before the Space just typed (a Backspace goes on with that word).
    glued_before: bool,
    /// The window in front is one of DevSuite's own.
    own_fg: bool,
    /// Where the caret is in a sentence (for the capital at its start); not known is `Mid`.
    sentence: vnengine::Sentence,
    /// The first letter of the word being typed was made a capital.
    capped: bool,
    ctx: Option<egui::Context>,
    /// The tray menu asked to show the settings tab.
    open_tab: bool,
}

fn shared() -> &'static Mutex<Shared> {
    static S: OnceLock<Mutex<Shared>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(Shared { cfg: load(), typer: Typer::default(), fg: 0, exe: String::new(), recent: vec![], glued: false, glued_before: false, own_fg: false, sentence: vnengine::Sentence::Mid, capped: false, ctx: None, open_tab: false }))
}

/// The shared state. A panic that poisoned the lock must not stop typing for good (or crash the
/// app on its next frame): the state is taken as it is.
fn lock() -> std::sync::MutexGuard<'static, Shared> {
    shared().lock().unwrap_or_else(|e| e.into_inner())
}

/// Wakes the app's window (its own V / E follows a switch made from another app).
fn repaint() {
    // The lock is released before egui's own lock is asked for.
    let ctx = lock().ctx.clone();
    if let Some(ctx) = ctx {
        ctx.request_repaint();
    }
}

static RUNNING: AtomicBool = AtomicBool::new(false);
/// The tab's simulation box has the focus: keys typed into DevSuite's own window pass as they
/// are (the box shows what the engine makes of them). Other apps are never affected.
static RAW: AtomicBool = AtomicBool::new(false);
/// When the tab last said so (ms): a tab no longer drawn (another tool chosen with the box still
/// focused) stops counting after a moment. The tab repaints every second while the box is focused.
static RAW_AT: AtomicU64 = AtomicU64::new(0);

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// The simulation box has the focus now (said by the tab within the last two seconds).
fn raw_keys() -> bool {
    RAW.load(Ordering::SeqCst) && now_ms().saturating_sub(RAW_AT.load(Ordering::SeqCst)) < 2000
}
/// `stop` was asked (also seen by a thread that is still starting and has no message queue yet).
static STOP: AtomicBool = AtomicBool::new(false);
static THREAD: AtomicU32 = AtomicU32::new(0);
static TRAY: AtomicIsize = AtomicIsize::new(0);

/// Why the input method could not start (the keyboard hook was refused); cleared by `start`.
static FAILED: Mutex<Option<String>> = Mutex::new(None);
/// Times the watchdog found the hook taken away by Windows and put it in again.
static REHOOKED: AtomicU32 = AtomicU32::new(0);

pub fn running() -> bool {
    RUNNING.load(Ordering::SeqCst)
}

pub fn failure() -> Option<String> {
    FAILED.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn set_failure(e: Option<String>) {
    *FAILED.lock().unwrap_or_else(|e| e.into_inner()) = e;
}

pub fn config() -> Config {
    lock().cfg.clone()
}

/// Changes the settings in place, under the lock (without writing the file).
fn update(f: impl FnOnce(&mut Config)) {
    let tray_changed = {
        let mut s = lock();
        let old = (s.cfg.on, s.cfg.method, s.cfg.modern, s.cfg.spell);
        f(&mut s.cfg);
        // Only a change in how keys are read ends the word. The tab sets the config on every
        // keystroke in its abbreviation boxes: ending the word there made Vietnamese impossible
        // to type into them.
        if old != (s.cfg.on, s.cfg.method, s.cfg.modern, s.cfg.spell) {
            s.typer.reset();
        }
        (old.0, old.1) != (s.cfg.on, s.cfg.method)
    };
    // The icon shows only V / E and the method: not redrawn (by Explorer) on every keystroke.
    if tray_changed {
        refresh_tray();
    }
}

/// The tab's edits of one frame: `edited` is what the tab made of its copy `before`. Only what
/// the tab changed is taken; the rest stays as it is now, so a switch made meanwhile by the hotkey
/// or the tray (on / off, an app's memory) is not undone by the tab's older copy.
fn merge(before: &Config, edited: &Config, current: &Config) -> Config {
    macro_rules! pick {
        ($f:ident) => {
            if edited.$f != before.$f { edited.$f.clone() } else { current.$f.clone() }
        };
    }
    // App by app: the hook adds apps while the tab can only forget some.
    let mut app_state = current.app_state.clone();
    for k in before.app_state.keys() {
        if !edited.app_state.contains_key(k) {
            app_state.remove(k);
        }
    }
    for (k, v) in &edited.app_state {
        if before.app_state.get(k) != Some(v) {
            app_state.insert(k.clone(), *v);
        }
    }
    Config {
        on: pick!(on),
        method: pick!(method),
        modern: pick!(modern),
        spell: pick!(spell),
        hotkey: pick!(hotkey),
        beep: pick!(beep),
        per_app: pick!(per_app),
        autostart: pick!(autostart),
        excluded: pick!(excluded),
        macros_on: pick!(macros_on),
        macros: pick!(macros),
        macro_case: pick!(macro_case),
        auto_cap: pick!(auto_cap),
        restore: pick!(restore),
        keep: pick!(keep),
        app_state,
    }
}

/// Saves what the tab changed of its copy `before` (see `merge`).
fn commit(before: &Config, edited: &Config) {
    update(|cur| *cur = merge(before, edited, cur));
    save_soon();
}

// ------------------------------------------------------------------ abbreviation files

/// The first line of the files we write starts with this, in every version so far.
const MACRO_HEADER: &str = "# Gõ Việt";
/// In the header of files whose abbreviations have a \ before a # ; or \ at their start (a line
/// starting with # or ; is a note). Files of earlier versions have not: there a \ is just that.
const KEY_ESCAPES: &str = "\\# \\; \\\\";

fn escape_key(k: &str) -> String {
    if k.starts_with(['#', ';', '\\']) { format!("\\{k}") } else { k.to_string() }
}

fn unescape_key(k: &str) -> &str {
    k.strip_prefix('\\').filter(|r| r.starts_with(['#', ';', '\\'])).unwrap_or(k)
}

/// A text on one line of our file. Spaces at its ends are written \s: the reader drops bare ones
/// (files edited by hand have them around the separator).
fn escape(s: &str) -> String {
    let s = s.replace('\\', "\\\\").replace('\t', "\\t").replace('\r', "").replace('\n', "\\n");
    let body = s.trim_matches(' ');
    let lead = if body.is_empty() { 0 } else { s.len() - s.trim_start_matches(' ').len() };
    let trail = s.len() - lead - body.len();
    format!("{}{body}{}", "\\s".repeat(lead), "\\s".repeat(trail))
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('s') => out.push(' '),
            Some('\\') => out.push('\\'),
            Some(o) => {
                out.push('\\');
                out.push(o);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// The abbreviations as a text file: a line each, "abbreviation=text" (a Tab instead of the = for
/// an abbreviation that has = or : in it). Line breaks and Tabs in the text are written \n, \t,
/// spaces at its ends \s; an abbreviation starting with # or ; gets a \ before it.
fn export_macros(m: &[(String, String)]) -> String {
    let mut out = format!("{MACRO_HEADER} — gõ tắt: từ tắt=thay bằng ({KEY_ESCAPES})\r\n");
    for (k, v) in m.iter().filter(|(k, _)| !k.trim().is_empty()) {
        let k = k.trim();
        let sep = if k.contains(['=', ':']) { '\t' } else { '=' };
        out.push_str(&format!("{}{sep}{}\r\n", escape_key(k), escape(v)));
    }
    out
}

/// The abbreviations as JSON: a list of {"key", "value"} in their order.
fn export_macros_json(m: &[(String, String)]) -> String {
    let list: Vec<serde_json::Value> = m.iter().filter(|(k, _)| !k.trim().is_empty()).map(|(k, v)| serde_json::json!({ "key": k.trim(), "value": v })).collect();
    serde_json::to_string_pretty(&list).unwrap_or_else(|_| "[]".into())
}

/// What was read from an abbreviation file.
#[derive(Debug, Default, PartialEq)]
struct ParsedMacros {
    /// Each abbreviation once, in the order of the file (the last of a repeated one counts).
    items: Vec<(String, String)>,
    /// Abbreviations that came more than once in the file.
    dups: usize,
    /// Lines or entries that are not an abbreviation (no separator, empty or several words).
    skipped: usize,
}

impl ParsedMacros {
    fn push(&mut self, k: &str, v: String) {
        let k = k.trim();
        if k.is_empty() || k.chars().any(char::is_whitespace) {
            self.skipped += 1;
            return;
        }
        if let Some(i) = self.items.iter().position(|(o, _)| o == k) {
            self.items.remove(i);
            self.dups += 1;
        }
        self.items.push((k.to_string(), v));
    }
}

/// Reads an abbreviation file: JSON (a list of {"key","value"} or [key, value], or one object of
/// key: value), or text with a line each, "từ=thay bằng", "từ:thay bằng" or a Tab between the
/// two. Lines starting with # or ; are notes; an abbreviation is one word. Only a file of ours
/// (its header among the notes at the top) has \n, \t, \s: elsewhere "C:\new" is just that.
fn read_macros(text: &str) -> ParsedMacros {
    let text = text.trim_start_matches('\u{feff}');
    let t = text.trim_start();
    if t.starts_with('[') || t.starts_with('{') {
        if let Some(p) = read_macros_json(t) {
            return p;
        }
    }
    let header = text.lines().map(str::trim).take_while(|l| l.is_empty() || l.starts_with(['#', ';'])).find(|l| l.starts_with(MACRO_HEADER));
    let ours = header.is_some();
    let key_escapes = header.is_some_and(|h| h.contains(KEY_ESCAPES));
    let mut p = ParsedMacros::default();
    for line in text.lines() {
        let t = line.trim_end_matches('\r').trim_start();
        if t.is_empty() || t.starts_with('#') || t.starts_with(';') {
            continue;
        }
        // A Tab first (ours, and keys with = or :); else whichever of = and : comes first, so
        // "url=https://a.vn" keeps its colon.
        let split = t.split_once('\t').or_else(|| t.find(['=', ':']).map(|i| (&t[..i], &t[i + 1..])));
        let Some((k, v)) = split else {
            p.skipped += 1;
            continue;
        };
        let k = if key_escapes { unescape_key(k) } else { k };
        // Ours: only plain blanks go, a no-break space at an end belongs to the text.
        p.push(k, if ours { unescape(v.trim_matches([' ', '\t'])) } else { v.trim().to_string() });
    }
    p
}

fn read_macros_json(text: &str) -> Option<ParsedMacros> {
    use serde_json::Value;
    let v: Value = serde_json::from_str(text).ok()?;
    let mut p = ParsedMacros::default();
    let str_of = |v: &Value| match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    };
    match v {
        Value::Object(m) => {
            for (k, v) in m {
                match str_of(&v) {
                    Some(v) => p.push(&k, v),
                    None => p.skipped += 1,
                }
            }
        }
        Value::Array(a) => {
            for e in a {
                let pair = match &e {
                    Value::Array(x) if x.len() == 2 => x[0].as_str().map(str::to_string).zip(str_of(&x[1])),
                    Value::Object(o) => {
                        let field = |names: &[&str]| names.iter().find_map(|n| o.get(*n).and_then(&str_of));
                        field(&["key", "abbr", "short", "from"]).zip(field(&["value", "text", "expand", "to"]))
                    }
                    _ => None,
                };
                match pair {
                    Some((k, v)) => p.push(&k, v),
                    None => p.skipped += 1,
                }
            }
        }
        _ => return None,
    }
    Some(p)
}

/// The abbreviations of a file, each once (see `read_macros`).
#[cfg(test)]
fn parse_macros(text: &str) -> Vec<(String, String)> {
    read_macros(text).items
}

/// How an abbreviation of a file stands against the list.
#[derive(Clone, Debug, PartialEq)]
enum Incoming {
    New,
    /// Known, with this other text now.
    Changed(String),
    Same,
}

/// Each abbreviation of a file with how it stands against `list` (for the preview).
fn plan_import(list: &[(String, String)], items: &[(String, String)]) -> Vec<Incoming> {
    // Worked out on every frame of the preview: a lookup per row, not a walk through the list. The
    // first of a repeated one counts, as when typing.
    let mut known: HashMap<&str, &String> = HashMap::with_capacity(list.len());
    for (k, v) in list {
        known.entry(k).or_insert(v);
    }
    items
        .iter()
        .map(|(k, v)| match known.get(k.as_str()) {
            None => Incoming::New,
            Some(old) if *old == v => Incoming::Same,
            Some(old) => Incoming::Changed(old.to_string()),
        })
        .collect()
}

/// Takes the abbreviations of a file into the list: new ones at the end; a known one takes the
/// new text only with `overwrite`. Gives (added, changed).
fn apply_import(list: &mut Vec<(String, String)>, items: Vec<(String, String)>, overwrite: bool) -> (usize, usize) {
    if overwrite {
        return add_macros(list, items);
    }
    let new: Vec<(String, String)> = items.into_iter().filter(|(k, _)| !list.iter().any(|(o, _)| o == k)).collect();
    add_macros(list, new)
}

/// Adds abbreviations to the list: a new one goes at the end, a known one takes the new text.
/// Gives (added, changed).
fn add_macros(list: &mut Vec<(String, String)>, new: Vec<(String, String)>) -> (usize, usize) {
    let (mut added, mut changed) = (0, 0);
    for (k, v) in new {
        match list.iter_mut().find(|(o, _)| *o == k) {
            Some(e) if e.1 != v => {
                e.1 = v;
                changed += 1;
            }
            Some(_) => {}
            None => {
                list.push((k, v));
                added += 1;
            }
        }
    }
    (added, changed)
}

/// An app (exe name, lower case) the user could mean to leave out: not DevSuite and not a part of
/// Windows that is always there without a window of its own to type in.
fn pickable(name: &str) -> bool {
    const SHELL: &[&str] = &["applicationframehost.exe", "textinputhost.exe", "shellexperiencehost.exe", "startmenuexperiencehost.exe", "searchhost.exe", "searchapp.exe", "lockapp.exe", "systemsettingsbroker.exe", "dwm.exe", "csrss.exe"];
    name.ends_with(".exe") && !name.starts_with("devsuite") && !SHELL.contains(&name)
}

/// The apps to offer for leaving out: exe names, lower case, once each, sorted; not DevSuite, not
/// those left out already and not the parts of Windows that are always there without a window
/// of their own to type in.
fn app_choices(names: impl IntoIterator<Item = String>, excluded: &[String]) -> Vec<String> {
    let mut v: Vec<String> = names.into_iter().map(|n| n.trim().to_lowercase()).filter(|n| pickable(n) && !excluded.contains(n)).collect();
    v.sort();
    v.dedup();
    v
}

/// The apps that have a window on the screen now (exe names only).
pub fn running_apps() -> Vec<String> {
    #[cfg(windows)]
    unsafe {
        use windows::core::BOOL;
        use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM};
        use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
        use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindow, GetWindowTextLengthW, GetWindowThreadProcessId, IsWindowVisible, GW_OWNER};
        unsafe extern "system" fn each(h: HWND, l: LPARAM) -> BOOL {
            unsafe {
                // Top-level windows that show and have a title: what the user sees as an app.
                if IsWindowVisible(h).as_bool() && GetWindow(h, GW_OWNER).is_err() && GetWindowTextLengthW(h) > 0 {
                    let mut pid = 0u32;
                    GetWindowThreadProcessId(h, Some(&mut pid));
                    (*(l.0 as *mut Vec<u32>)).push(pid);
                }
            }
            BOOL(1)
        }
        let mut pids: Vec<u32> = vec![];
        let _ = EnumWindows(Some(each), LPARAM(&mut pids as *mut Vec<u32> as isize));
        let mut names = vec![];
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return names };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        if Process32FirstW(snap, &mut e).is_ok() {
            loop {
                if pids.contains(&e.th32ProcessID) {
                    let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
                    names.push(String::from_utf16_lossy(&e.szExeFile[..n]));
                }
                if Process32NextW(snap, &mut e).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        names
    }
    #[cfg(not(windows))]
    vec![]
}

pub fn is_on() -> bool {
    lock().cfg.on
}

pub fn toggle() {
    let mut s = lock();
    // Switched with the mouse (tray, the app's own switch): no key told which window is in front
    // now, and the state is remembered for that one.
    #[cfg(windows)]
    win::adopt_front(&mut s);
    toggle_locked(&mut s);
}

fn toggle_locked(s: &mut Shared) {
    s.cfg.on = !s.cfg.on;
    s.typer.reset();
    if s.cfg.per_app && !s.exe.is_empty() {
        let (exe, on) = (s.exe.clone(), s.cfg.on);
        s.cfg.app_state.insert(exe, on);
    }
    // This runs inside the keyboard hook too, under the lock: the sound, the file and the
    // repaint (egui holds its lock while it draws) wait elsewhere.
    let (beep, on) = (s.cfg.beep, s.cfg.on);
    later(move || {
        repaint();
        #[cfg(windows)]
        if beep {
            use windows::Win32::System::Diagnostics::Debug::MessageBeep;
            use windows::Win32::UI::WindowsAndMessaging::{MB_ICONASTERISK, MB_OK};
            unsafe {
                let _ = MessageBeep(if on { MB_OK } else { MB_ICONASTERISK });
            }
        }
        #[cfg(not(windows))]
        let _ = (beep, on);
        save_now();
    });
    refresh_tray();
}

pub fn recent_apps() -> Vec<String> {
    lock().recent.clone()
}

/// The tray menu's "Settings…" was picked: show the tab (taken once).
pub fn take_open_request() -> bool {
    std::mem::take(&mut lock().open_tab)
}

/// Another Vietnamese input method running now (two at once would mark every word twice): the
/// file name of its program, as Task Manager shows it.
pub fn other_ime() -> Option<String> {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
        // The start of the program names of the usual Vietnamese input methods.
        const KNOWN: &[&str] = &["evkey", "unikey", "openkey", "gotiengviet", "vietkey"];
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut found = None;
        if Process32FirstW(snap, &mut e).is_ok() {
            loop {
                let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
                let name = String::from_utf16_lossy(&e.szExeFile[..n]).to_lowercase();
                if !name.starts_with("devsuite") {
                    if KNOWN.iter().any(|k| name.starts_with(k)) {
                        found = Some(String::from_utf16_lossy(&e.szExeFile[..n]));
                        break;
                    }
                }
                if Process32NextW(snap, &mut e).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        found
    }
    #[cfg(not(windows))]
    None
}

/// Starts the keyboard hook and the tray icon (once). Not in screenshot or test runs.
pub fn start(ctx: &egui::Context) {
    lock().ctx = Some(ctx.clone());
    if cfg!(test) || std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() || RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    STOP.store(false, Ordering::SeqCst);
    set_failure(None);
    // No thread, no hook: not "running" (it would never be started again).
    #[cfg(windows)]
    if let Err(e) = std::thread::Builder::new().name("vietkey".into()).spawn(win::run) {
        set_failure(Some(e.to_string()));
        RUNNING.store(false, Ordering::SeqCst);
    }
    #[cfg(not(windows))]
    RUNNING.store(false, Ordering::SeqCst);
}

pub fn stop() {
    // Runs when the app closes: an edit of the last moment is not lost.
    flush_save();
    // The flag first, then the thread id: a thread that is still starting reads them the other
    // way round, so one of the two always sees the stop.
    STOP.store(true, Ordering::SeqCst);
    #[cfg(windows)]
    {
        win::remove_icon();
        let tid = THREAD.load(Ordering::SeqCst);
        if tid != 0 {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::PostThreadMessageW(tid, windows::Win32::UI::WindowsAndMessaging::WM_QUIT, Default::default(), Default::default());
            }
        }
    }
}

fn refresh_tray() {
    #[cfg(windows)]
    {
        let h = TRAY.load(Ordering::SeqCst);
        if h != 0 {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(Some(windows::Win32::Foundation::HWND(h as _)), win::WM_REFRESH, Default::default(), Default::default());
            }
        }
    }
}

#[cfg(windows)]
mod win {
    use super::*;
    use windows::core::{w, PCWSTR, PWSTR};
    use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::{GetCurrentThreadId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    use windows::Win32::UI::Shell::{Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW};
    use windows::Win32::UI::WindowsAndMessaging::*;

    /// Marks our own SendInput events so the hook lets them through.
    const MAGIC: usize = 0x5649_4554; // "VIET"
    const WM_TRAY: u32 = WM_APP + 1;
    pub const WM_REFRESH: u32 = WM_APP + 2;
    /// The "TaskbarCreated" message: Explorer started again and its new taskbar has no icons.
    static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
    /// A mouse button went down: the caret may be anywhere, the next key starts a new word. Only
    /// a flag, read at the next key: the mouse hook runs for every mouse move and never waits.
    static CLICKED: AtomicBool = AtomicBool::new(false);
    /// Ctrl and Shift are both down with nothing else pressed or clicked: release switches.
    static PENDING: AtomicBool = AtomicBool::new(false);
    /// The Z of Alt+Z is still held: its repeats are swallowed, they do not switch again.
    static HOT_HELD: AtomicBool = AtomicBool::new(false);
    /// The last window in front that is an app's, as Windows tells of each change (0: not known).
    static FRONT: AtomicIsize = AtomicIsize::new(0);

    // Declared here: the windows crate has them under a feature this crate does not turn on. This
    // only tells of windows coming to the front; it sees no input.
    type WinEventProc = unsafe extern "system" fn(isize, u32, HWND, i32, i32, u32, u32);
    #[link(name = "user32")]
    unsafe extern "system" {
        fn SetWinEventHook(min: u32, max: u32, module: isize, f: WinEventProc, pid: u32, tid: u32, flags: u32) -> isize;
        fn UnhookWinEvent(hook: isize) -> i32;
    }
    const FOREGROUND_CHANGED: u32 = 3; // EVENT_SYSTEM_FOREGROUND
    const OUT_OF_CONTEXT: u32 = 0; // WINEVENT_OUTOFCONTEXT: called from this thread's message loop

    /// A window class of the taskbar, the hidden tray icons or the Alt+Tab view: in front only on
    /// the way to something else (a click on our tray icon), not an app to remember a state for.
    fn passing_class(class: &str) -> bool {
        matches!(class, "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "NotifyIconOverflowWindow" | "TopLevelWindowForOverflowXamlIsland" | "ForegroundStaging" | "MultitaskingViewFrame" | "XamlExplorerHostIslandWindow")
    }

    fn passing(h: isize) -> bool {
        if h == 0 || h == TRAY.load(Ordering::SeqCst) {
            return true;
        }
        let mut buf = [0u16; 64];
        let n = unsafe { GetClassNameW(HWND(h as _), &mut buf) }.max(0) as usize;
        passing_class(&String::from_utf16_lossy(&buf[..n]))
    }

    /// The app window to remember when Windows told of `event`: the one in front `now` (the news
    /// comes a little late), or `event` itself when that is already the taskbar.
    fn app_window(now: isize, event: isize, passing: impl Fn(isize) -> bool) -> Option<isize> {
        [now, event].into_iter().find(|h| !passing(*h))
    }

    fn note_front(event: isize) {
        let now = unsafe { GetForegroundWindow() }.0 as isize;
        if let Some(h) = app_window(now, event, passing) {
            FRONT.store(h, Ordering::SeqCst);
        }
    }

    unsafe extern "system" fn front_proc(_: isize, _: u32, hwnd: HWND, _: i32, _: i32, _: u32, _: u32) {
        note_front(hwnd.0 as isize);
    }

    /// Another window is in front: a new word, and the app it belongs to.
    fn enter_window(s: &mut Shared, fg: HWND) {
        s.fg = fg.0 as isize;
        s.typer.reset();
        s.glued = false;
        s.sentence = vnengine::Sentence::Mid;
        s.exe = exe_of(fg);
        if !s.exe.is_empty() {
            let exe = s.exe.clone();
            s.recent.retain(|x| *x != exe);
            s.recent.insert(0, exe);
            s.recent.truncate(15);
        }
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(fg, Some(&mut pid)) };
        s.own_fg = pid != 0 && pid == std::process::id();
    }

    /// Before a switch by mouse: takes the window in front as the current one. Its own state is
    /// not loaded: the user switches what the icon shows.
    pub fn adopt_front(s: &mut Shared) {
        let h = FRONT.load(Ordering::SeqCst);
        if h != 0 && h != s.fg {
            enter_window(s, HWND(h as _));
        }
    }

    // The watchdog. Windows takes a low-level hook away, without a word, when it answers late
    // too often (a busy or sleeping machine): typing would just stop being Vietnamese.
    /// Asks the hook thread to put the hooks in again.
    const WM_REHOOK: u32 = WM_APP + 3;
    /// Marks the watchdog's test key (a key that means nothing, swallowed by a live hook).
    const PROBE: usize = 0x5649_4550; // "VIEP"
    /// When the hooks last saw a key / a mouse event (the system's tick count).
    static KB_TICK: AtomicU32 = AtomicU32::new(0);
    static MS_TICK: AtomicU32 = AtomicU32::new(0);
    static PROBE_SEEN: AtomicBool = AtomicBool::new(false);
    /// Times the hook thread put the hooks in again.
    static REHOOKS: AtomicU32 = AtomicU32::new(0);
    /// One number per run of the hook thread: its watchdog ends with it.
    static GEN: AtomicU32 = AtomicU32::new(0);

    /// Windows saw input (`last`, from GetLastInputInfo) that neither hook saw: newer than the
    /// last key by over 1.5 s and than the last mouse event by over 0.2 s. Tick counts wrap.
    fn unseen(last: u32, kb: u32, ms: u32) -> bool {
        let after = |a: u32, b: u32, by: i32| (a.wrapping_sub(b) as i32) > by;
        after(last, kb, 1500) && after(last, ms, 200)
    }

    fn last_input() -> Option<u32> {
        let mut li = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
        unsafe { GetLastInputInfo(&mut li).as_bool() }.then_some(li.dwTime)
    }

    /// Sends the test key and waits a little for the keyboard hook to see it.
    fn probe() -> bool {
        PROBE_SEEN.store(false, Ordering::SeqCst);
        let mut v = [key_input(VIRTUAL_KEY(0xE8), 0, KEYBD_EVENT_FLAGS(0)), key_input(VIRTUAL_KEY(0xE8), 0, KEYEVENTF_KEYUP)];
        for i in &mut v {
            i.Anonymous.ki.dwExtraInfo = PROBE;
        }
        unsafe {
            SendInput(&v, std::mem::size_of::<INPUT>() as i32);
        }
        for _ in 0..12 {
            std::thread::sleep(std::time::Duration::from_millis(25));
            if PROBE_SEEN.load(Ordering::SeqCst) {
                return true;
            }
        }
        false
    }

    /// Once a second: when there was input the hooks did not see, a test key tells whether the
    /// keyboard hook is still in; if not, the hook thread puts the hooks in again and a toast says
    /// so. Keys sent to a window the hook can never see (an app run as administrator) do not
    /// come back: that window is left alone after one try.
    fn watchdog(gen: u32, tid: u32) {
        use std::time::{Duration, Instant};
        let mut tried: Option<Instant> = None;
        let mut blind: Option<isize> = None;
        loop {
            std::thread::sleep(Duration::from_secs(1));
            if GEN.load(Ordering::SeqCst) != gen || STOP.load(Ordering::SeqCst) {
                return;
            }
            let Some(last) = last_input() else { continue };
            if !unseen(last, KB_TICK.load(Ordering::SeqCst), MS_TICK.load(Ordering::SeqCst)) {
                continue;
            }
            // No window in front (the lock screen, a UAC prompt): nothing to type into.
            let fg = unsafe { GetForegroundWindow() }.0 as isize;
            if fg == 0 || blind == Some(fg) || tried.is_some_and(|t| t.elapsed() < Duration::from_secs(5)) {
                continue;
            }
            tried = Some(Instant::now());
            if probe() {
                // In and working: that input was something the hooks never get (pen, touch).
                continue;
            }
            let n = REHOOKS.load(Ordering::SeqCst);
            unsafe {
                let _ = PostThreadMessageW(tid, WM_REHOOK, WPARAM(0), LPARAM(0));
            }
            let t = Instant::now();
            while REHOOKS.load(Ordering::SeqCst) == n && t.elapsed() < Duration::from_secs(2) {
                std::thread::sleep(Duration::from_millis(25));
            }
            if REHOOKS.load(Ordering::SeqCst) == n || GEN.load(Ordering::SeqCst) != gen {
                continue;
            }
            if probe() {
                REHOOKED.fetch_add(1, Ordering::SeqCst);
                lock().typer.reset();
                let ctx = lock().ctx.clone();
                if let Some(ctx) = ctx {
                    crate::kit::toast(&ctx, crate::kit::Kind::Info, crate::i18n::t("Windows đã gỡ hook bàn phím của Gõ Việt (máy bận) — đã tự cài lại."));
                }
            } else {
                blind = Some(fg);
            }
        }
    }

    /// Puts the two hooks in. The keyboard one is a must; the mouse one only ends a word on a
    /// click.
    fn hook(hinst: Option<windows::Win32::Foundation::HINSTANCE>) -> Result<(HHOOK, Option<HHOOK>), String> {
        unsafe {
            let kb = SetWindowsHookExW(WH_KEYBOARD_LL, Some(kb_proc), hinst, 0).map_err(|e| format!("SetWindowsHookExW: {} ({:#010x})", e.message().trim_end(), e.code().0))?;
            let ms = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), hinst, 0).ok();
            // Counted from now: older input was before the hooks.
            let now = last_input().unwrap_or(0);
            KB_TICK.store(now, Ordering::SeqCst);
            MS_TICK.store(now, Ordering::SeqCst);
            Ok((kb, ms))
        }
    }

    fn unhook(kb: HHOOK, ms: Option<HHOOK>) {
        unsafe {
            let _ = UnhookWindowsHookEx(kb);
            if let Some(h) = ms {
                let _ = UnhookWindowsHookEx(h);
            }
        }
    }

    fn down(vk: VIRTUAL_KEY) -> bool {
        unsafe { (GetAsyncKeyState(vk.0 as i32) as u16 & 0x8000) != 0 }
    }

    /// `mapped` is what MapVirtualKey gives for the key `code` (A–Z, 0–9) in some layout: is it
    /// that same letter or digit? Nothing known (0) counts as yes; a dead key (top bit) as no.
    fn own_char(mapped: u32, code: u16) -> bool {
        let code = code as u32;
        mapped == 0 || mapped == code || (code >= 0x41 && mapped == code + 0x20)
    }

    /// The keys A–Z and 0–9 are those characters only on a Latin layout: on a Russian or Greek
    /// one they type other letters and must be left alone. Asked of the layout of the window in
    /// front (a cheap lookup, nothing is translated or changed).
    fn types_own_char(fg: HWND, code: u16) -> bool {
        unsafe {
            let hkl = GetKeyboardLayout(GetWindowThreadProcessId(fg, None));
            hkl.is_invalid() || own_char(MapVirtualKeyExW(code as u32, MAPVK_VK_TO_CHAR, Some(hkl)), code)
        }
    }

    /// A key sent by another program ends the word we know, unless it is a modifier (remapping
    /// tools send those around real keys) or a key that means nothing (the mask of Alt menus).
    fn foreign_key_ends_word(vk: u32) -> bool {
        !matches!(vk, 0x10..=0x12 | 0x14 | 0x5B | 0x5C | 0xA0..=0xA5 | 0xE8 | 0xFF)
    }

    /// Keys that type a character other than a blank: digits, letters, the numpad, punctuation.
    fn types_char(code: u16) -> bool {
        matches!(code, 0x30..=0x39 | 0x41..=0x5A | 0x60..=0x6F | 0xBA..=0xC0 | 0xDB..=0xDF | 0xE2)
    }

    /// Keys that end the word being typed: blanks, punctuation (the numpad and the extra key of
    /// ISO keyboards too), and the top-row digits with Shift (! @ # …). A digit without Shift
    /// glues ("ko1", "vn2024" are codes).
    fn ends_word(code: u16, shift: bool) -> bool {
        matches!(code, 0x20 | 0x0D | 0x09 | 0x6A..=0x6F | 0xBA..=0xDF | 0xE2) || ((0x30..=0x39).contains(&code) && shift)
    }

    /// The digit typed by a key that does not end a word: the top row (`own`: the layout has the
    /// digits there; Shift with one ends the word) or the numpad.
    fn digit_of(code: u16, own: bool) -> Option<char> {
        let d = match code {
            0x30..=0x39 if own => code - 0x30,
            0x60..=0x69 => code - 0x60,
            _ => return None,
        };
        char::from_digit(d as u32, 10)
    }

    /// The character a key that ends a word types, as far as sentences go (US layout): . ! ?,
    /// blanks, a new line, closing quotes and brackets; anything else (arrows too) is `x`.
    fn sentence_char(code: u16, shift: bool) -> char {
        match (code, shift) {
            (0x20, _) => ' ',
            (0x09, _) => '\t',
            (0x0D, _) => '\n',
            (0xBE, false) => '.',
            (0x31, true) => '!',
            (0xBF, true) => '?',
            (0xDE, _) => '"',
            (0x30, true) | (0xDD, _) => ')',
            _ => 'x',
        }
    }

    fn exe_of(hwnd: HWND) -> String {
        unsafe {
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return String::new() };
            let mut buf = [0u16; 520];
            let mut n = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n).is_ok();
            let _ = CloseHandle(h);
            if !ok {
                return String::new();
            }
            let full = String::from_utf16_lossy(&buf[..n as usize]);
            full.rsplit(['\\', '/']).next().unwrap_or("").to_lowercase()
        }
    }

    fn key_input(vk: VIRTUAL_KEY, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
        INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: MAGIC } } }
    }

    /// Types an edit: backspaces, then the text as Unicode characters, then `then` (the key that
    /// was held back, like the Space after an abbreviation). All in one SendInput call, so no
    /// other input gets between them.
    fn send(e: &vnengine::Edit, then: Option<&KBDLLHOOKSTRUCT>) {
        let mut v = Vec::with_capacity(2 * (e.back + e.text.len()) + 2);
        // Keys go with their scan code: remote desktops, virtual machines and some terminals
        // read that and not the virtual key.
        let back = unsafe { MapVirtualKeyW(VK_BACK.0 as u32, MAPVK_VK_TO_VSC) } as u16;
        for _ in 0..e.back {
            v.push(key_input(VK_BACK, back, KEYBD_EVENT_FLAGS(0)));
            v.push(key_input(VK_BACK, back, KEYEVENTF_KEYUP));
        }
        let mut buf = [0u16; 2];
        for c in e.text.chars() {
            // A line break or a Tab in an abbreviation is the key itself: as a Unicode character
            // most edit boxes drop it (or show a box).
            let key = match c {
                '\r' => continue,
                '\n' => Some(VK_RETURN),
                '\t' => Some(VK_TAB),
                _ => None,
            };
            if let Some(vk) = key {
                let scan = unsafe { MapVirtualKeyW(vk.0 as u32, MAPVK_VK_TO_VSC) } as u16;
                v.push(key_input(vk, scan, KEYBD_EVENT_FLAGS(0)));
                v.push(key_input(vk, scan, KEYEVENTF_KEYUP));
                continue;
            }
            // UTF-16 units: a character outside the BMP goes as its two surrogates.
            for &u in c.encode_utf16(&mut buf).iter() {
                v.push(key_input(VIRTUAL_KEY(0), u, KEYEVENTF_UNICODE));
                v.push(key_input(VIRTUAL_KEY(0), u, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
            }
        }
        if let Some(k) = then {
            // The same key again (the numpad Enter stays the numpad Enter).
            let ext = if k.flags.0 & LLKHF_EXTENDED.0 != 0 { KEYEVENTF_EXTENDEDKEY } else { KEYBD_EVENT_FLAGS(0) };
            v.push(key_input(VIRTUAL_KEY(k.vkCode as u16), k.scanCode as u16, ext));
            v.push(key_input(VIRTUAL_KEY(k.vkCode as u16), k.scanCode as u16, ext | KEYEVENTF_KEYUP));
        }
        if v.is_empty() {
            return;
        }
        unsafe {
            SendInput(&v, std::mem::size_of::<INPUT>() as i32);
        }
    }

    /// Alt went down and its Z was swallowed: with no key in between, the Alt going up would open
    /// the window's menu bar. A key that means nothing stands in (what AutoHotkey does).
    fn mask_alt() {
        let v = [key_input(VIRTUAL_KEY(0xE8), 0, KEYBD_EVENT_FLAGS(0)), key_input(VIRTUAL_KEY(0xE8), 0, KEYEVENTF_KEYUP)];
        unsafe {
            SendInput(&v, std::mem::size_of::<INPUT>() as i32);
        }
    }

    /// One key event; true swallows it. Only key-downs are ever swallowed: every key-up passes
    /// (one whose key-down was swallowed is a stray key-up, which apps ignore), so no key can be
    /// left looking held.
    fn handle(msg: u32, kb: &KBDLLHOOKSTRUCT) -> bool {
        let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
        let vk = VIRTUAL_KEY(kb.vkCode as u16);
        let mut s = lock();
        if CLICKED.swap(false, Ordering::SeqCst) {
            s.typer.reset();
            s.glued = false;
            s.sentence = vnengine::Sentence::Mid;
        }
        let ctrl_key = matches!(vk, VK_CONTROL | VK_LCONTROL | VK_RCONTROL);
        let shift_key = matches!(vk, VK_SHIFT | VK_LSHIFT | VK_RSHIFT);
        if is_up && vk == VK_Z {
            HOT_HELD.store(false, Ordering::SeqCst);
        }
        let fg = unsafe { GetForegroundWindow() };
        let fgi = fg.0 as isize;
        // Our own hidden window is in front while the tray menu is open: nothing to type into, and
        // not an app to remember a state for.
        let tray_menu = fgi != 0 && fgi == TRAY.load(Ordering::SeqCst);
        // A new window in front: a new word, and maybe that app's own on / off. Before the switch
        // keys: they count for this window.
        if is_down && !tray_menu && fgi != s.fg {
            enter_window(&mut s, fg);
            if !passing(fgi) {
                FRONT.store(fgi, Ordering::SeqCst);
            }
            if s.cfg.per_app {
                if let Some(on) = s.cfg.app_state.get(&s.exe).copied() {
                    if on != s.cfg.on {
                        s.cfg.on = on;
                        later(repaint);
                        refresh_tray();
                    }
                }
            }
        }
        let left_out = !tray_menu && s.cfg.leaves_out(&s.exe);
        match s.cfg.hotkey {
            Hotkey::CtrlShift => {
                if is_down && ((ctrl_key && down(VK_SHIFT)) || (shift_key && down(VK_CONTROL))) {
                    // Ctrl and Shift alone: with Alt or Win held it is some other shortcut.
                    PENDING.store(!(down(VK_MENU) || down(VK_LWIN) || down(VK_RWIN)), Ordering::SeqCst);
                } else if is_down && !ctrl_key && !shift_key {
                    PENDING.store(false, Ordering::SeqCst);
                }
                if is_up && (ctrl_key || shift_key) && PENDING.swap(false, Ordering::SeqCst) {
                    toggle_locked(&mut s);
                    return false;
                }
            }
            Hotkey::AltZ => {
                if is_down && vk == VK_Z {
                    if HOT_HELD.load(Ordering::SeqCst) {
                        // The held key repeating: one switch for one press.
                        return true;
                    }
                    // Not with Ctrl (AltGr is Ctrl+Alt) or Win; in an app that is left out the
                    // shortcut is the app's own.
                    if !left_out && down(VK_MENU) && !down(VK_CONTROL) && !down(VK_LWIN) && !down(VK_RWIN) {
                        HOT_HELD.store(true, Ordering::SeqCst);
                        toggle_locked(&mut s);
                        drop(s);
                        mask_alt();
                        return true;
                    }
                }
            }
        }
        if !is_down {
            return false;
        }
        if tray_menu {
            s.typer.reset();
            return false;
        }
        // DevSuite's own simulation box wants the raw keys.
        if s.own_fg && raw_keys() {
            s.typer.reset();
            return false;
        }
        // Off, or an app that is left out: nothing is touched, abbreviations included.
        if !s.cfg.on || left_out {
            return false;
        }
        if matches!(vk, VK_SHIFT | VK_LSHIFT | VK_RSHIFT | VK_CAPITAL) {
            return false;
        }
        // A shortcut, not typing (AltGr is Ctrl+Alt): it passes and ends the word.
        if down(VK_CONTROL) || down(VK_MENU) || down(VK_LWIN) || down(VK_RWIN) {
            s.typer.reset();
            s.glued = false;
            s.sentence = vnengine::Sentence::Mid;
            return false;
        }
        let opts = s.cfg.opts();
        let shift = down(VK_SHIFT);
        // The Caps Lock light is a toggle: only GetKeyState has it (GetAsyncKeyState has not).
        let caps = unsafe { GetKeyState(VK_CAPITAL.0 as i32) } & 1 != 0;
        let code = vk.0;
        let (is_letter, is_digit) = ((0x41..=0x5A).contains(&code), (0x30..=0x39).contains(&code));
        let own = (is_letter || is_digit) && types_own_char(fg, code);
        let letter = is_letter && own;
        // VNI marks are the digits of the top row without Shift (Shift+2 is "@"); the numpad
        // types plain digits.
        let vni_digit = is_digit && own && !shift && opts.method == Method::Vni;
        if letter || vni_digit {
            let mut ch = code as u8 as char;
            if letter && !(shift ^ caps) {
                ch = ch.to_ascii_lowercase();
            }
            // The first letter of a sentence, as a capital when asked.
            let first = s.typer.shown().is_empty();
            let cap = opts.auto_cap && first && letter && s.sentence == vnengine::Sentence::Start && ch.is_ascii_lowercase();
            if cap {
                ch = ch.to_ascii_uppercase();
            }
            if first {
                s.capped = cap;
            }
            s.sentence = vnengine::Sentence::Mid;
            if let Some(e) = s.typer.key(ch, &opts) {
                drop(s);
                send(&e, None);
                return true;
            }
            if cap {
                // The key would type the small letter: the capital goes instead.
                drop(s);
                send(&vnengine::Edit { back: 0, text: ch.to_string() }, None);
                return true;
            }
            return false;
        }
        if vk == VK_BACK {
            // Past the start of the word we know: what stands before the caret is not known
            // any more, most likely the end of another word.
            if s.typer.shown().is_empty() {
                s.glued = true;
                s.sentence = vnengine::Sentence::Mid;
            }
            if s.typer.backspace(&opts) {
                // The Space after a word went: that word is typed on.
                s.glued = s.glued_before;
            }
            return false;
        }
        // End of a word: expand an abbreviation, then type the key again after it.
        let ends = ends_word(code, shift);
        let glued = std::mem::replace(&mut s.glued, types_char(code));
        s.sentence = vnengine::next_sentence(s.sentence, sentence_char(code, shift));
        if ends && s.cfg.macros_on && !glued {
            let word = s.typer.shown().to_string();
            let (macros, case) = (&s.cfg.macros, s.cfg.macro_case);
            if let Some(text) = vnengine::expand_typed(&s.typer, &opts, s.capped, |w| vnengine::expand_abbrev(w, macros, case)) {
                let e = vnengine::Edit { back: word.chars().count(), text: fill_now(&text, chrono::Local::now().naive_local()) };
                s.typer.reset();
                drop(s);
                send(&e, Some(kb));
                return true;
            }
        }
        // A word that is not Vietnamese goes back to its keys, then the key that ended it. A digit
        // only does that for the words to keep ("test1").
        let edit = if ends {
            s.typer.finish_kept(&s.cfg.keep).or_else(|| s.typer.finish(&opts))
        } else {
            digit_of(code, own).and_then(|d| s.typer.finish_kept_at_digit(&s.cfg.keep, d))
        };
        if let Some(e) = edit {
            s.typer.reset();
            drop(s);
            send(&e, Some(kb));
            return true;
        }
        if vk == VK_SPACE {
            // Only Space: Tab, Enter or a dot may take a completion the app offers, and then the
            // word on screen is another one.
            s.glued_before = glued;
            s.typer.space();
        } else {
            s.typer.reset();
        }
        false
    }

    unsafe extern "system" fn kb_proc(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 {
            let kb = unsafe { &*(l.0 as *const KBDLLHOOKSTRUCT) };
            // Every key is counted, typed ones included: the watchdog compares with the input
            // Windows saw.
            KB_TICK.store(kb.time, Ordering::SeqCst);
            if kb.dwExtraInfo == PROBE {
                // The watchdog asking whether the hook is still in: yes, and the key goes no
                // further.
                PROBE_SEEN.store(true, Ordering::SeqCst);
                return LRESULT(1);
            }
            if kb.dwExtraInfo != MAGIC && (kb.flags.0 & LLKHF_INJECTED.0) != 0 {
                // Another program typed (a password manager, a remote or on-screen keyboard,
                // another input method): the text before the caret is not the word we know any
                // more. Left alone, the next mark would delete its characters.
                if (w.0 as u32 == WM_KEYDOWN || w.0 as u32 == WM_SYSKEYDOWN) && foreign_key_ends_word(kb.vkCode) {
                    let mut s = lock();
                    s.typer.reset();
                    s.glued = false;
                    s.sentence = vnengine::Sentence::Mid;
                }
            } else if kb.dwExtraInfo != MAGIC {
                // A panic must not cross into Windows (that ends the whole app): the word is
                // dropped and the key passes.
                let eat = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handle(w.0 as u32, kb))).unwrap_or_else(|_| {
                    lock().typer.reset();
                    false
                });
                if eat {
                    return LRESULT(1);
                }
            }
        }
        unsafe { CallNextHookEx(None, code, w, l) }
    }

    unsafe extern "system" fn mouse_proc(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 {
            let ms = unsafe { &*(l.0 as *const MSLLHOOKSTRUCT) };
            MS_TICK.store(ms.time, Ordering::SeqCst);
            match w.0 as u32 {
                WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN => {
                    CLICKED.store(true, Ordering::SeqCst);
                    // Ctrl+Shift+click is a shortcut of its own, not the switch.
                    PENDING.store(false, Ordering::SeqCst);
                }
                WM_MOUSEWHEEL | WM_MOUSEHWHEEL => PENDING.store(false, Ordering::SeqCst),
                _ => {}
            }
        }
        unsafe { CallNextHookEx(None, code, w, l) }
    }

    /// A 32×32 tray icon: a rounded square with V (blue) or E (grey).
    fn make_icon(on: bool) -> Option<HICON> {
        let (fill, glyph) = if on { ("#2f6fe4", "M9 9.5l7 13 7-13") } else { ("#8a8f98", "M21 9.5h-9.5v13H21M11.5 16h7.5") };
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32" width="32" height="32"><rect x="1" y="1" width="30" height="30" rx="7" fill="{fill}"/><path d="{glyph}" fill="none" stroke="#ffffff" stroke-width="3.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"##
        );
        let mut pm = resvg::tiny_skia::Pixmap::new(32, 32)?;
        let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).ok()?;
        resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut pm.as_mut());
        // BGRA, not premultiplied; an all-zero AND mask (alpha decides).
        let mut bgra = Vec::with_capacity(32 * 32 * 4);
        for px in pm.pixels() {
            let c = px.demultiply();
            bgra.extend_from_slice(&[c.blue(), c.green(), c.red(), c.alpha()]);
        }
        let mask = vec![0u8; 32 * 32 / 8];
        unsafe { CreateIcon(None, 32, 32, 1, 32, mask.as_ptr(), bgra.as_ptr()).ok() }
    }

    fn tip(on: bool, m: Method) -> [u16; 128] {
        let text = format!("Gõ Việt — {} ({})", if on { crate::i18n::t("Tiếng Việt") } else { "English" }, if m == Method::Telex { "Telex" } else { "VNI" });
        let mut out = [0u16; 128];
        for (i, u) in text.encode_utf16().take(127).enumerate() {
            out[i] = u;
        }
        out
    }

    /// Adds, updates or removes the tray icon of the window `h`; false when Explorer said no.
    /// This asks Explorer, which can be slow or hung, so it never runs on the hook thread while
    /// the hooks are in (`later`): one at a time, each with the newest state, so the last one
    /// shown is right.
    fn tray(h: isize, op: windows::Win32::UI::Shell::NOTIFY_ICON_MESSAGE) -> bool {
        static ONE: Mutex<()> = Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        // Stopped meanwhile: the window is going, an icon added now would stay behind.
        if h == 0 || TRAY.load(Ordering::SeqCst) != h {
            return true;
        }
        let mut d = NOTIFYICONDATAW { cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32, hWnd: HWND(h as _), uID: 1, ..Default::default() };
        if op == NIM_DELETE {
            unsafe {
                let _ = Shell_NotifyIconW(op, &d);
            }
            TRAY.store(0, Ordering::SeqCst);
            return true;
        }
        let (on, m) = {
            let s = lock();
            (s.cfg.on, s.cfg.method)
        };
        d.uFlags = NIF_MESSAGE | NIF_TIP;
        d.uCallbackMessage = WM_TRAY;
        d.szTip = tip(on, m);
        let icon = make_icon(on);
        if let Some(i) = icon {
            d.hIcon = i;
            d.uFlags |= NIF_ICON;
        }
        unsafe {
            // Adding fails when the icon is there already, updating when it is not (Explorer
            // was not ready, or started again): the other one settles it.
            let ok = Shell_NotifyIconW(op, &d).as_bool() || Shell_NotifyIconW(if op == NIM_ADD { NIM_MODIFY } else { NIM_ADD }, &d).as_bool();
            // The shell keeps its own copy of the icon.
            if let Some(i) = icon {
                let _ = DestroyIcon(i);
            }
            ok
        }
    }

    /// Puts the icon in the tray, trying again for a while: at sign-in, or just after Explorer
    /// started again, the taskbar may not answer yet.
    fn tray_add(h: isize) {
        later(move || {
            for wait in [0, 1, 2, 4, 8] {
                std::thread::sleep(std::time::Duration::from_secs(wait));
                if tray(h, NIM_ADD) {
                    break;
                }
            }
        });
    }

    /// Takes the icon out of the tray now, from the caller's thread: when the app is closing,
    /// the hook thread may be gone before it gets to it, and the icon would stay as a ghost.
    pub fn remove_icon() {
        tray(TRAY.load(Ordering::SeqCst), NIM_DELETE);
    }

    fn menu(hwnd: HWND) {
        let c = super::config();
        let label = |s: &str| -> Vec<u16> { s.encode_utf16().chain([0]).collect() };
        let hot = if c.hotkey == Hotkey::CtrlShift { "Ctrl+Shift" } else { "Alt+Z" };
        unsafe {
            let Ok(m) = CreatePopupMenu() else { return };
            let flag = |on: bool| if on { MF_CHECKED } else { MF_UNCHECKED };
            let items: [(usize, String, MENU_ITEM_FLAGS); 5] = [
                (1, format!("{}\t{hot}", crate::i18n::t("Tiếng Việt")), flag(c.on)),
                (2, "Telex".into(), flag(c.method == Method::Telex)),
                (3, "VNI".into(), flag(c.method == Method::Vni)),
                (4, crate::i18n::t("Kiểm tra chính tả").into(), flag(c.spell)),
                (5, crate::i18n::t("Dấu kiểu mới (oà, uý)").into(), flag(c.modern)),
            ];
            for (i, (id, text, f)) in items.iter().enumerate() {
                let t = label(text);
                let _ = AppendMenuW(m, MF_STRING | *f, *id, PCWSTR(t.as_ptr()));
                if i == 0 || i == 2 {
                    let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
                }
            }
            let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
            let t = label(crate::i18n::t("Cài đặt Gõ Việt…"));
            let _ = AppendMenuW(m, MF_STRING, 6, PCWSTR(t.as_ptr()));
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            // The window must be in front for the menu to close on a click elsewhere, and a
            // message must follow it (the documented way round a TrackPopupMenu quirk).
            let _ = SetForegroundWindow(hwnd);
            let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, pt.x, pt.y, None, hwnd, None).0;
            let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(m);
            let change: fn(&mut Config) = match cmd {
                1 => {
                    super::toggle();
                    return;
                }
                2 => |c| c.method = Method::Telex,
                3 => |c| c.method = Method::Vni,
                4 => |c| c.spell = !c.spell,
                5 => |c| c.modern = !c.modern,
                6 => {
                    let ctx = {
                        let mut s = lock();
                        s.open_tab = true;
                        s.ctx.clone()
                    };
                    // egui's lock is held while the app draws: not for this thread to wait on.
                    if let Some(ctx) = ctx {
                        later(move || {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                            ctx.request_repaint();
                        });
                    }
                    return;
                }
                _ => return,
            };
            // Changed in place (the copy above may be old by now: the menu waited for a click).
            // The file is written elsewhere: this is the thread of the keyboard hook.
            super::update(change);
            later(|| {
                save_now();
                repaint();
            });
        }
    }

    unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        let h = hwnd.0 as isize;
        match msg {
            WM_TRAY => {
                match (l.0 as u32) & 0xffff {
                    WM_LBUTTONUP => super::toggle(),
                    WM_RBUTTONUP | WM_CONTEXTMENU => menu(hwnd),
                    _ => {}
                }
                LRESULT(0)
            }
            WM_REFRESH => {
                later(move || {
                    tray(h, NIM_MODIFY);
                });
                LRESULT(0)
            }
            // Only stop() ends this window (taskkill and the like send WM_CLOSE to hidden
            // windows too, which would take the icon away and leave the hooks in).
            WM_CLOSE => LRESULT(0),
            m if m != 0 && m == TASKBAR_CREATED.load(Ordering::SeqCst) => {
                tray_add(h);
                LRESULT(0)
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, w, l) },
        }
    }

    pub fn run() {
        unsafe {
            // The first window call gives this thread its message queue; only then can stop()
            // post to it, so the thread id is published after.
            let mut msg = MSG::default();
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
            THREAD.store(GetCurrentThreadId(), Ordering::SeqCst);
            let hinst = GetModuleHandleW(None).ok().map(|h| windows::Win32::Foundation::HINSTANCE(h.0));
            for flag in [&CLICKED, &PENDING, &HOT_HELD] {
                flag.store(false, Ordering::SeqCst);
            }
            FRONT.store(0, Ordering::SeqCst);
            // The hooks first: without the keyboard one there is no input method, and the tab
            // says why (no tray icon is put up for it).
            let (mut kb, mut ms) = match hook(hinst) {
                Ok(h) => h,
                Err(e) => {
                    set_failure(Some(e));
                    THREAD.store(0, Ordering::SeqCst);
                    RUNNING.store(false, Ordering::SeqCst);
                    later(repaint);
                    return;
                }
            };
            let gen = GEN.fetch_add(1, Ordering::SeqCst) + 1;
            let tid = GetCurrentThreadId();
            let _ = std::thread::Builder::new().name("vietkey-watchdog".into()).spawn(move || watchdog(gen, tid));
            let class = w!("DevSuiteVietkeyTray");
            let wc = WNDCLASSW { lpfnWndProc: Some(wnd_proc), hInstance: hinst.unwrap_or_default(), lpszClassName: class, ..Default::default() };
            RegisterClassW(&wc);
            TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::SeqCst);
            // A hidden top-level window, not a message-only one: only top-level windows get
            // broadcasts ("TaskbarCreated") and can come to the front for the tray menu.
            let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW, class, w!("Gõ Việt"), WS_POPUP, 0, 0, 0, 0, None, None, hinst, None).ok();
            if let Some(h) = hwnd {
                TRAY.store(h.0 as isize, Ordering::SeqCst);
                tray_add(h.0 as isize);
            }
            // Without it (0) the window of the last key counts, as `handle` notes it.
            let front = SetWinEventHook(FOREGROUND_CHANGED, FOREGROUND_CHANGED, 0, front_proc, 0, 0, OUT_OF_CONTEXT);
            note_front(0);
            // GetMessage gives -1 on an error: that ends the loop too.
            let mut hooked = true;
            while !STOP.load(Ordering::SeqCst) && GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                if msg.hwnd.0.is_null() && msg.message == WM_REHOOK {
                    // The watchdog found the keyboard hook gone: out with both, in again.
                    unhook(kb, ms);
                    match hook(hinst) {
                        Ok((k, m)) => {
                            (kb, ms) = (k, m);
                            lock().typer.reset();
                            REHOOKS.fetch_add(1, Ordering::SeqCst);
                        }
                        Err(e) => {
                            hooked = false;
                            set_failure(Some(e));
                            break;
                        }
                    }
                    continue;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            // The watchdog ends with this run.
            GEN.fetch_add(1, Ordering::SeqCst);
            if hooked {
                unhook(kb, ms);
            }
            if front != 0 {
                UnhookWinEvent(front);
            }
            FRONT.store(0, Ordering::SeqCst);
            if let Some(h) = hwnd {
                tray(h.0 as isize, NIM_DELETE);
                let _ = DestroyWindow(h);
            }
            TRAY.store(0, Ordering::SeqCst);
            lock().typer.reset();
            THREAD.store(0, Ordering::SeqCst);
            RUNNING.store(false, Ordering::SeqCst);
            later(repaint);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_key_types_its_own_character_only_on_a_latin_layout() {
            assert!(own_char(0x41, 0x41)); // US: the A key types A
            assert!(own_char(0x61, 0x41));
            assert!(own_char(0x31, 0x31));
            assert!(own_char(0, 0x41)); // layout not known: taken as Latin
            assert!(!own_char(0x0424, 0x41)); // Russian: the A key types Ф
            assert!(!own_char(0x26, 0x31)); // French: the 1 key types & without Shift
            assert!(!own_char(0x103, 0x31)); // Vietnamese layout of Windows: the 1 key types ă
            assert!(!own_char(0x8000_0041, 0x41)); // a dead key
            assert!(!own_char(0x51, 0x31)); // lower case is only looked at for letters
        }

        #[test]
        fn the_taskbar_is_not_the_app_in_front() {
            for c in ["Shell_TrayWnd", "Shell_SecondaryTrayWnd", "NotifyIconOverflowWindow", "TopLevelWindowForOverflowXamlIsland"] {
                assert!(passing_class(c), "{c}");
            }
            // The desktop and folder windows are places to type in.
            for c in ["Notepad", "Progman", "CabinetWClass", "Chrome_WidgetWin_1", ""] {
                assert!(!passing_class(c), "{c}");
            }
            // 1 is the taskbar, 0 no window.
            let bar = |h: isize| h < 2;
            assert_eq!(app_window(5, 5, bar), Some(5));
            assert_eq!(app_window(6, 5, bar), Some(6)); // late news: the newest window counts
            assert_eq!(app_window(1, 5, bar), Some(5)); // already on to the tray icon
            assert_eq!(app_window(1, 1, bar), None); // the click on the tray: the app before stays
            assert_eq!(app_window(0, 0, bar), None);
        }

        #[test]
        fn digits_of_the_top_row_and_the_numpad() {
            assert_eq!(digit_of(0x31, true), Some('1'));
            assert_eq!(digit_of(0x31, false), None); // French: the 1 key types &
            assert_eq!(digit_of(0x69, false), Some('9'));
            assert_eq!(digit_of(0x41, true), None);
            assert_eq!(digit_of(0x6A, true), None);
        }

        #[test]
        fn input_the_hooks_did_not_see_is_found() {
            // Keys seen just now, or the input was the mouse: nothing missed.
            assert!(!unseen(10_000, 10_000, 0));
            assert!(!unseen(10_000, 9_000, 0));
            assert!(!unseen(10_000, 0, 9_900));
            // A key the hook saw after the last input (the test key): fine.
            assert!(!unseen(10_000, 10_050, 0));
            // Typing for seconds and the hook saw none of it.
            assert!(unseen(20_000, 10_000, 15_000));
            // Across the wrap of the tick count (49.7 days).
            assert!(!unseen(500, u32::MAX - 200, u32::MAX - 5_000));
            assert!(unseen(5_000, u32::MAX - 200, u32::MAX - 200));
        }

        #[test]
        fn keys_that_end_a_sentence_are_read() {
            use vnengine::{next_sentence, Sentence};
            assert_eq!(sentence_char(0xBE, false), '.');
            assert_eq!(sentence_char(0xBE, true), 'x'); // Shift+. is >
            assert_eq!(sentence_char(0x31, true), '!');
            assert_eq!(sentence_char(0x31, false), 'x');
            assert_eq!(sentence_char(0xBF, true), '?');
            assert_eq!(sentence_char(0x25, false), 'x'); // an arrow: not known where the caret is
            let s = next_sentence(next_sentence(Sentence::Mid, sentence_char(0xBE, false)), sentence_char(0x20, false));
            assert_eq!(s, Sentence::Start);
            assert_eq!(next_sentence(Sentence::Mid, sentence_char(0x0D, false)), Sentence::Start);
        }

        #[test]
        fn keys_sent_by_other_programs_end_the_word_except_modifiers() {
            for vk in [0x41u32, 0x5A, 0x30, 0x08, 0x20, 0x0D, 0xE7, 0xBE, 0x25] {
                assert!(foreign_key_ends_word(vk), "{vk:#x}");
            }
            // Shift, Ctrl, Alt (both sides), Caps Lock, Win, the mask keys.
            for vk in [0x10u32, 0x11, 0x12, 0x14, 0x5B, 0x5C, 0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5, 0xE8, 0xFF] {
                assert!(!foreign_key_ends_word(vk), "{vk:#x}");
            }
        }

        #[test]
        fn keys_that_end_a_word() {
            // Space, Enter, Tab, punctuation, the numpad signs, the ISO key, Shift+digit.
            for (code, shift) in [(0x20u16, false), (0x0D, false), (0x09, false), (0xBE, false), (0xBC, true), (0xDE, false), (0x6E, false), (0x6D, false), (0x6A, false), (0xE2, false), (0x31, true), (0x30, true)] {
                assert!(ends_word(code, shift), "{code:#x} {shift}");
            }
            // Letters, digits without Shift (they glue), numpad digits, arrows, Esc, Backspace.
            for (code, shift) in [(0x41u16, false), (0x5A, true), (0x31, false), (0x39, false), (0x60, false), (0x69, false), (0x25, false), (0x1B, false), (0x08, false)] {
                assert!(!ends_word(code, shift), "{code:#x} {shift}");
            }
        }

        #[test]
        fn keys_that_type_a_character_glue_the_next_word() {
            for code in [0x30u16, 0x39, 0x41, 0x5A, 0x60, 0x6E, 0x6F, 0xBA, 0xBE, 0xBF, 0xC0, 0xDB, 0xDE, 0xE2] {
                assert!(types_char(code), "{code:#x}");
            }
            // Space, Enter, Tab, Esc, arrows, Home, Delete, F1, the modifiers.
            for code in [0x20u16, 0x0D, 0x09, 0x1B, 0x25, 0x28, 0x24, 0x2E, 0x70, 0x10, 0x11, 0x12, 0x5B] {
                assert!(!types_char(code), "{code:#x}");
            }
        }
    }
}

// ------------------------------------------------------------------ the tab

#[derive(Default)]
pub struct VietkeyTab {
    /// Another input method found running, and when that was checked.
    other: Option<String>,
    other_at: Option<f64>,
    /// The look for another input method runs on its own thread (it lists every process): its
    /// answer, and whether one answer came yet (nothing is started before it).
    other_rx: Option<std::sync::mpsc::Receiver<Option<String>>>,
    other_known: bool,
    /// Stopped by the user: not started again until they press Start.
    stopped: bool,
    try_text: String,
    conv: String,
    /// The converter's text before its last conversion (one step back).
    conv_undo: Option<String>,
    new_app: String,
    /// The words typed to be kept as they are.
    new_keep: String,
    /// The apps with a window, read when the picker is opened, and the picker's search.
    apps: Vec<String>,
    app_q: String,
    new_key: String,
    new_val: String,
    /// Filters the abbreviation table.
    macro_q: String,
    /// Raw keys for the simulation box (what the engine makes of them is shown under it).
    sim: String,
    /// "Delete all abbreviations" was pressed once, at this time: a second press within a few
    /// seconds deletes.
    confirm_clear: Option<f64>,
    /// Ctrl+F asked for the abbreviation search box.
    focus_search: bool,
    /// An abbreviation file read and shown before it is taken in.
    import: Option<ImportPreview>,
    /// The last deletion of abbreviations, for Undo: the list before it, the list right after
    /// it (Undo is offered only while the list is still that), how many went, and when.
    undo_macros: Option<MacroUndo>,
    /// The simulation of the last frame: its input, the settings and the minute it was made in
    /// (for {time}), and the result. Not worked out again on every frame.
    sim_cache: Option<(String, Config, i64, String)>,
    /// A text box had the keyboard at the end of the last frame (its Esc is its own).
    typing: bool,
    /// Add was pressed for an abbreviation that exists with other text, at this time: a second
    /// press within a few seconds replaces it (else that text would be lost without a word).
    confirm_replace: Option<(String, f64)>,
    /// The abbreviation row whose text is open in a box of several lines.
    edit_long: Option<usize>,
    /// The abbreviation just added: its row is scrolled into view once.
    show_row: Option<usize>,
    /// The row with a problem gone to last.
    issue_at: Option<usize>,
}

/// How long Undo is offered after abbreviations are deleted (seconds).
const UNDO_SECS: f64 = 20.0;

/// Abbreviations deleted a moment ago, which Undo puts back.
struct MacroUndo {
    before: Vec<(String, String)>,
    after: Vec<(String, String)>,
    count: usize,
    at: f64,
}

/// The list as it was before a deletion, if nothing changed it since (else Undo would also
/// throw away the edits made after).
fn undo_deletion(u: &MacroUndo, now: &[(String, String)]) -> Option<Vec<(String, String)>> {
    (u.after == now).then(|| u.before.clone())
}

/// An abbreviation file waiting for the user: what is in it and how it stands against the list.
struct ImportPreview {
    file: String,
    parsed: ParsedMacros,
    /// Known abbreviations take the file's text (else they keep theirs).
    overwrite: bool,
}

/// What is wrong with an abbreviation row (it would never expand, or another row wins).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MacroIssue {
    Empty,
    Space,
    /// A character that ends the word before it is typed (punctuation; a digit in Telex).
    Unreachable,
    Dup,
}

impl MacroIssue {
    fn text(self) -> &'static str {
        match self {
            MacroIssue::Empty => crate::i18n::t("Từ tắt trống: dòng này không bao giờ được dùng."),
            MacroIssue::Space => crate::i18n::t("Từ tắt có dấu cách: chỉ một từ mới được thay."),
            MacroIssue::Unreachable => crate::i18n::t("Từ tắt có ký tự không phải chữ (dấu câu, hoặc chữ số khi gõ Telex): gõ tới đó là hết từ, nên dòng này không bao giờ được thay."),
            MacroIssue::Dup => crate::i18n::t("Trùng với một từ tắt ở trên: dòng trên được dùng."),
        }
    }
}

/// The problem of each abbreviation row, if any (typed in Telex).
#[cfg(test)]
fn macro_issues(list: &[(String, String)]) -> Vec<Option<MacroIssue>> {
    macro_issues_in(list, Method::Telex)
}

/// Can the input method see `key` as one word? Every key that is not a letter ends the word,
/// but the digits of VNI (its marks).
fn reachable(key: &str, method: Method) -> bool {
    key.chars().all(|c| c.is_alphabetic() || (method == Method::Vni && c.is_ascii_digit()))
}

/// The problem of each abbreviation row, if any, with this way of typing.
fn macro_issues_in(list: &[(String, String)], method: Method) -> Vec<Option<MacroIssue>> {
    let mut above = std::collections::HashSet::with_capacity(list.len());
    list.iter()
        .map(|(k, _)| {
            let first = above.insert(k.as_str());
            if k.trim().is_empty() {
                Some(MacroIssue::Empty)
            } else if k.chars().any(char::is_whitespace) {
                Some(MacroIssue::Space)
            } else if !reachable(k, method) {
                Some(MacroIssue::Unreachable)
            } else if !first {
                Some(MacroIssue::Dup)
            } else {
                None
            }
        })
        .collect()
}

/// The row with a problem after `last`, from the top again after the last one.
fn next_issue(issues: &[Option<MacroIssue>], last: Option<usize>) -> Option<usize> {
    let bad = |i: &usize| issues[*i].is_some();
    let from = last.map_or(0, |l| l + 1).min(issues.len());
    (from..issues.len()).find(bad).or_else(|| (0..from).find(bad))
}

/// Does an abbreviation row match the search `q`? In its key or its text, any case. A search
/// typed without marks finds the words with them ("viet" finds "Việt Nam"); one with marks
/// looks for exactly those ("việt" does not find "viết").
fn macro_matches(key: &str, text: &str, q: &str) -> bool {
    let q = q.trim().to_lowercase();
    if q.is_empty() {
        return true;
    }
    let plain = vnengine::strip_marks(&q) == q;
    let hay = |s: &str| if plain { vnengine::strip_marks(s).to_lowercase() } else { s.to_lowercase() };
    hay(key).contains(&q) || hay(text).contains(&q)
}

/// "keys → text" for each set of keys, as the engine types them with these options.
fn examples(keys: &[&str], o: &Opts) -> String {
    keys.iter().map(|k| format!("{k} → {}", vnengine::render(&k.chars().collect::<Vec<_>>(), o))).collect::<Vec<_>>().join("  ·  ")
}

/// English and code words whose Telex keys give a syllable no one writes in Vietnamese ("test" →
/// "tét", "err" → "er", "param" → "pẩm"), offered in one press. Not those that type a common word
/// ("this" is thí, "list" lít, "these" thế, "char" chả).
const CODE_WORDS: &[&str] = &[
    "arr", "axis", "chosen", "deref", "desc", "dest", "diff", "dist", "docs", "err", "exe", "gist", "less", "loss", "mass", "miss", "mongo", "off", "ops", "orm", "pair", "param", "params", "pass", "perf", "pos", "posix", "post", "queue", "reset", "resp", "reuse", "sys", "term", "test", "uri", "usr", "wrong",
];

/// The words to keep as typed in what the user wrote (apart by blanks or commas): letters without
/// marks and digits only, as keys are; not those in `have`, each once.
fn kept_words(text: &str, have: &[String]) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for w in text.split(|c: char| c.is_whitespace() || c == ',' || c == ';') {
        if !w.is_empty() && w.chars().all(|c| c.is_ascii_alphanumeric()) && !have.iter().chain(&out).any(|o| o.eq_ignore_ascii_case(w)) {
            out.push(w.to_ascii_lowercase());
        }
    }
    out
}

/// What the input method would type for `input` with these settings (abbreviations included).
fn simulate_with(input: &str, c: &Config) -> String {
    let now = chrono::Local::now().naive_local();
    vnengine::simulate_kept(input, &c.opts(), &c.keep, |w| if c.macros_on { vnengine::expand_abbrev(w, &c.macros, c.macro_case).map(|t| fill_now(&t, now)) } else { None })
}

/// What an abbreviation text may hold to be filled in when it expands, and how.
const PLACEHOLDERS: [(&str, &str); 4] = [("{date}", "%d/%m/%Y"), ("{time}", "%H:%M"), ("{year}", "%Y"), ("{weekday}", "")];

/// The text of an abbreviation with {date}, {time}, {year} and {weekday} filled in from `now`
/// (in any case: an abbreviation typed in capitals makes them {DATE}).
fn fill_now(text: &str, now: chrono::NaiveDateTime) -> String {
    use chrono::Datelike;
    if !text.contains('{') {
        return text.to_string();
    }
    // Lower case ASCII only: the same bytes at the same places.
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len() + 16);
    let mut i = 0;
    while let Some(c) = text[i..].chars().next() {
        if c == '{' {
            if let Some((k, f)) = PLACEHOLDERS.iter().find(|(k, _)| lower[i..].starts_with(k)) {
                if f.is_empty() {
                    const DAYS: [&str; 7] = ["Thứ Hai", "Thứ Ba", "Thứ Tư", "Thứ Năm", "Thứ Sáu", "Thứ Bảy", "Chủ Nhật"];
                    out.push_str(DAYS[now.weekday().num_days_from_monday() as usize]);
                } else {
                    out.push_str(&now.format(f).to_string());
                }
                i += k.len();
                continue;
            }
        }
        out.push(c);
        i += c.len_utf8();
    }
    out
}

/// Below this width the cards go in one column (and the status buttons under the text).
const NARROW: f32 = 900.0;

/// A small rounded label, on one line. Allocated whole, so a wrapping row moves it to the next
/// line: a Frame there gets only what is left of the row and broke its text letter by letter.
fn chip(ui: &mut egui::Ui, p: &Palette, text: &str, color: Color32) {
    let shown = crate::kit::elide(ui, text, (ui.available_width() - 46.0).max(60.0), 11.5);
    let color = crate::theme::readable(color, p.bg3, p.fg, 4.5);
    let g = ui.fonts_mut(|f| f.layout_no_wrap(shown.clone(), egui::FontId::proportional(11.5), color));
    let (r, resp) = ui.allocate_exact_size(egui::vec2(g.size().x + 16.0, 24.0), egui::Sense::hover());
    ui.painter().rect_filled(r, 9.0, p.bg3);
    ui.painter().galley(r.center() - g.size() / 2.0, g, color);
    if shown != text {
        resp.on_hover_text(text);
    }
}

/// An app in a pill with × (true when pressed), and V / E before its name when `on` is given.
/// Allocated whole, for wrapping rows (see `chip`).
fn app_pill(ui: &mut egui::Ui, p: &Palette, name: &str, on: Option<bool>, tip: &str) -> bool {
    let lead = if on.is_some() { 30.0 } else { 12.0 };
    let shown = crate::kit::elide(ui, name, (ui.available_width() - lead - 31.0).max(40.0), 12.5);
    let g = ui.fonts_mut(|f| f.layout_no_wrap(shown.clone(), egui::FontId::proportional(12.5), p.fg));
    let (r, resp) = ui.allocate_exact_size(egui::vec2(lead + g.size().x + 31.0, 30.0), egui::Sense::hover());
    ui.painter().rect(r, 15.0, p.bg3, egui::Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
    if let Some(on) = on {
        let dot = egui::pos2(r.left() + 15.0, r.center().y);
        ui.painter().circle_filled(dot, 10.0, if on { crate::kit::accent_bg(p) } else { p.bg2 });
        ui.painter().text(dot, egui::Align2::CENTER_CENTER, if on { "V" } else { "E" }, egui::FontId::new(11.5, crate::theme::semibold()), if on { p.accent } else { p.fg2 });
    }
    ui.painter().galley(egui::pos2(r.left() + lead, r.center().y - g.size().y / 2.0), g, p.fg);
    if shown != name {
        resp.on_hover_text(name);
    }
    let x = egui::Rect::from_center_size(egui::pos2(r.right() - 15.0, r.center().y), egui::vec2(24.0, 24.0));
    crate::kit::icon_btn(&mut ui.new_child(egui::UiBuilder::new().max_rect(x).layout(egui::Layout::left_to_right(egui::Align::Center))), p, "x", tip).clicked()
}

/// How wide `kit::btn` draws a button with this text (13 px, its icon, gap and padding).
fn btn_w(ui: &egui::Ui, text: &str, icon: bool) -> f32 {
    let tw = ui.fonts_mut(|f| f.layout_no_wrap(text.to_string(), egui::FontId::proportional(13.0), Color32::WHITE).size().x);
    tw + 24.0 + if icon { 22.0 } else { 0.0 }
}

/// The exe name (lower case, with .exe) of what was typed or pasted to leave an app out: a bare
/// name, or a whole path in quotes or not. None when there is no name in it.
fn app_name(typed: &str) -> Option<String> {
    let t = typed.trim().trim_matches('"').trim().to_lowercase();
    let name = t.rsplit(['\\', '/']).next().unwrap_or("").trim();
    if name.is_empty() {
        return None;
    }
    // ".exe" first: "notepad" must not be added beside "notepad.exe".
    Some(if name.ends_with(".exe") { name.to_string() } else { format!("{name}.exe") })
}

fn card(ui: &mut egui::Ui, p: &Palette, title: &'static str, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new().fill(p.bg2).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(egui::Margin::same(16)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(crate::i18n::t(title)).size(13.5).family(crate::theme::semibold()).color(p.fg));
        ui.add_space(8.0);
        // `ui.columns` lays out justified: a hint of two lines got wide gaps between its words.
        ui.vertical(add);
    });
    ui.add_space(12.0);
}

fn hint(ui: &mut egui::Ui, p: &Palette, text: &'static str) {
    ui.label(RichText::new(crate::i18n::t(text)).size(11.5).color(p.fg3));
}

/// A one-line box as tall as the buttons beside it (30 px), its text in the middle.
fn field(ui: &mut egui::Ui, text: &mut String, w: f32, hint: &str) -> egui::Response {
    ui.add(egui::TextEdit::singleline(text).desired_width(w).min_size(egui::vec2(w, 30.0)).align(egui::Align2::LEFT_CENTER).hint_text(hint))
}

/// A label in the first column of a settings grid.
fn grid_label(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.label(RichText::new(text).color(p.fg2));
}

/// Text from a file: UTF-8 (with or without a BOM) or UTF-16 with its BOM (Notepad's "Unicode").
fn decode_text(b: &[u8]) -> String {
    let utf16 = |be: bool| {
        let units: Vec<u16> = b[2..].chunks_exact(2).map(|c| if be { u16::from_be_bytes([c[0], c[1]]) } else { u16::from_le_bytes([c[0], c[1]]) }).collect();
        String::from_utf16_lossy(&units)
    };
    match b {
        [0xFF, 0xFE, ..] => utf16(false),
        [0xFE, 0xFF, ..] => utf16(true),
        _ => String::from_utf8_lossy(b).trim_start_matches('\u{feff}').to_string(),
    }
}

/// DevSuite's own exe name (lower case), to tell when it is left out itself.
fn own_exe() -> String {
    std::env::current_exe().ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase())).unwrap_or_default()
}

impl VietkeyTab {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        if no_writes() {
            self.shot_state();
        }
        // Checked every few seconds: another input method running blocks the automatic start.
        let now = ui.input(|i| i.time);
        if let Some(rx) = &self.other_rx {
            match rx.try_recv() {
                Ok(v) => {
                    self.other = v;
                    self.other_known = true;
                    self.other_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.other_rx = None;
                    self.other_known = true;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        if self.other_rx.is_none() && self.other_at.is_none_or(|t| now - t > 3.0) {
            // Listing every process takes a moment: not on the UI thread.
            let (tx, rx) = std::sync::mpsc::channel();
            let wake = ctx.clone();
            later(move || {
                let _ = tx.send(other_ime());
                wake.request_repaint();
            });
            self.other_rx = Some(rx);
            self.other_at = Some(now);
        }
        // A start that failed is not tried again on every frame: the card below has Retry. With
        // "start with DevSuite" off, opening the tab does not put the hook in either: the card
        // has the Start button.
        let failed = failure();
        if !running() && !self.stopped && config().autostart && self.other_known && self.other.is_none() && failed.is_none() && std::env::var_os("DEVSUITE_NATIVE_SHOT").is_none() {
            start(&ctx);
        }
        // The tab edits a copy; what it changed is merged into the settings as they are then
        // (a switch by the hotkey during this frame stays).
        let before = config();
        let mut c = before.clone();
        // Ctrl+F: the abbreviation search.
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F)) {
            self.focus_search = true;
        }
        crate::kit::app_header(ui, p, "vietkey", crate::i18n::t("Gõ Việt"), Color32::from_rgb(0x2f, 0x6f, 0xe4), |ui| {
            ui.label(RichText::new(crate::i18n::t("Bộ gõ tiếng Việt cho mọi ứng dụng")).size(12.0).color(p.fg3));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let hot = if c.hotkey == Hotkey::CtrlShift { "Ctrl+Shift" } else { "Alt+Z" };
                let tip = crate::i18n::tf(format!(
                    "Phím tắt\n{hot}: chuyển Việt/Anh ở mọi ứng dụng\nGõ phím dấu hai lần: bỏ dấu vừa đặt (ass → as)\nz (Telex) / 0 (VNI): xoá dấu thanh\nCtrl+F: tìm từ tắt · Esc: xoá ô tìm\nEnter trong ô thêm: thêm từ tắt / ứng dụng"
                ));
                crate::kit::icon_btn(ui, p, "keyboard", &tip);
            });
        });
        let mut page = egui::ScrollArea::vertical().auto_shrink([false, false]);
        // Screenshot runs can look at the lower cards: DEVSUITE_NATIVE_VIETKEY_SCROLL=<points>.
        if no_writes() {
            if let Some(y) = std::env::var("DEVSUITE_NATIVE_VIETKEY_SCROLL").ok().and_then(|v| v.parse::<f32>().ok()) {
                page = page.vertical_scroll_offset(y.max(0.0));
            }
        }
        page.show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin::symmetric(24, 18)).show(ui, |ui| {
                // The two columns fill the page (no empty strip on the right); on a very wide
                // window they stop growing and sit in the middle.
                let full = ui.available_rect_before_wrap();
                let w = full.width().min(1480.0);
                let column = egui::Rect::from_min_size(egui::pos2(full.left() + (full.width() - w) / 2.0, full.top()), egui::vec2(w, full.height()));
                ui.scope_builder(egui::UiBuilder::new().max_rect(column), |ui| {
                    ui.set_max_width(w);
                    if self.other.is_some() {
                        Self::warn_frame(p).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                crate::icons::show(ui, "alert", 18.0, crate::kit::RED);
                                ui.add_space(4.0);
                                ui.vertical(|ui| {
                                    let title = ui.label(RichText::new(crate::i18n::t("Một bộ gõ tiếng Việt khác đang chạy")).family(crate::theme::semibold()).color(p.fg));
                                    let body = ui.label(RichText::new(crate::i18n::t("Hai bộ gõ cùng lúc sẽ bỏ dấu hai lần: hãy thoát bộ gõ kia (chuột phải biểu tượng của nó ở khay → Thoát).")).size(12.5).color(p.fg2));
                                    // Which one, as Task Manager names it: what to look for.
                                    if let Some(name) = &self.other {
                                        (title | body).on_hover_text(crate::i18n::tf(format!("Tiến trình: {name}")));
                                    }
                                    if running() {
                                        ui.label(RichText::new(crate::i18n::t("Gõ Việt cũng đang chạy: hãy dừng một trong hai.")).size(12.5).color(crate::kit::bad_text(p)));
                                    } else if c.autostart && !self.stopped && failed.is_none() {
                                        ui.label(RichText::new(crate::i18n::t("Gõ Việt sẽ tự chạy ngay sau đó.")).size(12.5).color(p.fg2));
                                    }
                                });
                            });
                        });
                        ui.add_space(12.0);
                    }
                    if let (Some(e), false) = (&failed, running()) {
                        self.error_card(ui, p, e);
                    }
                    self.status(ui, p, &mut c, failed.is_some());
                    if ui.available_width() < NARROW {
                        // One column: two would squeeze the abbreviation table and the key chart
                        // past their edges.
                        Self::method_card(ui, p, &mut c);
                        self.try_card(ui, p, &c);
                        self.macros_card(ui, p, &mut c);
                        self.keep_card(ui, p, &mut c);
                        self.apps_card(ui, p, &mut c);
                        self.convert_card(ui, p, &c);
                        Self::cheat_card(ui, p, c.method);
                    } else {
                        // The gap between the columns is the gap between the cards.
                        let gap = ui.spacing().item_spacing.x;
                        ui.spacing_mut().item_spacing.x = 18.0;
                        ui.columns(2, |cols| {
                            let (l, r) = cols.split_at_mut(1);
                            let (l, r) = (&mut l[0], &mut r[0]);
                            l.spacing_mut().item_spacing.x = gap;
                            r.spacing_mut().item_spacing.x = gap;
                            Self::method_card(l, p, &mut c);
                            self.keep_card(l, p, &mut c);
                            self.apps_card(l, p, &mut c);
                            Self::cheat_card(l, p, c.method);
                            self.try_card(r, p, &c);
                            self.macros_card(r, p, &mut c);
                            self.convert_card(r, p, &c);
                        });
                    }
                });
            });
        });
        if c != before {
            commit(&before, &c);
        }
        self.typing = ctx.egui_wants_keyboard_input();
        // The start waits for the other input method to close: looked for while the page shows,
        // or nothing would happen until the mouse moves.
        if self.other.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(3100));
        }
        // Switches made by the hook repaint on their own. While the simulation box has the focus
        // the tab must say so every < 2 s (see `raw_keys`); otherwise a slow refresh is enough
        // for the "app used last" chip and the check for another input method.
        if running() {
            let ms = if RAW.load(Ordering::SeqCst) { 1000 } else { 3000 };
            ctx.request_repaint_after(std::time::Duration::from_millis(ms));
        }
    }

    /// Screenshot runs can open a state no click leads to: DEVSUITE_NATIVE_VIETKEY_SHOW=<any of
    /// import, texts, long, replace>.
    fn shot_state(&mut self) {
        static ONCE: AtomicBool = AtomicBool::new(false);
        let Ok(show) = std::env::var("DEVSUITE_NATIVE_VIETKEY_SHOW") else { return };
        if ONCE.swap(true, Ordering::SeqCst) {
            return;
        }
        if show.contains("import") {
            let parsed = read_macros("# Gõ Việt\nvn=Việt Nam\nko=không có\nhn=Hà Nội\nhn=Hà Nội (thủ đô)\nsig=Trân trọng,\\nPhòng Kỹ thuật\nkhông phải dòng gõ tắt\n");
            self.import = Some(ImportPreview { file: "go-tat-phong-ky-thuat-2026-ban-cuoi.txt".into(), parsed, overwrite: true });
        }
        if show.contains("texts") {
            self.sim = "Hoom nay ddi hopj lucs 9h, test nginx xong guwir sddt cho anh ".into();
            self.conv = "Hòa bình, thúy, khỏe".into();
            self.conv_undo = Some(String::new());
        }
        if show.contains("long") {
            self.edit_long = Some(5);
        }
        if show.contains("replace") {
            (self.new_key, self.new_val) = ("ko".into(), "không có".into());
            self.confirm_replace = Some(("ko".into(), 1e9));
        }
    }

    /// The red-tinted frame of a warning, readable on light and dark themes.
    fn warn_frame(p: &Palette) -> egui::Frame {
        egui::Frame::new()
            .fill(crate::kit::mix(p.bg2, crate::kit::RED, if p.dark { 0.14 } else { 0.08 }))
            .stroke(egui::Stroke::new(1.0, crate::kit::mix(p.border, crate::kit::RED, 0.5)))
            .corner_radius(10)
            .inner_margin(egui::Margin::same(14))
    }

    /// The keyboard hook was refused (or lost and refused again): why, and Retry.
    fn error_card(&mut self, ui: &mut egui::Ui, p: &Palette, err: &str) {
        Self::warn_frame(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                crate::icons::show(ui, "alert", 18.0, crate::kit::RED);
                ui.add_space(2.0);
                ui.label(RichText::new(crate::i18n::t("Không cài được hook bàn phím — bộ gõ không chạy")).family(crate::theme::semibold()).color(p.fg));
            });
            ui.add_space(4.0);
            ui.label(RichText::new(crate::i18n::t("Windows từ chối hook bàn phím (phần mềm bảo mật chặn, hoặc máy đang quá tải). Bấm Thử lại; nếu vẫn lỗi, hãy khởi động lại DevSuite.")).size(12.0).color(p.fg2));
            ui.label(RichText::new(err).monospace().size(11.5).color(p.fg3));
            ui.add_space(8.0);
            if ui.add(crate::kit::primary(crate::i18n::t("Thử lại"), p).min_size(egui::vec2(96.0, 30.0))).clicked() {
                self.stopped = false;
                start(ui.ctx());
            }
        });
        ui.add_space(12.0);
    }

    fn status(&mut self, ui: &mut egui::Ui, p: &Palette, c: &mut Config, failed: bool) {
        // Not running: the card says so and offers to start it; V / E is then only what it will
        // start with (shown grey), not something that is typing now.
        let run = running();
        let big = if c.on { "V" } else { "E" };
        let (fill, fg) = if run && c.on { (Color32::from_rgb(0x2f, 0x6f, 0xe4), Color32::WHITE) } else { (p.bg3, p.fg2) };
        let line = match (run, c.on) {
            (false, _) if failed => crate::i18n::t("Bộ gõ không chạy được"),
            (false, _) => crate::i18n::t("Bộ gõ chưa chạy"),
            (true, true) => crate::i18n::t("Đang gõ tiếng Việt"),
            (true, false) => crate::i18n::t("Đang gõ tiếng Anh (bộ gõ tắt)"),
        };
        egui::Frame::new().fill(p.bg2).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(12).inner_margin(egui::Margin::same(18)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            // Narrow: the buttons go under the text, which would otherwise take the whole row
            // and push them past the right edge.
            let label = if c.on { crate::i18n::t("Tắt tiếng Việt") } else { crate::i18n::t("Bật tiếng Việt") };
            let second = if run { crate::i18n::t("Dừng bộ gõ") } else { crate::i18n::t("Chạy bộ gõ") };
            // Either may be the wider, main one (150 px at least).
            let buttons = btn_w(ui, label, false).max(150.0) + btn_w(ui, second, false).max(150.0) + 24.0;
            let narrow = ui.available_width() < buttons + 400.0;
            ui.horizontal(|ui| {
                let (r, resp) = ui.allocate_exact_size(egui::vec2(64.0, 64.0), egui::Sense::click());
                let (h, _) = crate::kit::anim(ui, &resp);
                ui.painter().rect(r.expand(h * 2.0), 14.0, fill, egui::Stroke::new(1.0, if run && c.on { fill } else { p.border }), egui::StrokeKind::Inside);
                ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, big, egui::FontId::new(30.0, crate::theme::semibold()), fg);
                if resp.on_hover_text(crate::i18n::t("Bấm để chuyển")).clicked() {
                    c.on = !c.on;
                }
                ui.add_space(14.0);
                let text_w = (ui.available_width() - if narrow { 0.0 } else { buttons }).max(120.0);
                ui.vertical(|ui| {
                    ui.set_max_width(text_w);
                    ui.add_space(6.0);
                    ui.label(RichText::new(line).size(20.0).family(crate::theme::semibold()).color(p.fg));
                    let hot = if c.hotkey == Hotkey::CtrlShift { "Ctrl+Shift" } else { "Alt+Z" };
                    let method = if c.method == Method::Telex { "Telex" } else { "VNI" };
                    let rest = if run {
                        format!("{} {hot} {} · {}", crate::i18n::t("bấm"), crate::i18n::t("để chuyển"), crate::i18n::t("đang chạy, có biểu tượng V/E ở khay hệ thống"))
                    } else if c.on {
                        crate::i18n::t("Khi chạy sẽ gõ tiếng Việt (V)").to_string()
                    } else {
                        crate::i18n::t("Khi chạy sẽ gõ tiếng Anh (E)").to_string()
                    };
                    ui.label(RichText::new(format!("{method} · {rest}")).size(12.5).color(p.fg2));
                    let n = REHOOKED.load(Ordering::SeqCst);
                    if run && n > 0 {
                        ui.label(RichText::new(crate::i18n::tf(format!("Hook bàn phím đã được tự cài lại {n} lần (Windows gỡ khi máy bận)."))).size(11.5).color(p.fg3));
                    }
                    ui.add_space(6.0);
                    Self::status_chips(ui, p, c, run);
                });
                if !narrow {
                    // The main action first (rightmost).
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| self.status_buttons(ui, p, c, run, failed));
                }
            });
            if narrow {
                ui.add_space(10.0);
                ui.horizontal_wrapped(|ui| self.status_buttons(ui, p, c, run, failed));
            }
        });
        ui.add_space(14.0);
    }

    /// Switch on / off and start / stop; the main action first. Every button 30 px high.
    fn status_buttons(&mut self, ui: &mut egui::Ui, p: &Palette, c: &mut Config, run: bool, failed: bool) {
        let size = egui::vec2(150.0, 30.0);
        let label = if c.on { crate::i18n::t("Tắt tiếng Việt") } else { crate::i18n::t("Bật tiếng Việt") };
        if run {
            if ui.add(crate::kit::primary(label, p).min_size(size)).clicked() {
                c.on = !c.on;
            }
            if crate::kit::btn(ui, p, "", crate::i18n::t("Dừng bộ gõ")).on_hover_text(crate::i18n::t("Gỡ hook bàn phím và biểu tượng khay")).clicked() {
                stop();
                self.stopped = true;
            }
        } else {
            // After a failure the error card above has the button to try again.
            if !failed && ui.add(crate::kit::primary(crate::i18n::t("Chạy bộ gõ"), p).min_size(size)).clicked() {
                self.stopped = false;
                start(ui.ctx());
            }
            if crate::kit::btn(ui, p, "", label).clicked() {
                c.on = !c.on;
            }
        }
    }

    /// The settings at a glance, and the app typed in last (left out or not).
    fn status_chips(ui: &mut egui::Ui, p: &Palette, c: &mut Config, run: bool) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
            chip(ui, p, if c.modern { crate::i18n::t("Dấu kiểu mới") } else { crate::i18n::t("Dấu kiểu cũ") }, p.fg2);
            chip(ui, p, if c.spell { crate::i18n::t("Kiểm tra chính tả") } else { crate::i18n::t("Không kiểm tra chính tả") }, p.fg2);
            if c.macros_on {
                chip(ui, p, &crate::i18n::tf(format!("{} từ tắt", c.macros.iter().filter(|(k, _)| !k.trim().is_empty()).count())), p.fg2);
            } else {
                chip(ui, p, crate::i18n::t("Không gõ tắt"), p.fg3);
            }
            if !c.excluded.is_empty() {
                chip(ui, p, &crate::i18n::tf(format!("Loại trừ {} ứng dụng", c.excluded.len())), p.fg2);
            }
            if c.per_app {
                chip(ui, p, crate::i18n::t("Nhớ theo ứng dụng"), p.fg2);
            }
            if run {
                if let Some(a) = recent_apps().into_iter().find(|a| pickable(a)) {
                    // Leave out (or take back) the app just typed in, without the picker: the
                    // usual case after a game or a remote desktop got marks it should not.
                    if let Some(i) = c.excluded.iter().position(|x| *x == a) {
                        chip(ui, p, &crate::i18n::tf(format!("Ứng dụng trước: {a} · bị loại trừ")), crate::kit::bad_text(p));
                        if crate::kit::icon_btn(ui, p, "x", &crate::i18n::tf(format!("Bỏ loại trừ {a}"))).clicked() {
                            c.excluded.remove(i);
                        }
                    } else {
                        chip(ui, p, &crate::i18n::tf(format!("Ứng dụng trước: {a}")), p.fg2);
                        if crate::kit::icon_btn(ui, p, "eye-off", &crate::i18n::tf(format!("Loại trừ {a}: bộ gõ không can thiệp vào ứng dụng này"))).clicked() {
                            c.excluded.push(a);
                        }
                    }
                }
            }
        });
    }

    /// Telex, VNI and VIQR side by side; the method in use is the highlighted column.
    fn cheat_card(ui: &mut egui::Ui, p: &Palette, method: Method) {
        card(ui, p, "Bảng phím Telex · VNI · VIQR", |ui| {
            let rows: [(&str, &str, &str, &str, &str); 11] = [
                ("Sắc", "s", "1", "'", "á"),
                ("Huyền", "f", "2", "`", "à"),
                ("Hỏi", "r", "3", "?", "ả"),
                ("Ngã", "x", "4", "~", "ã"),
                ("Nặng", "j", "5", ".", "ạ"),
                ("Xoá dấu thanh", "z", "0", "", "á → a"),
                ("Mũ", "aa ee oo", "6", "^", "â ê ô"),
                ("Trăng", "aw", "8", "(", "ă"),
                ("Móc", "ow uw w", "7", "+", "ơ ư"),
                ("Gạch", "dd", "9", "dd", "đ"),
                ("Bỏ dấu vừa đặt", "ass → as", "a11 → a1", "a\\. → a.", ""),
            ];
            let head = |ui: &mut egui::Ui, text: &str, on: bool| {
                ui.label(RichText::new(text).size(11.5).family(crate::theme::semibold()).color(if on { p.accent } else { p.fg3 }));
            };
            // Too narrow for three ways of typing side by side: only the one in use.
            let all = ui.available_width() >= 600.0;
            let cols = [all || method == Method::Telex, all || method == Method::Vni, all];
            egui::Grid::new("vk-cheat").num_columns(2 + cols.iter().filter(|x| **x).count()).spacing([18.0, 5.0]).striped(false).show(ui, |ui| {
                head(ui, "", false);
                for ((name, on), show) in [("Telex", method == Method::Telex), ("VNI", method == Method::Vni), ("VIQR", false)].into_iter().zip(cols) {
                    if show {
                        head(ui, name, on);
                    }
                }
                head(ui, crate::i18n::t("Kết quả"), false);
                ui.end_row();
                for (name, telex, vni, viqr, out) in rows {
                    ui.label(RichText::new(crate::i18n::t(name)).size(12.5).color(p.fg2));
                    for ((k, on), show) in [(telex, method == Method::Telex), (vni, method == Method::Vni), (viqr, false)].into_iter().zip(cols) {
                        if show {
                            ui.label(RichText::new(k).monospace().color(if on { p.accent } else { p.fg2 }));
                        }
                    }
                    ui.label(RichText::new(out).size(12.5).color(p.fg));
                    ui.end_row();
                }
                let sample = "Việt Nam đẹp";
                ui.label(RichText::new(crate::i18n::t("Ví dụ")).size(12.5).color(p.fg2));
                for ((k, on), show) in [("Vieejt Nam ddepj".to_string(), method == Method::Telex), ("Vie65t Nam d9e5p".to_string(), method == Method::Vni), (vnengine::to_viqr(sample), false)].into_iter().zip(cols) {
                    if show {
                        ui.label(RichText::new(k).monospace().color(if on { p.accent } else { p.fg2 }));
                    }
                }
                ui.label(RichText::new(sample).size(12.5).color(p.fg));
                ui.end_row();
            });
            ui.add_space(6.0);
            hint(ui, p, "VIQR là cách viết dấu bằng ký tự thường (dùng trong thư, tệp cũ); đổi qua lại ở ô Chuyển đổi văn bản. Dấu \\ giữ nguyên ký tự sau nó.");
        });
    }

    fn method_card(ui: &mut egui::Ui, p: &Palette, c: &mut Config) {
        card(ui, p, "Cách gõ", |ui| {
            // In a split view the choices go under their labels: beside them they were cut short.
            let stacked = ui.available_width() < 440.0;
            egui::Grid::new(("vk-opts", stacked)).num_columns(if stacked { 1 } else { 2 }).spacing([16.0, if stacked { 6.0 } else { 10.0 }]).min_row_height(if stacked { 0.0 } else { 30.0 }).show(ui, |ui| {
                let label = |ui: &mut egui::Ui, text: &str| {
                    grid_label(ui, p, text);
                    if stacked {
                        ui.end_row();
                    }
                };
                label(ui, crate::i18n::t("Kiểu gõ"));
                crate::kit::seg(ui, p, &mut c.method, &[(Method::Telex, "Telex"), (Method::Vni, "VNI")]);
                ui.end_row();
                label(ui, crate::i18n::t("Đặt dấu"));
                crate::kit::seg(ui, p, &mut c.modern, &[(true, crate::i18n::t("Kiểu mới: hoà, thuý")), (false, crate::i18n::t("Kiểu cũ: hòa, thúy"))]);
                ui.end_row();
                label(ui, crate::i18n::t("Chính tả"));
                crate::kit::seg(ui, p, &mut c.spell, &[(true, crate::i18n::t("Kiểm tra")), (false, crate::i18n::t("Không kiểm tra"))]);
                ui.end_row();
                label(ui, crate::i18n::t("Phím chuyển Việt/Anh"));
                crate::kit::seg(ui, p, &mut c.hotkey, &[(Hotkey::CtrlShift, "Ctrl+Shift"), (Hotkey::AltZ, "Alt+Z")]);
                ui.end_row();
            });
            ui.add_space(6.0);
            // What each choice does, with words typed by the engine as it is set now.
            let o = c.opts();
            let telex = c.method == Method::Telex;
            let explain = |ui: &mut egui::Ui, text: &str, keys: &[&str]| {
                ui.label(RichText::new(text).size(11.5).color(p.fg2));
                ui.label(RichText::new(examples(keys, &o)).monospace().size(11.5).color(p.fg3));
                ui.add_space(4.0);
            };
            explain(
                ui,
                if c.modern { crate::i18n::t("Kiểu mới: dấu đặt trên chữ chính của vần (hoà, thuý, khoẻ).") } else { crate::i18n::t("Kiểu cũ: dấu đặt trên chữ đầu của vần (hòa, thúy, khỏe).") },
                if telex { &["hoaf", "thuys", "khoer"] } else { &["hoa2", "thuy1", "khoe3"] },
            );
            explain(
                ui,
                if c.spell {
                    crate::i18n::t("Kiểm tra chính tả bật: từ không thể là tiếng Việt được giữ nguyên, phím dấu trong đó là chữ thường.")
                } else {
                    crate::i18n::t("Kiểm tra chính tả tắt: mọi phím dấu đều được áp dụng, kể cả trong từ tiếng Anh.")
                },
                if telex { &["class", "yes", "cacf"] } else { &["cac2", "kem5", "a1b"] },
            );
            hint(
                ui,
                p,
                if c.hotkey == Hotkey::CtrlShift { "Phím chuyển: nhấn rồi thả Ctrl+Shift, không kèm phím nào khác." } else { "Phím chuyển: nhấn Alt+Z (không mở menu của cửa sổ)." },
            );
            ui.add_space(10.0);
            ui.checkbox(&mut c.per_app, crate::i18n::t("Nhớ bật/tắt riêng cho từng ứng dụng"));
            ui.checkbox(&mut c.beep, crate::i18n::t("Phát âm báo khi chuyển"));
            ui.checkbox(&mut c.autostart, crate::i18n::t("Chạy bộ gõ khi mở DevSuite"));
            ui.add_enabled_ui(c.spell, |ui| {
                ui.checkbox(&mut c.restore, crate::i18n::t("Tự khôi phục từ không phải tiếng Việt"))
                    .on_hover_text(crate::i18n::t("Khi hết từ (dấu cách, dấu câu, Enter), từ không thể là tiếng Việt được trả lại đúng các phím đã gõ: keep → kêp → keep, two → tưo → two. Từ có gõ phím dấu hai lần hoặc đã sửa bằng Backspace được giữ nguyên."))
                    .on_disabled_hover_text(crate::i18n::t("Cần bật kiểm tra chính tả."));
            });
            ui.checkbox(&mut c.auto_cap, crate::i18n::t("Tự chuyển chữ hoa đầu câu"))
                .on_hover_text(crate::i18n::t("Chữ đầu tiên sau . ! ? và dấu cách, hoặc sau Enter, được viết hoa. Sau khi bấm chuột hay chuyển cửa sổ thì chờ đến câu sau."));
        });
    }

    /// Words that stay as typed: English and code words that happen to spell a Vietnamese one.
    fn keep_card(&mut self, ui: &mut egui::Ui, p: &Palette, c: &mut Config) {
        card(ui, p, "Từ luôn giữ nguyên", |ui| {
            hint(ui, p, "Từ tiếng Anh trùng cách gõ một âm tiếng Việt (test → tét) được trả lại đúng phím đã gõ khi hết từ. Chữ hoa hay thường đều được.");
            ui.add_space(8.0);
            let mut remove = None;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                for (i, w) in c.keep.iter().enumerate() {
                    if app_pill(ui, p, w, None, crate::i18n::t("Bỏ khỏi danh sách")) {
                        remove = Some(i);
                    }
                }
                if c.keep.is_empty() {
                    ui.label(RichText::new(crate::i18n::t("Chưa có từ nào.")).size(12.0).color(p.fg3));
                }
            });
            if let Some(i) = remove {
                c.keep.remove(i);
            }
            ui.add_space(10.0);
            ui.horizontal_wrapped(|ui| {
                let r = field(ui, &mut self.new_keep, 150.0, "test, post");
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let new = kept_words(&self.new_keep, &c.keep);
                let add = ui.add_enabled(!new.is_empty(), |ui: &mut egui::Ui| {
                    crate::kit::btn(ui, p, "plus", crate::i18n::t("Thêm từ")).on_hover_text("Enter").on_disabled_hover_text(crate::i18n::t("Gõ một hay nhiều từ chưa có trong danh sách, không dấu, cách nhau bằng dấu cách hoặc dấu phẩy."))
                });
                if !new.is_empty() && (add.clicked() || enter) {
                    c.keep.extend(new);
                    self.new_keep.clear();
                    if enter {
                        r.request_focus();
                    }
                }
                // Pressed again it takes the same words out: nothing the user added goes.
                let missing = kept_words(&CODE_WORDS.join(" "), &c.keep);
                if missing.is_empty() {
                    if crate::kit::btn(ui, p, "x", crate::i18n::t("Bỏ các từ lập trình")).clicked() {
                        c.keep.retain(|w| !CODE_WORDS.iter().any(|k| k.eq_ignore_ascii_case(w)));
                    }
                } else if crate::kit::btn(ui, p, "code", crate::i18n::t("Thêm từ lập trình hay gặp")).on_hover_text(missing.join(", ")).clicked() {
                    c.keep.extend(missing);
                }
            });
        });
    }

    fn apps_card(&mut self, ui: &mut egui::Ui, p: &Palette, c: &mut Config) {
        card(ui, p, "Loại trừ ứng dụng", |ui| {
            hint(ui, p, "Bộ gõ không can thiệp vào các ứng dụng này (game, phần mềm điều khiển từ xa…).");
            ui.add_space(8.0);
            let mut remove = None;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                for (i, a) in c.excluded.iter().enumerate() {
                    if app_pill(ui, p, a, None, crate::i18n::t("Bỏ khỏi danh sách")) {
                        remove = Some(i);
                    }
                }
                if c.excluded.is_empty() {
                    ui.label(RichText::new(crate::i18n::t("Chưa loại trừ ứng dụng nào.")).size(12.0).color(p.fg3));
                }
            });
            if let Some(i) = remove {
                c.excluded.remove(i);
            }
            ui.add_space(10.0);
            // Wraps in a narrow column rather than running past the card.
            ui.horizontal_wrapped(|ui| {
                let r = field(ui, &mut self.new_app, 150.0, "app.exe");
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let name = app_name(&self.new_app);
                let add = ui.add_enabled(name.is_some(), |ui: &mut egui::Ui| crate::kit::btn(ui, p, "plus", crate::i18n::t("Thêm ứng dụng")).on_hover_text("Enter").on_disabled_hover_text(crate::i18n::t("Gõ tên tệp .exe của ứng dụng trước.")));
                if let Some(a) = name.filter(|_| add.clicked() || enter) {
                    if !c.excluded.contains(&a) {
                        c.excluded.push(a);
                    }
                    self.new_app.clear();
                }
                let b = crate::kit::btn(ui, p, "chevron-down", crate::i18n::t("Chọn ứng dụng đang mở…"));
                if b.clicked() {
                    self.apps = running_apps();
                    self.app_q.clear();
                }
                // Clicks inside (the search box, a pick) keep it open: several can be picked.
                egui::Popup::menu(&b).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| self.app_picker(ui, p, c));
            });
            if c.per_app && !c.app_state.is_empty() {
                ui.add_space(12.0);
                hint(ui, p, "Trạng thái đã nhớ theo ứng dụng:");
                ui.add_space(4.0);
                let mut forget = None;
                let mut apps: Vec<(&String, &bool)> = c.app_state.iter().collect();
                apps.sort();
                // Side by side: every app ever typed in is here, one line each was a long page.
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                    for (a, on) in apps {
                        if app_pill(ui, p, a, Some(*on), crate::i18n::t("Quên")) {
                            forget = Some(a.clone());
                        }
                    }
                });
                if let Some(a) = forget {
                    c.app_state.remove(&a);
                }
            }
        });
    }

    /// The picker of apps to leave out: those with a window now, then those used lately.
    fn app_picker(&mut self, ui: &mut egui::Ui, p: &Palette, c: &mut Config) {
        ui.set_min_width(260.0);
        ui.horizontal(|ui| {
            let r = field(ui, &mut self.app_q, 216.0, crate::i18n::t("Tìm ứng dụng…"));
            if (r.has_focus() || r.lost_focus()) && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.app_q.clear();
            }
            if crate::kit::icon_btn(ui, p, "refresh", crate::i18n::t("Đọc lại các ứng dụng đang mở")).clicked() {
                self.apps = running_apps();
            }
        });
        ui.add_space(4.0);
        let q = self.app_q.trim().to_lowercase();
        let open = app_choices(self.apps.clone(), &c.excluded);
        let recent: Vec<String> = app_choices(recent_apps(), &c.excluded).into_iter().filter(|a| !open.contains(a)).collect();
        let mut pick = None;
        let mut any = false;
        egui::ScrollArea::vertical().max_height(340.0).show(ui, |ui| {
            for (title, list) in [(crate::i18n::t("Đang mở"), &open), (crate::i18n::t("Vừa dùng"), &recent)] {
                let list: Vec<&String> = list.iter().filter(|a| q.is_empty() || a.contains(&q)).collect();
                if list.is_empty() {
                    continue;
                }
                any = true;
                ui.add_space(4.0);
                ui.label(RichText::new(title).size(11.5).color(p.fg3));
                for a in list {
                    if ui.selectable_label(false, a.as_str()).clicked() {
                        pick = Some(a.clone());
                    }
                }
            }
            if !any {
                ui.label(RichText::new(crate::i18n::t("Không có ứng dụng nào để chọn.")).color(p.fg3));
            }
        });
        if let Some(a) = pick {
            c.excluded.push(a);
        }
    }

    fn try_card(&mut self, ui: &mut egui::Ui, p: &Palette, c: &Config) {
        card(ui, p, "Gõ thử", |ui| {
            // The box is an ordinary text box: the input method types into it as into any app,
            // so it only shows marks while it runs (and DevSuite is not left out).
            let left_out = c.excluded.contains(&own_exe());
            let (dot, text) = if !running() {
                (p.fg3, crate::i18n::t("Bộ gõ chưa chạy: ô này chỉ nhận chữ không dấu."))
            } else if left_out {
                (crate::kit::bad_text(p), crate::i18n::t("DevSuite đang nằm trong danh sách loại trừ nên ô này không có dấu."))
            } else if !c.on {
                (p.fg3, crate::i18n::t("Đang gõ tiếng Anh: bấm V ở trên hoặc phím chuyển để gõ thử."))
            } else {
                (crate::kit::GREEN, crate::i18n::t("Gõ vào ô dưới đây: bộ gõ gửi chữ có dấu vào ô này như vào mọi ứng dụng khác."))
            };
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(egui::vec2(8.0, 14.0), egui::Sense::hover());
                ui.painter().circle_filled(r.center(), 4.0, dot);
                ui.label(RichText::new(text).size(12.0).color(p.fg2));
            });
            ui.add_space(6.0);
            ui.add(egui::TextEdit::multiline(&mut self.try_text).desired_rows(3).desired_width(f32::INFINITY).hint_text(if c.method == Method::Telex { "Vieejt Nam ddepj quas!" } else { "Vie65t Nam d9e5p qua1!" }));
            if !self.try_text.is_empty() {
                ui.add_space(6.0);
                if crate::kit::btn(ui, p, "trash", crate::i18n::t("Xoá hết")).clicked() {
                    self.try_text.clear();
                }
            }
            ui.add_space(14.0);
            ui.separator();
            ui.add_space(6.0);
            // The engine on its own: the keys typed here are not converted by the hook (only in
            // DevSuite's window, only while this box has the focus); the result is shown below.
            ui.label(RichText::new(crate::i18n::t("Mô phỏng bộ máy")).family(crate::theme::semibold()).color(p.fg));
            hint(ui, p, "Gõ phím thô theo kiểu gõ đang chọn (Telex hoặc VNI): kết quả hiện ngay, gồm cả gõ tắt — không cần bộ gõ chạy.");
            ui.add_space(6.0);
            let sample = if c.method == Method::Telex { "Vieejt Nam ddepj quas, vn oiw!" } else { "Vie65t Nam d9e5p qua1, vn o7i!" };
            let r = ui.add(egui::TextEdit::multiline(&mut self.sim).desired_rows(2).desired_width(f32::INFINITY).font(egui::TextStyle::Monospace).hint_text(sample));
            let window_focused = ui.input(|i| i.viewport().focused.unwrap_or(true));
            RAW.store(r.has_focus() && window_focused, Ordering::SeqCst);
            RAW_AT.store(now_ms(), Ordering::SeqCst);
            ui.add_space(6.0);
            let (src, placeholder) = if self.sim.is_empty() { (sample, true) } else { (self.sim.as_str(), false) };
            // Worked out again only when the keys, the settings or the minute ({time}) change: a
            // long text pasted here would otherwise be typed through on every frame.
            let minute = chrono::Local::now().timestamp().div_euclid(60);
            let fresh = self.sim_cache.as_ref().is_some_and(|(s, cc, m, _)| s == src && cc == c && *m == minute);
            if !fresh {
                self.sim_cache = Some((src.to_string(), c.clone(), minute, simulate_with(src, c)));
            }
            let out = self.sim_cache.as_ref().map(|x| x.3.clone()).unwrap_or_default();
            egui::Frame::new().fill(p.bg3).corner_radius(8).inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new("→").color(p.fg3));
                    ui.add(egui::Label::new(RichText::new(&out).size(14.0).color(if placeholder { p.fg3 } else { p.fg })).wrap());
                });
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.add_enabled_ui(!placeholder, |ui| {
                    if crate::kit::btn(ui, p, "copy", crate::i18n::t("Chép kết quả")).clicked() {
                        ui.ctx().copy_text(out.clone());
                        crate::kit::toast(ui.ctx(), crate::kit::Kind::Ok, crate::i18n::t("Đã chép"));
                    }
                    if crate::kit::btn(ui, p, "trash", crate::i18n::t("Xoá hết")).clicked() {
                        self.sim.clear();
                    }
                });
                if placeholder {
                    ui.label(RichText::new(crate::i18n::t("(ví dụ — gõ vào ô trên để thử)")).size(11.5).color(p.fg3));
                }
            });
        });
    }

    fn macros_card(&mut self, ui: &mut egui::Ui, p: &Palette, c: &mut Config) {
        card(ui, p, "Gõ tắt", |ui| {
            ui.checkbox(&mut c.macros_on, crate::i18n::t("Bật gõ tắt (gõ từ tắt rồi Space hoặc dấu câu)"));
            ui.add_enabled_ui(c.macros_on, |ui| {
                ui.checkbox(&mut c.macro_case, crate::i18n::t("Theo chữ hoa khi gõ: Vn → Việt Nam, VN → VIỆT NAM"));
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                // The search box takes what the two buttons leave (their width as kit::btn
                // draws them: text, icon, gap and padding).
                let gap = ui.spacing().item_spacing.x;
                let (imp, exp) = (crate::i18n::t("Nhập"), crate::i18n::t("Xuất"));
                let w = (ui.available_width() - btn_w(ui, imp, true) - btn_w(ui, exp, true) - 2.0 * gap - 1.0).max(120.0);
                let r = field(ui, &mut self.macro_q, w, crate::i18n::t("Tìm từ tắt… (Ctrl+F)"));
                if std::mem::take(&mut self.focus_search) {
                    r.request_focus();
                    // The card may be below the window's edge.
                    r.scroll_to_me(Some(egui::Align::Center));
                }
                if (r.has_focus() || r.lost_focus()) && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    self.macro_q.clear();
                }
                if crate::kit::btn(ui, p, "folder", imp).on_hover_text(crate::i18n::t("Thêm từ tắt từ tệp .txt (mỗi dòng: từ tắt=thay bằng) hoặc .json — xem trước rồi mới thêm")).clicked() {
                    self.pick_import(ui.ctx());
                }
                let b = crate::kit::btn(ui, p, "save", exp).on_hover_text(crate::i18n::t("Lưu các từ tắt ra tệp văn bản hoặc JSON"));
                egui::Popup::menu(&b).show(|ui| {
                    ui.set_min_width(220.0);
                    if ui.button(crate::i18n::t("Văn bản (từ tắt=thay bằng)…")).clicked() {
                        Self::export(ui.ctx(), c, false);
                    }
                    if ui.button(crate::i18n::t("JSON…")).clicked() {
                        Self::export(ui.ctx(), c, true);
                    }
                });
            });
            ui.add_space(8.0);
            if self.import.is_some() {
                self.import_preview(ui, p, c);
                ui.add_space(8.0);
            }
            let q = self.macro_q.trim().to_lowercase();
            let shown: Vec<usize> = (0..c.macros.len()).filter(|&i| macro_matches(&c.macros[i].0, &c.macros[i].1, &q)).collect();
            let gap = ui.spacing().item_spacing.x;
            let key_w = (ui.available_width() * 0.28).clamp(70.0, 120.0);
            // A list longer than its box has a scroll bar over its right edge: room for it.
            let bar = if shown.len() > 8 || self.edit_long.is_some() { 12.0 } else { 0.0 };
            // Key, text, the problem mark (18 px), the edit and the delete button (24 px each).
            let wide = (ui.available_width() - key_w - 48.0 - 18.0 - 4.0 * gap - bar).max(80.0);
            // The add row: key, text and the Add button as kit::btn draws it.
            let add = crate::i18n::t("Thêm từ tắt");
            let add_w = btn_w(ui, add, true);
            let new_w = (ui.available_width() - key_w - add_w - 2.0 * gap - 1.0).max(80.0);
            let issues = macro_issues_in(&c.macros, c.method);
            let now = ui.input(|i| i.time);
            if self.confirm_clear.is_some_and(|t| now - t > 4.0) {
                self.confirm_clear = None;
            }
            let mut clear_all = false;
            ui.horizontal(|ui| {
                // At the left edge of its column, like the one beside it.
                let (r, _) = ui.allocate_exact_size(egui::vec2(key_w, 24.0), egui::Sense::hover());
                ui.painter().text(r.left_center(), egui::Align2::LEFT_CENTER, crate::i18n::t("Từ tắt"), egui::FontId::proportional(11.5), p.fg3);
                ui.label(RichText::new(crate::i18n::t("Thay bằng")).size(11.5).color(p.fg3));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    // Over the delete buttons of the rows.
                    ui.add_space(bar);
                    if !c.macros.is_empty() {
                        if self.confirm_clear.is_some() {
                            let b = ui.add(egui::Button::new(RichText::new(crate::i18n::t("Bấm lần nữa để xoá hết")).size(11.5).color(crate::kit::bad_text(p))).frame(false));
                            // Goes back on its own, also when nothing else moves.
                            ui.ctx().request_repaint_after(std::time::Duration::from_millis(1000));
                            if b.clicked() {
                                clear_all = true;
                                self.confirm_clear = None;
                            }
                        } else if crate::kit::icon_btn(ui, p, "trash", crate::i18n::t("Xoá tất cả từ tắt")).clicked() {
                            self.confirm_clear = Some(now);
                        }
                    }
                    let n = if q.is_empty() { c.macros.len().to_string() } else { format!("{}/{}", shown.len(), c.macros.len()) };
                    if !c.macros.is_empty() {
                        crate::kit::badge(ui, p, &n);
                    }
                });
            });
            ui.add_space(2.0);
            let mut remove = None;
            // Its height does not depend on what is left of the window below it: inside the scrolling
            // page that was as little as 64 px (two rows).
            egui::ScrollArea::vertical().id_salt("vk-macros").max_height(300.0).min_scrolled_height(300.0).auto_shrink([false, true]).show(ui, |ui| {
                // Rows out of sight only take their place: a list of thousands from another input
                // method would lay out every one of its boxes on every frame. Never the one being
                // edited or shown, which would lose the keyboard.
                let view = ui.clip_rect().expand(200.0);
                for &i in &shown {
                    let top = ui.cursor().top();
                    let held = self.show_row == Some(i) || self.edit_long == Some(i) || ui.memory(|m| m.has_focus(egui::Id::unique(("vk-macro-key", i))) || m.has_focus(egui::Id::unique(("vk-macro-text", i))));
                    if !held && (top + 30.0 < view.top() || top > view.bottom()) {
                        ui.allocate_space(egui::vec2(1.0, 30.0));
                        continue;
                    }
                    let (k, v) = &mut c.macros[i];
                    let multi = v.contains('\n');
                    ui.horizontal(|ui| {
                        // Ids by row, not by place on screen: a row that stops matching the
                        // search while it is edited must not hand its focus to the next one.
                        let kr = ui.add(egui::TextEdit::singleline(k).id(egui::Id::unique(("vk-macro-key", i))).desired_width(key_w).min_size(egui::vec2(key_w, 30.0)).align(egui::Align2::LEFT_CENTER));
                        if self.show_row == Some(i) {
                            self.show_row = None;
                            kr.scroll_to_me(None);
                        }
                        // A line break has no glyph (a box was drawn): shown as ⏎, one character for one, so
                        // the caret stays right.
                        let ink = p.fg;
                        let mut lines = move |ui: &egui::Ui, t: &dyn egui::TextBuffer, _w: f32| {
                            let job = egui::text::LayoutJob::simple_singleline(t.as_str().replace('\n', "⏎"), egui::TextStyle::Body.resolve(ui.style()), ink);
                            ui.fonts_mut(|f| f.layout_job(job))
                        };
                        let mut te = egui::TextEdit::singleline(v).id(egui::Id::unique(("vk-macro-text", i))).desired_width(wide).min_size(egui::vec2(wide, 30.0)).align(egui::Align2::LEFT_CENTER);
                        if multi {
                            te = te.layouter(&mut lines);
                        }
                        let vr = ui.add(te);
                        // A text of several lines or longer than its box is shown whole.
                        if vr.hovered() && !vr.has_focus() && (v.contains('\n') || crate::kit::elide(ui, v, wide - 24.0, 13.0) != *v) {
                            vr.on_hover_text(v.as_str());
                        }
                        let (r, resp) = ui.allocate_exact_size(egui::vec2(18.0, 30.0), egui::Sense::hover());
                        if let Some(issue) = issues.get(i).copied().flatten() {
                            crate::icons::paint(ui, egui::Rect::from_center_size(r.center(), egui::vec2(15.0, 15.0)), "alert", 15.0, crate::kit::RED);
                            resp.on_hover_text(issue.text());
                        }
                        let open = self.edit_long == Some(i);
                        if crate::kit::icon_btn_on(ui, p, "edit", crate::i18n::t("Sửa trong ô nhiều dòng (chữ ký, địa chỉ…). Mỗi chỗ xuống dòng được gõ bằng phím Enter: ứng dụng chat có thể gửi tin ngay."), open).clicked() {
                            self.edit_long = if open { None } else { Some(i) };
                        }
                        if crate::kit::icon_btn(ui, p, "trash", crate::i18n::t("Xoá")).clicked() {
                            remove = Some(i);
                        }
                    });
                    if self.edit_long == Some(i) {
                        ui.horizontal(|ui| {
                            ui.add_space(key_w + gap);
                            ui.add(egui::TextEdit::multiline(v).id(egui::Id::unique(("vk-macro-long", i))).desired_rows(4).desired_width(wide).min_size(egui::vec2(wide, 0.0)));
                        });
                    }
                }
                if shown.is_empty() {
                    let text = if c.macros.is_empty() { crate::i18n::t("Chưa có từ tắt nào.").to_string() } else { crate::i18n::tf(format!("Không có từ tắt nào khớp “{}”.", self.macro_q.trim())) };
                    ui.label(RichText::new(text).size(12.0).color(p.fg3));
                }
            });
            if remove.is_some() || clear_all {
                let before = c.macros.clone();
                if let Some(i) = remove {
                    c.macros.remove(i);
                }
                if clear_all {
                    c.macros.clear();
                }
                // Rows moved up: the open box belonged to a row by its place.
                self.edit_long = None;
                let count = before.len() - c.macros.len();
                self.undo_macros = Some(MacroUndo { before, after: c.macros.clone(), count, at: now });
            }
            // Undo of the last deletion, for a while and only while nothing else changed.
            if self.undo_macros.as_ref().is_some_and(|u| now - u.at > UNDO_SECS || undo_deletion(u, &c.macros).is_none()) {
                self.undo_macros = None;
            }
            if let Some(u) = &self.undo_macros {
                let mut back = None;
                ui.horizontal(|ui| {
                    ui.label(RichText::new(crate::i18n::tf(format!("Đã xoá {} từ tắt.", u.count))).size(12.0).color(p.fg2));
                    if crate::kit::btn(ui, p, "history", crate::i18n::t("Hoàn tác")).clicked() {
                        back = undo_deletion(u, &c.macros);
                    }
                });
                ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64((UNDO_SECS - (now - u.at)).max(0.1)));
                if let Some(list) = back {
                    c.macros = list;
                    self.edit_long = None;
                    self.undo_macros = None;
                }
            }
            let bad = issues.iter().filter(|x| x.is_some()).count();
            if bad > 0 {
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(crate::i18n::tf(format!("{bad} dòng có vấn đề (dấu đỏ) — di chuột lên dấu để xem."))).size(11.5).color(crate::kit::bad_text(p)));
                    // The row may be anywhere in a long list; each press goes on to the next one.
                    if crate::kit::btn(ui, p, "search", crate::i18n::t("Tới dòng lỗi")).clicked() {
                        if let Some(i) = next_issue(&issues, self.issue_at) {
                            self.issue_at = Some(i);
                            self.macro_q.clear();
                            self.show_row = Some(i);
                            ui.memory_mut(|m| m.request_focus(egui::Id::unique(("vk-macro-key", i))));
                            ui.ctx().request_repaint();
                        }
                    }
                });
            }
            ui.add_space(6.0);
            // A pending replace is for the key it was asked for, for a few seconds.
            const REPLACE_SECS: f64 = 6.0;
            if self.confirm_replace.as_ref().is_some_and(|(k, t)| now - t > REPLACE_SECS || *k != self.new_key.trim()) {
                self.confirm_replace = None;
            }
            ui.horizontal(|ui| {
                let kr = field(ui, &mut self.new_key, key_w, crate::i18n::t("từ tắt"));
                let r = field(ui, &mut self.new_val, new_w, crate::i18n::t("thay bằng"));
                if kr.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    r.request_focus();
                }
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let empty = self.new_key.trim().is_empty();
                let pressed = ui.add_enabled(!empty, |ui: &mut egui::Ui| crate::kit::btn(ui, p, "plus", add).on_hover_text("Enter").on_disabled_hover_text(crate::i18n::t("Gõ từ tắt trước."))).clicked();
                if (pressed || enter) && !empty {
                    let k = self.new_key.trim().to_string();
                    let v = self.new_val.clone();
                    if k.chars().any(char::is_whitespace) {
                        crate::kit::toast(ui.ctx(), crate::kit::Kind::Error, crate::i18n::t("Từ tắt phải là một từ, không có dấu cách."));
                    } else {
                        let how = plan_import(&c.macros, &[(k.clone(), v.clone())]).remove(0);
                        if matches!(how, Incoming::Changed(_)) && self.confirm_replace.is_none() {
                            // Its text would be lost without a word: a second press replaces it.
                            self.confirm_replace = Some((k, now));
                            r.request_focus();
                            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(REPLACE_SECS + 0.1));
                        } else {
                            if how == Incoming::Same {
                                crate::kit::toast(ui.ctx(), crate::kit::Kind::Info, crate::i18n::tf(format!("Từ tắt “{k}” đã có với đúng nội dung này.")));
                            }
                            self.show_row = c.macros.iter().position(|(o, _)| *o == k).or(Some(c.macros.len()));
                            add_macros(&mut c.macros, vec![(k, v)]);
                            // Ready for the next one.
                            if enter {
                                kr.request_focus();
                            }
                            self.new_key.clear();
                            self.new_val.clear();
                            self.macro_q.clear();
                            self.confirm_replace = None;
                        }
                    }
                }
            });
            if let Some((k, _)) = &self.confirm_replace {
                if let Some((_, old)) = c.macros.iter().find(|(o, _)| o == k) {
                    let old = crate::kit::elide(ui, &old.replace('\n', " ⏎ "), (ui.available_width() * 0.5).max(80.0), 12.0);
                    ui.label(RichText::new(crate::i18n::tf(format!("“{k}” đã có: “{old}”. Bấm Thêm lần nữa để thay nội dung."))).size(12.0).color(crate::kit::bad_text(p)));
                }
            }
            ui.add_space(4.0);
            hint(ui, p, "Nội dung có thể chứa {date}, {time}, {year}, {weekday}: điền ngày, giờ, năm, thứ lúc gõ.");
        });
    }

    /// Reads an abbreviation file and shows what is in it; nothing is taken in yet.
    fn pick_import(&mut self, ctx: &egui::Context) {
        let pick = rfd::FileDialog::new()
            .set_title(crate::i18n::t("Nhập gõ tắt"))
            .add_filter(crate::i18n::t("Tệp gõ tắt"), &["txt", "json"])
            .add_filter(crate::i18n::t("Tệp văn bản"), &["txt"])
            .add_filter("JSON", &["json"])
            .add_filter(crate::i18n::t("Mọi tệp"), &["*"])
            .pick_file();
        let Some(path) = pick else { return };
        match std::fs::read(&path) {
            Err(e) => crate::kit::toast(ctx, crate::kit::Kind::Error, crate::i18n::tf(format!("Không đọc được tệp: {e}"))),
            Ok(b) => {
                let parsed = read_macros(&decode_text(&b));
                if parsed.items.is_empty() {
                    crate::kit::toast(ctx, crate::kit::Kind::Error, crate::i18n::t("Không thấy từ tắt nào trong tệp (mỗi dòng: từ tắt=thay bằng, hoặc JSON)."));
                    self.import = None;
                } else {
                    let file = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                    self.import = Some(ImportPreview { file, parsed, overwrite: true });
                }
            }
        }
    }

    /// The file read for import: counts, each abbreviation with how it stands, what to do with
    /// those already in the list, then Add or Cancel.
    fn import_preview(&mut self, ui: &mut egui::Ui, p: &Palette, c: &mut Config) {
        let typing = self.typing;
        let Some(pv) = self.import.as_mut() else { return };
        let plan = plan_import(&c.macros, &pv.parsed.items);
        let new = plan.iter().filter(|x| **x == Incoming::New).count();
        let changed = plan.iter().filter(|x| matches!(x, Incoming::Changed(_))).count();
        let same = plan.len() - new - changed;
        let mut done: Option<bool> = None;
        let fill = crate::kit::mix(p.bg2, p.accent, if p.dark { 0.10 } else { 0.05 });
        egui::Frame::new().fill(fill).stroke(egui::Stroke::new(1.0, crate::kit::mix(p.border, p.accent, 0.4))).corner_radius(8).inner_margin(egui::Margin::same(12)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                crate::icons::show(ui, "folder", 15.0, p.accent);
                let name = crate::kit::elide(ui, &pv.file, 260.0, 13.0);
                ui.label(RichText::new(crate::i18n::tf(format!("Xem trước: {name}"))).family(crate::theme::semibold()).color(p.fg));
            });
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                chip(ui, p, &crate::i18n::tf(format!("{new} mới")), crate::kit::GREEN);
                chip(ui, p, &crate::i18n::tf(format!("{changed} khác nội dung")), if changed > 0 { p.accent } else { p.fg2 });
                chip(ui, p, &crate::i18n::tf(format!("{same} đã có y hệt")), p.fg2);
                if pv.parsed.dups > 0 {
                    chip(ui, p, &crate::i18n::tf(format!("{} lặp trong tệp (lấy dòng cuối)", pv.parsed.dups)), p.fg2);
                }
                if pv.parsed.skipped > 0 {
                    chip(ui, p, &crate::i18n::tf(format!("{} dòng bỏ qua", pv.parsed.skipped)), p.fg3);
                }
            });
            ui.add_space(6.0);
            // The key and the text are cut to the width there is (in full on hover).
            const TAG_W: f32 = 100.0;
            let room = ui.available_width() - TAG_W - 36.0;
            let (key_w, val_w) = ((room * 0.3).clamp(60.0, 160.0), (room * 0.7).max(80.0));
            // Only the rows in sight are drawn: a file may hold thousands.
            let rows = pv.parsed.items.len();
            egui::ScrollArea::vertical().id_salt("vk-import").max_height(170.0).min_scrolled_height(170.0).auto_shrink([false, true]).show_rows(ui, 24.0, rows, |ui, range| {
                for i in range {
                    let ((k, v), how) = (&pv.parsed.items[i], &plan[i]);
                    let (tag, color) = match how {
                        Incoming::New => (crate::i18n::t("Mới"), crate::kit::GREEN),
                        Incoming::Changed(_) => (crate::i18n::t("Khác nội dung"), p.accent),
                        Incoming::Same => (crate::i18n::t("Đã có"), p.fg3),
                    };
                    let full = v.replace('\n', " ⏎ ");
                    // Measured in the proportional font: monospace runs wider, hence the margin.
                    let key = crate::kit::elide(ui, k, key_w * 0.8, 13.0);
                    let shown = crate::kit::elide(ui, &full, val_w, 12.5);
                    let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 24.0), egui::Sense::hover());
                    let at = |x: f32| egui::pos2(r.left() + x, r.center().y);
                    ui.painter().text(at(0.0), egui::Align2::LEFT_CENTER, tag, egui::FontId::proportional(11.5), crate::theme::readable(color, fill, p.fg, 4.5));
                    ui.painter().text(at(TAG_W), egui::Align2::LEFT_CENTER, &key, egui::FontId::monospace(12.5), p.fg);
                    ui.painter().text(at(TAG_W + key_w + 12.0), egui::Align2::LEFT_CENTER, &shown, egui::FontId::proportional(12.5), p.fg2);
                    let mut tip = vec![];
                    if key != *k || shown != full {
                        tip.push(format!("{k} → {v}"));
                    }
                    if let Incoming::Changed(old) = how {
                        tip.push(crate::i18n::tf(format!("Hiện tại: {old}")));
                    }
                    if !tip.is_empty() {
                        resp.on_hover_text(tip.join("\n"));
                    }
                }
            });
            ui.add_space(6.0);
            if changed > 0 {
                let mut choice = |ui: &mut egui::Ui| {
                    grid_label(ui, p, crate::i18n::t("Từ tắt đã có"));
                    crate::kit::seg(ui, p, &mut pv.overwrite, &[(true, crate::i18n::t("Thay bằng nội dung trong tệp")), (false, crate::i18n::t("Giữ nội dung hiện tại"))]);
                };
                // Under its label where both do not fit beside each other (a split view).
                if ui.available_width() < 480.0 {
                    choice(ui);
                } else {
                    ui.horizontal(choice);
                }
                ui.add_space(6.0);
            }
            ui.horizontal(|ui| {
                let adds = new + if pv.overwrite { changed } else { 0 };
                let label = crate::i18n::tf(format!("Thêm {adds} từ tắt"));
                if ui.add_enabled(adds > 0, crate::kit::primary(label, p).min_size(egui::vec2(130.0, 30.0))).clicked() {
                    done = Some(true);
                }
                // Esc in a text box (the search's own Esc clears it) must not drop the preview.
                // egui takes the focus away on Esc before the box sees it: asked of the last frame.
                let esc = ui.input(|i| i.key_pressed(egui::Key::Escape)) && !typing;
                if crate::kit::btn(ui, p, "x", crate::i18n::t("Huỷ")).on_hover_text("Esc").clicked() || esc {
                    done = Some(false);
                }
                if adds == 0 {
                    ui.label(RichText::new(crate::i18n::t("Không có gì mới để thêm.")).size(11.5).color(p.fg3));
                }
            });
        });
        match done {
            Some(true) => {
                let pv = self.import.take().expect("shown above");
                let (a, u) = apply_import(&mut c.macros, pv.parsed.items, pv.overwrite);
                crate::kit::toast(ui.ctx(), crate::kit::Kind::Ok, crate::i18n::tf(format!("Đã thêm {a} từ tắt mới, thay đổi {u}.")));
            }
            Some(false) => self.import = None,
            None => {}
        }
    }

    fn export(ctx: &egui::Context, c: &Config, json: bool) {
        let (name, ext, text) = if json { ("go-tat.json", "json", export_macros_json(&c.macros)) } else { ("go-tat.txt", "txt", export_macros(&c.macros)) };
        let filter = if json { "JSON".to_string() } else { crate::i18n::t("Tệp văn bản").to_string() };
        let pick = rfd::FileDialog::new().set_title(crate::i18n::t("Xuất gõ tắt")).set_file_name(name).add_filter(filter, &[ext]).save_file();
        let Some(path) = pick else { return };
        let n = c.macros.iter().filter(|(k, _)| !k.trim().is_empty()).count();
        match crate::theme::write_atomic(&path, &text) {
            Ok(()) => crate::kit::toast(ctx, crate::kit::Kind::Ok, crate::i18n::tf(format!("Đã xuất {n} từ tắt."))),
            Err(e) => crate::kit::toast(ctx, crate::kit::Kind::Error, crate::i18n::tf(format!("Không ghi được tệp: {e}"))),
        }
    }

    fn convert_card(&mut self, ui: &mut egui::Ui, p: &Palette, c: &Config) {
        card(ui, p, "Chuyển đổi văn bản", |ui| {
            ui.add(egui::TextEdit::multiline(&mut self.conv).desired_rows(4).desired_width(f32::INFINITY).hint_text(crate::i18n::t("Gõ hoặc dán văn bản vào đây rồi bấm một nút bên dưới.")));
            ui.add_space(8.0);
            // What a button made of the text; it replaces the text and can be taken back once.
            let mut out: Option<String> = None;
            let empty = self.conv.is_empty();
            ui.add_enabled_ui(!empty, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let method = if c.method == Method::Telex { "Telex" } else { "VNI" };
                    let typed = crate::i18n::tf(format!("{method} → có dấu"));
                    if crate::kit::btn(ui, p, "keyboard", &typed).on_hover_text(crate::i18n::t("Đọc văn bản như phím gõ với cài đặt hiện tại (không gồm gõ tắt): Vieejt → Việt")).clicked() {
                        out = Some(vnengine::simulate_kept(&self.conv, &c.opts(), &c.keep, |_| None));
                    }
                    if crate::kit::btn(ui, p, "swap", crate::i18n::t("VIQR → Unicode")).on_hover_text("Vie^.t Nam → Việt Nam").clicked() {
                        out = Some(vnengine::from_viqr(&self.conv));
                    }
                    if crate::kit::btn(ui, p, "swap", crate::i18n::t("Unicode → VIQR")).on_hover_text("Việt Nam → Vie^.t Nam").clicked() {
                        out = Some(vnengine::to_viqr(&self.conv));
                    }
                    if crate::kit::btn(ui, p, "swap", crate::i18n::t("Tổ hợp → dựng sẵn"))
                        .on_hover_text(crate::i18n::t("Ghép dấu rời (chữ chép từ macOS, một số trang web) vào chữ cái: tìm kiếm và so sánh mới khớp"))
                        .clicked()
                    {
                        out = Some(vnengine::compose(&self.conv));
                    }
                    if crate::kit::btn(ui, p, "swap", crate::i18n::t("Dựng sẵn → tổ hợp")).on_hover_text(crate::i18n::t("Tách dấu thành ký tự rời (Unicode tổ hợp, NFD)")).clicked() {
                        out = Some(vnengine::decompose(&self.conv));
                    }
                });
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    if crate::kit::btn(ui, p, "", crate::i18n::t("Bỏ dấu")).clicked() {
                        out = Some(vnengine::strip_marks(&self.conv));
                    }
                    if crate::kit::btn(ui, p, "", crate::i18n::t("VIẾT HOA")).clicked() {
                        out = Some(self.conv.to_uppercase());
                    }
                    if crate::kit::btn(ui, p, "", crate::i18n::t("viết thường")).clicked() {
                        out = Some(self.conv.to_lowercase());
                    }
                    if crate::kit::btn(ui, p, "", crate::i18n::t("Viết Hoa Đầu Từ")).clicked() {
                        out = Some(vnengine::title_case(&self.conv));
                    }
                    if crate::kit::btn(ui, p, "", crate::i18n::t("Dấu kiểu mới")).on_hover_text(crate::i18n::t("Đặt lại dấu thanh theo kiểu mới: hòa → hoà, thúy → thuý, khỏe → khoẻ. Từ không phải tiếng Việt giữ nguyên.")).clicked() {
                        out = Some(vnengine::retone(&self.conv, true));
                    }
                    if crate::kit::btn(ui, p, "", crate::i18n::t("Dấu kiểu cũ")).on_hover_text(crate::i18n::t("Đặt lại dấu thanh theo kiểu cũ: hoà → hòa, thuý → thúy, khoẻ → khỏe. Từ không phải tiếng Việt giữ nguyên.")).clicked() {
                        out = Some(vnengine::retone(&self.conv, false));
                    }
                });
            });
            // What to do with the text, apart from what changes it; always there, so nothing moves
            // when Undo becomes possible.
            ui.add_space(10.0);
            ui.horizontal_wrapped(|ui| {
                if ui.add_enabled(!empty, |ui: &mut egui::Ui| crate::kit::btn(ui, p, "copy", crate::i18n::t("Chép"))).clicked() {
                    ui.ctx().copy_text(self.conv.clone());
                    crate::kit::toast(ui.ctx(), crate::kit::Kind::Ok, crate::i18n::t("Đã chép"));
                }
                if ui.add_enabled(!empty, |ui: &mut egui::Ui| crate::kit::btn(ui, p, "trash", crate::i18n::t("Xoá hết"))).clicked() {
                    out = Some(String::new());
                }
                let n = self.conv_undo.as_ref().map_or(0, |t| t.chars().count());
                let tip = crate::i18n::tf(format!("Trả lại văn bản trước lần chuyển cuối ({n} ký tự)"));
                let undo = ui.add_enabled(self.conv_undo.is_some(), |ui: &mut egui::Ui| crate::kit::btn(ui, p, "history", crate::i18n::t("Hoàn tác")).on_hover_text(tip));
                if undo.clicked() {
                    // Swapped, not dropped: text edited since the conversion comes back with a
                    // second press.
                    let old = self.conv_undo.take().unwrap_or_default();
                    self.conv_undo = Some(std::mem::replace(&mut self.conv, old));
                }
            });
            if let Some(text) = out {
                if text == self.conv {
                    crate::kit::toast(ui.ctx(), crate::kit::Kind::Info, crate::i18n::t("Văn bản không đổi."));
                } else {
                    self.conv_undo = Some(std::mem::replace(&mut self.conv, text));
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> Config {
        let mut c = Config::default();
        c.app_state.insert("code.exe".into(), true);
        c
    }

    #[test]
    fn a_switch_by_hotkey_survives_a_tab_edit_in_the_same_frame() {
        let before = cfg();
        // The tab changed the method...
        let mut edited = before.clone();
        edited.method = Method::Vni;
        // ...while the hotkey turned Vietnamese off and the hook remembered an app.
        let mut current = before.clone();
        current.on = false;
        current.app_state.insert("notepad.exe".into(), false);
        let m = merge(&before, &edited, &current);
        assert_eq!(m.method, Method::Vni);
        assert!(!m.on);
        assert_eq!(m.app_state.get("notepad.exe"), Some(&false));
        assert_eq!(m.app_state.get("code.exe"), Some(&true));
    }

    #[test]
    fn what_the_tab_changed_wins_and_nothing_else_moves() {
        let before = cfg();
        let mut edited = before.clone();
        edited.on = false;
        edited.macros.push(("hn".into(), "Hà Nội".into()));
        edited.app_state.remove("code.exe");
        let mut current = before.clone();
        current.spell = false;
        let m = merge(&before, &edited, &current);
        assert!(!m.on);
        assert!(!m.spell);
        assert_eq!(m.macros.last().unwrap().1, "Hà Nội");
        assert!(!m.app_state.contains_key("code.exe"));
        // Nothing changed anywhere: the settings as they are now.
        assert_eq!(merge(&before, &before, &current), current);
    }

    #[test]
    fn abbreviations_go_out_and_come_back_the_same() {
        let list = vec![("vn".to_string(), "Việt Nam".to_string()), ("sig".into(), "Thân mến,\nHiếu\t(DevSuite) C:\\x".into()), ("url".into(), "https://a.vn:8080/x=1".into())];
        let text = export_macros(&list);
        assert!(text.starts_with('#'));
        assert_eq!(parse_macros(&text), list);
    }

    #[test]
    fn spaces_at_the_ends_of_an_abbreviation_come_back() {
        let list = pairs(&[("dear", "Dear "), ("in", "  hai  "), ("sp", "   "), ("nb", "\u{a0}x\u{a0}"), ("bs", "\\s "), ("nl", " a \n b "), ("no", "")]);
        let text = export_macros(&list);
        assert!(text.contains("dear=Dear\\s\r\n"), "{text}");
        assert_eq!(parse_macros(&text), list);
    }

    #[test]
    fn abbreviations_that_look_like_a_note_come_back() {
        let list = pairs(&[("#a", "x"), (";b", "y "), ("\\#c", "1"), ("\\", "2"), ("\\\\d", "3"), ("\\e", "4"), ("#f=g", "5"), ("#", "6"), ("h#", "7")]);
        let text = export_macros(&list);
        let p = read_macros(&text);
        assert_eq!(p.items, list, "{text}");
        assert_eq!((p.dups, p.skipped), (0, 0));
        // Files of earlier versions and of other input methods: a \ is part of the abbreviation.
        for head in ["# Gõ Việt — gõ tắt: từ tắt=thay bằng\n", ""] {
            assert_eq!(parse_macros(&format!("{head}#a=x\n\\#c=1\n\\\\d=3\n")), pairs(&[("\\#c", "1"), ("\\\\d", "3")]));
        }
    }

    #[test]
    fn abbreviation_files_of_earlier_versions_are_read() {
        // The two forms written before: a Tab between, then =; \\ \n \t in the text, bare spaces.
        for text in ["# Gõ Việt — gõ tắt: từ tắt<Tab>thay bằng\r\nsig\tChào,\\nHiếu\\tC:\\\\new\\\\s\r\nvn\tViệt Nam \r\n", "\u{feff}# Gõ Việt — gõ tắt: từ tắt=thay bằng\r\nsig=Chào,\\nHiếu\\tC:\\\\new\\\\s\r\nvn = Việt Nam\r\n"] {
            assert_eq!(parse_macros(text), pairs(&[("sig", "Chào,\nHiếu\tC:\\new\\s"), ("vn", "Việt Nam")]));
        }
    }

    #[test]
    fn backslashes_in_files_of_other_input_methods_stay() {
        assert_eq!(parse_macros("p:C:\\new\\tools\\src\\\\x"), pairs(&[("p", "C:\\new\\tools\\src\\\\x")]));
        // Our header counts only among the notes at the top.
        assert_eq!(parse_macros("p=a\\nb\n# Gõ Việt"), pairs(&[("p", "a\\nb")]));
        assert_eq!(parse_macros("; mine\n\n# Gõ Việt\np=a\\nb"), pairs(&[("p", "a\nb")]));
    }

    #[test]
    fn an_app_left_out_is_found_by_its_exe() {
        let c = Config { excluded: vec!["code.exe".into()], ..Default::default() };
        assert!(c.leaves_out("code.exe"));
        assert!(!c.leaves_out("notepad.exe") && !c.leaves_out(""));
    }

    #[test]
    fn abbreviation_files_of_other_input_methods_are_read() {
        let text = "\u{feff}; macro file\r\nko:không\r\nvn = Việt Nam\r\n\r\n# note\r\nbad key:x\r\n:empty\r\nko:không có\r\nhttp\thttp://a.b\r\nnosep\r\n";
        let got = parse_macros(text);
        assert_eq!(got, vec![("vn".to_string(), "Việt Nam".to_string()), ("ko".into(), "không có".into()), ("http".into(), "http://a.b".into())]);
    }

    #[test]
    fn imported_abbreviations_add_or_replace() {
        let mut list = vec![("vn".to_string(), "Việt Nam".to_string()), ("ko".into(), "không".into())];
        let (a, u) = add_macros(&mut list, vec![("ko".into(), "không có".into()), ("vn".into(), "Việt Nam".into()), ("hn".into(), "Hà Nội".into())]);
        assert_eq!((a, u), (1, 1));
        assert_eq!(list, vec![("vn".to_string(), "Việt Nam".to_string()), ("ko".into(), "không có".into()), ("hn".into(), "Hà Nội".into())]);
    }

    #[test]
    fn files_in_utf16_are_read() {
        let mut b = vec![0xFF, 0xFE];
        for u in "ko\tkhông".encode_utf16() {
            b.extend_from_slice(&u.to_le_bytes());
        }
        assert_eq!(decode_text(&b), "ko\tkhông");
        assert_eq!(decode_text("\u{feff}vn:Việt".as_bytes()), "vn:Việt");
    }

    #[test]
    fn abbreviation_rows_with_problems_are_found() {
        let list: Vec<(String, String)> = [("vn", "Việt Nam"), ("", "x"), ("a b", "y"), ("vn", "Viet Nam"), ("ko", "không"), ("  ", "z")].iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        assert_eq!(macro_issues(&list), vec![None, Some(MacroIssue::Empty), Some(MacroIssue::Space), Some(MacroIssue::Dup), None, Some(MacroIssue::Empty)]);
        assert!(macro_issues(&[]).is_empty());
    }

    #[test]
    fn the_simulation_uses_the_settings() {
        let mut c = Config::default();
        assert_eq!(simulate_with("Vieejt vn ", &c), "Việt Việt Nam ");
        // Off: abbreviations stay as typed. Following case is a choice.
        c.macros_on = false;
        assert_eq!(simulate_with("vn ", &c), "vn ");
        c.macros_on = true;
        assert_eq!(simulate_with("Vn ", &c), "Vn ");
        c.macro_case = true;
        assert_eq!(simulate_with("Vn VN ", &c), "Việt Nam VIỆT NAM ");
        c.method = Method::Vni;
        assert_eq!(simulate_with("Vie65t", &c), "Việt");
        // Spell check off applies every mark key.
        c.method = Method::Telex;
        c.spell = false;
        assert_eq!(simulate_with("class", &c), "clas");
    }

    #[test]
    fn examples_show_what_the_engine_types() {
        let o = Opts::default();
        assert_eq!(examples(&["hoaf", "class"], &o), "hoaf → hoà  ·  class → class");
        assert_eq!(examples(&["hoaf"], &Opts { modern: false, ..o }), "hoaf → hòa");
        assert_eq!(examples(&[], &o), "");
    }

    #[test]
    fn following_case_is_merged_and_read_from_old_files() {
        let before = Config::default();
        let mut edited = before.clone();
        edited.macro_case = true;
        assert!(merge(&before, &edited, &before).macro_case);
        // A settings file from before the option: it is off.
        let old: Config = serde_json::from_str(r#"{"on":false,"macros":[["vn","Việt Nam"]]}"#).unwrap();
        assert!(!old.macro_case && !old.on);
        assert_eq!(old.macros.len(), 1);
    }

    fn pairs(v: &[(&str, &str)]) -> Vec<(String, String)> {
        v.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn abbreviations_are_written_as_key_equals_text() {
        let text = export_macros(&pairs(&[("vn", "Việt Nam"), ("a=b", "x"), ("", "trống")]));
        assert!(text.contains("vn=Việt Nam\r\n"));
        // A key with = in it goes with a Tab; an empty key is not written.
        assert!(text.contains("a=b\tx\r\n"));
        assert!(!text.contains("trống"));
        assert_eq!(parse_macros(&text), pairs(&[("vn", "Việt Nam"), ("a=b", "x")]));
        // The first of = and : separates: the text keeps its colons.
        assert_eq!(parse_macros("url=https://a.vn:80\ntime:10=5"), pairs(&[("url", "https://a.vn:80"), ("time", "10=5")]));
    }

    #[test]
    fn abbreviations_go_to_json_and_back() {
        let list = pairs(&[("vn", "Việt Nam"), ("sig", "Thân mến,\n\"Hiếu\"")]);
        let j = export_macros_json(&list);
        assert_eq!(read_macros(&j).items, list);
        // Other JSON shapes: one object, [key, value] pairs, other field names.
        assert_eq!(read_macros(r#"{"hn": "Hà Nội"}"#).items, pairs(&[("hn", "Hà Nội")]));
        let p = read_macros(r#"[["ko","không"], {"abbr":"dc","text":"được"}, {"x":1}, ["a b","y"], 5]"#);
        assert_eq!(p.items, pairs(&[("ko", "không"), ("dc", "được")]));
        assert_eq!(p.skipped, 3);
        // Not JSON after all: read as text lines.
        assert_eq!(read_macros("[vn]=x").items, pairs(&[("[vn]", "x")]));
    }

    #[test]
    fn repeats_and_bad_lines_in_a_file_are_counted() {
        let p = read_macros("# note\nko=không\nko=không có\nbad key=x\nnosep\nvn=VN\n");
        assert_eq!(p.items, pairs(&[("ko", "không có"), ("vn", "VN")]));
        assert_eq!((p.dups, p.skipped), (1, 2));
    }

    #[test]
    fn an_import_is_previewed_then_added_with_or_without_overwrite() {
        let list = pairs(&[("vn", "Việt Nam"), ("ko", "không")]);
        let items = pairs(&[("ko", "không có"), ("vn", "Việt Nam"), ("hn", "Hà Nội")]);
        assert_eq!(plan_import(&list, &items), vec![Incoming::Changed("không".into()), Incoming::Same, Incoming::New]);
        let mut keep = list.clone();
        assert_eq!(apply_import(&mut keep, items.clone(), false), (1, 0));
        assert_eq!(keep, pairs(&[("vn", "Việt Nam"), ("ko", "không"), ("hn", "Hà Nội")]));
        let mut over = list.clone();
        assert_eq!(apply_import(&mut over, items, true), (1, 1));
        assert_eq!(over, pairs(&[("vn", "Việt Nam"), ("ko", "không có"), ("hn", "Hà Nội")]));
    }

    #[test]
    fn capital_at_sentence_start_is_off_by_default_and_merged() {
        assert!(!Config::default().auto_cap);
        let old: Config = serde_json::from_str(r#"{"on":true}"#).unwrap();
        assert!(!old.auto_cap);
        let before = Config::default();
        let mut edited = before.clone();
        edited.auto_cap = true;
        let m = merge(&before, &edited, &before);
        assert!(m.auto_cap && m.opts().auto_cap);
        assert_eq!(simulate_with("xin chaof. vn ", &m), "Xin chào. Việt Nam ");
    }

    #[test]
    fn restoring_words_is_on_by_default_read_from_old_files_and_merged() {
        assert!(Config::default().restore && Config::default().opts().restore);
        // Settings saved before the option existed turn it on.
        let old: Config = serde_json::from_str(r#"{"on":true,"spell":true}"#).unwrap();
        assert!(old.restore);
        assert_eq!(simulate_with("keep vieejt ", &old), "keep việt ");
        // Turned off in the tab while the hotkey switched Vietnamese off: both stay.
        let before = Config::default();
        let mut edited = before.clone();
        edited.restore = false;
        let mut current = before.clone();
        current.on = false;
        let m = merge(&before, &edited, &current);
        assert!(!m.restore && !m.on && !m.opts().restore);
        assert_eq!(simulate_with("keep ", &m), "kêp ");
        // Without the spelling check nothing is restored.
        let mut c = Config::default();
        c.spell = false;
        assert!(!c.opts().spell);
        assert_eq!(simulate_with("keep ", &c), "kêp ");
    }

    #[test]
    fn tests_never_write_settings_or_start_the_hook() {
        assert!(no_writes());
        assert_eq!(write_cfg(), Ok(()));
        assert!(!running());
    }

    #[test]
    fn running_apps_are_offered_once_without_devsuite_or_those_left_out() {
        let names = ["Code.exe", "chrome.exe", "chrome.exe", "DevSuite-native.exe", "TextInputHost.exe", "notepad.exe", "System"].map(String::from);
        assert_eq!(app_choices(names, &["notepad.exe".to_string()]), vec!["chrome.exe".to_string(), "code.exe".into()]);
    }

    #[test]
    fn dates_and_times_are_filled_in_when_an_abbreviation_expands() {
        let now = chrono::NaiveDate::from_ymd_opt(2026, 3, 9).unwrap().and_hms_opt(7, 5, 0).unwrap();
        assert_eq!(fill_now("Ngày {date} lúc {time}, năm {year} ({weekday})", now), "Ngày 09/03/2026 lúc 07:05, năm 2026 (Thứ Hai)");
        // In capitals (an abbreviation typed in capitals), twice, and unknown or broken ones.
        assert_eq!(fill_now("{DATE} {Date}", now), "09/03/2026 09/03/2026");
        assert_eq!(fill_now("{x} {date {} { ", now), "{x} {date {} { ");
        assert_eq!(fill_now("Việt {weekday}{year}", now), "Việt Thứ Hai2026");
        assert_eq!(fill_now("", now), "");
        let sunday = chrono::NaiveDate::from_ymd_opt(2026, 3, 15).unwrap().and_hms_opt(23, 59, 0).unwrap();
        assert_eq!(fill_now("{weekday} {time}", sunday), "Chủ Nhật 23:59");
        // The simulation fills them too.
        let mut c = Config::default();
        c.macros.push(("hnay".into(), "{year}".into()));
        let y = chrono::Local::now().format("%Y").to_string();
        assert_eq!(simulate_with("hnay ", &c), format!("{y} "));
    }

    #[test]
    fn abbreviations_that_can_never_be_typed_are_found() {
        let list = pairs(&[("tp.hcm", "x"), ("k2", "y"), ("đc", "được"), ("a1", "z"), ("e-mail", "w"), ("ok", "v")]);
        use MacroIssue::Unreachable as U;
        assert_eq!(macro_issues_in(&list, Method::Telex), vec![Some(U), Some(U), None, Some(U), Some(U), None]);
        // VNI types its digits into the word.
        assert_eq!(macro_issues_in(&list, Method::Vni), vec![Some(U), None, None, None, Some(U), None]);
    }

    #[test]
    fn deleted_abbreviations_come_back_only_while_the_list_is_unchanged() {
        let before = pairs(&[("vn", "Việt Nam"), ("ko", "không")]);
        let after = pairs(&[("ko", "không")]);
        let u = MacroUndo { before: before.clone(), after: after.clone(), count: 1, at: 0.0 };
        assert_eq!(undo_deletion(&u, &after), Some(before));
        // Edited or deleted again since: Undo would throw that away.
        assert_eq!(undo_deletion(&u, &pairs(&[("ko", "không có")])), None);
        assert_eq!(undo_deletion(&u, &[]), None);
    }

    #[test]
    fn the_abbreviation_search_finds_marked_words_from_plain_letters() {
        assert!(macro_matches("vn", "Việt Nam", "viet"));
        assert!(macro_matches("vn", "Việt Nam", " VIET "));
        assert!(macro_matches("vn", "Việt Nam", "Việt"));
        // A search with marks wants those marks.
        assert!(!macro_matches("vn", "Việt Nam", "viết"));
        assert!(macro_matches("dc", "được", "duoc"));
        assert!(macro_matches("đc", "x", "dc"));
        assert!(macro_matches("hn", "Hà Nội", "ha noi"));
        assert!(!macro_matches("vn", "Việt Nam", "ha noi"));
        // Nothing to look for: every row.
        assert!(macro_matches("vn", "Việt Nam", "  "));
    }

    #[test]
    fn only_real_apps_are_offered_to_leave_out() {
        assert!(pickable("game.exe"));
        assert!(!pickable("devsuite-native.exe"));
        assert!(!pickable("searchhost.exe"));
        assert!(!pickable("system"));
    }

    #[test]
    fn an_app_to_leave_out_is_read_from_a_name_or_a_path() {
        assert_eq!(app_name(" Notepad ").as_deref(), Some("notepad.exe"));
        assert_eq!(app_name("GAME.EXE").as_deref(), Some("game.exe"));
        assert_eq!(app_name("\"C:\\Program Files\\Trò Chơi\\Game.exe\"").as_deref(), Some("game.exe"));
        assert_eq!(app_name("D:/tools/app").as_deref(), Some("app.exe"));
        for s in ["", "  ", "\"\"", "C:\\games\\"] {
            assert_eq!(app_name(s), None, "{s:?}");
        }
    }

    #[test]
    fn tests_never_schedule_a_save() {
        save_soon();
        assert!(!SAVE_DUE.load(Ordering::SeqCst));
        flush_save();
    }

    #[test]
    fn abbreviations_with_mark_keys_expand_in_the_simulation() {
        let mut c = Config::default();
        c.macros = pairs(&[("sw", "software"), ("đc", "địa chỉ")]);
        assert_eq!(simulate_with("sw ddc tw ", &c), "software địa chỉ tư ");
    }

    #[test]
    fn words_to_keep_are_read_and_used() {
        let have = vec!["test".to_string()];
        assert_eq!(kept_words(" Test, NGINX;err  err\tkhông a-b mp3 ", &have), vec!["nginx".to_string(), "err".into(), "mp3".into()]);
        assert!(kept_words("  ,; ", &[]).is_empty());
        let mut c = Config::default();
        assert_eq!(simulate_with("test vieetj ", &c), "tét việt ");
        c.keep = have;
        assert_eq!(simulate_with("test Test vieetj ", &c), "test Test việt ");
        // From the tab into the settings; files from before have none.
        assert_eq!(merge(&Config::default(), &c, &Config::default()).keep, c.keep);
        assert!(serde_json::from_str::<Config>(r#"{"on":true}"#).unwrap().keep.is_empty());
    }

    #[test]
    fn going_to_the_next_row_with_a_problem_comes_round() {
        let list = pairs(&[("a", "1"), ("a", "2"), ("b", "3"), ("a b", "4")]);
        let issues = macro_issues(&list);
        assert_eq!(issues, vec![None, Some(MacroIssue::Dup), None, Some(MacroIssue::Space)]);
        assert_eq!(next_issue(&issues, None), Some(1));
        assert_eq!(next_issue(&issues, Some(1)), Some(3));
        assert_eq!(next_issue(&issues, Some(3)), Some(1));
        // The list got shorter since, or nothing is wrong any more.
        assert_eq!(next_issue(&issues, Some(99)), Some(1));
        assert_eq!(next_issue(&[None, None], Some(0)), None);
        assert_eq!(next_issue(&[], None), None);
    }

    #[test]
    fn every_code_word_offered_needs_it_and_stays() {
        let mut c = Config::default();
        for w in CODE_WORDS {
            assert_ne!(simulate_with(&format!("{w} "), &c), format!("{w} "), "{w} is typed right already");
        }
        c.keep = kept_words(&CODE_WORDS.join(" "), &[]);
        assert_eq!(c.keep.len(), CODE_WORDS.len());
        for w in CODE_WORDS {
            assert_eq!(simulate_with(&format!("{w} "), &c), format!("{w} "));
        }
    }
}
