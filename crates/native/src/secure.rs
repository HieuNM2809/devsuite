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
//!   passwords, Linux hosts their DPAPI-encrypted secrets (bound to this PC, useless elsewhere).
//!   A backup counts only once its manifest is written, last and atomically. A restore is checked
//!   before anything is touched, applied on the next start, keeps the current files in
//!   `before-restore` (10 kept) and swaps each file in atomically; Linux hosts and DB connections
//!   are only added when this PC lacks them.

use crate::i18n::{t, tf};
use crate::kit;
use crate::theme::Palette;
use eframe::egui::{self, RichText};
use serde_json::{json, Value};
use std::io::Write;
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
            let content = if avail == Some(false) { 500.0 } else { 340.0 };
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
                    let label = if busy { t("Đang chờ Windows Hello…") } else { t("Mở khoá bằng Windows Hello") };
                    if ui.add_enabled(!busy, kit::primary(label, p).corner_radius(8).min_size(egui::vec2(260.0, 40.0))).clicked() {
                        go = true;
                    }
                    if busy {
                        ui.add_space(10.0);
                        kit::spinner(ui, 16.0, p.accent);
                    }
                    if let Some(e) = &self.err {
                        ui.add_space(14.0);
                        error_line(ui, p, e);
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
                        let r = kit::btn(ui, p, "settings", t("Mở cài đặt đăng nhập của Windows"));
                        on_other |= r.has_focus();
                        if r.clicked() {
                            let _ = std::process::Command::new("explorer.exe").arg("ms-settings:signinoptions").spawn();
                        }
                        ui.add_space(6.0);
                        let r = kit::btn(ui, p, "", t("Đóng DevSuite"));
                        on_other |= r.has_focus();
                        if r.clicked() {
                            quit = true;
                        }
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

/// A red-tinted box for an error, readable on light and dark themes.
fn error_line(ui: &mut egui::Ui, p: &Palette, text: &str) {
    let w = ui.available_width().min(400.0);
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
const FILES: [&str; 19] = ["native.json", "native-themes.json", "native-vietkey.json", "native-tb-cheat.json", "native-code.json", "native-git.json", "native-mermaid.json", "native-mermaid-history.json", "native-terminal.json", "native-linux.json", "native-linux-snippets.json", "native-toolbox.json", "native-tb-notes.json", "native-tb-snippets.json", "native-tb-color.json", "native-tb-time.json", "native-tb-encode.json", "native-tb-regex.json", "native-db-saved.json"];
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

/// `<OneDrive>\DevSuite Backup`, when OneDrive is set up.
pub fn backup_root() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("DEVSUITE_NATIVE_BACKUP_DIR") {
        return Some(PathBuf::from(d));
    }
    ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"].iter().filter_map(std::env::var_os).map(PathBuf::from).find(|p| p.is_dir()).map(|p| p.join("DevSuite Backup"))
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
    k == "pwd" || ["password", "passwd", "passphrase", "secret", "token", "apikey", "privatekey", "credential"].iter().any(|w| k.contains(w))
}

/// "scheme://user:pass@host/…?password=…" without its password parts; None when nothing changes.
fn redact_url(s: &str) -> Option<String> {
    let i = s.find("://")?;
    let rest = &s[i + 3..];
    let mut end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    // A password with a raw '/', '?' or '#' in it ("u:p/w@h"): "u:p" is no host (no port after
    // the ':'), so the authority runs on to the '@' after it. Else the password went out whole.
    if !rest[..end].contains('@') && userinfo_like(&rest[..end]) {
        if let Some(at) = rest[end..].find('@').map(|a| a + end) {
            end = rest[at..].find(['/', '?', '#']).map_or(rest.len(), |e| e + at);
        }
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
    let tail = &rest[end..];
    match tail.find('?') {
        Some(q) => {
            out.push_str(&tail[..=q]);
            let after = &tail[q + 1..];
            let (query, frag) = match after.find('#') {
                Some(h) => (&after[..h], &after[h..]),
                None => (after, ""),
            };
            let kept: Vec<&str> = query.split('&').filter(|kv| !secret_key(kv.split('=').next().unwrap_or(""))).collect();
            out.push_str(&kept.join("&"));
            if out.ends_with('?') {
                out.pop();
            }
            out.push_str(frag);
        }
        None => out.push_str(tail),
    }
    (out != s).then_some(out)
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
    let named = |k: &str| {
        let k = k.trim();
        !k.is_empty() && k.chars().all(|c| c.is_alphanumeric() || matches!(c, ' ' | '_' | '-' | '.'))
    };
    let mut kept: Vec<&str> = vec![];
    let mut dropping = false;
    let mut changed = false;
    for seg in split_pairs(s) {
        match seg.split_once('=') {
            Some((k, _)) if named(k) && secret_key(k) => {
                dropping = true;
                changed = true;
            }
            Some((k, _)) if named(k) => {
                dropping = false;
                kept.push(seg);
            }
            _ if dropping => {}
            _ => kept.push(seg),
        }
    }
    changed.then(|| kept.join(";"))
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
    let dir = new_dir(&mine, stamp).map_err(|e| tf(format!("Không tạo được thư mục sao lưu: {e}")))?;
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
            std::fs::create_dir_all(d).map_err(|e| tf(format!("Không ghi được {name}: {e}")))?;
        }
        std::fs::write(&to, bytes).map_err(|e| tf(format!("Không ghi được {name}: {e}")))?;
        files.push(name.to_string());
        Ok(())
    };
    // (file in the data folder, name in the backup, secrets removed)
    let mut items: Vec<(PathBuf, &str, bool)> = FILES.iter().map(|f| (data.join(f), *f, false)).collect();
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
            Ok(_) => put(&mut files, name, &raw)?,
            // A file caught half-written (or broken) would later overwrite good settings.
            Err(_) => skipped.push(name),
        }
    }
    let m = json!({ "version": VERSION, "machine": machine, "at": at, "app": env!("CARGO_PKG_VERSION"), "files": files, "skipped": skipped });
    // Last: a backup exists only once its manifest does.
    write_atomic(&dir.join(MANIFEST), &pretty(&m)).map_err(|e| tf(format!("Không ghi được {MANIFEST}: {e}")))
}

