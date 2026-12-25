//! DevSuite with a native Rust UI: one GPU-drawn egui window, no WebView. Tools call the Rust
//! backend (devsuite_server) directly instead of going through HTTP and JavaScript.
//!
//! Phase 1 ports the shell (sidebar, shortcuts, background presets), OneDrive and the docked
//! Arke. The other tools still run in the WebView app until they are ported (docs/native-ui.md).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod api;
mod apix;
mod i18n;
mod backend;
mod code;
mod preview;
mod syntax;
mod mermaid;
mod terminal;
mod calendar;
mod database;
mod dbx;
mod elastic;
mod git;
mod gitmerge;
mod linux;
mod onedrive;
mod theme;
mod icons;
mod kit;
mod palette;
mod shell;
mod secure;
mod vietkey;
mod vnengine;
mod tb_markdown;
mod tb_table;
#[allow(dead_code)] mod tb_cheat;
#[allow(dead_code)] mod tb_env;
#[allow(dead_code)] mod tb_json;
#[allow(dead_code)] mod tb_calc;
#[allow(dead_code)] mod tb_fake;
#[allow(dead_code)] mod tb_snippets;
#[allow(dead_code)] mod tb_encode;
#[allow(dead_code)] mod tb_color;
#[allow(dead_code)] mod tb_sysmon;
#[allow(dead_code)] mod tb_time;
#[allow(dead_code)] mod tb_notes;
#[allow(dead_code)] mod tb_diff;
#[allow(dead_code)] mod tb_regex;
#[allow(dead_code)] mod tb_qr;
#[allow(dead_code)] mod tb_image;
mod toolbox;
#[allow(dead_code)] mod tb_logview;
#[allow(dead_code)] mod tb_text;
#[allow(dead_code)] mod tb_timer;
#[allow(dead_code)] mod tb_format;
#[allow(dead_code)] mod tb_net;
#[allow(dead_code)] mod tb_units;
#[allow(dead_code)] mod tb_unicode;

use eframe::egui::{self, Color32, RichText};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
enum Tool {
    Database,
    Api,
    Code,
    Git,
    Terminal,
    Calendar,
    Mermaid,
    Linux,
    OneDrive,
    Arke,
    Vietkey,
    Toolbox,
}

impl Tool {
    const ALL: [Tool; 12] = [Tool::Database, Tool::Api, Tool::Code, Tool::Git, Tool::Terminal, Tool::Calendar, Tool::Mermaid, Tool::Linux, Tool::OneDrive, Tool::Toolbox, Tool::Arke, Tool::Vietkey];
    fn label(self) -> &'static str {
        match self {
            Tool::Database => "Database",
            Tool::Api => "API",
            Tool::Code => "Code",
            Tool::Git => "Git",
            Tool::Terminal => "Terminal",
            Tool::Calendar => "Calendar",
            Tool::Mermaid => "Mermaid",
            Tool::Linux => "Linux",
            Tool::OneDrive => "OneDrive",
            Tool::Arke => "Arke",
            Tool::Vietkey => "Vietkey",
            Tool::Toolbox => "Toolbox",
        }
    }
    /// The name shown in the sidebar and pane headers (translated where it has a local name).
    fn display(self) -> &'static str {
        match self {
            Tool::Calendar => crate::i18n::t("Lịch"),
            Tool::Vietkey => crate::i18n::t("Gõ Việt"),
            Tool::Toolbox => crate::i18n::t("Tiện ích"),
            t => t.label(),
        }
    }
    fn icon(self) -> &'static str {
        match self {
            Tool::Database => "database",
            Tool::Api => "api",
            Tool::Code => "code",
            Tool::Git => "git",
            Tool::Terminal => "terminal",
            Tool::Calendar => "calendar",
            Tool::Mermaid => "mermaid",
            Tool::Linux => "linux",
            Tool::OneDrive => "onedrive",
            Tool::Arke => "arke",
            Tool::Vietkey => "vietkey",
            Tool::Toolbox => "zap",
        }
    }
}

/// Things a tool asks the shell to do.
pub enum Action {
    OpenInArke(PathBuf),
    OpenTerminal(PathBuf),
    OpenInGit(PathBuf),
    /// The history of a file (false), or who wrote each of its lines (true), in Git.
    GitFile(PathBuf, bool),
    OpenInCode(PathBuf),
    OpenInMermaid(PathBuf),
    /// An ssh session in a Terminal tab: (tab title, ssh arguments).
    Ssh(String, Vec<String>),
}

/// App-wide settings (native.json): one language, background and accent for every tool, plus
/// the sidebar layout, split view and display options.
///
/// Every field has a default and every `Tool` is read leniently (`lenient`), so a file from an
/// older build (a field missing) or a newer one (a tool this build does not know) still loads.
#[derive(Serialize, Deserialize)]
struct Settings {
    #[serde(default = "default_preset")]
    preset: String,
    #[serde(default = "default_tool", deserialize_with = "lenient::tool")]
    tool: Tool,
    #[serde(default)]
    onedrive_cwd: Option<PathBuf>,
    /// "vi" or "en".
    #[serde(default = "default_lang")]
    lang: String,
    /// The user's own background colour, over the preset.
    #[serde(default)]
    bg: Option<[u8; 3]>,
    #[serde(default)]
    accent: Option<[u8; 3]>,
    /// Database and API keep Strata's / Relay's colours (as in the WebView app).
    #[serde(default = "yes")]
    product_colors: bool,
    /// Sidebar order (drag to change) and tools hidden from it.
    #[serde(default = "default_order", deserialize_with = "lenient::list")]
    order: Vec<Tool>,
    #[serde(default, deserialize_with = "lenient::list")]
    hidden: Vec<Tool>,
    /// "compact" (icons), "normal" (icon over label) or "wide" (icon and label).
    #[serde(default = "default_normal")]
    sidebar: String,
    /// The tool shown on the right in split view.
    #[serde(default, deserialize_with = "lenient::opt")]
    split: Option<Tool>,
    #[serde(default = "half")]
    split_frac: f32,
    /// The tool that left when split view was last closed: Ctrl+\ brings the same pair back.
    #[serde(default, deserialize_with = "lenient::opt")]
    split_last: Option<Tool>,
    /// Tools shown in their own window instead of the main one.
    #[serde(default, deserialize_with = "lenient::list")]
    popouts: Vec<Tool>,
    /// Popped-out windows kept above other windows.
    #[serde(default, deserialize_with = "lenient::list")]
    popout_top: Vec<Tool>,
    /// Where each popped-out window was last: tool label -> [x, y, width, height] in points.
    #[serde(default)]
    popout_rects: std::collections::BTreeMap<String, [f32; 4]>,
    /// Where the main window was last: [left, top] in physical pixels (exact on any mix of monitor
    /// scales), then [width, height] of its outer frame.
    #[serde(default)]
    main_rect: Option<[i32; 4]>,
    #[serde(default)]
    main_max: bool,
    /// "compact", "normal" or "comfy".
    #[serde(default = "default_normal")]
    density: String,
    #[serde(default = "one")]
    ui_scale: f32,
    #[serde(default)]
    contrast: bool,
    /// Light or dark with Windows.
    #[serde(default)]
    follow_system: bool,
    /// Windows' accent colour.
    #[serde(default)]
    system_accent: bool,
    #[serde(default)]
    palette_recent: Vec<String>,
    /// Ask for Windows Hello when DevSuite starts.
    #[serde(default)]
    lock_on_start: bool,
    /// Lock after this many idle minutes (0: never).
    #[serde(default)]
    lock_idle: u32,
    /// Back the settings up when closing, at most once a day.
    #[serde(default)]
    backup_auto: bool,
    /// The folder for backups instead of OneDrive. Text: a path that is none would stop the whole
    /// file from being saved.
    #[serde(default)]
    backup_dir: Option<String>,
    /// The first start's card (language, look, Gõ Việt) was not answered yet. Set only when there
    /// were no settings at all; a file from before this field never asks.
    #[serde(default)]
    welcome_due: bool,
    /// Once a day: a message with the tasks due and the saved dates coming up.
    #[serde(default = "yes")]
    due_note: bool,
    /// The day it was last given.
    #[serde(default)]
    due_day: String,
}

/// Readers for the `Tool` fields of native.json that skip a tool this build does not know (a newer
/// build's, or one renamed since) instead of failing the whole file.
mod lenient {
    use super::Tool;
    use serde::{Deserialize, Deserializer};

    fn one(v: serde_json::Value) -> Option<Tool> {
        serde_json::from_value(v).ok()
    }

    /// An unknown tool becomes the default one.
    pub fn tool<'de, D: Deserializer<'de>>(d: D) -> Result<Tool, D::Error> {
        Ok(one(serde_json::Value::deserialize(d)?).unwrap_or_else(super::default_tool))
    }

    /// An unknown tool becomes none.
    pub fn opt<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Tool>, D::Error> {
        Ok(Option::<serde_json::Value>::deserialize(d)?.and_then(one))
    }

    /// Unknown tools are dropped from the list.
    pub fn list<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Tool>, D::Error> {
        Ok(Vec::<serde_json::Value>::deserialize(d)?.into_iter().filter_map(one).collect())
    }
}

fn default_preset() -> String {
    "white".into()
}

/// A page that works on every PC: OneDrive's is a dead end where OneDrive is missing.
fn default_tool() -> Tool {
    Tool::Database
}

fn default_lang() -> String {
    "vi".into()
}

fn default_normal() -> String {
    "normal".into()
}

fn default_order() -> Vec<Tool> {
    Tool::ALL.to_vec()
}

fn half() -> f32 {
    0.5
}

fn one() -> f32 {
    1.0
}

fn yes() -> bool {
    true
}

impl Default for Settings {
    fn default() -> Self {
        serde_json::from_str("{}").unwrap()
    }
}

impl Settings {
    /// The palette every tool uses: the preset (or its light/dark twin when following Windows)
    /// with the custom background and accent, then high contrast if on.
    fn palette(&self, sys_dark: Option<bool>, sys_accent: Option<[u8; 3]>) -> theme::Palette {
        let mut id = self.preset.as_str();
        let mut bg = self.bg;
        if self.follow_system {
            if let Some(dark) = sys_dark {
                if theme::by_id(id).dark != dark {
                    id = if dark { "dark" } else { "white" };
                    bg = None;
                }
            }
        }
        let accent = if self.system_accent { sys_accent.or(self.accent) } else { self.accent };
        let p = theme::customize(theme::by_id(id), bg, accent);
        if self.contrast {
            theme::high_contrast(p)
        } else {
            p
        }
    }

    /// Every tool once, in the saved order.
    fn fix_order(&mut self) {
        let mut seen = vec![];
        self.order.retain(|t| {
            let new = !seen.contains(t);
            seen.push(*t);
            new
        });
        for t in Tool::ALL {
            if !self.order.contains(&t) {
                self.order.push(t);
            }
        }
    }

    fn visible(&self) -> Vec<Tool> {
        self.order.iter().copied().filter(|t| !self.hidden.contains(t)).collect()
    }
}

/// Tools that can share the window: Arke and Calendar are native child windows.
fn splittable(t: Tool) -> bool {
    !matches!(t, Tool::Arke | Tool::Calendar)
}

/// What Ctrl+Alt+P (and the sidebar's "own window" button) pops out: the tool with the keyboard,
/// unless it is a native child window that cannot leave the main window.
fn popout_target(active: Tool) -> Option<Tool> {
    splittable(active).then_some(active)
}

/// The tool to keep on the left when `t` opens on the right: the one there now if it can share
/// the window and is not `t`, else the one on the right now (the two swap), else the first of
/// `others` (sidebar order, not in their own window) that can. None: nothing can sit beside `t`.
fn split_left(left: Tool, right: Option<Tool>, t: Tool, others: &[Tool]) -> Option<Tool> {
    if splittable(left) && left != t {
        return Some(left);
    }
    if let Some(r) = right.filter(|r| splittable(*r) && *r != t) {
        return Some(r);
    }
    others.iter().copied().find(|x| splittable(*x) && *x != t)
}

/// Below this window width (points) a wide sidebar shows as the icon-over-label rail, so the
/// tools keep their room; the saved choice is kept and comes back when the window is wider.
const WIDE_SIDEBAR_MIN: f32 = 1000.0;

/// The sidebar style to draw for the saved one in a window `width` points wide.
fn sidebar_mode(saved: &str, width: f32) -> &'static str {
    match saved {
        "compact" => "compact",
        "wide" if width >= WIDE_SIDEBAR_MIN => "wide",
        _ => "normal",
    }
}

/// Between two sidebar tools, and the height of the arrows row under a list that does not fit.
const NAV_GAP: f32 = 2.0;
const NAV_MORE: f32 = 20.0;
/// Size of the settings popup's content (less in a short window) and the margin around it. The
/// height is the same on every tab: the tabs stay under the pointer when switching.
const SETTINGS_W: f32 = 384.0;
const SETTINGS_H: f32 = 540.0;
const SETTINGS_PAD: f32 = 12.0;

/// The settings popup's content height in a window `window` points high: 8 points stay free above
/// and below, the padding and border (1 px each side) included.
fn settings_height(window: f32) -> f32 {
    (window - 16.0 - 2.0 * SETTINGS_PAD - 2.0).clamp(160.0, SETTINGS_H)
}

/// The tabs of the settings popup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SettingsTab {
    Look,
    Display,
    Sidebar,
    Security,
    Backup,
}

impl SettingsTab {
    const ALL: [SettingsTab; 5] = [SettingsTab::Look, SettingsTab::Display, SettingsTab::Sidebar, SettingsTab::Security, SettingsTab::Backup];
    fn id(self) -> &'static str {
        match self {
            SettingsTab::Look => "look",
            SettingsTab::Display => "display",
            SettingsTab::Sidebar => "sidebar",
            SettingsTab::Security => "security",
            SettingsTab::Backup => "backup",
        }
    }
    fn label(self) -> &'static str {
        match self {
            SettingsTab::Look => crate::i18n::t("Giao diện"),
            SettingsTab::Display => crate::i18n::t("Hiển thị"),
            SettingsTab::Sidebar => crate::i18n::t("Thanh bên"),
            SettingsTab::Security => crate::i18n::t("Bảo mật"),
            SettingsTab::Backup => crate::i18n::t("Sao lưu"),
        }
    }
    fn by_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.id() == id)
    }
}

/// A theme's name in the app's language; the user's own themes keep theirs, marked ★.
fn theme_name(t: &theme::Palette) -> String {
    match t.id {
        "white" => crate::i18n::t("Trắng").into(),
        "paper" => crate::i18n::t("Giấy (ấm)").into(),
        "mist" => crate::i18n::t("Sương (xanh nhạt)").into(),
        "mint" => crate::i18n::t("Bạc hà").into(),
        "rose" => crate::i18n::t("Hoa hồng").into(),
        "dark" => crate::i18n::t("Tối").into(),
        "midnight" => crate::i18n::t("Xanh đêm (navy)").into(),
        "graphite" => crate::i18n::t("Than chì (đen)").into(),
        id if id.starts_with(theme::CUSTOM_PREFIX) => format!("★ {}", t.label),
        _ => t.label.into(),
    }
}

/// The tool Ctrl+\ opens on the right of `left`: the one there last time, else the first of
/// `others` (sidebar order), leaving out tools in their own window (`popped`).
fn split_partner(left: Tool, last: Option<Tool>, others: &[Tool], popped: &[Tool]) -> Option<Tool> {
    let fits = |t: &Tool| splittable(*t) && *t != left && !popped.contains(t);
    last.filter(|t| fits(t)).or_else(|| others.iter().copied().find(|t| fits(t)))
}
/// The narrowest a split pane gets, when the window has room for two that wide.
const SPLIT_MIN: f32 = 320.0;

/// How many of `n` sidebar tools, `row` high, show whole in `room`, and whether some are left over
/// (room for the arrows row is then kept). At least one shows, however little room there is.
fn nav_fit(n: usize, room: f32, row: f32) -> (usize, bool) {
    let rows = |h: f32| (((h + NAV_GAP) / (row + NAV_GAP) + 0.001).floor() as usize).max(1);
    if n <= rows(room) {
        (n, false)
    } else {
        (rows(room - NAV_GAP - NAV_MORE), true)
    }
}

/// The buttons at the foot of the sidebar, from the bottom corner on.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Foot {
    Settings,
    Bell,
    Keys,
    PopOut,
    Viet,
    Split,
}

/// The foot buttons to show: Gõ Việt's while it runs, split view's while it is on.
fn foot_buttons(viet: bool, split: bool) -> Vec<Foot> {
    let mut v = vec![Foot::Settings, Foot::Bell, Foot::Keys, Foot::PopOut];
    if viet {
        v.push(Foot::Viet);
    }
    if split {
        v.push(Foot::Split);
    }
    v
}

/// Whether the `foot` buttons under the icon-over-label rail go two to a row: when, stacked, they
/// leave too little of `room` for every tool.
fn foot_paired(tools: usize, room: f32, row: f32, foot: usize) -> bool {
    nav_fit(tools, room - foot as f32 * 36.0 - 6.0, row).1
}

/// The first tool to show so that tool `i` is among the `fit` on screen, moving as little as possible.
fn nav_reveal(first: usize, fit: usize, i: usize) -> usize {
    first.min(i).max((i + 1).saturating_sub(fit))
}

/// Wheel travel to whole tools: `dy` points more (positive: up) on top of `acc`, one tool every
/// `step` points. Returns the tools to move by (positive: down) and the travel left over.
fn nav_wheel(acc: f32, dy: f32, step: f32) -> (isize, f32) {
    let acc = acc - dy;
    let n = (acc / step).trunc();
    (n as isize, acc - n * step)
}

/// Width of the left pane for the saved share: 20-80 %, and no pane under `SPLIT_MIN` (halves
/// when the window is too narrow for two).
fn split_width(total: f32, frac: f32) -> f32 {
    let min = SPLIT_MIN.min(total * 0.5);
    (total * frac.clamp(0.2, 0.8)).max(min).min(total - min).round()
}

/// The pane (true: the right one) that gets files dragged or dropped at `pos`; None: neither, they
/// are outside both. With no position known, the pane with the keyboard (`right_active`).
fn drop_pane(pos: Option<egui::Pos2>, area: egui::Rect, lw: f32, right_active: bool) -> Option<bool> {
    match pos {
        None => Some(right_active),
        Some(q) => area.contains(q).then(|| q.x >= area.min.x + lw),
    }
}

/// No DevSuite settings of any kind in the data folder: nobody has used it here yet. A folder that
/// cannot be read is no first start.
fn first_start(data: &std::path::Path) -> bool {
    match std::fs::read_dir(data) {
        Ok(mut l) => !l.any(|e| e.map_or(true, |e| e.file_name().to_string_lossy().starts_with("native"))),
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    }
}

/// native-vietkey.json with "start with DevSuite" as answered on the first start, from its text now
/// (None: no file). Ok(None): it says so already (on is the default). Err: not readable settings.
fn vietkey_choice(now: Option<&str>, on: bool) -> Result<Option<String>, String> {
    let mut v: serde_json::Value = match now {
        None => serde_json::json!({}),
        Some(s) => serde_json::from_str(s.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())?,
    };
    let Some(o) = v.as_object_mut() else { return Err("native-vietkey.json".into()) };
    if o.get("autostart").and_then(|x| x.as_bool()).unwrap_or(true) == on {
        return Ok(None);
    }
    o.insert("autostart".into(), on.into());
    serde_json::to_string_pretty(&v).map(Some).map_err(|e| e.to_string())
}

/// What a click on a sidebar tool does with Ctrl or Shift held.
#[derive(Clone, Copy, Debug, PartialEq)]
enum NavClick {
    Show,
    /// Ctrl+click: in the right pane.
    Split,
    /// Shift+click: in its own window.
    PopOut,
}

/// Ctrl+click opens a tool on the right, Shift+click in its own window. Tools that cannot share
/// the window (Arke, Calendar) and tools already in their own window are just shown.
fn nav_click(t: Tool, popped: bool, ctrl: bool, shift: bool) -> NavClick {
    if !splittable(t) || popped {
        NavClick::Show
    } else if ctrl {
        NavClick::Split
    } else if shift {
        NavClick::PopOut
    } else {
        NavClick::Show
    }
}

/// The sidebar order after dragging `tool` to slot `idx` (0: before the first entry,
/// `list.len()`: after the last).
fn reorder(list: &[Tool], tool: Tool, idx: usize) -> Vec<Tool> {
    let mut out = list.to_vec();
    let Some(from) = out.iter().position(|t| *t == tool) else { return out };
    out.remove(from);
    let to = if idx > from { idx - 1 } else { idx };
    out.insert(to.min(out.len()), tool);
    out
}

/// Ctrl+1 … Ctrl+9, Ctrl+0: the index of the sidebar tool to show. Not with Alt (AltGr is Ctrl+Alt
/// on Windows and types characters such as @ or { on many keyboards) nor Shift.
fn nav_key(m: egui::Modifiers, key: egui::Key) -> Option<usize> {
    const KEYS: [egui::Key; 10] = [egui::Key::Num1, egui::Key::Num2, egui::Key::Num3, egui::Key::Num4, egui::Key::Num5, egui::Key::Num6, egui::Key::Num7, egui::Key::Num8, egui::Key::Num9, egui::Key::Num0];
    if !m.ctrl || m.alt || m.shift {
        return None;
    }
    KEYS.iter().position(|k| *k == key)
}

/// Whether the page on screen has its own use for a key the shell would take first (Ctrl+K,
/// Ctrl+Shift+N, Ctrl+digits): what its tooltips promise works, as in the tool's own window.
/// `page` is the Toolbox page on screen; `md_editor`: the Markdown page's editor has the keyboard.
fn tool_keeps(t: Tool, page: Option<&str>, md_editor: bool, m: egui::Modifiers, key: egui::Key) -> bool {
    use egui::Key;
    if !m.ctrl || m.alt {
        return false;
    }
    match (t, key, m.shift) {
        // Ctrl+K is the shell's (cut to the end of the line), Ctrl+0 the default font size.
        (Tool::Terminal, Key::K | Key::Num0, false) => true,
        // Its tabs. Not used (no server chosen, a dialog open): the shell acts after the page.
        (Tool::Linux, Key::Num1 | Key::Num2 | Key::Num3 | Key::Num4 | Key::Num5 | Key::Num6, false) => true,
        // New folder.
        (Tool::OneDrive, Key::N, true) => true,
        // A link; the quick converter.
        (Tool::Toolbox, Key::K, false) => page == Some("units") || (page == Some("markdown") && md_editor),
        _ => false,
    }
}

/// Takes the first Ctrl+digit press of a tool in `vis` out of the input, except those `keeps`
/// leaves to the tool on screen.
fn take_nav_key(ctx: &egui::Context, vis: &[Tool], keeps: impl Fn(egui::Modifiers, egui::Key) -> bool) -> Option<Tool> {
    ctx.input_mut(|i| {
        let mut hit = None;
        i.events.retain(|e| match e {
            egui::Event::Key { key, pressed: true, modifiers, .. } if hit.is_none() && !keeps(*modifiers, *key) => match nav_key(*modifiers, *key).and_then(|n| vis.get(n).copied()) {
                Some(t) => {
                    hit = Some(t);
                    false
                }
                None => true,
            },
            _ => true,
        });
        hit
    })
}

/// Terminal's Ctrl+= / Ctrl+- / Ctrl+0 set its own font size: taken once it has read them, or egui
/// would zoom the whole app as well at the end of the frame.
fn eat_zoom_keys(ctx: &egui::Context) {
    use egui::Key;
    ctx.input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Key { key: Key::Equals | Key::Plus | Key::Minus | Key::Num0, modifiers, .. } if modifiers.ctrl && !modifiers.alt)));
}

/// Whether the main window is minimised: nothing is drawn in it then, and `App::ui` may not run.
fn hidden(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.viewport().visible()) == Some(false)
}

/// Windows is shutting down or signing out: no question may hold that up.
#[cfg(windows)]
fn windows_closing() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SHUTTINGDOWN};
    unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) != 0 }
}

#[cfg(not(windows))]
fn windows_closing() -> bool {
    false
}

/// Whether closing the main window has to be asked about first.
fn close_needs_ask(losses: usize, confirmed: bool, restarting: bool, shot: bool, shutdown: bool) -> bool {
    losses > 0 && !confirmed && !restarting && !shot && !shutdown
}

/// What the shell asks of the tools besides drawing. A tool that has something to say has an
/// inherent `pub fn` of the same name and parameters, which Rust picks over these empty ones.
#[allow(dead_code)]
trait ToolHooks {
    /// Work in progress that closing DevSuite would cut off, in the user's words; None when idle
    /// (an idle shell or a finished command is not work).
    fn busy(&self) -> Option<String> {
        None
    }
    /// Takes in finished background work and goes on with the next step while the tool is not
    /// drawn. Must not draw or open a window, and must not ask for frames when nothing runs.
    fn background(&mut self, _ctx: &egui::Context) {}
    /// Writes what is only in memory yet, now.
    fn flush(&mut self) {}
}

