//! Security and backup.
//!
//! * Lock: the window can be locked (on start, after some idle minutes, or on demand) and is
//!   unlocked with Windows Hello (face, fingerprint or PIN), asked through the system dialog.
//!   While locked nothing of the tools is drawn and their native child windows (Calendar's
//!   WebView2, docked Arke) are hidden. Idle time runs on a clock that keeps counting through
//!   sleep and ignores wall-clock changes. A lock still on when the app closes is on again at the
//!   next start, and stays on even when Windows Hello is missing then (Remote Desktop, a policy):
//!   the lock screen says why and offers to close the app; there is no password fallback, so no
//!   password ever passes through this process. A lock asked for while Windows Hello is known to
//!   be missing is refused with a note (and Windows Hello is checked again, at most once a
//!   minute, so a later request follows it); one asked for before the check finished is taken at once
//!   and let go only if the check then finds Windows Hello missing. Nothing waits for the check.
//! * Backup: the app's settings are copied into the user's OneDrive folder
//!   (`OneDrive\DevSuite Backup\<computer>\<date>`), where OneDrive syncs them to other PCs; the
//!   20 newest of each computer are kept. Secrets never go along: DB connections lose their
//!   passwords, Linux hosts their DPAPI-encrypted secrets (bound to this PC, useless elsewhere),
//!   and the commands run on servers, recorded by themselves, stay out, and so do unsaved texts
//!   (Code's drafts, commit messages). A restore, and undoing one, leaves this PC's lock settings
//!   and those texts alone (`own_fields`). Another folder can be chosen instead of OneDrive.
//!   A backup counts only once its manifest is written, last and atomically. A restore is checked
//!   before anything is touched and compared with this PC part by part (each part can be left
//!   out, a damaged one always is), applied on the next start, keeps the current files in
//!   `before-restore` (10 kept) and swaps each file in atomically; Linux hosts, DB connections and
//!   what is kept per connection are only added when this PC lacks them. A record next to the
//!   kept files lets the last restore be undone (and the undo undone) from the backup list.

use crate::i18n::{t, tf};
use crate::kit;
use crate::theme::Palette;
use eframe::egui::{self, RichText};
use serde_json::{json, Value};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::time::{Duration, Instant};

// ---------- Windows Hello ----------

/// 0 not checked, 1 available, 2 not available, 3 checking.
static HELLO: AtomicU8 = AtomicU8::new(0);

/// Checks in the background whether Windows Hello is set up (once).
pub fn probe_hello() {
    if HELLO.compare_exchange(0, 3, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
        std::thread::spawn(|| HELLO.store(if os::available() { 1 } else { 2 }, Ordering::SeqCst));
    }
}

/// When the last re-check of a missing Windows Hello started, on the `now_ms` clock (0: never).
static RECHECKED: AtomicU64 = AtomicU64::new(0);
/// Re-checks of a missing Windows Hello run at most this often.
const RECHECK_MS: u64 = 60_000;

/// A missing Windows Hello may be checked again now (`last`: the previous re-check, 0 for none).
fn recheck_due(now: u64, last: u64) -> bool {
    last == 0 || now.saturating_sub(last) >= RECHECK_MS
}

/// A lock was refused because Windows Hello was missing: checks again in the background (at most
/// once a minute), so a lock asked for once it works (Remote Desktop closed, set up meanwhile) is
/// taken without restarting the app. Only from a request of the user: the idle timer would turn
/// each re-check into a provisional lock that lets go again.
fn recheck_hello() {
    let now = os::now_ms().max(1);
    let last = RECHECKED.load(Ordering::SeqCst);
    if !recheck_due(now, last) || RECHECKED.compare_exchange(last, now, Ordering::SeqCst, Ordering::SeqCst).is_err() {
        return;
    }
    if HELLO.compare_exchange(2, 3, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
        std::thread::spawn(|| HELLO.store(if os::available() { 1 } else { 2 }, Ordering::SeqCst));
    }
}

/// Whether Windows Hello can verify the user: None while still checking.
pub fn hello_state() -> Option<bool> {
    match HELLO.load(Ordering::SeqCst) {
        1 => Some(true),
        2 => Some(false),
        _ => None,
    }
}

/// What a request to lock does, given what is known of Windows Hello.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Engage {
    /// Lock, and stay locked whatever the check says (lock at start, or a lock left on).
    Strict,
    /// Lock now; let go again (with a note) if Windows Hello turns out to be missing.
    Provisional,
    /// Windows Hello is known to be missing: locking would shut the user out.
    Refuse,
}

/// A lock asked for by the user or the idle timer (never waits for the Windows Hello check).
fn on_request(hello: Option<bool>) -> Engage {
    match hello {
        Some(true) => Engage::Strict,
        None => Engage::Provisional,
        Some(false) => Engage::Refuse,
    }
}

/// How a Windows Hello check ended.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Verdict {
    Verified,
    Canceled,
    /// Not set up, turned off by policy, or no device (Remote Desktop).
    Unavailable,
    Busy,
    TooManyTries,
    Failed,
}

fn verdict_text(v: Verdict) -> &'static str {
    match v {
        Verdict::Verified => "",
        Verdict::Canceled => t("Đã huỷ xác minh. Bấm nút để thử lại."),
        Verdict::Unavailable => t("Windows Hello không dùng được lúc này: chưa thiết lập, bị chính sách tắt hoặc thiếu thiết bị."),
        Verdict::Busy => t("Windows Hello đang bận. Thử lại sau giây lát."),
        Verdict::TooManyTries => t("Sai quá nhiều lần. Đợi một lúc rồi thử lại."),
        Verdict::Failed => t("Chưa xác minh được, thử lại."),
    }
}

#[cfg(windows)]
mod os {
    use super::Verdict;
    use windows::Security::Credentials::UI::{UserConsentVerificationResult as R, UserConsentVerifier, UserConsentVerifierAvailability};
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
    use windows::Win32::System::WinRT::IUserConsentVerifierInterop;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetActiveWindow, GetLastInputInfo, LASTINPUTINFO};
    use windows::Win32::UI::WindowsAndMessaging::{EnumChildWindows, EnumThreadWindows, GetAncestor, GetForegroundWindow, GetWindow, GetWindowThreadProcessId, IsWindow, IsWindowVisible, ShowWindow, GA_PARENT, GW_OWNER, SW_HIDE, SW_SHOWNA};
    use windows_core::{BOOL, HSTRING};
    use windows_future::IAsyncOperation;

    fn com() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
    }

    pub fn available() -> bool {
        com();
        UserConsentVerifier::CheckAvailabilityAsync().and_then(|op| op.join()).is_ok_and(|a| a == UserConsentVerifierAvailability::Available)
    }

    /// Shows the Windows Hello dialog over `hwnd`. Only `Verified` unlocks.
    pub fn verify(hwnd: isize, message: &str) -> Result<Verdict, String> {
        com();
        let f = windows_core::factory::<UserConsentVerifier, IUserConsentVerifierInterop>().map_err(|e| e.to_string())?;
        let op: IAsyncOperation<R> = unsafe { f.RequestVerificationForWindowAsync(HWND(hwnd as *mut _), &HSTRING::from(message)) }.map_err(|e| e.to_string())?;
        let r = op.join().map_err(|e| e.to_string())?;
        Ok(if r == R::Verified {
            Verdict::Verified
        } else if r == R::Canceled {
            Verdict::Canceled
        } else if r == R::DeviceBusy {
            Verdict::Busy
        } else if r == R::RetriesExhausted {
            Verdict::TooManyTries
        } else if r == R::DeviceNotPresent || r == R::NotConfiguredForUser || r == R::DisabledByPolicy {
            Verdict::Unavailable
        } else {
            Verdict::Failed
        })
    }

    /// Milliseconds since Windows started (GetTickCount64): counts sleep and hibernation, and
    /// changing the wall clock does not move it.
    pub fn now_ms() -> u64 {
        windows_core::link!("kernel32.dll" "system" fn GetTickCount64() -> u64);
        unsafe { GetTickCount64() }
    }

    /// When the user last gave input to Windows (keys, mouse, pen, touch), on the `now_ms` clock,
    /// if this app owns the foreground window: covers input egui never sees (docked Arke, IME).
    pub fn input_in_front(now: u64) -> Option<u64> {
        unsafe {
            let fg = GetForegroundWindow();
            if fg.0.is_null() {
                return None;
            }
            let mut pid = 0u32;
            let _ = GetWindowThreadProcessId(fg, Some(&mut pid as *mut u32));
            if pid != GetCurrentProcessId() {
                return None;
            }
            let mut li = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
            GetLastInputInfo(&mut li).as_bool().then(|| super::input_at(now, li.dwTime))
        }
    }

    /// This app's window: the active window of the UI thread, else its visible unowned top-level
    /// window (never a window found by title, which could be another program's). UI thread only.
    pub fn window() -> isize {
        unsafe {
            let w = GetActiveWindow();
            if !w.0.is_null() {
                return w.0 as isize;
            }
            let mut found = 0isize;
            let _ = EnumThreadWindows(GetCurrentThreadId(), Some(top_cb), LPARAM(&mut found as *mut isize as isize));
            found
        }
    }

    unsafe extern "system" fn top_cb(h: HWND, lp: LPARAM) -> BOOL {
        if IsWindowVisible(h).as_bool() && GetWindow(h, GW_OWNER).is_err() {
            *(lp.0 as *mut isize) = h.0 as isize;
            return BOOL(0);
        }
        BOOL(1)
    }

    struct Kids {
        parent: isize,
        out: Vec<isize>,
    }

    unsafe extern "system" fn kid_cb(h: HWND, lp: LPARAM) -> BOOL {
        let k = &mut *(lp.0 as *mut Kids);
        if GetAncestor(h, GA_PARENT).0 as isize == k.parent && IsWindowVisible(h).as_bool() {
            k.out.push(h.0 as isize);
        }
        BOOL(1)
    }

    /// Hides the visible native child windows of this app's window: they sit above everything
    /// egui draws, so the lock screen would not cover them. Returns the ones hidden.
    pub fn hide_children() -> Vec<isize> {
        let parent = window();
        if parent == 0 {
            return vec![];
        }
        let mut k = Kids { parent, out: vec![] };
        unsafe {
            let _ = EnumChildWindows(Some(HWND(parent as *mut _)), Some(kid_cb), LPARAM(&mut k as *mut Kids as isize));
            for h in &k.out {
                let _ = ShowWindow(HWND(*h as *mut _), SW_HIDE);
            }
        }
        k.out
    }

    /// Shows again the windows `hide_children` hid.
    pub fn show_children(list: &[isize]) {
        let parent = window();
        for h in list {
            let w = HWND(*h as *mut _);
            unsafe {
                // Only windows still docked here: a closed one's handle may name another window by now.
                if IsWindow(Some(w)).as_bool() && GetAncestor(w, GA_PARENT).0 as isize == parent {
                    let _ = ShowWindow(w, SW_SHOWNA);
                }
            }
        }
    }
}

#[cfg(not(windows))]
mod os {
    use super::Verdict;
    pub fn available() -> bool {
        false
    }
    pub fn verify(_: isize, _: &str) -> Result<Verdict, String> {
        Err("Windows Hello is only on Windows".into())
    }
    pub fn now_ms() -> u64 {
        static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64
    }
    pub fn input_in_front(_: u64) -> Option<u64> {
        None
    }
    pub fn window() -> isize {
        0
    }
    pub fn hide_children() -> Vec<isize> {
        vec![]
    }
    pub fn show_children(_: &[isize]) {}
}

/// `GetLastInputInfo`'s 32-bit tick (it wraps every 49.7 days) on the 64-bit `now_ms` clock.
#[cfg_attr(not(windows), allow(dead_code))]
fn input_at(now: u64, tick: u32) -> u64 {
    let age = (now as u32).wrapping_sub(tick);
    // A tick a little ahead of `now` (input between the two reads) wraps to a huge age: it is now.
    if age > u32::MAX / 2 {
        now
    } else {
        now.saturating_sub(age as u64)
    }
}

/// Idle long enough to lock: `min` minutes (0: never) since `last`, both on the `now_ms` clock.
fn idle_due(now: u64, last: u64, min: u32) -> bool {
    min > 0 && now.saturating_sub(last) >= min as u64 * 60_000
}

/// Input from the user this frame: keys, text, IME, pointer, wheel, touch. A focus change alone
/// (another window closing) is not.
fn user_input(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.pointer.is_moving() || i.events.iter().any(|e| !matches!(e, egui::Event::WindowFocused(_))))
}

/// Present while the app is locked, so closing and reopening the app is no way around the lock.
fn lock_flag() -> PathBuf {
    data_dir().join("native-lock.flag")
}

fn set_flag(on: bool) {
    // Test runs (screenshots) leave the user's flag alone.
    if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() || std::env::var_os("DEVSUITE_NATIVE_LOCK").is_some() {
        return;
    }
    // Best effort: without the flag a restart only skips the lock, as it always did.
    let _ = if on { std::fs::create_dir_all(data_dir()).and_then(|_| std::fs::write(lock_flag(), b"")) } else { std::fs::remove_file(lock_flag()) };
}

fn no_hello() -> String {
    t("Không khoá được DevSuite: Windows Hello chưa được thiết lập trên máy này.").to_string()
}

/// Whether the lock screen prompts by itself now: once, after a moment, with the focus, and only
/// when Windows Hello is known to work (a missing one would just fail at once).
fn auto_ask(asked: bool, no_prompt: bool, focused: bool, hello: Option<bool>) -> bool {
    !asked && !no_prompt && focused && hello == Some(true)
}

/// How long after locking the screen keeps looking for native windows to hide: a dock request
/// sent just before the lock (Arke waits up to ~20 s for its window) may still show one.
const LOCK_WATCH: Duration = Duration::from_secs(30);

/// When the lock screen needs its next frame without any input, `since` after it showed: soon
/// while the Windows Hello check runs (its background answer does not wake the window), once a
/// second during `LOCK_WATCH`, then never: nothing on the screen changes by itself (the time shown
/// is when it locked, and the Windows Hello prompt wakes it when it answers).
fn locked_wait(hello: Option<bool>, since: Duration) -> Option<Duration> {
    if hello.is_none() {
        Some(Duration::from_millis(250))
    } else if since < LOCK_WATCH {
        Some(Duration::from_secs(1))
    } else {
        None
    }
}

/// When the app was locked, as shown: the time, with the date once it is another day (a PC left
/// locked over a weekend).
fn locked_at(at: chrono::NaiveDateTime, now: chrono::NaiveDateTime) -> String {
    at.format(if at.date() == now.date() { "%H:%M" } else { "%H:%M %d/%m/%Y" }).to_string()
}

/// The lock screen and its timers.
pub struct Lock {
    pub locked: bool,
    /// When the lock screen appeared: the automatic prompt waits a moment.
    since: Instant,
    /// Wall-clock time of locking, shown on the screen.
    at: chrono::NaiveDateTime,
    rx: Option<Receiver<Result<Verdict, String>>>,
    err: Option<String>,
    /// Last input from the user, on the `now_ms` clock (sleep counts as idle).
    last_input: u64,
    asked: bool,
    /// Test switch: no automatic Windows Hello prompt.
    no_prompt: bool,
    /// Test switch: the state drawn (DEVSUITE_NATIVE_LOCK=nohello|busy|error), else empty.
    demo: String,
    /// For a toast on the next frame (`lock` has no context).
    notice: Option<String>,
    /// The idle lock found no Windows Hello: said once per run.
    idle_warned: bool,
    /// Native child windows hidden while locked.
    hidden: Vec<isize>,
    /// Locked before the Windows Hello check finished, on request: let go if it is missing.
    provisional: bool,
}

impl Lock {
    pub fn new(locked: bool) -> Self {
        // Nothing waits for it: the lock screen shows at once and follows the answer.
        probe_hello();
        // Test switch, see `demo`.
        let demo = std::env::var("DEVSUITE_NATIVE_LOCK").unwrap_or_default();
        let test = std::env::var_os("DEVSUITE_NATIVE_LOCK").is_some();
        let was = !test && std::env::var_os("DEVSUITE_NATIVE_SHOT").is_none() && lock_flag().is_file();
        let mut s = Self { locked: false, since: Instant::now(), at: chrono::Local::now().naive_local(), rx: None, err: None, last_input: os::now_ms(), asked: false, no_prompt: test, demo, notice: None, idle_warned: false, hidden: vec![], provisional: false };
        if test {
            s.locked = true;
            if s.demo == "error" {
                s.err = Some(verdict_text(Verdict::Canceled).into());
            }
        } else if locked || was {
            // Strict: also without Windows Hello (Remote Desktop, a policy). Opening unlocked
            // there would make closing and restarting the app a way around the lock.
            s.engage(Engage::Strict);
        }
        s
    }

    /// Locks now, never waiting for the Windows Hello check.
    pub fn lock(&mut self) {
        if self.locked {
            return;
        }
        let how = on_request(hello_state());
        self.engage(how);
        if how == Engage::Refuse {
            // Refused with a note now; the next try follows what Windows Hello is by then.
            recheck_hello();
        }
    }

    fn engage(&mut self, how: Engage) {
        if how == Engage::Refuse {
            self.notice = Some(no_hello());
            return;
        }
        self.provisional = how == Engage::Provisional;
        self.locked = true;
        self.since = Instant::now();
        self.at = chrono::Local::now().naive_local();
        self.asked = false;
        self.err = None;
        set_flag(true);
        self.hidden.extend(os::hide_children());
    }

    fn unlock(&mut self) {
        self.locked = false;
        self.provisional = false;
        self.err = None;
        self.asked = false;
        self.last_input = os::now_ms();
        set_flag(false);
        os::show_children(&std::mem::take(&mut self.hidden));
    }

