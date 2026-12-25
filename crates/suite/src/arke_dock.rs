//! Docks Arke inside the DevSuite window (Windows desktop app only).
//!
//! Arke draws its own native window, so it cannot be shown in a webview. Instead DevSuite takes
//! Arke's top-level window, turns it into a borderless child of the DevSuite window and keeps it
//! over the Arke tab's area (the page sends the area's bounds). Arke runs one process per user:
//! when it is already running, starting arke.exe hands the folder to that window, so DevSuite
//! adopts that window and gives it back as a normal window when undocked or when DevSuite closes.
//! Arke still runs as its own program; DevSuite only parents and positions its window.

use serde::Deserialize;
#[cfg(not(windows))]
use std::path::Path;

#[derive(Deserialize, Debug)]
pub struct DockReq {
    /// show | bounds | hide | close (closes an Arke DevSuite started) | release (gives the window back)
    pub action: String,
    /// Folder to open with `show`.
    #[serde(default)]
    pub path: Option<String>,
    /// Area in physical pixels, relative to the DevSuite window's client area.
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
    #[serde(default)]
    pub w: f64,
    #[serde(default)]
    pub h: f64,
}

#[cfg(windows)]
pub use imp::{dock, shutdown, tick};

#[cfg(not(windows))]
pub fn dock(_exe: &Path, _r: &DockReq) -> Result<serde_json::Value, String> {
    Err("Arke runs on Windows only".into())
}
#[cfg(not(windows))]
pub fn shutdown() {}
#[cfg(not(windows))]
pub fn tick() {}