impl ToolHooks for git::Git {}
impl ToolHooks for api::Api {}
impl ToolHooks for database::Database {}
impl ToolHooks for linux::Linux {}
impl ToolHooks for onedrive::OneDrive {}
impl ToolHooks for terminal::Terminal {}
impl ToolHooks for code::Code {}

fn settings_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native.json")
}


// ---------- Docked Arke ----------

/// Where docking stands, as the dock thread last saw it.
const ARKE_IDLE: u8 = 0;
const ARKE_STARTING: u8 = 1;
const ARKE_DOCKED: u8 = 2;
/// The user closed Arke's window.
const ARKE_CLOSED: u8 = 3;
/// Starting or docking failed; the error is in `ArkeDock::error`.
const ARKE_FAILED: u8 = 4;

/// What the Arke tab shows under (or instead of) Arke's window.
#[derive(Debug, PartialEq)]
enum ArkeView {
    /// No arke.exe on this computer.
    Missing,
    Starting,
    Docked,
    /// Arke is in its own window (popped out): a click docks it again.
    PoppedOut,
    /// Not running (never started, closed, or failed with `detail`).
    NotRunning { closed: bool, detail: Option<String> },
}

/// The view for a state. Errors that only mean "nothing to dock yet" (DevSuite's own window not
/// found, e.g. while it is still being created) read as "not running" with no detail.
fn arke_view(has_exe: bool, phase: u8, popped: bool, error: &str) -> ArkeView {
    if !has_exe {
        return ArkeView::Missing;
    }
    match phase {
        ARKE_STARTING => ArkeView::Starting,
        ARKE_DOCKED => ArkeView::Docked,
        _ if popped => ArkeView::PoppedOut,
        ARKE_CLOSED => ArkeView::NotRunning { closed: true, detail: None },
        ARKE_FAILED if !error.is_empty() && !error.contains("window not found") => ArkeView::NotRunning { closed: false, detail: Some(error.to_string()) },
        _ => ArkeView::NotRunning { closed: false, detail: None },
    }
}

/// Whether the dock thread should keep waking (every half second, for `arke_dock::tick`) after
/// handling `action` and ending in `phase`: only while Arke is docked and shown.
fn dock_live(phase: u8, action: &str) -> bool {
    phase == ARKE_DOCKED && !matches!(action, "hide" | "release" | "close")
}

/// Adds `next` to the requests the dock thread has not started. Only the latest place matters, so a
/// request replaces the one before it, except a "show" with a folder to open and a "release" or
/// "close": dropping those lost the folder (a menu still closing over Arke sends "hide" right after)
/// or left Arke docked.
fn queue_dock(queue: &mut Vec<devsuite_server::arke_dock::DockReq>, next: devsuite_server::arke_dock::DockReq) {
    let is_show = |r: &devsuite_server::arke_dock::DockReq| r.action == "show";
    if queue.last().is_some_and(|l| l.path.is_none() && !matches!(l.action.as_str(), "release" | "close") && !(is_show(l) && next.action == "bounds")) {
        queue.pop();
    }
    match queue.last_mut() {
        // One "show", at the newest place and with the newest folder.
        Some(l) if is_show(l) && matches!(next.action.as_str(), "show" | "bounds") => {
            (l.x, l.y, l.w, l.h) = (next.x, next.y, next.w, next.h);
            if next.path.is_some() {
                l.path = next.path;
            }
        }
        _ => queue.push(next),
    }
}

/// Arke docking runs on its own thread: starting Arke can take seconds and must not block drawing.
struct ArkeDock {
    exe: Option<PathBuf>,
    tx: Sender<devsuite_server::arke_dock::DockReq>,
    /// One of the ARKE_* states.
    phase: Arc<std::sync::atomic::AtomicU8>,
    /// The last error, as the backend gave it.
    error: Arc<Mutex<String>>,
    shown: bool,
    /// Popped out by the user: not docked again until asked.
    popped: bool,
    last: Option<egui::Rect>,
    pending: Option<PathBuf>,
    /// Hidden for now because a popup or dialog of DevSuite is over it (`cover`).
    covered: bool,
    /// Frames still to draw so an overlay's closing is noticed.
    follow: u8,
}

/// Arke's window docked in this process's main window, and its process. Only a direct child window
/// of another process, run from the same file name as `exe`, counts (the Calendar's is our own).
#[cfg(windows)]
fn docked_window(exe: &std::path::Path) -> Option<(isize, u32)> {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM};
    use windows::Win32::System::Threading::{GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindow, GetWindowThreadProcessId, GW_CHILD, GW_HWNDNEXT};
    struct Search {
        name: String,
        me: u32,
        found: Option<(isize, u32)>,
    }
    fn exe_of(pid: u32) -> Option<String> {
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
            let mut buf = [0u16; 1024];
            let mut n = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n).is_ok();
            let _ = CloseHandle(h);
            ok.then(|| String::from_utf16_lossy(&buf[..n as usize]))
        }
    }
    unsafe fn pid_of(h: HWND) -> u32 {
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(h, Some(&mut pid as *mut u32)) };
        pid
    }
    unsafe extern "system" fn each(top: HWND, lp: LPARAM) -> windows_core::BOOL {
        let s = unsafe { &mut *(lp.0 as *mut Search) };
        unsafe {
            if pid_of(top) != s.me {
                return true.into();
            }
            let mut kid = GetWindow(top, GW_CHILD).ok();
            // Bounded: the list can change while it is walked.
            for _ in 0..256 {
                let Some(h) = kid else { break };
                let pid = pid_of(h);
                if pid != 0 && pid != s.me && exe_of(pid).is_some_and(|p| p.rsplit('\\').next().is_some_and(|n| n.eq_ignore_ascii_case(&s.name))) {
                    s.found = Some((h.0 as isize, pid));
                    return false.into();
                }
                kid = GetWindow(h, GW_HWNDNEXT).ok();
            }
        }
        true.into()
    }
    let mut s = Search { name: exe.file_name()?.to_string_lossy().into_owned(), me: unsafe { GetCurrentProcessId() }, found: None };
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut s as *mut Search as isize));
    }
    s.found
}

/// Whether that window was closed (its handle is gone, or names another program's window by now).
/// A hidden or hung one still exists.
#[cfg(windows)]
fn window_gone((h, pid): (isize, u32)) -> bool {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsWindow};
    let h = HWND(h as *mut core::ffi::c_void);
    let mut now = 0u32;
    unsafe {
        if !IsWindow(Some(h)).as_bool() {
            return true;
        }
        GetWindowThreadProcessId(h, Some(&mut now as *mut u32));
    }
    now != pid
}

#[cfg(not(windows))]
fn docked_window(_exe: &std::path::Path) -> Option<(isize, u32)> {
    None
}

#[cfg(not(windows))]
fn window_gone(_w: (isize, u32)) -> bool {
    false
}

/// The overlays of the shell and the tools on screen (this frame or the last): menus, popups,
/// dialogs and windows, not tooltips and toasts.
fn overlays(ctx: &egui::Context) -> Vec<egui::LayerId> {
    ctx.memory(|m| m.areas().visible_layer_ids()).into_iter().filter(|l| matches!(l.order, egui::Order::Middle | egui::Order::Foreground)).collect()
}

impl ArkeDock {
    /// The dock thread wakes the UI itself when the phase changes, so the Arke tab never polls.
    /// It sleeps on the channel while nothing is docked and visible, and only then wakes every
    /// half second (`arke_dock::tick`, which brings Arke's stray pop-ups over the docked area).
    fn new(ctx: &egui::Context) -> Self {
        use std::sync::atomic::Ordering::SeqCst;
        let exe = devsuite_server::arke::find_arke(&devsuite_server::default_data_dir());
        let (tx, rx): (Sender<devsuite_server::arke_dock::DockReq>, Receiver<_>) = channel();
        let phase = Arc::new(std::sync::atomic::AtomicU8::new(ARKE_IDLE));
        let error = Arc::new(Mutex::new(String::new()));
        let (ph, er, exe2, ctx) = (phase.clone(), error.clone(), exe.clone(), ctx.clone());
        std::thread::spawn(move || {
            // Arke is docked and shown: its pop-ups need watching.
            let mut live = false;
            // Its window: closed with its own close button, nothing else tells.
            let mut window = None;
            loop {
                let next = if live {
                    match rx.recv_timeout(std::time::Duration::from_millis(500)) {
                        Ok(r) => Some(r),
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => None,
                        Err(_) => break,
                    }
                } else {
                    match rx.recv() {
                        Ok(r) => Some(r),
                        Err(_) => break,
                    }
                };
                let Some(first) = next else {
                    devsuite_server::arke_dock::tick();
                    if let Some(exe) = exe2.as_ref().filter(|_| window.is_some_and(window_gone)) {
                        window = None;
                        live = false;
                        // Lets the backend forget the window too; there is nothing left to hide.
                        let hide = devsuite_server::arke_dock::DockReq { action: "hide".into(), path: None, x: 0.0, y: 0.0, w: 0.0, h: 0.0 };
                        let _ = devsuite_server::arke_dock::dock(exe, &hide);
                        ph.store(ARKE_CLOSED, SeqCst);
                        ctx.request_repaint();
                    }
                    continue;
                };
                let mut queue = vec![first];
                while let Ok(next) = rx.try_recv() {
                    queue_dock(&mut queue, next);
                }
                let Some(exe) = exe2.as_ref() else { continue };
                for req in queue {
                    let before = ph.load(SeqCst);
                    if req.action == "show" {
                        ph.store(ARKE_STARTING, SeqCst);
                        ctx.request_repaint();
                    }
                    let failed = match devsuite_server::arke_dock::dock(exe, &req) {
                        Ok(v) => {
                            if req.action == "show" {
                                ph.store(ARKE_DOCKED, SeqCst);
                                er.lock().unwrap().clear();
                                window = docked_window(exe);
                            } else if v.get("docked") == Some(&serde_json::Value::Bool(false)) {
                                ph.store(ARKE_CLOSED, SeqCst);
                            } else if req.action == "close" || req.action == "release" {
                                ph.store(ARKE_IDLE, SeqCst);
                            }
                            false
                        }
                        Err(e) => {
                            *er.lock().unwrap() = e;
                            ph.store(ARKE_FAILED, SeqCst);
                            true
                        }
                    };
                    let now = ph.load(SeqCst);
                    live = dock_live(now, &req.action);
                    if failed || now != before {
                        ctx.request_repaint();
                    }
                }
            }
        });
        Self { exe, tx, phase, error, shown: false, popped: false, last: None, pending: None, covered: false, follow: 0 }
    }

    fn send(&self, action: &str, rect: Option<egui::Rect>, ppp: f32, path: Option<PathBuf>) {
        let r = rect.unwrap_or(egui::Rect::NOTHING);
        let _ = self.tx.send(devsuite_server::arke_dock::DockReq {
            action: action.into(),
            path: path.map(|p| p.display().to_string()),
            x: (r.min.x * ppp) as f64,
            y: (r.min.y * ppp) as f64,
            w: (r.width() * ppp) as f64,
            h: (r.height() * ppp) as f64,
        });
    }

    fn hide(&mut self) {
        if self.shown {
            self.send("hide", None, 1.0, None);
            self.shown = false;
            self.last = None;
            self.covered = false;
        }
    }

    /// Arke's window is a native one: it lies over everything egui draws, so the command palette,
    /// the settings popup and every dialog opened under it. It steps aside while one of them is
    /// over its area. Called at the end of each frame.
    fn cover(&mut self, ctx: &egui::Context) {
        let Some(rect) = self.last.filter(|_| self.shown) else { return };
        let over = overlays(ctx).into_iter().any(|l| egui::AreaState::load(ctx, l.id).is_some_and(|s| s.rect().intersects(rect)));
        let before = self.covered;
        if over && !self.covered && self.view() == ArkeView::Docked {
            self.send("hide", None, 1.0, None);
            self.covered = true;
        } else if !over && self.covered {
            // Placing it shows it again.
            self.send("bounds", Some(rect), ctx.pixels_per_point(), None);
            self.covered = false;
        }
        // An overlay that closes stays in egui's list for one more frame: two frames follow a
        // change or input, then nothing is redrawn while the overlay just stays open.
        if self.covered != before || (self.covered && ctx.input(|i| !i.events.is_empty() || i.pointer.is_moving())) {
            self.follow = 2;
        }
        if self.follow > 0 {
            self.follow -= 1;
            ctx.request_repaint_after(std::time::Duration::from_millis(60));
        }
    }

    fn view(&self) -> ArkeView {
        arke_view(self.exe.is_some(), self.phase.load(std::sync::atomic::Ordering::SeqCst), self.popped, &self.error.lock().unwrap())
    }

    fn ui(&mut self, ui: &mut egui::Ui, p: &theme::Palette) {
        let ppp = ui.ctx().pixels_per_point();
        let view = self.view();
        let docked = view == ArkeView::Docked;
        let mut redock = false;
        let mut popout = false;
        kit::app_header(ui, p, "arke", "Arke", p.accent, |ui| {
            if let Some(e) = &self.exe {
                let path = e.display().to_string();
                let room = (ui.available_width() - 240.0).max(40.0);
                ui.label(RichText::new(kit::elide(ui, &path, room, 11.5)).size(11.5).color(p.fg3)).on_hover_text(path);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                // Only with a docked window to act on.
                ui.add_enabled_ui(docked, |ui| {
                    if kit::btn(ui, p, "external", crate::i18n::t("Tách ra")).on_hover_text(crate::i18n::t("Trả Arke về cửa sổ riêng")).on_disabled_hover_text(crate::i18n::t("Arke chưa được gắn vào.")).clicked() {
                        popout = true;
                    }
                    if kit::btn(ui, p, "refresh", crate::i18n::t("Gắn lại")).on_hover_text(crate::i18n::t("Tách rồi gắn Arke lại")).on_disabled_hover_text(crate::i18n::t("Arke chưa được gắn vào.")).clicked() {
                        redock = true;
                    }
                });
            });
        });
        let rect = ui.available_rect_before_wrap();
        // Drawn under Arke's window, so only seen while Arke is not docked.
        let mut start = false;
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| match &view {
            // Hidden under a popup: its icon rather than an empty page.
            ArkeView::Docked => icons::paint(ui, egui::Rect::from_center_size(rect.center(), egui::vec2(40.0, 40.0)), "arke", 40.0, p.fg3),
            ArkeView::Starting => kit::loading(ui, p, crate::i18n::t("Đang mở Arke…")),
            ArkeView::Missing => kit::empty_state(ui, p, "arke", RichText::new(crate::i18n::t("Chưa cài Arke")).size(16.0).family(theme::semibold()), crate::i18n::t("Hãy tải Arke ở tab Arke của bản WebView."), |_| {}),
            ArkeView::PoppedOut => kit::empty_state(ui, p, "external", RichText::new(crate::i18n::t("Arke đang ở cửa sổ riêng")).size(16.0).family(theme::semibold()), crate::i18n::t("Gắn lại để dùng Arke ngay trong DevSuite."), |ui| {
                if ui.add(kit::primary(crate::i18n::t("Gắn lại"), p).min_size(egui::vec2(120.0, 30.0))).clicked() {
                    start = true;
                }
            }),
            ArkeView::NotRunning { closed, detail } => {
                let title = if *closed { crate::i18n::t("Arke đã đóng.") } else { crate::i18n::t("Arke chưa chạy") };
                kit::empty_state(ui, p, "arke", RichText::new(title).size(16.0).family(theme::semibold()), crate::i18n::t("Mở Arke để dùng ngay trong DevSuite."), |ui| {
                    if ui.add(kit::primary(crate::i18n::t("Mở Arke"), p).min_size(egui::vec2(120.0, 30.0))).clicked() {
                        start = true;
                    }
                    if let Some(d) = detail {
                        ui.add_space(10.0);
                        ui.add(egui::Label::new(RichText::new(d).size(11.5).color(p.fg3)).wrap());
                    }
                });
            }
        });
        if self.exe.is_none() {
            return;
        }
        if popout {
            self.send("release", None, ppp, None);
            self.shown = false;
            self.covered = false;
            self.popped = true;
            return;
        }
        if redock {
            self.send("release", None, ppp, None);
            self.shown = false;
        }
        let path = self.pending.take();
        if start || path.is_some() {
            self.popped = false;
        }
        if (!self.shown && !self.popped) || start || path.is_some() {
            self.send("show", Some(rect), ppp, path);
            self.shown = true;
            self.covered = false;
            self.last = Some(rect);
        } else if self.shown && self.last != Some(rect) {
            // While covered the new place is only kept: sending it would show Arke again.
            if !self.covered {
                self.send("bounds", Some(rect), ppp, None);
            }
            self.last = Some(rect);
        }
        // No polling: the dock thread asks for a frame when the phase changes.
    }
}

// ---------- App ----------

