//! Security and backup.
//!
//! * Lock: the window can be locked (on start, after some idle minutes, or on demand) and is
//!   unlocked with Windows Hello (face, fingerprint or PIN), asked through the system dialog.
//!   While locked nothing of the tools is drawn.
//! * Backup: the app's settings are copied into the user's OneDrive folder
//!   (`OneDrive\DevSuite Backup\<computer>\<date>`), where OneDrive syncs them to other PCs.
//!   Database connections go along without their passwords. A restore is applied on the next
//!   start, after the running app has saved its own state, and the current files are kept in
//!   `before-restore` first.

use crate::i18n::t;
use crate::theme::Palette;
use eframe::egui::{self, RichText};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

// ---------- Windows Hello ----------

/// 0 not checked, 1 available, 2 not available, 3 checking.
static HELLO: AtomicU8 = AtomicU8::new(0);

/// Checks in the background whether Windows Hello is set up (once).
pub fn probe_hello() {
    if HELLO.compare_exchange(0, 3, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
        std::thread::spawn(|| HELLO.store(if hello::available() { 1 } else { 2 }, Ordering::SeqCst));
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

/// The same check, waiting for the answer (start-up, when the app must lock right away).
pub fn hello_now() -> bool {
    if let Some(s) = hello_state() {
        return s;
    }
    let ok = hello::available();
    HELLO.store(if ok { 1 } else { 2 }, Ordering::SeqCst);
    ok
}

#[cfg(windows)]
mod hello {
    use windows::Security::Credentials::UI::{UserConsentVerificationResult, UserConsentVerifier, UserConsentVerifierAvailability};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::WinRT::IUserConsentVerifierInterop;
    use windows_core::HSTRING;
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

    /// This app's window (called on the UI thread).
    pub fn window() -> isize {
        unsafe {
            let w = windows::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow();
            if !w.0.is_null() {
                return w.0 as isize;
            }
            windows::Win32::UI::WindowsAndMessaging::FindWindowW(None, windows_core::w!("DevSuite")).map_or(0, |w| w.0 as isize)
        }
    }

    /// Shows the Windows Hello dialog over `hwnd`; Ok(true) when the user was verified.
    pub fn verify(hwnd: isize, message: &str) -> Result<bool, String> {
        com();
        let f = windows_core::factory::<UserConsentVerifier, IUserConsentVerifierInterop>().map_err(|e| e.to_string())?;
        let op: IAsyncOperation<UserConsentVerificationResult> = unsafe { f.RequestVerificationForWindowAsync(HWND(hwnd as *mut _), &HSTRING::from(message)) }.map_err(|e| e.to_string())?;
        let r = op.join().map_err(|e| e.to_string())?;
        Ok(r == UserConsentVerificationResult::Verified)
    }
}

#[cfg(not(windows))]
mod hello {
    pub fn available() -> bool {
        false
    }
    pub fn window() -> isize {
        0
    }
    pub fn verify(_: isize, _: &str) -> Result<bool, String> {
        Err("Windows Hello is only on Windows".into())
    }
}

/// The lock screen and its timers.
pub struct Lock {
    pub locked: bool,
    since: Instant,
    rx: Option<Receiver<Result<bool, String>>>,
    err: Option<String>,
    last_input: Instant,
    asked: bool,
    /// Test switch: no automatic Windows Hello prompt.
    no_prompt: bool,
}

impl Lock {
    pub fn new(locked: bool) -> Self {
        let test = std::env::var_os("DEVSUITE_NATIVE_LOCK").is_some();
        Self { locked: locked || test, since: Instant::now(), rx: None, err: None, last_input: Instant::now(), asked: false, no_prompt: test }
    }

    pub fn lock(&mut self) {
        if hello_now() {
            self.locked = true;
            self.since = Instant::now();
            self.asked = false;
            self.err = None;
        }
    }

    fn ask(&mut self) {
        if self.rx.is_some() {
            return;
        }
        let hwnd = hello::window();
        let (tx, rx) = channel();
        self.rx = Some(rx);
        self.asked = true;
        self.err = None;
        let msg = t("Mở khoá DevSuite").to_string();
        std::thread::spawn(move || {
            let _ = tx.send(hello::verify(hwnd, &msg));
        });
    }

    /// Runs every frame. Returns true while locked: the caller then draws nothing else.
    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette, idle_min: u32) -> bool {
        let ctx = ui.ctx().clone();
        if ctx.input(|i| !i.events.is_empty() || i.pointer.is_moving()) {
            self.last_input = Instant::now();
        }
        if !self.locked {
            if idle_min > 0 {
                if self.last_input.elapsed() > Duration::from_secs(idle_min as u64 * 60) {
                    self.lock();
                } else {
                    ctx.request_repaint_after(Duration::from_secs(20));
                }
            }
            if !self.locked {
                return false;
            }
        }
        if let Some(r) = self.rx.as_ref().and_then(|r| r.try_recv().ok()) {
            self.rx = None;
            match r {
                Ok(true) => {
                    self.locked = false;
                    self.last_input = Instant::now();
                    return false;
                }
                Ok(false) => self.err = Some(t("Chưa xác minh được, thử lại.").into()),
                Err(e) => self.err = Some(e),
            }
        }
        // Ask once by itself, a moment after the screen shows.
        if !self.asked && !self.no_prompt && self.since.elapsed() > Duration::from_millis(500) && ctx.input(|i| i.focused) {
            self.ask();
        }
        if self.rx.is_some() || !self.asked {
            ctx.request_repaint_after(Duration::from_millis(150));
        }
        let avail = hello_state();
        egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg)).show(ui, |ui| {
            let r = ui.max_rect();
            // Soft rings behind the lock.
            let c = r.center() - egui::vec2(0.0, 90.0);
            for (i, a) in [(128.0, 10u8), (96.0, 16), (66.0, 26)] {
                ui.painter().circle_filled(c, i, p.accent.gamma_multiply(a as f32 / 255.0));
            }
            lock_icon(ui.painter(), c, p);
            let mut col = ui.new_child(egui::UiBuilder::new().max_rect(egui::Rect::from_center_size(r.center() + egui::vec2(0.0, 154.0), egui::vec2(460.0, 200.0))).layout(egui::Layout::top_down(egui::Align::Center)));
            col.label(RichText::new(t("DevSuite đang khoá")).family(crate::theme::semibold()).size(22.0).color(p.fg));
            col.add_space(4.0);
            col.label(RichText::new(t("Xác minh bằng Windows Hello (khuôn mặt, vân tay hoặc PIN) để tiếp tục.")).size(13.0).color(p.fg2));
            col.add_space(16.0);
            let busy = self.rx.is_some();
            let label = if busy { t("Đang chờ Windows Hello…") } else { t("Mở khoá") };
            let b = col.add_enabled(!busy && avail != Some(false), egui::Button::new(RichText::new(label).size(14.0).color(egui::Color32::WHITE)).fill(p.accent).corner_radius(8).min_size(egui::vec2(180.0, 36.0)));
            if b.clicked() || (!busy && col.input(|i| i.key_pressed(egui::Key::Enter))) {
                self.ask();
            }
            if avail == Some(false) {
                col.add_space(8.0);
                col.label(RichText::new(t("Windows Hello chưa được thiết lập trên máy này.")).size(12.0).color(crate::kit::RED));
            }
            if let Some(e) = &self.err {
                col.add_space(8.0);
                col.label(RichText::new(e).size(12.0).color(crate::kit::RED));
            }
        });
        true
    }
}