#[cfg(windows)]
mod imp {
    use super::DockReq;
    use serde_json::{json, Value};
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Mutex, MutexGuard, TryLockError};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{CloseHandle, BOOL, HWND, LPARAM, RECT};
    use windows_sys::Win32::System::Threading::{GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    struct Docked {
        /// The Arke process DevSuite started, if the window belongs to it.
        child: Option<Child>,
        /// Arke's window and the DevSuite window, as integers (HWND is not Send).
        hwnd: isize,
        parent: isize,
        /// Window styles and position before docking, to give the window back.
        style: isize,
        ex_style: isize,
        rect: RECT,
    }

    static DOCK: Mutex<Option<Docked>> = Mutex::new(None);
    /// Serialises starting Arke. Starting takes seconds, so it is not done under DOCK: closing
    /// DevSuite used to wait up to ~24 s on DOCK for a start that was still looking for a window.
    static START: Mutex<()> = Mutex::new(());
    /// DevSuite is closing: a start in progress gives up and no new one begins.
    static CLOSING: AtomicBool = AtomicBool::new(false);

    fn closing() -> bool {
        CLOSING.load(Ordering::SeqCst)
    }

    fn lock_dock() -> MutexGuard<'static, Option<Docked>> {
        DOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Takes `m`, waiting at most until `deadline` (a poisoned lock is still taken).
    fn lock_until<T>(m: &Mutex<T>, deadline: Instant) -> Option<MutexGuard<'_, T>> {
        loop {
            match m.try_lock() {
                Ok(g) => return Some(g),
                Err(TryLockError::Poisoned(p)) => return Some(p.into_inner()),
                Err(TryLockError::WouldBlock) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(15)),
                Err(TryLockError::WouldBlock) => return None,
            }
        }
    }

    /// Forgets an Arke window the user closed (its close button) or that crashed. The process is
    /// left alone: it may still be finishing a copy, saving its settings or showing another
    /// window. One that stays behind without a window is dealt with by the next start.
    fn forget_dead(g: &mut Option<Docked>) {
        if g.as_ref().is_some_and(|d| unsafe { IsWindow(d.hwnd as HWND) } == 0) {
            *g = None;
        }
    }
    /// Arke pop-ups (dialogs, update notices) already brought over the docked area: moved once, so
    /// the user can still drag them elsewhere.
    static MOVED: Mutex<Vec<isize>> = Mutex::new(Vec::new());

    /// Called every half second while DevSuite runs: a docked Arke is a child window, so Windows
    /// places its dialogs relative to the screen, not to it; one can end up off the visible area
    /// while Arke greys itself out waiting for it. Bring such pop-ups over the docked area.
    pub fn tick() {
        let g = lock_dock();
        let Some(d) = g.as_ref() else { return };
        unsafe {
            let h = d.hwnd as HWND;
            if IsWindow(h) == 0 || IsWindowVisible(h) == 0 || IsHungAppWindow(h) != 0 {
                return;
            }
            let mut area: RECT = std::mem::zeroed();
            GetWindowRect(h, &mut area);
            let mut pid = 0u32;
            GetWindowThreadProcessId(h, &mut pid);
            let mut f = Pops { pid, skip: d.hwnd, out: Vec::new() };
            EnumWindows(Some(pops_cb), &mut f as *mut Pops as LPARAM);
            let mut moved = MOVED.lock().unwrap_or_else(|e| e.into_inner());
            moved.retain(|w| IsWindow(*w as HWND) != 0);
            for (w, rc) in f.out {
                if moved.contains(&w) {
                    continue;
                }
                let (pw, ph) = (rc.right - rc.left, rc.bottom - rc.top);
                let ix = (rc.right.min(area.right) - rc.left.max(area.left)).max(0) as i64;
                let iy = (rc.bottom.min(area.bottom) - rc.top.max(area.top)).max(0) as i64;
                // Mostly inside already (menus, tooltips): leave it.
                if ix * iy * 10 >= pw as i64 * ph as i64 * 6 {
                    continue;
                }
                let x = area.left + ((area.right - area.left) - pw).max(0) / 2;
                let y = area.top + ((area.bottom - area.top) - ph).max(0) / 2;
                // Async: a pop-up of a busy Arke must not stall this (and DOCK) until it answers.
                SetWindowPos(w as HWND, HWND_TOP, x, y, 0, 0, SWP_NOSIZE | SWP_SHOWWINDOW | SWP_ASYNCWINDOWPOS);
                moved.push(w);
            }
        }
    }

    struct Pops {
        pid: u32,
        skip: isize,
        out: Vec<(isize, RECT)>,
    }

    unsafe extern "system" fn pops_cb(h: HWND, lp: LPARAM) -> BOOL {
        let f = &mut *(lp as *mut Pops);
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, &mut pid);
        if pid != f.pid || h as isize == f.skip || IsWindowVisible(h) == 0 {
            return 1;
        }
        let mut rc: RECT = std::mem::zeroed();
        GetWindowRect(h, &mut rc);
        if rc.right - rc.left >= 40 && rc.bottom - rc.top >= 24 {
            f.out.push((h as isize, rc));
        }
        1
    }

    pub fn dock(exe: &Path, r: &DockReq) -> Result<Value, String> {
        if r.action == "show" {
            return show(exe, r);
        }
        let mut g = lock_dock();
        forget_dead(&mut g);
        match r.action.as_str() {
            "bounds" => {
                if let Some(d) = g.as_ref() {
                    place(d, r);
                }
                Ok(json!({ "ok": true, "docked": g.is_some() }))
            }
            "hide" => {
                if let Some(d) = g.as_ref() {
                    unsafe { ShowWindowAsync(d.hwnd as HWND, SW_HIDE) };
                }
                Ok(json!({ "ok": true }))
            }
            "close" | "release" => {
                // Keep hold of a hung Arke: letting go here would leave its window stuck inside
                // DevSuite with nothing left that could move or return it.
                if g.as_ref().is_some_and(|d| unsafe { IsHungAppWindow(d.hwnd as HWND) } != 0) {
                    return Err("Arke is not responding; try again in a moment".into());
                }
                if let Some(d) = g.take() {
                    undock(d, r.action == "release");
                }
                Ok(json!({ "ok": true }))
            }
            a => Err(format!("unknown action {a}")),
        }
    }

    fn show(exe: &Path, r: &DockReq) -> Result<Value, String> {
        let want = r.path.as_deref().map(str::trim).filter(|p| !p.is_empty()).map(|p| PathBuf::from(p.replace('/', "\\")));
        if let Some(p) = &want {
            if !p.exists() {
                return Err(format!("{} not found", p.display()));
            }
        }
        let folder = want.map(|p| if p.is_dir() { p.clone() } else { p.parent().map(Path::to_path_buf).unwrap_or(p) });
        let _starting = START.lock().unwrap_or_else(|e| e.into_inner());
        if closing() {
            return Err("DevSuite is closing".into());
        }
        let mut g = lock_dock();
        forget_dead(&mut g);
        if g.is_some() {
            // Already docked: Arke hands the folder to its running window.
            if let Some(f) = &folder {
                run_arke(exe, Some(f))?;
            }
        } else {
            drop(g);
            let d = start(exe, folder.as_deref())?;
            g = lock_dock();
            if closing() {
                // DevSuite began closing while Arke started: give the window straight back.
                drop(g);
                undock(d, true);
                return Err("DevSuite is closing".into());
            }
            *g = Some(d);
        }
        let Some(d) = g.as_ref() else { return Err("Arke window lost".into()) };
        place(d, r);
        let adopted = d.child.is_none();
        drop(g);
        tick();
        Ok(json!({ "ok": true, "adopted": adopted }))
    }

    /// DevSuite is closing: give Arke's window back before the DevSuite window goes away.
    /// Bounded (about a second at worst) so closing DevSuite never hangs on a slow or busy Arke.
    pub fn shutdown() {
        CLOSING.store(true, Ordering::SeqCst);
        // A start in progress sees CLOSING within ~80 ms and stops before docking; wait for it
        // briefly so it cannot dock into the window that is going away.
        let start_deadline = Instant::now() + Duration::from_millis(700);
        let _starting = lock_until(&START, start_deadline);
        // Even when a panic elsewhere poisoned the lock: an Arke window left inside a closing DevSuite
        // window is lost (Arke keeps running with nothing on screen).
        let Some(mut g) = lock_until(&DOCK, Instant::now() + Duration::from_millis(500)) else { return };
        if let Some(d) = g.take() {
            undock(d, true);
        }
    }

    /// Makes the window top-level again. `keep_open`: show it as a normal window; otherwise an
    /// Arke DevSuite started is closed (an adopted one is always given back).
    fn undock(d: Docked, keep_open: bool) {
        unsafe {
            let h = d.hwnd as HWND;
            // A hung Arke would block every call below (they wait for its window to answer).
            if IsWindow(h) == 0 || IsHungAppWindow(h) != 0 {
                return;
            }
            ShowWindow(h, SW_HIDE);
            SetParent(h, std::ptr::null_mut());
            SetWindowLongPtrW(h, GWL_STYLE, d.style);
            SetWindowLongPtrW(h, GWL_EXSTYLE, d.ex_style);
            let rc = d.rect;
            SetWindowPos(h, HWND_TOP, rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top, SWP_FRAMECHANGED | SWP_NOACTIVATE);
            if keep_open || d.child.is_none() {
                ShowWindow(h, SW_SHOW);
                SetForegroundWindow(h);
            } else {
                PostMessageW(h, WM_CLOSE, 0, 0);
            }
        }
        if !keep_open && d.child.is_some() {
            // Never ended by force: Arke may be finishing a copy, or asking the user something
            // before it closes. When its window is still there, show it so that can be answered.
            std::thread::sleep(Duration::from_millis(400));
            unsafe {
                let h = d.hwnd as HWND;
                if IsWindow(h) != 0 {
                    ShowWindowAsync(h, SW_SHOW);
                }
            }
        }
    }

    fn run_arke(exe: &Path, folder: Option<&Path>) -> Result<Child, String> {
        let mut cmd = Command::new(exe);
        if let Some(f) = folder {
            cmd.arg(f);
        }
        if let Some(d) = exe.parent() {
            cmd.current_dir(d);
        }
        cmd.spawn().map_err(|e| format!("Could not start Arke: {e}"))
    }

    fn start(exe: &Path, folder: Option<&Path>) -> Result<Docked, String> {
        let me = unsafe { GetCurrentProcessId() };
        let parent = window_of(&|p| p == me).ok_or("DevSuite window not found")?;
        let mut child = Some(run_arke(exe, folder)?);
        let mut t0 = Instant::now();
        // When the started arke.exe handed the folder to an Arke that was already running.
        let mut handed_off: Option<Instant> = None;
        let mut recovered = false;
        let hwnd = loop {
            let pid = child.as_ref().map(|c| c.id());
            // DevSuite's own Arke first; else the window of the Arke that was already running.
            if let Some(h) = pid.and_then(|p| window_of(&|x| x == p)).or_else(|| window_of(&is_arke)) {
                break h;
            }
            if let Some(c) = child.as_mut() {
                if let Ok(Some(st)) = c.try_wait() {
                    child = None;
                    if !st.success() {
                        return Err(format!("Arke exited when started ({st})"));
                    }
                    handed_off = Some(Instant::now());
                }
            }
            // The running Arke took the hand-off but shows no window: it lost its window when the
            // window it was docked in went away (DevSuite crashed or was ended) and now swallows
            // every start. End it (it has nothing on screen to lose) and start a fresh Arke.
            if !recovered && handed_off.is_some_and(|t| t.elapsed() > Duration::from_secs(4)) {
                recovered = true;
                let stale = stale_arke();
                if !stale.is_empty() {
                    end_all(&stale);
                    child = Some(run_arke(exe, folder)?);
                    t0 = Instant::now();
                    handed_off = None;
                }
            }
            if closing() {
                // DevSuite is closing: an Arke with no window yet is not wanted any more.
                if let Some(mut c) = child {
                    let _ = c.kill();
                }
                return Err("DevSuite is closing".into());
            }
            if t0.elapsed() > Duration::from_secs(20) {
                if let Some(mut c) = child {
                    let _ = c.kill();
                }
                return Err("Arke did not open a window within 20 seconds".into());
            }
            std::thread::sleep(Duration::from_millis(80));
        };
        // A hand-off: the window belongs to the Arke that was already running.
        let mut owner = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd as HWND, &mut owner) };
        if child.as_ref().is_some_and(|c| c.id() != owner) {
            child = None;
        }
        if child.is_some() {
            // Let a freshly started Arke finish setting up its window before it is re-parented.
            std::thread::sleep(Duration::from_millis(250));
        }
        if closing() {
            // Leave the window where it is, a normal window, instead of docking it into a closing DevSuite.
            return Err("DevSuite is closing".into());
        }
        unsafe {
            let h = hwnd as HWND;
            if IsZoomed(h) != 0 || IsIconic(h) != 0 {
                ShowWindow(h, SW_RESTORE);
            }
            let style = GetWindowLongPtrW(h, GWL_STYLE);
            let ex_style = GetWindowLongPtrW(h, GWL_EXSTYLE);
            let mut rect: RECT = std::mem::zeroed();
            GetWindowRect(h, &mut rect);
            let strip = (WS_POPUP | WS_CAPTION | WS_THICKFRAME | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX) as isize;
            SetWindowLongPtrW(h, GWL_STYLE, (style & !strip) | (WS_CHILD | WS_CLIPSIBLINGS | WS_CLIPCHILDREN) as isize);
            let ex_strip = (WS_EX_APPWINDOW | WS_EX_WINDOWEDGE | WS_EX_CLIENTEDGE | WS_EX_DLGMODALFRAME | WS_EX_TOPMOST) as isize;
            SetWindowLongPtrW(h, GWL_EXSTYLE, ex_style & !ex_strip);
            SetParent(h, parent as HWND);
            // Windows refuses this for an Arke run as administrator; do not report an empty tab as docked.
            if GetParent(h) != parent as HWND {
                SetWindowLongPtrW(h, GWL_STYLE, style);
                SetWindowLongPtrW(h, GWL_EXSTYLE, ex_style);
                SetWindowPos(h, std::ptr::null_mut(), 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                return Err("Windows did not let DevSuite dock the Arke window (is Arke running as administrator?)".into());
            }
            // The DevSuite window must not paint over its children.
            let ps = GetWindowLongPtrW(parent as HWND, GWL_STYLE);
            SetWindowLongPtrW(parent as HWND, GWL_STYLE, ps | WS_CLIPCHILDREN as isize);
            ShowWindow(h, SW_HIDE);
            Ok(Docked { child, hwnd, parent, style, ex_style, rect })
        }
    }

    fn place(d: &Docked, r: &DockReq) {
        let (x, y) = (r.x.round() as i32, r.y.round() as i32);
        let (w, h) = (r.w.round().max(1.0) as i32, r.h.round().max(1.0) as i32);
        unsafe {
            let hw = d.hwnd as HWND;
            // Calls on a hung Arke's window wait for it: skip until it answers again.
            if IsHungAppWindow(hw) != 0 {
                return;
            }
            // If Arke maximised itself, put it back in its docked state.
            if IsZoomed(hw) != 0 || IsIconic(hw) != 0 {
                ShowWindow(hw, SW_RESTORE);
            }
            if GetParent(hw) != d.parent as HWND {
                SetParent(hw, d.parent as HWND);
            }
            SetWindowPos(hw, HWND_TOP, x, y, w, h, SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
    }

    /// True for a process whose exe is named arke.exe.
    fn is_arke(pid: u32) -> bool {
        unsafe {
            let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if p.is_null() {
                return false;
            }
            let mut buf = [0u16; 520];
            let mut n = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(p, 0, buf.as_mut_ptr(), &mut n) != 0;
            CloseHandle(p);
            ok && String::from_utf16_lossy(&buf[..n as usize]).to_ascii_lowercase().ends_with("\\arke.exe")
        }
    }

    /// Running arke.exe processes as (pid, parent pid).
    fn arke_processes() -> Vec<(u32, u32)> {
        use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
        let mut out = Vec::new();
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE {
                return out;
            }
            let mut e: PROCESSENTRY32W = std::mem::zeroed();
            e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut ok = Process32FirstW(snap, &mut e) != 0;
            while ok {
                let n = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
                if String::from_utf16_lossy(&e.szExeFile[..n]).eq_ignore_ascii_case("arke.exe") {
                    out.push((e.th32ProcessID, e.th32ParentProcessID));
                }
                ok = Process32NextW(snap, &mut e) != 0;
            }
            CloseHandle(snap);
        }
        out
    }

    /// Seconds since the process started, if it can be read.
    fn age_secs(pid: u32) -> Option<u64> {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::GetProcessTimes;
        unsafe {
            let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if p.is_null() {
                return None;
            }
            let (mut c, mut x, mut k, mut u): (FILETIME, FILETIME, FILETIME, FILETIME) = std::mem::zeroed();
            let ok = GetProcessTimes(p, &mut c, &mut x, &mut k, &mut u) != 0;
            CloseHandle(p);
            // FILETIME counts 100 ns steps from 1601.
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() + 11_644_473_600;
            let t = |f: FILETIME| ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64;
            ok.then(|| now.saturating_sub(t(c) / 10_000_000))
        }
    }

    /// Arke processes left without a window: the main ones (not started by another arke.exe) with
    /// no visible window, running for a while, plus the helper processes they started. Empty when
    /// any Arke shows a window.
    fn stale_arke() -> Vec<u32> {
        let all = arke_processes();
        let pids: Vec<u32> = all.iter().map(|a| a.0).collect();
        if all.iter().any(|(p, _)| window_of(&|x| x == *p).is_some()) {
            return Vec::new();
        }
        let main: Vec<u32> = all.iter().filter(|(_, parent)| !pids.contains(parent)).map(|a| a.0).filter(|p| age_secs(*p).is_some_and(|s| s >= 15)).collect();
        let mut out = main.clone();
        out.extend(all.iter().filter(|(_, parent)| main.contains(parent)).map(|a| a.0));
        out
    }

    /// Asks each process to close (its windows get WM_CLOSE), then ends those still running.
    fn end_all(pids: &[u32]) {
        use windows_sys::Win32::System::Threading::{TerminateProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE};
        struct Close(Vec<u32>);
        unsafe extern "system" fn close_cb(h: HWND, lp: LPARAM) -> BOOL {
            let c = &*(lp as *const Close);
            let mut pid = 0u32;
            GetWindowThreadProcessId(h, &mut pid);
            if c.0.contains(&pid) {
                PostMessageW(h, WM_CLOSE, 0, 0);
            }
            1
        }
        let c = Close(pids.to_vec());
        unsafe {
            EnumWindows(Some(close_cb), &c as *const Close as LPARAM);
            for &pid in pids {
                let p = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, 0, pid);
                if p.is_null() {
                    continue;
                }
                // Closing DevSuite does not wait for a polite exit.
                if WaitForSingleObject(p, if closing() { 0 } else { 1500 }) != 0 {
                    TerminateProcess(p, 1);
                    WaitForSingleObject(p, if closing() { 200 } else { 2000 });
                }
                CloseHandle(p);
            }
        }
    }

    struct Find<'a> {
        want: &'a dyn Fn(u32) -> bool,
        best: isize,
        area: i64,
        foreground: isize,
    }

    unsafe extern "system" fn enum_cb(h: HWND, lp: LPARAM) -> BOOL {
        let f = &mut *(lp as *mut Find);
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, &mut pid);
        if IsWindowVisible(h) == 0 || !GetWindow(h, GW_OWNER).is_null() || !(f.want)(pid) {
            return 1;
        }
        let mut rc: RECT = std::mem::zeroed();
        GetWindowRect(h, &mut rc);
        // A minimised window reports the tiny size of its stub. It still counts: taking such an Arke
        // for one without a window would end it (stale_arke) in the middle of its work.
        let area = if IsIconic(h) != 0 { 100 * 100 } else { (rc.right - rc.left) as i64 * (rc.bottom - rc.top) as i64 };
        if area < 100 * 100 {
            return 1;
        }
        // DevSuite tools popped out into their own window ("Code · DevSuite") are never the dock parent.
        let mut title = [0u16; 256];
        let n = GetWindowTextW(h, title.as_mut_ptr(), title.len() as i32).max(0) as usize;
        if String::from_utf16_lossy(&title[..n]).ends_with(" · DevSuite") {
            return 1;
        }
        if h as isize == f.foreground {
            f.best = h as isize;
            return 0;
        }
        if area > f.area {
            f.area = area;
            f.best = h as isize;
        }
        1
    }

    /// The biggest visible top-level window of the matching processes (the foreground one when it matches).
    fn window_of(want: &dyn Fn(u32) -> bool) -> Option<isize> {
        let mut f = Find { want, best: 0, area: 0, foreground: unsafe { GetForegroundWindow() } as isize };
        unsafe { EnumWindows(Some(enum_cb), &mut f as *mut Find as LPARAM) };
        (f.best != 0).then_some(f.best)
    }
}

