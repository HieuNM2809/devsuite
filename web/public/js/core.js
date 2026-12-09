// Shared helpers: API access, dialogs, menus, toasts, events and small utilities.

const TOKEN_KEY = "devsuite.token";
(() => {
  const url = new URL(location.href);
  const t = url.searchParams.get("token");
  if (t) {
    sessionStorage.setItem(TOKEN_KEY, t);
    url.searchParams.delete("token");
    history.replaceState(null, "", url.toString());
  }
})();
export const token = () => sessionStorage.getItem(TOKEN_KEY) || "";

export async function api(path, { method = "GET", query, body } = {}) {
  let url = "/api" + path;
  if (query) url += "?" + new URLSearchParams(Object.entries(query).filter(([, v]) => v !== undefined && v !== null)).toString();
  const headers = { "x-suite-token": token() };
  if (body !== undefined) headers["content-type"] = "application/json";
  const r = await fetch(url, { method: body !== undefined && method === "GET" ? "POST" : method, headers, body: body !== undefined ? JSON.stringify(body) : undefined });
  let data;
  try { data = await r.json(); } catch { data = {}; }
  if (!r.ok) throw new Error(data.error || `${r.status} ${r.statusText}`);
  return data;
}

export const fs = {
  list: (path) => api("/fs/list", { query: { path } }),
  read: (path) => api("/fs/read", { query: { path } }),
  stat: (path) => api("/fs/stat", { query: { path } }),
  write: (path, content, encoding) => api("/fs/write", { body: { path, content, encoding } }),
  create: (path, dir = false) => api("/fs/create", { body: { path, dir } }),
  rename: (from, to) => api("/fs/rename", { body: { from, to } }),
  remove: (path) => api("/fs/delete", { body: { path } }),
  files: (root) => api("/fs/files", { query: { root } }),
  search: (root, q, opts) => api("/fs/search", { query: { root, q, ...opts } }),
  roots: () => api("/fs/roots"),
};

/** Runs git in `repo`. Resolves {code, stdout, stderr}; throws on non-zero exit unless allowFail. */
export async function git(repo, args, { input, allowFail = false } = {}) {
  const r = await api("/git/exec", { body: { repo, args, input } });
  if (r.code !== 0 && !allowFail) {
    const e = new Error((r.stderr || r.stdout || `git ${args[0]} failed`).trim());
    e.result = r;
    throw e;
  }
  return r;
}

let config = null;
export async function getConfig() {
  if (!config) config = await api("/config");
  return config;
}

// ---------- paths ----------
export const sep = () => (navigator.userAgent.includes("Windows") ? "\\" : "/");
export const basename = (p) => p.replace(/[\\/]+$/, "").split(/[\\/]/).pop();
export const dirname = (p) => { const s = p.replace(/[\\/]+$/, ""); const i = Math.max(s.lastIndexOf("/"), s.lastIndexOf("\\")); return i <= 0 ? s : (i === 2 && s[1] === ":" ? s.slice(0, 3) : s.slice(0, i)); };
export const join = (a, ...parts) => parts.reduce((acc, p) => acc.replace(/[\\/]+$/, "") + sep() + p.replace(/^[\\/]+/, ""), a);
export const normPath = (p) => (p || "").replace(/\//g, sep());
export const extname = (p) => { const b = basename(p); const i = b.lastIndexOf("."); return i > 0 ? b.slice(i + 1).toLowerCase() : ""; };

// ---------- events between apps ----------
const listeners = {};
export const bus = {
  on(ev, fn) { (listeners[ev] ||= []).push(fn); },
  emit(ev, ...a) { (listeners[ev] || []).forEach((f) => f(...a)); },
};

// ---------- persistence ----------
export const store = {
  get(k, d) { try { const v = localStorage.getItem("devsuite." + k); return v === null ? d : JSON.parse(v); } catch { return d; } },
  set(k, v) { localStorage.setItem("devsuite." + k, JSON.stringify(v)); },
};

// ---------- DOM ----------
export function h(tag, attrs = {}, ...children) {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs || {})) {
    if (v === undefined || v === null || v === false) continue;
    if (k === "class") el.className = v;
    else if (k === "style" && typeof v === "object") Object.assign(el.style, v);
    else if (k.startsWith("on")) el.addEventListener(k.slice(2).toLowerCase(), v);
    else if (k === "html") el.innerHTML = v;
    else el.setAttribute(k, v === true ? "" : v);
  }
  for (const c of children.flat()) if (c !== null && c !== undefined && c !== false) el.append(c instanceof Node ? c : document.createTextNode(String(c)));
  return el;
}
export const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));

