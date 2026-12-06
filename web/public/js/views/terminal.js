// Terminal: Windows Terminal-like app — tabs of cmd / PowerShell / Git Bash / WSL sessions on real PTYs.
import { api, h, store, toast, dropdown, contextMenu, getConfig, token, bus, basename } from "../core.js";
import { currentView } from "../main.js";

const ICON = { cmd: "C:\\>", powershell: "PS", pwsh: "PS7", bash: "$_", wsl: "🐧", default: ">_" };

export async function mount(el) {
  const root = h("div", { class: "wt-root" });
  el.append(root);
  const tabsBar = h("div", { class: "wt-tabs" });
  const host = h("div", { class: "wt-host" });
  root.append(tabsBar, host);

  const settings = store.get("term.settings", { profile: "cmd", fontSize: 14 });
  const profiles = (await api("/term/profiles").catch(() => ({ profiles: [] }))).profiles;
  if (!profiles.some((p) => p.id === settings.profile)) settings.profile = profiles[0]?.id || "default";
  const cfg = await getConfig().catch(() => ({}));
  const tabs = [];
  let active = null;
  let seq = 0;

  const theme = () => document.documentElement.dataset.theme === "light"
    ? { background: "#ffffff", foreground: "#1f2328", cursor: "#1f2328", selectionBackground: "#cfe0ff" }
    : { background: "#0c0c0c", foreground: "#cccccc", cursor: "#ffffff", selectionBackground: "#264f78",
        black: "#0c0c0c", red: "#c50f1f", green: "#13a10e", yellow: "#c19c00", blue: "#0037da", magenta: "#881798", cyan: "#3a96dd", white: "#cccccc",
        brightBlack: "#767676", brightRed: "#e74856", brightGreen: "#16c60c", brightYellow: "#f9f1a5", brightBlue: "#3b78ff", brightMagenta: "#b4009e", brightCyan: "#61d6d6", brightWhite: "#f2f2f2" };
  bus.on("theme", () => tabs.forEach((t) => (t.term.options.theme = theme())));

  function newTab(profileId = settings.profile, cwd = cfg.home || "", title) {
    const Terminal = window.Terminal, FitAddon = window.FitAddon?.FitAddon;
    if (!Terminal) return toast("xterm.js chưa được tải", "error");
    const prof = profiles.find((p) => p.id === profileId) || { id: profileId, name: title || profileId };
    const box = h("div", { class: "wt-pane" });
    host.append(box);
    const term = new Terminal({ fontFamily: "Cascadia Mono, Cascadia Code, Consolas, monospace", fontSize: settings.fontSize, cursorBlink: true, theme: theme(), scrollback: 10000 });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(box);
    const t = { id: ++seq, prof, term, fit, box, title: prof.name, cwd };
    tabs.push(t);
    select(t);
    // "ssh:<host id>" = remote shell of a Linux Admin host (SSH in Rust), otherwise a local PTY.
    const ssh = prof.id.startsWith("ssh:");
    const q = ssh ? new URLSearchParams({ token: token(), id: prof.id.slice(4), cols: term.cols, rows: term.rows })
      : new URLSearchParams({ token: token(), profile: prof.id, cwd, cols: term.cols, rows: term.rows });
    const ws = new WebSocket(`${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/api/${ssh ? "linux/shell" : "term"}?${q}`);
    ws.binaryType = "arraybuffer";
    t.ws = ws;
    const enc = new TextEncoder();
    const send = (s) => ws.readyState === 1 && ws.send(enc.encode(s));
    ws.onopen = () => { fitActive(); ws.send(JSON.stringify({ resize: [term.cols, term.rows] })); };
    ws.onmessage = (e) => term.write(typeof e.data === "string" ? e.data : new Uint8Array(e.data));
    ws.onclose = () => { t.dead = true; term.write("\r\n\x1b[90m[Tiến trình đã kết thúc — Enter để đóng tab]\x1b[0m\r\n"); };
    term.onData((d) => { if (t.dead) { if (d === "\r") close(t); return; } send(d); });
    term.onResize(({ cols, rows }) => ws.readyState === 1 && ws.send(JSON.stringify({ resize: [cols, rows] })));
    term.onTitleChange((s) => { if (s) { t.title = s.replace(/^.*[\\/]/, "") || s; renderTabs(); } });
    term.attachCustomKeyEventHandler((e) => {
      if (e.type !== "keydown") return true;
      const k = e.key.toLowerCase();
      if (e.ctrlKey && e.shiftKey && k === "c") { copySel(t); return false; }
      if (e.ctrlKey && e.shiftKey && k === "v") { paste(t); return false; }
      if (e.ctrlKey && !e.shiftKey && k === "c" && term.hasSelection()) { copySel(t); return false; }
      if (e.ctrlKey && !e.shiftKey && k === "v") { paste(t); return false; }
      return true;
    });
    box.addEventListener("contextmenu", (e) => {
      // Windows Terminal: right-click copies the selection, or pastes when nothing is selected.
      e.preventDefault();
      if (term.hasSelection()) copySel(t); else paste(t);
    });
    t.send = send;
    renderTabs();
    setTimeout(() => term.focus(), 30);
    return t;
  }
  function copySel(t) { const s = t.term.getSelection(); if (s) { navigator.clipboard.writeText(s); t.term.clearSelection(); } }
  async function paste(t) { try { t.send(await navigator.clipboard.readText()); } catch { toast("Không đọc được clipboard", "error"); } }
  function select(t) {
    active = t;
    tabs.forEach((x) => x.box.classList.toggle("active", x === t));
    renderTabs();
    setTimeout(() => { fitActive(); t.term.focus(); }, 0);
  }
  function close(t) {
    try { t.ws?.close(); } catch {}
    t.term.dispose(); t.box.remove();
    const i = tabs.indexOf(t);
    tabs.splice(i, 1);
    if (!tabs.length) { active = null; renderTabs(); return; }
    if (active === t) select(tabs[Math.min(i, tabs.length - 1)]); else renderTabs();
  }
  function profileMenu(anchor) {
    dropdown(anchor, [
      ...profiles.map((p) => ({ label: (p.id === settings.profile ? "★ " : "") + p.name, hint: ICON[p.id] || "", action: () => newTab(p.id) })),
      "-",
      ...profiles.map((p) => ({ label: "Mặc định: " + p.name, disabled: p.id === settings.profile, action: () => { settings.profile = p.id; store.set("term.settings", settings); renderTabs(); } })),
    ]);
  }
  function renderTabs() {
    tabsBar.replaceChildren(
      ...tabs.map((t) => h("div", { class: "wt-tab" + (t === active ? " active" : ""), title: t.prof.name + (t.cwd ? " — " + t.cwd : ""), onclick: () => select(t), onauxclick: (e) => e.button === 1 && close(t),
        oncontextmenu: (e) => contextMenu(e, [
          { label: "Nhân bản tab", action: () => newTab(t.prof.id, t.cwd) },
          { label: "Đổi tên tab…", action: async () => { const n = await import("../core.js").then((m) => m.prompt("Đổi tên tab", t.title)); if (n) { t.title = n; renderTabs(); } } },
          "-",
          { label: "Đóng tab", action: () => close(t) },
          { label: "Đóng các tab khác", action: () => tabs.filter((x) => x !== t).forEach(close) },
        ]) },
        h("span", { class: "wt-ic" }, ICON[t.prof.id] || ">_"), h("span", { class: "nm" }, t.title),
        h("span", { class: "x", onclick: (e) => { e.stopPropagation(); close(t); } }, "✕"))),
      h("button", { class: "wt-add", title: `Tab mới: ${profiles.find((p) => p.id === settings.profile)?.name || ""} (Ctrl+Shift+T)`, onclick: () => newTab() }, "+"),
      h("button", { class: "wt-add", title: "Chọn shell", onclick: (e) => profileMenu(e.currentTarget) }, "⌄"),
      h("span", { class: "tb-spacer" }),
      h("span", { class: "muted", style: { fontSize: "11.5px", padding: "0 10px" } }, "Ctrl+Shift+T tab mới · Ctrl+Shift+W đóng · Ctrl+= / Ctrl+- cỡ chữ"));
    if (!tabs.length) host.replaceChildren(h("div", { class: "embed-msg" }, h("p", {}, "Không có terminal nào đang mở."),
      h("div", { class: "field-row", style: { justifyContent: "center" } }, ...profiles.map((p) => h("button", { class: "btn", onclick: () => newTab(p.id) }, p.name)))));
    else host.querySelector(".embed-msg")?.remove();
  }
  function fitActive() { try { active?.fit.fit(); } catch {} }
  function setFont(n) { settings.fontSize = Math.max(8, Math.min(32, n)); store.set("term.settings", settings); tabs.forEach((t) => (t.term.options.fontSize = settings.fontSize)); fitActive(); }
  new ResizeObserver(fitActive).observe(host);
  window.addEventListener("suite-resize", fitActive);

  document.addEventListener("keydown", (e) => {
    if (currentView() !== "terminal" || document.querySelector(".overlay")) return;
    const k = e.key.toLowerCase();
    const run = (fn) => { e.preventDefault(); e.stopPropagation(); fn(); };
    if (e.ctrlKey && e.shiftKey && k === "t") return run(() => newTab());
    if (e.ctrlKey && e.shiftKey && k === "w") return run(() => active && close(active));
    if (e.ctrlKey && e.key === "Tab") return run(() => { if (tabs.length) select(tabs[(tabs.indexOf(active) + (e.shiftKey ? -1 : 1) + tabs.length) % tabs.length]); });
    if (e.ctrlKey && (k === "=" || k === "+")) return run(() => setFont(settings.fontSize + 1));
    if (e.ctrlKey && k === "-") return run(() => setFont(settings.fontSize - 1));
    if (e.ctrlKey && k === "0") return run(() => setFont(14));
  }, true);

  renderTabs();
  newTab();
  return {
    newTab: (cwd, profile) => newTab(profile || settings.profile, cwd),
    openSsh: (id, name) => newTab("ssh:" + id, "", "SSH " + name),
    onShow() { setTimeout(() => { fitActive(); active?.term.focus(); }, 0); },
  };
}
