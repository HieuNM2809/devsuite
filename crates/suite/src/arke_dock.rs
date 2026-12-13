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
    use std::sync::Mutex;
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
    /// Arke pop-ups (dialogs, update notices) already brought over the docked area: moved once, so
    /// the user can still drag them elsewhere.
    static MOVED: Mutex<Vec<isize>> = Mutex::new(Vec::new());

    /// Called every half second while DevSuite runs: a docked Arke is a child window, so Windows
    /// places its dialogs relative to the screen, not to it; one can end up off the visible area
    /// while Arke greys itself out waiting for it. Bring such pop-ups over the docked area.
    pub fn tick() {
        let g = match DOCK.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        let Some(d) = g.as_ref() else { return };
        unsafe {
            let h = d.hwnd as HWND;
            if IsWindow(h) == 0 || IsWindowVisible(h) == 0 {
                return;
            }
            let mut area: RECT = std::mem::zeroed();
            GetWindowRect(h, &mut area);
            let mut pid = 0u32;
            GetWindowThreadProcessId(h, &mut pid);
            let mut f = Pops { pid, skip: d.hwnd, out: Vec::new() };
            EnumWindows(Some(pops_cb), &mut f as *mut Pops as LPARAM);
            let mut moved = MOVED.lock().unwrap();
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
                SetWindowPos(w as HWND, HWND_TOP, x, y, 0, 0, SWP_NOSIZE | SWP_SHOWWINDOW);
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
        let mut g = DOCK.lock().unwrap();
        // Forget an Arke window the user closed (its close button) or that crashed.
        if g.as_ref().is_some_and(|d| unsafe { IsWindow(d.hwnd as HWND) } == 0) {
            if let Some(mut c) = g.take().and_then(|d| d.child) {
                let _ = c.kill();
            }
        }
        match r.action.as_str() {
            "show" => {
                let want = r.path.as_deref().map(str::trim).filter(|p| !p.is_empty()).map(PathBuf::from);
                if let Some(p) = &want {
                    if !p.exists() {
                        return Err(format!("{} not found", p.display()));
                    }
                }
                let folder = want.map(|p| if p.is_dir() { p.clone() } else { p.parent().map(Path::to_path_buf).unwrap_or(p) });
                if g.is_some() {
                    // Already docked: Arke hands the folder to its running window.
                    if let Some(f) = &folder {
                        run_arke(exe, Some(f))?;
                    }
                } else {
                    *g = Some(start(exe, folder.as_deref())?);
                }
                let d = g.as_ref().unwrap();
                place(d, r);
                let adopted = d.child.is_none();
                drop(g);
                tick();
                Ok(json!({ "ok": true, "adopted": adopted }))
            }
            "bounds" => {
                if let Some(d) = g.as_ref() {
                    place(d, r);
                }
                Ok(json!({ "ok": true, "docked": g.is_some() }))
            }
            "hide" => {
                if let Some(d) = g.as_ref() {
                    unsafe { ShowWindow(d.hwnd as HWND, SW_HIDE) };
                }
                Ok(json!({ "ok": true }))
            }
            "close" | "release" => {
                if let Some(d) = g.take() {
                    undock(d, r.action == "release");
                }
                Ok(json!({ "ok": true }))
            }
            a => Err(format!("unknown action {a}")),
        }
    }

    /// DevSuite is closing: give Arke's window back before the DevSuite window goes away.
    pub fn shutdown() {
        if let Ok(mut g) = DOCK.lock() {
            if let Some(d) = g.take() {
                undock(d, true);
            }
        }
    }

    /// Makes the window top-level again. `keep_open`: show it as a normal window; otherwise an
    /// Arke DevSuite started is closed (an adopted one is always given back).
    fn undock(d: Docked, keep_open: bool) {
        unsafe {
            let h = d.hwnd as HWND;
            if IsWindow(h) == 0 {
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
        if !keep_open {
            if let Some(mut c) = d.child {
                std::thread::sleep(Duration::from_millis(400));
                if matches!(c.try_wait(), Ok(None)) {
                    let _ = c.kill();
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
        let t0 = Instant::now();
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
                }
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
        let area = (rc.right - rc.left) as i64 * (rc.bottom - rc.top) as i64;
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