// ---------- toasts ----------
export function toast(msg, kind = "info", ms = 3500) {
  let box = document.getElementById("toasts");
  if (!box) { box = h("div", { id: "toasts" }); document.body.append(box); }
  const t = h("div", { class: "toast " + kind }, msg);
  box.append(t);
  setTimeout(() => t.remove(), kind === "error" ? Math.max(ms, 7000) : ms);
  t.onclick = () => t.remove();
}

// ---------- modal dialogs ----------
export function modal({ title, body, buttons = [{ label: "OK", value: true, primary: true }], width }) {
  return new Promise((resolve) => {
    const close = (v) => { overlay.remove(); document.removeEventListener("keydown", onKey, true); resolve(v); };
    const onKey = (e) => {
      if (e.key === "Escape") { e.stopPropagation(); close(undefined); }
      if (e.key === "Enter" && !(e.target instanceof HTMLTextAreaElement)) { const p = buttons.find((b) => b.primary); if (p) { e.preventDefault(); e.stopPropagation(); close(typeof p.value === "function" ? p.value() : p.value); } }
    };
    const box = h("div", { class: "modal", style: width ? { width } : null },
      h("div", { class: "modal-title" }, title || ""),
      h("div", { class: "modal-body" }, body || ""),
      h("div", { class: "modal-buttons" }, buttons.map((b) => h("button", { class: b.primary ? "btn primary" : b.danger ? "btn danger" : "btn", onclick: () => close(typeof b.value === "function" ? b.value() : b.value) }, b.label))));
    const overlay = h("div", { class: "overlay", onmousedown: (e) => { if (e.target === overlay) close(undefined); } }, box);
    document.body.append(overlay);
    document.addEventListener("keydown", onKey, true);
    setTimeout(() => (box.querySelector("input,textarea,select") || box.querySelector(".btn.primary"))?.focus(), 0);
  });
}
export async function prompt(title, value = "", { label, placeholder, multiline } = {}) {
  const input = multiline ? h("textarea", { class: "input", rows: 5, placeholder }) : h("input", { class: "input", placeholder });
  input.value = value;
  const r = await modal({ title, body: h("div", {}, label ? h("div", { class: "label" }, label) : null, input), buttons: [{ label: "Huỷ", value: undefined }, { label: "OK", primary: true, value: () => input.value }] });
  setTimeout(() => {}, 0);
  return r;
}
export const confirmBox = (title, text, okLabel = "OK", danger = false) =>
  modal({ title, body: h("div", { class: "confirm-text" }, text), buttons: [{ label: "Huỷ", value: false }, { label: okLabel, value: true, primary: !danger, danger }] });
export const alertBox = (title, text) => modal({ title, body: h("pre", { class: "alert-pre" }, text) });

// ---------- native dialogs (desktop) with fallbacks ----------
export async function pickFolder(title = "Mở thư mục", def = "") {
  const c = await getConfig();
  if (c.nativeDialogs) return (await api("/dialog", { body: { kind: "folder" } })).path;
  return (await prompt(title, def || c.home || "", { label: "Đường dẫn thư mục" })) || null;
}
export async function pickFile(title = "Mở file", def = "") {
  const c = await getConfig();
  if (c.nativeDialogs) return (await api("/dialog", { body: { kind: "open" } })).path;
  return (await prompt(title, def || c.home || "", { label: "Đường dẫn file" })) || null;
}
export async function pickSave(name = "untitled.txt", def = "") {
  const c = await getConfig();
  if (c.nativeDialogs) return (await api("/dialog", { body: { kind: "save", name } })).path;
  return (await prompt("Lưu thành", def || join(c.home || "", name), { label: "Đường dẫn file" })) || null;
}