struct App {
    /// Set when the tool changes: the new tool fades in.
    fade: bool,
    /// Test switch DEVSUITE_NATIVE_SHOT=<file.bmp>: render off-screen, save a screenshot, quit.
    shot: Option<(PathBuf, std::time::Instant, bool, Arc<std::sync::atomic::AtomicBool>)>,
    settings: Settings,
    palette: theme::Palette,
    onedrive: Option<onedrive::OneDrive>,
    linux: Option<linux::Linux>,
    git: Option<git::Git>,
    calendar: Option<calendar::Calendar>,
    vietkey: Option<vietkey::VietkeyTab>,
    toolbox: Option<toolbox::Toolbox>,
    database: Option<database::Database>,
    api: Option<api::Api>,
    mermaid: Option<mermaid::Mermaid>,
    terminal: Option<terminal::Terminal>,
    code: Option<code::Code>,
    arke: ArkeDock,
    palette_ui: palette::PaletteUi,
    /// The right pane has the keyboard in split view.
    right_active: bool,
    /// The popped-out tool being drawn right now, if any.
    in_popout: Option<Tool>,
    /// A popped-out window to bring to the front.
    focus_popout: Option<Tool>,
    /// Where popped-out windows are now; written into the settings when they are saved.
    popout_live: std::collections::BTreeMap<String, [f32; 4]>,
    /// The place each popped-out window was opened at (None: chosen by Windows). The window
    /// builder names only this one: naming a newer place would move the window there and end its
    /// maximised state.
    popout_open: std::collections::BTreeMap<String, Option<[f32; 4]>>,
    /// The last frame drew the tools and their popped-out pieces: DevSuite is not locked, and
    /// every piece in its own window has a viewport.
    pieces_shown: bool,
    /// A timer rang while DevSuite was locked or minimised: said once the user is back.
    rang: bool,
    /// The question before closing is open, and its answer "close anyway".
    close_ask: bool,
    close_ok: bool,
    /// Pixels per point of the main window, for placing popped-out windows.
    ppp: f32,
    /// A sidebar entry being dragged to a new place.
    drag: Option<Tool>,
    shortcuts: bool,
    shortcuts_q: String,
    notes: bool,
    sys_dark: Option<bool>,
    sys_accent: Option<[u8; 3]>,
    lock: secure::Lock,
    /// Start again after closing (a restore was staged).
    restart: bool,
    /// Settings → Backup: the list and its confirmation dialog.
    backups: secure::BackupPanel,
    /// The settings popup was asked for, done by the sidebar: Some(false) opens it (palette),
    /// Some(true) closes it again when it is open (Ctrl+,).
    open_settings: Option<bool>,
    /// The settings tab shown, kept while DevSuite runs.
    settings_tab: SettingsTab,
    /// The colour picker open in the settings: false for the background, true for the accent.
    settings_pick: Option<bool>,
    /// The hex code being typed in the colour picker.
    settings_hex: String,
    /// Settings changed in the popup and not written yet (a colour being dragged).
    settings_unsaved: bool,
    /// Popups and dialogs on screen in split view and the tool that had the keyboard when each
    /// opened: a click in one gives the keyboard to that tool, whichever pane lies under it.
    overlay_owner: Vec<(egui::LayerId, Tool)>,
    /// Tasks and saved dates due, being read (see `due_note`).
    due: Option<std::sync::mpsc::Receiver<Option<String>>>,
    /// The first start's card is open, and its Gõ Việt answer.
    welcome: bool,
    welcome_viet: bool,
    /// The custom theme editor window (not saved).
    theme_editor_open: bool,
    /// native.json could not be read or parsed: what went wrong and where the broken file was
    /// copied. While set, the settings are not written (not even on exit) until the user reads the
    /// file again or chooses to overwrite it (the banner above the tools).
    settings_bad: Option<(String, Option<PathBuf>)>,
    /// Width of the main window in points (this frame), for the sidebar that narrows with it.
    win_w: f32,
    /// Height of the sidebar foot (settings, bell…) last frame: the tool list scrolls above it.
    foot_h: f32,
    /// The tool the sidebar last scrolled into view, and how many tools fitted then.
    nav_seen: Option<(Tool, usize)>,
    /// First tool shown in a sidebar too short for all of them (it scrolls by whole tools).
    nav_first: usize,
    /// Wheel travel not yet turned into a whole tool.
    nav_wheel: f32,
    /// When a drag last moved the list by one tool (seconds).
    nav_step: f64,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::install_fonts(&cc.egui_ctx);
        // Looked at before anything can write there. Never in a screenshot run.
        let fresh = std::env::var_os("DEVSUITE_NATIVE_SHOT").is_none() && first_start(&devsuite_server::default_data_dir());
        // A restore picked last time is applied before any setting is read (Gõ Việt's too: its
        // config, read just below, is saved back and would overwrite a restored copy).
        let restored = secure::apply_pending();
        // A file that cannot be read is copied aside and never replaced by defaults behind the
        // user's back (no copy in screenshot mode, which writes nothing).
        let kept = theme::load_or_keep::<Settings>(&settings_path(), std::env::var_os("DEVSUITE_NATIVE_SHOT").is_none());
        let settings_bad = kept.blocked.then(|| (kept.problem.clone().unwrap_or_default(), kept.copy.clone()));
        let mut settings = kept.value;
        let fresh = fresh && restored.is_none() && settings_bad.is_none();
        settings.welcome_due |= fresh;
        // Gõ Việt runs from the start (keyboard hook and tray icon) unless turned off. The first
        // start asks before it hooks the keyboard; until then its config is not even read, so that
        // the answer can go into its file (see `end_welcome`).
        if !settings.welcome_due && vietkey::config().autostart && vietkey::other_ime().is_none() {
            vietkey::start(&cc.egui_ctx);
        }
        secure::set_backup_dir(settings.backup_dir.as_deref());
        settings.fix_order();
        crate::i18n::set_english(settings.lang == "en");
        theme::set_product_colors(settings.product_colors);
        let shot = std::env::var_os("DEVSUITE_NATIVE_SHOT").map(|p| (PathBuf::from(p), std::time::Instant::now(), false, Arc::new(std::sync::atomic::AtomicBool::new(false))));
        if let Some(t) = std::env::var("DEVSUITE_NATIVE_TOOL").ok().and_then(|t| Tool::ALL.into_iter().find(|x| x.label().eq_ignore_ascii_case(&t))) {
            settings.tool = t;
        }
        // Test switches: DEVSUITE_NATIVE_SPLIT=<tool>, DEVSUITE_NATIVE_SIDEBAR=compact|normal|wide,
        // DEVSUITE_NATIVE_PANEL=shortcuts|notes|settings|settings-<tab id>|settings-color|welcome.
        if let Ok(s) = std::env::var("DEVSUITE_NATIVE_SPLIT") {
            settings.split = Tool::ALL.into_iter().find(|x| x.label().eq_ignore_ascii_case(&s));
        }
        if let Ok(s) = std::env::var("DEVSUITE_NATIVE_SIDEBAR") {
            settings.sidebar = s;
        }
        // Screenshot runs never open extra windows on the desktop.
        if shot.is_some() {
            settings.popouts.clear();
        }
        let panel = std::env::var("DEVSUITE_NATIVE_PANEL").unwrap_or_default();
        let sys_accent = if settings.system_accent { shell::windows_accent() } else { None };
        let mut palette_ui = palette::PaletteUi::new(std::env::var_os("DEVSUITE_NATIVE_PALETTE").is_some());
        palette_ui.recent = settings.palette_recent.clone();
        let welcome = settings.welcome_due || panel == "welcome";
        let locked = settings.lock_on_start && std::env::var_os("DEVSUITE_NATIVE_SHOT").is_none();
        let mut app = Self {
            fade: false,
            shot,
            settings,
            palette: theme::by_id("white"),
            onedrive: None,
            linux: None,
            git: None,
            calendar: None,
            vietkey: None,
            toolbox: None,
            database: None,
            api: None,
            mermaid: None,
            terminal: None,
            code: None,
            arke: ArkeDock::new(&cc.egui_ctx),
            palette_ui,
            right_active: false,
            in_popout: None,
            focus_popout: None,
            popout_live: Default::default(),
            popout_open: Default::default(),
            pieces_shown: false,
            rang: false,
            close_ask: false,
            close_ok: false,
            ppp: 1.0,
            drag: None,
            shortcuts: panel == "shortcuts",
            shortcuts_q: String::new(),
            notes: panel == "notes",
            sys_dark: cc.egui_ctx.system_theme().map(|t| t == egui::Theme::Dark),
            sys_accent,
            lock: secure::Lock::new(locked),
            restart: false,
            backups: secure::BackupPanel::default(),
            open_settings: panel.starts_with("settings").then_some(false),
            settings_tab: panel.strip_prefix("settings-").and_then(SettingsTab::by_id).unwrap_or(SettingsTab::Look),
            settings_pick: (panel == "settings-color").then_some(false),
            settings_hex: String::new(),
            settings_unsaved: false,
            overlay_owner: vec![],
            due: None,
            welcome,
            welcome_viet: true,
            theme_editor_open: false,
            settings_bad,
            win_w: f32::INFINITY,
            foot_h: 190.0,
            nav_seen: None,
            nav_first: 0,
            nav_wheel: 0.0,
            nav_step: 0.0,
        };
        secure::probe_hello();
        // A countdown or Pomodoro still running from last time rings although nobody opens it.
        if app.shot.is_none() && toolbox::timer_running() {
            app.toolbox = Some(toolbox::Toolbox::new());
        }
        match restored {
            Some(Ok(m)) => kit::toast(&cc.egui_ctx, kit::Kind::Ok, m),
            Some(Err(e)) => kit::toast(&cc.egui_ctx, kit::Kind::Error, e),
            None => {}
        }
        if let Some((problem, _)) = &app.settings_bad {
            kit::toast(&cc.egui_ctx, kit::Kind::Error, crate::i18n::tf(format!("{problem}. {}", crate::i18n::t("Cài đặt sẽ không được lưu cho tới khi bạn đọc lại hoặc ghi đè file."))));
        }
        if panel == "notes" {
            kit::toast(&cc.egui_ctx, kit::Kind::Ok, crate::i18n::t("Đã lưu request vào Relay"));
            kit::toast(&cc.egui_ctx, kit::Kind::Error, crate::i18n::t("Không kết nối được tới localhost:9200"));
        }
        app.reapply(&cc.egui_ctx);
        // Written at once: a first run that ends badly still asks next time.
        if fresh {
            app.save_settings();
        }
        // The window comes back where it was (it is still hidden here). Not in a screenshot run,
        // which has a set size and stays off the desktop.
        if app.shot.is_none() {
            if let Some(r) = app.settings.main_rect.and_then(|r| main_place(r, &monitors())) {
                move_main_window(r);
            }
            if app.settings.main_max {
                cc.egui_ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
            }
        }
        app
    }

    /// Palette, density and zoom from the settings.
    fn reapply(&mut self, ctx: &egui::Context) {
        self.palette = self.settings.palette(self.sys_dark, self.sys_accent);
        theme::apply(ctx, &self.palette);
        theme::set_density(ctx, &self.settings.density);
        ctx.set_zoom_factor(self.settings.ui_scale.clamp(0.75, 1.5));
        ctx.request_repaint();
    }

    /// Remembers where the main window is; written with the next save, at the latest on exit.
    fn note_main_window(&mut self, ctx: &egui::Context) {
        let (min, max, outer, ppp) = ctx.input(|i| (i.viewport().minimized.unwrap_or(false), i.viewport().maximized.unwrap_or(false), i.viewport().outer_rect, i.pixels_per_point));
        if min || self.shot.is_some() {
            return;
        }
        self.settings.main_max = max;
        // Maximized: the place to restore down to is kept.
        if let Some(r) = outer.filter(|r| !max && r.is_finite() && r.width() > 100.0 && r.height() > 100.0) {
            self.settings.main_rect = Some([r.min.x, r.min.y, r.width(), r.height()].map(|v| (v * ppp).round() as i32));
        }
    }

    fn save_settings(&mut self) {
        // Never over a native.json that could not be read (it is kept for the user to fix).
        if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() || self.settings_bad.is_some() {
            return;
        }
        for (k, v) in &self.popout_live {
            self.settings.popout_rects.insert(k.clone(), *v);
        }
        self.settings.palette_recent = self.palette_ui.recent.clone();
        if let Ok(s) = serde_json::to_string_pretty(&self.settings) {
            // Temp file and rename: a crash or a full disk never leaves half a file.
            let _ = theme::write_atomic(&settings_path(), &s);
        }
    }

    /// The banner shown while native.json is broken: read it again (after fixing it) or overwrite
    /// it with the settings in use (its `.bad-<ms>` copy stays).
    fn settings_notice(&mut self, ui: &mut egui::Ui) {
        let Some((problem, copy)) = self.settings_bad.clone() else { return };
        let ctx = ui.ctx().clone();
        let p = self.palette;
        let (mut reload, mut overwrite) = (false, false);
        egui::Panel::top("settings-bad").resizable(false).frame(egui::Frame::new().fill(theme::mix(p.bg2, kit::RED, 0.12)).stroke(egui::Stroke::new(1.0, p.border)).inner_margin(egui::Margin::symmetric(12, 6))).show(ui, |ui| {
            ui.horizontal(|ui| {
                crate::icons::show(ui, "alert", 16.0, kit::bad_text(&p));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let tip = match &copy {
                        Some(c) => crate::i18n::tf(format!("Lưu cài đặt đang dùng vào native.json. Bản hỏng vẫn được giữ ở {}", c.display())),
                        None => crate::i18n::t("Lưu cài đặt đang dùng vào native.json, thay file hiện tại (không có bản sao).").to_string(),
                    };
                    if kit::danger_btn(ui, &p, "save", crate::i18n::t("Ghi đè")).on_hover_text(tip).clicked() {
                        overwrite = true;
                    }
                    if kit::btn(ui, &p, "refresh", crate::i18n::t("Đọc lại")).on_hover_text(crate::i18n::t("Đọc lại native.json sau khi đã sửa")).clicked() {
                        reload = true;
                    }
                    let text = crate::i18n::tf(format!("{problem}. {}", crate::i18n::t("Cài đặt sẽ không được lưu cho tới khi bạn đọc lại hoặc ghi đè file.")));
                    let room = ui.available_width().max(40.0);
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.label(RichText::new(kit::elide(ui, &text, room, 12.5)).size(12.5).color(p.fg)).on_hover_text(text);
                    });
                });
            });
        });
        if overwrite {
            self.settings_bad = None;
            self.save_settings();
            kit::toast(&ctx, kit::Kind::Ok, crate::i18n::t("Đã lưu cài đặt vào native.json"));
        } else if reload {
            let kept = theme::load_or_keep::<Settings>(&settings_path(), copy.is_none() && std::env::var_os("DEVSUITE_NATIVE_SHOT").is_none());
            if kept.blocked {
                let problem = kept.problem.unwrap_or_default();
                kit::toast(&ctx, kit::Kind::Error, problem.clone());
                self.settings_bad = Some((problem, kept.copy.or(copy)));
            } else {
                self.settings_bad = None;
                // The file may name another tool: Arke's or Calendar's window goes with the old one.
                self.leave_tool();
                self.right_active = false;
                self.settings = kept.value;
                self.settings.fix_order();
                secure::set_backup_dir(self.settings.backup_dir.as_deref());
                crate::i18n::set_english(self.settings.lang == "en");
                theme::set_product_colors(self.settings.product_colors);
                self.sys_accent = if self.settings.system_accent { shell::windows_accent() } else { None };
                self.palette_ui.recent = self.settings.palette_recent.clone();
                self.reapply(&ctx);
                kit::toast(&ctx, kit::Kind::Ok, crate::i18n::t("Đã đọc lại cài đặt"));
            }
        }
    }

    /// The tool on the right in split view, if split view is on and both tools can share.
    fn split_tool(&self) -> Option<Tool> {
        self.settings.split.filter(|s| *s != self.settings.tool && splittable(*s) && splittable(self.settings.tool))
    }

    /// The tool that has the keyboard in the main window (the right one in split view when it is active).
    fn active_tool(&self) -> Tool {
        if self.right_active {
            self.split_tool().unwrap_or(self.settings.tool)
        } else {
            self.settings.tool
        }
    }

    /// Shows a tool in the pane that has the keyboard (the left one without split view).
    fn select(&mut self, t: Tool) {
        if self.popped(t) {
            self.focus_popout = Some(t);
            return;
        }
        if let Some(s) = self.split_tool() {
            if t == s {
                self.right_active = true;
                return;
            }
            if t == self.settings.tool {
                self.right_active = false;
                return;
            }
            if self.right_active && splittable(t) {
                self.settings.split = Some(t);
                self.fade = true;
                self.save_settings();
                return;
            }
        }
        if self.settings.tool != t {
            self.fade = true;
            self.leave_tool();
            self.settings.tool = t;
            self.right_active = false;
            self.save_settings();
        }
    }

    /// The native child windows (Arke, Calendar) go away with the left tool.
    fn leave_tool(&mut self) {
        if self.settings.tool == Tool::Arke {
            self.arke.hide();
        }
        if let Some(c) = self.calendar.as_mut() {
            c.hide();
        }
    }

    fn open_split(&mut self, t: Tool) {
        if !splittable(t) || self.popped(t) {
            return;
        }
        // Set directly, not through `select`: with split view on, that would move the right pane
        // (Ctrl+click on the left tool used to leave the same tool on both sides: no split).
        let others: Vec<Tool> = self.settings.visible().into_iter().chain(self.settings.hidden.iter().copied()).filter(|x| !self.popped(*x)).collect();
        let Some(left) = split_left(self.settings.tool, self.settings.split.filter(|s| !self.popped(*s)), t, &others) else {
            self.select(t);
            return;
        };
        if left != self.settings.tool {
            self.leave_tool();
            self.settings.tool = left;
        }
        self.settings.split = Some(t);
        self.right_active = true;
        self.fade = true;
        self.save_settings();
    }

    fn close_split(&mut self) {
        if let Some(s) = self.split_tool() {
            self.settings.split_last = Some(if self.right_active { self.settings.tool } else { s });
            if self.right_active {
                self.settings.tool = s;
            }
        }
        self.settings.split = None;
        self.right_active = false;
        self.save_settings();
    }

    fn popped(&self, t: Tool) -> bool {
        self.settings.popouts.contains(&t)
    }

    /// Moves a tool into its own window. The main window shows the next tool.
    fn pop_out(&mut self, t: Tool) {
        if !splittable(t) {
            return;
        }
        if !self.popped(t) {
            self.settings.popouts.push(t);
        }
        if self.settings.split == Some(t) {
            self.settings.split = None;
            self.right_active = false;
        }
        if self.settings.tool == t {
            let next = self.settings.split.filter(|s| !self.popped(*s)).or_else(|| self.settings.visible().into_iter().find(|x| *x != t && !self.popped(*x)));
            if let Some(n) = next {
                if self.settings.split == Some(n) {
                    self.settings.split = None;
                    self.right_active = false;
                }
                self.settings.tool = n;
                self.fade = true;
            }
        }
        self.focus_popout = Some(t);
        self.refocus(t);
        self.save_settings();
    }

    /// The keyboard follows a tool that moved between windows.
    fn refocus(&mut self, t: Tool) {
        if t == Tool::Terminal {
            if let Some(term) = self.terminal.as_mut() {
                term.focus();
            }
        }
    }

    /// Closes a tool's own window and shows the tool in the main window again.
    fn pop_in(&mut self, t: Tool, show: bool) {
        self.settings.popouts.retain(|x| *x != t);
        self.settings.popout_top.retain(|x| *x != t);
        if show {
            self.select(t);
        }
        self.refocus(t);
        self.save_settings();
    }

    fn swap_split(&mut self) {
        if let Some(s) = self.split_tool() {
            self.settings.split = Some(self.settings.tool);
            self.settings.tool = s;
            self.right_active = !self.right_active;
            self.save_settings();
        }
    }

    /// The sidebar style on screen: the saved one, narrowed in a narrow window.
    fn side_mode(&self) -> &'static str {
        sidebar_mode(&self.settings.sidebar, self.win_w)
    }

    fn side_w(&self) -> f32 {
        match self.side_mode() {
            "compact" => 52.0,
            "wide" => 176.0,
            _ => 64.0,
        }
    }

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        let p = self.palette;
        let mode = self.side_mode();
        let side_w = self.side_w();
        let active_tool = if self.right_active { self.split_tool().unwrap_or(self.settings.tool) } else { self.settings.tool };
        let split = self.split_tool();
        egui::Panel::left("sidebar").resizable(false).exact_size(side_w).frame(egui::Frame::new().fill(p.panel).inner_margin(egui::Margin::symmetric(4, 8))).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            let ctx = ui.ctx().clone();
            // Logo: opens the command palette.
            let (row, logo_resp) = ui.allocate_exact_size(egui::vec2(side_w - 8.0, 30.0), egui::Sense::click());
            let logo = if mode == "wide" { egui::Rect::from_min_size(row.min + egui::vec2(8.0, 0.0), egui::vec2(30.0, 30.0)) } else { egui::Rect::from_center_size(row.center(), egui::vec2(30.0, 30.0)) };
            ui.painter().rect_filled(logo, 7.0, p.accent);
            icons::paint(ui, logo, "brackets", 18.0, Color32::WHITE);
            if mode == "wide" {
                ui.painter().text(egui::pos2(logo.right() + 10.0, logo.center().y), egui::Align2::LEFT_CENTER, "DevSuite", egui::FontId::new(14.5, theme::semibold()), p.fg);
            }
            if logo_resp.on_hover_text(crate::i18n::t("Bảng lệnh (Ctrl+K)")).clicked() {
                self.palette_ui.open = true;
            }
            ui.add_space(10.0);
            if mode == "wide" {
                // Search box look-alike for the palette.
                let (r, resp) = ui.allocate_exact_size(egui::vec2(side_w - 8.0, 28.0), egui::Sense::click());
                let h = ctx.animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.12);
                ui.painter().rect(r, 6.0, kit::mix(p.bg, p.bg3, h), egui::Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
                icons::paint(ui, egui::Rect::from_center_size(egui::pos2(r.left() + 14.0, r.center().y), egui::vec2(14.0, 14.0)), "search", 14.0, p.fg3);
                ui.painter().text(egui::pos2(r.left() + 28.0, r.center().y), egui::Align2::LEFT_CENTER, crate::i18n::t("Tìm…"), egui::FontId::proportional(12.5), p.fg3);
                ui.painter().text(egui::pos2(r.right() - 8.0, r.center().y), egui::Align2::RIGHT_CENTER, "Ctrl+K", egui::FontId::proportional(11.0), p.fg3);
                if resp.clicked() {
                    self.palette_ui.open = true;
                }
                ui.add_space(8.0);
            }
            // The active pill slides to the selected tool; it is painted under the buttons.
            let pill_layer = ui.painter().clone();
            let pill_slot = pill_layer.add(egui::Shape::Noop);
            let mut active_rect = None;
            let mut menu_act: Option<(Tool, &'static str)> = None;
            let mut click_act: Option<(Tool, NavClick)> = None;
            let tools = self.settings.visible();
            // Too short a window for every tool above the foot: the list shows whole tools only and
            // scrolls by whole tools, with arrows under it saying how many more there are.
            let row_h = match mode {
                "compact" => 40.0,
                "wide" => 34.0,
                _ => 48.0,
            };
            let pitch = row_h + NAV_GAP;
            let foot_list = foot_buttons(vietkey::running(), split.is_some());
            let foot_n = foot_list.len();
            // In a short window the foot buttons go two to a row, which shows two or three more tools.
            let paired = mode == "normal" && foot_paired(tools.len(), ui.available_height() - 6.0, row_h, foot_n);
            let (fit, more) = nav_fit(tools.len(), ui.available_height() - self.foot_h - 6.0, row_h);
            let last_first = tools.len() - fit;
            // A tool picked by key or palette (or pushed out by a shorter window) is scrolled into view.
            if self.nav_seen != Some((active_tool, fit)) {
                self.nav_seen = Some((active_tool, fit));
                if let Some(i) = tools.iter().position(|t| *t == active_tool) {
                    self.nav_first = nav_reveal(self.nav_first, fit, i);
                }
            }
            let list_h = (fit as f32 * pitch - NAV_GAP).max(0.0);
            let (view, _) = ui.allocate_exact_size(egui::vec2(side_w - 8.0, list_h), egui::Sense::hover());
            if more {
                let wheel_area = egui::Rect::from_min_max(view.min, view.max + egui::vec2(0.0, NAV_GAP + NAV_MORE));
                let dy = if ui.rect_contains_pointer(wheel_area) { ctx.input(|i| i.smooth_scroll_delta().y) } else { 0.0 };
                let (steps, rest) = nav_wheel(self.nav_wheel, dy, pitch * 0.75);
                self.nav_wheel = rest;
                self.nav_first = self.nav_first.saturating_add_signed(steps);
                // An entry dragged past the end of the list moves the list along.
                if let Some(pos) = ctx.pointer_interact_pos().filter(|_| self.drag.is_some()) {
                    let dir = if pos.y > view.bottom() { 1 } else if pos.y < view.top() { -1 } else { 0 };
                    if dir != 0 {
                        let now = ctx.input(|i| i.time);
                        if now - self.nav_step > 0.25 {
                            self.nav_step = now;
                            self.nav_first = self.nav_first.saturating_add_signed(dir);
                        }
                        ctx.request_repaint_after(std::time::Duration::from_millis(100));
                    }
                }
            }
            self.nav_first = self.nav_first.min(last_first);
            let scrolled = ctx.animate_value_with_time(egui::Id::NULL.with("nav-scroll"), self.nav_first as f32 * pitch, 0.12);
            let mut list = ui.new_child(egui::UiBuilder::new().id_salt("sidebar-tools").max_rect(egui::Rect::from_min_size(egui::pos2(view.left(), view.top() - scrolled), egui::vec2(view.width(), tools.len() as f32 * pitch))).layout(egui::Layout::top_down(egui::Align::Min)));
            // Half the gap is kept above and below for the drop line; the next tool starts after it.
            let list_clip = egui::Rect::from_x_y_ranges(ui.clip_rect().x_range(), view.y_range().expand(NAV_GAP / 2.0)).intersect(ui.clip_rect());
            list.set_clip_rect(list_clip);
            let nav = {
                let ui = &mut list;
                // Where the list starts, scrolled: the pill moves with the list, not after it.
                let origin = view.top() - scrolled;
                let mut rects: Vec<(Tool, egui::Rect)> = vec![];
                for (i, t) in tools.iter().copied().enumerate() {
                    let on = active_tool == t;
                    let size = egui::vec2(if mode == "compact" { 44.0 } else { side_w - 8.0 }, row_h);
                    let (slot, resp) = ui.allocate_exact_size(egui::vec2(side_w - 8.0, size.y), egui::Sense::click_and_drag());
                    let rect = egui::Rect::from_center_size(slot.center(), size);
                    rects.push((t, rect));
                    if on {
                        active_rect = Some(rect);
                    }
                    // Tab reached a tool that is scrolled away.
                    if resp.gained_focus() && more {
                        self.nav_first = nav_reveal(self.nav_first, fit, i);
                        ctx.request_repaint();
                    }
                    let dragging = self.drag == Some(t);
                    let popped = self.popped(t);
                    let hover = ctx.animate_bool_with_time(resp.id.with("hover"), resp.hovered() && !on, 0.12);
                    if hover > 0.0 {
                        ui.painter().rect_filled(rect, 8.0, p.bg3.gamma_multiply(hover));
                    }
                    let press = ctx.animate_bool_with_time(resp.id.with("press"), resp.is_pointer_button_down_on(), 0.08);
                    let fg = if on || dragging { p.fg } else { lerp_color(p.fg3, p.fg, hover) };
                    let label = t.display();
                    match mode {
                        "compact" => icons::paint(ui, egui::Rect::from_center_size(rect.center() + egui::vec2(0.0, press), egui::vec2(22.0, 22.0)), t.icon(), 22.0, fg),
                        "wide" => {
                            icons::paint(ui, egui::Rect::from_center_size(egui::pos2(rect.left() + 18.0, rect.center().y + press), egui::vec2(19.0, 19.0)), t.icon(), 19.0, fg);
                            let font = egui::FontId::new(13.0, if on { theme::semibold() } else { egui::FontFamily::Proportional });
                            let in_split = split == Some(t) || (split.is_some() && t == self.settings.tool);
                            // Room for the mark at the right only where there is one.
                            let mark = if in_split || popped { 26.0 } else { 6.0 };
                            let text = kit::elide_with(label, rect.width() - 38.0 - mark, |t| ui.fonts_mut(|f| f.layout_no_wrap(t.to_string(), font.clone(), fg).size().x));
                            let end = ui.painter().text(egui::pos2(rect.left() + 38.0, rect.center().y), egui::Align2::LEFT_CENTER, text, font, fg).right();
                            if in_split {
                                let side = if split == Some(t) { "R" } else { "L" };
                                ui.painter().text(egui::pos2(rect.right() - 10.0, rect.center().y), egui::Align2::RIGHT_CENTER, side, egui::FontId::new(10.5, theme::semibold()), p.accent);
                            } else if hover > 0.5 && i < 10 && !popped && end + 50.0 < rect.right() {
                                ui.painter().text(egui::pos2(rect.right() - 10.0, rect.center().y), egui::Align2::RIGHT_CENTER, format!("Ctrl+{}", (i + 1) % 10), egui::FontId::proportional(10.5), p.fg3);
                            }
                        }
                        _ => {
                            let ic = egui::Rect::from_center_size(rect.center() - egui::vec2(0.0, 7.0 - press), egui::vec2(22.0, 22.0));
                            icons::paint(ui, ic, t.icon(), 22.0, fg);
                            // Long names shrink a little, then give way to the tool's own short name
                            // ("Vietkey" for "Vietnamese typing"), to stay inside the rail.
                            let (size, text) = rail_label(label, t.label(), rect.width() - 4.0, |t, s| ui.fonts_mut(|f| f.layout_no_wrap(t.to_string(), egui::FontId::proportional(s), fg).size().x));
                            ui.painter().text(rect.center() + egui::vec2(0.0, 13.5), egui::Align2::CENTER_CENTER, text, egui::FontId::proportional(size), fg);
                        }
                    }
                    kit::focus_ring(ui, &p, &resp, rect, 8.0);
                    // A tool in its own window gets a small window mark, clear of the label (a tool
                    // in its own window is never in split view, so it never meets the split dot).
                    if popped {
                        let c = match mode {
                            "wide" => egui::pos2(rect.right() - 14.0, rect.center().y),
                            "compact" => rect.right_bottom() + egui::vec2(-8.0, -8.0),
                            _ => rect.right_top() + egui::vec2(-8.0, 8.0),
                        };
                        icons::paint(ui, egui::Rect::from_center_size(c, egui::vec2(11.0, 11.0)), "external", 11.0, p.accent);
                    }
                    // In split view, a dot marks the tool of the other pane.
                    if mode != "wide" && split.is_some() && (split == Some(t) || t == self.settings.tool) && !on {
                        ui.painter().circle_filled(rect.right_top() + egui::vec2(-7.0, 7.0), 3.0, p.accent);
                    }
                    let key = if i < 10 { format!(" (Ctrl+{})", (i + 1) % 10) } else { String::new() };
                    let how = if splittable(t) { crate::i18n::t("Kéo để đổi thứ tự · Ctrl+bấm: chia đôi · Shift+bấm: cửa sổ riêng · chuột phải: thêm") } else { crate::i18n::t("Kéo để đổi thứ tự · chuột phải: ẩn") };
                    let resp = resp.on_hover_text(format!("{}{key}\n{how}", t.display()));
                    if resp.drag_started() {
                        self.drag = Some(t);
                    }
                    if resp.clicked() {
                        let m = ctx.input(|i| i.modifiers);
                        click_act = Some((t, nav_click(t, popped, m.ctrl, m.shift)));
                    }
                    resp.context_menu(|ui| {
                        ui.set_min_width(200.0);
                        if splittable(t) && split != Some(t) && !popped && ui.button(crate::i18n::t("Mở bên phải (chia đôi)")).clicked() {
                            menu_act = Some((t, "split"));
                            ui.close();
                        }
                        if split.is_some() && (split == Some(t) || t == self.settings.tool) && ui.button(crate::i18n::t("Đóng chia đôi")).clicked() {
                            menu_act = Some((t, "unsplit"));
                            ui.close();
                        }
                        if splittable(t) && !popped && ui.button(crate::i18n::t("Mở trong cửa sổ riêng")).clicked() {
                            menu_act = Some((t, "popout"));
                            ui.close();
                        }
                        if popped && ui.button(crate::i18n::t("Đưa về cửa sổ chính")).clicked() {
                            menu_act = Some((t, "popin"));
                            ui.close();
                        }
                        // The last tool on the sidebar stays.
                        let can_hide = tools.len() > 1;
                        if ui.add_enabled(can_hide, egui::Button::new(crate::i18n::t("Ẩn khỏi thanh bên"))).on_hover_text(crate::i18n::t("Vẫn mở được bằng Ctrl+K; hiện lại trong Cài đặt")).on_disabled_hover_text(crate::i18n::t("Thanh bên cần ít nhất một tool")).clicked() {
                            menu_act = Some((t, "hide"));
                            ui.close();
                        }
                    });
                }
                // Drag to reorder: a line shows where the entry will land.
                if let Some(d) = self.drag {
                    ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                    // Esc puts the entry back.
                    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
                        self.drag = None;
                    }
                    match ctx.pointer_interact_pos() {
                        Some(pos) if !rects.is_empty() && self.drag.is_some() => {
                            // Never past a tool that is not on screen: the drop line always shows.
                            let y = pos.y.clamp(view.top(), view.bottom());
                            let idx = rects.iter().filter(|(_, r)| r.center().y < y).count();
                            let y = if idx == 0 { rects[0].1.top() - 1.0 } else { rects[idx - 1].1.bottom() + 1.0 };
                            ui.painter().hline(ui.max_rect().x_range().shrink(6.0), y, egui::Stroke::new(2.0, p.accent));
                            let (released, down) = ctx.input(|i| (i.pointer.any_released(), i.pointer.any_down()));
                            // Released where no frame saw it (e.g. while locked): the drag just ends.
                            if !released && !down {
                                self.drag = None;
                            } else if released {
                                let vis: Vec<Tool> = rects.iter().map(|(t, _)| *t).collect();
                                // Hidden tools keep their places at the end.
                                let mut order = reorder(&vis, d, idx);
                                order.extend(self.settings.order.iter().copied().filter(|t| self.settings.hidden.contains(t)));
                                self.drag = None;
                                if order != self.settings.order {
                                    self.settings.order = order;
                                    self.save_settings();
                                }
                            }
                        }
                        _ => self.drag = None,
                    }
                }
                active_rect.map(|ar: egui::Rect| (ar, origin))
            };
            // Arrows to the tools above and below, with their number (and names on hover).
            if more {
                let (strip, _) = ui.allocate_exact_size(egui::vec2(side_w - 8.0, NAV_MORE), egui::Sense::hover());
                let (above, below) = (self.nav_first.min(last_first), last_first - self.nav_first.min(last_first));
                let both = above > 0 && below > 0;
                let (left, right) = strip.split_left_right_at_fraction(0.5);
                for (down, n, rect) in [(false, above, if both { left } else { strip }), (true, below, if both { right } else { strip })] {
                    if n == 0 {
                        continue;
                    }
                    let resp = ui.interact(rect, ui.scope_id().with(("nav-more", down)), egui::Sense::click());
                    let (h, _) = kit::anim(ui, &resp);
                    if h > 0.0 {
                        ui.painter().rect_filled(rect, 6.0, p.bg3.gamma_multiply(h));
                    }
                    kit::focus_ring(ui, &p, &resp, rect, 6.0);
                    let hidden = if down { &tools[tools.len() - below..] } else { &tools[..above] };
                    // In the accent colour when the tool in use is that way.
                    let fg = if hidden.contains(&active_tool) { p.accent } else { kit::mix(p.fg2, p.fg, h) };
                    let icon = if down { "chevron-down" } else { "chevron-up" };
                    let wide_enough = !both || mode == "wide";
                    let c = rect.center() - egui::vec2(if wide_enough { 8.0 } else { 0.0 }, 0.0);
                    icons::paint(ui, egui::Rect::from_center_size(c, egui::vec2(14.0, 14.0)), icon, 14.0, fg);
                    if wide_enough {
                        ui.painter().text(c + egui::vec2(10.0, 0.0), egui::Align2::LEFT_CENTER, n.to_string(), egui::FontId::new(11.0, theme::semibold()), fg);
                    }
                    let names = hidden.iter().map(|t| t.display()).collect::<Vec<_>>().join(", ");
                    let tip = if down { crate::i18n::tf(format!("Còn {n} công cụ ở dưới: {names}")) } else { crate::i18n::tf(format!("Còn {n} công cụ ở trên: {names}")) };
                    if resp.on_hover_text(tip).clicked() {
                        // A page, keeping one tool in common.
                        let page = fit.saturating_sub(1).max(1);
                        self.nav_first = if down { (self.nav_first + page).min(last_first) } else { self.nav_first.saturating_sub(page) };
                        ctx.request_repaint();
                    }
                }
            }
            match click_act {
                Some((t, NavClick::Split)) => self.open_split(t),
                Some((t, NavClick::PopOut)) => self.pop_out(t),
                Some((t, NavClick::Show)) => self.select(t),
                None => {}
            }
            match menu_act {
                Some((t, "split")) => self.open_split(t),
                Some((t, "popout")) => self.pop_out(t),
                Some((t, "popin")) => self.pop_in(t, true),
                Some((_, "unsplit")) => self.close_split(),
                Some((t, "hide")) if self.settings.visible().len() > 1 => {
                    self.settings.hidden.push(t);
                    if self.settings.split == Some(t) {
                        self.settings.split = None;
                        self.right_active = false;
                    }
                    self.save_settings();
                }
                _ => {}
            }
            if let Some((ar, origin)) = nav {
                // Animated in list coordinates, so scrolling never makes the pill trail behind.
                let y = origin + ctx.animate_value_with_time(egui::Id::NULL.with("nav-pill"), ar.top() - origin, 0.22);
                let pill = egui::Rect::from_min_size(egui::pos2(ar.left(), y), ar.size());
                let bar = egui::Rect::from_min_size(egui::pos2(ui.max_rect().left() - 2.0, y + ar.height() * 0.2), egui::vec2(3.0, ar.height() * 0.6));
                // Clipped to the list (the bar sits in the panel margin, left of it).
                pill_layer.with_clip_rect(list_clip).set(pill_slot, egui::Shape::Vec(vec![egui::Shape::rect_filled(pill, 8.0, kit::accent_bg(&p)), egui::Shape::rect_filled(bar, 2.0, p.accent)]));
            }
            let settings_id = egui::Id::NULL.with("settings-popup");
            let side_x = egui::Rangef::new(ui.max_rect().left() - 4.0, ui.max_rect().left() - 4.0 + side_w);
            // The wide sidebar has room for the foot buttons in one row, which leaves the height to
            // the tools; the rails stack them.
            let bw = if mode == "wide" { ((side_w - 8.0) / foot_n as f32).floor().min(40.0) } else if paired { ((side_w - 8.0) / 2.0).floor() - 0.5 } else { 40.0 };
            let mut foot_item = |ui: &mut egui::Ui, item: Foot| match item {
                Foot::Settings => {
                let tip = format!("{} (Ctrl+,)", crate::i18n::t("Cài đặt: ngôn ngữ, giao diện, thanh bên, hiển thị"));
                let btn = rail_btn(ui, &p, "settings", &tip, bw, egui::Popup::is_id_open(ui.ctx(), settings_id));
                // Asked for by Ctrl+, or the command palette.
                match self.open_settings.take() {
                    Some(true) => egui::Popup::toggle_id(ui.ctx(), settings_id),
                    Some(false) => egui::Popup::open_id(ui.ctx(), settings_id),
                    None => {}
                }
                // Beside the sidebar, so a change of its order or style is seen at once, and up
                // from the window's foot wherever the button is. Plain widgets, not menu rows:
                // buttons keep their frame and their own width.
                let foot_y = ui.ctx().content_rect().bottom() - 8.0;
                let anchor = egui::Rect::from_x_y_ranges(side_x, egui::Rangef::new(foot_y - 30.0, foot_y));
                let frame = egui::Frame::popup(ui.style()).inner_margin(SETTINGS_PAD);
                egui::Popup::menu(&btn).id(settings_id).anchor(anchor).align(egui::RectAlign::RIGHT_END).gap(6.0).layout(egui::Layout::top_down(egui::Align::Min)).style(|_: &mut egui::Style| {}).frame(frame).width(SETTINGS_W + 2.0 * SETTINGS_PAD + 2.0).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| self.settings_menu(ui));
                }
                Foot::Bell => {
                // Notification centre, with the unread count.
                let (_, unread) = kit::notes(ui.ctx());
                let bell = rail_btn(ui, &p, "bell", crate::i18n::t("Thông báo (Ctrl+Shift+N)"), bw, self.notes);
                if unread > 0 {
                    let c = bell.rect.right_top() + egui::vec2(-9.0, 7.0);
                    let txt = if unread > 9 { "9+".to_string() } else { unread.to_string() };
                    ui.painter().circle_filled(c, 7.0, kit::RED);
                    ui.painter().text(c, egui::Align2::CENTER_CENTER, txt, egui::FontId::new(9.5, theme::semibold()), Color32::WHITE);
                }
                if bell.clicked() {
                    self.notes = !self.notes;
                }
                }
                Foot::Keys => {
                if rail_btn(ui, &p, "keyboard", crate::i18n::t("Phím tắt (F1)"), bw, self.shortcuts).clicked() {
                    self.shortcuts = true;
                }
                }
                // The tool on screen in its own window (same as Ctrl+Alt+P).
                Foot::PopOut => match popout_target(active_tool) {
                    Some(t) => {
                        if rail_btn(ui, &p, "external", crate::i18n::t("Mở tool đang xem trong cửa sổ riêng (Ctrl+Alt+P)"), bw, false).clicked() {
                            self.pop_out(t);
                        }
                    }
                    None => {
                        let tip = crate::i18n::tf(format!("{} không mở được trong cửa sổ riêng", active_tool.display()));
                        ui.add_enabled(false, |ui: &mut egui::Ui| rail_btn(ui, &p, "external", &tip, bw, false)).on_disabled_hover_text(tip.as_str());
                    }
                },
                // Gõ Việt: V / E, click to switch (right-click opens its tab).
                Foot::Viet => {
                    let on = vietkey::is_on();
                    // As large as the buttons beside it, so rows and columns line up.
                    let (cell, resp) = ui.allocate_exact_size(egui::vec2(bw, 34.0), egui::Sense::click());
                    let r = egui::Rect::from_center_size(cell.center(), egui::vec2(bw.min(32.0) - 2.0, 24.0));
                    let (h, _) = kit::anim(ui, &resp);
                    let fill = if on { p.accent } else { kit::mix(p.bg3, theme::bg4(&p), h) };
                    ui.painter().rect_filled(r.shrink(1.0 - h), 6.0, fill);
                    ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, if on { "V" } else { "E" }, egui::FontId::new(12.5, theme::semibold()), if on { Color32::WHITE } else { p.fg2 });
                    let resp = resp.on_hover_text(crate::i18n::t("Gõ Việt: bấm để chuyển Việt/Anh, chuột phải để mở cài đặt"));
                    if resp.clicked() {
                        vietkey::toggle();
                    }
                    if resp.secondary_clicked() {
                        self.select(Tool::Vietkey);
                    }
                }
                Foot::Split => {
                    if rail_btn(ui, &p, "split", crate::i18n::t("Đóng chia đôi (Ctrl+\\)"), bw, true).clicked() {
                        self.close_split();
                    }
                }
            };
            let foot = ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                ui.add_space(4.0);
                if mode == "wide" {
                    ui.allocate_ui_with_layout(egui::vec2(side_w - 8.0, 34.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        for f in foot_list {
                            foot_item(ui, f);
                        }
                    });
                } else if paired {
                    // Row by row, not a wrapping layout: its later rows fell out of the window.
                    for row in foot_list.chunks(2) {
                        ui.allocate_ui_with_layout(egui::vec2(side_w - 8.0, 34.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            for f in row {
                                foot_item(ui, *f);
                            }
                        });
                    }
                } else {
                    for f in foot_list {
                        foot_item(ui, f);
                    }
                }
            });
            let h = foot.response.rect.height();
            if (h - self.foot_h).abs() > 0.5 && h.is_finite() && h > 0.0 {
                self.foot_h = h;
                ctx.request_repaint();
            }
        });
    }

    /// The settings popup: tabs of a fixed size, so nothing moves under the pointer.
    fn settings_menu(&mut self, ui: &mut egui::Ui) {
        let p = self.palette;
        ui.set_width(SETTINGS_W);
        // Set, not asked for: egui offers a popup 400 px at first, however tall the window is, and
        // the last rows were cut there.
        ui.set_height(settings_height(ui.ctx().content_rect().height()));
        let tabs = SettingsTab::ALL.map(|t| (t, t.label()));
        kit::seg_fill(ui, &p, &mut self.settings_tab, &tabs);
        ui.add_space(4.0);
        let tab = self.settings_tab;
        let changed = egui::ScrollArea::vertical().id_salt(("settings", tab.id())).auto_shrink(false).show(ui, |ui| {
            // Clear of the floating scroll bar.
            ui.set_width(SETTINGS_W - 10.0);
            match tab {
                SettingsTab::Look => self.settings_look(ui),
                SettingsTab::Display => self.settings_display(ui),
                SettingsTab::Sidebar => self.settings_sidebar(ui),
                SettingsTab::Security => self.settings_security(ui),
                SettingsTab::Backup => self.settings_backup(ui),
            }
        }).inner;
        if changed {
            self.reapply(ui.ctx());
            self.settings_unsaved = true;
        }
        // A colour being dragged changes every frame: written once, when the button is let go.
        if self.settings_unsaved && !ui.input(|i| i.pointer.any_down()) {
            self.settings_unsaved = false;
            self.save_settings();
        }
    }

    /// Themes and colours. Like the other tabs: true when a setting changed.
    fn settings_look(&mut self, ui: &mut egui::Ui) -> bool {
        let p = self.palette;
        let mut changed = false;
        // No heading: the tab above says the same.
        // The presets, then the user's own themes (marked ★), two to a row.
        let gap = 8.0;
        let w = ((ui.available_width() - gap) / 2.0).floor();
        for pair in theme::all_themes().chunks(2) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for preset in pair {
                    let on = preset.id == self.settings.preset;
                    if theme_card(ui, &p, preset, on, w).clicked() && !on {
                        self.settings.preset = preset.id.into();
                        self.settings.bg = None;
                        if preset.id.starts_with(theme::CUSTOM_PREFIX) {
                            self.settings.accent = None;
                        }
                        changed = true;
                    }
                }
            });
        }
        ui.add_space(2.0);
        if kit::btn(ui, &p, "palette", crate::i18n::t("Tuỳ chỉnh giao diện…")).clicked() {
            self.theme_editor_open = true;
            ui.close();
        }
        if ui.checkbox(&mut self.settings.follow_system, crate::i18n::t("Sáng/tối theo Windows")).on_hover_text(crate::i18n::t("Windows đang tối thì dùng giao diện Tối, đang sáng thì dùng Trắng (nếu giao diện đang chọn khác kiểu)")).changed() {
            changed = true;
        }
        ui.separator();
        settings_head(ui, &p, crate::i18n::t("Màu"));
        let base = theme::by_id(&self.settings.preset);
        let rgb = |c: Color32| [c.r(), c.g(), c.b()];
        for accent in [false, true] {
            let mut c = if accent { self.settings.accent.unwrap_or(rgb(base.accent)) } else { self.settings.bg.unwrap_or(rgb(base.bg)) };
            // Windows' accent is in use: the own one would change nothing.
            let enabled = !(accent && self.settings.system_accent);
            let open = enabled && self.settings_pick == Some(accent);
            let label = if accent { crate::i18n::t("Màu nhấn") } else { crate::i18n::t("Màu nền tuỳ chỉnh") };
            let row = ui.add_enabled(enabled, |ui: &mut egui::Ui| color_row(ui, &p, c, label, open)).on_disabled_hover_text(crate::i18n::t("Đang dùng màu nhấn của Windows"));
            let toggled = row.clicked();
            if toggled {
                self.settings_pick = (!open).then_some(accent);
            }
            if !open {
                continue;
            }
            // In place, not `color_edit_button`: its picker is a popup of its own, and egui keeps one
            // popup open at a time, so opening it closed these settings (and itself with them).
            let block = ui.indent(("settings-pick", accent), |ui| {
                ui.spacing_mut().slider_width = 200.0;
                // A code typed or pasted; follows the picker while not being edited.
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Hex").size(12.5).color(p.fg2));
                    let id = egui::Id::NULL.with(("settings-hex", accent));
                    if !ui.memory(|m| m.has_focus(id)) {
                        self.settings_hex = theme::to_hex(Color32::from_rgb(c[0], c[1], c[2]));
                    }
                    let typed = theme::parse_hex(self.settings_hex.trim());
                    let fg = if typed.is_some() { p.fg } else { kit::bad_text(&p) };
                    let edit = egui::TextEdit::singleline(&mut self.settings_hex).id(id).font(egui::FontId::monospace(12.5)).text_color(fg).desired_width(90.0).align(egui::Align2::LEFT_CENTER);
                    if ui.add_sized([106.0, 30.0], edit).changed() {
                        if let Some(col) = theme::parse_hex(self.settings_hex.trim()) {
                            c = rgb(col);
                            if accent {
                                self.settings.accent = Some(c);
                            } else {
                                self.settings.bg = Some(c);
                            }
                            changed = true;
                        }
                    }
                });
                let mut col = Color32::from_rgb(c[0], c[1], c[2]);
                if egui::color_picker::color_picker_color32(ui, &mut col, egui::color_picker::Alpha::Opaque) {
                    c = rgb(col);
                    if accent {
                        self.settings.accent = Some(c);
                    } else {
                        self.settings.bg = Some(c);
                    }
                    changed = true;
                }
                // egui's strip of the picked colour has no edge: the background's own colour on this
                // popup read as a hole. It lies above the square and the hue bar.
                let (w, row, gap) = (ui.spacing().slider_width, ui.spacing().interact_size.y, ui.spacing().item_spacing.y);
                let strip = egui::Rect::from_min_size(egui::pos2(ui.max_rect().left(), ui.min_rect().bottom() - w - 2.0 * (row + gap)), egui::vec2(w, row));
                ui.painter().rect_stroke(strip, ui.visuals().widgets.noninteractive.corner_radius, egui::Stroke::new(1.0, theme::border2(&p)), egui::StrokeKind::Inside);
            });
            ui.add_space(4.0);
            // Just opened: the whole picker comes into view.
            let seen = egui::Id::NULL.with("settings-pick-seen");
            if ui.data(|d| d.get_temp::<bool>(seen)) != Some(accent) && !toggled {
                ui.data_mut(|d| d.insert_temp(seen, accent));
                ui.scroll_to_rect(block.response.rect, None);
            }
        }
        if self.settings_pick.is_none() {
            ui.data_mut(|d| d.remove::<bool>(egui::Id::NULL.with("settings-pick-seen")));
        }
        if ui.checkbox(&mut self.settings.system_accent, crate::i18n::t("Dùng màu nhấn của Windows")).changed() {
            self.sys_accent = if self.settings.system_accent { shell::windows_accent() } else { None };
            changed = true;
        }
        let mut shared = !self.settings.product_colors;
        if ui.checkbox(&mut shared, crate::i18n::t("Dùng nền chung cho mọi tool")).on_hover_text(crate::i18n::t("Database và API dùng màu riêng (giống bản web)")).changed() {
            self.settings.product_colors = !shared;
            theme::set_product_colors(self.settings.product_colors);
            changed = true;
        }
        if (self.settings.bg.is_some() || self.settings.accent.is_some()) && kit::btn(ui, &p, "refresh", crate::i18n::t("Bỏ màu tuỳ chỉnh")).clicked() {
            self.settings.bg = None;
            self.settings.accent = None;
            changed = true;
        }
        changed
    }

    /// Language, density, text size, contrast.
    fn settings_display(&mut self, ui: &mut egui::Ui) -> bool {
        let p = self.palette;
        let mut changed = false;
        settings_head(ui, &p, crate::i18n::t("Ngôn ngữ"));
        let mut lang = if self.settings.lang == "en" { "en" } else { "vi" };
        if kit::seg(ui, &p, &mut lang, &[("vi", "Tiếng Việt"), ("en", "English")]) {
            self.settings.lang = lang.into();
            crate::i18n::set_english(lang == "en");
            changed = true;
        }
        ui.add_space(6.0);
        settings_head(ui, &p, crate::i18n::t("Mật độ"));
        let mut d = match self.settings.density.as_str() { "compact" => "compact", "comfy" => "comfy", _ => "normal" };
        if kit::seg(ui, &p, &mut d, &[("compact", crate::i18n::t("Gọn")), ("normal", crate::i18n::t("Vừa")), ("comfy", crate::i18n::t("Thoáng"))]) {
            self.settings.density = d.into();
            changed = true;
        }
        ui.add_space(6.0);
        settings_head(ui, &p, crate::i18n::t("Cỡ chữ"));
        let now = (self.settings.ui_scale.clamp(0.75, 1.5) * 100.0).round() as u32;
        // A size set with Ctrl+= / Ctrl+- shows as a choice of its own.
        let own = format!("{now}%");
        let mut sizes = vec![(90, "90%"), (100, "100%"), (110, "110%"), (125, "125%")];
        if !sizes.iter().any(|(s, _)| *s == now) {
            sizes.push((now, own.as_str()));
            sizes.sort();
        }
        let mut sc = now;
        if kit::seg(ui, &p, &mut sc, &sizes) {
            self.settings.ui_scale = sc as f32 / 100.0;
            changed = true;
        }
        ui.add_space(6.0);
        changed |= ui.checkbox(&mut self.settings.contrast, crate::i18n::t("Tương phản cao")).changed();
        changed |= ui.checkbox(&mut self.settings.due_note, crate::i18n::t("Nhắc việc đến hạn mỗi ngày")).on_hover_text(crate::i18n::t("Lần đầu dùng DevSuite trong ngày: báo số việc đến hạn trong Ghi chú và ngày đã lưu sắp tới trong Lịch")).changed();
        changed
    }

    /// The sidebar's style, and its tools: which show and in what order.
    fn settings_sidebar(&mut self, ui: &mut egui::Ui) -> bool {
        let p = self.palette;
        let mut changed = false;
        let mut sb = match self.settings.sidebar.as_str() { "compact" => "compact", "wide" => "wide", _ => "normal" };
        if kit::seg(ui, &p, &mut sb, &[("compact", crate::i18n::t("Chỉ icon")), ("normal", crate::i18n::t("Icon + chữ")), ("wide", crate::i18n::t("Rộng"))]) {
            self.settings.sidebar = sb.into();
            changed = true;
        }
        if sb == "wide" && self.side_mode() != "wide" {
            ui.add(egui::Label::new(RichText::new(crate::i18n::t("Cửa sổ đang hẹp: thanh bên tạm hiện kiểu Icon + chữ.")).size(11.5).color(p.fg3)).wrap());
        }
        ui.add(egui::Label::new(RichText::new(crate::i18n::t("Kéo trên thanh bên hoặc dùng mũi tên để đổi thứ tự:")).size(11.5).color(p.fg3)).wrap());
        let order = self.settings.order.clone();
        let mut moved: Option<(usize, usize)> = None;
        ui.scope(|ui| {
            // Twelve rows fit the popup in the smallest window without scrolling.
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.spacing_mut().interact_size.y = 26.0;
            for (i, t) in order.iter().copied().enumerate() {
                let mut on = !self.settings.hidden.contains(&t);
                let last = on && self.settings.visible().len() <= 1;
                ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 28.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.set_min_height(28.0);
                    let r = ui.add_enabled(!last, egui::Checkbox::new(&mut on, t.display())).on_disabled_hover_text(crate::i18n::t("Thanh bên cần ít nhất một tool"));
                    if r.changed() {
                        if on {
                            self.settings.hidden.retain(|x| *x != t);
                        } else {
                            self.settings.hidden.push(t);
                        }
                        changed = true;
                    }
                    // Order without a mouse drag on the sidebar, and for hidden tools too.
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        if ui.add_enabled(i + 1 < order.len(), |ui: &mut egui::Ui| kit::icon_btn(ui, &p, "arrow-down", crate::i18n::t("Xuống dưới"))).clicked() {
                            moved = Some((i, i + 1));
                        }
                        if ui.add_enabled(i > 0, |ui: &mut egui::Ui| kit::icon_btn(ui, &p, "arrow-up", crate::i18n::t("Lên trên"))).clicked() {
                            moved = Some((i, i - 1));
                        }
                    });
                });
            }
        });
        if let Some((a, b)) = moved {
            self.settings.order.swap(a, b);
            changed = true;
        }
        if kit::btn(ui, &p, "refresh", crate::i18n::t("Khôi phục thứ tự mặc định")).clicked() {
            self.settings.order = Tool::ALL.to_vec();
            self.settings.hidden.clear();
            changed = true;
        }
        changed
    }

    /// Windows Hello and the lock.
    fn settings_security(&mut self, ui: &mut egui::Ui) -> bool {
        let p = self.palette;
        let mut changed = false;
        let hello = secure::hello_state();
        ui.horizontal(|ui| {
            let (c, m) = match hello {
                Some(true) => (kit::GREEN, crate::i18n::t("Windows Hello sẵn sàng")),
                Some(false) => (kit::RED, crate::i18n::t("Windows Hello chưa được thiết lập")),
                None => (p.fg3, crate::i18n::t("Đang kiểm tra Windows Hello…")),
            };
            let (dot, _) = ui.allocate_exact_size(egui::vec2(10.0, 20.0), egui::Sense::hover());
            ui.painter().circle_filled(dot.center(), 4.0, c);
            ui.label(RichText::new(m).size(13.0).color(p.fg2));
        });
        ui.add_enabled_ui(hello == Some(true), |ui| {
            changed |= ui.checkbox(&mut self.settings.lock_on_start, crate::i18n::t("Khoá khi mở DevSuite")).changed();
            // Under its label: five choices beside it would be cut.
            ui.add_space(4.0);
            settings_head(ui, &p, crate::i18n::t("Tự khoá sau"));
            changed |= kit::seg(ui, &p, &mut self.settings.lock_idle, &[(0u32, crate::i18n::t("Tắt")), (5, crate::i18n::t("5 phút")), (15, crate::i18n::t("15 phút")), (30, crate::i18n::t("30 phút")), (60, crate::i18n::t("1 giờ"))]);
            ui.add_space(4.0);
            if kit::btn(ui, &p, "lock", crate::i18n::t("Khoá ngay (Ctrl+Alt+L)")).clicked() {
                self.lock.lock();
                ui.close();
            }
        });
        ui.add_space(6.0);
        ui.add(egui::Label::new(RichText::new(crate::i18n::t("Mật khẩu DB nằm trong Windows Credential Manager; mật khẩu máy Linux mã hoá bằng DPAPI. Cả hai chỉ tài khoản Windows này mở được.")).size(11.5).color(p.fg3)).wrap());
        changed
    }

    /// Backups in OneDrive or a chosen folder.
    fn settings_backup(&mut self, ui: &mut egui::Ui) -> bool {
        let p = self.palette;
        let mut changed = false;
        // A screenshot never shows the user's own OneDrive folder and backups, only a test folder.
        let root = secure::backup_root().filter(|_| self.shot.is_none() || std::env::var_os("DEVSUITE_NATIVE_BACKUP_DIR").is_some());
        let synced = root.as_deref().is_some_and(secure::in_onedrive);
        settings_head(ui, &p, if synced { crate::i18n::t("Sao lưu (OneDrive)") } else { crate::i18n::t("Thư mục sao lưu") });
        let pick = if root.is_some() { crate::i18n::t("Đổi thư mục…") } else { crate::i18n::t("Chọn thư mục…") };
        match root {
            None => {
                ui.add(egui::Label::new(RichText::new(crate::i18n::t("Không thấy thư mục OneDrive trên máy này. Chọn một thư mục khác để sao lưu và khôi phục, ví dụ trên USB hoặc ổ mạng.")).size(12.0).color(p.fg3)).wrap());
                ui.add_space(4.0);
            }
            Some(root) => {
                let path = root.display().to_string();
                let shown = kit::elide_middle(ui, &path, ui.available_width(), 11.5);
                ui.label(RichText::new(shown).size(11.5).color(p.fg3)).on_hover_text(if synced { format!("{path}\n{}", crate::i18n::t("OneDrive đồng bộ thư mục này sang máy khác")) } else { path.clone() });
                if self.backups.ui(ui, &p, &root) {
                    self.backup_now(ui.ctx());
                }
                changed |= ui.checkbox(&mut self.settings.backup_auto, crate::i18n::t("Tự sao lưu khi thoát (mỗi ngày một lần)")).changed();
                ui.add(egui::Label::new(RichText::new(crate::i18n::t("Gồm cài đặt các tool, ngày đã lưu trong Lịch, máy Linux và kết nối DB; không kèm mật khẩu và nội dung chưa lưu trong Code, Git.")).size(11.5).color(p.fg3)).wrap());
                ui.add_space(4.0);
            }
        }
        ui.horizontal(|ui| {
            if kit::btn(ui, &p, "folder", pick).clicked() {
                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                    match dir.to_str() {
                        Some(d) => self.choose_backup_dir(Some(d.to_string())),
                        None => kit::toast(ui.ctx(), kit::Kind::Error, crate::i18n::t("Không dùng được thư mục này: tên có ký tự không hợp lệ.")),
                    }
                }
            }
            if self.settings.backup_dir.is_some() && secure::has_onedrive() && kit::btn(ui, &p, "cloud", crate::i18n::t("Dùng OneDrive")).clicked() {
                self.choose_backup_dir(None);
            }
        });
        changed
    }

    /// Backups go to and are listed from this folder from now on (None: OneDrive). Those already
    /// made stay where they are.
    fn choose_backup_dir(&mut self, dir: Option<String>) {
        secure::set_backup_dir(dir.as_deref());
        self.settings.backup_dir = dir;
        self.save_settings();
    }

    /// The day's first look at DevSuite tells what is due. Called only unlocked: it shows names.
    fn due_note(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.due {
            match rx.try_recv() {
                Ok(text) => {
                    self.due = None;
                    if let Some(text) = text {
                        kit::toast(ctx, kit::Kind::Info, text);
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.due = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
            return;
        }
        if !self.settings.due_note || self.welcome || self.shot.is_some() {
            return;
        }
        let today = chrono::Local::now().date_naive().to_string();
        if self.settings.due_day == today {
            return;
        }
        self.settings.due_day = today;
        self.save_settings();
        let (tx, rx) = std::sync::mpsc::channel();
        self.due = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(due_text(tb_notes::due_today().unwrap_or_default(), &calendar::dates_due()));
            ctx.request_repaint();
        });
    }

    /// The first start's card: language, look, and whether Gõ Việt hooks the keyboard.
    fn welcome_ui(&mut self, ctx: &egui::Context) {
        if !self.welcome {
            return;
        }
        let p = self.palette;
        let (mut changed, mut done) = (false, false);
        // No way out but its button: closing it otherwise would leave Gõ Việt unanswered.
        egui::Modal::new(egui::Id::NULL.with("welcome")).frame(egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(20)).show(ctx, |ui| {
            ui.set_width(420.0f32.min(ctx.content_rect().width() - 80.0).max(200.0));
            ui.label(RichText::new(crate::i18n::t("Chào mừng đến với DevSuite")).family(theme::semibold()).size(18.0).color(p.fg));
            ui.add_space(2.0);
            ui.add(egui::Label::new(RichText::new(crate::i18n::t("Chọn vài điều trước khi bắt đầu. Lúc nào cũng đổi lại được trong Cài đặt và trang Gõ Việt.")).size(12.5).color(p.fg2)).wrap());
            ui.add_space(12.0);
            settings_head(ui, &p, crate::i18n::t("Ngôn ngữ"));
            let mut en = self.settings.lang == "en";
            if kit::seg(ui, &p, &mut en, &[(false, "Tiếng Việt"), (true, "English")]) {
                self.settings.lang = if en { "en".into() } else { "vi".into() };
                crate::i18n::set_english(en);
                changed = true;
            }
            ui.add_space(10.0);
            settings_head(ui, &p, crate::i18n::t("Giao diện"));
            let mut look = if self.settings.follow_system { 2u8 } else { u8::from(p.dark) };
            if kit::seg(ui, &p, &mut look, &[(0, crate::i18n::t("Sáng")), (1, crate::i18n::t("Tối")), (2, crate::i18n::t("Theo Windows"))]) {
                self.settings.follow_system = look == 2;
                self.settings.preset = if look == 1 { "dark".into() } else { "white".into() };
                changed = true;
            }
            ui.add_space(10.0);
            settings_head(ui, &p, crate::i18n::t("Gõ Việt"));
            kit::seg(ui, &p, &mut self.welcome_viet, &[(true, crate::i18n::t("Bật")), (false, crate::i18n::t("Tắt"))]);
            ui.add_space(2.0);
            ui.add(egui::Label::new(RichText::new(crate::i18n::t("Bộ gõ tiếng Việt cho mọi ứng dụng. Khi bật, DevSuite đọc phím gõ trên cả máy trong lúc nó đang mở; Ctrl+Shift chuyển Việt/Anh.")).size(12.0).color(p.fg3)).wrap());
            ui.add_space(16.0);
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 30.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                done = kit::primary_btn(ui, &p, "", crate::i18n::t("Bắt đầu")).clicked();
            });
        });
        if changed {
            self.reapply(ctx);
            self.save_settings();
        }
        if done {
            self.end_welcome(ctx);
        }
    }

    /// Keeps the Gõ Việt answer in its own settings file, which nothing has read yet (see `new`).
    /// When that cannot be done, Gõ Việt stays off and the next start asks again.
    fn end_welcome(&mut self, ctx: &egui::Context) {
        self.welcome = false;
        if self.shot.is_some() {
            return;
        }
        let path = devsuite_server::default_data_dir().join("native-vietkey.json");
        let now = match std::fs::read_to_string(&path) {
            Ok(s) => Ok(Some(s)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.to_string()),
        };
        let kept = now.and_then(|n| vietkey_choice(n.as_deref(), self.welcome_viet)).and_then(|new| new.map_or(Ok(()), |s| theme::write_atomic(&path, &s)));
        if let Err(e) = kept {
            kit::toast(ctx, kit::Kind::Error, crate::i18n::tf(format!("Chưa lưu được lựa chọn Gõ Việt, lần mở sau sẽ hỏi lại: {e}")));
            return;
        }
        self.settings.welcome_due = false;
        self.save_settings();
        if self.welcome_viet && vietkey::other_ime().is_none() {
            vietkey::start(ctx);
        }
    }

    fn backup_now(&mut self, ctx: &egui::Context) {
        self.save_settings();
        if let Some(c) = &self.code {
            c.on_exit();
        }
        if let Some(m) = &self.mermaid {
            m.on_exit();
        }
        self.flush_tools();
        // On a worker thread: OneDrive can be slow. A toast says how it went.
        self.backups.start_make(ctx);
    }

    /// Commit messages and API requests typed in the last moments, or in a tool hidden since.
    fn flush_tools(&mut self) {
        if let Some(g) = self.git.as_mut() {
            g.flush();
        }
        if let Some(a) = self.api.as_mut() {
            a.flush();
        }
    }

    /// Runs the timers. `away`: nothing drawn now can be seen (locked, or minimised), so a toast
    /// would run out unseen; the sound and the flashing taskbar button come at once, and a toast
    /// says it again when the user is back. No timer's name is shown before that.
    fn tick_timers(&mut self, ctx: &egui::Context, away: bool) {
        let Some(tb) = self.toolbox.as_mut() else { return };
        let before = if away { kit::notes(ctx).1 } else { 0 };
        kit::set_note_source(ctx, Tool::Toolbox.label());
        tb.tick(ctx);
        if away {
            let (list, unread) = kit::notes(ctx);
            // An error is about the timer's file; the rest are timers that ended, now or while
            // DevSuite was closed.
            self.rang |= list.iter().rev().take(unread.saturating_sub(before)).any(|n| n.kind != kit::Kind::Error);
        } else if std::mem::take(&mut self.rang) {
            kit::toast(ctx, kit::Kind::Info, crate::i18n::t("Có hẹn giờ đã hết trong lúc DevSuite bị khoá hoặc thu nhỏ: xem trong Thông báo"));
        }
        kit::set_note_source(ctx, self.settings.tool.label());
    }

    /// Takes in what git commands finished.
    fn poll_git(&mut self, ctx: &egui::Context) {
        if let Some(g) = self.git.as_mut() {
            kit::set_note_source(ctx, Tool::Git.label());
            g.poll(ctx);
            kit::set_note_source(ctx, self.settings.tool.label());
        }
    }

    /// On the lock screen: a timer rang, without its name.
    fn rang_note(&self, ctx: &egui::Context, p: &theme::Palette) {
        if !self.rang {
            return;
        }
        egui::Area::new(egui::Id::NULL.with("lock-rang")).order(egui::Order::Foreground).interactable(false).anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 16.0)).show(ctx, |ui| {
            egui::Frame::new().fill(p.bg3).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(egui::Margin::symmetric(14, 9)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    icons::show(ui, "timer", 16.0, p.accent);
                    ui.label(RichText::new(crate::i18n::t("Có hẹn giờ đã hết. Mở khoá để xem.")).size(13.0).color(p.fg));
                });
            });
        });
    }

    /// Lets the tools take in finished work while they are not drawn (see `ToolHooks`). What they
    /// report is noted as theirs, not as that of the tool on screen.
    fn background(&mut self, ctx: &egui::Context) {
        let from = |t: Tool| kit::set_note_source(ctx, t.label());
        if let Some(x) = self.api.as_mut() {
            from(Tool::Api);
            x.background(ctx);
        }
        if let Some(x) = self.database.as_mut() {
            from(Tool::Database);
            x.background(ctx);
        }
        if let Some(x) = self.code.as_mut() {
            from(Tool::Code);
            x.background(ctx);
        }
        if let Some(x) = self.linux.as_mut() {
            from(Tool::Linux);
            x.background(ctx);
        }
        if let Some(x) = self.onedrive.as_mut() {
            from(Tool::OneDrive);
            x.background(ctx);
        }
        if let Some(x) = self.terminal.as_mut() {
            from(Tool::Terminal);
            x.background(ctx);
        }
        from(self.settings.tool);
    }

    /// What closing DevSuite now would cut off or lose, one line each.
    fn losses(&self) -> Vec<String> {
        let busy = [
            (Tool::Terminal, self.terminal.as_ref().and_then(|x| x.busy())),
            (Tool::Git, self.git.as_ref().and_then(|x| x.busy())),
            (Tool::Database, self.database.as_ref().and_then(|x| x.busy())),
            (Tool::OneDrive, self.onedrive.as_ref().and_then(|x| x.busy())),
            (Tool::Linux, self.linux.as_ref().and_then(|x| x.busy())),
            (Tool::Api, self.api.as_ref().and_then(|x| x.busy())),
            (Tool::Code, self.code.as_ref().and_then(|x| x.busy())),
        ];
        let mut out: Vec<String> = busy.into_iter().filter_map(|(t, what)| Some(format!("{}: {}", t.display(), what?))).collect();
        if let Some(tb) = &self.toolbox {
            out.extend(tb.unsaved());
        }
        out
    }

    /// The main window was told to close: asks first when that would lose something. Windows
    /// ending the session does not come this way (winit leaves WM_QUERYENDSESSION to Windows, which
    /// goes on), and a close sent during a shutdown is not asked about either.
    fn check_close(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        // Work that finished behind another tool is not work any more.
        self.poll_git(ctx);
        self.background(ctx);
        if !close_needs_ask(self.losses().len(), self.close_ok, self.restart, self.shot.is_some(), windows_closing()) {
            return;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        self.close_ask = true;
        if hidden(ctx) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        ctx.request_repaint();
    }

    /// The question before closing. On the lock screen it does not say what is open.
    fn close_ui(&mut self, ctx: &egui::Context, p: &theme::Palette, locked: bool) {
        if !self.close_ask {
            return;
        }
        let losses = self.losses();
        if losses.is_empty() {
            // All of it finished or was saved meanwhile: nothing to ask, and nothing closes by itself.
            self.close_ask = false;
            return;
        }
        let mut act = None;
        let r = egui::Modal::new(egui::Id::NULL.with("app-close-ask")).frame(egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18)).show(ctx, |ui| {
            ui.set_width(460.0f32.min(ctx.content_rect().width() - 80.0).max(200.0));
            ui.horizontal(|ui| {
                icons::show(ui, "alert", 16.0, kit::warn_text(p));
                ui.label(RichText::new(crate::i18n::t("Đóng DevSuite?")).family(theme::semibold()).size(16.0).color(p.fg));
            });
            ui.add_space(6.0);
            let why = if locked { crate::i18n::t("Còn việc đang chạy hoặc thay đổi chưa lưu; đóng sẽ mất. Mở khoá để xem.") } else { crate::i18n::t("Đóng bây giờ sẽ dừng việc đang chạy và bỏ thay đổi chưa lưu ở đây:") };
            ui.add(egui::Label::new(RichText::new(why).size(12.5).color(p.fg2)).wrap());
            if !locked {
                ui.add_space(8.0);
                egui::Frame::new().fill(p.bg2).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(8).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    egui::ScrollArea::vertical().max_height(180.0).auto_shrink([false, true]).show(ui, |ui| {
                        for l in &losses {
                            ui.add(egui::Label::new(RichText::new(l).size(12.5).color(p.fg)).wrap());
                        }
                    });
                });
            }
            ui.add_space(14.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if kit::danger_btn(ui, p, "", crate::i18n::t("Đóng luôn")).clicked() {
                    act = Some(true);
                }
                if kit::btn(ui, p, "", crate::i18n::t("Ở lại")).clicked() {
                    act = Some(false);
                }
            });
        });
        if r.should_close() {
            act = act.or(Some(false));
        }
        match act {
            Some(true) => {
                self.close_ask = false;
                self.close_ok = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Some(false) => self.close_ask = false,
            None => {}
        }
    }

    fn take_shot(&mut self, ctx: &egui::Context) {
        let Some((path, start, asked, done)) = self.shot.as_mut() else { return };
        if done.load(std::sync::atomic::Ordering::SeqCst) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if !*asked && start.elapsed().as_secs_f32() > std::env::var("DEVSUITE_NATIVE_SHOT_DELAY").ok().and_then(|v| v.parse().ok()).unwrap_or(5.0_f32).min(SHOT_MAX_SECS as f32 / 2.0) {
            *asked = true;
            let (path, done) = (path.clone(), done.clone());
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                let _ = save_bmp(&path, &img);
                done.store(true, std::sync::atomic::Ordering::SeqCst);
            })));
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }

    /// Draws one tool into `ui`.
    fn tool_ui(&mut self, t: Tool, ui: &mut egui::Ui, frame: &mut eframe::Frame, actions: &mut Vec<Action>) {
        let p = self.palette;
        let ctx = ui.ctx().clone();
        kit::set_note_source(&ctx, t.label());
        if self.popped(t) && self.in_popout != Some(t) {
            self.popped_placeholder(t, ui);
            return;
        }
        match t {
            Tool::OneDrive => {
                let od = self.onedrive.get_or_insert_with(|| onedrive::OneDrive::new(self.settings.onedrive_cwd.clone()));
                od.ui(ui, &p, actions);
                let cwd = od.cwd().map(|c| c.to_path_buf());
                if cwd != self.settings.onedrive_cwd {
                    self.settings.onedrive_cwd = cwd;
                    self.save_settings();
                }
            }
            Tool::Arke => self.arke.ui(ui, &p),
            Tool::Code => self.code.get_or_insert_with(|| code::Code::new(&ctx)).ui(ui, &p, actions),
            Tool::Terminal => self.terminal.get_or_insert_with(terminal::Terminal::new).ui(ui, &p),
            Tool::Mermaid => self.mermaid.get_or_insert_with(mermaid::Mermaid::new).ui(ui, &p),
            Tool::Api => self.api.get_or_insert_with(|| api::Api::new(&ctx)).ui(ui, &p),
            Tool::Database => self.database.get_or_insert_with(|| database::Database::new(&ctx)).ui(ui, &p),
            Tool::Calendar => self.calendar.get_or_insert_with(calendar::Calendar::new).ui(ui, &p, frame),
            Tool::Vietkey => self.vietkey.get_or_insert_with(vietkey::VietkeyTab::new).ui(ui, &p),
            Tool::Toolbox => self.toolbox.get_or_insert_with(toolbox::Toolbox::new).ui(ui, &p),
            Tool::Git => self.git.get_or_insert_with(|| git::Git::new(&ctx)).ui(ui, &p, actions),
            Tool::Linux => self.linux.get_or_insert_with(|| linux::Linux::new(&ctx)).ui(ui, &p, actions),
        }
    }

    /// What the main window shows for a tool that lives in its own window.
    fn popped_placeholder(&mut self, t: Tool, ui: &mut egui::Ui) {
        let p = self.palette;
        let mut act = None;
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() * 0.32).max(24.0));
            icons::show(ui, "external", 40.0, p.fg3);
            ui.add_space(10.0);
            ui.label(RichText::new(crate::i18n::tf(format!("{} đang mở trong cửa sổ riêng", t.display()))).size(16.0).family(theme::semibold()).color(p.fg));
            ui.add_space(4.0);
            ui.label(RichText::new(crate::i18n::t("Đóng cửa sổ đó hoặc bấm “Đưa về” để dùng lại ở đây.")).size(12.5).color(p.fg2));
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                // Centred by the row's width last frame.
                let key = egui::Id::NULL.with("popped-row-w");
                let w = ui.ctx().data(|d| d.get_temp::<f32>(key)).unwrap_or(300.0);
                ui.add_space(((ui.available_width() - w) / 2.0).max(0.0));
                let go = kit::btn(ui, &p, "external", crate::i18n::t("Đến cửa sổ đó"));
                let back = kit::flat_btn(ui, &p, "arrow-left", crate::i18n::t("Đưa về cửa sổ chính"));
                let now = back.rect.right() - go.rect.left();
                if (now - w).abs() > 0.5 {
                    ui.ctx().data_mut(|d| d.insert_temp(key, now));
                    ui.ctx().request_repaint();
                }
                if go.clicked() {
                    act = Some(false);
                }
                if back.clicked() {
                    act = Some(true);
                }
            });
        });
        match act {
            Some(false) => self.focus_popout = Some(t),
            Some(true) => self.pop_in(t, true),
            None => {}
        }
    }

    /// Settles where the window of `t` opens, once per opening: where it was last.
    fn popout_place(&mut self, t: Tool) {
        let key = t.label();
        if self.popout_open.contains_key(key) {
            return;
        }
        // A monitor that was unplugged would leave the window off-screen: then the OS picks.
        let place = self.popout_live.get(key).or_else(|| self.settings.popout_rects.get(key)).copied().filter(|[x, y, w, h]| w.is_finite() && h.is_finite() && x.is_finite() && y.is_finite() && on_screen(*x, *y, *w, self.ppp));
        self.popout_open.insert(key.to_string(), place);
    }

    /// The window of a popped-out tool: the place it opened at (`popout_place`), or a default size.
    fn popout_builder(&self, t: Tool, top: bool) -> egui::ViewportBuilder {
        let mut b = egui::ViewportBuilder::default()
            .with_title(format!("{} · DevSuite", t.display()))
            .with_inner_size([1100.0, 760.0])
            .with_min_inner_size([520.0, 360.0])
            .with_window_level(if top { egui::WindowLevel::AlwaysOnTop } else { egui::WindowLevel::Normal });
        if let Some([x, y, w, h]) = self.popout_open.get(t.label()).copied().flatten() {
            b = b.with_position([x, y]).with_inner_size([w.max(520.0), h.max(360.0)]);
        }
        b
    }

    /// While DevSuite is locked, popped-out windows stay alive but hidden (and keep their place).
    fn popouts_hidden(&mut self, ctx: &egui::Context) {
        for t in self.settings.popouts.clone() {
            if !splittable(t) {
                continue;
            }
            let id = egui::ViewportId::from_hash_of(("devsuite-popout", t.label()));
            let top = self.settings.popout_top.contains(&t);
            self.popout_place(t);
            let builder = self.popout_builder(t, top).with_visible(false);
            ctx.clone().show_viewport_immediate(id, builder, |_ui, _class| {});
        }
    }

    /// Pieces of tools popped into their own windows (`kit::popup_window`): every frame, whichever
    /// tool is on screen and even when the tool itself is popped out. Not called while locked
    /// (`ui` returns before this), so egui closes those windows then; each one comes back at the
    /// same place (kit remembers it for the session) once DevSuite is unlocked.
    fn piece_popups(&mut self, ctx: &egui::Context) {
        let p = self.palette;
        self.pieces_shown = true;
        self.background(ctx);
        if let Some(x) = self.toolbox.as_mut() {
            x.popups(ctx, &p);
        }
        if let Some(x) = self.database.as_mut() {
            x.popups(ctx, &p);
        }
        if let Some(x) = self.code.as_mut() {
            x.popups(ctx, &p);
        }
        if let Some(x) = self.terminal.as_mut() {
            x.popups(ctx, &p);
        }
        if let Some(x) = self.api.as_mut() {
            x.popups(ctx, &p);
        }
    }

    /// Shows every popped-out tool in its own OS window.
    fn popouts_ui(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame, actions: &mut Vec<Action>) {
        // Windows closed since: they open at their newest place next time.
        let popouts = &self.settings.popouts;
        self.popout_open.retain(|k, _| popouts.iter().any(|t| t.label() == k));
        for t in self.settings.popouts.clone() {
            if !splittable(t) {
                continue;
            }
            let id = egui::ViewportId::from_hash_of(("devsuite-popout", t.label()));
            if self.focus_popout == Some(t) {
                self.focus_popout = None;
                ctx.send_viewport_cmd_to(id, egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd_to(id, egui::ViewportCommand::Focus);
            }
            let top = self.settings.popout_top.contains(&t);
            // Shown again explicitly: while locked the window was hidden, and egui only sends
            // a visibility change when the builder names one.
            self.popout_place(t);
            let builder = self.popout_builder(t, top).with_visible(true);
            let (closed, act) = ctx.clone().show_viewport_immediate(id, builder, |ui, _class| {
                let p = self.palette;
                let (closed, outer, inner) = ui.ctx().input(|i| (i.viewport().close_requested(), i.viewport().outer_rect, i.viewport().inner_rect));
                // Remember where the window is, so it comes back there (saved with the settings).
                if let (Some(o), Some(n)) = (outer, inner) {
                    if n.width() > 100.0 && n.height() > 100.0 && !ui.ctx().input(|i| i.viewport().minimized.unwrap_or(false) || i.viewport().maximized.unwrap_or(false)) {
                        self.popout_live.insert(t.label().to_string(), [o.min.x, o.min.y, n.width(), n.height()]);
                    }
                }
                let area = ui.max_rect();
                ui.painter().rect_filled(area, 0.0, if t == Tool::OneDrive { p.bg2 } else { p.bg });
                // A thin bar: which tool, keep on top, back to the main window.
                let head = egui::Rect::from_min_size(area.min, egui::vec2(area.width(), 30.0));
                ui.painter().rect_filled(head, 0.0, p.panel);
                ui.painter().hline(head.x_range(), head.bottom() - 0.5, egui::Stroke::new(1.0, p.border));
                let mut act = None;
                let mut hu = ui.new_child(egui::UiBuilder::new().max_rect(head.shrink2(egui::vec2(10.0, 0.0))).id_salt(("popout-head", t.label())).layout(egui::Layout::left_to_right(egui::Align::Center)));
                icons::show(&mut hu, t.icon(), 15.0, p.accent);
                hu.label(RichText::new(t.display()).size(12.5).family(theme::semibold()).color(p.fg));
                hu.with_layout(egui::Layout::right_to_left(egui::Align::Center), |hu| {
                    hu.spacing_mut().item_spacing.x = 2.0;
                    if kit::icon_btn(hu, &p, "external", crate::i18n::t("Đưa về cửa sổ chính (Ctrl+Alt+P)")).clicked() {
                        act = Some("in");
                    }
                    let pin_tip = if top { crate::i18n::t("Thôi giữ trên cùng") } else { crate::i18n::t("Luôn ở trên cùng") };
                    let pin = kit::icon_btn(hu, &p, "pin", pin_tip);
                    if top {
                        hu.painter().circle_filled(pin.rect.right_top() + egui::vec2(-5.0, 5.0), 2.5, p.accent);
                    }
                    if pin.clicked() {
                        act = Some("top");
                    }
                });
                if ui.ctx().input_mut(|i| i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::ALT, egui::Key::P)) {
                    act = Some("in");
                }
                // App-wide keys typed in this window: lock.
                if ui.ctx().input_mut(|i| i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::ALT, egui::Key::L)) {
                    act = Some("lock");
                }
                let body = egui::Rect::from_min_max(egui::pos2(area.min.x, head.bottom()), area.max);
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(body).id_salt(("popout", t.label())).layout(egui::Layout::top_down(egui::Align::Min)));
                child.set_clip_rect(body);
                self.in_popout = Some(t);
                self.tool_ui(t, &mut child, frame, actions);
                self.in_popout = None;
                if t == Tool::Terminal {
                    eat_zoom_keys(ui.ctx());
                }
                (closed, act)
            });
            match act {
                Some("in") => self.pop_in(t, true),
                Some("lock") => {
                    self.lock.lock();
                    ctx.request_repaint_of(egui::ViewportId::ROOT);
                }
                Some("top") => {
                    if top {
                        self.settings.popout_top.retain(|x| *x != t);
                    } else {
                        self.settings.popout_top.push(t);
                    }
                    self.save_settings();
                }
                _ if closed => self.pop_in(t, false),
                _ => {}
            }
        }
    }

    /// The content area: one tool, or two side by side with a splitter.
    fn content(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame, actions: &mut Vec<Action>) {
        let p = self.palette;
        let ctx = ui.ctx().clone();
        let area = ui.available_rect_before_wrap();
        ui.allocate_rect(area, egui::Sense::hover());
        let main = self.settings.tool;
        let fill = |t: Tool| if t == Tool::OneDrive { p.bg2 } else { p.bg };
        let Some(right) = self.split_tool() else {
            self.overlay_owner.clear();
            ui.painter().rect_filled(area, 0.0, fill(main));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area).id_salt(("pane", main.label())).layout(egui::Layout::top_down(egui::Align::Min)));
            child.set_clip_rect(area);
            self.tool_ui(main, &mut child, frame, actions);
            return;
        };
        let lw = split_width(area.width(), self.settings.split_frac);
        let lr = egui::Rect::from_min_max(area.min, egui::pos2(area.min.x + lw - 1.0, area.max.y));
        let rr = egui::Rect::from_min_max(egui::pos2(area.min.x + lw + 1.0, area.min.y), area.max);
        // The pane clicked last gets the keyboard.
        if ctx.input(|i| i.pointer.any_pressed()) {
            if let Some(pos) = ctx.input(|i| i.pointer.interact_pos()) {
                // A popup or dialog can lie over the other tool's pane: a click in it must not
                // hand the keyboard to the pane underneath, or its text boxes take no typing.
                match ctx.layer_id_at(pos).filter(|l| l.order > egui::Order::Background) {
                    Some(l) => match self.overlay_owner.iter().find(|(id, _)| *id == l) {
                        Some((_, t)) if *t == right => self.right_active = true,
                        Some((_, t)) if *t == main => self.right_active = false,
                        _ => {}
                    },
                    None if lr.contains(pos) => self.right_active = false,
                    None if rr.contains(pos) => self.right_active = true,
                    None => {}
                }
            }
        }
        let seen = overlays(&ctx);
        self.overlay_owner.retain(|(l, _)| seen.contains(l));
        let owner = self.active_tool();
        for l in seen {
            if !self.overlay_owner.iter().any(|(id, _)| *id == l) {
                self.overlay_owner.push((l, owner));
            }
        }
        // Files dragged in from another app are for the pane under the pointer only: the other one
        // does not get to see them. (A tool in its own window has that window's input.)
        let dragging = ctx.input(|i| !i.raw.hovered_files.is_empty() || !i.raw.dropped_files.is_empty());
        let drop_to = if dragging {
            // The pointer sends no events meanwhile: the hint has to follow it from pane to pane.
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
            drop_pane(kit::drag_pos(&ctx), area, lw, self.right_active)
        } else {
            None
        };
        let head_h = 30.0;
        let mut act: Option<&str> = None;
        // The other pane first, without key events, so shortcuts reach only the active pane.
        let panes = if self.right_active { [(main, lr, false), (right, rr, true)] } else { [(right, rr, true), (main, lr, false)] };
        for (k, (t, rect, is_right)) in panes.into_iter().enumerate() {
            let active = is_right == self.right_active;
            let head = egui::Rect::from_min_size(rect.min, egui::vec2(rect.width(), head_h));
            let body = egui::Rect::from_min_max(egui::pos2(rect.min.x, rect.min.y + head_h), rect.max);
            // Pane header: tool, which side has the keyboard, swap and close.
            ui.painter().rect_filled(head, 0.0, if active { p.panel } else { p.bg2 });
            ui.painter().hline(head.x_range(), head.bottom() - 0.5, egui::Stroke::new(1.0, p.border));
            if active {
                ui.painter().hline(head.x_range(), head.top() + 1.0, egui::Stroke::new(2.0, p.accent));
            }
            let mut hu = ui.new_child(egui::UiBuilder::new().max_rect(head.shrink2(egui::vec2(10.0, 0.0))).id_salt(("pane-head", is_right)).layout(egui::Layout::left_to_right(egui::Align::Center)));
            icons::show(&mut hu, t.icon(), 15.0, if active { p.accent } else { p.fg3 });
            // Buttons first, so a narrow pane cuts its title and hint instead of running under them.
            hu.with_layout(egui::Layout::right_to_left(egui::Align::Center), |hu| {
                hu.spacing_mut().item_spacing.x = 2.0;
                if kit::icon_btn(hu, &p, "x", crate::i18n::t("Đóng bên này")).clicked() {
                    act = Some(if is_right { "close-right" } else { "close-left" });
                }
                if kit::icon_btn(hu, &p, "swap", crate::i18n::t("Đổi chỗ hai bên")).clicked() {
                    act = Some("swap");
                }
                hu.add_space(6.0);
                hu.with_layout(egui::Layout::left_to_right(egui::Align::Center), |hu| {
                    hu.spacing_mut().item_spacing.x = 4.0;
                    let name = t.display();
                    // Measured in the regular face: a little room for the semibold one.
                    let room = (hu.available_width() - 6.0).max(20.0);
                    hu.label(RichText::new(kit::elide(hu, name, room, 12.5)).size(12.5).family(theme::semibold()).color(if active { p.fg } else { p.fg2 }));
                    let room = hu.available_width();
                    if !active && room > 60.0 {
                        let hint = crate::i18n::t("· bấm vào để dùng bàn phím ở đây");
                        hu.label(RichText::new(kit::elide(hu, hint, room, 11.5)).size(11.5).color(p.fg3)).on_hover_text(hint);
                    }
                });
            });
            let saved = if k == 0 { Some(ctx.input_mut(|i| std::mem::take(&mut i.events))) } else { None };
            let files = (dragging && drop_to != Some(is_right)).then(|| ctx.input_mut(|i| (std::mem::take(&mut i.raw.hovered_files), std::mem::take(&mut i.raw.dropped_files))));
            ui.painter().rect_filled(body, 0.0, fill(t));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(body).id_salt(("pane", t.label())).layout(egui::Layout::top_down(egui::Align::Min)));
            child.set_clip_rect(body);
            self.tool_ui(t, &mut child, frame, actions);
            if let Some(ev) = saved {
                ctx.input_mut(|i| i.events = ev);
            }
            if let Some(f) = files {
                ctx.input_mut(|i| (i.raw.hovered_files, i.raw.dropped_files) = f);
            }
        }
        // Splitter.
        let sr = egui::Rect::from_center_size(egui::pos2(area.min.x + lw, area.center().y), egui::vec2(7.0, area.height()));
        let resp = ui.interact(sr, egui::Id::NULL.with("split-handle"), egui::Sense::click_and_drag()).on_hover_text(crate::i18n::t("Kéo để đổi độ rộng · bấm đúp: chia đều"));
        let hot = resp.hovered() || resp.dragged();
        ui.painter().vline(sr.center().x, area.y_range(), egui::Stroke::new(if hot { 2.0 } else { 1.0 }, if hot { p.accent } else { p.border }));
        if hot {
            ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
        if let Some(pos) = resp.interact_pointer_pos().filter(|_| resp.dragged()) {
            self.settings.split_frac = split_width(area.width(), (pos.x - area.min.x) / area.width()) / area.width();
        }
        if resp.drag_stopped() {
            self.save_settings();
        }
        if resp.double_clicked() && (self.settings.split_frac - 0.5).abs() > 0.001 {
            self.settings.split_frac = 0.5;
            self.save_settings();
        }
        match act {
            Some("swap") => self.swap_split(),
            Some("close-right") => {
                self.right_active = false;
                self.close_split();
            }
            Some("close-left") => {
                self.right_active = true;
                self.close_split();
            }
            _ => {}
        }
    }

    /// Everything the command palette can find.
    fn palette_items(&mut self, ctx: &egui::Context) -> Vec<palette::Item> {
        use palette::Item;
        let t = crate::i18n::t;
        // Load what the palette searches, so it is complete on first use.
        self.code.get_or_insert_with(|| code::Code::new(ctx));
        self.git.get_or_insert_with(|| git::Git::new(ctx));
        self.database.get_or_insert_with(|| database::Database::new(ctx));
        self.api.get_or_insert_with(|| api::Api::new(ctx));
        // Every tool in sidebar order with its Ctrl+number (hidden ones last, with no key); a check
        // marks the tools on screen.
        let vis = self.settings.visible();
        let on_screen = [Some(self.settings.tool), self.split_tool()];
        let mut items: Vec<Item> = vis
            .iter()
            .chain(self.settings.hidden.iter())
            .enumerate()
            .map(|(i, tl)| {
                let key = if i < vis.len().min(10) { format!("Ctrl+{}", (i + 1) % 10) } else { String::new() };
                // Found by either name, whatever the language.
                let other = match tl { Tool::Calendar => "Lịch", Tool::Vietkey => "Gõ Việt Vietnamese", Tool::Toolbox => "Tiện ích tools utilities", _ => "" };
                Item::new(tl.icon(), if *tl == Tool::Arke && crate::i18n::english() { "Open Arke".to_string() } else { crate::i18n::tf(format!("Đi tới {}", tl.display())) }, if self.settings.hidden.contains(tl) { t("đang ẩn khỏi thanh bên") } else { "" }, key, format!("tool:{}", tl.label())).group("Công cụ").kw(format!("{} {other} {}", tl.label(), if *tl == Tool::Database { "db sql" } else { "" }).trim_end()).current(on_screen.contains(&Some(*tl)))
            })
            .collect();
        // Every page of the toolbox by name: "json" goes straight to the JSON page.
        for (id, icon, name, desc, kw) in toolbox::Toolbox::palette_pages() {
            items.push(Item::new(icon, name, desc, "", format!("util:{id}")).group("Tiện ích").kw(kw));
        }
        let cmd = |icon: &'static str, title: &str, key: &str, id: &str| Item::new(icon, title.to_string(), "", key.to_string(), id.to_string()).group("Lệnh");
        items.push(cmd("folder", t("Code: Mở thư mục…"), "", "code:open"));
        items.push(cmd("git", t("Git: Mở repository…"), "", "git:open"));
        items.push(cmd("terminal", t("Terminal: Tab mới"), "", "term:new"));
        // Gõ Việt: Vietnamese / English typing (its own hotkey works in every app).
        if vietkey::running() {
            let hot = if vietkey::config().hotkey == vietkey::Hotkey::CtrlShift { "Ctrl+Shift" } else { "Alt+Z" };
            items.push(cmd("vietkey", t("Gõ Việt: bật/tắt tiếng Việt"), hot, "vk:toggle").kw("Vietkey telex vni").switch(vietkey::is_on()));
        } else {
            items.push(cmd("vietkey", t("Gõ Việt: chạy bộ gõ"), "", "vk:start").kw("Vietkey telex vni"));
        }
        items.push(cmd("settings", t("Mở cài đặt"), "Ctrl+,", "app:settings").kw("settings preferences cài đặt"));
        for tab in SettingsTab::ALL {
            items.push(cmd("settings", &crate::i18n::tf(format!("Cài đặt: {}", tab.label())), "", &format!("set:tab:{}", tab.id())).kw("settings preferences cài đặt"));
        }
        items.push(cmd("keyboard", t("Xem phím tắt"), "F1", "app:shortcuts"));
        items.push(cmd("bell", t("Mở thông báo"), "Ctrl+Shift+N", "app:notes"));
        items.push(cmd("lock", t("Khoá DevSuite (Windows Hello)"), "Ctrl+Alt+L", "app:lock"));
        items.push(cmd("cloud", if self.settings.backup_dir.is_some() { t("Sao lưu cài đặt ngay") } else { t("Sao lưu cài đặt lên OneDrive") }, "", "app:backup"));
        for tl in self.settings.visible().into_iter().filter(|x| splittable(*x) && !self.popped(*x)) {
            items.push(Item::new("split", crate::i18n::tf(format!("Chia đôi: mở {} bên phải", tl.display())), "", "", format!("split:{}", tl.label())).group("Lệnh"));
        }
        if let Some(tl) = popout_target(self.active_tool()) {
            items.push(Item::new("external", t("Cửa sổ riêng: mở tool đang xem").to_string(), tl.display(), "Ctrl+Alt+P", "app:popout").group("Lệnh").kw("popout window cửa sổ current"));
        }
        let active = self.active_tool();
        // A hidden tool in its own window can come back too.
        let hidden_out = self.settings.hidden.iter().copied().filter(|x| self.popped(*x));
        for tl in self.settings.visible().into_iter().chain(hidden_out).filter(|x| splittable(*x)) {
            if self.popped(tl) {
                items.push(Item::new("external", crate::i18n::tf(format!("Cửa sổ riêng: đưa {} về cửa sổ chính", tl.display())), "", "", format!("popin:{}", tl.label())).group("Lệnh").kw("popout window cửa sổ"));
            } else {
                items.push(Item::new("external", crate::i18n::tf(format!("Cửa sổ riêng: mở {}", tl.display())), "", if tl == active { "Ctrl+Alt+P" } else { "" }, format!("popout:{}", tl.label())).group("Lệnh").kw("popout window cửa sổ"));
            }
        }
        if self.split_tool().is_some() {
            items.push(cmd("swap", t("Chia đôi: đổi chỗ hai bên"), "", "split:swap"));
            items.push(cmd("x", t("Chia đôi: đóng"), "Ctrl+\\", "split:close"));
        }
        if let Some(c) = &self.code {
            for d in c.recent_dirs() {
                let name = d.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| d.display().to_string());
                items.push(Item::new("folder", name, d.display().to_string(), "", format!("dir:{}", d.display())).group("Thư mục gần đây"));
            }
        }
        for f in palette::code_files() {
            let name = f.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| f.display().to_string());
            let dir = f.parent().map(|d| d.display().to_string()).unwrap_or_default();
            items.push(Item::new("file", name, dir, "", format!("file:{}", f.display())).group("Tệp đang mở trong Code"));
        }
        if let Some(g) = &self.git {
            for r in g.recent_repos() {
                let name = std::path::Path::new(&r).file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| r.clone());
                items.push(Item::new("git", name, r.clone(), "", format!("repo:{r}")).group("Repository gần đây"));
            }
        }
        if let Some(db) = &self.database {
            for (id, name, kind, group) in db.palette_conns() {
                let desc = if group.is_empty() { kind } else { format!("{kind} · {group}") };
                items.push(Item::new("database", name, desc, "", format!("db:{id}")).group("Kết nối DB"));
            }
        }
        if let Some(api) = &self.api {
            for (id, name, desc) in api.palette_requests() {
                items.push(Item::new("api", name, desc, "", format!("api:{id}")).group("API request"));
            }
        }
        for n in mermaid::Mermaid::template_names() {
            items.push(Item::new("mermaid", crate::i18n::tf(format!("Mermaid: {n}")), "", "", format!("mmd:{n}")).group("Mẫu Mermaid"));
        }
        let dark = self.palette.dark;
        items.push(Item::new(if dark { "sun" } else { "moon" }, if dark { t("Chuyển sang giao diện sáng") } else { t("Chuyển sang giao diện tối") }, "", "", "app:lightdark").group("Giao diện").kw("theme light dark sáng tối"));
        for (id, l) in [("compact", "Thanh bên: chỉ icon"), ("normal", "Thanh bên: icon + chữ"), ("wide", "Thanh bên: rộng")] {
            items.push(Item::new("settings", t(l), "", "", format!("side:{id}")).group("Giao diện").kw("sidebar").current(self.settings.sidebar == id));
        }
        for (id, l) in [("compact", "Mật độ: gọn"), ("normal", "Mật độ: vừa"), ("comfy", "Mật độ: thoáng")] {
            items.push(Item::new("settings", t(l), "", "", format!("density:{id}")).group("Giao diện").kw("density").current(self.settings.density == id));
        }
        for s in [90, 100, 110, 125] {
            items.push(Item::new("settings", crate::i18n::tf(format!("Cỡ chữ: {}%", s)), "", "", format!("scale:{s}")).group("Giao diện").kw("zoom text size font cỡ chữ").current((self.settings.ui_scale * 100.0).round() as i32 == s));
        }
        items.push(Item::new("eye", t("Bật/tắt tương phản cao"), "", "", "contrast").group("Giao diện").kw("contrast").switch(self.settings.contrast));
        items.push(Item::new("sun", t("Bật/tắt sáng/tối theo Windows"), "", "", "follow").group("Giao diện").kw("system theme").switch(self.settings.follow_system));
        items.push(Item::new("settings", if self.settings.lang == "en" { "Ngôn ngữ: Tiếng Việt" } else { "Language: English" }, "", "", "lang").group("Giao diện").kw("language ngôn ngữ english tiếng việt"));
        items.extend(palette::theme_items(&self.settings.preset));
        // Settings with no entry above (the rest of the settings menu).
        let set = |icon: &'static str, title: &str, id: &str| Item::new(icon, title.to_string(), "", "", id.to_string()).group("Cài đặt").kw("settings");
        items.push(set("palette", t("Tuỳ chỉnh giao diện…"), "set:themeeditor").kw("settings theme editor colors màu"));
        items.push(set("palette", t("Dùng màu nhấn của Windows"), "set:sysaccent").switch(self.settings.system_accent));
        items.push(set("palette", t("Dùng nền chung cho mọi tool"), "set:shared").switch(!self.settings.product_colors));
        if self.settings.bg.is_some() || self.settings.accent.is_some() {
            items.push(set("palette", t("Bỏ màu tuỳ chỉnh"), "set:nocolor"));
        }
        items.push(Item::new("settings", t("Khôi phục thứ tự mặc định"), t("Thanh bên"), "", "set:order").group("Cài đặt").kw("settings sidebar"));
        if secure::hello_state() == Some(true) {
            items.push(set("lock", t("Khoá khi mở DevSuite"), "set:lockstart").switch(self.settings.lock_on_start));
        }
        items.push(set("cloud", t("Tự sao lưu khi thoát (mỗi ngày một lần)"), "set:autobackup").switch(self.settings.backup_auto));
        items
    }

    fn run_palette(&mut self, ctx: &egui::Context, id: &str, actions: &mut Vec<Action>) {
        let find = |l: &str| Tool::ALL.into_iter().find(|t| t.label() == l);
        if let Some(t) = id.strip_prefix("tool:").and_then(find) {
            self.select(t);
        } else if let Some(t) = id.strip_prefix("split:").and_then(find) {
            self.open_split(t);
        } else if let Some(t) = id.strip_prefix("popout:").and_then(find) {
            self.pop_out(t);
        } else if let Some(t) = id.strip_prefix("popin:").and_then(find) {
            self.pop_in(t, true);
        } else if let Some(pg) = id.strip_prefix("util:") {
            self.toolbox.get_or_insert_with(toolbox::Toolbox::new).palette_open(pg);
            self.select(Tool::Toolbox);
        } else if let Some(tab) = id.strip_prefix("set:tab:").and_then(SettingsTab::by_id) {
            self.settings_tab = tab;
            self.open_settings = Some(false);
        } else if id == "split:swap" {
            self.swap_split();
        } else if id == "split:close" {
            self.close_split();
        } else if let Some(c) = id.strip_prefix("db:") {
            if let Some(db) = self.database.as_mut() {
                db.palette_open(ctx, c);
            }
            self.select(Tool::Database);
        } else if let Some(r) = id.strip_prefix("api:") {
            if let Some(a) = self.api.as_mut() {
                a.palette_open(r);
            }
            self.select(Tool::Api);
        } else if let Some(d) = id.strip_prefix("dir:") {
            actions.push(Action::OpenInCode(PathBuf::from(d)));
        } else if let Some(r) = id.strip_prefix("repo:") {
            actions.push(Action::OpenInGit(PathBuf::from(r)));
        } else if let Some(f) = id.strip_prefix("file:") {
            actions.push(Action::OpenInCode(PathBuf::from(f)));
        } else if let Some(n) = id.strip_prefix("mmd:") {
            self.mermaid.get_or_insert_with(mermaid::Mermaid::new).use_template(n);
            self.select(Tool::Mermaid);
        } else if let Some(preset) = id.strip_prefix("theme:").map(theme::by_id) {
            self.settings.preset = preset.id.into();
            self.settings.bg = None;
            if preset.id.starts_with(theme::CUSTOM_PREFIX) {
                self.settings.accent = None;
            }
            self.reapply(ctx);
            self.save_settings();
        } else if let Some(s) = id.strip_prefix("side:") {
            self.settings.sidebar = s.into();
            self.save_settings();
        } else if let Some(d) = id.strip_prefix("density:") {
            self.settings.density = d.into();
            self.reapply(ctx);
            self.save_settings();
        } else if let Some(s) = id.strip_prefix("scale:").and_then(|s| s.parse::<f32>().ok()) {
            self.settings.ui_scale = s / 100.0;
            self.reapply(ctx);
            self.save_settings();
        } else {
            match id {
                "contrast" => self.settings.contrast = !self.settings.contrast,
                "follow" => self.settings.follow_system = !self.settings.follow_system,
                "lang" => {
                    self.settings.lang = if self.settings.lang == "en" { "vi".into() } else { "en".into() };
                    crate::i18n::set_english(self.settings.lang == "en");
                }
                "app:shortcuts" => self.shortcuts = true,
                "app:settings" => self.open_settings = Some(false),
                "app:notes" => self.notes = true,
                "set:themeeditor" => self.theme_editor_open = true,
                "app:lock" => self.lock.lock(),
                "app:popout" => {
                    if let Some(t) = popout_target(self.active_tool()) {
                        self.pop_out(t);
                    }
                }
                "app:backup" => self.backup_now(ctx),
                "code:open" => {
                    if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                        actions.push(Action::OpenInCode(dir));
                    }
                }
                "git:open" => {
                    if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                        actions.push(Action::OpenInGit(dir));
                    }
                }
                "term:new" => actions.push(Action::OpenTerminal(dirs::home_dir().unwrap_or_default())),
                "vk:toggle" => vietkey::toggle(),
                // With another input method running, its tab says which one and what to do.
                "vk:start" => {
                    if vietkey::other_ime().is_some() {
                        self.select(Tool::Vietkey);
                    } else {
                        vietkey::start(ctx);
                    }
                }
                "app:lightdark" => {
                    // The last preset of the other kind picked here, else White / Dark; following
                    // Windows would undo the switch.
                    let dark = !self.palette.dark;
                    let last = self.palette_ui.recent.iter().filter_map(|r| r.strip_prefix("theme:")).map(theme::by_id).find(|p| p.dark == dark);
                    self.settings.preset = last.map_or(if dark { "dark" } else { "white" }, |p| p.id).into();
                    self.settings.bg = None;
                    self.settings.follow_system = false;
                }
                "set:sysaccent" => {
                    self.settings.system_accent = !self.settings.system_accent;
                    self.sys_accent = if self.settings.system_accent { shell::windows_accent() } else { None };
                }
                "set:shared" => {
                    self.settings.product_colors = !self.settings.product_colors;
                    theme::set_product_colors(self.settings.product_colors);
                }
                "set:nocolor" => {
                    self.settings.bg = None;
                    self.settings.accent = None;
                }
                "set:order" => {
                    self.settings.order = Tool::ALL.to_vec();
                    self.settings.hidden.clear();
                }
                "set:lockstart" => self.settings.lock_on_start = !self.settings.lock_on_start,
                "set:autobackup" => self.settings.backup_auto = !self.settings.backup_auto,
                _ => {}
            }
            if matches!(id, "contrast" | "follow" | "lang" | "app:lightdark" | "set:sysaccent" | "set:shared" | "set:nocolor") {
                self.reapply(ctx);
                self.save_settings();
            }
        }
        self.save_settings();
    }
}

