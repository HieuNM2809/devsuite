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
            app_state: HashMap::new(),
        }
    }
}

impl Config {
    fn opts(&self) -> Opts {
        Opts { method: self.method, modern: self.modern, spell: self.spell }
    }
}

fn config_path() -> std::path::PathBuf {
    devsuite_server::default_data_dir().join("native-vietkey.json")
}

fn load() -> Config {
    let path = config_path();
    let Ok(bytes) = std::fs::read(&path) else { return Config::default() };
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
/// crash or a full disk keeps the old file whole.
fn save_now() {
    if no_writes() {
        return;
    }
    static WRITING: Mutex<()> = Mutex::new(());
    let _one = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    let c = lock().cfg.clone();
    if let Ok(t) = serde_json::to_string_pretty(&c) {
        let path = config_path();
        if crate::theme::write_atomic(&path, &t).is_err() {
            // Not swapped in (something holds the file open): written in place instead.
            let _ = std::fs::write(&path, t);
        }
    }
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
    /// The window in front is one of DevSuite's own.
    own_fg: bool,
    ctx: Option<egui::Context>,
    /// The tray menu asked to show the settings tab.
    open_tab: bool,
}

fn shared() -> &'static Mutex<Shared> {
    static S: OnceLock<Mutex<Shared>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(Shared { cfg: load(), typer: Typer::default(), fg: 0, exe: String::new(), recent: vec![], glued: false, own_fg: false, ctx: None, open_tab: false }))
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
/// focused) stops counting after a moment. The tab repaints twice a second while the hook runs.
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
    {
        let mut s = lock();
        let old = (s.cfg.on, s.cfg.method, s.cfg.modern, s.cfg.spell);
        f(&mut s.cfg);
        // Only a change in how keys are read ends the word. The tab sets the config on every
        // keystroke in its abbreviation boxes: ending the word there made Vietnamese impossible
        // to type into them.
        if old != (s.cfg.on, s.cfg.method, s.cfg.modern, s.cfg.spell) {
            s.typer.reset();
        }
    }
    refresh_tray();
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
        app_state,
    }
}

/// Saves what the tab changed of its copy `before` (see `merge`).
fn commit(before: &Config, edited: &Config) {
    update(|cur| *cur = merge(before, edited, cur));
    save_now();
}

// ------------------------------------------------------------------ abbreviation files

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\t', "\\t").replace('\r', "").replace('\n', "\\n")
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

/// The abbreviations as a text file: a line each, the abbreviation, a Tab, then the text.
fn export_macros(m: &[(String, String)]) -> String {
    let mut out = String::from("# Gõ Việt — gõ tắt: từ tắt<Tab>thay bằng\r\n");
    for (k, v) in m.iter().filter(|(k, _)| !k.trim().is_empty()) {
        out.push_str(&format!("{}\t{}\r\n", k.trim(), escape(v)));
    }
    out
}

