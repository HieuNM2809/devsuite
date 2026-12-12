//! Gõ Việt: a Vietnamese input method for every app, like the small typing tools Vietnamese
//! Windows users keep in the tray, built into DevSuite.
//!
//! A low-level keyboard hook (on its own thread, with a message loop) feeds letters to the
//! engine in `vnengine`; when a key changes the word it is swallowed and the difference is typed
//! with SendInput (backspaces, then Unicode characters). A tray icon shows V / E: click to switch,
//! right-click for the menu. Ctrl+Shift (or Alt+Z) switches from any app.
//!
//! The settings tab: on/off, Telex / VNI, tone place, spell check, switch key, apps left out,
//! per-app memory, abbreviations, a box to try typing and a text converter.

use crate::theme::Palette;
use crate::vnengine::{self, Method, Opts, Typer};
use eframe::egui::{self, Color32, RichText};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
pub enum Hotkey {
    #[default]
    CtrlShift,
    AltZ,
}

#[derive(Clone, Serialize, Deserialize)]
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
        if !text.trim().is_empty() {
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
    static WRITING: Mutex<()> = Mutex::new(());
    let _one = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    let c = lock().cfg.clone();
    if let Ok(t) = serde_json::to_string_pretty(&c) {
        let path = config_path();
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, &t).is_ok() && std::fs::rename(&tmp, &path).is_err() {
            // Not swapped in (something holds the file open): written in place instead.
            let _ = std::fs::write(&path, t);
            let _ = std::fs::remove_file(&tmp);
        }
    }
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
    ctx: Option<egui::Context>,
    /// The tray menu asked to show the settings tab.
    open_tab: bool,
}

fn shared() -> &'static Mutex<Shared> {
    static S: OnceLock<Mutex<Shared>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(Shared { cfg: load(), typer: Typer::default(), fg: 0, exe: String::new(), recent: vec![], glued: false, ctx: None, open_tab: false }))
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
/// `stop` was asked (also seen by a thread that is still starting and has no message queue yet).
static STOP: AtomicBool = AtomicBool::new(false);
static THREAD: AtomicU32 = AtomicU32::new(0);
static TRAY: AtomicIsize = AtomicIsize::new(0);

pub fn running() -> bool {
    RUNNING.load(Ordering::SeqCst)
}

pub fn config() -> Config {
    lock().cfg.clone()
}

/// Takes new settings without writing the file.
fn apply_config(c: Config) {
    {
        let mut s = lock();
        // Only a change in how keys are read ends the word. The tab sets the config on every
        // keystroke in its abbreviation boxes: ending the word there made Vietnamese impossible
        // to type into them.
        let same = s.cfg.on == c.on && s.cfg.method == c.method && s.cfg.modern == c.modern && s.cfg.spell == c.spell;
        s.cfg = c;
        if !same {
            s.typer.reset();
        }
    }
    refresh_tray();
}