    fn ask(&mut self, ctx: &egui::Context) {
        if self.rx.is_some() {
            return;
        }
        let hwnd = os::window();
        let (tx, rx) = channel();
        self.rx = Some(rx);
        self.asked = true;
        self.err = None;
        let msg = t("Mở khoá DevSuite").to_string();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(os::verify(hwnd, &msg));
            ctx.request_repaint();
        });
    }

    /// Runs every frame. Returns true while locked: the caller then draws nothing else.
    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette, idle_min: u32) -> bool {
        let ctx = ui.ctx().clone();
        let now = os::now_ms();
        // Checked before this frame's input counts: the input that wakes a sleeping or minimised
        // window would otherwise reset the timer before it was ever looked at.
        if !self.locked && idle_due(now, self.last_input, idle_min) {
            match on_request(hello_state()) {
                Engage::Refuse => {
                    if !self.idle_warned {
                        self.idle_warned = true;
                        self.notice = Some(no_hello());
                    }
                }
                how => self.engage(how),
            }
        }
        // A lock taken while the check ran: kept once Windows Hello answers, let go if it is missing.
        if self.locked && self.provisional {
            match hello_state() {
                Some(true) => self.provisional = false,
                Some(false) if self.rx.is_none() => {
                    self.unlock();
                    self.notice = Some(no_hello());
                }
                _ => {}
            }
        }
        if user_input(&ctx) {
            self.last_input = now;
        }
        if let Some(at) = os::input_in_front(now) {
            self.last_input = self.last_input.max(at);
        }
        if let Some(n) = self.notice.take() {
            kit::toast(&ctx, kit::Kind::Error, n);
        }
        if !self.locked {
            if idle_min > 0 {
                let left = (idle_min as u64 * 60_000).saturating_sub(now.saturating_sub(self.last_input));
                // Due but not locked means no Windows Hello: no need to look often.
                let wait = if left == 0 { 20_000 } else { left.clamp(500, 20_000) };
                ctx.request_repaint_after(Duration::from_millis(wait));
            }
            return false;
        }
        // Again every frame: Arke docks on its own thread and may show up after the lock.
        self.hidden.extend(os::hide_children());
        // Input, focus changes and the Windows Hello answer wake the screen by themselves.
        if let Some(wait) = locked_wait(hello_state(), self.since.elapsed()) {
            ctx.request_repaint_after(wait);
        }
        match self.rx.as_ref().map(|r| r.try_recv()) {
            Some(Ok(Ok(Verdict::Verified))) => {
                self.rx = None;
                HELLO.store(1, Ordering::SeqCst);
                self.unlock();
                return false;
            }
            Some(Ok(r)) => {
                self.rx = None;
                self.err = Some(match r {
                    Ok(v) => {
                        if v == Verdict::Unavailable {
                            HELLO.store(2, Ordering::SeqCst);
                        }
                        verdict_text(v).to_string()
                    }
                    Err(e) => tf(format!("Không mở được Windows Hello: {e}")),
                });
            }
            Some(Err(TryRecvError::Disconnected)) => {
                self.rx = None;
                self.err = Some(t("Windows Hello không trả lời. Thử lại.").into());
            }
            _ => {}
        }
        // Ask once by itself, a moment after the screen shows, when the window has the focus.
        if auto_ask(self.asked, self.no_prompt, ctx.input(|i| i.focused), hello_state()) {
            let wait = Duration::from_millis(500).saturating_sub(self.since.elapsed());
            if wait.is_zero() {
                self.ask(&ctx);
            } else {
                ctx.request_repaint_after(wait);
            }
        }
        let avail = if self.demo == "nohello" { Some(false) } else { hello_state() };
        let busy = self.rx.is_some() || self.demo == "busy";
        // Enter on another button presses that one: it must not also ask for Windows Hello.
        let mut on_other = false;
        let mut go = false;
        let mut quit = false;
        egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg)).show(ui, |ui| {
            // Worked out outside the scroll area, whose own height is the content's. It scrolls
            // when a short window cannot hold the error and the no-Windows-Hello help: the
            // "close DevSuite" button must never fall off the bottom.
            // The help shown without Windows Hello makes the content taller: it starts higher, so a
            // small window holds all of it.
            let content = if avail == Some(false) { 394.0 } else { 340.0 } + if self.err.is_some() { 60.0 } else { 0.0 };
            let top = ((ui.available_height() - content) * 0.45).max(32.0);
            egui::ScrollArea::vertical().id_salt("lock-screen").auto_shrink([false, false]).show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(top);
                    let (badge, _) = ui.allocate_exact_size(egui::vec2(84.0, 84.0), egui::Sense::hover());
                    let glow = if p.dark { [0.10, 0.16] } else { [0.06, 0.10] };
                    ui.painter().circle_filled(badge.center(), 64.0, p.accent.gamma_multiply(glow[0]));
                    ui.painter().circle_filled(badge.center(), 54.0, p.accent.gamma_multiply(glow[1]));
                    ui.painter().rect_filled(badge, 22.0, kit::accent_bg(p));
                    crate::icons::paint(ui, badge, "lock", 38.0, p.accent);
                    // The glow reaches 22 px under the badge.
                    ui.add_space(38.0);
                    ui.label(RichText::new(t("DevSuite đang khoá")).family(crate::theme::semibold()).size(22.0).color(p.fg));
                    ui.add_space(6.0);
                    ui.label(RichText::new(t("Xác minh bằng Windows Hello (khuôn mặt, vân tay hoặc PIN) để tiếp tục.")).size(13.0).color(p.fg2));
                    ui.add_space(2.0);
                    ui.label(RichText::new(tf(format!("Đã khoá lúc {}", locked_at(self.at, chrono::Local::now().naive_local())))).size(11.5).color(p.fg3));
                    ui.add_space(22.0);
                    if busy {
                        // Not the button faded out: its white text on a pale fill could not be read.
                        let (r, _) = ui.allocate_exact_size(egui::vec2(260.0, 40.0), egui::Sense::hover());
                        ui.painter().rect(r, 8.0, p.bg2, egui::Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
                        ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, t("Đang chờ Windows Hello…"), egui::FontId::proportional(13.0), p.fg2);
                        ui.add_space(10.0);
                        kit::spinner(ui, 16.0, p.accent);
                    } else if ui.add(kit::primary(t("Mở khoá bằng Windows Hello"), p).min_size(egui::vec2(260.0, 40.0))).clicked() {
                        go = true;
                    }
                    if let Some(e) = &self.err {
                        ui.add_space(14.0);
                        error_line(ui, p, e, 400.0);
                    }
                    if avail.is_none() && !busy {
                        ui.add_space(10.0);
                        // Sized to its content: a full-width row put it at the left edge, under
                        // everything else centred.
                        let text = t("Đang kiểm tra Windows Hello…");
                        let tw = ui.fonts_mut(|f| f.layout_no_wrap(text.to_string(), egui::FontId::proportional(12.0), p.fg3).size().x);
                        let w = (12.0 + ui.spacing().item_spacing.x + tw).min(ui.available_width());
                        ui.allocate_ui_with_layout(egui::vec2(w, 18.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            kit::spinner(ui, 12.0, p.fg3);
                            ui.label(RichText::new(text).size(12.0).color(p.fg3));
                        });
                    }
                    if avail == Some(false) {
                        // No other way in on purpose: a password typed here would pass through this
                        // app. The lock stays until Windows Hello works again.
                        ui.add_space(12.0);
                        let w = ui.available_width().min(400.0);
                        ui.allocate_ui(egui::vec2(w, 0.0), |ui| {
                            ui.add(egui::Label::new(RichText::new(t("Windows Hello không dùng được lúc này (chưa thiết lập, bị chính sách tắt, hoặc đang dùng Remote Desktop). DevSuite vẫn khoá: hãy mở khoá ngay trên máy này khi Windows Hello dùng được, hoặc đóng DevSuite.")).size(12.5).color(p.fg2)).wrap());
                        });
                        ui.add_space(8.0);
                        // Side by side: stacked, their two widths looked accidental.
                        kit::centered_row(ui, |ui| {
                            let r = kit::btn(ui, p, "settings", t("Mở cài đặt đăng nhập của Windows"));
                            on_other |= r.has_focus();
                            if r.clicked() {
                                let _ = std::process::Command::new("explorer.exe").arg("ms-settings:signinoptions").spawn();
                            }
                            let r = kit::btn(ui, p, "", t("Đóng DevSuite"));
                            on_other |= r.has_focus();
                            if r.clicked() {
                                quit = true;
                            }
                        });
                    }
                    // Not while Enter does nothing (the prompt is up) or would only fail.
                    if !busy && avail != Some(false) {
                        ui.add_space(14.0);
                        ui.label(RichText::new(t("Nhấn Enter để mở khoá")).size(11.5).color(p.fg3));
                    }
                    ui.add_space(24.0);
                });
            });
        });
        if go || (!busy && !on_other && ctx.input(|i| i.key_pressed(egui::Key::Enter))) {
            self.ask(&ctx);
        }
        if quit {
            // The lock flag stays: the next start is locked again.
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        true
    }
}

/// A red-tinted box for an error, readable on light and dark themes: as wide as its text up to
/// `max`, or the full width when `max` is infinite.
fn error_line(ui: &mut egui::Ui, p: &Palette, text: &str, max: f32) {
    let mut w = ui.available_width().min(max);
    if max.is_finite() {
        // A short text at the left of a wide box looked off on the centred lock screen.
        let tw = ui.fonts_mut(|f| f.layout_no_wrap(text.to_string(), egui::FontId::proportional(12.5), p.fg).size().x);
        w = w.min(24.0 + 16.0 + ui.spacing().item_spacing.x + tw.ceil() + 2.0);
    }
    egui::Frame::new()
        .fill(kit::mix(p.bg, kit::RED, if p.dark { 0.16 } else { 0.08 }))
        .stroke(egui::Stroke::new(1.0, kit::mix(p.border, kit::RED, 0.45)))
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width((w - 24.0).max(0.0));
            ui.horizontal(|ui| {
                crate::icons::show(ui, "alert", 16.0, kit::RED);
                ui.add(egui::Label::new(RichText::new(text).size(12.5).color(p.fg)).wrap());
            });
        });
}

// ---------- Backup ----------

/// Settings files copied as they are, relative to the data folder. Gõ Việt's file is safe here:
/// main.rs applies a pending restore before Gõ Việt reads its settings.
const FILES: [&str; 22] = ["native.json", "native-themes.json", "native-vietkey.json", "native-tb-cheat.json", "native-code.json", "native-git.json", "native-mermaid.json", "native-mermaid-history.json", "native-terminal.json", "native-linux.json", "native-linux-snippets.json", "native-toolbox.json", "native-tb-notes.json", "native-tb-snippets.json", "native-tb-color.json", "native-tb-time.json", "native-tb-encode.json", "native-tb-regex.json", "native-db-saved.json", "native-calendar.json", "native-tb-units.json", "native-tb-timer.json"];
/// JSON objects keyed by DB connection: which connections are production, saved Elasticsearch
/// searches. Merged like the connections themselves, never replaced: a backup without a
/// connection's production mark must not take that mark (and its write guard) off this PC.
const DB_ENV: &str = "native-db-env.json";
const MERGED: [&str; 2] = [DB_ENV, "native-es-searches.json"];
/// In a `before-restore` folder: what that restore did, so it can be undone. Folders from
/// before this file existed cannot be.
const RECORD: &str = "restore-record.json";
/// How long after a restore the list still offers to undo it.
const UNDO_HOURS: i64 = 7 * 24;
/// Linux hosts in the data folder (each host's `secret` is a DPAPI blob of this PC).
const HOSTS: &str = "linux/hosts.json";
/// The same list in a backup, without secrets, under another name: an older DevSuite copies
/// `linux/hosts.json` over its own and would lose its passwords.
const HOSTS_BAK: &str = "linux-hosts.json";
const MANIFEST: &str = "devsuite-backup.json";
/// Terminal settings: its custom profiles' variables (`custom[].env`, "NAME=value" lines) can hold
/// tokens and passwords, so a backup leaves those values out (`scrub_terminal`) and a restore
/// takes them from this PC's file again (`unscrub_terminal`).
const TERMINAL: &str = "native-terminal.json";
/// Fields that belong to one PC: a backup leaves them out where they can hold a secret (`fill`),
/// and a restore keeps this PC's own (`keep_own`). The lock settings, since a PC without Windows
/// Hello could never be unlocked again with another's "lock on start", the backup folder and the
/// window's place; the history of commands run on servers, recorded by itself, passwords typed in a
/// command included; and unsaved texts, which can be a file with passwords (`.env`) and exist
/// nowhere else.
const OWN_PC: [&str; 6] = ["lock_on_start", "lock_idle", "backup_dir", "main_rect", "main_max", "welcome_due"];
const CODE: &str = "native-code.json";
const GIT: &str = "native-git.json";
const OWN_DRAFTS: [&str; 1] = ["drafts"];
const LINUX_CMDS: &str = "native-linux-snippets.json";
const OWN_CMDS: [&str; 1] = ["history"];
/// What a left-out variable's line becomes in a backup: `# NAME=<not backed up>`. A comment, so
/// a profile restored on another PC still starts (without that variable) and its editor shows
/// which variable to type again. Not translated: a restore must recognise it.
const ENV_LEFT_OUT: &str = "<not backed up>";
const STRATA: &str = "strata-connections.json";
/// Backup format written here; older ones are read too.
const VERSION: u64 = 2;
/// Backups kept per computer.
const KEEP: usize = 20;
/// `before-restore` copies kept.
const KEEP_BEFORE: usize = 10;
/// Larger files in a backup are not settings: refused.
const MAX_FILE: u64 = 64 << 20;

fn data_dir() -> PathBuf {
    std::env::var_os("DEVSUITE_NATIVE_DATA_DIR").map(PathBuf::from).unwrap_or_else(devsuite_server::default_data_dir)
}

fn strata_file() -> PathBuf {
    std::env::var_os("DEVSUITE_NATIVE_STRATA_DIR").map(PathBuf::from).unwrap_or_else(|| dirs::config_dir().unwrap_or_default().join("strata")).join("connections.json")
}

const FOLDER: &str = "DevSuite Backup";

/// The folder chosen for backups instead of OneDrive (native.json's `backup_dir`).
static CHOSEN: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

pub fn set_backup_dir(dir: Option<&str>) {
    *CHOSEN.lock().unwrap_or_else(|e| e.into_inner()) = dir.filter(|d| !d.trim().is_empty()).map(PathBuf::from);
}

/// Backups go into a folder of their own in `dir`, unless it is that folder already.
fn folder_in(dir: &Path) -> PathBuf {
    if dir.file_name().is_some_and(|n| n == FOLDER) {
        dir.to_path_buf()
    } else {
        dir.join(FOLDER)
    }
}

fn onedrive_dirs() -> impl Iterator<Item = PathBuf> {
    ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"].into_iter().filter_map(std::env::var_os).filter(|d| !d.is_empty()).map(PathBuf::from)
}

pub fn has_onedrive() -> bool {
    onedrive_dirs().any(|p| p.is_dir())
}

/// OneDrive syncs this folder (and keeps what is deleted from it for a while).
pub fn in_onedrive(dir: &Path) -> bool {
    onedrive_dirs().any(|d| dir.starts_with(d))
}

/// `DevSuite Backup` in the chosen folder, else in OneDrive when that is set up.
pub fn backup_root() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("DEVSUITE_NATIVE_BACKUP_DIR") {
        return Some(PathBuf::from(d));
    }
    let chosen = CHOSEN.lock().unwrap_or_else(|e| e.into_inner()).clone();
    chosen.or_else(|| onedrive_dirs().find(|p| p.is_dir())).map(|d| folder_in(&d))
}

/// This computer's folder name (only safe characters).
fn machine() -> String {
    let m: String = std::env::var("COMPUTERNAME").unwrap_or_default().chars().filter(|c| c.is_alphanumeric() || matches!(c, '-' | '_')).collect();
    if m.is_empty() {
        "PC".into()
    } else {
        m
    }
}

#[derive(Clone)]
pub struct Backup {
    pub dir: PathBuf,
    pub machine: String,
    /// "2026-12-12 09:30".
    pub at: String,
    pub files: usize,
    /// Size on disk.
    pub bytes: u64,
}

/// Field names holding a secret: passwords, passphrases, tokens, keys, DPAPI/AES blobs
/// (`secret`), `has_password`. Paths to key files stay.
fn secret_key(k: &str) -> bool {
    let k: String = k.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
    if k.ends_with("path") || k.ends_with("file") {
        return false;
    }
    k == "pwd" || k == "pass" || ["password", "passwd", "passphrase", "secret", "token", "apikey", "privatekey", "credential"].iter().any(|w| k.contains(w))
}

/// "scheme://user:pass@host/…?password=…" without its password parts, for each URL in the text;
/// None when nothing changes.
fn redact_url(s: &str) -> Option<String> {
    let i = s.find("://")?;
    let all = &s[i + 3..];
    let mut next = next_url(all);
    // "h:1433;user=u;password=p" (JDBC): the pairs run to the end, whatever their values hold.
    let params = params_start(&s[..i], all).filter(|k| next.is_none_or(|n| *k < n));
    if params.is_some() {
        next = None;
    }
    // This URL, without the separator before the next one.
    let rest = all[..params.or(next).unwrap_or(all.len())].trim_end_matches(|c: char| next.is_some() && url_sep(c));
    let mut end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let scheme = &s[scheme_start(&s[..i])..i];
    let web = scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https");
    // Outside the web an '@' is hardly ever part of a path, so the last one before the query ends
    // the password, whatever is in it: "root:2024/abc@h" is no port, "u:p@x/y@h" has one password.
    let last = if web || rest.starts_with('[') { None } else { rest[..query_start(rest)].rfind('@').filter(|at| *at > end) };
    // A password with a raw '/', '?' or '#' in it ("u:p/w@h"): "u:p" is no host (no port after
    // the ':'), so the authority runs on to the '@' after it. Else the password went out whole.
    let raw = || if !rest[..end].contains('@') && userinfo_like(&rest[..end]) { rest[end..].find('@').map(|a| a + end) } else { None };
    if let Some(at) = last.or_else(raw) {
        end = rest[at..].find(['/', '?', '#']).map_or(rest.len(), |e| e + at);
    }
    let auth = &rest[..end];
    let mut out = String::with_capacity(s.len());
    out.push_str(&s[..i + 3]);
    match auth.rfind('@') {
        Some(at) => {
            out.push_str(auth[..at].split(':').next().unwrap_or(""));
            out.push_str(&auth[at..]);
        }
        None => out.push_str(auth),
    }
    out.push_str(&clean_query(&rest[end..]));
    if let Some(k) = params {
        for seg in keep_pairs(&all[k + 1..]).0 {
            out.push(';');
            // A value may be a URL of its own, or be followed by a query.
            out.push_str(&redact_url(seg).unwrap_or_else(|| clean_query(seg)));
        }
    }
    if let Some(n) = next {
        out.push_str(&all[rest.len()..n]);
        out.push_str(&redact_url(&all[n..]).unwrap_or_else(|| all[n..].to_string()));
    }
    (out != s).then_some(out)
}

/// "/path?a=1&password=2#x" without the secret fields of its query. Fields after a ';' count too.
fn clean_query(tail: &str) -> String {
    let Some(q) = tail.find('?') else { return tail.to_string() };
    let after = &tail[q + 1..];
    let (query, frag) = after.split_at(after.find('#').unwrap_or(after.len()));
    let secret = |kv: &str| secret_key(kv.split('=').next().unwrap_or(""));
    let kept: Vec<String> = query.split('&').filter(|kv| !secret(kv)).map(|kv| keep_pairs(kv).0.join(";")).collect();
    let kept = kept.join("&");
    let mark = if kept.is_empty() && !query.is_empty() { "" } else { "?" };
    format!("{}{mark}{kept}{frag}", &tail[..q])
}

/// Where the ";name=value" pairs after a URL's host or path start (at the ';'), `rest` being what
/// follows its "://" and `before` what precedes it. None when it has none, when they are part of
/// its query (`clean_query`), or when the ';' may be in a password with its '@' still to come.
fn params_start(before: &str, rest: &str) -> Option<usize> {
    let k = rest.match_indices(';').map(|(k, _)| k).find(|k| rest[k + 1..].split_once('=').is_some_and(|(n, _)| pair_name(n)))?;
    let head = &rest[..k];
    if head.contains('?') {
        return None;
    }
    let auth = &head[..head.find(['/', '#']).unwrap_or(head.len())];
    if !rest[k..].contains('@') || !auth.contains(':') || auth.starts_with('[') {
        return Some(k);
    }
    let jdbc = before.to_ascii_lowercase().contains("jdbc:");
    let secret = keep_pairs(&rest[k + 1..]).1;
    let open = !auth.contains('@') && userinfo_like(auth);
    (if open { jdbc && secret } else { jdbc || secret }).then_some(k)
}

/// Where the scheme name that ends `s` starts ("a, https" → 3).
fn scheme_start(s: &str) -> usize {
    s.trim_end_matches(|c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')).len()
}

/// What stands between two URLs of a list.
fn url_sep(c: char) -> bool {
    c.is_whitespace() || matches!(c, ',' | ';' | '|' | '"' | '\'')
}

/// Where the next URL of a list starts in `rest` (a URL after its "://"). Not inside what still
/// looks like a password without its '@': a password may hold anything, "://" included.
fn next_url(rest: &str) -> Option<usize> {
    rest.match_indices("://").map(|(j, _)| scheme_start(&rest[..j])).find(|&n| {
        let before = rest[..n].trim_end_matches(url_sep);
        let auth = &before[..before.find(['/', '?', '#']).unwrap_or(before.len())];
        before.len() < n && (auth.contains('@') || !userinfo_like(auth))
    })
}

/// Where the query of a URL starts: at its first "?name=" (a '?' alone may be in a password).
fn query_start(rest: &str) -> usize {
    let named = |q: usize| rest[q + 1..].split_once('=').is_some_and(|(k, _)| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')));
    rest.match_indices('?').map(|(q, _)| q).find(|q| named(*q)).unwrap_or(rest.len())
}

/// "user:pass" rather than "host:port" or an IPv6 "[::1]": something not all digits after a ':'.
fn userinfo_like(a: &str) -> bool {
    !a.starts_with('[') && a.split_once(':').is_some_and(|(_, p)| !p.is_empty() && !p.bytes().all(|c| c.is_ascii_digit()))
}

/// Removes every secret from a tree that leaves this PC (connections, hosts).
fn scrub(v: &mut Value) {
    match v {
        Value::Object(m) => {
            m.retain(|k, _| !secret_key(k));
            m.values_mut().for_each(scrub);
        }
        Value::Array(a) => a.iter_mut().for_each(scrub),
        Value::String(s) => {
            if let Some(r) = redact_url(s) {
                *s = r;
            }
            if let Some(r) = redact_pairs(s) {
                *s = r;
            }
        }
        _ => {}
    }
}

/// "Server=h;User Id=u;Password=p;" (an ADO.NET / ODBC connection string) without its secret
/// pairs; None when nothing changes. A quoted value (`Password="a;b=c"`, `'…'`, ODBC `{…}`) goes
/// whole, see `split_pairs`; pieces after a secret pair that are no "name=" pair go with it too.
/// URLs are left to `redact_url`, and only names made of letters, digits, spaces, '_', '-' and '.'
/// count, so prose and paths stay.
fn redact_pairs(s: &str) -> Option<String> {
    // A URL is left to `redact_url`; a connection string with a URL in one of its values is not
    // a URL ("Url=http://h;Password=p" kept its password).
    if s.find("://").is_some_and(|i| !s[..i].contains(['=', ';'])) || !s.contains('=') {
        return None;
    }
    let (kept, changed) = keep_pairs(s);
    changed.then(|| kept.join(";"))
}

/// The name of a "name=value" pair.
fn pair_name(k: &str) -> bool {
    let k = k.trim();
    !k.is_empty() && k.chars().all(|c| c.is_alphanumeric() || matches!(c, ' ' | '_' | '-' | '.'))
}

/// The pieces of "a=1;password=2;…" to keep, and whether any was left out.
fn keep_pairs(s: &str) -> (Vec<&str>, bool) {
    let mut kept: Vec<&str> = vec![];
    let mut dropping = false;
    let mut changed = false;
    for seg in split_pairs(s) {
        match seg.split_once('=') {
            Some((k, _)) if pair_name(k) && secret_key(k) => {
                dropping = true;
                changed = true;
            }
            Some((k, _)) if pair_name(k) => {
                dropping = false;
                kept.push(seg);
            }
            _ if dropping => {}
            _ => kept.push(seg),
        }
    }
    (kept, changed)
}

/// A connection string cut at its ';' separators, never inside a quoted value: one that starts
/// (after the pair's first '=' and any spaces) with `"` or `'`, where a doubled quote stands for
/// one, or with ODBC's `{`, where `}}` stands for '}'. An unclosed quote runs to the end, so a
/// broken string loses everything after a secret name rather than leaking part of it.
fn split_pairs(s: &str) -> Vec<&str> {
    let b = s.as_bytes();
    let mut out = vec![];
    let (mut start, mut i) = (0, 0);
    let mut seen_eq = false;
    let mut at_value = false;
    while i < b.len() {
        let c = b[i];
        if at_value && c == b' ' {
            i += 1;
            continue;
        }
        if at_value && matches!(c, b'"' | b'\'' | b'{') {
            let close = if c == b'{' { b'}' } else { c };
            i += 1;
            while i < b.len() {
                if b[i] == close {
                    if b.get(i + 1) == Some(&close) {
                        i += 2;
                        continue;
                    }
                    break;
                }
                i += 1;
            }
            // Past the closing quote (or the end).
            i += 1;
            at_value = false;
            continue;
        }
        at_value = false;
        if c == b'=' && !seen_eq {
            seen_eq = true;
            at_value = true;
        } else if c == b';' {
            // ASCII bytes only, so `i` is always a char boundary.
            out.push(&s[start..i]);
            start = i + 1;
            seen_eq = false;
        }
        i += 1;
    }
    out.push(&s[start.min(s.len())..]);
    out
}

/// A profile's variables ("NAME=value" lines) with the value of each one that looks secret (by
/// name, or a URL with a password in it; `tb_env::is_secret_var`) replaced by a marker line.
/// Comments, blank lines and the other variables stay as they are.
///
/// Why not encrypt them (DPAPI, as the Linux hosts' secrets are)? A DPAPI blob only opens on this
/// PC for this user, so a backup restored elsewhere could not use it either, and it would still
/// put the secret in the cloud. Leaving the values out keeps them off OneDrive entirely; a restore
/// on this PC puts this PC's values back.
fn scrub_env_text(text: &str) -> String {
    let mut out: Vec<String> = vec![];
    for line in text.lines() {
        let l = line.trim();
        match l.split_once('=') {
            Some((k, v)) if !l.starts_with('#') && crate::tb_env::is_secret_var(k.trim(), v) => out.push(format!("# {}={ENV_LEFT_OUT}", k.trim())),
            _ => out.push(line.to_string()),
        }
    }
    out.join("\n")
}

/// The variable a marker line of `scrub_env_text` stands for.
fn left_out_name(line: &str) -> Option<&str> {
    let rest = line.trim().strip_prefix('#')?.trim_start();
    let name = rest.strip_suffix(ENV_LEFT_OUT)?.strip_suffix('=')?;
    (!name.is_empty() && !name.contains(char::is_whitespace)).then_some(name)
}

/// `text` (a backup's variables) with each marker line replaced by that variable's line in
/// `local` (this PC's same profile), when it has one. Returns the text and how many came back.
fn unscrub_env_text(text: &str, local: &str) -> (String, usize) {
    let mut n = 0;
    let lines: Vec<String> = text
        .lines()
        .map(|line| {
            let Some(name) = left_out_name(line) else { return line.to_string() };
            let mine = local.lines().find(|l| {
                let l = l.trim();
                !l.starts_with('#') && l.split_once('=').is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case(name))
            });
            match mine {
                Some(l) => {
                    n += 1;
                    l.to_string()
                }
                None => line.to_string(),
            }
        })
        .collect();
    (lines.join("\n"), n)
}

/// The Terminal settings as they go into a backup: secret variable values left out.
fn scrub_terminal(v: &mut Value) {
    if let Some(list) = v.get_mut("custom").and_then(Value::as_array_mut) {
        for prof in list {
            if let Some(env) = prof.get_mut("env") {
                if let Some(text) = env.as_str() {
                    *env = Value::String(scrub_env_text(text));
                }
            }
        }
    }
}

/// A backup's Terminal settings with the values it left out taken from `ours` (this PC's file),
/// profile by profile (same `key`). True when the backup had any left out.
fn unscrub_terminal(theirs: &mut Value, ours: Option<&Value>) -> bool {
    let mut marked = false;
    let Some(list) = theirs.get_mut("custom").and_then(Value::as_array_mut) else { return false };
    for prof in list {
        let key = prof.get("key").cloned();
        let Some(text) = prof.get("env").and_then(Value::as_str).map(str::to_string) else { continue };
        if !text.lines().any(|l| left_out_name(l).is_some()) {
            continue;
        }
        marked = true;
        let local = ours.and_then(|o| o.get("custom")).and_then(Value::as_array).and_then(|a| a.iter().find(|c| key.is_some() && c.get("key") == key.as_ref())).and_then(|c| c.get("env")).and_then(Value::as_str);
        if let Some(local) = local {
            prof["env"] = Value::String(unscrub_env_text(&text, local).0);
        }
    }
    marked
}

/// Puts this PC's own `keys` (from `ours`) into a backup's file; those it does not have go.
fn keep_own(theirs: &mut Value, ours: Option<&Value>, keys: &[&str]) {
    let Some(o) = theirs.as_object_mut() else { return };
    for k in keys {
        match ours.and_then(|v| v.get(*k)) {
            Some(v) => o.insert(k.to_string(), v.clone()),
            None => o.remove(*k),
        };
    }
}

/// The fields of settings file `f` that belong to this PC.
fn own_fields(f: &str) -> &'static [&'static str] {
    match f {
        "native.json" => &OWN_PC,
        LINUX_CMDS => &OWN_CMDS,
        CODE | GIT => &OWN_DRAFTS,
        _ => &[],
    }
}