/// A padlock drawn with shapes.
fn lock_icon(painter: &egui::Painter, c: egui::Pos2, p: &Palette) {
    let body = egui::Rect::from_center_size(c + egui::vec2(0.0, 10.0), egui::vec2(52.0, 40.0));
    let stroke = egui::Stroke::new(6.0, p.accent);
    let r = 15.0;
    let top = body.top();
    let pts: Vec<egui::Pos2> = (0..=24).map(|i| {
        let a = std::f32::consts::PI * (i as f32 / 24.0);
        egui::pos2(c.x - r * a.cos(), top - 2.0 - r * a.sin())
    }).collect();
    painter.line_segment([egui::pos2(c.x - r, top), egui::pos2(c.x - r, top - 2.0)], stroke);
    painter.line_segment([egui::pos2(c.x + r, top), egui::pos2(c.x + r, top - 2.0)], stroke);
    painter.add(egui::Shape::line(pts, stroke));
    painter.rect_filled(body, 8.0, p.accent);
    painter.circle_filled(body.center() - egui::vec2(0.0, 3.0), 5.0, p.bg);
    painter.rect_filled(egui::Rect::from_center_size(body.center() + egui::vec2(0.0, 5.0), egui::vec2(4.0, 10.0)), 2.0, p.bg);
}

// ---------- Backup ----------