impl eframe::App for App {
    /// Before every `ui`, and alone while the main window is minimised (eframe runs no egui pass
    /// then): timers and running work go on. Nothing may be drawn and no window shown here. What
    /// runs wakes it by itself: a worker when it is done, a timer at its next due time.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.check_close(ctx);
        if !hidden(ctx) {
            return;
        }
        self.tick_timers(ctx, true);
        self.poll_git(ctx);
        // Locked too: a script or a collection run goes on, it was started before the lock.
        self.background(ctx);
        // Locked, or nothing drawn yet: no more than that.
        if !self.pieces_shown {
            return;
        }
        if let Some(c) = self.calendar.as_mut() {
            c.tick(ctx);
        }
        // With no window but the main one, no piece is popped out and `popups` only polls (the
        // Toolbox's does nothing then). With one that is not minimised, `ui` runs and does it.
        if ctx.input(|i| i.raw.viewports.len()) <= 1 {
            let p = self.palette;
            if let Some(x) = self.database.as_mut() {
                x.popups(ctx, &p);
            }
            if let Some(x) = self.code.as_mut() {
                x.popups(ctx, &p);
            }
            if let Some(x) = self.terminal.as_mut() {
                x.popups(ctx, &p);
            }
            if let Some(x) = self.api.as_mut() {
                x.popups(ctx, &p);
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.win_w = ctx.content_rect().width();
        self.ppp = ctx.pixels_per_point();
        self.take_shot(&ctx);
        self.note_main_window(&ctx);
        // Ctrl+= / Ctrl+- / Ctrl+0 zoom the whole app (egui's own keys, where the tool on screen does
        // not use them): kept as the text size, which the next change of any setting undid before.
        if let Some(z) = zoomed(ctx.zoom_factor(), self.settings.ui_scale) {
            self.settings.ui_scale = z;
            ctx.set_zoom_factor(z);
            self.save_settings();
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::ALT, egui::Key::L)) {
            self.lock.lock();
        }
        let p = self.palette;
        // A git run of several commands goes on while another tool is shown, and under the lock.
        // The Git page polls again when it is drawn: a result is taken once, and nothing asks for
        // a frame unless a command or a draft waits.
        self.poll_git(&ctx);
        if self.lock.ui(ui, &p, self.settings.lock_idle) {
            // Native child windows would draw over the lock screen.
            if let Some(c) = self.calendar.as_mut() {
                c.hide();
            }
            self.arke.hide();
            self.popouts_hidden(&ctx);
            // Their windows close now (see `piece_popups`): `logic` leaves the pieces alone.
            self.pieces_shown = false;
            // Scripts and collection runs send their next step from here; it draws nothing.
            self.background(&ctx);
            self.tick_timers(&ctx, true);
            self.rang_note(&ctx, &p);
            self.close_ui(&ctx, &p, true);
            return;
        }
        if let Some(c) = self.calendar.as_mut() {
            c.tick(&ctx);
        }
        // Windows switched between light and dark.
        let sys = ctx.system_theme().map(|t| t == egui::Theme::Dark);
        if sys != self.sys_dark {
            self.sys_dark = sys;
            if self.settings.follow_system {
                self.reapply(&ctx);
            }
        }
        // Keys the page on screen uses itself stay with it (not with a tool in its own window).
        let kb_tool = self.active_tool();
        let here = !self.popped(kb_tool);
        let page = self.toolbox.as_ref().and_then(|t| t.page_id());
        let md_editor = ctx.memory(|m| m.focused()) == Some(egui::Id::NULL.with("tb-md-editor"));
        let keeps = |m: egui::Modifiers, k: egui::Key| here && tool_keeps(kb_tool, page, md_editor, m, k);
        // Ctrl+K command palette.
        if !self.welcome && (!keeps(egui::Modifiers::CTRL, egui::Key::K) || self.palette_ui.open) {
            self.palette_ui.toggle_key(&ctx);
        }
        // F1 / Ctrl+? shortcut sheet, Ctrl+Shift+N notifications.
        if !self.palette_ui.open && !self.welcome {
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F1) || i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, egui::Key::Questionmark) || i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, egui::Key::Slash)) {
                self.shortcuts = !self.shortcuts;
            }
            if !keeps(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, egui::Key::N) && ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, egui::Key::N)) {
                self.notes = !self.notes;
            }
            // Ctrl+, settings, as in most editors (opened by the sidebar).
            if ctx.input_mut(|i| !i.modifiers.alt && !i.modifiers.shift && i.consume_key(egui::Modifiers::CTRL, egui::Key::Comma)) {
                self.open_settings = Some(true);
            }
        }
        // The palette, the shortcut sheet and the first start's card sit over the tools, which draw first: the keys are
        // held back from the tools (and the shell's own shortcuts) until the overlay draws.
        let held: Option<Vec<egui::Event>> = (self.palette_ui.open || self.shortcuts || self.welcome).then(|| {
            ctx.input_mut(|i| {
                let (keys, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut i.events).into_iter().partition(palette::is_keyboard_event);
                i.events = rest;
                keys
            })
        });
        // Ctrl+1..9, Ctrl+0: the tools in sidebar order. The key is taken, so the tool on screen
        // does not act on it too.
        let vis = self.settings.visible();
        if let Some(t) = take_nav_key(&ctx, &vis, keeps) {
            self.select(t);
        }
        // Ctrl+\ split view (Code uses Ctrl+\ for its own editor split, when it has the keyboard).
        if self.active_tool() != Tool::Code && ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::Backslash)) {
            if self.split_tool().is_some() {
                self.close_split();
            } else {
                if let Some(o) = split_partner(self.settings.tool, self.settings.split_last, &self.settings.visible(), &self.settings.popouts) {
                    self.open_split(o);
                }
            }
        }
        // Ctrl+Alt+P: the current tool in its own window (before any tool reads the keys).
        // `ctx.input` here is the main window's own input: the key pressed in a popped-out window
        // (a whole tool or a piece) goes to that window's input and is consumed there ("back to
        // the main window"), so it never reaches this check.
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::ALT, egui::Key::P)) {
            if let Some(t) = popout_target(self.active_tool()) {
                self.pop_out(t);
            }
        }
        self.settings_notice(ui);
        self.sidebar(ui);
        let p = self.palette;
        let mut actions = Vec::new();
        egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg)).show(ui, |ui| self.content(ui, frame, &mut actions));
        if here && kb_tool == Tool::Terminal {
            eat_zoom_keys(&ctx);
        } else if here && kb_tool == Tool::Linux {
            // Ctrl+1…6 the page had no use for.
            if let Some(t) = take_nav_key(&ctx, &vis, |_, _| false) {
                self.select(t);
                ctx.request_repaint();
            }
        }
        self.popouts_ui(&ctx, frame, &mut actions);
        self.piece_popups(&ctx);
        kit::set_note_source(&ctx, self.settings.tool.label());
        if std::mem::take(&mut self.fade) {
            ctx.animate_value_with_time(egui::Id::NULL.with("tool-fade"), 0.85, 0.0);
        }
        let fade = ctx.animate_value_with_time(egui::Id::NULL.with("tool-fade"), 0.0, 0.18);
        if fade > 0.001 {
            let r = ui.ctx().content_rect();
            let r = egui::Rect::from_min_max(egui::pos2(r.min.x + self.side_w(), r.min.y), r.max);
            ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::NULL.with("fade"))).rect_filled(r, 0.0, p.bg.gamma_multiply(fade));
        }
        if let Some(keys) = held {
            ctx.input_mut(|i| i.events.extend(keys));
        }
        if self.palette_ui.open {
            let items = self.palette_items(&ctx);
            if let Some(id) = self.palette_ui.ui(&ctx, &p, &items) {
                self.run_palette(&ctx, &id, &mut actions);
            }
        }
        shell::shortcuts_ui(&ctx, &p, &mut self.shortcuts, &mut self.shortcuts_q);
        let side_w = self.side_w();
        if let Some(t) = shell::notes_ui(&ctx, &p, &mut self.notes, side_w) {
            self.select(t);
        }
        // Minimised while a tool's own window keeps the frames coming: nobody sees this one.
        self.tick_timers(&ctx, hidden(&ctx));
        kit::toasts_ui(&ctx, &p);
        if let Some(t) = theme::editor_window(&ctx, &mut self.theme_editor_open, &self.palette) {
            self.settings.preset = t.id.into();
            self.settings.bg = None;
            self.settings.accent = None;
            self.reapply(&ctx);
            self.save_settings();
        }
        self.welcome_ui(&ctx);
        self.due_note(&ctx);
        // Nothing is asked when it closes for a restore: the restore's own question says it.
        let losses = if self.backups.restoring() { self.losses() } else { vec![] };
        if self.backups.dialog(&ctx, &p, &losses) {
            self.restart = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        self.close_ui(&ctx, &p, false);
        if self.settings.tool == Tool::Arke {
            self.arke.cover(&ctx);
        }
        // The Gõ Việt tray menu asked for its settings. (Asking reads Gõ Việt's config.)
        if !self.welcome && vietkey::take_open_request() {
            self.select(Tool::Vietkey);
        }
        // A file link clicked in the terminal: (path, line, column).
        if let Some((path, line, col)) = ctx.data_mut(|d| d.remove_temp::<(PathBuf, usize, usize)>(egui::Id::NULL.with("open-in-code"))) {
            self.code.get_or_insert_with(|| code::Code::new(&ctx)).open_at(&ctx, &path, line, col);
            self.select(Tool::Code);
        }
        for a in actions {
            match a {
                Action::OpenTerminal(dir) => {
                    self.terminal.get_or_insert_with(terminal::Terminal::new).open_in(&ctx, &dir);
                    self.select(Tool::Terminal);
                }
                Action::OpenInGit(path) => {
                    self.git.get_or_insert_with(|| git::Git::new(&ctx)).open_folder(&ctx, &path.to_string_lossy());
                    self.select(Tool::Git);
                }
                Action::GitFile(path, blame) => {
                    if self.git.get_or_insert_with(|| git::Git::new(&ctx)).open_file(&ctx, &path, blame) {
                        self.select(Tool::Git);
                    }
                }
                Action::OpenInCode(path) => {
                    self.code.get_or_insert_with(|| code::Code::new(&ctx)).open_path(&ctx, &path);
                    self.select(Tool::Code);
                }
                Action::OpenInMermaid(path) => {
                    self.mermaid.get_or_insert_with(mermaid::Mermaid::new).open_file(path);
                    self.select(Tool::Mermaid);
                }
                Action::Ssh(title, args) => {
                    self.terminal.get_or_insert_with(terminal::Terminal::new).open_ssh(&ctx, title, args);
                    self.select(Tool::Terminal);
                }
                Action::OpenInArke(path) => {
                    let dir = if path.is_dir() { path } else { path.parent().map(|d| d.to_path_buf()).unwrap_or(path) };
                    self.arke.pending = Some(dir);
                    self.select(Tool::Arke);
                }
            }
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // The keyboard hook and the tray icon go with the app.
        vietkey::stop();
        // Give Arke's window back before this window goes away.
        devsuite_server::arke_dock::shutdown();
        self.save_settings();
        if let Some(m) = &self.mermaid {
            m.on_exit();
        }
        if let Some(c) = &self.code {
            c.on_exit();
        }
        // Unsaved query tabs, even if eframe never drops the app.
        if let Some(d) = self.database.as_mut() {
            d.flush_buffers();
        }
        self.flush_tools();
        if self.settings.backup_auto && std::env::var_os("DEVSUITE_NATIVE_SHOT").is_none() {
            if let Some(root) = secure::backup_root().filter(|r| !secure::recent(r, 20)) {
                let _ = secure::make(&root);
            }
        }
        if self.restart {
            // Started by `main` once `run_native` has returned, i.e. after the App (and every
            // tool's Drop-time save) is gone: the new copy restores files nothing here still writes.
            RELAUNCH.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }
}

/// Set on exit when a staged restore needs a fresh start; read by `main` after the window closed.
static RELAUNCH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn save_bmp(path: &std::path::Path, img: &egui::ColorImage) -> std::io::Result<()> {
    let (w, h) = (img.resolution()[0] as u32, img.resolution()[1] as u32);
    let row = w * 4;
    let mut out = Vec::with_capacity(54 + (row * h) as usize);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(54u32 + row * h).to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&(-(h as i32)).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&[0; 24]);
    for c in img.pixels() {
        out.extend_from_slice(&[c.b(), c.g(), c.r(), 255]);
    }
    std::fs::write(path, out)
}