/// Puts this PC's own fields into another version of settings file `f`; true when that changed it.
fn keep_fields(f: &str, theirs: &mut Value, ours: Option<&Value>) -> bool {
    let before = theirs.clone();
    keep_own(theirs, ours, own_fields(f));
    // Code opens the draft of a file only when that file is among its tabs.
    if f == CODE && ours.is_some_and(|o| o.get("tabs").is_some()) {
        keep_own(theirs, ours, &["tabs"]);
    }
    *theirs != before
}

/// Of settings file `f` only what belongs to this PC, when that holds anything: it stays when
/// undoing a restore takes away a file this PC did not have before.
fn own_part(f: &str, ours: Option<&Value>) -> Option<Value> {
    let o = ours?.as_object()?;
    let empty = |v: &Value| match v {
        Value::Null => true,
        Value::Bool(b) => !b,
        Value::Number(n) => n.as_f64() == Some(0.0),
        Value::String(s) => s.is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(m) => m.is_empty(),
    };
    let mut out: serde_json::Map<String, Value> = own_fields(f).iter().filter_map(|k| Some((k.to_string(), o.get(*k).filter(|v| !empty(v))?.clone()))).collect();
    if out.is_empty() {
        return None;
    }
    if let Some(tabs) = o.get("tabs").filter(|_| f == CODE) {
        out.insert("tabs".into(), tabs.clone());
    }
    Some(Value::Object(out))
}

/// What a file of a backup is called on screen.
fn label(name: &str) -> &'static str {
    match name {
        "native.json" => t("Cài đặt chung"),
        "native-themes.json" => t("Theme tự tạo"),
        "native-vietkey.json" => t("Gõ Việt"),
        "native-tb-cheat.json" => t("Tra cứu nhanh"),
        "native-code.json" => "Code",
        "native-git.json" => "Git",
        "native-mermaid.json" => "Mermaid",
        "native-mermaid-history.json" => t("Lịch sử Mermaid"),
        TERMINAL => "Terminal",
        "native-linux.json" => "Linux",
        "native-linux-snippets.json" => t("Lệnh Linux đã lưu"),
        "native-toolbox.json" => t("Tiện ích"),
        "native-tb-notes.json" => t("Ghi chú"),
        "native-tb-snippets.json" => t("Đoạn mã"),
        "native-tb-color.json" => t("Màu sắc"),
        "native-tb-time.json" => t("Thời gian & Tạo mã"),
        "native-tb-encode.json" => t("Mã hoá & Hash"),
        "native-tb-regex.json" => t("Kiểm tra Regex"),
        "native-db-saved.json" => t("Truy vấn DB đã lưu"),
        "native-calendar.json" => t("Lịch"),
        "native-tb-units.json" => t("Đổi đơn vị"),
        "native-tb-timer.json" => t("Hẹn giờ"),
        DB_ENV => t("Môi trường kết nối DB"),
        "native-es-searches.json" => t("Tìm kiếm Elasticsearch"),
        HOSTS => t("Máy Linux"),
        STRATA => t("Kết nối DB"),
        _ => t("Khác"),
    }
}

/// An I/O error for the user: a full disk is said plainly, the rest is Windows' own text.
fn why(e: &std::io::Error) -> String {
    // ERROR_HANDLE_DISK_FULL, ERROR_DISK_FULL.
    match e.raw_os_error() {
        Some(39 | 112) if cfg!(windows) => t("ổ đĩa đã đầy").to_string(),
        _ => e.to_string(),
    }
}

fn pretty(v: &Value) -> Vec<u8> {
    serde_json::to_vec_pretty(v).unwrap_or_default()
}

/// A backup or before-restore folder name: "2026-12-12_093000", maybe with "-2" after it.
fn is_stamp(name: &str) -> bool {
    let b = name.as_bytes();
    let pat = b"dddd-dd-dd_dddddd";
    if b.len() < pat.len() || !b.iter().zip(pat).all(|(c, p)| if *p == b'd' { c.is_ascii_digit() } else { c == p }) {
        return false;
    }
    let tail = &name[pat.len()..];
    tail.is_empty() || tail.strip_prefix('-').is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
}

/// The "%Y-%m-%d %H:%M" of a stamp name (see `is_stamp`).
fn stamp_at(name: &str) -> String {
    format!("{} {}:{}", &name[..10], &name[11..13], &name[13..15])
}

/// The names beyond the `keep` newest (stamps sort by time).
fn beyond_keep(mut names: Vec<String>, keep: usize) -> Vec<String> {
    names.sort_by(|a, b| b.cmp(a));
    let k = keep.min(names.len());
    names.split_off(k)
}

/// Deletes the oldest stamp-named folders of `dir` beyond `keep` (backups count only with their
/// manifest), never `spare` (a backup waiting to be restored).
fn prune(dir: &Path, keep: usize, backups: bool, spare: Option<&Path>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let names: Vec<String> = rd.flatten().filter(|e| e.path().is_dir()).filter_map(|e| e.file_name().to_str().map(String::from)).filter(|n| is_stamp(n) && (!backups || dir.join(n).join(MANIFEST).is_file())).collect();
    for n in beyond_keep(names, keep) {
        let p = dir.join(&n);
        if spare.is_some_and(|s| s == p) {
            continue;
        }
        // Left for the next run on error: a busy folder is not worth failing a backup.
        let _ = std::fs::remove_dir_all(&p);
    }
}

/// Removes folders of a backup that never got its manifest (the app stopped half-way), once
/// they are an hour old (younger ones may still be written by another DevSuite).
fn cleanup_partial(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let old = e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|m| m.elapsed().ok()).is_some_and(|a| a > Duration::from_secs(3600));
        if old && p.is_dir() && e.file_name().to_str().is_some_and(is_stamp) && !p.join(MANIFEST).exists() {
            let _ = std::fs::remove_dir_all(&p);
        }
    }
}

/// Creates `parent/name`, or `name-2`, `name-3`… when it exists (two backups in one second).
fn new_dir(parent: &Path, name: &str) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(parent)?;
    let mut n = 1;
    loop {
        let p = if n == 1 { parent.join(name) } else { parent.join(format!("{name}-{n}")) };
        match std::fs::create_dir(&p) {
            Ok(()) => return Ok(p),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && n < 100 => n += 1,
            Err(e) => return Err(e),
        }
    }
}

fn tmp_of(p: &Path) -> PathBuf {
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    p.with_file_name(format!(".{name}.{}.tmp", std::process::id()))
}

/// Writes `bytes` to a temporary file next to `to` (flushed to disk); the caller renames it.
fn write_tmp(to: &Path, bytes: &[u8]) -> std::io::Result<PathBuf> {
    if let Some(d) = to.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = tmp_of(to);
    let r = std::fs::File::create(&tmp).and_then(|mut f| {
        f.write_all(bytes)?;
        f.sync_all()
    });
    match r {
        Ok(()) => Ok(tmp),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// Temporary file then rename: a crash or a full disk never leaves a half-written file.
fn write_atomic(to: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = write_tmp(to, bytes)?;
    crate::theme::replace_file(&tmp, to).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e
    })
}

fn dir_size(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| match e.metadata() {
                    Ok(m) if m.is_dir() => dir_size(&e.path()),
                    Ok(m) => m.len(),
                    Err(_) => 0,
                })
                .sum()
        })
        .unwrap_or(0)
}

/// "512 B", "12.3 KB", "1.2 MB".
fn fmt_size(b: u64) -> String {
    if b < 1024 {
        format!("{b} B")
    } else if b < 1024 * 1024 {
        format!("{:.1} KB", b as f64 / 1024.0)
    } else {
        format!("{:.1} MB", b as f64 / (1024.0 * 1024.0))
    }
}

/// Copies the settings into a new dated folder under `root`. Returns that folder.
pub fn make(root: &Path) -> Result<PathBuf, String> {
    let now = chrono::Local::now();
    let spare = pending_target();
    make_in(root, &data_dir(), &strata_file(), &machine(), &now.format("%Y-%m-%d_%H%M%S").to_string(), &now.format("%Y-%m-%d %H:%M").to_string(), spare.as_deref())
}

fn make_in(root: &Path, data: &Path, strata: &Path, machine: &str, stamp: &str, at: &str, spare: Option<&Path>) -> Result<PathBuf, String> {
    let mine = root.join(machine);
    let dir = new_dir(&mine, stamp).map_err(|e| tf(format!("Không tạo được thư mục sao lưu: {}", why(&e))))?;
    cleanup_partial(&mine);
    if let Err(e) = fill(&dir, data, strata, machine, at) {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(e);
    }
    prune(&mine, KEEP, true, spare);
    Ok(dir)
}

fn fill(dir: &Path, data: &Path, strata: &Path, machine: &str, at: &str) -> Result<(), String> {
    let mut files: Vec<String> = vec![];
    let mut skipped: Vec<&str> = vec![];
    let put = |files: &mut Vec<String>, name: &str, bytes: &[u8]| -> Result<(), String> {
        let to = dir.join(name);
        if let Some(d) = to.parent() {
            std::fs::create_dir_all(d).map_err(|e| tf(format!("Không ghi được {name}: {}", why(&e))))?;
        }
        std::fs::write(&to, bytes).map_err(|e| tf(format!("Không ghi được {name}: {}", why(&e))))?;
        files.push(name.to_string());
        Ok(())
    };
    // (file in the data folder, name in the backup, secrets removed)
    let mut items: Vec<(PathBuf, &str, bool)> = FILES.iter().chain(&MERGED).map(|f| (data.join(f), *f, false)).collect();
    items.push((data.join(HOSTS), HOSTS_BAK, true));
    items.push((strata.to_path_buf(), STRATA, true));
    for (src, name, secret) in items {
        // A restore refuses files this big as not settings: backing one up would only make the
        // whole backup impossible to restore.
        if std::fs::metadata(&src).is_ok_and(|m| m.len() > MAX_FILE) {
            skipped.push(name);
            continue;
        }
        let raw = match std::fs::read(&src) {
            Ok(r) => r,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => {
                skipped.push(name);
                continue;
            }
        };
        match serde_json::from_slice::<Value>(&raw) {
            Ok(mut v) if secret => {
                scrub(&mut v);
                put(&mut files, name, &pretty(&v))?;
            }
            Ok(mut v) if name == TERMINAL => {
                scrub_terminal(&mut v);
                put(&mut files, name, &pretty(&v))?;
            }
            Ok(mut v) if matches!(name, LINUX_CMDS | CODE | GIT) => {
                keep_own(&mut v, None, own_fields(name));
                put(&mut files, name, &pretty(&v))?;
            }
            Ok(_) => put(&mut files, name, &raw)?,
            // A file caught half-written (or broken) would later overwrite good settings.
            Err(_) => skipped.push(name),
        }
    }
    if files.is_empty() {
        return Err(t("Không có cài đặt nào đọc được để sao lưu.").into());
    }
    let m = json!({ "version": VERSION, "machine": machine, "at": at, "app": env!("CARGO_PKG_VERSION"), "files": files, "skipped": skipped });
    // Last: a backup exists only once its manifest does.
    write_atomic(&dir.join(MANIFEST), &pretty(&m)).map_err(|e| tf(format!("Không ghi được {MANIFEST}: {}", why(&e))))
}

/// What a finished backup says: where it is, and which files it had to leave out (a success note
/// alone would hide that they are in no backup).
fn made_note(dir: &Path) -> String {
    let skipped: Vec<String> = std::fs::read(dir.join(MANIFEST))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .map(|v| ids(&v["skipped"]))
        .unwrap_or_default();
    let note = tf(format!("Đã sao lưu vào {}", dir.display()));
    if skipped.is_empty() {
        return note;
    }
    let names: Vec<&str> = skipped.iter().map(|n| label(if n == HOSTS_BAK { HOSTS } else { n })).collect();
    format!("{note}. {}", tf(format!("Bỏ qua vì file hỏng hoặc quá lớn: {}", names.join(", "))))
}

/// The strings of a JSON array.
fn ids(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect()
}

struct Manifest {
    version: u64,
    machine: String,
    at: String,
    files: Vec<String>,
}

fn read_manifest(dir: &Path) -> Result<Manifest, String> {
    let s = std::fs::read(dir.join(MANIFEST)).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => t("Không tìm thấy bản sao lưu để khôi phục").to_string(),
        // There, but OneDrive cannot download it now (offline), or it is held.
        _ => tf(format!("Không đọc được {MANIFEST}: {e}")),
    })?;
    let v: Value = serde_json::from_slice(&s).map_err(|_| damaged(MANIFEST))?;
    Ok(Manifest {
        version: v["version"].as_u64().unwrap_or(0),
        machine: v["machine"].as_str().unwrap_or_default().to_string(),
        at: v["at"].as_str().unwrap_or_default().to_string(),
        files: v["files"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default(),
    })
}

/// The backups of one computer's folder, newest first.
fn list_machine(dir: &Path) -> Vec<Backup> {
    let mut out = vec![];
    let Ok(items) = std::fs::read_dir(dir) else { return out };
    for b in items.flatten() {
        let p = b.path();
        if !p.is_dir() {
            continue;
        }
        let m = match read_manifest(&p) {
            Ok(m) => m,
            // Its manifest is there but unreadable: listed without files (its dialog says why)
            // rather than gone without a word.
            Err(_) => {
                let name = b.file_name().to_string_lossy().into_owned();
                if is_stamp(&name) && p.join(MANIFEST).is_file() {
                    out.push(Backup { bytes: dir_size(&p), machine: dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), at: stamp_at(&name), files: 0, dir: p });
                }
                continue;
            }
        };
        out.push(Backup { bytes: dir_size(&p), dir: p, machine: m.machine, at: m.at, files: m.files.len() });
    }
    out.sort_by(|a, b| b.dir.file_name().cmp(&a.dir.file_name()));
    out
}

/// Every backup under `root`, newest first.
pub fn list(root: &Path) -> Vec<Backup> {
    let mut out = vec![];
    let Ok(machines) = std::fs::read_dir(root) else { return out };
    for m in machines.flatten().filter(|e| e.path().is_dir() && !e.file_name().to_string_lossy().starts_with('.')) {
        out.extend(list_machine(&m.path()));
    }
    out.sort_by(|a, b| b.dir.file_name().cmp(&a.dir.file_name()));
    out
}

/// Made `at` ("%Y-%m-%d %H:%M") within `hours` before `now`; a time well in the future (clock
/// changed) does not count.
fn is_recent(at: &str, now: chrono::NaiveDateTime, hours: i64) -> bool {
    chrono::NaiveDateTime::parse_from_str(at, "%Y-%m-%d %H:%M").is_ok_and(|t| {
        let m = (now - t).num_minutes();
        m >= -5 && m < hours * 60
    })
}

/// A backup of this computer was made within `hours`.
pub fn recent(root: &Path, hours: i64) -> bool {
    let now = chrono::Local::now().naive_local();
    list_machine(&root.join(machine())).iter().any(|b| b.files > 0 && is_recent(&b.at, now, hours))
}

/// Deletes a backup folder (only a real backup inside the backup root).
fn delete_in(root: &Path, b: &Backup) -> Result<(), String> {
    let inside = b.dir.parent().and_then(Path::parent) == Some(root);
    let named = b.dir.file_name().and_then(|n| n.to_str()).is_some_and(is_stamp);
    if !inside || !named || !b.dir.join(MANIFEST).is_file() {
        return Err(t("Không xoá: thư mục này không phải bản sao lưu của DevSuite.").into());
    }
    std::fs::remove_dir_all(&b.dir).map_err(|e| tf(format!("Không xoá được bản sao lưu: {e}")))
}

fn pending_file() -> PathBuf {
    data_dir().join("restore-pending.txt")
}

/// The backup (or `before-restore` folder) waiting to be restored, and the parts left out.
fn pending() -> Option<(PathBuf, Vec<String>)> {
    parse_pending(&std::fs::read_to_string(pending_file()).ok()?)
}

fn pending_target() -> Option<PathBuf> {
    pending().map(|p| p.0)
}

/// The folder on the first line, then one "skip <file>" line for each part left out.
fn parse_pending(s: &str) -> Option<(PathBuf, Vec<String>)> {
    let mut lines = s.trim().lines().map(str::trim);
    let dir = lines.next().filter(|l| !l.is_empty())?;
    Some((PathBuf::from(dir), lines.filter_map(|l| l.strip_prefix("skip ")).map(String::from).collect()))
}

/// Marks a backup to be restored on the next start, without the parts in `skip`, after checking
/// it can be.
fn stage_restore(b: &Path, skip: &[String]) -> Result<(), String> {
    plan(b, &data_dir(), &strata_file(), skip)?;
    let mut text = b.to_string_lossy().into_owned();
    for s in skip {
        text.push_str("\nskip ");
        text.push_str(s);
    }
    write_atomic(&pending_file(), text.as_bytes()).map_err(|e| tf(format!("Không ghi được {}: {}", pending_file().display(), why(&e))))
}

/// Applies a staged restore (before anything is loaded). Returns a note for the user.
/// Never in screenshot mode: a screenshot run can start next to the real DevSuite, and must neither
/// change its files under it nor use up the restore the user staged for the next real start.
pub fn apply_pending() -> Option<Result<String, String>> {
    if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() {
        return None;
    }
    let (src, skip) = pending()?;
    // Gone first: a restore that crashes the app must not run again at every start.
    let _ = std::fs::remove_file(pending_file());
    Some(restore_parts(&src, &data_dir(), &strata_file(), &skip))
}