/// Settings files copied, relative to the data folder.
const FILES: [&str; 7] = ["native.json", "native-code.json", "native-git.json", "native-mermaid.json", "native-mermaid-history.json", "native-terminal.json", "linux/hosts.json"];
const MANIFEST: &str = "devsuite-backup.json";
const STRATA: &str = "strata-connections.json";
/// Backups kept per computer.
const KEEP: usize = 20;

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

fn machine() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into())
}

#[derive(Clone)]
pub struct Backup {
    pub dir: PathBuf,
    pub machine: String,
    /// "2026-12-12 09:30".
    pub at: String,
    pub files: usize,
}

/// Database connections without any password field.
fn strip_passwords(v: &mut Value) {
    match v {
        Value::Object(m) => {
            m.retain(|k, _| !k.eq_ignore_ascii_case("password") && k != "passphrase");
            m.values_mut().for_each(strip_passwords);
        }
        Value::Array(a) => a.iter_mut().for_each(strip_passwords),
        _ => {}
    }
}

/// Copies the settings into a new dated folder under `root`. Returns that folder.
pub fn make(root: &Path) -> Result<PathBuf, String> {
    let data = data_dir();
    let now = chrono::Local::now();
    let dir = root.join(machine()).join(now.format("%Y-%m-%d_%H%M%S").to_string());
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let mut files = vec![];
    for f in FILES {
        let src = data.join(f);
        if src.is_file() {
            let dst = dir.join(f);
            if let Some(d) = dst.parent() {
                std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
            }
            std::fs::copy(&src, &dst).map_err(|e| format!("{f}: {e}"))?;
            files.push(f.to_string());
        }
    }
    if let Some(mut v) = std::fs::read_to_string(strata_file()).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()) {
        strip_passwords(&mut v);
        std::fs::write(dir.join(STRATA), serde_json::to_string_pretty(&v).unwrap_or_default()).map_err(|e| e.to_string())?;
        files.push(STRATA.into());
    }
    let m = json!({ "version": 1, "machine": machine(), "at": now.format("%Y-%m-%d %H:%M").to_string(), "app": env!("CARGO_PKG_VERSION"), "files": files });
    std::fs::write(dir.join(MANIFEST), serde_json::to_string_pretty(&m).unwrap_or_default()).map_err(|e| e.to_string())?;
    // Keep the newest few of this computer.
    let mine: Vec<Backup> = list(root).into_iter().filter(|b| b.machine == machine()).collect();
    for old in mine.iter().skip(KEEP) {
        let _ = std::fs::remove_dir_all(&old.dir);
    }
    Ok(dir)
}

/// Every backup under `root`, newest first.
pub fn list(root: &Path) -> Vec<Backup> {
    let mut out = vec![];
    let Ok(machines) = std::fs::read_dir(root) else { return out };
    for m in machines.flatten().filter(|e| e.path().is_dir()) {
        let Ok(items) = std::fs::read_dir(m.path()) else { continue };
        for b in items.flatten() {
            let Some(v) = std::fs::read_to_string(b.path().join(MANIFEST)).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()) else { continue };
            out.push(Backup {
                dir: b.path(),
                machine: v["machine"].as_str().unwrap_or_default().to_string(),
                at: v["at"].as_str().unwrap_or_default().to_string(),
                files: v["files"].as_array().map_or(0, |a| a.len()),
            });
        }
    }
    out.sort_by(|a, b| b.dir.file_name().cmp(&a.dir.file_name()));
    out
}

/// The newest backup of this computer was made within `hours`.
pub fn recent(root: &Path, hours: i64) -> bool {
    list(root).into_iter().find(|b| b.machine == machine()).and_then(|b| chrono::NaiveDateTime::parse_from_str(&b.at, "%Y-%m-%d %H:%M").ok()).is_some_and(|t| (chrono::Local::now().naive_local() - t).num_hours() < hours)
}

fn pending_file() -> PathBuf {
    data_dir().join("restore-pending.txt")
}

/// Marks a backup to be restored on the next start.
pub fn stage_restore(b: &Path) -> Result<(), String> {
    std::fs::create_dir_all(data_dir()).map_err(|e| e.to_string())?;
    std::fs::write(pending_file(), b.to_string_lossy().as_bytes()).map_err(|e| e.to_string())
}

/// Applies a staged restore (before anything is loaded). Returns a note for the user.
pub fn apply_pending() -> Option<Result<String, String>> {
    let pf = pending_file();
    let src = PathBuf::from(std::fs::read_to_string(&pf).ok()?.trim());
    let _ = std::fs::remove_file(&pf);
    Some(restore(&src, &data_dir(), &strata_file()))
}