/// The text size to keep when the zoom on screen is no longer the saved one, within the sizes the
/// settings allow.
fn zoomed(now: f32, saved: f32) -> Option<f32> {
    let saved = saved.clamp(0.75, 1.5);
    let z = ((now * 100.0).round() / 100.0).clamp(0.75, 1.5);
    ((now - saved).abs() > 0.005).then_some(z)
}

fn main() -> eframe::Result {
    // One DevSuite at a time (two would install two keyboard hooks): a second start brings the
    // first window forward and ends. Screenshot runs are left alone.
    if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_none() && !shell::single_instance() {
        return Ok(());
    }
    let shot = std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some();
    if shot {
        // A screenshot run skips the lock, so it must never become a usable window: it takes no
        // input, never takes focus, and ends by itself whatever happens.
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(SHOT_MAX_SECS));
            std::process::exit(3);
        });
    }
    // Test switch DEVSUITE_NATIVE_SHOT_SIZE=<width>x<height>: the window size of a screenshot run.
    let size = std::env::var("DEVSUITE_NATIVE_SHOT_SIZE").ok().filter(|_| shot).and_then(|v| v.split_once('x').and_then(|(w, h)| Some([w.parse::<f32>().ok()?, h.parse::<f32>().ok()?]))).unwrap_or([1400.0, 900.0]);
    let mut viewport = egui::ViewportBuilder::default().with_title("DevSuite").with_inner_size(size).with_min_inner_size([900.0, 560.0])
        .with_position(if shot { egui::pos2(-4000.0, 100.0) } else { egui::pos2(80.0, 40.0) });
    if shot {
        viewport = viewport.with_mouse_passthrough(true).with_active(false).with_taskbar(false);
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    let r = eframe::run_native("DevSuite", options, Box::new(|cc| Ok(Box::new(App::new(cc)))));
    // The App has been dropped by now. Never from a screenshot run (it cannot stage a restore).
    if RELAUNCH.load(std::sync::atomic::Ordering::SeqCst) && !shot {
        // The new copy must not find this one still running.
        shell::release_single_instance();
        secure::relaunch();
    }
    r
}