/// One file a restore changes.
struct Write {
    to: PathBuf,
    /// Its new contents; None: the file goes (undoing a restore that created it).
    bytes: Option<Vec<u8>>,
    /// Its name in the before-restore folder, which also names the part.
    name: String,
    /// Entries put in and taken out, by id, when the file is merged rather than replaced.
    added: Vec<String>,
    removed: Vec<String>,
    /// What changes, for the comparison in the dialog.
    note: String,
}

/// What a restore writes, worked out and checked before anything is touched.
struct Plan {
    writes: Vec<Write>,
}

impl Plan {
    /// Settings files, Linux hosts added, DB connections added.
    fn counts(&self) -> (usize, usize, usize) {
        let added = |n: &str| self.writes.iter().filter(|w| w.name == n).map(|w| w.added.len()).sum();
        (self.writes.iter().filter(|w| w.name != HOSTS && w.name != STRATA).count(), added(HOSTS), added(STRATA))
    }
}

fn damaged(name: &str) -> String {
    tf(format!("Bản sao lưu bị hỏng: {name} không đọc được hoặc không đúng định dạng."))
}

fn cannot_merge(path: &Path) -> String {
    tf(format!("Không đọc được {} hiện tại nên không gộp được. Hãy sửa hoặc xoá file đó rồi thử lại.", path.display()))
}

/// A JSON file of a backup: its bytes and value.
fn read_json(path: &Path, name: &str) -> Result<(Vec<u8>, Value), String> {
    let meta = std::fs::metadata(path).map_err(|_| tf(format!("Bản sao lưu chưa đầy đủ: thiếu {name}. Có thể OneDrive chưa tải xong, hãy thử lại sau.")))?;
    if meta.len() > MAX_FILE {
        return Err(damaged(name));
    }
    let raw = std::fs::read(path).map_err(|e| tf(format!("Không đọc được {name}: {e}")))?;
    let v = serde_json::from_slice(&raw).map_err(|_| damaged(name))?;
    Ok((raw, v))
}

/// A current file to merge into: None when missing or empty.
fn read_current(path: &Path) -> Result<Option<Value>, String> {
    match std::fs::read(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(tf(format!("Không đọc được {}: {e}", path.display()))),
        Ok(raw) if raw.iter().all(u8::is_ascii_whitespace) => Ok(None),
        Ok(raw) => serde_json::from_slice(&raw).map(Some).map_err(|_| cannot_merge(path)),
    }
}

/// Adds the items of `theirs` whose "id" is not in `ours`. Returns how many.
fn merge_by_id(ours: &mut Vec<Value>, theirs: &[Value]) -> usize {
    let mut n = 0;
    for c in theirs {
        let id = &c["id"];
        if !id.is_string() || ours.iter().any(|o| o["id"] == *id) {
            continue;
        }
        ours.push(c.clone());
        n += 1;
    }
    n
}

/// The entries of a file kept as a list: the hosts, or Strata's connections.
fn list_of<'a>(name: &str, v: &'a mut Value) -> Option<&'a mut Vec<Value>> {
    if name == STRATA {
        v.get_mut("connections")?.as_array_mut()
    } else {
        v.as_array_mut()
    }
}

/// Adds to `ours` the entries of `theirs` it lacks (only those of `only`, when given). Returns
/// their ids; None when `ours` is not of the expected shape.
fn add_missing(name: &str, ours: &mut Value, theirs: &Value, only: Option<&[String]>) -> Option<Vec<String>> {
    let want = |id: &str| only.is_none_or(|o| o.iter().any(|x| x == id));
    if MERGED.contains(&name) {
        let o = ours.as_object_mut()?;
        let mut new = vec![];
        for (k, v) in theirs.as_object().into_iter().flatten() {
            if want(k) && !o.contains_key(k) {
                o.insert(k.clone(), v.clone());
                new.push(k.clone());
            }
        }
        return Some(new);
    }
    let from = if name == STRATA { &theirs["connections"] } else { theirs };
    let from: Vec<Value> = from.as_array().into_iter().flatten().filter(|c| c["id"].as_str().is_some_and(|i| want(i))).cloned().collect();
    let list = list_of(name, ours)?;
    let old = list.len();
    merge_by_id(list, &from);
    Some(list[old..].iter().filter_map(|c| c["id"].as_str().map(String::from)).collect())
}

/// Takes the entries `gone` out of `ours`. Returns the ids taken out; None as above. A merged
/// entry goes only while it still holds the value it was added with (`values`, by id): one changed
/// since is the user's own, and dropping a connection now marked "prod" would switch off its write
/// guard. Records made before values were kept have none: there a "prod" mark always stays.
fn drop_ids(name: &str, ours: &mut Value, gone: &[String], values: &Value) -> Option<Vec<String>> {
    if MERGED.contains(&name) {
        let o = ours.as_object_mut()?;
        let untouched = |k: &str, now: &Value| values.get(k).map_or(now != "prod", |v| v == now);
        return Some(gone.iter().filter(|k| o.get(k.as_str()).is_some_and(|now| untouched(k, now)) && o.remove(k.as_str()).is_some()).cloned().collect());
    }
    let mut out = vec![];
    list_of(name, ours)?.retain(|c| match c["id"].as_str() {
        Some(id) if gone.iter().any(|g| g == id) => {
            out.push(id.to_string());
            false
        }
        _ => true,
    });
    Some(out)
}

/// A merged file this PC does not have yet.
fn empty_of(name: &str, theirs: &Value) -> Value {
    if name == STRATA {
        json!({ "version": theirs["version"].as_u64().unwrap_or(1), "connections": [] })
    } else if MERGED.contains(&name) {
        json!({})
    } else {
        json!([])
    }
}

/// "+2: web, db": how many entries, and the names of those that have one.
fn entries_note(sign: char, name: &str, from: &mut Value, which: &[String]) -> String {
    let names: Vec<String> = match list_of(name, from) {
        Some(l) if !MERGED.contains(&name) => l.iter().filter(|c| c["id"].as_str().is_some_and(|i| which.iter().any(|w| w == i))).filter_map(|c| c["name"].as_str().map(String::from)).collect(),
        _ => vec![],
    };
    if names.is_empty() {
        format!("{sign}{}", which.len())
    } else {
        format!("{sign}{}: {}", which.len(), names.join(", "))
    }
}

/// What differs between two versions of a settings file: its top fields, with both lengths for a
/// list ("notes 12 → 3" tells that a restore would lose nine).
fn diff_note(ours: &Value, theirs: &Value) -> String {
    let (Some(a), Some(b)) = (ours.as_object(), theirs.as_object()) else {
        return match (ours.as_array(), theirs.as_array()) {
            (Some(a), Some(b)) => format!("{} → {}", a.len(), b.len()),
            _ => String::new(),
        };
    };
    let len = |v: Option<&Value>| v.map_or(Some(0), |v| v.as_array().map(Vec::len));
    let mut out = vec![];
    for k in a.keys().chain(b.keys().filter(|k| !a.contains_key(*k))) {
        let (x, y) = (a.get(k), b.get(k));
        if x == y {
            continue;
        }
        match (len(x), len(y)) {
            (Some(n), Some(m)) if n != m => out.push(format!("{k} {n} → {m}")),
            _ => out.push(k.clone()),
        }
    }
    out.join(", ")
}

/// A `diff_note` in words: the fields people know by their name in the app, the others counted.
/// A note that is no list of fields ("not on this computer yet", "1 → 0") stays as it is.
fn plain_note(note: &str) -> String {
    let mut known: Vec<String> = vec![];
    let mut others = 0;
    for part in note.split(", ") {
        let (key, count) = part.split_once(' ').unwrap_or((part, ""));
        let field = key.starts_with(|c: char| c.is_ascii_alphabetic()) && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !field || !(count.is_empty() || count.contains(" → ") && count.starts_with(|c: char| c.is_ascii_digit())) {
            return note.to_string();
        }
        let name = match key {
            "preset" => t("Giao diện"),
            "lang" => t("Ngôn ngữ"),
            "sidebar" | "order" | "hidden" => t("Thanh bên"),
            "accent" => t("Màu nhấn"),
            "density" => t("Mật độ"),
            "font" | "ui_scale" => t("Cỡ chữ"),
            "notes" => t("Ghi chú"),
            "tasks" => t("Việc cần làm"),
            "trash" => t("Thùng rác"),
            "snippets" => t("Đoạn mã"),
            "recent" => t("Gần đây"),
            "history" => t("Lịch sử"),
            "pinned" => t("Đã ghim"),
            "palettes" => t("Bảng màu"),
            "macros" => t("Gõ tắt"),
            "templates" => t("Mẫu"),
            _ => {
                others += 1;
                continue;
            }
        };
        let text = if count.is_empty() { name.to_string() } else { format!("{name} {count}") };
        if !known.contains(&text) {
            known.push(text);
        }
    }
    if others > 0 {
        known.push(tf(format!("{} cài đặt khác", others)));
    }
    known.join(", ")
}

/// Each part of a backup: None when this PC already has it as it is there, or why it cannot be
/// restored. The outer error is about the backup as a whole.
type Items = Vec<(&'static str, Result<Option<Write>, String>)>;

/// `src` is a `before-restore` folder of this PC: restoring it undoes a restore.
fn is_undo(src: &Path, data: &Path) -> bool {
    src.parent() == Some(data.join("before-restore").as_path())
}

fn target_of(name: &str, data: &Path, strata: &Path) -> PathBuf {
    if name == STRATA {
        strata.to_path_buf()
    } else {
        data.join(name)
    }
}

fn items(src: &Path, data: &Path, strata: &Path, skip: &[String]) -> Result<Items, String> {
    let wanted = |n: &str| !skip.iter().any(|s| s == n);
    if is_undo(src, data) {
        let rec = read_record(src).ok_or_else(|| t("Không tìm thấy bản sao lưu để khôi phục").to_string())?;
        let known = FILES.into_iter().chain(MERGED).chain([HOSTS, STRATA]);
        return Ok(known.filter(|n| wanted(n) && rec.touched(n)).map(|n| (n, undo_item(src, &rec, n, &target_of(n, data, strata)))).collect());
    }
    let m = read_manifest(src)?;
    if m.version == 0 {
        return Err(damaged(MANIFEST));
    }
    if m.version > VERSION {
        return Err(tf(format!("Bản sao lưu được tạo bởi DevSuite mới hơn (định dạng {}). Hãy cập nhật DevSuite trước.", m.version)));
    }
    let listed = |n: &str| m.files.iter().any(|x| x == n);
    // Only names this version knows: a manifest never chooses where files go.
    let mut out: Items = FILES.into_iter().filter(|f| listed(f) && wanted(f)).map(|f| (f, file_item(src, data, f))).collect();
    // Hosts: `linux-hosts.json` since format 2, `linux/hosts.json` (with secrets) before.
    let hosts = [HOSTS_BAK, HOSTS].into_iter().find(|n| listed(n)).map(|n| (HOSTS, n));
    let rest = MERGED.into_iter().chain([STRATA]).filter(|f| listed(f)).map(|f| (f, f));
    for (name, file) in hosts.into_iter().chain(rest).filter(|x| wanted(x.0)) {
        out.push((name, merge_item(&src.join(file), file, name, &target_of(name, data, strata))));
    }
    Ok(out)
}

/// A settings file, replaced as a whole.
fn file_item(src: &Path, data: &Path, f: &str) -> Result<Option<Write>, String> {
    let (mut raw, mut v) = read_json(&src.join(f), f)?;
    if !(v.is_object() || v.is_array()) {
        return Err(damaged(f));
    }
    let to = data.join(f);
    // An unreadable one is replaced too: the before-restore copy keeps it.
    let ours = read_current(&to).ok().flatten();
    // Variables the backup left out come from this PC's own Terminal settings.
    if f == TERMINAL && unscrub_terminal(&mut v, ours.as_ref()) {
        raw = pretty(&v);
    }
    if keep_fields(f, &mut v, ours.as_ref()) {
        raw = pretty(&v);
    }
    if ours.as_ref() == Some(&v) {
        return Ok(None);
    }
    let note = match &ours {
        Some(o) => diff_note(o, &v),
        None if to.is_file() => t("file hiện tại không đọc được").to_string(),
        None => t("máy này chưa có").to_string(),
    };
    Ok(Some(Write { to, bytes: Some(raw), name: f.to_string(), added: vec![], removed: vec![], note }))
}

/// Hosts, connections and what is kept per connection: only what this PC lacks is added.
fn merge_item(path: &Path, file: &str, name: &str, target: &Path) -> Result<Option<Write>, String> {
    let (_, mut theirs) = read_json(path, file)?;
    let good = match name {
        // Any other value makes the whole file unreadable for Database.
        DB_ENV => theirs.as_object().is_some_and(|o| o.values().all(Value::is_string)),
        HOSTS => theirs.is_array(),
        _ => theirs.is_object(),
    };
    if !good {
        return Err(damaged(file));
    }
    if name == HOSTS || name == STRATA {
        // Again here: an encrypted password from another PC would stop Strata opening any connection.
        scrub(&mut theirs);
    }
    let mut ours = read_current(target)?.unwrap_or_else(|| empty_of(name, &theirs));
    let added = add_missing(name, &mut ours, &theirs, None).ok_or_else(|| cannot_merge(target))?;
    if added.is_empty() {
        return Ok(None);
    }
    let note = entries_note('+', name, &mut theirs, &added);
    Ok(Some(Write { to: target.to_path_buf(), bytes: Some(pretty(&ours)), name: name.to_string(), added, removed: vec![], note }))
}

/// Takes back what a restore did to one file. Merged files only lose what it added (and get back
/// what an undo took out): hosts and connections made since stay, and so do environment marks and
/// saved searches changed since.
fn undo_item(src: &Path, rec: &Record, name: &str, target: &Path) -> Result<Option<Write>, String> {
    let write = |bytes, added, removed, note| Ok(Some(Write { to: target.to_path_buf(), bytes, name: name.to_string(), added, removed, note }));
    if FILES.contains(&name) {
        let ours = read_current(target).ok().flatten();
        if !rec.replaced.iter().any(|n| n == name) {
            let own = own_part(name, ours.as_ref());
            if !target.is_file() || own.is_some() && own == ours {
                return Ok(None);
            }
            return write(own.as_ref().map(pretty), vec![], vec![], t("gỡ bỏ, trước đó chưa có").to_string());
        }
        // As it was, even if it was broken; but the lock settings and unsaved texts of now stay.
        let mut old = std::fs::read(src.join(name)).map_err(|e| tf(format!("Không đọc được {name}: {e}")))?;
        if std::fs::read(target).is_ok_and(|now| now == old) {
            return Ok(None);
        }
        let mut v = serde_json::from_slice::<Value>(&old).ok();
        if let (Some(v), Some(o)) = (&mut v, &ours) {
            if keep_fields(name, v, Some(o)) {
                old = pretty(v);
            }
        }
        if v.is_some() && v == ours {
            return Ok(None);
        }
        // Without both sides to compare the row would say nothing at all.
        let note = match ours.zip(v) {
            Some((o, v)) => diff_note(&o, &v),
            None if target.is_file() => t("file hiện tại không đọc được").to_string(),
            None => t("máy này chưa có").to_string(),
        };
        return write(Some(old), vec![], vec![], note);
    }
    let mut ours = read_current(target)?.unwrap_or_else(|| empty_of(name, &Value::Null));
    let mut before = ours.clone();
    let list = |m: &Value| ids(&m[name]);
    let removed = drop_ids(name, &mut ours, &list(&rec.added), &rec.values[name]).ok_or_else(|| cannot_merge(target))?;
    let back = list(&rec.removed);
    let mut notes = vec![];
    if !removed.is_empty() {
        notes.push(entries_note('−', name, &mut before, &removed));
    }
    let mut added = vec![];
    if !back.is_empty() {
        let (_, mut kept) = read_json(&src.join(name), name)?;
        added = add_missing(name, &mut ours, &kept, Some(&back)).ok_or_else(|| cannot_merge(target))?;
        if !added.is_empty() {
            notes.push(entries_note('+', name, &mut kept, &added));
        }
    }
    if notes.is_empty() {
        return Ok(None);
    }
    write(Some(pretty(&ours)), added, removed, notes.join(", "))
}

/// Everything to write, or the first problem.
fn plan(src: &Path, data: &Path, strata: &Path, skip: &[String]) -> Result<Plan, String> {
    let mut writes = vec![];
    for (_, r) in items(src, data, strata, skip)? {
        writes.extend(r?);
    }
    Ok(Plan { writes })
}

/// What a restore did, kept with the files it replaced.
struct Record {
    /// It took back an earlier restore.
    undo: bool,
    at: String,
    /// The backup restored: "2026-12-12 09:30 · PC-01".
    from: String,
    replaced: Vec<String>,
    created: Vec<String>,
    /// File name → entry ids.
    added: Value,
    removed: Value,
    /// File name → entry id → the value it was added with, for the files of `MERGED`.
    values: Value,
}

impl Record {
    fn touched(&self, name: &str) -> bool {
        self.replaced.iter().chain(&self.created).any(|n| n == name)
    }
}

fn read_record(dir: &Path) -> Option<Record> {
    let v: Value = serde_json::from_slice(&std::fs::read(dir.join(RECORD)).ok()?).ok()?;
    let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
    Some(Record { undo: v["undo"].as_bool().unwrap_or(false), at: s("at"), from: s("from"), replaced: ids(&v["replaced"]), created: ids(&v["created"]), added: v["added"].clone(), removed: v["removed"].clone(), values: v["values"].clone() })
}

/// The last restore of this PC, when it can still be undone: its `before-restore` folder shown as
/// a backup (`machine` is the backup it came from), and whether it was itself an undo.
fn last_restore(data: &Path, now: chrono::NaiveDateTime) -> Option<(Backup, bool)> {
    let root = data.join("before-restore");
    let name = std::fs::read_dir(&root).ok()?.flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|n| is_stamp(n)).max()?;
    let dir = root.join(name);
    let r = read_record(&dir)?;
    is_recent(&r.at, now, UNDO_HOURS).then(|| (Backup { bytes: dir_size(&dir), machine: r.from, at: r.at, files: r.replaced.len() + r.created.len(), dir }, r.undo))
}

/// Puts back what `done` changed: the copies in `keep` of the files in `had`, nothing where there
/// was no file. False when some could not be.
fn put_back(done: &[Write], keep: &Path, had: &[String]) -> bool {
    let mut ok = true;
    for w in done {
        ok &= if had.contains(&w.name) {
            // Through a temp file too: a copy cut short would leave half a settings file.
            std::fs::read(keep.join(&w.name)).and_then(|b| write_atomic(&w.to, &b)).is_ok()
        } else {
            std::fs::remove_file(&w.to).is_ok() || !w.to.exists()
        };
    }
    ok
}

/// The entries a write adds to a merged file, with their values.
fn added_values(w: &Write) -> Value {
    let all: Value = w.bytes.as_deref().and_then(|b| serde_json::from_slice(b).ok()).unwrap_or_default();
    Value::Object(w.added.iter().filter_map(|k| Some((k.clone(), all.get(k)?.clone()))).collect())
}

/// Writes a plan: every file it changes is copied into a new folder of `keep_root` first, with a
/// record of the restore, then each new file goes in through a temporary file and a rename.
/// Returns that folder (None: nothing to write).
fn apply(plan: &Plan, keep_root: &Path, from: &str, undo: bool) -> Result<Option<PathBuf>, String> {
    if plan.writes.is_empty() {
        return Ok(None);
    }
    let now = chrono::Local::now();
    let (olds, news): (Vec<&Write>, Vec<&Write>) = plan.writes.iter().partition(|w| w.to.is_file());
    let had: Vec<String> = olds.iter().map(|w| w.name.clone()).collect();
    let created: Vec<&str> = news.iter().map(|w| w.name.as_str()).collect();
    let by_file = |f: fn(&Write) -> &Vec<String>| Value::Object(plan.writes.iter().filter(|w| !f(w).is_empty()).map(|w| (w.name.clone(), json!(f(w)))).collect());
    let values: serde_json::Map<String, Value> = plan.writes.iter().filter(|w| MERGED.contains(&w.name.as_str()) && !w.added.is_empty()).map(|w| (w.name.clone(), added_values(w))).collect();
    let rec = json!({ "version": 1, "values": values, "undo": undo, "at": now.format("%Y-%m-%d %H:%M").to_string(), "from": from, "replaced": had, "created": created, "added": by_file(|w| &w.added), "removed": by_file(|w| &w.removed) });
    let fail = |e: std::io::Error| tf(format!("Không giữ được bản sao của cài đặt hiện tại ({}), nên chưa khôi phục gì.", why(&e)));
    let keep = new_dir(keep_root, &now.format("%Y-%m-%d_%H%M%S").to_string()).map_err(fail)?;
    let copied = olds
        .iter()
        .try_for_each(|w| {
            let dst = keep.join(&w.name);
            dst.parent().map_or(Ok(()), std::fs::create_dir_all)?;
            std::fs::copy(&w.to, &dst).map(|_| ())
        })
        .and_then(|_| write_atomic(&keep.join(RECORD), &pretty(&rec)));
    if let Err(e) = copied {
        let _ = std::fs::remove_dir_all(&keep);
        return Err(fail(e));
    }
    let mut tmps: Vec<Option<PathBuf>> = vec![];
    let clean = |tmps: &[Option<PathBuf>]| {
        tmps.iter().flatten().for_each(|t| {
            let _ = std::fs::remove_file(t);
        })
    };
    for w in &plan.writes {
        match w.bytes.as_ref().map(|b| write_tmp(&w.to, b)).transpose() {
            Ok(t) => tmps.push(t),
            Err(e) => {
                clean(&tmps);
                // Nothing was changed: a folder left here would offer to undo a restore that
                // never happened, and push an older copy out.
                let _ = std::fs::remove_dir_all(&keep);
                return Err(tf(format!("Không ghi được {}: {}", w.to.display(), why(&e))));
            }
        }
    }
    for (i, w) in plan.writes.iter().enumerate() {
        let r = match &tmps[i] {
            Some(tmp) => crate::theme::replace_file(tmp, &w.to),
            None => std::fs::remove_file(&w.to),
        };
        if let Err(e) = r {
            clean(&tmps[i..]);
            let e = why(&e);
            return Err(if put_back(&plan.writes[..i], &keep, &had) {
                // Nothing is left to undo, and as the newest folder it would hide the restore before
                // it, which still can be. The record first, should the folder not go whole.
                let _ = std::fs::remove_file(keep.join(RECORD));
                let _ = std::fs::remove_dir_all(&keep);
                tf(format!("Khôi phục dừng giữa chừng ({e}). Cài đặt cũ đã được đặt lại."))
            } else {
                tf(format!("Khôi phục dừng giữa chừng ({e}) và có file chưa đặt lại được. Bản cũ còn ở {}.", keep.display()))
            });
        }
    }
    Ok(Some(keep))
}