// ---------- context menu ----------
export function contextMenu(e, items) {
  e.preventDefault();
  e.stopPropagation();
  document.querySelectorAll(".ctx-menu").forEach((m) => m.remove());
  const menu = h("div", { class: "ctx-menu" });
  for (const it of items) {
    if (!it) continue;
    if (it === "-") { menu.append(h("div", { class: "ctx-sep" })); continue; }
    menu.append(h("div", { class: "ctx-item" + (it.disabled ? " disabled" : "") + (it.danger ? " danger" : ""), onclick: () => { if (it.disabled) return; menu.remove(); it.action(); } },
      h("span", {}, it.label), it.hint ? h("span", { class: "ctx-hint" }, it.hint) : null));
  }
  document.body.append(menu);
  const r = menu.getBoundingClientRect();
  menu.style.left = Math.min(e.clientX, innerWidth - r.width - 4) + "px";
  menu.style.top = Math.min(e.clientY, innerHeight - r.height - 4) + "px";
  const off = (ev) => { if (!menu.contains(ev.target)) { menu.remove(); document.removeEventListener("mousedown", off, true); } };
  setTimeout(() => document.addEventListener("mousedown", off, true), 0);
}

/** Dropdown menu anchored under an element. */
export function dropdown(anchor, items) {
  const r = anchor.getBoundingClientRect();
  contextMenu({ preventDefault() {}, stopPropagation() {}, clientX: r.left, clientY: r.bottom }, items);
}

// ---------- splitters ----------
/** Makes `handle` resize `target` (width when horizontal, height otherwise). */
export function splitter(handle, target, { vertical = false, min = 120, max = 1200, key, invert = false } = {}) {
  if (key) { const v = store.get("split." + key); if (v) target.style[vertical ? "height" : "width"] = v + "px"; }
  // Pointer capture keeps the drag ours even when the button is released outside the window;
  // lostpointercapture / blur always end it, so the resize cursor can never stay stuck.
  handle.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    e.preventDefault();
    const start = vertical ? e.clientY : e.clientX;
    const size = vertical ? target.offsetHeight : target.offsetWidth;
    try { handle.setPointerCapture(e.pointerId); } catch {}
    document.body.classList.add(vertical ? "resizing-v" : "resizing-h");
    const move = (ev) => {
      let d = (vertical ? ev.clientY : ev.clientX) - start;
      if (invert) d = -d;
      const v = Math.max(min, Math.min(max, size + d));
      target.style[vertical ? "height" : "width"] = v + "px";
      window.dispatchEvent(new Event("suite-resize"));
    };
    let done = false;
    const end = () => {
      if (done) return;
      done = true;
      handle.removeEventListener("pointermove", move);
      handle.removeEventListener("pointerup", end);
      handle.removeEventListener("pointercancel", end);
      handle.removeEventListener("lostpointercapture", end);
      window.removeEventListener("blur", end);
      try { handle.releasePointerCapture(e.pointerId); } catch {}
      document.body.classList.remove("resizing-v", "resizing-h");
      if (key) store.set("split." + key, vertical ? target.offsetHeight : target.offsetWidth);
    };
    handle.addEventListener("pointermove", move);
    handle.addEventListener("pointerup", end);
    handle.addEventListener("pointercancel", end);
    handle.addEventListener("lostpointercapture", end);
    window.addEventListener("blur", end);
  });
}

// ---------- misc ----------
export function relTime(sec) {
  const d = Date.now() / 1000 - sec;
  if (d < 60) return "vừa xong";
  if (d < 3600) return Math.floor(d / 60) + " phút trước";
  if (d < 86400) return Math.floor(d / 3600) + " giờ trước";
  if (d < 86400 * 30) return Math.floor(d / 86400) + " ngày trước";
  return fmtDate(sec);
}
export function fmtDate(sec) {
  const d = new Date(sec * 1000);
  const p = (n) => String(n).padStart(2, "0");
  return `${p(d.getDate())}/${p(d.getMonth() + 1)}/${d.getFullYear()} ${p(d.getHours())}:${p(d.getMinutes())}`;
}
export function fmtSize(n) {
  if (n < 1024) return n + " B";
  if (n < 1048576) return (n / 1024).toFixed(1) + " KB";
  return (n / 1048576).toFixed(1) + " MB";
}
export async function copyText(t, msg = "Đã copy") {
  let ok = false;
  try { await navigator.clipboard.writeText(t); ok = true; } catch {
    // Fallback for pages without clipboard permission (frames, unfocused windows).
    const ta = Object.assign(document.createElement("textarea"), { value: t });
    ta.style.cssText = "position:fixed;opacity:0;left:-9999px";
    document.body.append(ta); ta.select();
    try { ok = document.execCommand("copy"); } catch {}
    ta.remove();
  }
  toast(ok ? msg : "Không copy được", ok ? "ok" : "error");
  return ok;
}
/** Simple subsequence fuzzy match. Returns score (higher better) or -1. */
export function fuzzy(q, s) {
  q = q.toLowerCase(); const t = s.toLowerCase();
  let qi = 0, score = 0, last = -2;
  for (let i = 0; i < t.length && qi < q.length; i++) {
    if (t[i] === q[qi]) { score += last === i - 1 ? 5 : 1; if (i === 0 || "/\\._-".includes(t[i - 1])) score += 3; last = i; qi++; }
  }
  if (qi < q.length) return -1;
  const b = t.slice(t.lastIndexOf("/") + 1);
  if (b.includes(q)) score += 20;
  return score - t.length * 0.01;
}