struct Manifest {
    version: u64,
    machine: String,
    at: String,
    files: Vec<String>,
}

fn read_manifest(dir: &Path) -> Result<Manifest, String> {
    let s = std::fs::read_to_string(dir.join(MANIFEST)).map_err(|_| t("Không tìm thấy bản sao lưu để khôi phục").to_string())?;
    let v: Value = serde_json::from_str(&s).map_err(|_| damaged(MANIFEST))?;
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
        let Ok(m) = read_manifest(&p) else { continue };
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
    list_machine(&root.join(machine())).iter().any(|b| is_recent(&b.at, now, hours))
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

fn pending_target() -> Option<PathBuf> {
    std::fs::read_to_string(pending_file()).ok().map(|s| PathBuf::from(s.trim())).filter(|p| !p.as_os_str().is_empty())
}

/// Marks a backup to be restored on the next start, after checking it can be.
pub fn stage_restore(b: &Path) -> Result<(), String> {
    plan(b, &data_dir(), &strata_file())?;
    write_atomic(&pending_file(), b.to_string_lossy().as_bytes()).map_err(|e| tf(format!("Không ghi được {}: {e}", pending_file().display())))
}

/// Applies a staged restore (before anything is loaded). Returns a note for the user.
/// Never in screenshot mode: a screenshot run can start next to the real DevSuite, and must neither
/// change its files under it nor use up the restore the user staged for the next real start.
pub fn apply_pending() -> Option<Result<String, String>> {
    if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() {
        return None;
    }
    let src = pending_target()?;
    // Gone first: a restore that crashes the app must not run again at every start.
    let _ = std::fs::remove_file(pending_file());
    Some(restore(&src, &data_dir(), &strata_file()))
}

/// What a restore writes, worked out and checked before anything is touched.
struct Plan {
    /// Target file, its new contents, and its name in the before-restore folder.
    writes: Vec<(PathBuf, Vec<u8>, String)>,
    files: usize,
    hosts: usize,
    conns: usize,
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

fn plan(src: &Path, data: &Path, strata: &Path) -> Result<Plan, String> {
    let m = read_manifest(src)?;
    if m.version == 0 {
        return Err(damaged(MANIFEST));
    }
    if m.version > VERSION {
        return Err(tf(format!("Bản sao lưu được tạo bởi DevSuite mới hơn (định dạng {}). Hãy cập nhật DevSuite trước.", m.version)));
    }
    let listed = |n: &str| m.files.iter().any(|x| x == n);
    let mut p = Plan { writes: vec![], files: 0, hosts: 0, conns: 0 };
    // Only names this version knows: a manifest never chooses where files go.
    for f in FILES.into_iter().filter(|f| listed(f)) {
        let (raw, v) = read_json(&src.join(f), f)?;
        if !(v.is_object() || v.is_array()) {
            return Err(damaged(f));
        }
        // Variables the backup left out come from this PC's own Terminal settings (an unreadable
        // file gives none back: the before-restore copy keeps it).
        let mut v = v;
        let raw = if f == TERMINAL && unscrub_terminal(&mut v, read_current(&data.join(f)).ok().flatten().as_ref()) { pretty(&v) } else { raw };
        p.writes.push((data.join(f), raw, f.to_string()));
        p.files += 1;
    }
    // Hosts: `linux-hosts.json` since format 2, `linux/hosts.json` (with secrets) before.
    if let Some(name) = [HOSTS_BAK, HOSTS].into_iter().find(|n| listed(n)) {
        let (_, mut theirs) = read_json(&src.join(name), name)?;
        scrub(&mut theirs);
        let theirs = theirs.as_array().cloned().ok_or_else(|| damaged(name))?;
        let target = data.join(HOSTS);
        let mut ours = match read_current(&target)? {
            None => vec![],
            Some(Value::Array(a)) => a,
            Some(_) => return Err(cannot_merge(&target)),
        };
        let n = merge_by_id(&mut ours, &theirs);
        if n > 0 {
            p.writes.push((target, pretty(&Value::Array(ours)), HOSTS.to_string()));
            p.hosts = n;
        }
    }
    if listed(STRATA) {
        let (_, mut theirs) = read_json(&src.join(STRATA), STRATA)?;
        // Again here: an encrypted password from another PC would stop Strata opening any connection.
        scrub(&mut theirs);
        let new = theirs["connections"].as_array().cloned().unwrap_or_default();
        let mut ours = read_current(strata)?.unwrap_or_else(|| json!({ "version": theirs["version"].as_u64().unwrap_or(1), "connections": [] }));
        let Some(list) = ours.get_mut("connections").and_then(Value::as_array_mut) else { return Err(cannot_merge(strata)) };
        let n = merge_by_id(list, &new);
        if n > 0 {
            p.writes.push((strata.to_path_buf(), pretty(&ours), STRATA.to_string()));
            p.conns = n;
        }
    }
    Ok(p)
}

/// Copies back what `done` replaced (or removes what was new), after a failed restore.
fn put_back(done: &[(PathBuf, Vec<u8>, String)], keep: Option<&Path>) {
    for (to, _, name) in done {
        match keep.map(|k| k.join(name)).filter(|k| k.is_file()) {
            // Through a temp file too: a copy cut short would leave half a settings file.
            Some(k) => {
                let _ = std::fs::read(&k).and_then(|b| write_atomic(to, &b));
            }
            None => {
                let _ = std::fs::remove_file(to);
            }
        }
    }
}

/// Writes a plan: every file it replaces is copied into a new folder of `keep_root` first, then
/// each new file goes in through a temporary file and a rename. Returns that folder.
fn apply(plan: &Plan, keep_root: &Path) -> Result<Option<PathBuf>, String> {
    let olds: Vec<&(PathBuf, Vec<u8>, String)> = plan.writes.iter().filter(|w| w.0.is_file()).collect();
    let keep = if olds.is_empty() {
        None
    } else {
        let stamp = chrono::Local::now().format("%Y-%m-%d_%H%M%S").to_string();
        let fail = |e: String| tf(format!("Không giữ được bản sao của cài đặt hiện tại ({e}), nên chưa khôi phục gì."));
        let k = new_dir(keep_root, &stamp).map_err(|e| fail(e.to_string()))?;
        for (to, _, name) in olds {
            let dst = k.join(name);
            let r = dst.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::copy(to, &dst));
            if let Err(e) = r {
                let _ = std::fs::remove_dir_all(&k);
                return Err(fail(e.to_string()));
            }
        }
        Some(k)
    };
    let mut tmps = vec![];
    for (to, bytes, _) in &plan.writes {
        match write_tmp(to, bytes) {
            Ok(t) => tmps.push(t),
            Err(e) => {
                tmps.iter().for_each(|t| {
                    let _ = std::fs::remove_file(t);
                });
                return Err(tf(format!("Không ghi được {}: {e}", to.display())));
            }
        }
    }
    for (i, tmp) in tmps.iter().enumerate() {
        if let Err(e) = crate::theme::replace_file(tmp, &plan.writes[i].0) {
            tmps[i..].iter().for_each(|t| {
                let _ = std::fs::remove_file(t);
            });
            put_back(&plan.writes[..i], keep.as_deref());
            return Err(match &keep {
                Some(k) => tf(format!("Khôi phục dừng giữa chừng ({e}). Cài đặt cũ đã được đặt lại từ {}.", k.display())),
                None => tf(format!("Không ghi được {}: {e}", plan.writes[i].0.display())),
            });
        }
    }
    Ok(keep)
}

fn restore(src: &Path, data: &Path, strata: &Path) -> Result<String, String> {
    let p = plan(src, data, strata)?;
    let keep_root = data.join("before-restore");
    apply(&p, &keep_root)?;
    prune(&keep_root, KEEP_BEFORE, false, None);
    Ok(tf(format!("Đã khôi phục {} file cài đặt, thêm {} máy Linux và {} kết nối DB", p.files, p.hosts, p.conns)))
}

/// What restoring `dir` would do, or why it cannot be restored.
fn check(dir: &Path) -> Result<String, String> {
    plan(dir, &data_dir(), &strata_file()).map(|p| tf(format!("Sẽ thay {} file cài đặt, thêm {} máy Linux và {} kết nối DB.", p.files, p.hosts, p.conns)))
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

/// Test switch: DEVSUITE_NATIVE_PANEL=backup|backup-restore|backup-delete draws the backup list (and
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
    job: Option<(Job, Receiver<Result<String, String>>)>,
    /// The test switch opened its dialog.
    demo_asked: bool,
}

/// The height of the backup list: four rows and half of the next, so it shows there is more.
const LIST_H: f32 = 210.0;

impl BackupPanel {
    /// Opens the confirmation; a restore is checked in the background meanwhile.
    fn ask(&mut self, ctx: &egui::Context, c: Confirm) {
        if let Confirm::Restore(b, None) = &c {
            let dir = b.dir.clone();
            self.checking = Some(spawn(ctx, move || {
                let r = check(&dir);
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
        if demo() != "backup" && !self.demo_asked {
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
    }

    /// Makes a backup in the background (the app has saved its own state first). A toast says
    /// how it went.
    pub fn start_make(&mut self, ctx: &egui::Context) {
        if self.job.is_some() {
            kit::toast(ctx, kit::Kind::Info, t("Đang sao lưu…"));
            return;
        }
        let Some(root) = backup_root() else {
            kit::toast(ctx, kit::Kind::Error, t("Không thấy thư mục OneDrive trên máy này."));
            return;
        };
        let rx = spawn(ctx, move || make(&root).map(|d| tf(format!("Đã sao lưu vào {}", d.display()))));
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
        if let Some(rx) = &self.checking {
            let got = match take(rx) {
                Ok(None) => None,
                Ok(Some((dir, r))) => Some(Some((dir, r))),
                Err(()) => Some(None),
            };
            if let Some(got) = got {
                self.checking = None;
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
            *self = Self { confirm: self.confirm.take(), checking: self.checking.take(), job: self.job.take(), ..Self::default() };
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
            if let Some(b) = self.list.first() {
                // Cut to the row: a long computer name ran past the popup's right edge.
                let full = tf(format!("Lần gần nhất: {} · {}", nice_at(&b.at, chrono::Local::now().date_naive()), b.machine));
                let shown = kit::elide(ui, &full, ui.available_width(), 12.0);
                let r = ui.label(RichText::new(&shown).size(12.0).color(p.fg2));
                if shown != full {
                    r.on_hover_text(full);
                }
            }
        });
        ui.add_space(4.0);
        if !self.loaded {
            ui.label(RichText::new(t("Đang đọc danh sách bản sao lưu…")).size(12.0).color(p.fg3));
        } else if self.list.is_empty() {
            ui.label(RichText::new(t("Chưa có bản sao lưu nào.")).size(12.0).color(p.fg3));
        } else {
            let here = machine();
            let mut pick = None;
            // The minimum too: Settings scrolls itself, and this far down it has no height left to
            // offer, so the list shrank to a row and a half.
            egui::ScrollArea::vertical().id_salt("backup-list").min_scrolled_height(LIST_H).max_height(LIST_H).show(ui, |ui| {
                for b in &self.list {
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

    /// The restore / delete confirmation, and the background work's results. Runs every frame.
    /// True when a restore was staged: the app then closes and starts again.
    pub fn dialog(&mut self, ctx: &egui::Context, p: &Palette) -> bool {
        if self.poll(ctx) {
            return true;
        }
        if !demo().is_empty() {
            self.demo_ui(ctx, p);
        }
        let Some(c) = self.confirm.clone() else { return false };
        let staging = self.job.as_ref().is_some_and(|j| j.0 == Job::Stage);
        let (b, title, text, danger) = match &c {
            Confirm::Restore(b, _) => (b, t("Khôi phục bản sao lưu?"), t("DevSuite sẽ đóng rồi mở lại với cài đặt của bản này. Cài đặt hiện tại được giữ trong thư mục before-restore. Máy Linux và kết nối DB chỉ được thêm nếu máy này chưa có, không kèm mật khẩu."), false),
            Confirm::Delete(b) => (b, t("Xoá bản sao lưu?"), t("Thư mục của bản này bị xoá khỏi OneDrive. OneDrive còn giữ nó trong Thùng rác một thời gian."), true),
        };
        let ok = can_confirm(&c, self.job.is_some());
        let mut act = 0u8;
        let r = egui::Modal::new(egui::Id::NULL.with("backup-confirm")).frame(egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18)).show(ctx, |ui| {
            // Narrower than the window, frame and margins included.
            ui.set_width(440.0f32.min(ctx.content_rect().width() - 80.0).max(200.0));
            ui.label(RichText::new(title).family(crate::theme::semibold()).size(16.0).color(p.fg));
            ui.add_space(6.0);
            ui.label(RichText::new(format!("{} · {}", nice_at(&b.at, chrono::Local::now().date_naive()), details(b))).color(p.fg2));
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
                    ui.label(RichText::new(s).size(12.5).color(p.fg2));
                }
                Confirm::Restore(_, Some(Err(e))) => {
                    ui.add_space(8.0);
                    error_line(ui, p, e);
                }
                _ => {}
            }
            ui.add_space(12.0);
            // A row of a set height: `with_layout` alone takes all the height the dialog had, and
            // centred the buttons in it with a gap above.
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 30.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut go = ui
                    .add_enabled_ui(ok, |ui| if danger { kit::danger_btn(ui, p, "trash", t("Xoá")) } else { kit::primary_btn(ui, p, "history", t("Khôi phục và mở lại")) })
                    .inner;
                if self.job.as_ref().is_some_and(|j| j.0 == Job::Make) {
                    go = go.on_disabled_hover_text(t("Đang sao lưu…"));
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
                    self.job = Some((Job::Stage, spawn(ctx, move || stage_restore(&dir).map(|_| String::new()))));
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

/// "PC-01 · 7 file · 12.3 KB".
fn details(b: &Backup) -> String {
    format!("{} · {}", b.machine, tf(format!("{} file · {}", b.files, fmt_size(b.bytes))))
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
    let mut info = details(b);
    if here {
        info = tf(format!("{info} (máy này)"));
    }
    let shown = kit::elide(ui, &info, room, 11.5);
    if shown != info {
        row.on_hover_text(&info);
    }
    ui.painter().text(egui::pos2(x, rect.top() + 29.0), egui::Align2::LEFT_CENTER, shown, egui::FontId::proportional(11.5), if here { p.fg2 } else { p.fg3 });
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
}