#[cfg(test)]
fn restore(src: &Path, data: &Path, strata: &Path) -> Result<String, String> {
    restore_parts(src, data, strata, &[])
}

/// Restores a backup, or undoes a restore (`is_undo`), without the parts in `skip`.
fn restore_parts(src: &Path, data: &Path, strata: &Path, skip: &[String]) -> Result<String, String> {
    let p = plan(src, data, strata, skip)?;
    let rec = if is_undo(src, data) { read_record(src) } else { None };
    let (undo, from) = match rec {
        // Undoing an undo is the restore again.
        Some(r) => (!r.undo, r.from),
        None => (false, read_manifest(src).map(|m| format!("{} · {}", m.at, m.machine))?),
    };
    let keep_root = data.join("before-restore");
    if apply(&p, &keep_root, &from, undo)?.is_none() {
        return Ok(t("Cài đặt đã giống bản được chọn, không có gì phải đổi.").into());
    }
    prune(&keep_root, KEEP_BEFORE, false, None);
    if undo {
        return Ok(t("Đã hoàn tác lần khôi phục: cài đặt trở lại như trước đó.").into());
    }
    let (files, hosts, conns) = p.counts();
    let done = tf(format!("Đã khôi phục {} file cài đặt, thêm {} máy Linux và {} kết nối DB", files, hosts, conns));
    Ok(format!("{done}. {}", t("Có thể hoàn tác trong Cài đặt, mục Sao lưu.")))
}

/// One part of a backup that differs from this PC, as the restore dialog lists it.
#[derive(Clone, Debug, PartialEq)]
struct Change {
    name: &'static str,
    /// What differs, or why it cannot be restored.
    note: String,
    bad: bool,
    /// To be restored.
    on: bool,
}

/// What restoring `dir` would do, or why it cannot be restored; and the parts that differ.
fn check(dir: &Path, data: &Path, strata: &Path) -> (Result<String, String>, Vec<Change>) {
    let list = match items(dir, data, strata, &[]) {
        Ok(l) => l,
        Err(e) => return (Err(e), vec![]),
    };
    // Every part damaged, or none at all: the backup as a whole is no use.
    if !list.iter().any(|(_, r)| r.is_ok()) {
        let first = list.into_iter().find_map(|(_, r)| r.err());
        return (Err(first.unwrap_or_else(|| damaged(MANIFEST))), vec![]);
    }
    let same = list.iter().filter(|(_, r)| matches!(r, Ok(None))).count();
    let changes: Vec<Change> = list
        .into_iter()
        .filter_map(|(name, r)| match r {
            Ok(None) => None,
            Ok(Some(w)) => Some(Change { name, note: w.note, bad: false, on: true }),
            Err(e) => Some(Change { name, note: e, bad: true, on: false }),
        })
        .collect();
    let n = changes.iter().filter(|c| !c.bad).count();
    let mut text = if n == 0 {
        t("Không có gì khác với cài đặt đã lưu trên máy này.").to_string()
    } else if same == 0 {
        tf(format!("{} mục khác với máy này. Bỏ chọn mục không muốn đổi.", n))
    } else {
        tf(format!("{} mục khác với máy này, {} mục đã giống. Bỏ chọn mục không muốn đổi.", n, same))
    };
    if n < changes.len() {
        text = format!("{text} {}", t("Mục không đọc được sẽ bị bỏ qua."));
    }
    (Ok(text), changes)
}

/// Starts a new copy of the app (after this one has saved and closed).
pub fn relaunch() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).spawn();
    }
}

// ---------- Backup list ----------

/// Runs `f` on a worker thread (backups live in OneDrive: reading them can stall while files
/// download) and wakes the UI when it is done.
fn spawn<T: Send + 'static>(ctx: &egui::Context, f: impl FnOnce() -> T + Send + 'static) -> Receiver<T> {
    let (tx, rx) = channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let _ = tx.send(f());
        ctx.request_repaint();
    });
    rx
}

/// A worker's answer, if it came: Ok(None) while it works, Err(()) when it died without one.
fn take<T>(rx: &Receiver<T>) -> Result<Option<T>, ()> {
    match rx.try_recv() {
        Ok(v) => Ok(Some(v)),
        Err(TryRecvError::Empty) => Ok(None),
        Err(TryRecvError::Disconnected) => Err(()),
    }
}

/// How old a cached list may get while Settings shows it before it is read again (in the
/// background; the old list stays on screen meanwhile).
const STALE: Duration = Duration::from_secs(60);

#[derive(Clone)]
enum Confirm {
    /// The backup, and what restoring it would do or why it cannot be restored (None while the
    /// check runs).
    Restore(Backup, Option<Result<String, String>>),
    Delete(Backup),
}

/// Test switch: DEVSUITE_NATIVE_PANEL=backup|backup-restore|backup-delete|backup-undo draws the backup list (and
/// the confirmation of its first backup) on its own, as Settings is a menu no screenshot can open.
/// Only with DEVSUITE_NATIVE_BACKUP_DIR set, so it never lists the user's own backups.
fn demo() -> &'static str {
    static DEMO: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    DEMO.get_or_init(|| std::env::var("DEVSUITE_NATIVE_PANEL").ok().filter(|v| v.starts_with("backup") && std::env::var_os("DEVSUITE_NATIVE_BACKUP_DIR").is_some()).unwrap_or_default())
}

/// Work on the backups running in the background; one at a time.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Job {
    Make,
    Delete,
    Stage,
}

/// The backup list of Settings (date, computer, files, size; restore and delete) and its
/// confirmation dialog. Settings is a popup that closes on any click outside it, so the dialog
/// is drawn at the top level, every frame, by `dialog`. Nothing here touches the disk on the UI
/// thread: listing, checking, backing up, deleting and staging run on worker threads.
#[derive(Default)]
pub struct BackupPanel {
    root: PathBuf,
    /// When the shown list was read.
    listed: Option<Instant>,
    list: Vec<Backup>,
    /// The list was read at least once for `root`.
    loaded: bool,
    listing: Option<Receiver<(PathBuf, Vec<Backup>)>>,
    /// A backup was made or deleted while a listing ran: that listing may have missed it, so
    /// another one follows.
    again: bool,
    confirm: Option<Confirm>,
    checking: Option<Receiver<(PathBuf, Result<String, String>)>>,
    /// The parts found different by the running check (sent before its answer), then those of the
    /// open dialog with what is ticked.
    comparing: Option<Receiver<Vec<Change>>>,
    changes: Vec<Change>,
    /// The last restore, while it can be undone (true: it was an undo), and its look-up.
    last: Option<(Backup, bool)>,
    finding: Option<Receiver<Option<(Backup, bool)>>>,
    job: Option<(Job, Receiver<Result<String, String>>)>,
    /// Only this computer's backups are listed (offered once other computers have some too).
    mine_only: bool,
    /// The test switch opened its dialog.
    demo_asked: bool,
}

/// The height of the backup list: four rows and half of the next, so it shows there is more.
const LIST_H: f32 = 200.0;

impl BackupPanel {
    /// Opens the confirmation; a restore is checked in the background meanwhile.
    fn ask(&mut self, ctx: &egui::Context, c: Confirm) {
        if let Confirm::Restore(b, None) = &c {
            let dir = b.dir.clone();
            let (tx, rx) = channel();
            self.changes.clear();
            self.comparing = Some(rx);
            self.checking = Some(spawn(ctx, move || {
                let (r, changes) = check(&dir, &data_dir(), &strata_file());
                let _ = tx.send(changes);
                (dir, r)
            }));
        }
        self.confirm = Some(c);
    }

    /// The panel on its own, for screenshots (see `demo`).
    fn demo_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(root) = backup_root() else { return };
        egui::Area::new(egui::Id::NULL.with("backup-demo")).fixed_pos(egui::pos2(90.0, 80.0)).show(ctx, |ui| {
            egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(12).show(ui, |ui| {
                ui.set_width(360.0);
                self.ui(ui, p, &root);
            });
        });
        if demo() == "backup-undo" && !self.demo_asked {
            if let Some((b, _)) = self.last.clone() {
                self.demo_asked = true;
                self.ask(ctx, Confirm::Restore(b, None));
            }
        } else if demo() != "backup" && !self.demo_asked {
            if let Some(b) = self.list.first().cloned() {
                self.demo_asked = true;
                self.ask(ctx, if demo() == "backup-delete" { Confirm::Delete(b) } else { Confirm::Restore(b, None) });
            }
        }
    }

    /// Reads the list again in the background (the old one stays shown meanwhile).
    pub fn refresh(&mut self, ctx: &egui::Context) {
        if self.listing.is_some() || self.root.as_os_str().is_empty() {
            return;
        }
        let root = self.root.clone();
        self.listing = Some(spawn(ctx, move || {
            let l = list(&root);
            (root, l)
        }));
        // Never in a unit test: it would read the real data folder.
        if !cfg!(test) {
            self.finding = Some(spawn(ctx, || last_restore(&data_dir(), chrono::Local::now().naive_local())));
        }
    }

    /// Makes a backup in the background (the app has saved its own state first). A toast says
    /// how it went.
    pub fn start_make(&mut self, ctx: &egui::Context) {
        if self.job.is_some() {
            kit::toast(ctx, kit::Kind::Info, t("Đang sao lưu…"));
            return;
        }
        let Some(root) = backup_root() else {
            kit::toast(ctx, kit::Kind::Error, t("Chưa có thư mục sao lưu: chọn trong Cài đặt, thẻ Sao lưu."));
            return;
        };
        let rx = spawn(ctx, move || make(&root).map(|d| made_note(&d)));
        self.job = Some((Job::Make, rx));
    }

    /// Takes in what the workers finished. True when a restore was staged.
    fn poll(&mut self, ctx: &egui::Context) -> bool {
        if let Some(rx) = &self.listing {
            match take(rx) {
                Ok(None) => {}
                Ok(Some((root, l))) => {
                    self.listing = None;
                    if std::mem::take(&mut self.again) {
                        self.refresh(ctx);
                    }
                    // A list of another root (OneDrive moved meanwhile) is dropped.
                    if root == self.root {
                        self.list = l;
                        self.loaded = true;
                        self.listed = Some(Instant::now());
                    }
                }
                Err(()) => {
                    self.listing = None;
                    self.loaded = true;
                    self.listed = Some(Instant::now());
                }
            }
        }
        if let Some(rx) = &self.finding {
            match take(rx) {
                Ok(None) => {}
                Ok(Some(l)) => {
                    self.last = l;
                    self.finding = None;
                }
                Err(()) => self.finding = None,
            }
        }
        if let Some(rx) = &self.checking {
            let got = match take(rx) {
                Ok(None) => None,
                Ok(Some((dir, r))) => Some(Some((dir, r))),
                Err(()) => Some(None),
            };
            if let Some(got) = got {
                self.checking = None;
                self.changes = self.comparing.take().and_then(|rx| rx.try_recv().ok()).unwrap_or_default();
                if let Some(Confirm::Restore(b, res @ None)) = &mut self.confirm {
                    match got {
                        Some((dir, r)) if dir == b.dir => *res = Some(r),
                        Some(_) => {}
                        None => *res = Some(Err(t("Không kiểm tra được bản sao lưu. Thử lại.").into())),
                    }
                }
            }
        }
        let mut staged = false;
        if let Some((job, rx)) = &self.job {
            let job = *job;
            let got = match take(rx) {
                Ok(None) => None,
                Ok(Some(r)) => Some(r),
                Err(()) => Some(Err(t("Sao lưu dừng bất ngờ. Thử lại.").into())),
            };
            if let Some(r) = got {
                self.job = None;
                match (job, r) {
                    (Job::Stage, Ok(_)) => {
                        self.confirm = None;
                        staged = true;
                    }
                    (Job::Stage, Err(e)) => {
                        self.confirm = None;
                        kit::toast(ctx, kit::Kind::Error, e);
                    }
                    (_, Ok(m)) => kit::toast(ctx, kit::Kind::Ok, m),
                    (_, Err(e)) => kit::toast(ctx, kit::Kind::Error, e),
                }
                if job != Job::Stage {
                    if self.listing.is_some() {
                        self.again = true;
                    } else {
                        self.refresh(ctx);
                    }
                }
            }
        }
        staged
    }

    /// Draws the list. True when "Back up now" was pressed: the app saves its own state, then
    /// calls `start_make`.
    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette, root: &Path) -> bool {
        let ctx = ui.ctx().clone();
        if self.root != root {
            *self = Self { confirm: self.confirm.take(), checking: self.checking.take(), comparing: self.comparing.take(), changes: std::mem::take(&mut self.changes), job: self.job.take(), mine_only: self.mine_only, ..Self::default() };
            self.root = root.to_path_buf();
            self.refresh(&ctx);
        } else if self.listed.is_none_or(|t| t.elapsed() > STALE) {
            self.refresh(&ctx);
        }
        let mut now = false;
        let making = self.job.as_ref().is_some_and(|j| j.0 == Job::Make);
        ui.horizontal(|ui| {
            ui.add_enabled_ui(self.job.is_none(), |ui| {
                now = kit::btn(ui, p, "save", if making { t("Đang sao lưu…") } else { t("Sao lưu ngay") }).clicked();
            });
            ui.add_enabled_ui(self.listing.is_none(), |ui| {
                if kit::btn(ui, p, "refresh", "").on_hover_text(t("Làm mới danh sách")).clicked() {
                    self.refresh(&ctx);
                }
            });
            // Only once a backup is listed: the folder exists then (Explorer opens elsewhere when not).
            if !self.list.is_empty() && kit::btn(ui, p, "folder", "").on_hover_text(t("Mở thư mục sao lưu trong Explorer")).clicked() {
                let _ = std::process::Command::new("explorer.exe").arg(&self.root).spawn();
            }
            // Not for the silent re-reading of a list already shown: it made the row jump.
            if !self.loaded || making {
                kit::spinner(ui, 14.0, p.accent);
            }
        });
        let here = machine();
        let today = chrono::Local::now().date_naive();
        ui.add_space(2.0);
        if !self.list.is_empty() {
            // On its own line: beside the buttons its time was cut off. This computer's own: the
            // newest of another one says nothing about whether this one is safe.
            let text = match self.list.iter().find(|b| b.machine == here && b.files > 0) {
                Some(b) => tf(format!("Bản gần nhất của máy này: {}", nice_at(&b.at, today))),
                None => t("Máy này chưa có bản sao lưu nào.").to_string(),
            };
            ui.label(RichText::new(text).size(12.0).color(p.fg2));
        }
        if let Some((b, undone)) = self.last.clone() {
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                let go = ui.add_enabled(self.job.is_none(), |ui: &mut egui::Ui| kit::btn(ui, p, "history", if undone { t("Khôi phục lại…") } else { t("Hoàn tác khôi phục…") }));
                // Only when: the backup's date and computer never fitted beside the button, and
                // the dialog says them.
                let at = nice_at(&b.at, today);
                let short = if undone { tf(format!("Đã hoàn tác: {at}")) } else { tf(format!("Đã khôi phục: {at}")) };
                let shown = kit::elide(ui, &short, ui.available_width(), 11.5);
                ui.label(RichText::new(shown).size(11.5).color(p.fg3)).on_hover_text(restored_text(&b, undone, today));
                if go.clicked() {
                    self.ask(&ctx, Confirm::Restore(b, None));
                    ui.close();
                }
            });
        }
        ui.add_space(4.0);
        if !self.loaded {
            ui.label(RichText::new(t("Đang đọc danh sách bản sao lưu…")).size(12.0).color(p.fg3));
        } else if self.list.is_empty() {
            ui.label(RichText::new(t("Chưa có bản sao lưu nào.")).size(12.0).color(p.fg3));
        } else {
            let mut pick = None;
            let mine = self.list.iter().filter(|b| b.machine == here).count();
            // Nothing to choose between with the backups of one computer.
            let several = mine > 0 && mine < self.list.len();
            if several {
                kit::seg(ui, p, &mut self.mine_only, &[(false, t("Mọi máy")), (true, t("Chỉ máy này"))]);
                ui.add_space(2.0);
            }
            let mine_only = several && self.mine_only;
            // The minimum too: Settings scrolls itself, and this far down it has no height left to
            // offer, so the list shrank to a row and a half.
            egui::ScrollArea::vertical().id_salt("backup-list").min_scrolled_height(LIST_H).max_height(LIST_H).show(ui, |ui| {
                for b in self.list.iter().filter(|b| !mine_only || b.machine == here) {
                    if let Some(c) = backup_row(ui, p, b, b.machine == here) {
                        pick = Some(c);
                    }
                }
            });
            if let Some(c) = pick {
                self.ask(&ctx, c);
                ui.close();
            }
            ui.label(RichText::new(tf(format!("Giữ {} bản mới nhất của mỗi máy; bản cũ hơn được tự xoá.", KEEP))).size(11.0).color(p.fg3));
        }
        now && self.job.is_none()
    }

    /// The restore confirmation is open: `dialog` wants to know what closing DevSuite would lose.
    pub fn restoring(&self) -> bool {
        matches!(self.confirm, Some(Confirm::Restore(..)))
    }

    /// The restore / delete confirmation, and the background work's results. Runs every frame.
    /// True when a restore was staged: the app then closes and starts again, without asking about
    /// `losses` (running work and unsaved changes) any more: they are said here, before that.
    pub fn dialog(&mut self, ctx: &egui::Context, p: &Palette, losses: &[String]) -> bool {
        if self.poll(ctx) {
            return true;
        }
        if !demo().is_empty() {
            self.demo_ui(ctx, p);
        }
        let Some(c) = self.confirm.clone() else { return false };
        let staging = self.job.as_ref().is_some_and(|j| j.0 == Job::Stage);
        // Set when the dialog is about the last restore: whether that one was an undo.
        let undone = match &c {
            Confirm::Restore(b, _) => self.last.as_ref().filter(|l| l.0.dir == b.dir).map(|l| l.1),
            Confirm::Delete(_) => None,
        };
        let (b, title, text, danger) = match &c {
            Confirm::Restore(b, _) if undone == Some(false) => (b, t("Hoàn tác lần khôi phục?"), t("DevSuite sẽ đóng rồi mở lại với cài đặt trước lần khôi phục đó. Máy Linux và kết nối DB được thêm khi đó sẽ bị gỡ. Cài đặt hiện tại vẫn được giữ, nên có thể khôi phục lại."), false),
            Confirm::Restore(b, _) if undone == Some(true) => (b, t("Khôi phục lại bản vừa hoàn tác?"), t("DevSuite sẽ đóng rồi mở lại với cài đặt trước khi hoàn tác. Cài đặt hiện tại được giữ trong thư mục before-restore."), false),
            Confirm::Restore(b, _) => (b, t("Khôi phục bản sao lưu?"), t("DevSuite sẽ đóng rồi mở lại với cài đặt của bản này. Cài đặt hiện tại được giữ trong thư mục before-restore. Máy Linux và kết nối DB chỉ được thêm nếu máy này chưa có, không kèm mật khẩu."), false),
            Confirm::Delete(b) if !in_onedrive(&b.dir) => (b, t("Xoá bản sao lưu?"), t("Thư mục của bản này bị xoá hẳn, không vào Thùng rác."), true),
            Confirm::Delete(b) => (b, t("Xoá bản sao lưu?"), t("Thư mục của bản này bị xoá khỏi OneDrive. OneDrive còn giữ nó trong Thùng rác một thời gian."), true),
        };
        // Why there is nothing to restore: DevSuite would only close and open again as it was.
        let nothing = match &c {
            Confirm::Restore(_, Some(Ok(_))) => nothing_to_do(&self.changes),
            _ => None,
        };
        let some = nothing.is_none();
        let ok = can_confirm(&c, self.job.is_some()) && some;
        let lost = self.restoring() && !losses.is_empty();
        let mut act = 0u8;
        let r = egui::Modal::new(egui::Id::NULL.with("backup-confirm")).frame(egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18)).show(ctx, |ui| {
            // Narrower than the window, frame and margins included.
            ui.set_width(440.0f32.min(ctx.content_rect().width() - 80.0).max(200.0));
            ui.label(RichText::new(title).family(crate::theme::semibold()).size(16.0).color(p.fg));
            ui.add_space(6.0);
            let today = chrono::Local::now().date_naive();
            let what = match undone {
                Some(u) => restored_text(b, u, today),
                None => format!("{} · {}", nice_at(&b.at, today), details(b, b.machine == machine())),
            };
            ui.add(egui::Label::new(RichText::new(what).color(p.fg2)).wrap());
            ui.add_space(6.0);
            ui.add(egui::Label::new(RichText::new(text).size(12.5).color(p.fg3)).wrap());
            let wait = match &c {
                Confirm::Restore(_, None) => Some(t("Đang kiểm tra bản sao lưu…")),
                _ if staging => Some(t("Đang chuẩn bị khôi phục…")),
                _ => None,
            };
            match &c {
                _ if wait.is_some() => {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        kit::spinner(ui, 14.0, p.accent);
                        ui.label(RichText::new(wait.unwrap_or_default()).size(12.5).color(p.fg2));
                    });
                }
                Confirm::Restore(_, Some(Ok(s))) => {
                    ui.add_space(6.0);
                    ui.add(egui::Label::new(RichText::new(s).size(12.5).color(p.fg2)).wrap());
                    if !self.changes.is_empty() {
                        ui.add_space(4.0);
                        all_row(ui, p, &mut self.changes);
                        // What is left of a short window beside the texts and buttons.
                        let h = (ui.ctx().content_rect().height() - if losses.is_empty() { 384.0 } else { 500.0 }).clamp(84.0, 392.0);
                        egui::ScrollArea::vertical().id_salt("backup-changes").min_scrolled_height(h).max_height(h).show(ui, |ui| {
                            for c in &mut self.changes {
                                change_row(ui, p, c);
                            }
                        });
                    }
                }
                Confirm::Restore(_, Some(Err(e))) => {
                    ui.add_space(8.0);
                    error_line(ui, p, e, f32::INFINITY);
                }
                _ => {}
            }
            if ok && lost {
                ui.add_space(8.0);
                ui.add(egui::Label::new(RichText::new(t("Đóng bây giờ sẽ dừng việc đang chạy và bỏ thay đổi chưa lưu ở đây:")).size(12.5).color(kit::warn_text(p))).wrap());
                ui.add_space(4.0);
                egui::ScrollArea::vertical().id_salt("backup-losses").max_height(64.0).auto_shrink([false, true]).show(ui, |ui| {
                    for l in losses {
                        ui.add(egui::Label::new(RichText::new(l).size(12.5).color(p.fg)).wrap());
                    }
                });
            }
            ui.add_space(12.0);
            // A row of a set height: `with_layout` alone takes all the height the dialog had, and
            // centred the buttons in it with a gap above.
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 30.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut go = ui
                    .add_enabled_ui(ok, |ui| {
                        let restore = if undone == Some(false) { t("Hoàn tác và mở lại") } else { t("Khôi phục và mở lại") };
                        if danger {
                            kit::danger_btn(ui, p, "trash", t("Xoá"))
                        } else if lost {
                            kit::danger_btn(ui, p, "history", restore)
                        } else {
                            kit::primary_btn(ui, p, "history", restore)
                        }
                    })
                    .inner;
                if self.job.as_ref().is_some_and(|j| j.0 == Job::Make) {
                    go = go.on_disabled_hover_text(t("Đang sao lưu…"));
                } else if let Some(why) = nothing {
                    go = go.on_disabled_hover_text(why);
                }
                if ok && go.clicked() {
                    act = 1;
                }
                ui.add_enabled_ui(!staging, |ui| {
                    if kit::btn(ui, p, "", t("Huỷ")).clicked() {
                        act = 2;
                    }
                });
            });
        });
        // Escape or a click outside: cancel, except while the restore is being staged.
        if r.should_close() && act == 0 && !staging {
            act = 2;
        }
        match act {
            1 => match c {
                Confirm::Restore(b, _) => {
                    // Checked again on the worker: the backup may have changed since.
                    let dir = b.dir.clone();
                    let skip: Vec<String> = self.changes.iter().filter(|c| !c.on).map(|c| c.name.to_string()).collect();
                    self.job = Some((Job::Stage, spawn(ctx, move || stage_restore(&dir, &skip).map(|_| String::new()))));
                }
                Confirm::Delete(b) => {
                    self.confirm = None;
                    let root = self.root.clone();
                    self.job = Some((Job::Delete, spawn(ctx, move || delete_in(&root, &b).map(|_| tf(format!("Đã xoá bản sao lưu {}", b.at))))));
                }
            },
            2 => {
                self.confirm = None;
                // A check still running is dropped with its dialog.
                self.checking = None;
                self.comparing = None;
                self.changes.clear();
            }
            _ => {}
        }
        false
    }
}