/// Reads an abbreviation file: ours (a Tab between the two) or the "từ:thay bằng" and
/// "từ=thay bằng" lines other input methods write. Lines starting with # or ; are notes; an
/// abbreviation is one word. The same abbreviation twice: the last one counts.
fn parse_macros(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = vec![];
    for line in text.trim_start_matches('\u{feff}').lines() {
        let l = line.trim_end_matches('\r');
        let t = l.trim_start();
        if t.is_empty() || t.starts_with('#') || t.starts_with(';') {
            continue;
        }
        let Some((k, v)) = t.split_once('\t').or_else(|| t.split_once(':')).or_else(|| t.split_once('=')) else { continue };
        let k = k.trim();
        if k.is_empty() || k.chars().any(char::is_whitespace) {
            continue;
        }
        let v = unescape(v.trim());
        out.retain(|(o, _)| o != k);
        out.push((k.to_string(), v));
    }
    out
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

/// The apps to offer for leaving out: exe names, lower case, once each, sorted; not DevSuite, not
/// those left out already and not the parts of Windows that are always there without a window
/// of their own to type in.
fn app_choices(names: impl IntoIterator<Item = String>, excluded: &[String]) -> Vec<String> {
    const SHELL: &[&str] = &["applicationframehost.exe", "textinputhost.exe", "shellexperiencehost.exe", "startmenuexperiencehost.exe", "searchhost.exe", "searchapp.exe", "lockapp.exe", "systemsettingsbroker.exe", "dwm.exe", "csrss.exe"];
    let mut v: Vec<String> = names.into_iter().map(|n| n.trim().to_lowercase()).filter(|n| n.ends_with(".exe") && !n.starts_with("devsuite") && !SHELL.contains(&n.as_str()) && !excluded.contains(n)).collect();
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

    /// Keys that type a character other than a blank: digits, letters, the numpad, punctuation.
    fn types_char(code: u16) -> bool {
        matches!(code, 0x30..=0x39 | 0x41..=0x5A | 0x60..=0x6F | 0xBA..=0xC0 | 0xDB..=0xDF | 0xE2)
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
        // UTF-16 units: a character outside the BMP goes as its two surrogates.
        for u in e.text.encode_utf16() {
            v.push(key_input(VIRTUAL_KEY(0), u, KEYEVENTF_UNICODE));
            v.push(key_input(VIRTUAL_KEY(0), u, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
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
        }
        let ctrl_key = matches!(vk, VK_CONTROL | VK_LCONTROL | VK_RCONTROL);
        let shift_key = matches!(vk, VK_SHIFT | VK_LSHIFT | VK_RSHIFT);
        if is_up && vk == VK_Z {
            HOT_HELD.store(false, Ordering::SeqCst);
        }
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
                    // Not with Ctrl (AltGr is Ctrl+Alt) or Win.
                    if down(VK_MENU) && !down(VK_CONTROL) && !down(VK_LWIN) && !down(VK_RWIN) {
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
        let fg = unsafe { GetForegroundWindow() };
        let fgi = fg.0 as isize;
        if fgi != 0 && fgi == TRAY.load(Ordering::SeqCst) {
            // Our own hidden window is in front while the tray menu is open: nothing to type
            // into, and not an app to remember a state for.
            s.typer.reset();
            return false;
        }
        // A new window in front: a new word, and maybe that app's own on / off.
        if fgi != s.fg {
            s.fg = fgi;
            s.typer.reset();
            s.glued = false;
            let exe = exe_of(fg);
            if !exe.is_empty() {
                s.recent.retain(|x| *x != exe);
                s.recent.insert(0, exe.clone());
                s.recent.truncate(15);
                if s.cfg.per_app {
                    if let Some(on) = s.cfg.app_state.get(&exe).copied() {
                        if on != s.cfg.on {
                            s.cfg.on = on;
                            later(repaint);
                            refresh_tray();
                        }
                    }
                }
            }
            s.exe = exe;
            let mut pid = 0u32;
            unsafe { GetWindowThreadProcessId(fg, Some(&mut pid)) };
            s.own_fg = pid != 0 && pid == std::process::id();
        }
        // DevSuite's own simulation box wants the raw keys.
        if s.own_fg && raw_keys() {
            s.typer.reset();
            return false;
        }
        // Off, or an app that is left out: nothing is touched, abbreviations included.
        if !s.cfg.on || s.cfg.excluded.iter().any(|x| *x == s.exe) {
            return false;
        }
        if matches!(vk, VK_SHIFT | VK_LSHIFT | VK_RSHIFT | VK_CAPITAL) {
            return false;
        }
        // A shortcut, not typing (AltGr is Ctrl+Alt): it passes and ends the word.
        if down(VK_CONTROL) || down(VK_MENU) || down(VK_LWIN) || down(VK_RWIN) {
            s.typer.reset();
            s.glued = false;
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
            if let Some(e) = s.typer.key(ch, &opts) {
                drop(s);
                send(&e, None);
                return true;
            }
            return false;
        }
        if vk == VK_BACK {
            // Past the start of the word we know: what stands before the caret is not known
            // any more, most likely the end of another word.
            if s.typer.shown().is_empty() {
                s.glued = true;
            }
            s.typer.backspace(&opts);
            return false;
        }
        // End of a word: expand an abbreviation, then type the key again after it.
        let ends = matches!(vk, VK_SPACE | VK_RETURN | VK_TAB) || (0xBA..=0xDF).contains(&code) || is_digit;
        let glued = std::mem::replace(&mut s.glued, types_char(code));
        if ends && s.cfg.macros_on && !glued {
            let word = s.typer.shown().to_string();
            if let Some(text) = vnengine::expand_abbrev(&word, &s.cfg.macros, s.cfg.macro_case) {
                let e = vnengine::Edit { back: word.chars().count(), text };
                s.typer.reset();
                drop(s);
                send(&e, Some(kb));
                return true;
            }
        }
        s.typer.reset();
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
            if kb.dwExtraInfo != MAGIC && (kb.flags.0 & LLKHF_INJECTED.0) == 0 {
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
    /// Stopped by the user: not started again until they press Start.
    stopped: bool,
    try_text: String,
    conv: String,
    new_app: String,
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
}

/// What is wrong with an abbreviation row (it would never expand, or another row wins).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MacroIssue {
    Empty,
    Space,
    Dup,
}

impl MacroIssue {
    fn text(self) -> &'static str {
        match self {
            MacroIssue::Empty => crate::i18n::t("Từ tắt trống: dòng này không bao giờ được dùng."),
            MacroIssue::Space => crate::i18n::t("Từ tắt có dấu cách: chỉ một từ mới được thay."),
            MacroIssue::Dup => crate::i18n::t("Trùng với một từ tắt ở trên: dòng trên được dùng."),
        }
    }
}

/// The problem of each abbreviation row, if any.
fn macro_issues(list: &[(String, String)]) -> Vec<Option<MacroIssue>> {
    list.iter()
        .enumerate()
        .map(|(i, (k, _))| {
            if k.trim().is_empty() {
                Some(MacroIssue::Empty)
            } else if k.chars().any(char::is_whitespace) {
                Some(MacroIssue::Space)
            } else if list[..i].iter().any(|(o, _)| o == k) {
                Some(MacroIssue::Dup)
            } else {
                None
            }
        })
        .collect()
}

/// "keys → text" for each set of keys, as the engine types them with these options.
fn examples(keys: &[&str], o: &Opts) -> String {
    keys.iter().map(|k| format!("{k} → {}", vnengine::render(&k.chars().collect::<Vec<_>>(), o))).collect::<Vec<_>>().join("   ·   ")
}

/// What the input method would type for `input` with these settings (abbreviations included).
fn simulate_with(input: &str, c: &Config) -> String {
    vnengine::simulate(input, &c.opts(), |w| if c.macros_on { vnengine::expand_abbrev(w, &c.macros, c.macro_case) } else { None })
}

/// A small rounded label for the status card.
fn chip(ui: &mut egui::Ui, p: &Palette, text: &str, color: Color32) {
    egui::Frame::new().fill(p.bg3).corner_radius(9).inner_margin(egui::Margin::symmetric(8, 2)).show(ui, |ui| {
        ui.label(RichText::new(text).size(11.5).color(color));
    });
}

fn card(ui: &mut egui::Ui, p: &Palette, title: &'static str, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new().fill(p.bg2).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(egui::Margin::same(16)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(crate::i18n::t(title)).size(13.5).family(crate::theme::semibold()).color(p.fg));
        ui.add_space(8.0);
        add(ui);
    });
    ui.add_space(12.0);
}

fn hint(ui: &mut egui::Ui, p: &Palette, text: &'static str) {
    ui.label(RichText::new(crate::i18n::t(text)).size(11.5).color(p.fg3));
}

/// A one-line box as tall as the buttons beside it (30 px), its text in the middle.
fn field(ui: &mut egui::Ui, text: &mut String, w: f32, hint: &str) -> egui::Response {
    ui.add(egui::TextEdit::singleline(text).desired_width(w).min_size(egui::vec2(w, 30.0)).hint_text(hint))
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
        Self { try_text: String::new(), conv: crate::i18n::t("Gõ hoặc dán văn bản vào đây rồi bấm một nút bên dưới.").to_string(), ..Default::default() }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        // Checked every few seconds: another input method running blocks the automatic start.
        let now = ui.input(|i| i.time);
        if self.other_at.is_none_or(|t| now - t > 3.0) {
            self.other = other_ime();
            self.other_at = Some(now);
        }
        // A start that failed is not tried again on every frame: the card below has Retry.
        let failed = failure();
        if !running() && !self.stopped && self.other.is_none() && failed.is_none() && std::env::var_os("DEVSUITE_NATIVE_SHOT").is_none() {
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
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin::symmetric(24, 18)).show(ui, |ui| {
                // The two columns fill the page (no empty strip on the right); on a very wide
                // window they stop growing and sit in the middle.
                let full = ui.available_rect_before_wrap();
                let w = full.width().min(1480.0);
                let column = egui::Rect::from_min_size(egui::pos2(full.left() + (full.width() - w) / 2.0, full.top()), egui::vec2(w, full.height()));
                ui.scope_builder(egui::UiBuilder::new().max_rect(column), |ui| {
                    ui.set_max_width(w);
                    if let Some(o) = self.other.clone() {
                        Self::warn_frame(p).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                crate::icons::show(ui, "alert", 18.0, crate::kit::RED);
                                ui.add_space(4.0);
                                ui.vertical(|ui| {
                                    ui.label(RichText::new(crate::i18n::tf(format!("Một bộ gõ tiếng Việt khác đang chạy ({o}). Hai bộ gõ cùng lúc sẽ bỏ dấu hai lần — hãy thoát bộ gõ đó (chuột phải biểu tượng ở khay → Thoát) rồi Gõ Việt sẽ tự chạy."))).color(p.fg));
                                    if running() {
                                        ui.label(RichText::new(crate::i18n::t("Gõ Việt cũng đang chạy: hãy dừng một trong hai.")).size(12.0).color(crate::kit::RED));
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
                    ui.columns(2, |cols| {
                        let (l, r) = cols.split_at_mut(1);
                        let (l, r) = (&mut l[0], &mut r[0]);
                        Self::method_card(l, p, &mut c);
                        self.apps_card(l, p, &mut c);
                        Self::cheat_card(l, p, c.method);
                        self.try_card(r, p, &c);
                        self.macros_card(r, p, &mut c);
                        self.convert_card(r, p, &c);
                    });
                });
            });
        });
        if c != before {
            commit(&before, &c);
        }
        if running() {
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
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
            ui.horizontal(|ui| {
                let (r, resp) = ui.allocate_exact_size(egui::vec2(64.0, 64.0), egui::Sense::click());
                let (h, _) = crate::kit::anim(ui, &resp);
                ui.painter().rect(r.expand(h * 2.0), 14.0, fill, egui::Stroke::new(1.0, if run && c.on { fill } else { p.border }), egui::StrokeKind::Inside);
                ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, big, egui::FontId::new(30.0, crate::theme::semibold()), fg);
                if resp.on_hover_text(crate::i18n::t("Bấm để chuyển")).clicked() {
                    c.on = !c.on;
                }
                ui.add_space(14.0);
                ui.vertical(|ui| {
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
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    // The main action first (rightmost); every button 30 px high.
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
                });
            });
        });
        ui.add_space(14.0);
    }

    /// The settings at a glance, and the app typed in last (left out or not).
    fn status_chips(ui: &mut egui::Ui, p: &Palette, c: &Config, run: bool) {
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
                if let Some(a) = recent_apps().into_iter().find(|a| !a.starts_with("devsuite")) {
                    if c.excluded.contains(&a) {
                        chip(ui, p, &crate::i18n::tf(format!("Ứng dụng trước: {a} · bị loại trừ")), crate::kit::RED);
                    } else {
                        chip(ui, p, &crate::i18n::tf(format!("Ứng dụng trước: {a}")), p.fg2);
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
            egui::Grid::new("vk-cheat").num_columns(5).spacing([18.0, 5.0]).striped(false).show(ui, |ui| {
                head(ui, "", false);
                head(ui, "Telex", method == Method::Telex);
                head(ui, "VNI", method == Method::Vni);
                head(ui, "VIQR", false);
                head(ui, crate::i18n::t("Kết quả"), false);
                ui.end_row();
                for (name, telex, vni, viqr, out) in rows {
                    ui.label(RichText::new(crate::i18n::t(name)).size(12.5).color(p.fg2));
                    for (k, on) in [(telex, method == Method::Telex), (vni, method == Method::Vni), (viqr, false)] {
                        ui.label(RichText::new(k).monospace().color(if on { p.accent } else { p.fg2 }));
                    }
                    ui.label(RichText::new(out).size(12.5).color(p.fg));
                    ui.end_row();
                }
                let sample = "Việt Nam đẹp";
                ui.label(RichText::new(crate::i18n::t("Ví dụ")).size(12.5).color(p.fg2));
                for (k, on) in [("Vieejt Nam ddepj".to_string(), method == Method::Telex), ("Vie65t Nam d9e5p".to_string(), method == Method::Vni), (vnengine::to_viqr(sample), false)] {
                    ui.label(RichText::new(k).monospace().color(if on { p.accent } else { p.fg2 }));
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
            egui::Grid::new("vk-opts").num_columns(2).spacing([16.0, 10.0]).min_row_height(30.0).show(ui, |ui| {
                grid_label(ui, p, crate::i18n::t("Kiểu gõ"));
                crate::kit::seg(ui, p, &mut c.method, &[(Method::Telex, "Telex"), (Method::Vni, "VNI")]);
                ui.end_row();
                grid_label(ui, p, crate::i18n::t("Đặt dấu"));
                crate::kit::seg(ui, p, &mut c.modern, &[(true, crate::i18n::t("Kiểu mới: hoà, thuý")), (false, crate::i18n::t("Kiểu cũ: hòa, thúy"))]);
                ui.end_row();
                grid_label(ui, p, crate::i18n::t("Chính tả"));
                crate::kit::seg(ui, p, &mut c.spell, &[(true, crate::i18n::t("Kiểm tra")), (false, crate::i18n::t("Không kiểm tra"))]);
                ui.end_row();
                grid_label(ui, p, crate::i18n::t("Phím chuyển Việt/Anh"));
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
                    egui::Frame::new().fill(p.bg3).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(15).inner_margin(egui::Margin { left: 12, right: 3, top: 3, bottom: 3 }).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            ui.label(RichText::new(a).size(12.5).color(p.fg));
                            if crate::kit::icon_btn(ui, p, "x", crate::i18n::t("Bỏ khỏi danh sách")).clicked() {
                                remove = Some(i);
                            }
                        });
                    });
                }
                if c.excluded.is_empty() {
                    ui.label(RichText::new(crate::i18n::t("Chưa loại trừ ứng dụng nào.")).size(12.0).color(p.fg3));
                }
            });
            if let Some(i) = remove {
                c.excluded.remove(i);
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let r = field(ui, &mut self.new_app, 150.0, "app.exe");
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if crate::kit::btn(ui, p, "plus", crate::i18n::t("Thêm")).clicked() || enter {
                    let a = self.new_app.trim().to_lowercase();
                    if !a.is_empty() {
                        // ".exe" first: "notepad" must not be added beside "notepad.exe".
                        let a = if a.ends_with(".exe") { a } else { format!("{a}.exe") };
                        if !c.excluded.contains(&a) {
                            c.excluded.push(a);
                        }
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
                for (a, on) in apps {
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::hover());
                        let fill = if *on { crate::kit::accent_bg(p) } else { p.bg3 };
                        ui.painter().rect_filled(r, 5.0, fill);
                        ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, if *on { "V" } else { "E" }, egui::FontId::new(12.0, crate::theme::semibold()), if *on { p.accent } else { p.fg2 });
                        ui.label(RichText::new(a).color(p.fg));
                        if crate::kit::icon_btn(ui, p, "x", crate::i18n::t("Quên")).clicked() {
                            forget = Some(a.clone());
                        }
                    });
                }
                if let Some(a) = forget {
                    c.app_state.remove(&a);
                }
            }
        });
    }

    /// The picker of apps to leave out: those with a window now, then those used lately.
    fn app_picker(&mut self, ui: &mut egui::Ui, p: &Palette, c: &mut Config) {
        ui.set_min_width(260.0);
        field(ui, &mut self.app_q, 250.0, crate::i18n::t("Tìm ứng dụng…"));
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
                (crate::kit::RED, crate::i18n::t("DevSuite đang nằm trong danh sách loại trừ nên ô này không có dấu."))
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
                if crate::kit::btn(ui, p, "trash", crate::i18n::t("Xoá")).clicked() {
                    self.try_text.clear();
                }
            }
            ui.add_space(14.0);
            ui.separator();
            ui.add_space(6.0);
            // The engine on its own: the keys typed here are not converted by the hook (only in
            // DevSuite's window, only while this box has the focus); the result is shown below.
            ui.label(RichText::new(crate::i18n::t("Mô phỏng bộ máy")).family(crate::theme::semibold()).color(p.fg));
            hint(ui, p, "Gõ phím thô (Telex hoặc VNI, theo cài đặt ở bên trái): kết quả hiện ngay, gồm cả gõ tắt — không cần bộ gõ chạy.");
            ui.add_space(6.0);
            let sample = if c.method == Method::Telex { "Vieejt Nam ddepj quas, vn oiw!" } else { "Vie65t Nam d9e5p qua1, vn o7i!" };
            let r = ui.add(egui::TextEdit::multiline(&mut self.sim).desired_rows(2).desired_width(f32::INFINITY).font(egui::TextStyle::Monospace).hint_text(sample));
            let window_focused = ui.input(|i| i.viewport().focused.unwrap_or(true));
            RAW.store(r.has_focus() && window_focused, Ordering::SeqCst);
            RAW_AT.store(now_ms(), Ordering::SeqCst);
            ui.add_space(6.0);
            let (src, placeholder) = if self.sim.is_empty() { (sample, true) } else { (self.sim.as_str(), false) };
            let out = simulate_with(src, c);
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
                    if crate::kit::btn(ui, p, "trash", crate::i18n::t("Xoá")).clicked() {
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
                let bw = |s: &str| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), egui::FontId::proportional(13.0), p.fg).size().x) + 15.0 + 7.0 + 24.0;
                let w = (ui.available_width() - bw(imp) - bw(exp) - 2.0 * gap - 1.0).max(120.0);
                let r = field(ui, &mut self.macro_q, w, crate::i18n::t("Tìm từ tắt… (Ctrl+F)"));
                if std::mem::take(&mut self.focus_search) {
                    r.request_focus();
                }
                if r.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    self.macro_q.clear();
                }
                if crate::kit::btn(ui, p, "folder", imp).on_hover_text(crate::i18n::t("Thêm từ tắt từ tệp văn bản (mỗi dòng: từ tắt, Tab, thay bằng)")).clicked() {
                    Self::import(ui.ctx(), c);
                }
                if crate::kit::btn(ui, p, "save", exp).on_hover_text(crate::i18n::t("Lưu các từ tắt ra tệp văn bản")).clicked() {
                    Self::export(ui.ctx(), c);
                }
            });
            ui.add_space(8.0);
            let q = self.macro_q.trim().to_lowercase();
            let shown: Vec<usize> = (0..c.macros.len()).filter(|&i| q.is_empty() || c.macros[i].0.to_lowercase().contains(&q) || c.macros[i].1.to_lowercase().contains(&q)).collect();
            let gap = ui.spacing().item_spacing.x;
            let key_w = 120.0;
            // Key, text, the problem mark (18 px) and the delete button (24 px).
            let wide = (ui.available_width() - key_w - 24.0 - 18.0 - 3.0 * gap).max(140.0);
            let issues = macro_issues(&c.macros);
            let now = ui.input(|i| i.time);
            if self.confirm_clear.is_some_and(|t| now - t > 4.0) {
                self.confirm_clear = None;
            }
            let mut clear_all = false;
            ui.horizontal(|ui| {
                ui.add_sized([key_w, 16.0], egui::Label::new(RichText::new(crate::i18n::t("Từ tắt")).size(11.5).color(p.fg3)));
                ui.label(RichText::new(crate::i18n::t("Thay bằng")).size(11.5).color(p.fg3));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let n = if q.is_empty() { c.macros.len().to_string() } else { format!("{}/{}", shown.len(), c.macros.len()) };
                    crate::kit::badge(ui, p, &n);
                    if !c.macros.is_empty() {
                        if self.confirm_clear.is_some() {
                            let b = ui.add(egui::Button::new(RichText::new(crate::i18n::t("Bấm lần nữa để xoá hết")).size(11.5).color(crate::kit::RED)).frame(false));
                            if b.clicked() {
                                clear_all = true;
                                self.confirm_clear = None;
                            }
                        } else if crate::kit::icon_btn(ui, p, "trash", crate::i18n::t("Xoá tất cả từ tắt")).clicked() {
                            self.confirm_clear = Some(now);
                        }
                    }
                });
            });
            ui.add_space(2.0);
            let mut remove = None;
            egui::ScrollArea::vertical().id_salt("vk-macros").max_height(300.0).auto_shrink([false, true]).show(ui, |ui| {
                for &i in &shown {
                    let (k, v) = &mut c.macros[i];
                    ui.horizontal(|ui| {
                        field(ui, k, key_w, "");
                        field(ui, v, wide, "");
                        let (r, resp) = ui.allocate_exact_size(egui::vec2(18.0, 30.0), egui::Sense::hover());
                        if let Some(issue) = issues.get(i).copied().flatten() {
                            crate::icons::paint(ui, egui::Rect::from_center_size(r.center(), egui::vec2(15.0, 15.0)), "alert", 15.0, crate::kit::RED);
                            resp.on_hover_text(issue.text());
                        }
                        if crate::kit::icon_btn(ui, p, "trash", crate::i18n::t("Xoá")).clicked() {
                            remove = Some(i);
                        }
                    });
                }
                if shown.is_empty() {
                    let text = if c.macros.is_empty() { crate::i18n::t("Chưa có từ tắt nào.").to_string() } else { crate::i18n::tf(format!("Không có từ tắt nào khớp “{}”.", self.macro_q.trim())) };
                    ui.label(RichText::new(text).size(12.0).color(p.fg3));
                }
            });
            if let Some(i) = remove {
                c.macros.remove(i);
            }
            if clear_all {
                let n = c.macros.len();
                c.macros.clear();
                crate::kit::toast(ui.ctx(), crate::kit::Kind::Info, crate::i18n::tf(format!("Đã xoá {n} từ tắt.")));
            }
            let bad = issues.iter().filter(|x| x.is_some()).count();
            if bad > 0 {
                ui.label(RichText::new(crate::i18n::tf(format!("{bad} dòng có vấn đề (dấu đỏ) — di chuột lên dấu để xem."))).size(11.5).color(crate::kit::RED));
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                field(ui, &mut self.new_key, key_w, crate::i18n::t("từ tắt"));
                let r = field(ui, &mut self.new_val, wide - 70.0, crate::i18n::t("thay bằng"));
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (crate::kit::btn(ui, p, "plus", crate::i18n::t("Thêm")).clicked() || enter) && !self.new_key.trim().is_empty() {
                    let k = self.new_key.trim().to_string();
                    if k.chars().any(char::is_whitespace) {
                        crate::kit::toast(ui.ctx(), crate::kit::Kind::Error, crate::i18n::t("Từ tắt phải là một từ, không có dấu cách."));
                    } else {
                        add_macros(&mut c.macros, vec![(k, self.new_val.clone())]);
                        self.new_key.clear();
                        self.new_val.clear();
                        self.macro_q.clear();
                    }
                }
            });
        });
    }

    fn import(ctx: &egui::Context, c: &mut Config) {
        let pick = rfd::FileDialog::new().set_title(crate::i18n::t("Nhập gõ tắt")).add_filter(crate::i18n::t("Tệp văn bản"), &["txt"]).add_filter(crate::i18n::t("Mọi tệp"), &["*"]).pick_file();
        let Some(path) = pick else { return };
        match std::fs::read(&path) {
            Err(e) => crate::kit::toast(ctx, crate::kit::Kind::Error, crate::i18n::tf(format!("Không đọc được tệp: {e}"))),
            Ok(b) => {
                let list = parse_macros(&decode_text(&b));
                if list.is_empty() {
                    crate::kit::toast(ctx, crate::kit::Kind::Error, crate::i18n::t("Không thấy từ tắt nào trong tệp (mỗi dòng: từ tắt, Tab, thay bằng)."));
                } else {
                    let n = list.len();
                    let (a, u) = add_macros(&mut c.macros, list);
                    crate::kit::toast(ctx, crate::kit::Kind::Ok, crate::i18n::tf(format!("Đã đọc {n} từ tắt: {a} mới, {u} thay đổi.")));
                }
            }
        }
    }

    fn export(ctx: &egui::Context, c: &Config) {
        let pick = rfd::FileDialog::new().set_title(crate::i18n::t("Xuất gõ tắt")).set_file_name("go-tat.txt").add_filter(crate::i18n::t("Tệp văn bản"), &["txt"]).save_file();
        let Some(path) = pick else { return };
        match std::fs::write(&path, export_macros(&c.macros)) {
            Ok(()) => crate::kit::toast(ctx, crate::kit::Kind::Ok, crate::i18n::tf(format!("Đã xuất {} từ tắt.", c.macros.len()))),
            Err(e) => crate::kit::toast(ctx, crate::kit::Kind::Error, crate::i18n::tf(format!("Không ghi được tệp: {e}"))),
        }
    }

    fn convert_card(&mut self, ui: &mut egui::Ui, p: &Palette, c: &Config) {
        card(ui, p, "Chuyển đổi văn bản", |ui| {
            ui.add(egui::TextEdit::multiline(&mut self.conv).desired_rows(4).desired_width(f32::INFINITY));
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                let method = if c.method == Method::Telex { "Telex" } else { "VNI" };
                let typed = crate::i18n::tf(format!("{method} → có dấu"));
                if crate::kit::btn(ui, p, "keyboard", &typed).on_hover_text(crate::i18n::t("Đọc văn bản như phím gõ với cài đặt hiện tại (không gồm gõ tắt): Vieejt → Việt")).clicked() {
                    let o = c.opts();
                    self.conv = vnengine::simulate(&self.conv, &o, |_| None);
                }
                if crate::kit::btn(ui, p, "swap", crate::i18n::t("VIQR → Unicode")).on_hover_text("Vie^.t Nam → Việt Nam").clicked() {
                    self.conv = vnengine::from_viqr(&self.conv);
                }
                if crate::kit::btn(ui, p, "swap", crate::i18n::t("Unicode → VIQR")).on_hover_text("Việt Nam → Vie^.t Nam").clicked() {
                    self.conv = vnengine::to_viqr(&self.conv);
                }
            });
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if crate::kit::btn(ui, p, "edit", crate::i18n::t("Bỏ dấu")).clicked() {
                    self.conv = vnengine::strip_marks(&self.conv);
                }
                if crate::kit::btn(ui, p, "edit", crate::i18n::t("VIẾT HOA")).clicked() {
                    self.conv = self.conv.to_uppercase();
                }
                if crate::kit::btn(ui, p, "edit", crate::i18n::t("viết thường")).clicked() {
                    self.conv = self.conv.to_lowercase();
                }
                if crate::kit::btn(ui, p, "edit", crate::i18n::t("Viết Hoa Đầu Từ")).clicked() {
                    self.conv = vnengine::title_case(&self.conv);
                }
                if crate::kit::btn(ui, p, "copy", crate::i18n::t("Chép")).clicked() {
                    ui.ctx().copy_text(self.conv.clone());
                    crate::kit::toast(ui.ctx(), crate::kit::Kind::Ok, crate::i18n::t("Đã chép"));
                }
            });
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
        assert_eq!(examples(&["hoaf", "class"], &o), "hoaf → hoà   ·   class → class");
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

    #[test]
    fn running_apps_are_offered_once_without_devsuite_or_those_left_out() {
        let names = ["Code.exe", "chrome.exe", "chrome.exe", "DevSuite-native.exe", "TextInputHost.exe", "notepad.exe", "System"].map(String::from);
        assert_eq!(app_choices(names, &["notepad.exe".to_string()]), vec!["chrome.exe".to_string(), "code.exe".into()]);
    }
}