fn restore(src: &Path, data: &Path, strata: &Path) -> Result<String, String> {
    if !src.join(MANIFEST).is_file() {
        return Err(t("Không tìm thấy bản sao lưu để khôi phục").into());
    }
    // The current files first, so the restore can be undone by hand.
    let keep = data.join("before-restore").join(chrono::Local::now().format("%Y-%m-%d_%H%M%S").to_string());
    let mut n = 0;
    for f in FILES {
        let from = src.join(f);
        if !from.is_file() {
            continue;
        }
        let to = data.join(f);
        if to.is_file() {
            let k = keep.join(f);
            if let Some(d) = k.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let _ = std::fs::copy(&to, &k);
        }
        if let Some(d) = to.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        std::fs::copy(&from, &to).map_err(|e| format!("{f}: {e}"))?;
        n += 1;
    }
    // Connections: only the ones missing here are added (they come without passwords).
    let mut added = 0;
    if let Some(theirs) = std::fs::read_to_string(src.join(STRATA)).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()) {
        let mut ours = match std::fs::read_to_string(strata) {
            Ok(s) if !s.trim().is_empty() => serde_json::from_str::<Value>(&s).map_err(|e| e.to_string())?,
            _ => json!({ "version": theirs["version"].clone(), "connections": [] }),
        };
        if let (Some(list), Some(new)) = (ours["connections"].as_array().cloned(), theirs["connections"].as_array()) {
            let mut list = list;
            for c in new {
                if !list.iter().any(|o| o["id"] == c["id"]) {
                    list.push(c.clone());
                    added += 1;
                }
            }
            if added > 0 {
                if strata.is_file() {
                    let _ = std::fs::create_dir_all(&keep);
                    let _ = std::fs::copy(strata, keep.join(STRATA));
                }
                ours["connections"] = Value::Array(list);
                if let Some(d) = strata.parent() {
                    std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
                }
                std::fs::write(strata, serde_json::to_string_pretty(&ours).unwrap_or_default()).map_err(|e| e.to_string())?;
            }
        }
    }
    Ok(crate::i18n::tf(format!("Đã khôi phục {n} file cài đặt, thêm {added} kết nối DB")))
}

/// Starts a new copy of the app (after this one has saved and closed).
pub fn relaunch() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).spawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_and_restore() {
        let base = std::env::temp_dir().join(format!("devsuite-bk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (data, root, strata) = (base.join("data"), base.join("od"), base.join("strata").join("connections.json"));
        std::fs::create_dir_all(data.join("linux")).unwrap();
        std::fs::create_dir_all(strata.parent().unwrap()).unwrap();
        std::fs::write(data.join("native.json"), r#"{"preset":"dark"}"#).unwrap();
        std::fs::write(data.join("linux/hosts.json"), "[]").unwrap();
        std::fs::write(&strata, r#"{"version":1,"connections":[{"id":"a","name":"A","password":"enc:v1:xx","ssh":{"password":"p"}}]}"#).unwrap();
        std::env::set_var("DEVSUITE_NATIVE_DATA_DIR", &data);
        std::env::set_var("DEVSUITE_NATIVE_STRATA_DIR", strata.parent().unwrap());
        let dir = make(&root).unwrap();
        let saved = std::fs::read_to_string(dir.join(STRATA)).unwrap();
        assert!(!saved.contains("password") && saved.contains("\"A\""), "{saved}");
        assert_eq!(list(&root).len(), 1);
        assert!(recent(&root, 1));
        // Another computer: no connections yet, other settings.
        let other = base.join("other");
        let ostrata = other.join("strata.json");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("native.json"), r#"{"preset":"white"}"#).unwrap();
        let note = restore(&dir, &other, &ostrata).unwrap();
        assert!(note.contains('2') && note.contains('1'), "{note}");
        assert!(std::fs::read_to_string(other.join("native.json")).unwrap().contains("dark"));
        assert!(std::fs::read_to_string(&ostrata).unwrap().contains("\"a\""));
        // The replaced file was kept.
        let kept = std::fs::read_dir(other.join("before-restore")).unwrap().next().unwrap().unwrap().path();
        assert!(std::fs::read_to_string(kept.join("native.json")).unwrap().contains("white"));
        // Restoring again adds no duplicate connection.
        restore(&dir, &other, &ostrata).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&ostrata).unwrap()).unwrap();
        assert_eq!(v["connections"].as_array().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&base);
    }
}