/// The confirm button is live: a restore once its check passed, a delete always; never while
/// other backup work runs.
fn can_confirm(c: &Confirm, busy: bool) -> bool {
    !busy && !matches!(c, Confirm::Restore(_, None | Some(Err(_))))
}

/// Why a checked restore would change nothing: all the same (or only unreadable parts differ), or
/// every part left out.
fn nothing_to_do(changes: &[Change]) -> Option<&'static str> {
    if changes.iter().any(|c| c.on) {
        None
    } else if changes.iter().any(|c| !c.bad) {
        Some(t("Chọn ít nhất một mục để khôi phục"))
    } else {
        Some(t("Không có gì khác với cài đặt đã lưu trên máy này."))
    }
}

/// A backup's "%Y-%m-%d %H:%M" for reading: "Hôm nay 09:30", "Hôm qua 09:30", else as it is (also
/// what does not parse: the manifest is a file anyone can edit).
fn nice_at(at: &str, today: chrono::NaiveDate) -> String {
    let Ok(d) = chrono::NaiveDateTime::parse_from_str(at, "%Y-%m-%d %H:%M") else { return at.to_string() };
    match (today - d.date()).num_days() {
        0 => format!("{} {}", t("Hôm nay"), d.format("%H:%M")),
        1 => format!("{} {}", t("Hôm qua"), d.format("%H:%M")),
        _ => at.to_string(),
    }
}

/// "Đã khôi phục bản 2026-12-12 09:30 · PC-01 (Hôm nay 10:00)", for `last_restore`.
fn restored_text(b: &Backup, undone: bool, today: chrono::NaiveDate) -> String {
    let at = nice_at(&b.at, today);
    if undone {
        tf(format!("Đã hoàn tác bản {} ({})", b.machine, at))
    } else {
        tf(format!("Đã khôi phục bản {} ({})", b.machine, at))
    }
}

/// Ticks or clears every part that can be restored, over a line: taking one part out of twenty
/// would else need nineteen clicks.
fn all_row(ui: &mut egui::Ui, p: &Palette, changes: &mut [Change]) {
    let can = changes.iter().filter(|c| !c.bad).count();
    if can < 2 {
        return;
    }
    let on = changes.iter().filter(|c| c.on).count();
    let mut all = on == can;
    let text = RichText::new(format!("{} ({on}/{can})", t("Chọn tất cả"))).size(12.5).color(p.fg2);
    if ui.add(egui::Checkbox::new(&mut all, text).indeterminate(on > 0 && on < can)).changed() {
        // A half-full one ticks the rest first.
        set_all(changes, on < can);
    }
    let (line, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
    ui.painter().rect_filled(line, 0.0, p.border);
}

fn set_all(changes: &mut [Change], on: bool) {
    changes.iter_mut().filter(|c| !c.bad).for_each(|c| c.on = on);
}

/// One part of the comparison: tick, name, what differs.
fn change_row(ui: &mut egui::Ui, p: &Palette, c: &mut Change) {
    // Both cells as high as the row: a note centred in a lower one sat above its name.
    let h = ui.spacing().interact_size.y.max(26.0);
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), h), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        // Names in a column of their own, so the notes line up.
        let left = ui.cursor().left();
        ui.add_enabled(!c.bad, egui::Checkbox::new(&mut c.on, RichText::new(label(c.name)).size(12.5)));
        ui.add_space((left + 196.0 - ui.cursor().left()).max(0.0));
        // The reason names the file and is a sentence long: in the tooltip.
        let note = if c.bad { t("không đọc được").to_string() } else { plain_note(&c.note) };
        // Clear of the scroll bar.
        let shown = kit::elide(ui, &note, ui.available_width() - 12.0, 11.5);
        let r = ui.label(RichText::new(&shown).size(11.5).color(if c.bad { kit::bad_text(p) } else { p.fg3 }));
        if shown != c.note {
            r.on_hover_text(&c.note);
        }
    });
}

/// "PC-01 (máy này) · 7 file · 12.3 KB".
fn details(b: &Backup, here: bool) -> String {
    let mut info = b.machine.clone();
    if here {
        info = tf(format!("{info} (máy này)"));
    }
    if b.files == 0 {
        return format!("{info} · {}", t("không đọc được"));
    }
    format!("{info} · {}", tf(format!("{} file · {}", b.files, fmt_size(b.bytes))))
}