/// The longest a screenshot run may live.
const SHOT_MAX_SECS: u64 = 60;

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()), l(a.a(), b.a()))
}

/// A button at the foot of the sidebar: a 20 px icon, the size of the tool icons above it.
fn rail_btn(ui: &mut egui::Ui, p: &theme::Palette, icon: &str, tip: &str, width: f32, on: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 34.0), egui::Sense::click());
    let (h, d) = kit::anim(ui, &resp);
    if on {
        ui.painter().rect_filled(rect, 8.0, kit::accent_bg(p));
    } else if h > 0.0 {
        ui.painter().rect_filled(rect, 8.0, p.bg3.gamma_multiply(h));
    }
    let fg = if on { p.accent } else { lerp_color(p.fg3, p.fg, h) };
    icons::paint(ui, egui::Rect::from_center_size(rect.center() + egui::vec2(0.0, d), egui::vec2(RAIL_ICON, RAIL_ICON)), icon, RAIL_ICON, fg);
    kit::focus_ring(ui, p, &resp, rect, 8.0);
    resp.on_hover_text(tip)
}

const RAIL_ICON: f32 = 20.0;

/// A small heading in the settings popup.
/// What the daily message says; None when nothing is due.
fn due_text((today, overdue): (usize, usize), dates: &[(i64, String)]) -> Option<String> {
    let mut v = vec![];
    if today > 0 {
        v.push(crate::i18n::tf(format!("{today} việc hạn hôm nay")));
    }
    if overdue > 0 {
        v.push(crate::i18n::tf(format!("{overdue} việc quá hạn")));
    }
    for (days, name) in dates.iter().take(3) {
        v.push(match days {
            0 => crate::i18n::tf(format!("{name}: hôm nay")),
            1 => crate::i18n::tf(format!("{name}: ngày mai")),
            n => crate::i18n::tf(format!("{name}: còn {n} ngày")),
        });
    }
    (!v.is_empty()).then(|| v.join(" · "))
}