// ---------- Shared appearance ----------
// Every tool takes its colors from the background preset (main.js sets data-theme and data-bg on
// <html>; app.css defines the variables). "theme" on the bus fires after every change.
const PALETTE_KEYS = ["bg", "bg2", "bg3", "bg4", "panel", "fg", "fg2", "fg3", "border", "border2", "accent", "accent2", "accent-bg", "sel"];
/** The current preset's colors, e.g. { theme: "light", bg: "#ffffff", fg: "#1f2328", … }. */
export function palette() {
  const root = document.documentElement, cs = getComputedStyle(root);
  const p = { theme: root.dataset.theme === "light" ? "light" : "dark", preset: root.dataset.bg || (root.dataset.theme === "light" ? "white" : "dark") };
  for (const k of PALETTE_KEYS) p[k] = cs.getPropertyValue("--" + k).trim();
  return p;
}
/** Defines (once per preset) and returns a Monaco theme whose background matches the preset. */
export function editorTheme() {
  const p = palette(), monaco = window.monaco;
  const id = "devsuite-" + p.preset;
  if (!monaco) return p.theme === "light" ? "vs" : "vs-dark";
  const hex = (v) => (/^#[0-9a-f]{6}$/i.test(v) ? v : undefined);
  const colors = {
    "editor.background": hex(p.bg), "editorGutter.background": hex(p.bg), "minimap.background": hex(p.bg),
    "editor.lineHighlightBackground": hex(p.bg2), "editor.lineHighlightBorder": hex(p.bg2),
    "editorWidget.background": hex(p.bg2), "editorWidget.border": hex(p.border), "editorHoverWidget.background": hex(p.bg2),
    "editorSuggestWidget.background": hex(p.bg2), "editorLineNumber.foreground": hex(p.fg3), "editorLineNumber.activeForeground": hex(p.fg2),
    "editor.selectionBackground": hex(p.sel), "editorStickyScroll.background": hex(p.bg), "peekViewEditor.background": hex(p.bg2),
  };
  for (const k in colors) if (!colors[k]) delete colors[k];
  monaco.editor.defineTheme(id, { base: p.theme === "light" ? "vs" : "vs-dark", inherit: true, rules: [], colors });
  return id;
}
/** xterm.js colors for the preset (ANSI colors stay readable on light and dark backgrounds). */
export function terminalTheme() {
  const p = palette();
  const base = { background: p.bg, foreground: p.fg, cursor: p.fg, cursorAccent: p.bg, selectionBackground: p.sel };
  return p.theme === "light"
    ? { ...base, black: "#24292f", red: "#cf222e", green: "#116329", yellow: "#7d4e00", blue: "#0969da", magenta: "#8250df", cyan: "#1b7c83", white: "#6e7781",
        brightBlack: "#57606a", brightRed: "#a40e26", brightGreen: "#1a7f37", brightYellow: "#633c01", brightBlue: "#218bff", brightMagenta: "#a475f9", brightCyan: "#3192aa", brightWhite: "#8c959f" }
    : { ...base, black: "#0c0c0c", red: "#e74856", green: "#16c60c", yellow: "#c19c00", blue: "#3b78ff", magenta: "#b4009e", cyan: "#3a96dd", white: "#cccccc",
        brightBlack: "#767676", brightRed: "#ff6e78", brightGreen: "#4ae04a", brightYellow: "#f9f1a5", brightBlue: "#6fa0ff", brightMagenta: "#d670d6", brightCyan: "#61d6d6", brightWhite: "#f2f2f2" };
}
