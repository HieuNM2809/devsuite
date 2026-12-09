// Terminal: Windows Terminal-like app — tabs of cmd / PowerShell / Git Bash / WSL sessions on real PTYs.
import { api, h, store, toast, dropdown, contextMenu, getConfig, token, bus, basename } from "../core.js";
import { currentView } from "../main.js";

const ICON = { cmd: "C:\\>", powershell: "PS", pwsh: "PS7", bash: "$_", wsl: "🐧", default: ">_" };
// AI coding agents get their own tab icon.
const AGENT_ICON = { claude: "✳", codex: "◎", gemini: "✦", copilot: "⧉", qwen: "Q", opencode: "⌬" };
const iconOf = (id) => ICON[id] || (id.startsWith("ai:") ? AGENT_ICON[id.slice(3)] || "AI" : ">_");

export async function mount(el) {
  const root = h("div", { class: "wt-root" });
  el.append(root);
  const tabsBar = h("div", { class: "wt-tabs" });
  const host = h("div", { class: "wt-host" });
  root.append(tabsBar, host);

  const settings = store.get("term.settings", { profile: "cmd", fontSize: 14 });
  const profiles = (await api("/term/profiles").catch(() => ({ profiles: [] }))).profiles;
  let agents = (await api("/term/agents").catch(() => ({ agents: [] }))).agents;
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
    const ag = profileId.startsWith("ai:") ? agents.find((a) => "ai:" + a.id === profileId) : null;
    const prof = profiles.find((p) => p.id === profileId) || { id: profileId, name: title || ag?.name || profileId };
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
    term.onTitleChange((s) => { if (s && !(prof.id.startsWith("ai:") && /\.exe$|^[A-Z]:\\/i.test(s))) { t.title = s.replace(/^.*[\\/]/, "") || s; renderTabs(); } });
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
        h("span", { class: "wt-ic" + (t.prof.id.startsWith("ai:") ? " ai" : "") }, iconOf(t.prof.id)), h("span", { class: "nm" }, t.title),
        h("span", { class: "x", onclick: (e) => { e.stopPropagation(); close(t); } }, "✕"))),
      h("button", { class: "wt-add", title: `Tab mới: ${profiles.find((p) => p.id === settings.profile)?.name || ""} (Ctrl+Shift+T)`, onclick: () => newTab() }, "+"),
      h("button", { class: "wt-add", title: "Chọn shell", onclick: (e) => profileMenu(e.currentTarget) }, "⌄"),
      h("span", { class: "tb-spacer" }),
      agentBar());
    if (!tabs.length) host.replaceChildren(h("div", { class: "embed-msg" }, h("p", {}, "Không có terminal nào đang mở."),
      h("div", { class: "field-row", style: { justifyContent: "center" } }, ...profiles.map((p) => h("button", { class: "btn", onclick: () => newTab(p.id) }, p.name))),
      agents.length ? h("p", { class: "muted", style: { marginTop: "14px" } }, "AI agents") : null,
      agents.length ? h("div", { class: "field-row", style: { justifyContent: "center", flexWrap: "wrap" } },
        ...agents.map((a) => h("button", { class: "btn" + (a.installed ? "" : " ghost-missing"), title: a.installed ? a.name : `Not installed: ${a.install}`, onclick: () => startAgent(a) }, (AGENT_ICON[a.id] || "AI") + " " + a.name))) : null,
      h("p", { class: "muted", style: { fontSize: "11.5px", marginTop: "14px" } }, "Ctrl+Shift+T new tab · Ctrl+Shift+W close · Ctrl+= / Ctrl+- font size")));
    else host.querySelector(".embed-msg")?.remove();
  }
  // One-click AI agents: a new tab in the current tab's folder (right-click: pick another folder).
  function agentFolder() { return active?.cwd || cfg.home || ""; }
  function startAgent(a, cwd = agentFolder()) {
    if (a.installed) return newTab("ai:" + a.id, cwd, a.name);
    // Not installed: open a shell with the install command typed in, for the user to run.
    const t = newTab(settings.profile === "cmd" ? "powershell" : settings.profile, cwd, "Install " + a.name);
    setTimeout(() => t?.send?.(a.install), 900);
    toast(`${a.name} is not installed. The install command is typed in the new tab: press Enter to run it.`, "info");
  }
  function agentBar() {
    if (!agents.length) return null;
    return h("div", { class: "wt-agents" },
      ...agents.map((a) => h("button", {
        class: "wt-agent" + (a.installed ? "" : " missing"), "data-agent": a.id,
        title: a.installed ? `${a.name}: new tab in ${agentFolder() || "home"} (right-click: choose folder)` : `${a.name} is not installed. Click to get the install command: ${a.install}`,
        onclick: () => startAgent(a),
        oncontextmenu: async (e) => { e.preventDefault(); const p = await import("../core.js").then((m) => m.pickFolder("Open " + a.name + " in folder", agentFolder())); if (p) startAgent(a, p); },
      }, h("span", { class: "ic" }, AGENT_ICON[a.id] || "AI"), a.name)),
      h("button", { class: "wt-agent ghost", title: "Check again which agents are installed", onclick: async () => { agents = (await api("/term/agents").catch(() => ({ agents }))).agents; renderTabs(); } }, "↻"));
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