pub fn set_config(c: Config) {
    apply_config(c);
    save_now();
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

/// Another Vietnamese input method running now (two at once would mark every word twice).
pub fn other_ime() -> Option<String> {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
        const KNOWN: &[(&str, &str)] = &[("evkey", "EVKey"), ("unikey", "UniKey"), ("openkey", "OpenKey"), ("gotiengviet", "GoTiengViet"), ("vietkey", "Vietkey")];
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut found = None;
        if Process32FirstW(snap, &mut e).is_ok() {
            loop {
                let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
                let name = String::from_utf16_lossy(&e.szExeFile[..n]).to_lowercase();
                if !name.starts_with("devsuite") {
                    if let Some((_, label)) = KNOWN.iter().find(|(k, _)| name.starts_with(k)) {
                        found = Some(label.to_string());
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
    // No thread, no hook: not "running" (it would never be started again).
    #[cfg(windows)]
    if std::thread::Builder::new().name("vietkey".into()).spawn(win::run).is_err() {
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
            if let Some((_, text)) = s.cfg.macros.iter().find(|(k, _)| !k.is_empty() && *k == word) {
                let e = vnengine::Edit { back: word.chars().count(), text: text.clone() };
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
            let mut c = super::config();
            match cmd {
                1 => {
                    super::toggle();
                    return;
                }
                2 => c.method = Method::Telex,
                3 => c.method = Method::Vni,
                4 => c.spell = !c.spell,
                5 => c.modern = !c.modern,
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
            }
            // The file is written elsewhere: this is the thread of the keyboard hook.
            super::apply_config(c);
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
            for flag in [&CLICKED, &PENDING, &HOT_HELD] {
                flag.store(false, Ordering::SeqCst);
            }
            let kb = SetWindowsHookExW(WH_KEYBOARD_LL, Some(kb_proc), hinst, 0).ok();
            let ms = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), hinst, 0).ok();
            // GetMessage gives -1 on an error: that ends the loop too.
            while !STOP.load(Ordering::SeqCst) && GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            if let Some(h) = kb {
                let _ = UnhookWindowsHookEx(h);
            }
            if let Some(h) = ms {
                let _ = UnhookWindowsHookEx(h);
            }
            if let Some(h) = hwnd {
                tray(h.0 as isize, NIM_DELETE);
                let _ = DestroyWindow(h);
            }
            TRAY.store(0, Ordering::SeqCst);
            lock().typer.reset();
            THREAD.store(0, Ordering::SeqCst);
            RUNNING.store(false, Ordering::SeqCst);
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
    new_key: String,
    new_val: String,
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
        if !running() && !self.stopped && self.other.is_none() && std::env::var_os("DEVSUITE_NATIVE_SHOT").is_none() {
            start(&ctx);
        }
        let mut c = config();
        let before = serde_json::to_string(&c).unwrap_or_default();
        crate::kit::app_header(ui, p, "vietkey", crate::i18n::t("Gõ Việt"), Color32::from_rgb(0x2f, 0x6f, 0xe4), |ui| {
            ui.label(RichText::new(crate::i18n::t("Bộ gõ tiếng Việt cho mọi ứng dụng")).size(12.0).color(p.fg3));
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
                        egui::Frame::new().fill(crate::kit::mix(p.bg2, crate::kit::RED, 0.12)).stroke(egui::Stroke::new(1.0, crate::kit::mix(p.border, crate::kit::RED, 0.5))).corner_radius(10).inner_margin(egui::Margin::same(14)).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(RichText::new(crate::i18n::tf(format!("{o} đang chạy. Hai bộ gõ cùng lúc sẽ bỏ dấu hai lần — hãy thoát {o} (chuột phải biểu tượng ở khay → Thoát) rồi Gõ Việt sẽ tự chạy."))).color(p.fg));
                            if running() {
                                ui.label(RichText::new(crate::i18n::t("Gõ Việt cũng đang chạy: hãy dừng một trong hai.")).size(12.0).color(crate::kit::RED));
                            }
                        });
                        ui.add_space(12.0);
                    }
                    self.status(ui, p, &mut c);
                    ui.columns(2, |cols| {
                        let (l, r) = cols.split_at_mut(1);
                        let (l, r) = (&mut l[0], &mut r[0]);
                        Self::method_card(l, p, &mut c);
                        Self::apps_card(l, p, &mut c, &mut self.new_app);
                        self.try_card(r, p, &c);
                        self.macros_card(r, p, &mut c);
                        self.convert_card(r, p);
                    });
                });
            });
        });
        if serde_json::to_string(&c).unwrap_or_default() != before {
            set_config(c);
        }
        if running() {
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }
    }

    fn status(&mut self, ui: &mut egui::Ui, p: &Palette, c: &mut Config) {
        // Not running: the card says so and offers to start it; V / E is then only what it will
        // start with (shown grey), not something that is typing now.
        let run = running();
        let big = if c.on { "V" } else { "E" };
        let (fill, fg) = if run && c.on { (Color32::from_rgb(0x2f, 0x6f, 0xe4), Color32::WHITE) } else { (p.bg3, p.fg2) };
        let line = match (run, c.on) {
            (false, _) => crate::i18n::t("Bộ gõ chưa chạy"),
            (true, true) => crate::i18n::t("Đang gõ tiếng Việt"),
            (true, false) => crate::i18n::t("Đang gõ tiếng Anh (bộ gõ tắt)"),
        };
        egui::Frame::new().fill(p.bg2).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(12).inner_margin(egui::Margin::same(18)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (r, resp) = ui.allocate_exact_size(egui::vec2(64.0, 64.0), egui::Sense::click());
                let (h, _) = crate::kit::anim(ui, &resp);
                ui.painter().rect_filled(r.expand(h * 2.0), 14.0, fill);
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
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    // The main action first (rightmost), both buttons the same height.
                    let size = egui::vec2(150.0, 34.0);
                    let label = if c.on { crate::i18n::t("Tắt tiếng Việt") } else { crate::i18n::t("Bật tiếng Việt") };
                    if run {
                        if ui.add(crate::kit::primary(label, p).min_size(size)).clicked() {
                            c.on = !c.on;
                        }
                        if ui.add(egui::Button::new(crate::i18n::t("Dừng bộ gõ")).min_size(egui::vec2(0.0, size.y))).on_hover_text(crate::i18n::t("Gỡ hook bàn phím và biểu tượng khay")).clicked() {
                            stop();
                            self.stopped = true;
                        }
                    } else {
                        if ui.add(crate::kit::primary(crate::i18n::t("Chạy bộ gõ"), p).min_size(size)).clicked() {
                            self.stopped = false;
                            start(ui.ctx());
                        }
                        if ui.add(egui::Button::new(label).min_size(egui::vec2(0.0, size.y))).clicked() {
                            c.on = !c.on;
                        }
                    }
                });
            });
        });
        ui.add_space(14.0);
    }

    fn method_card(ui: &mut egui::Ui, p: &Palette, c: &mut Config) {
        card(ui, p, "Kiểu gõ", |ui| {
            crate::kit::tabs(ui, p, &mut c.method, &[(Method::Telex, "Telex"), (Method::Vni, "VNI")]);
            ui.add_space(10.0);
            ui.checkbox(&mut c.modern, crate::i18n::t("Đặt dấu kiểu mới (hoà, thuý thay vì hòa, thúy)"));
            ui.checkbox(&mut c.spell, crate::i18n::t("Kiểm tra chính tả: giữ nguyên từ không phải tiếng Việt (class, windows)"));
            ui.checkbox(&mut c.per_app, crate::i18n::t("Nhớ bật/tắt riêng cho từng ứng dụng"));
            ui.checkbox(&mut c.beep, crate::i18n::t("Phát âm báo khi chuyển"));
            ui.checkbox(&mut c.autostart, crate::i18n::t("Chạy bộ gõ khi mở DevSuite"));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(crate::i18n::t("Phím chuyển Việt/Anh")).color(p.fg2));
                crate::kit::seg(ui, p, &mut c.hotkey, &[(Hotkey::CtrlShift, "Ctrl+Shift"), (Hotkey::AltZ, "Alt+Z")]);
            });
        });
    }

    fn apps_card(ui: &mut egui::Ui, p: &Palette, c: &mut Config, new_app: &mut String) {
        card(ui, p, "Loại trừ ứng dụng", |ui| {
            hint(ui, p, "Bộ gõ không can thiệp vào các ứng dụng này (game, phần mềm điều khiển từ xa…).");
            ui.add_space(6.0);
            let mut remove = None;
            ui.horizontal_wrapped(|ui| {
                for (i, a) in c.excluded.iter().enumerate() {
                    egui::Frame::new().fill(p.bg3).corner_radius(12).inner_margin(egui::Margin { left: 10, right: 4, top: 3, bottom: 3 }).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(a).size(12.5).color(p.fg));
                            if ui.add(egui::Button::new(RichText::new("×").size(13.0)).frame(false)).on_hover_text(crate::i18n::t("Bỏ khỏi danh sách")).clicked() {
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
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let r = ui.add(egui::TextEdit::singleline(new_app).hint_text("app.exe").desired_width(170.0));
                let add = ui.button(crate::i18n::t("+ Thêm")).clicked() || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                if add {
                    let a = new_app.trim().to_lowercase();
                    if !a.is_empty() {
                        // ".exe" first: "notepad" must not be added beside "notepad.exe".
                        let a = if a.ends_with(".exe") { a } else { format!("{a}.exe") };
                        if !c.excluded.contains(&a) {
                            c.excluded.push(a);
                        }
                    }
                    new_app.clear();
                }
                let recent = recent_apps();
                let pick = egui::ComboBox::from_id_salt("vk-recent").selected_text(crate::i18n::t("Ứng dụng vừa dùng")).width(180.0);
                pick.show_ui(ui, |ui| {
                    if recent.is_empty() {
                        ui.label(RichText::new(crate::i18n::t("Chưa có — hãy gõ thử ở ứng dụng khác")).color(p.fg3));
                    }
                    let fresh: Vec<&String> = recent.iter().filter(|a| !c.excluded.contains(a)).collect();
                    for a in fresh {
                        if ui.selectable_label(false, a).clicked() {
                            c.excluded.push(a.clone());
                        }
                    }
                });
            });
            if c.per_app && !c.app_state.is_empty() {
                ui.add_space(10.0);
                hint(ui, p, "Trạng thái đã nhớ theo ứng dụng:");
                let mut forget = None;
                for (a, on) in &c.app_state {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(if *on { "V" } else { "E" }).family(crate::theme::semibold()).color(if *on { p.accent } else { p.fg3 }));
                        ui.label(a);
                        if ui.small_button(crate::i18n::t("Quên")).clicked() {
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

    fn try_card(&mut self, ui: &mut egui::Ui, p: &Palette, c: &Config) {
        card(ui, p, "Gõ thử", |ui| {
            if c.on && running() {
                hint(ui, p, "Gõ vào ô dưới đây (bộ gõ đang chạy nên ô này cũng như mọi ứng dụng khác).");
            } else {
                hint(ui, p, "Bật tiếng Việt để gõ thử.");
            }
            ui.add_space(6.0);
            ui.add(egui::TextEdit::multiline(&mut self.try_text).desired_rows(3).desired_width(f32::INFINITY).hint_text(if c.method == Method::Telex { "Vieejt Nam ddeepj quas!" } else { "Vie65t Nam d9e5p qua1!" }));
            ui.add_space(8.0);
            let rows: &[(&str, &str)] = if c.method == Method::Telex {
                &[("s f r x j", "sắc huyền hỏi ngã nặng"), ("z", "xoá dấu"), ("aa ee oo", "â ê ô"), ("aw ow uw w", "ă ơ ư ư"), ("dd", "đ"), ("gõ 2 lần", "bỏ dấu vừa đặt: ass → as")]
            } else {
                &[("1 2 3 4 5", "sắc huyền hỏi ngã nặng"), ("0", "xoá dấu"), ("6", "â ê ô"), ("7", "ơ ư"), ("8", "ă"), ("9", "đ")]
            };
            egui::Grid::new("vk-cheat").num_columns(2).spacing([18.0, 4.0]).show(ui, |ui| {
                for (k, v) in rows {
                    ui.label(RichText::new(crate::i18n::t(k)).monospace().color(p.accent));
                    ui.label(RichText::new(crate::i18n::t(v)).size(12.5).color(p.fg2));
                    ui.end_row();
                }
            });
        });
    }

    fn macros_card(&mut self, ui: &mut egui::Ui, p: &Palette, c: &mut Config) {
        card(ui, p, "Gõ tắt", |ui| {
            ui.checkbox(&mut c.macros_on, crate::i18n::t("Bật gõ tắt (gõ từ tắt rồi Space hoặc dấu câu)"));
            ui.add_space(6.0);
            let mut remove = None;
            // Both boxes in the same font, so their text sits on one line (the monospace line of
            // the key box sat higher than the text beside it); the key box is wide enough for
            // its hint ("abbreviation").
            let key_w = 110.0;
            let wide = (ui.available_width() - key_w - 110.0).max(140.0);
            for (i, (k, v)) in c.macros.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.add_sized([key_w, 24.0], egui::TextEdit::singleline(k));
                    ui.add_sized([wide, 24.0], egui::TextEdit::singleline(v));
                    if crate::kit::icon_btn(ui, p, "trash", crate::i18n::t("Xoá")).clicked() {
                        remove = Some(i);
                    }
                });
            }
            ui.horizontal(|ui| {
                ui.add_sized([key_w, 24.0], egui::TextEdit::singleline(&mut self.new_key).hint_text(crate::i18n::t("từ tắt")));
                ui.add_sized([wide, 24.0], egui::TextEdit::singleline(&mut self.new_val).hint_text(crate::i18n::t("thay bằng")));
                if ui.button(crate::i18n::t("+ Thêm")).clicked() && !self.new_key.trim().is_empty() {
                    c.macros.push((self.new_key.trim().to_string(), self.new_val.clone()));
                    self.new_key.clear();
                    self.new_val.clear();
                }
            });
            if let Some(i) = remove {
                c.macros.remove(i);
            }
        });
    }

    fn convert_card(&mut self, ui: &mut egui::Ui, p: &Palette) {
        card(ui, p, "Chuyển đổi văn bản", |ui| {
            ui.add(egui::TextEdit::multiline(&mut self.conv).desired_rows(4).desired_width(f32::INFINITY));
            ui.add_space(6.0);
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