fn settings_head(ui: &mut egui::Ui, p: &theme::Palette, text: &str) {
    ui.add_space(2.0);
    ui.label(RichText::new(text).size(11.5).family(theme::semibold()).color(p.fg3));
}

/// A theme in the settings: its colours beside its name, outlined when it is the one in use.
fn theme_card(ui: &mut egui::Ui, p: &theme::Palette, t: &theme::Palette, on: bool, width: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 36.0), egui::Sense::click());
    let (h, _) = kit::anim(ui, &resp);
    let fill = if on { kit::accent_bg(p) } else { kit::mix(p.bg, p.bg3, h) };
    ui.painter().rect(rect, 7.0, fill, egui::Stroke::new(1.0, if on { p.accent } else { p.border }), egui::StrokeKind::Inside);
    // The theme in small: its background and side bar, and its accent.
    let sw = egui::Rect::from_min_size(egui::pos2(rect.left() + 8.0, rect.center().y - 10.0), egui::vec2(28.0, 20.0));
    ui.painter().rect_filled(sw, 4.0, t.bg);
    ui.painter().rect_filled(egui::Rect::from_min_size(sw.min, egui::vec2(9.0, sw.height())), egui::CornerRadius { nw: 4, sw: 4, ne: 0, se: 0 }, t.bg3);
    ui.painter().circle_filled(egui::pos2(sw.left() + 18.5, sw.center().y), 4.0, t.accent);
    ui.painter().rect_stroke(sw, 4.0, egui::Stroke::new(1.0, theme::border2(p)), egui::StrokeKind::Inside);
    if on {
        icons::paint(ui, egui::Rect::from_center_size(egui::pos2(rect.right() - 14.0, rect.center().y), egui::vec2(14.0, 14.0)), "check", 14.0, p.accent);
    }
    let name = theme_name(t);
    let shown = kit::elide(ui, &name, rect.width() - 44.0 - 24.0, 13.0);
    ui.painter().text(egui::pos2(rect.left() + 44.0, rect.center().y), egui::Align2::LEFT_CENTER, &shown, egui::FontId::proportional(13.0), p.fg);
    kit::focus_ring(ui, p, &resp, rect, 7.0);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
    if shown != name { resp.on_hover_text(name) } else { resp }
}

/// A colour of the settings: swatch, name, hex code and an arrow; a click opens its picker below.
fn color_row(ui: &mut egui::Ui, p: &theme::Palette, c: [u8; 3], label: &str, open: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 32.0), egui::Sense::click());
    let enabled = ui.is_enabled();
    let (h, _) = if enabled { kit::anim(ui, &resp) } else { (0.0, 0.0) };
    let h = if open { 1.0 } else { h };
    if h > 0.0 {
        ui.painter().rect_filled(rect, 6.0, p.bg3.gamma_multiply(h));
    }
    let y = rect.center().y;
    let sw = egui::Rect::from_min_size(egui::pos2(rect.left() + 8.0, y - 10.0), egui::vec2(28.0, 20.0));
    ui.painter().rect(sw, 4.0, Color32::from_rgb(c[0], c[1], c[2]), egui::Stroke::new(1.0, theme::border2(p)), egui::StrokeKind::Inside);
    ui.painter().text(egui::pos2(rect.left() + 44.0, y), egui::Align2::LEFT_CENTER, label, egui::FontId::proportional(13.0), p.fg);
    ui.painter().text(egui::pos2(rect.right() - 30.0, y), egui::Align2::RIGHT_CENTER, theme::to_hex(Color32::from_rgb(c[0], c[1], c[2])), egui::FontId::monospace(12.0), p.fg2);
    icons::paint(ui, egui::Rect::from_center_size(egui::pos2(rect.right() - 14.0, y), egui::vec2(14.0, 14.0)), if open { "chevron-up" } else { "chevron-down" }, 14.0, p.fg2);
    kit::focus_ring(ui, p, &resp, rect, 6.0);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    resp
}

/// The font size and text of a rail label under its icon: 10.5 px, smaller (down to 9 px) when
/// that is what it takes to fit `room`, else cut with "…" at 9 px. `measure(text, size)` gives a
/// width.
fn fit_label(label: &str, room: f32, measure: impl Fn(&str, f32) -> f32) -> (f32, String) {
    for size in [10.5f32, 10.0, 9.5, 9.0] {
        if measure(label, size) <= room {
            return (size, label.to_string());
        }
    }
    (9.0, kit::elide_with(label, room, |t| measure(t, 9.0)))
}

/// `fit_label`, with `short` in place of a name that would be cut.
fn rail_label(label: &str, short: &str, room: f32, measure: impl Fn(&str, f32) -> f32) -> (f32, String) {
    let full = fit_label(label, room, &measure);
    if full.1 == label { full } else { fit_label(short, room, &measure) }
}

#[cfg(test)]
mod shell_tests {
    use super::*;

    #[test]
    fn a_rail_label_that_does_not_fit_uses_the_short_name() {
        let measure = |t: &str, s: f32| t.chars().count() as f32 * s * 0.52;
        assert_eq!(rail_label("Vietnamese typing", "Vietkey", 52.0, measure), (10.5, "Vietkey".to_string()));
        assert_eq!(rail_label("Calendar", "Calendar", 52.0, measure), (10.5, "Calendar".to_string()));
    }

    #[test]
    fn ctrl_alt_p_pops_out_only_tools_that_can_leave_the_window() {
        assert_eq!(popout_target(Tool::Code), Some(Tool::Code));
        assert_eq!(popout_target(Tool::Database), Some(Tool::Database));
        assert_eq!(popout_target(Tool::Arke), None);
        assert_eq!(popout_target(Tool::Calendar), None);
        for t in Tool::ALL {
            assert_eq!(popout_target(t).is_some(), splittable(t));
        }
    }