/// One backup: date over computer, files and size; restore and delete on the right. A restore
/// opens its dialog unchecked: the caller checks it in the background.
fn backup_row(ui: &mut egui::Ui, p: &Palette, b: &Backup, here: bool) -> Option<Confirm> {
    let w = ui.available_width().max(240.0);
    let (rect, row) = ui.allocate_exact_size(egui::vec2(w, 40.0), egui::Sense::hover());
    if ui.rect_contains_pointer(rect) {
        ui.painter().rect_filled(rect, 6.0, p.bg3);
    }
    let x = rect.left() + 8.0;
    let room = w - 88.0;
    let when = kit::elide(ui, &nice_at(&b.at, chrono::Local::now().date_naive()), room, 13.0);
    ui.painter().text(egui::pos2(x, rect.top() + 13.0), egui::Align2::LEFT_CENTER, when, egui::FontId::proportional(13.0), p.fg);
    let info = details(b, here);
    let shown = kit::elide(ui, &info, room, 11.5);
    if shown != info {
        row.on_hover_text(&info);
    }
    ui.painter().text(egui::pos2(x, rect.top() + 29.0), egui::Align2::LEFT_CENTER, shown, egui::FontId::proportional(11.5), if b.files == 0 { kit::bad_text(p) } else if here { p.fg2 } else { p.fg3 });
    // Clear of the scroll bar, which is 8 px wide under the pointer.
    let del = egui::Rect::from_center_size(egui::pos2(rect.right() - 26.0, rect.center().y), egui::vec2(24.0, 24.0));
    let res = del.translate(egui::vec2(-28.0, 0.0));
    let mut out = None;
    for (r, icon, tip, which) in [(res, "history", t("Khôi phục bản sao lưu này…"), 0), (del, "trash", t("Xoá bản sao lưu này…"), 1)] {
        let resp = ui.interact(r, ui.scope_id().with(("backup-row", &b.dir, which)), egui::Sense::click());
        let (h, _) = kit::anim(ui, &resp);
        if h > 0.0 {
            ui.painter().rect_filled(r, 6.0, kit::mix(p.bg3, crate::theme::bg4(p), h));
        }
        let col = if which == 1 { kit::mix(p.fg2, kit::RED, h) } else { kit::mix(p.fg2, p.accent, h) };
        crate::icons::paint(ui, r, icon, 15.0, col);
        kit::focus_ring(ui, p, &resp, r, 6.0);
        if resp.on_hover_text(tip).clicked() {
            out = Some(if which == 0 { Confirm::Restore(b.clone(), None) } else { Confirm::Delete(b.clone()) });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base(name: &str) -> PathBuf {
        let b = std::env::temp_dir().join(format!("devsuite-bk-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&b);
        b
    }

    #[test]
    fn lock_screen_sleeps_once_nothing_can_change() {
        // The Windows Hello check is out: look often, whatever the time.
        assert_eq!(locked_wait(None, Duration::ZERO), Some(Duration::from_millis(250)));
        assert_eq!(locked_wait(None, Duration::from_secs(600)), Some(Duration::from_millis(250)));
        // Just locked: watch for a late native window once a second.
        assert_eq!(locked_wait(Some(true), Duration::from_secs(2)), Some(Duration::from_secs(1)));
        assert_eq!(locked_wait(Some(false), Duration::from_secs(29)), Some(Duration::from_secs(1)));
        // Then only input and the Windows Hello answer wake it.
        assert_eq!(locked_wait(Some(true), LOCK_WATCH), None);
        assert_eq!(locked_wait(Some(false), Duration::from_secs(3600)), None);
    }

    #[test]
    fn idle_math() {
        assert!(idle_due(10 * 60_000, 0, 10));
        assert!(!idle_due(10 * 60_000 - 1, 0, 10));
        assert!(!idle_due(u64::MAX, 0, 0));
        // `last` after `now` (input counted this frame) is never idle.
        assert!(!idle_due(5, 10, 1));
        assert_eq!(input_at(5000, 4000), 4000);
        // The 32-bit tick wrapped since that input.
        assert_eq!(input_at((1u64 << 32) + 16, u32::MAX - 15), (1u64 << 32) + 16 - 32);
        // Input between the two reads: a tick just ahead of `now`.
        assert_eq!(input_at(5000, 5001), 5000);
    }

    #[test]
    fn names_and_rotation() {
        assert!(is_stamp("2026-12-12_093000"));
        assert!(is_stamp("2026-12-12_093000-2"));
        assert!(!is_stamp("2026-12-12_093000-"));
        assert!(!is_stamp("2026-12-12"));
        assert!(!is_stamp(".tmp-2026-12-12_093000"));
        assert!(!is_stamp("2026-12-12_0930ab"));
        let names = vec!["2026-01-03_000000".to_string(), "2026-01-01_000000".into(), "2026-01-02_000000".into(), "2026-01-02_000000-2".into()];
        assert_eq!(beyond_keep(names.clone(), 2), vec!["2026-01-02_000000".to_string(), "2026-01-01_000000".into()]);
        assert!(beyond_keep(names, 10).is_empty());
        assert_eq!(fmt_size(0), "0 B");
        assert_eq!(fmt_size(1023), "1023 B");
        assert_eq!(fmt_size(1536), "1.5 KB");
        assert_eq!(fmt_size(5 * 1024 * 1024), "5.0 MB");
        let now = chrono::NaiveDateTime::parse_from_str("2026-12-12 10:00", "%Y-%m-%d %H:%M").unwrap();
        assert!(is_recent("2026-12-12 09:30", now, 20));
        assert!(!is_recent("2026-12-11 13:00", now, 20));
        assert!(!is_recent("2026-12-14 10:00", now, 20));
        assert!(!is_recent("garbage", now, 20));
    }

    #[test]
    fn secrets_are_removed() {
        for k in ["password", "Password", "has_password", "passphrase", "secret", "sslpassword", "apiKey", "token", "privateKey", "pwd"] {
            assert!(secret_key(k), "{k}");
        }
        for k in ["private_key_path", "keyPath", "name", "host", "auth", "user"] {
            assert!(!secret_key(k), "{k}");
        }
        assert_eq!(redact_url("mongodb://bob:s3cr3t@db.local:27017/app?authSource=admin&password=x").as_deref(), Some("mongodb://bob@db.local:27017/app?authSource=admin"));
        assert_eq!(redact_url("redis://:pw@h:6379").as_deref(), Some("redis://@h:6379"));
        assert_eq!(redact_url("x://h/p?token=1").as_deref(), Some("x://h/p"));
        assert_eq!(redact_url("postgres://db/x"), None);
        assert_eq!(redact_url("https://h/a@b?q=1"), None);
        assert_eq!(redact_url("C:\\data"), None);
        let mut v = json!({ "version": 1, "connections": [{ "id": "a", "password": "enc:v1:xx", "has_password": true, "url": "mysql://u:p@h/db",
            "ssh": { "password": "p", "passphrase": "q", "private_key_path": "C:/k" }, "options": { "sslpassword": "s", "connect_timeout": "5" } }] });
        scrub(&mut v);
        let s = v.to_string();
        assert!(!s.contains("password") && !s.contains("passphrase") && !s.contains(":p@"), "{s}");
        assert!(s.contains("private_key_path") && s.contains("connect_timeout") && s.contains("mysql://u@h/db"), "{s}");
    }

    #[test]
    fn connection_strings_lose_their_passwords() {
        assert_eq!(redact_pairs("Server=h;Database=d;User Id=u;Password=p;").as_deref(), Some("Server=h;Database=d;User Id=u"));
        assert_eq!(redact_pairs("Driver={ODBC};PWD=x;UID=u").as_deref(), Some("Driver={ODBC};UID=u"));
        // A quoted value with ';' in it goes whole.
        assert_eq!(redact_pairs("Server=h;Password=\"a;b\";Encrypt=true").as_deref(), Some("Server=h;Encrypt=true"));
        // No piece of a quoted password survives: ';' and "name=" inside it, both quote kinds,
        // doubled quotes, ODBC braces, and an unclosed quote.
        assert_eq!(redact_pairs("Server=h;Password=\"a;b=c\";Encrypt=true").as_deref(), Some("Server=h;Encrypt=true"));
        assert_eq!(redact_pairs("Server=h;Password = 'x;y=z'';w=v';UID=u").as_deref(), Some("Server=h;UID=u"));
        assert_eq!(redact_pairs("Server=h;Password=\"a\"\";b=c\";UID=u").as_deref(), Some("Server=h;UID=u"));
        assert_eq!(redact_pairs("Driver={SQL Server};PWD={p;q=r}}s};UID=u").as_deref(), Some("Driver={SQL Server};UID=u"));
        assert_eq!(redact_pairs("Server=h;Password=\"a;b=c;UID=u").as_deref(), Some("Server=h"));
        // A quoted value that is not secret stays whole.
        assert_eq!(redact_pairs("Application Name=\"x;y=z\";Password=p").as_deref(), Some("Application Name=\"x;y=z\""));
        assert_eq!(split_pairs("A='1;2';B={3;4};C=5"), vec!["A='1;2'", "B={3;4}", "C=5"]);
        for leaked in ["b=c", "y=z", "q=r", "w=v"] {
            for s in ["Password=\"a;b=c\";X=1", "Pwd='x;y=z'';w=v'", "PWD={p;q=r}}s}"] {
                assert!(!redact_pairs(s).unwrap_or_default().contains(leaked), "{s}");
            }
        }
        // Nothing secret, URLs, prose, paths: unchanged.
        assert_eq!(redact_pairs("Server=h;Database=d"), None);
        assert_eq!(redact_pairs("https://h/tokens?x=1;y=2"), None);
        assert_eq!(redact_pairs("C:\\keys\\id_rsa"), None);
        assert_eq!(redact_pairs("if a=b; then the password check (x=1) runs"), None);
        let mut v = json!({ "id": "a", "dsn": "Data Source=srv;Initial Catalog=app;Pwd=hunter2" });
        scrub(&mut v);
        assert_eq!(v["dsn"], "Data Source=srv;Initial Catalog=app");
    }

    #[test]
    fn raw_password_characters_do_not_leak() {
        // '/', '?' and '#' in a password not percent-encoded.
        assert_eq!(redact_url("mysql://u:p/w?x#y@h:3306/db?password=1").as_deref(), Some("mysql://u@h:3306/db"));
        assert_eq!(redact_url("postgres://me:a/b@db/app").as_deref(), Some("postgres://me@db/app"));
        // A port, or IPv6, with an '@' further in the path: no password there.
        assert_eq!(redact_url("https://h:8080/a@b"), None);
        assert_eq!(redact_url("http://[::1]:80/a@b"), None);
        assert_eq!(redact_url("http://u:x/y"), None);
        // A connection string holding a URL still loses its password.
        assert_eq!(redact_pairs("Server=h;Url=http://x/y;Password=p").as_deref(), Some("Server=h;Url=http://x/y"));
        assert_eq!(redact_pairs("http://h/?a=1;password=2"), None);
    }

    #[test]
    fn odd_urls_lose_their_whole_password() {
        // Digits before a raw '/' are no port when an '@' follows; an '@' in the password.
        assert_eq!(redact_url("mysql://root:2024/abc@h:3306/db").as_deref(), Some("mysql://root@h:3306/db"));
        assert_eq!(redact_url("mysql://u:p@x/y@h/db").as_deref(), Some("mysql://u@h/db"));
        assert_eq!(redact_url("mysql://u:p?a=b@h/db").as_deref(), Some("mysql://u@h/db"));
        // An '@' in the query is not the authority's.
        assert_eq!(redact_url("postgres://db:5432/x?user=me@corp"), None);
        assert_eq!(redact_url("postgres://u:p@db/x?user=me@corp").as_deref(), Some("postgres://u@db/x?user=me@corp"));
        assert_eq!(redact_url("s3://bucket/a@b"), None);
        // Every URL of a list.
        assert_eq!(redact_url("https://u:p@h1:9200,https://u:S3@h2:9200").as_deref(), Some("https://u@h1:9200,https://u@h2:9200"));
        assert_eq!(redact_url("https://h1:9200, https://u:S3@h2:9200").as_deref(), Some("https://h1:9200, https://u@h2:9200"));
        assert_eq!(redact_url("https://h1/?token=x https://h2/").as_deref(), Some("https://h1/ https://h2/"));
        assert_eq!(redact_url("https://h1:9200,https://h2:9200/a@b"), None);
        // "://" in a password starts no other URL.
        assert_eq!(redact_url("mysql://u:p://x@h/db").as_deref(), Some("mysql://u@h/db"));
        assert_eq!(redact_url("mysql://u:p,x://y@h/db").as_deref(), Some("mysql://u@h/db"));
    }

    #[test]
    fn pairs_after_a_url_lose_their_passwords() {
        let is = |s: &str, want: &str| assert_eq!(redact_url(s).as_deref().unwrap_or(s), want, "{s}");
        is("jdbc:sqlserver://h;user=u;password=p", "jdbc:sqlserver://h;user=u");
        is("jdbc:sqlserver://h\\sql:1433;databaseName=d;Pwd=p;encrypt=true;", "jdbc:sqlserver://h\\sql:1433;databaseName=d;encrypt=true;");
        is("jdbc:sqlserver://h;pass=p;secret=s;trustStorePassword=t;user=u", "jdbc:sqlserver://h;user=u");
        is("sqlserver://h:1433;password=p", "sqlserver://h:1433");
        // Values in braces, and anything at all in a password.
        is("jdbc:sqlserver://h;password={a;b=c}}d;e};user=u", "jdbc:sqlserver://h;user=u");
        is("jdbc:sqlserver://h:1433;user=u;password=p@x/y?z=1&w#q", "jdbc:sqlserver://h:1433;user=u");
        is("jdbc:sqlserver://h1:1,h2:2;password=p@x;user=u", "jdbc:sqlserver://h1:1,h2:2;user=u");
        is("jdbc:sqlserver://h;password=a://b;user=u", "jdbc:sqlserver://h;user=u");
        is("jdbc:sqlserver://h;password=a;https://b;user=u", "jdbc:sqlserver://h;user=u");
        // The other rules still hold next to them.
        is("jdbc:x://u:p@h/db;password=q;ssl=1", "jdbc:x://u@h/db;ssl=1");
        is("jdbc:x://h;proxy=http://u:p@proxy:80;ssl=1", "jdbc:x://h;proxy=http://u@proxy:80;ssl=1");
        is("http://h/p;v=1?x=1&password=z", "http://h/p;v=1?x=1");
        is("http://h/?a=1;password=2&b=3", "http://h/?a=1&b=3");
        is("http://h/?a[password]=1&b=2", "http://h/?b=2");
        is("mysql://u:p;a=b@h/db", "mysql://u@h/db");
        is("mysql://root:2024;a=b@h/db", "mysql://root@h/db");
        is("mysql://u:p@x;a=b@h/db", "mysql://u@h/db");
        // Nothing secret: unchanged.
        for s in ["jdbc:sqlserver://h:1433;user=me@corp;applicationName={a;b};", "jdbc:sqlserver://h;authentication=SqlPassword", "https://h/a;b?x=1;y=2", "https://h/a;v=1/b?", "https://h1;https://h2/?a=b", "https://h/ ; see notes"] {
            assert_eq!(redact_url(s), None, "{s}");
        }
        let mut v = json!({ "url": "jdbc:sqlserver://h;user=u;password=p" });
        scrub(&mut v);
        assert_eq!(v["url"], "jdbc:sqlserver://h;user=u");
    }

    #[test]
    fn a_restore_keeps_the_lock_settings_of_this_pc() {
        let base = base("lock");
        let (data, root, strata) = (base.join("data"), base.join("od"), base.join("strata.json"));
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("native.json"), r#"{"preset":"dark","lock_on_start":true,"lock_idle":5}"#).unwrap();
        let dir = make_in(&root, &data, &strata, "PC1", "2026-12-12_093000", "2026-12-12 09:30", None).unwrap();
        let restored = |name: &str, own: Option<&str>| {
            let other = base.join(name);
            std::fs::create_dir_all(&other).unwrap();
            if let Some(own) = own {
                std::fs::write(other.join("native.json"), own).unwrap();
            }
            restore(&dir, &other, &other.join("strata.json")).unwrap();
            json_of(&other.join("native.json"))
        };
        assert_eq!(restored("off", Some(r#"{"preset":"white","lock_on_start":false,"lock_idle":0}"#)), json!({ "preset": "dark", "lock_on_start": false, "lock_idle": 0 }));
        assert_eq!(restored("none", None), json!({ "preset": "dark" }));
        assert_eq!(restored("broken", Some("{")), json!({ "preset": "dark" }));
        // Nothing but the lock differs: nothing to restore.
        std::fs::write(data.join("native.json"), r#"{"preset":"dark","lock_on_start":false}"#).unwrap();
        assert!(check(&dir, &data, &strata).1.is_empty());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn unsaved_texts_stay_on_this_pc() {
        let base = base("drafts");
        let (data, root, strata) = (base.join("data"), base.join("od"), base.join("strata.json"));
        std::fs::create_dir_all(&data).unwrap();
        let (code, git) = (data.join(CODE), data.join(GIT));
        std::fs::write(&code, r#"{"font":12,"tabs":["a"],"drafts":[{"path":"a","text":"PASS=S3cret"}]}"#).unwrap();
        std::fs::write(&git, r#"{"recent":["r"],"drafts":{"r":{"summary":"S3cret"}}}"#).unwrap();
        let dir = make_in(&root, &data, &strata, "PC1", "2026-12-12_093000", "2026-12-12 09:30", None).unwrap();
        for f in [CODE, GIT] {
            let text = std::fs::read_to_string(dir.join(f)).unwrap();
            assert!(!text.contains("S3cret") && !text.contains("drafts"), "{text}");
        }
        // Leaving them out is no difference.
        assert!(check(&dir, &data, &strata).1.is_empty());
        // Typed since: kept by a restore, with the tabs they belong to, also from an older backup
        // that still holds drafts.
        std::fs::write(dir.join(CODE), r#"{"font":12,"tabs":["a"],"drafts":[{"text":"old"}]}"#).unwrap();
        std::fs::write(&code, r#"{"font":14,"tabs":["b"],"drafts":[{"path":"b","text":"new"}]}"#).unwrap();
        std::fs::write(&git, r#"{"recent":[],"drafts":{"r":{"summary":"now"}}}"#).unwrap();
        restore(&dir, &data, &strata).unwrap();
        assert_eq!(json_of(&code), json!({ "font": 12, "tabs": ["b"], "drafts": [{ "path": "b", "text": "new" }] }));
        assert_eq!(json_of(&git), json!({ "recent": ["r"], "drafts": { "r": { "summary": "now" } } }));
        // And by undoing it.
        std::fs::write(&code, r#"{"font":12,"tabs":["c"],"drafts":[{"path":"c","text":"newest"}]}"#).unwrap();
        let (last, _) = last_restore(&data, chrono::Local::now().naive_local()).unwrap();
        restore(&last.dir, &data, &strata).unwrap();
        assert_eq!(json_of(&code), json!({ "font": 14, "tabs": ["c"], "drafts": [{ "path": "c", "text": "newest" }] }));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn undoing_a_restore_leaves_the_lock_on() {
        let base = base("undo-lock");
        let (data, root, strata) = (base.join("data"), base.join("od"), base.join("strata.json"));
        std::fs::create_dir_all(&data).unwrap();
        let (file, cmds) = (data.join("native.json"), data.join(LINUX_CMDS));
        std::fs::write(&file, r#"{"preset":"dark"}"#).unwrap();
        std::fs::write(&cmds, r#"{"snippets":[1]}"#).unwrap();
        let dir = make_in(&root, &data, &strata, "PC1", "2026-12-12_093000", "2026-12-12 09:30", None).unwrap();
        std::fs::write(&file, r#"{"preset":"white","lock_on_start":false,"lock_idle":0}"#).unwrap();
        // This one was not here before the restore.
        std::fs::remove_file(&cmds).unwrap();
        restore(&dir, &data, &strata).unwrap();
        assert_eq!(json_of(&file), json!({ "preset": "dark", "lock_on_start": false, "lock_idle": 0 }));
        std::fs::write(&file, r#"{"preset":"dark","lock_on_start":true,"lock_idle":5}"#).unwrap();
        std::fs::write(&cmds, r#"{"snippets":[1],"history":{"h":["df"]}}"#).unwrap();
        let (last, _) = last_restore(&data, chrono::Local::now().naive_local()).unwrap();
        restore(&last.dir, &data, &strata).unwrap();
        assert_eq!(json_of(&file), json!({ "preset": "white", "lock_on_start": true, "lock_idle": 5 }));
        assert_eq!(json_of(&cmds), json!({ "history": { "h": ["df"] } }));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn only_own_fields_with_something_in_them_outlive_their_file() {
        assert_eq!(own_part("native.json", Some(&json!({ "preset": "dark", "lock_on_start": false, "lock_idle": 0 }))), None);
        assert_eq!(own_part("native.json", Some(&json!({ "preset": "dark", "lock_idle": 5 }))), Some(json!({ "lock_idle": 5 })));
        assert_eq!(own_part(CODE, Some(&json!({ "tabs": ["a"], "drafts": [] }))), None);
        assert_eq!(own_part(CODE, Some(&json!({ "tabs": ["a"], "drafts": [1], "font": 12 }))), Some(json!({ "tabs": ["a"], "drafts": [1] })));
        assert_eq!(own_part("native-tb-notes.json", Some(&json!({ "notes": [1] }))), None);
        assert_eq!(own_part(CODE, None), None);
    }

    #[test]
    fn a_chosen_folder_gets_one_backup_folder() {
        assert_eq!(folder_in(Path::new("usb")), Path::new("usb").join(FOLDER));
        assert_eq!(folder_in(&Path::new("usb").join(FOLDER)), Path::new("usb").join(FOLDER));
    }

    #[test]
    fn commands_run_on_servers_stay_on_this_pc() {
        let base = base("cmds");
        let (data, root, strata) = (base.join("data"), base.join("od"), base.join("strata.json"));
        std::fs::create_dir_all(&data).unwrap();
        let file = data.join(LINUX_CMDS);
        std::fs::write(&file, r#"{"snippets":[{"name":"n","cmd":"uptime"}],"history":{"h1":["mysql -pS3cret"]}}"#).unwrap();
        let dir = make_in(&root, &data, &strata, "PC1", "2026-12-12_093000", "2026-12-12 09:30", None).unwrap();
        let backed = std::fs::read_to_string(dir.join(LINUX_CMDS)).unwrap();
        assert!(!backed.contains("S3cret") && !backed.contains("history") && backed.contains("uptime"), "{backed}");
        // The history left out is no difference, and a restore does not wipe it.
        assert!(check(&dir, &data, &strata).1.is_empty());
        std::fs::write(&file, r#"{"snippets":[],"history":{"h1":["df"]}}"#).unwrap();
        restore(&dir, &data, &strata).unwrap();
        assert_eq!(json_of(&file), json!({ "snippets": [{ "name": "n", "cmd": "uptime" }], "history": { "h1": ["df"] } }));
        // An older backup still holds one: it is not taken over.
        std::fs::write(dir.join(LINUX_CMDS), r#"{"snippets":[],"history":{"h1":["old"]}}"#).unwrap();
        restore(&dir, &data, &strata).unwrap();
        assert_eq!(json_of(&file), json!({ "snippets": [], "history": { "h1": ["df"] } }));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_failed_restore_leaves_the_one_before_it_undoable() {
        let base = base("failed-second");
        let (data, keep) = (base.join("data"), base.join("data").join("before-restore"));
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("native.json"), "1").unwrap();
        let w = |name: &str, to: &str, bytes: &str| Write { to: data.join(to), bytes: Some(bytes.into()), name: name.into(), added: vec![], removed: vec![], note: String::new() };
        let first = apply(&Plan { writes: vec![w("native.json", "native.json", "2")] }, &keep, "A", false).unwrap().unwrap();
        // The second file cannot be put in: a folder with something in it has its name.
        std::fs::create_dir_all(data.join("taken").join("x")).unwrap();
        let e = apply(&Plan { writes: vec![w("native.json", "native.json", "3"), w("native-git.json", "taken", "3")] }, &keep, "B", false).unwrap_err();
        assert!(!e.contains("before-restore"), "{e}");
        assert_eq!(std::fs::read_to_string(data.join("native.json")).unwrap(), "2");
        let last = last_restore(&data, chrono::Local::now().naive_local()).unwrap().0;
        assert_eq!((last.dir, last.machine.as_str()), (first, "A"));
        assert_eq!(std::fs::read_dir(&keep).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn custom_themes_go_along() {
        let base = base("themes");
        let (data, root, strata) = (base.join("data"), base.join("od"), base.join("strata").join("connections.json"));
        seed(&data, &strata);
        std::fs::write(data.join("native-themes.json"), r#"{"themes":[{"name":"Mine"}]}"#).unwrap();
        let dir = make_in(&root, &data, &strata, "PC1", "2026-12-12_093000", "2026-12-12 09:30", None).unwrap();
        assert!(read_manifest(&dir).unwrap().files.iter().any(|f| f == "native-themes.json"));
        let other = base.join("other");
        std::fs::create_dir_all(&other).unwrap();
        restore(&dir, &other, &other.join("strata.json")).unwrap();
        assert!(std::fs::read_to_string(other.join("native-themes.json")).unwrap().contains("Mine"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_backup_made_while_listing_is_listed_again() {
        let base = base("again");
        let ctx = egui::Context::default();
        let mut panel = BackupPanel { root: base.clone(), ..Default::default() };
        let (ltx, lrx) = channel();
        panel.listing = Some(lrx);
        let (jtx, jrx) = channel();
        jtx.send(Ok("ok".to_string())).unwrap();
        panel.job = Some((Job::Make, jrx));
        panel.poll(&ctx);
        assert!(panel.again && panel.job.is_none());
        // The listing that may have missed it ends: another starts.
        ltx.send((base.clone(), vec![])).unwrap();
        panel.poll(&ctx);
        assert!(!panel.again && panel.listing.is_some() && panel.loaded);
    }

    #[test]
    fn dates_are_said_the_short_way() {
        let day = |d| chrono::NaiveDate::from_ymd_opt(2026, 3, d).unwrap();
        assert_eq!(nice_at("2026-03-02 09:30", day(2)), format!("{} 09:30", t("Hôm nay")));
        assert_eq!(nice_at("2026-02-28 23:59", day(1)), format!("{} 23:59", t("Hôm qua")));
        assert_eq!(nice_at("2026-02-27 09:30", day(1)), "2026-02-27 09:30");
        // Tomorrow (a clock changed) and nonsense are left alone.
        assert_eq!(nice_at("2026-03-03 09:30", day(2)), "2026-03-03 09:30");
        assert_eq!(nice_at("hôm nào", day(2)), "hôm nào");
        let at = day(1).and_hms_opt(18, 5, 0).unwrap();
        assert_eq!(locked_at(at, day(1).and_hms_opt(23, 0, 0).unwrap()), "18:05");
        assert_eq!(locked_at(at, day(2).and_hms_opt(8, 0, 0).unwrap()), "18:05 01/03/2026");
    }

    #[test]
    fn missing_hello_is_checked_again_at_most_once_a_minute() {
        assert!(recheck_due(5, 0));
        assert!(!recheck_due(1_000 + RECHECK_MS - 1, 1_000));
        assert!(recheck_due(1_000 + RECHECK_MS, 1_000));
        // A clock read before the last re-check (another thread) never counts as due.
        assert!(!recheck_due(500, 1_000));
    }

    #[test]
    fn merge_adds_only_missing() {
        let mut ours = vec![json!({ "id": "a", "name": "mine" })];
        let n = merge_by_id(&mut ours, &[json!({ "id": "a", "name": "theirs" }), json!({ "id": "b" }), json!({ "name": "no id" })]);
        assert_eq!(n, 1);
        assert_eq!(ours.len(), 2);
        assert_eq!(ours[0]["name"], "mine");
    }

    /// Writes this PC's data: settings, a host with a DPAPI secret, a connection with a password.
    fn seed(data: &Path, strata: &Path) {
        std::fs::create_dir_all(data.join("linux")).unwrap();
        std::fs::create_dir_all(strata.parent().unwrap()).unwrap();
        std::fs::write(data.join("native.json"), r#"{"preset":"dark"}"#).unwrap();
        std::fs::write(data.join("native-git.json"), "{ broken").unwrap();
        std::fs::write(data.join(HOSTS), r#"[{"id":"h1","name":"web","host":"10.0.0.1","user":"root","secret":"01000000d08c9ddf"}]"#).unwrap();
        std::fs::write(strata, r#"{"version":1,"connections":[{"id":"a","name":"A","kind":"mysql","password":"enc:v1:xx","has_password":true,"ssh":{"password":"p"}}]}"#).unwrap();
    }

    #[test]
    fn backup_and_restore() {
        let base = base("rt");
        let (data, root, strata) = (base.join("data"), base.join("od"), base.join("strata").join("connections.json"));
        seed(&data, &strata);
        let dir = make_in(&root, &data, &strata, "PC1", "2026-12-12_093000", "2026-12-12 09:30", None).unwrap();
        // No secret leaves the PC; the broken file is left out instead of copied.
        let conns = std::fs::read_to_string(dir.join(STRATA)).unwrap();
        assert!(!conns.contains("password") && conns.contains("\"A\""), "{conns}");
        let hosts = std::fs::read_to_string(dir.join(HOSTS_BAK)).unwrap();
        assert!(!hosts.contains("secret") && hosts.contains("web"), "{hosts}");
        assert!(!dir.join(HOSTS).exists() && !dir.join("native-git.json").exists());
        let all = list(&root);
        assert_eq!(all.len(), 1);
        assert_eq!((all[0].machine.as_str(), all[0].files), ("PC1", 3));
        assert!(all[0].bytes > 0);

        // Another computer: its own host and settings.
        let other = base.join("other");
        let ostrata = other.join("strata.json");
        std::fs::create_dir_all(other.join("linux")).unwrap();
        std::fs::write(other.join("native.json"), r#"{"preset":"white"}"#).unwrap();
        std::fs::write(other.join(HOSTS), r#"[{"id":"h9","name":"db","secret":"abcd"}]"#).unwrap();
        let note = restore(&dir, &other, &ostrata).unwrap();
        assert!(note.contains("1 file") && note.contains("1 máy") && note.contains("1 kết nối"), "{note}");
        assert!(std::fs::read_to_string(other.join("native.json")).unwrap().contains("dark"));
        let h: Value = serde_json::from_str(&std::fs::read_to_string(other.join(HOSTS)).unwrap()).unwrap();
        assert_eq!(h.as_array().unwrap().len(), 2);
        // Its own host keeps its secret; the added one comes without.
        assert_eq!(h[0]["secret"], "abcd");
        assert!(h[1].get("secret").is_none());
        assert!(std::fs::read_to_string(&ostrata).unwrap().contains("\"a\""));
        // The replaced files were kept.
        let kept = std::fs::read_dir(other.join("before-restore")).unwrap().next().unwrap().unwrap().path();
        assert!(std::fs::read_to_string(kept.join("native.json")).unwrap().contains("white"));
        assert!(std::fs::read_to_string(kept.join(HOSTS)).unwrap().contains("h9"));
        // Again: nothing doubles.
        restore(&dir, &other, &ostrata).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&ostrata).unwrap()).unwrap();
        assert_eq!(v["connections"].as_array().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn secret_profile_variables_are_left_out_of_backups() {
        let text = "# tools\nGITHUB_TOKEN=ghp_abc\nRUST_LOG=debug\n  DB_PASSWORD = hunter2\nPROXY=http://u:pw@proxy:8080\nGIT_AUTHOR_NAME=Me\nPATH=C:\\bin";
        let out = scrub_env_text(text);
        assert!(!out.contains("ghp_abc") && !out.contains("hunter2") && !out.contains("u:pw"), "{out}");
        assert!(out.contains("RUST_LOG=debug") && out.contains("GIT_AUTHOR_NAME=Me") && out.contains("PATH=C:\\bin") && out.contains("# tools"));
        assert!(out.contains(&format!("# GITHUB_TOKEN={ENV_LEFT_OUT}")) && out.contains(&format!("# DB_PASSWORD={ENV_LEFT_OUT}")));
        assert_eq!(left_out_name(&format!("# PROXY={ENV_LEFT_OUT}")), Some("PROXY"));
        assert_eq!(left_out_name("# just a comment"), None);
        // Back on this PC: this PC's values return; a variable it does not have stays a comment.
        let (back, n) = unscrub_env_text(&out, "GITHUB_TOKEN=ghp_new\nDB_PASSWORD=pw2");
        assert_eq!(n, 2);
        assert!(back.contains("GITHUB_TOKEN=ghp_new") && back.contains("DB_PASSWORD=pw2") && back.contains(&format!("# PROXY={ENV_LEFT_OUT}")), "{back}");
    }

    #[test]
    fn terminal_backup_and_restore_keep_variables_on_this_pc() {
        let base = base("term");
        let (data, root, strata) = (base.join("data"), base.join("od"), base.join("strata").join("connections.json"));
        seed(&data, &strata);
        let term = json!({ "font": 13.0, "profile": "pwsh", "custom": [
            { "key": "c1", "name": "Dev", "exe": "pwsh.exe", "args": "", "dir": "", "env": "API_TOKEN=s3cret\nMODE=dev" },
            { "key": "c2", "name": "Plain", "exe": "cmd.exe", "args": "", "dir": "", "env": "" }
        ]});
        std::fs::write(data.join(TERMINAL), pretty(&term)).unwrap();
        let dir = make_in(&root, &data, &strata, "PC1", "2026-12-12_093000", "2026-12-12 09:30", None).unwrap();
        let backed = std::fs::read_to_string(dir.join(TERMINAL)).unwrap();
        assert!(!backed.contains("s3cret") && backed.contains("MODE=dev") && backed.contains(ENV_LEFT_OUT), "{backed}");

        // Restored on this PC (the value changed since): this PC's value is kept.
        let mut now = term.clone();
        now["custom"][0]["env"] = json!("API_TOKEN=newer\nMODE=old");
        std::fs::write(data.join(TERMINAL), pretty(&now)).unwrap();
        restore(&dir, &data, &strata).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(data.join(TERMINAL)).unwrap()).unwrap();
        assert_eq!(v["custom"][0]["env"], "API_TOKEN=newer\nMODE=dev");

        // On a PC without that profile: the variable stays out, as a comment naming it.
        let other = base.join("other");
        std::fs::create_dir_all(&other).unwrap();
        restore(&dir, &other, &other.join("strata.json")).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(other.join(TERMINAL)).unwrap()).unwrap();
        assert_eq!(v["custom"][0]["env"], format!("# API_TOKEN={ENV_LEFT_OUT}\nMODE=dev"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn bad_backups_change_nothing() {
        let base = base("bad");
        let (data, root, strata) = (base.join("data"), base.join("od"), base.join("strata").join("connections.json"));
        seed(&data, &strata);
        let dir = make_in(&root, &data, &strata, "PC1", "2026-12-12_093000", "2026-12-12 09:30", None).unwrap();
        let other = base.join("other");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("native.json"), r#"{"preset":"white"}"#).unwrap();
        let ostrata = other.join("strata.json");
        // A listed file not synced yet.
        std::fs::remove_file(dir.join(HOSTS_BAK)).unwrap();
        assert!(restore(&dir, &other, &ostrata).is_err());
        // A damaged file.
        std::fs::write(dir.join(HOSTS_BAK), "[").unwrap();
        assert!(restore(&dir, &other, &ostrata).is_err());
        // A newer format.
        std::fs::write(dir.join(HOSTS_BAK), "[]").unwrap();
        let m = std::fs::read_to_string(dir.join(MANIFEST)).unwrap().replace("\"version\": 2", "\"version\": 99");
        std::fs::write(dir.join(MANIFEST), m).unwrap();
        assert!(restore(&dir, &other, &ostrata).is_err());
        // Nothing was touched.
        assert!(std::fs::read_to_string(other.join("native.json")).unwrap().contains("white"));
        assert!(!other.join("before-restore").exists() && !ostrata.exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn rotation_and_delete() {
        let base = base("rot");
        let (data, root, strata) = (base.join("data"), base.join("od"), base.join("strata").join("connections.json"));
        seed(&data, &strata);
        let first = make_in(&root, &data, &strata, "PC1", "2026-01-01_000000", "2026-01-01 00:00", None).unwrap();
        for i in 1..=KEEP + 2 {
            // The oldest is waiting to be restored: it stays.
            make_in(&root, &data, &strata, "PC1", &format!("2026-01-01_0000{i:02}"), "2026-01-01 00:00", Some(&first)).unwrap();
        }
        let mine = list(&root);
        assert_eq!(mine.len(), KEEP + 1);
        assert!(mine.iter().any(|b| b.dir == first));
        // Same second: a second folder, not an overwrite.
        let a = make_in(&root, &data, &strata, "PC2", "2026-01-02_000000", "2026-01-02 00:00", None).unwrap();
        let b = make_in(&root, &data, &strata, "PC2", "2026-01-02_000000", "2026-01-02 00:00", None).unwrap();
        assert_ne!(a, b);
        // A folder without manifest is no backup.
        std::fs::create_dir_all(root.join("PC2").join("2026-01-03_000000")).unwrap();
        assert_eq!(list(&root).iter().filter(|x| x.machine == "PC2").count(), 2);
        let bk = list(&root).into_iter().find(|x| x.dir == a).unwrap();
        delete_in(&root, &bk).unwrap();
        assert!(!a.exists());
        let fake = Backup { dir: base.join("data"), machine: String::new(), at: String::new(), files: 0, bytes: 0 };
        assert!(delete_in(&root, &fake).is_err());
        assert!(data.join("native.json").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn lock_never_waits_and_never_opens_up() {
        // A request while the check runs locks at once, provisionally.
        assert_eq!(on_request(None), Engage::Provisional);
        assert_eq!(on_request(Some(true)), Engage::Strict);
        assert_eq!(on_request(Some(false)), Engage::Refuse);
        // The automatic prompt waits for a known-good Windows Hello, the focus, and asks once.
        assert!(auto_ask(false, false, true, Some(true)));
        assert!(!auto_ask(false, false, true, None));
        assert!(!auto_ask(false, false, true, Some(false)));
        assert!(!auto_ask(true, false, true, Some(true)));
        assert!(!auto_ask(false, true, true, Some(true)));
        assert!(!auto_ask(false, false, false, Some(true)));
    }

    fn fake(dir: &str) -> Backup {
        Backup { dir: PathBuf::from(dir), machine: "PC1".into(), at: "2026-12-12 09:30".into(), files: 1, bytes: 1 }
    }

    #[test]
    fn confirm_waits_for_the_check() {
        let b = fake("x");
        assert!(!can_confirm(&Confirm::Restore(b.clone(), None), false));
        assert!(!can_confirm(&Confirm::Restore(b.clone(), Some(Err("bad".into()))), false));
        assert!(can_confirm(&Confirm::Restore(b.clone(), Some(Ok("ok".into()))), false));
        assert!(!can_confirm(&Confirm::Restore(b.clone(), Some(Ok("ok".into()))), true));
        assert!(can_confirm(&Confirm::Delete(b.clone()), false));
        assert!(!can_confirm(&Confirm::Delete(b), true));
    }

    #[test]
    fn panel_lists_in_the_background() {
        let base = base("panel");
        let (data, root, strata) = (base.join("data"), base.join("od"), base.join("strata").join("connections.json"));
        seed(&data, &strata);
        make_in(&root, &data, &strata, "PC1", "2026-12-12_093000", "2026-12-12 09:30", None).unwrap();
        let ctx = egui::Context::default();
        let mut panel = BackupPanel { root: root.clone(), ..Default::default() };
        panel.refresh(&ctx);
        // A second refresh while one runs starts nothing new.
        panel.refresh(&ctx);
        let start = Instant::now();
        while !panel.loaded && start.elapsed() < Duration::from_secs(20) {
            panel.poll(&ctx);
            std::thread::yield_now();
        }
        assert!(panel.loaded && panel.listing.is_none());
        assert_eq!(panel.list.len(), 1);
        assert_eq!(panel.list[0].machine, "PC1");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn panel_takes_worker_results() {
        let ctx = egui::Context::default();
        // A list of a root no longer shown is dropped.
        let mut panel = BackupPanel { root: PathBuf::from("B"), ..Default::default() };
        let (tx, rx) = channel();
        tx.send((PathBuf::from("A"), vec![fake("A/PC1/2026-12-12_093000")])).unwrap();
        panel.listing = Some(rx);
        assert!(!panel.poll(&ctx));
        assert!(panel.list.is_empty() && !panel.loaded && panel.listing.is_none());

        // A check answers only its own dialog.
        panel.confirm = Some(Confirm::Restore(fake("d1"), None));
        let (tx, rx) = channel();
        tx.send((PathBuf::from("d2"), Ok("other".to_string()))).unwrap();
        panel.checking = Some(rx);
        panel.poll(&ctx);
        assert!(matches!(&panel.confirm, Some(Confirm::Restore(_, None))));
        let (tx, rx) = channel();
        tx.send((PathBuf::from("d1"), Ok("fine".to_string()))).unwrap();
        panel.checking = Some(rx);
        panel.poll(&ctx);
        assert!(matches!(&panel.confirm, Some(Confirm::Restore(_, Some(Ok(s)))) if s == "fine"));
        // A check whose worker died is an error, not a spinner forever.
        panel.confirm = Some(Confirm::Restore(fake("d1"), None));
        let (tx, rx) = channel::<(PathBuf, Result<String, String>)>();
        drop(tx);
        panel.checking = Some(rx);
        panel.poll(&ctx);
        assert!(matches!(&panel.confirm, Some(Confirm::Restore(_, Some(Err(_))))));

        // A staged restore restarts the app; a failed one closes the dialog.
        let (tx, rx) = channel();
        tx.send(Ok(String::new())).unwrap();
        panel.job = Some((Job::Stage, rx));
        assert!(panel.poll(&ctx));
        assert!(panel.confirm.is_none() && panel.job.is_none());
        panel.confirm = Some(Confirm::Restore(fake("d1"), Some(Ok("fine".into()))));
        let (tx, rx) = channel();
        tx.send(Err("no".to_string())).unwrap();
        panel.job = Some((Job::Stage, rx));
        assert!(!panel.poll(&ctx));
        assert!(panel.confirm.is_none() && panel.job.is_none());
        // A backup worker that died frees the button.
        let (tx, rx) = channel::<Result<String, String>>();
        drop(tx);
        panel.job = Some((Job::Make, rx));
        assert!(!panel.poll(&ctx));
        assert!(panel.job.is_none());
        // Still working: nothing changes.
        let (_tx, rx) = channel::<Result<String, String>>();
        panel.job = Some((Job::Make, rx));
        assert!(!panel.poll(&ctx));
        assert!(panel.job.is_some());
    }

    fn at(s: &str) -> chrono::NaiveDateTime {
        chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").unwrap()
    }

    fn json_of(p: &Path) -> Value {
        serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap()
    }

    #[test]
    fn a_restore_can_be_undone_and_redone() {
        let base = base("undo");
        let (data, root, strata) = (base.join("data"), base.join("od"), base.join("strata").join("connections.json"));
        seed(&data, &strata);
        std::fs::write(data.join("native-tb-notes.json"), r#"{"notes":[1,2]}"#).unwrap();
        std::fs::write(data.join(DB_ENV), r#"{"a":"prod"}"#).unwrap();
        let dir = make_in(&root, &data, &strata, "PC1", "2026-12-12_093000", "2026-12-12 09:30", None).unwrap();
        // Another PC, with its own of everything but notes.
        let other = base.join("other");
        let ostrata = other.join("strata.json");
        std::fs::create_dir_all(other.join("linux")).unwrap();
        std::fs::write(other.join("native.json"), r#"{"preset":"white"}"#).unwrap();
        std::fs::write(other.join(HOSTS), r#"[{"id":"h9","name":"db","secret":"abcd"}]"#).unwrap();
        std::fs::write(other.join(DB_ENV), r#"{"z":"prod"}"#).unwrap();
        restore(&dir, &other, &ostrata).unwrap();
        // A production mark of this PC survives, the backup's is added.
        assert_eq!(json_of(&other.join(DB_ENV)), json!({ "a": "prod", "z": "prod" }));
        assert!(other.join("native-tb-notes.json").is_file());

        // A host added after the restore is not lost by undoing it.
        let mut hosts = json_of(&other.join(HOSTS));
        hosts.as_array_mut().unwrap().push(json!({ "id": "h10", "name": "later" }));
        std::fs::write(other.join(HOSTS), pretty(&hosts)).unwrap();
        let now = chrono::Local::now().naive_local();
        let (last, undone) = last_restore(&other, now).unwrap();
        assert!(!undone);
        assert_eq!(last.machine, "2026-12-12 09:30 · PC1");
        restore(&last.dir, &other, &ostrata).unwrap();
        assert_eq!(json_of(&other.join("native.json")), json!({ "preset": "white" }));
        assert!(!other.join("native-tb-notes.json").exists());
        assert_eq!(json_of(&other.join(DB_ENV)), json!({ "z": "prod" }));
        let h = json_of(&other.join(HOSTS));
        assert_eq!(h.as_array().unwrap().iter().map(|x| x["id"].as_str().unwrap()).collect::<Vec<_>>(), ["h9", "h10"]);
        assert_eq!(h[0]["secret"], "abcd");
        assert!(json_of(&ostrata)["connections"].as_array().unwrap().is_empty());

        // The undo can be undone: the backup's settings, host and connection are back.
        let (last, undone) = last_restore(&other, now).unwrap();
        assert!(undone);
        restore(&last.dir, &other, &ostrata).unwrap();
        assert_eq!(json_of(&other.join("native.json")), json!({ "preset": "dark" }));
        assert_eq!(json_of(&other.join("native-tb-notes.json")), json!({ "notes": [1, 2] }));
        assert_eq!(json_of(&other.join(HOSTS)).as_array().unwrap().len(), 3);
        assert_eq!(json_of(&ostrata)["connections"][0]["id"], "a");
        assert!(!last_restore(&other, now).unwrap().1);
        // Too long ago: no longer offered.
        assert!(last_restore(&other, now + chrono::Duration::days(8)).is_none());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn undoing_a_restore_keeps_marks_and_searches_changed_since() {
        let base = base("undo-changed");
        let (data, root, strata) = (base.join("data"), base.join("od"), base.join("strata").join("connections.json"));
        let es = MERGED[1];
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join(DB_ENV), r#"{"x":"dev","y":"dev","p":"prod"}"#).unwrap();
        std::fs::write(data.join(es), r#"{"c1":[{"name":"q"}],"c2":[1]}"#).unwrap();
        let dir = make_in(&root, &data, &strata, "PC1", "2026-12-12_093000", "2026-12-12 09:30", None).unwrap();
        let undo = |other: &Path| {
            let (last, undone) = last_restore(other, chrono::Local::now().naive_local()).unwrap();
            assert!(!undone);
            restore(&last.dir, other, &other.join("strata.json")).unwrap();
        };
        let change = |other: &Path| {
            std::fs::write(other.join(DB_ENV), r#"{"x":"prod","y":"dev","p":"prod"}"#).unwrap();
            std::fs::write(other.join(es), r#"{"c1":[{"name":"q"},{"name":"mine"}],"c2":[1]}"#).unwrap();
        };
        let other = base.join("other");
        std::fs::create_dir_all(&other).unwrap();
        restore(&dir, &other, &other.join("strata.json")).unwrap();
        change(&other);
        undo(&other);
        // What was changed stays, what is as the restore added it goes.
        assert_eq!(json_of(&other.join(DB_ENV)), json!({ "x": "prod" }));
        assert_eq!(json_of(&other.join(es)), json!({ "c1": [{ "name": "q" }, { "name": "mine" }] }));

        // A record of an older version has no values: no "prod" mark is dropped on its word.
        let old = base.join("old");
        std::fs::create_dir_all(&old).unwrap();
        restore(&dir, &old, &old.join("strata.json")).unwrap();
        let file = last_restore(&old, chrono::Local::now().naive_local()).unwrap().0.dir.join(RECORD);
        let mut rec = json_of(&file);
        assert!(rec.as_object_mut().unwrap().remove("values").is_some());
        std::fs::write(&file, pretty(&rec)).unwrap();
        change(&old);
        undo(&old);
        assert_eq!(json_of(&old.join(DB_ENV)), json!({ "x": "prod", "p": "prod" }));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_restore_compares_first_and_leaves_parts_out() {
        let base = base("parts");
        let (data, root, strata) = (base.join("data"), base.join("od"), base.join("strata").join("connections.json"));
        seed(&data, &strata);
        std::fs::write(data.join("native-git.json"), r#"{"recent":["a"]}"#).unwrap();
        let dir = make_in(&root, &data, &strata, "PC1", "2026-12-12_093000", "2026-12-12 09:30", None).unwrap();
        // Nothing differs from the PC it was made on.
        let (r, changes) = check(&dir, &data, &strata);
        assert!(r.is_ok() && changes.is_empty());
        assert_eq!(restore(&dir, &data, &strata).unwrap(), t("Cài đặt đã giống bản được chọn, không có gì phải đổi."));
        assert!(!data.join("before-restore").exists());

        std::fs::write(data.join("native.json"), r#"{"preset":"white"}"#).unwrap();
        std::fs::write(data.join("native-git.json"), r#"{"recent":["a","b","c"]}"#).unwrap();
        let (r, changes) = check(&dir, &data, &strata);
        assert!(r.is_ok());
        assert_eq!(changes.iter().map(|c| (c.name, c.note.as_str(), c.on)).collect::<Vec<_>>(), [("native.json", "preset", true), ("native-git.json", "recent 3 → 1", true)]);
        // Only what is ticked is restored.
        restore_parts(&dir, &data, &strata, &["native-git.json".to_string()]).unwrap();
        assert_eq!(json_of(&data.join("native.json")), json!({ "preset": "dark" }));
        assert_eq!(json_of(&data.join("native-git.json"))["recent"].as_array().unwrap().len(), 3);

        // One damaged part does not hold back the others.
        std::fs::write(dir.join("native.json"), "{").unwrap();
        let (r, changes) = check(&dir, &data, &strata);
        assert!(r.is_ok());
        assert_eq!(changes.iter().map(|c| (c.name, c.bad, c.on)).collect::<Vec<_>>(), [("native.json", true, false), ("native-git.json", false, true)]);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_restore_that_cannot_write_changes_nothing() {
        let base = base("nowrite");
        let (data, root, strata) = (base.join("data"), base.join("od"), base.join("strata").join("connections.json"));
        seed(&data, &strata);
        let dir = make_in(&root, &data, &strata, "PC1", "2026-12-12_093000", "2026-12-12 09:30", None).unwrap();
        let other = base.join("other");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("native.json"), r#"{"preset":"white"}"#).unwrap();
        let p = plan(&dir, &other, &other.join("strata.json"), &[]).unwrap();
        // The connections cannot be written: their folder's name is taken by a file.
        std::fs::write(other.join("taken"), "x").unwrap();
        let writes = p.writes.into_iter().map(|w| if w.name == STRATA { Write { to: other.join("taken").join("c.json"), ..w } } else { w }).collect();
        assert!(apply(&Plan { writes }, &other.join("before-restore"), "x", false).is_err());
        assert_eq!(json_of(&other.join("native.json")), json!({ "preset": "white" }));
        assert!(!other.join(HOSTS).exists());
        // No undo is offered for it, and no temporary file is left.
        assert!(last_restore(&other, chrono::Local::now().naive_local()).is_none());
        assert!(std::fs::read_dir(&other).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().ends_with(".tmp")));

        // Half-way: what was replaced goes back, what was new goes.
        let keep = base.join("keep");
        std::fs::create_dir_all(&keep).unwrap();
        std::fs::write(keep.join("native.json"), "old").unwrap();
        let w = |name: &str| Write { to: other.join(name), bytes: None, name: name.into(), added: vec![], removed: vec![], note: String::new() };
        std::fs::write(other.join("native-git.json"), "new").unwrap();
        let done = [w("native.json"), w("native-git.json")];
        assert!(put_back(&done, &keep, &["native.json".to_string()]));
        assert_eq!(std::fs::read_to_string(other.join("native.json")).unwrap(), "old");
        assert!(!other.join("native-git.json").exists());
        // A missing copy is reported, and never deletes the file.
        assert!(!put_back(&done[..1], &base.join("none"), &["native.json".to_string()]));
        assert!(other.join("native.json").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn unreadable_backups_are_listed_and_empty_ones_refused() {
        let base = base("listed");
        let (data, root, strata) = (base.join("data"), base.join("od"), base.join("strata").join("connections.json"));
        std::fs::create_dir_all(&data).unwrap();
        assert!(make_in(&root, &data, &strata, "PC1", "2026-12-12_093000", "2026-12-12 09:30", None).is_err());
        assert!(list(&root).is_empty());
        seed(&data, &strata);
        let dir = make_in(&root, &data, &strata, "PC1", "2026-12-12_093000", "2026-12-12 09:30", None).unwrap();
        // The seeded broken Git file is named.
        assert!(made_note(&dir).contains("Git"), "{}", made_note(&dir));
        std::fs::write(dir.join(MANIFEST), "{").unwrap();
        let all = list(&root);
        assert_eq!((all.len(), all[0].files, all[0].at.as_str(), all[0].machine.as_str()), (1, 0, "2026-12-12 09:30", "PC1"));
        assert!(check(&all[0].dir, &data, &strata).0.is_err());
        delete_in(&root, &all[0]).unwrap();
        assert!(list(&root).is_empty());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn notes_say_what_changes_in_words() {
        assert_eq!(plain_note("preset"), t("Giao diện"));
        assert_eq!(plain_note("recent 3 → 1"), format!("{} 3 → 1", t("Gần đây")));
        // Two fields of one name are said once, unknown ones counted.
        assert_eq!(plain_note("order, tool, hidden, split"), format!("{}, {}", t("Thanh bên"), tf(format!("{} cài đặt khác", 2))));
        // No list of fields: as it is.
        for s in ["", "1 → 0", "+2: db-01, cache-01", "máy này chưa có", "not on this computer yet", "Ổ đĩa 1, x"] {
            assert_eq!(plain_note(s), s);
        }
    }

    #[test]
    fn a_restore_that_changes_nothing_is_not_offered() {
        let c = |bad, on| Change { name: "native.json", note: String::new(), bad, on };
        assert!(nothing_to_do(&[]).is_some());
        assert_eq!(nothing_to_do(&[c(true, false)]), nothing_to_do(&[]));
        assert!(nothing_to_do(&[c(false, false)]).is_some_and(|w| Some(w) != nothing_to_do(&[])));
        assert!(nothing_to_do(&[c(false, false), c(false, true)]).is_none());
        // "All" never ticks a part that cannot be read.
        let mut l = [c(false, false), c(true, false)];
        set_all(&mut l, true);
        assert_eq!((l[0].on, l[1].on), (true, false));
    }

    #[test]
    fn small_backup_texts() {
        assert_eq!(parse_pending("C:/b/1\n"), Some((PathBuf::from("C:/b/1"), vec![])));
        assert_eq!(parse_pending("C:/b/1\r\nskip native.json\nskip linux/hosts.json"), Some((PathBuf::from("C:/b/1"), vec!["native.json".to_string(), "linux/hosts.json".to_string()])));
        assert_eq!(parse_pending(" \n"), None);
        assert_eq!(diff_note(&json!({ "a": 1, "l": [1, 2] }), &json!({ "a": 1, "l": [], "n": true })), "l 2 → 0, n");
        assert_eq!(diff_note(&json!([1]), &json!([])), "1 → 0");
        assert_eq!(stamp_at("2026-12-12_093000-2"), "2026-12-12 09:30");
        assert!(is_recent(&stamp_at("2026-12-12_093000"), at("2026-12-12 10:00"), 1));
        for f in FILES.into_iter().chain(MERGED).chain([HOSTS, STRATA]) {
            assert_ne!(label(f), t("Khác"), "{f}");
        }
        // Every way a settings file reaches a backup keeps it out of the merged ones.
        assert!(MERGED.iter().all(|m| !FILES.contains(m)));
    }
}
