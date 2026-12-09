// Arke: the Arke file explorer (github.com/Koimsurai/Arke, AGPL-3.0) inside DevSuite.
// Arke is a native GPU-rendered app with its own window. In the desktop app that window is docked
// in this tab (POST /api/arke/dock: Rust re-parents it and keeps it over the tab's area). This tab
// also finds Arke, downloads the official portable exe when it is missing (SHA-256 checked, in
// Rust) and opens folders in it. In the browser build Arke opens in its own window.
import { h, store, toast, api, getConfig, pickFolder, pickFile, fmtSize, basename, join } from "../core.js";

const REPO_URL = "https://github.com/Koimsurai/Arke";
const SOURCE = { devsuite: "tải bởi DevSuite", installer: "bản cài đặt", scoop: "Scoop", path: "trong PATH" };

export async function mount(el) {
  const cfg = await getConfig().catch(() => ({}));
  const wrap = h("div", { class: "ak-wrap" });
  const root = h("div", { class: "ak-root" });
  el.append(wrap);
  let status = null, latest = null, pollTimer = 0;

  // ---- Docked Arke (desktop app) ----
  const canDock = !!cfg.embed;
  let mode = canDock ? "dock" : "setup";
  let visible = false, covered = false, started = false, last = "", pending = null, busy = false;
  const dockMsg = h("div", { class: "ak-dock-msg muted" });
  const dockHost = h("div", { class: "ak-dock-host" }, dockMsg);
  const dockTitle = h("span", { class: "muted ak-dock-path" });
  const dockView = h("div", { class: "ak-dock" },
    h("div", { class: "cal-bar ak-dock-bar" },
      h("b", {}, "Arke"), dockTitle,
      h("span", { class: "tb-spacer" }),
      h("button", { class: "btn", title: "Open a folder in the docked Arke", onclick: async () => { const p = await pickFolder("Open folder in Arke"); if (p) openIn(p); } }, "Open folder…"),
      h("button", { class: "btn", title: "Undock Arke and dock it again (fixes a misplaced window)", onclick: async () => { await dockCall("release"); started = false; place(true); } }, "↻ Re-dock"),
      h("button", { class: "btn", title: "Open Arke in its own window instead", onclick: popOut }, "Pop out"),
      h("button", { class: "btn", title: "Install, update and choose the Arke exe", onclick: () => setMode("setup") }, "Setup")),
    dockHost);
  wrap.append(dockView, root);

  const dockCall = (action, extra = {}) => api("/arke/dock", { body: { action, ...extra } }).catch((e) => { if (action !== "hide") throw e; });
  // Arke's window sits on top of the page, so it steps aside while a DevSuite dialog or menu is open.
  const blocked = () => !!document.querySelector(".overlay, .ctx-menu");
  const rect = () => {
    const r = dockHost.getBoundingClientRect(), d = window.devicePixelRatio || 1;
    return { x: Math.round(r.left * d), y: Math.round(r.top * d), w: Math.round(r.width * d), h: Math.round(r.height * d) };
  };
  function setDockMsg(text, retry) {
    dockMsg.replaceChildren(h("div", {}, text), retry ? h("button", { class: "btn primary", style: { marginTop: "10px" }, onclick: () => { started = false; place(true); } }, "Start Arke") : "");
  }
  async function place(force) {
    if (!visible || mode !== "dock" || !dockHost.isConnected) return;
    if (!status?.exe) { setDockMsg("Arke is not installed yet. Open Setup to download it."); return; }
    const r = rect();
    if (r.w < 40 || r.h < 40) return;
    if (blocked()) {
      if (!covered) { covered = true; dockCall("hide"); }
      return;
    }
    const path = pending;
    const key = `${r.x},${r.y},${r.w},${r.h}`;
    if (!force && !covered && !path && key === last) return;
    covered = false;
    last = key;
    pending = null;
    const action = !started || path ? "show" : "bounds";
    // Arke's background is translucent: keep the area behind it empty.
    if (action === "show") { if (busy && !path) return; busy = true; setDockMsg(path ? "Opening " + path + " in Arke…" : "Starting Arke…"); }
    try {
      const res = await dockCall(action, { path, ...r });
      if (action === "show") {
        started = true;
        if (path) dockTitle.textContent = path;
        setDockMsg("");
        // The area may have moved while Arke was starting.
        last = ""; place();
      } else if (res && res.docked === false) {
        started = false;
        setDockMsg("Arke was closed.", true);
      }
    } catch (e) {
      started = false;
      setDockMsg(e.message, true);
    } finally {
      if (action === "show") busy = false;
    }
  }
  function setMode(m) {
    mode = m;
    dockView.style.display = m === "dock" ? "" : "none";
    root.style.display = m === "dock" ? "none" : "";
    if (m === "dock") requestAnimationFrame(() => place(true));
    else dockCall("hide");
  }
  async function popOut() {
    // Arke becomes a normal window again (same Arke, same tabs).
    await dockCall("release").catch((e) => toast(e.message, "error"));
    started = false;
    setMode("setup");
  }
  new ResizeObserver(() => place()).observe(dockHost);
  window.addEventListener("resize", () => place());
  new MutationObserver(() => { if (visible && mode === "dock" && blocked() !== covered) place(true); }).observe(document.body, { childList: true });

  const statusBox = h("div", { class: "ak-card" });
  const installBox = h("div", { class: "ak-card" });
  const quickBox = h("div", { class: "ak-card" });
  const dirIn = h("input", { class: "input", placeholder: "Thư mục chứa arke.exe, ví dụ D:\\tools\\Arke" });
  const bar = h("div", { class: "ak-progress" }, h("div", { class: "ak-progress-fill" }));
  const progMsg = h("div", { class: "muted ak-msg" });
  const openWeb = (url) => api("/open-url", { body: { url, title: "Arke", window: false } }).catch(() => window.open(url, "_blank"));

  root.append(
    h("div", { class: "ak-head" },
      h("div", { class: "ak-logo" }, "A"),
      h("div", {},
        h("h2", {}, "Arke"),
        h("div", { class: "muted" }, "Trình quản lý file cho Windows: nhanh, không treo, vẽ bằng GPU, viết bằng Rust. Arke chạy trong cửa sổ riêng; DevSuite tìm, tải và mở thư mục trong Arke.")),
      h("span", { class: "tb-spacer" }),
      h("button", { class: "btn", onclick: () => openWeb(REPO_URL) }, "Trang GitHub"),
      canDock ? h("button", { class: "btn primary", title: "Show Arke inside DevSuite", onclick: () => setMode("dock") }, "Back to Arke") : null),
    h("div", { class: "ak-grid" }, statusBox, installBox),
    quickBox,
    h("div", { class: "ak-card ak-tips" },
      h("h3", {}, "Mẹo dùng Arke"),
      h("ul", {},
        h("li", {}, h("b", {}, "Space"), ": Quick Look (ảnh, PDF, Office, Markdown, code)"),
        h("li", {}, h("b", {}, "Ctrl+Shift+P"), ": bảng lệnh · ", h("b", {}, "Alt+Enter"), ": Properties (xem dung lượng thư mục)"),
        h("li", {}, "Tab dọc, ghim tab, lưu workspace; chia tab thành 2 khung để so sánh thư mục"),
        h("li", {}, "Tìm file tức thì trong cả máy (chỉ mục tên file, lọc theo loại/kích thước/ngày)"),
        h("li", {}, "Ở DevSuite: chuột phải thư mục trong Code, OneDrive, Git → ", h("b", {}, "Mở trong Arke"))),
      h("div", { class: "muted ak-license" }, "Arke © Koimsurai, giấy phép AGPL-3.0. DevSuite chỉ khởi chạy Arke như một chương trình riêng, không chứa mã nguồn của Arke.")));

  async function refresh() {
    status = await api("/arke/status").catch((e) => ({ error: e.message }));
    if (!dirIn.value) dirIn.value = status.dir || "";
    drawStatus();
    drawInstall();
    drawQuick();
  }
  function drawStatus() {
    const s = status || {};
    if (s.exe) {
      statusBox.replaceChildren(
        h("h3", {}, "✓ Arke đã sẵn sàng"),
        h("div", { class: "kv" },
          h("b", {}, "Phiên bản"), h("span", {}, s.version || "?"),
          h("b", {}, "Nguồn"), h("span", {}, SOURCE[s.source] || s.source || ""),
          h("b", {}, "File"), h("span", { class: "ak-path", title: s.exe }, s.exe)),
        h("div", { class: "ak-actions" },
          h("button", { class: "btn primary", onclick: () => openIn(null) }, "Mở Arke"),
          h("button", { class: "btn", onclick: async () => { const p = await pickFolder("Mở thư mục trong Arke"); if (p) openIn(p); } }, "Mở thư mục…"),
          h("button", { class: "btn", onclick: () => api("/open-path", { body: { path: s.exe, reveal: true } }) }, "Hiện file exe"),
          h("button", { class: "btn", title: "Dùng một arke.exe khác", onclick: chooseExe }, "Chọn exe khác…")));
    } else {
      statusBox.replaceChildren(
        h("h3", {}, "Chưa có Arke trên máy này"),
        h("p", { class: "muted" }, "DevSuite tìm Arke ở: thư mục tải về của DevSuite, bản cài đặt (Settings › Apps), Scoop và PATH. Bạn có thể tải bản portable chính thức ở bên cạnh, hoặc chỉ tới một arke.exe có sẵn."),
        h("div", { class: "ak-actions" }, h("button", { class: "btn", onclick: chooseExe }, "Chọn arke.exe có sẵn…")));
    }
  }
  function drawInstall() {
    const s = status || {};
    const upToDate = latest && s.version && s.version.replace(/^v/, "").startsWith(latest.version);
    const btn = h("button", { class: "btn primary", onclick: install },
      !s.exe ? "Tải và cài Arke" : upToDate ? "Tải lại" : latest ? `Cập nhật lên ${latest.version}` : "Tải bản mới nhất");
    installBox.replaceChildren(
      h("h3", {}, s.exe ? "Cập nhật" : "Tải Arke"),
      h("div", { class: "muted", style: { marginBottom: "8px" } },
        latest ? `Bản mới nhất: ${latest.version} (${latest.published?.slice(0, 10) || ""}) · ${latest.name} · ${fmtSize(latest.size)}` : "Đang hỏi GitHub bản mới nhất…",
        latest?.page ? h("a", { style: { marginLeft: "8px" }, onclick: () => openWeb(latest.page) }, "Ghi chú phát hành") : null),
      h("label", { class: "muted", style: { fontSize: "12px" } }, "Thư mục tải về"),
      h("div", { class: "ak-row" }, dirIn,
        h("button", { class: "btn", onclick: async () => { const p = await pickFolder("Thư mục chứa Arke", dirIn.value); if (p) dirIn.value = p; } }, "…")),
      h("div", { class: "ak-row" }, btn, h("span", { class: "muted", style: { fontSize: "12px" } }, `Bản portable ${s.arch || "x64"} từ GitHub Releases, kiểm tra SHA-256 trước khi dùng.`)),
      bar, progMsg);
    bar.style.display = "none";
    if (s.source && s.source !== "devsuite" && s.exe) progMsg.textContent = s.source === "scoop" ? "Arke cài bằng Scoop: cập nhật bằng scoop update arke." : "Arke tự kiểm tra cập nhật (Settings › About).";
  }
  async function drawQuick() {
    const home = cfg.home || "";
    const places = [];
    const add = (label, path, hint) => { if (path && !places.some((p) => p.path.toLowerCase() === path.toLowerCase())) places.push({ label, path, hint }); };
    add("Thư mục cá nhân", home, "");
    if (home) { add("Desktop", join(home, "Desktop")); add("Downloads", join(home, "Downloads")); add("Documents", join(home, "Documents")); }
    for (const p of store.get("code.recent", []).slice(0, 6)) add(basename(p), p, "Code");
    for (const r of store.get("git.recent", []).slice(0, 6)) add(basename(r), r, "Git");
    const od = await api("/onedrive/roots").catch(() => ({ roots: [] }));
    for (const r of od.roots || []) add(r.name, r.path, "OneDrive");
    quickBox.replaceChildren(
      h("h3", {}, "Mở nhanh trong Arke"),
      h("div", { class: "ak-places" }, ...places.map((p) => h("button", { class: "ak-place", title: p.path, disabled: !status?.exe || null, onclick: () => openIn(p.path) },
        h("span", { class: "ak-place-icon" }, "📁"), h("span", { class: "ak-place-name" }, p.label), p.hint ? h("span", { class: "ak-place-hint" }, p.hint) : null))));
  }
  async function openIn(path) {
    if (canDock && status?.exe) {
      pending = path || null;
      if (mode !== "dock") setMode("dock"); else place(true);
      return;
    }
    try { await api("/arke/open", { body: { path } }); toast(path ? "Đã mở trong Arke: " + path : "Đã mở Arke", "ok"); }
    catch (e) { toast(e.message, "error"); }
  }
  async function chooseExe() {
    const p = await pickFile("Chọn arke.exe", status?.exe || "");
    if (!p) return;
    try { await api("/arke/config", { body: { exe: p } }); toast("Đã chọn " + p, "ok"); refresh(); }
    catch (e) { toast(e.message, "error"); }
  }
  async function install() {
    const dir = dirIn.value.trim();
    if (!dir) return toast("Chọn thư mục tải về", "error");
    try { await api("/arke/install", { body: { dir } }); } catch (e) { return toast(e.message, "error"); }
    bar.style.display = "";
    poll();
  }
  async function poll() {
    clearTimeout(pollTimer);
    const p = await api("/arke/progress").catch(() => null);
    if (!p) return;
    const pct = p.total ? Math.min(100, (p.done / p.total) * 100) : 0;
    bar.style.display = p.state === "idle" ? "none" : "";
    bar.firstChild.style.width = (p.state === "done" || p.state === "verifying" ? 100 : pct) + "%";
    bar.classList.toggle("err", p.state === "error");
    progMsg.textContent = p.state === "downloading" && p.total ? `${p.message} ${fmtSize(p.done)} / ${fmtSize(p.total)} (${pct.toFixed(0)}%)` : p.message;
    if (p.state === "downloading" || p.state === "verifying") pollTimer = setTimeout(poll, 400);
    else if (p.state === "done") { toast(p.message, "ok"); refresh(); }
    else if (p.state === "error") toast(p.message, "error");
  }

  await refresh();
  setMode(mode);
  api("/arke/latest").then((r) => { latest = r; drawInstall(); }).catch((e) => { latest = null; progMsg.textContent = "Không hỏi được GitHub: " + e.message; });
  poll();
  return {
    onShow() { visible = true; last = ""; refresh(); if (mode === "dock") requestAnimationFrame(() => place(true)); },
    onHide() { visible = false; last = ""; dockCall("hide"); },
    focusInstall() { setMode("setup"); dirIn.focus(); },
    openIn,
  };
}