    #[test]
    fn arke_view_reads_the_dock_state() {
        assert_eq!(arke_view(false, ARKE_DOCKED, false, ""), ArkeView::Missing);
        assert_eq!(arke_view(true, ARKE_STARTING, false, ""), ArkeView::Starting);
        assert_eq!(arke_view(true, ARKE_DOCKED, true, ""), ArkeView::Docked);
        assert_eq!(arke_view(true, ARKE_IDLE, true, ""), ArkeView::PoppedOut);
        assert_eq!(arke_view(true, ARKE_IDLE, false, ""), ArkeView::NotRunning { closed: false, detail: None });
        assert_eq!(arke_view(true, ARKE_CLOSED, false, ""), ArkeView::NotRunning { closed: true, detail: None });
        // "No window to dock into yet" is not an error the user can act on.
        assert_eq!(arke_view(true, ARKE_FAILED, false, "DevSuite window not found"), ArkeView::NotRunning { closed: false, detail: None });
        assert_eq!(arke_view(true, ARKE_FAILED, false, "Could not start Arke: denied"), ArkeView::NotRunning { closed: false, detail: Some("Could not start Arke: denied".into()) });
    }

    #[test]
    fn a_folder_for_arke_survives_a_hide_right_after_it() {
        let req = |action: &str, path: Option<&str>, x: f64| devsuite_server::arke_dock::DockReq { action: action.into(), path: path.map(Into::into), x, y: 0.0, w: 10.0, h: 10.0 };
        let run = |list: Vec<devsuite_server::arke_dock::DockReq>| {
            let mut q = vec![];
            for r in list {
                queue_dock(&mut q, r);
            }
            q.into_iter().map(|r| (r.action, r.path, r.x)).collect::<Vec<_>>()
        };
        let got = |a: &str, p: Option<&str>, x: f64| (a.to_string(), p.map(String::from), x);
        assert_eq!(run(vec![req("show", Some("a"), 1.0), req("hide", None, 0.0)]), [got("show", Some("a"), 1.0), got("hide", None, 0.0)]);
        // Shown again before the thread got to it: one show, at the new place.
        assert_eq!(run(vec![req("show", Some("a"), 1.0), req("hide", None, 0.0), req("bounds", None, 2.0)]), [got("show", Some("a"), 2.0)]);
        assert_eq!(run(vec![req("show", Some("a"), 1.0), req("show", Some("b"), 1.0)]), [got("show", Some("b"), 1.0)]);
        // Undock and dock again: both happen.
        assert_eq!(run(vec![req("release", None, 0.0), req("show", None, 1.0)]), [got("release", None, 0.0), got("show", None, 1.0)]);
        assert_eq!(run(vec![req("bounds", None, 1.0), req("bounds", None, 2.0)]), [got("bounds", None, 2.0)]);
        assert_eq!(run(vec![req("show", None, 1.0), req("bounds", None, 2.0)]), [got("show", None, 2.0)]);
        assert_eq!(run(vec![req("show", None, 1.0), req("hide", None, 0.0)]), [got("hide", None, 0.0)]);
    }

    #[test]
    fn opening_a_tool_on_the_right_keeps_another_on_the_left() {
        let others = [Tool::Arke, Tool::Code, Tool::Git, Tool::Api];
        // The left tool stays.
        assert_eq!(split_left(Tool::Code, None, Tool::Git, &others), Some(Tool::Code));
        assert_eq!(split_left(Tool::Code, Some(Tool::Api), Tool::Git, &others), Some(Tool::Code));
        // The left tool itself goes right: the right one comes left (swap), else the first other.
        assert_eq!(split_left(Tool::Git, Some(Tool::Api), Tool::Git, &others), Some(Tool::Api));
        assert_eq!(split_left(Tool::Code, None, Tool::Code, &others), Some(Tool::Git));
        // Arke cannot share the window: the saved right tool, else the first that can.
        assert_eq!(split_left(Tool::Arke, Some(Tool::Api), Tool::Git, &others), Some(Tool::Api));
        assert_eq!(split_left(Tool::Arke, None, Tool::Git, &others), Some(Tool::Code));
        assert_eq!(split_left(Tool::Arke, Some(Tool::Git), Tool::Git, &others), Some(Tool::Code));
        // Nothing else can share.
        assert_eq!(split_left(Tool::Git, None, Tool::Git, &[Tool::Git, Tool::Calendar]), None);
    }

    #[test]
    fn wide_sidebar_narrows_in_a_narrow_window() {
        assert_eq!(sidebar_mode("wide", 1400.0), "wide");
        assert_eq!(sidebar_mode("wide", WIDE_SIDEBAR_MIN), "wide");
        assert_eq!(sidebar_mode("wide", 720.0), "normal");
        assert_eq!(sidebar_mode("compact", 720.0), "compact");
        assert_eq!(sidebar_mode("normal", 2000.0), "normal");
        assert_eq!(sidebar_mode("something else", 2000.0), "normal");
        assert_eq!(sidebar_mode("wide", f32::INFINITY), "wide");
    }

    #[test]
    fn a_short_sidebar_shows_whole_tools_only() {
        // 12 tools of 48 px, 2 px apart: 598 px.
        assert_eq!(nav_fit(12, 598.0, 48.0), (12, false));
        assert_eq!(nav_fit(12, 597.0, 48.0), (11, true));
        // 390 px (a 900x600 window): 368 px beside the arrows row, 7 tools take 348.
        assert_eq!(nav_fit(12, 390.0, 48.0), (7, true));
        assert_eq!(nav_fit(12, -20.0, 48.0), (1, true));
        assert_eq!(nav_fit(1, 0.0, 48.0), (1, false));
        assert_eq!(nav_fit(0, 100.0, 48.0), (0, false));
        // Scrolled only as far as needed.
        assert_eq!(nav_reveal(0, 7, 3), 0);
        assert_eq!(nav_reveal(0, 7, 9), 3);
        assert_eq!(nav_reveal(5, 7, 2), 2);
        assert_eq!(nav_reveal(5, 7, 5), 5);
        // The wheel moves by whole tools and keeps the rest.
        assert_eq!(nav_wheel(0.0, -40.0, 32.0), (1, 8.0));
        assert_eq!(nav_wheel(8.0, 8.0, 32.0), (0, 0.0));
        assert_eq!(nav_wheel(0.0, 70.0, 32.0), (-2, -6.0));
    }

    #[test]
    fn split_panes_keep_a_usable_width() {
        assert_eq!(split_width(1400.0, 0.5), 700.0);
        assert_eq!(split_width(1400.0, 0.1), 320.0);
        assert_eq!(split_width(2000.0, 0.0), 400.0);
        assert_eq!(split_width(836.0, 0.8), 516.0);
        assert_eq!(split_width(600.0, 0.2), 300.0);
        assert_eq!(split_width(0.0, 0.5), 0.0);
    }

    #[test]
    fn modifier_clicks_on_the_sidebar() {
        assert_eq!(nav_click(Tool::Code, false, false, false), NavClick::Show);
        assert_eq!(nav_click(Tool::Code, false, true, false), NavClick::Split);
        assert_eq!(nav_click(Tool::Code, false, false, true), NavClick::PopOut);
        assert_eq!(nav_click(Tool::Code, false, true, true), NavClick::Split);
        // Already in its own window, or unable to share the window: just shown.
        assert_eq!(nav_click(Tool::Code, true, true, false), NavClick::Show);
        assert_eq!(nav_click(Tool::Arke, false, true, false), NavClick::Show);
        assert_eq!(nav_click(Tool::Calendar, false, false, true), NavClick::Show);
    }

    #[test]
    fn dragging_a_sidebar_entry_moves_it_to_the_drop_line() {
        let l = [Tool::Code, Tool::Git, Tool::Api, Tool::Linux];
        assert_eq!(reorder(&l, Tool::Linux, 0), vec![Tool::Linux, Tool::Code, Tool::Git, Tool::Api]);
        assert_eq!(reorder(&l, Tool::Code, 4), vec![Tool::Git, Tool::Api, Tool::Linux, Tool::Code]);
        assert_eq!(reorder(&l, Tool::Code, 2), vec![Tool::Git, Tool::Code, Tool::Api, Tool::Linux]);
        // Dropped on its own place: nothing moves.
        assert_eq!(reorder(&l, Tool::Git, 1), l.to_vec());
        assert_eq!(reorder(&l, Tool::Git, 2), l.to_vec());
        // Out of range, or a tool not in the list.
        assert_eq!(reorder(&l, Tool::Code, 99), vec![Tool::Git, Tool::Api, Tool::Linux, Tool::Code]);
        assert_eq!(reorder(&l, Tool::Arke, 1), l.to_vec());
    }

    #[test]
    fn ctrl_digits_pick_tools_but_not_altgr() {
        use egui::{Key, Modifiers};
        assert_eq!(nav_key(Modifiers::CTRL, Key::Num1), Some(0));
        assert_eq!(nav_key(Modifiers::CTRL, Key::Num9), Some(8));
        assert_eq!(nav_key(Modifiers::CTRL, Key::Num0), Some(9));
        assert_eq!(nav_key(Modifiers::NONE, Key::Num1), None);
        assert_eq!(nav_key(Modifiers::CTRL | Modifiers::SHIFT, Key::Num1), None);
        // AltGr+2 types @ on many layouts.
        assert_eq!(nav_key(Modifiers::CTRL | Modifiers::ALT, Key::Num2), None);
        assert_eq!(nav_key(Modifiers::CTRL, Key::A), None);
    }

    #[test]
    fn a_page_keeps_the_keys_it_shows() {
        use egui::{Key, Modifiers};
        let (c, cs) = (Modifiers::CTRL, Modifiers::CTRL | Modifiers::SHIFT);
        let keeps = |t, page, md, m, k| tool_keeps(t, page, md, m, k);
        assert!(keeps(Tool::Linux, None, false, c, Key::Num1) && keeps(Tool::Linux, None, false, c, Key::Num6));
        assert!(!keeps(Tool::Linux, None, false, c, Key::Num7));
        assert!(keeps(Tool::Terminal, None, false, c, Key::Num0) && keeps(Tool::Terminal, None, false, c, Key::K));
        assert!(!keeps(Tool::Terminal, None, false, c, Key::Num1));
        assert!(keeps(Tool::OneDrive, None, false, cs, Key::N) && !keeps(Tool::OneDrive, None, false, c, Key::N));
        assert!(!keeps(Tool::Git, None, false, cs, Key::N));
        assert!(keeps(Tool::Toolbox, Some("units"), false, c, Key::K));
        // Markdown: only while its editor has the keyboard, else the palette.
        assert!(keeps(Tool::Toolbox, Some("markdown"), true, c, Key::K) && !keeps(Tool::Toolbox, Some("markdown"), false, c, Key::K));
        assert!(!keeps(Tool::Toolbox, Some("json"), true, c, Key::K) && !keeps(Tool::Toolbox, None, false, c, Key::K));
        assert!(!keeps(Tool::Code, Some("units"), true, c, Key::K));
        // AltGr types characters.
        assert!(!keeps(Tool::Linux, None, false, c | Modifiers::ALT, Key::Num2));
    }

    #[test]
    fn the_page_ids_the_shell_names_exist() {
        for id in ["units", "markdown"] {
            assert!(toolbox::Page::ALL.iter().any(|p| p.id() == id), "{id}");
        }
    }

    #[test]
    fn dropped_files_go_to_the_pane_under_the_pointer() {
        let area = egui::Rect::from_min_size(egui::pos2(64.0, 0.0), egui::vec2(800.0, 600.0));
        let at = |x: f32| drop_pane(Some(egui::pos2(x, 300.0)), area, 400.0, true);
        assert_eq!((at(100.0), at(463.0), at(465.0), at(800.0)), (Some(false), Some(false), Some(true), Some(true)));
        // On the sidebar: nobody's.
        assert_eq!(at(10.0), None);
        assert_eq!((drop_pane(None, area, 400.0, true), drop_pane(None, area, 400.0, false)), (Some(true), Some(false)));
    }

    #[test]
    fn the_daily_message_names_only_what_is_due() {
        assert_eq!(due_text((0, 0), &[]), None);
        assert_eq!(due_text((3, 0), &[]).as_deref(), Some("3 việc hạn hôm nay"));
        let dates = [(0, "A".to_string()), (1, "B".to_string()), (3, "C".to_string()), (3, "D".to_string())];
        assert_eq!(due_text((0, 1), &dates).as_deref(), Some("1 việc quá hạn · A: hôm nay · B: ngày mai · C: còn 3 ngày"));
        // On for settings from before it.
        assert!(serde_json::from_str::<Settings>("{}").unwrap().due_note);
    }

    #[test]
    fn the_first_start_is_one_without_any_settings() {
        let dir = std::env::temp_dir().join(format!("devsuite-first-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(first_start(&dir));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("other.txt"), "x").unwrap();
        assert!(first_start(&dir));
        // Broken or not, or another tool's: somebody was here.
        std::fs::write(dir.join("native-git.json"), "{").unwrap();
        assert!(!first_start(&dir));
        let _ = std::fs::remove_dir_all(&dir);
        // A file of an older build never asks.
        assert!(!serde_json::from_str::<Settings>(r#"{"preset":"dark"}"#).unwrap().welcome_due);
    }

    #[test]
    fn the_first_answer_goes_into_the_vietkey_file() {
        assert_eq!(vietkey_choice(None, true), Ok(None));
        let off = vietkey_choice(None, false).unwrap().unwrap();
        assert_eq!(serde_json::from_str::<serde_json::Value>(&off).unwrap(), serde_json::json!({ "autostart": false }));
        // Its other settings stay.
        let on = vietkey_choice(Some("\u{feff}{\"autostart\":false,\"beep\":true}"), true).unwrap().unwrap();
        assert_eq!(serde_json::from_str::<serde_json::Value>(&on).unwrap(), serde_json::json!({ "autostart": true, "beep": true }));
        assert_eq!(vietkey_choice(Some(&off), false), Ok(None));
        assert!(vietkey_choice(Some("{ broken"), false).is_err() && vietkey_choice(Some("[]"), true).is_err());
    }

    #[test]
    fn closing_asks_only_when_something_is_lost() {
        assert!(close_needs_ask(2, false, false, false, false));
        assert!(!close_needs_ask(0, false, false, false, false));
        // Answered, restarting after a restore, a screenshot run, Windows shutting down.
        assert!(!close_needs_ask(2, true, false, false, false));
        assert!(!close_needs_ask(2, false, true, false, false));
        assert!(!close_needs_ask(2, false, false, true, false));
        assert!(!close_needs_ask(2, false, false, false, true));
    }

    #[test]
    fn the_settings_popup_fits_every_window() {
        assert_eq!(settings_height(900.0), SETTINGS_H);
        // 600 less 8 above and below, 24 of padding and 2 of border.
        assert_eq!(settings_height(600.0), 540.0);
        assert_eq!(settings_height(560.0), 518.0);
        assert_eq!(settings_height(100.0), 160.0);
        for t in SettingsTab::ALL {
            assert_eq!(SettingsTab::by_id(t.id()), Some(t));
        }
        assert_eq!(SettingsTab::by_id("color"), None);
    }

    #[test]
    fn split_view_comes_back_with_the_same_pair() {
        let vis = [Tool::Database, Tool::Code, Tool::Git];
        assert_eq!(split_partner(Tool::Code, Some(Tool::Git), &vis, &[]), Some(Tool::Git));
        // Nothing remembered, the tool itself, in its own window, or unable to share: the first.
        assert_eq!(split_partner(Tool::Code, None, &vis, &[]), Some(Tool::Database));
        assert_eq!(split_partner(Tool::Code, Some(Tool::Code), &vis, &[]), Some(Tool::Database));
        assert_eq!(split_partner(Tool::Code, Some(Tool::Git), &vis, &[Tool::Git]), Some(Tool::Database));
        assert_eq!(split_partner(Tool::Code, Some(Tool::Calendar), &vis, &[Tool::Database]), Some(Tool::Git));
        assert_eq!(split_partner(Tool::Code, None, &[Tool::Code, Tool::Arke], &[]), None);
    }

    #[test]
    fn the_foot_shows_optional_buttons_last() {
        assert_eq!(foot_buttons(false, false), [Foot::Settings, Foot::Bell, Foot::Keys, Foot::PopOut]);
        assert_eq!(foot_buttons(true, true)[4..], [Foot::Viet, Foot::Split]);
        assert_eq!(foot_buttons(false, true).last(), Some(&Foot::Split));
    }

    #[test]
    fn foot_buttons_pair_up_only_when_tools_do_not_fit() {
        // 12 tools take 598 points, four stacked buttons 150.
        assert!(!foot_paired(12, 748.0, 48.0, 4));
        assert!(foot_paired(12, 747.0, 48.0, 4));
        assert!(!foot_paired(6, 540.0, 48.0, 4));
    }

    #[test]
    fn a_keyboard_zoom_is_kept_as_the_text_size() {
        assert_eq!(zoomed(1.0, 1.0), None);
        assert_eq!(zoomed(1.1, 1.0), Some(1.1));
        assert_eq!(zoomed(1.25, 1.25), None);
        // Past the limits of the settings.
        assert_eq!(zoomed(3.0, 1.5), Some(1.5));
        assert_eq!(zoomed(0.75, 0.2), None);
    }

    #[test]
    fn rail_labels_shrink_then_cut() {
        // About 5.4 px per char at 10.5 px, in proportion below.
        let measure = |t: &str, s: f32| t.chars().count() as f32 * s * 0.52;
        assert_eq!(fit_label("Code", 52.0, measure), (10.5, "Code".to_string()));
        // "Vietnamese": 54.6 px at 10.5, 52.0 at 10.0.
        assert_eq!(fit_label("Vietnamese", 52.0, measure), (10.0, "Vietnamese".to_string()));
        let (size, text) = fit_label("A very long tool name", 52.0, measure);
        assert_eq!(size, 9.0);
        assert!(text.ends_with('…') && measure(&text, 9.0) <= 52.0);
    }
}


/// Whether a window whose top-left corner is at (x, y) points, w points wide, keeps its title bar
/// on a monitor as they are now, so it can still be grabbed. `ppp` is the main window's: a new
/// window turns points into pixels with the scale of the monitor Windows makes it on, most often
/// the same one, not with that of the monitor it was last on.
fn on_screen(x: f32, y: f32, w: f32, ppp: f32) -> bool {
    let ppp = if ppp > 0.0 { ppp } else { 1.0 };
    let m: Vec<[f32; 4]> = monitors().into_iter().map(|d| d.map(|v| v as f32 / ppp)).collect();
    m.is_empty() || on_desktop(x, y, w, &m)
}

/// At least 120 points of the title bar on the monitors [left, top, right, bottom], over its whole
/// height (4 points above the top edge are fine). Each monitor counts, not the rectangle around
/// them all: beside a smaller monitor that has corners no monitor shows.
fn on_desktop(x: f32, y: f32, w: f32, monitors: &[[f32; 4]]) -> bool {
    let shown = |at: f32| monitors.iter().filter(|[_, t, _, b]| at >= *t && at <= *b).map(|[l, _, r, _]| ((x + w).min(*r) - x.max(*l)).max(0.0)).sum::<f32>();
    [y + 4.0, y + 40.0].into_iter().all(|at| shown(at) >= 120.0f32.min(w))
}

/// Where to put the main window back: its last place, no larger than the desktop; None when its
/// title bar would be on no monitor as they are now (one unplugged or moved).
fn main_place(r: [i32; 4], monitors: &[[i32; 4]]) -> Option<[i32; 4]> {
    let [x, y, w, h] = r;
    if w < 200 || h < 150 {
        return None;
    }
    let Some(d) = monitors.iter().copied().reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]) else { return Some(r) };
    let (w, h) = (w.min(d[2].saturating_sub(d[0])), h.min(d[3].saturating_sub(d[1])));
    let m: Vec<[f32; 4]> = monitors.iter().map(|m| m.map(|v| v as f32)).collect();
    on_desktop(x as f32, y as f32, w as f32, &m).then_some([x, y, w, h])
}

/// Moves this thread's main window (physical pixels, outer frame) without showing or focusing it.
#[cfg(windows)]
fn move_main_window(r: [i32; 4]) {
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{EnumThreadWindows, GetWindowTextW, SetWindowPos, SWP_NOACTIVATE, SWP_NOZORDER};
    unsafe extern "system" fn each(hwnd: HWND, lp: LPARAM) -> windows_core::BOOL {
        let mut buf = [0u16; 16];
        let n = unsafe { GetWindowTextW(hwnd, &mut buf) }.max(0) as usize;
        if String::from_utf16_lossy(&buf[..n]) != "DevSuite" {
            return true.into();
        }
        unsafe { *(lp.0 as *mut isize) = hwnd.0 as isize };
        false.into()
    }
    let mut found = 0isize;
    unsafe {
        let _ = EnumThreadWindows(GetCurrentThreadId(), Some(each), LPARAM(&mut found as *mut isize as isize));
        if found != 0 {
            // Twice: arriving on a monitor with another scale resizes the window by itself.
            for _ in 0..2 {
                let _ = SetWindowPos(HWND(found as *mut core::ffi::c_void), None, r[0], r[1], r[2], r[3], SWP_NOACTIVATE | SWP_NOZORDER);
            }
        }
    }
}

#[cfg(not(windows))]
fn move_main_window(_r: [i32; 4]) {}

/// Every monitor in physical pixels [left, top, right, bottom]; empty when Windows does not say.
#[cfg(windows)]
fn monitors() -> Vec<[i32; 4]> {
    // The windows crate has it behind a feature this crate does not turn on. The handles are
    // pointer-sized and unused; RECT is four i32.
    type Each = unsafe extern "system" fn(isize, isize, *const [i32; 4], isize) -> i32;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn EnumDisplayMonitors(hdc: isize, clip: *const [i32; 4], each: Each, data: isize) -> i32;
    }
    unsafe extern "system" fn each(_monitor: isize, _hdc: isize, rect: *const [i32; 4], data: isize) -> i32 {
        unsafe { (*(data as *mut Vec<[i32; 4]>)).push(*rect) };
        1
    }
    let mut out: Vec<[i32; 4]> = vec![];
    unsafe { EnumDisplayMonitors(0, std::ptr::null(), each, &mut out as *mut Vec<[i32; 4]> as isize) };
    out.retain(|r| r[2] > r[0] && r[3] > r[1]);
    out
}

#[cfg(not(windows))]
fn monitors() -> Vec<[i32; 4]> {
    vec![]
}

#[cfg(test)]
mod popout_place_tests {
    use super::{main_place, on_desktop};

    #[test]
    fn the_main_window_comes_back_only_where_it_can_be_reached() {
        let d = &[[0, 0, 1920, 1080]];
        assert_eq!(main_place([80, 40, 1400, 900], d), Some([80, 40, 1400, 900]));
        assert_eq!(main_place([0, 0, 2560, 1400], d), Some([0, 0, 1920, 1080]), "from a larger screen");
        assert_eq!(main_place([2000, 40, 1400, 900], d), None, "on a monitor that is gone");
        assert_eq!(main_place([-1900, 40, 1400, 900], &[[-1920, 0, 1920, 1080]]), Some([-1900, 40, 1400, 900]), "a monitor on the left");
        assert_eq!(main_place([80, 40, 10, 10], d), None);
        assert_eq!(main_place([80, 40, 1400, 900], &[]), Some([80, 40, 1400, 900]));
    }

    #[test]
    fn the_empty_corner_beside_a_smaller_monitor_is_not_a_place() {
        // 1920x1080 at the left, 2560x1440 to its right.
        let two = [[0, 0, 1920, 1080], [1920, 0, 4480, 1440]];
        assert_eq!(main_place([100, 1200, 1400, 900], &two), None);
        assert_eq!(main_place([2000, 1200, 1400, 900], &two), Some([2000, 1200, 1400, 900]));
        // Across both, and 200 pixels of it on the tall one.
        assert_eq!(main_place([1000, 40, 1400, 900], &two), Some([1000, 40, 1400, 900]));
        assert_eq!(main_place([720, 1200, 1400, 900], &two), Some([720, 1200, 1400, 900]));
        // A title bar over the edge between two monitors, one above the other.
        let stacked = [[0, 0, 1920, 1080], [0, 1080, 1920, 2160]];
        assert_eq!(main_place([100, 1060, 1400, 900], &stacked), Some([100, 1060, 1400, 900]));
        assert_eq!(main_place([100, 1060, 1400, 900], &stacked[..1]), None);
    }

    #[test]
    fn windows_off_the_desktop_are_not_restored() {
        let d = &[[0.0, 0.0, 1920.0, 1080.0]];
        assert!(on_desktop(100.0, 100.0, 1100.0, d));
        assert!(on_desktop(-900.0, 50.0, 1100.0, d), "200 points still on screen");
        assert!(!on_desktop(2000.0, 100.0, 1100.0, d), "on a monitor that is gone");
        assert!(!on_desktop(-1100.0, 100.0, 1100.0, d));
        assert!(!on_desktop(100.0, 1070.0, 1100.0, d), "title bar below the screen");
        assert!(!on_desktop(100.0, -300.0, 1100.0, d), "title bar above the screen");
    }
}
