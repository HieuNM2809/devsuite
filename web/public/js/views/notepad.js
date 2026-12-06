// Notepad: Windows 11 Notepad-like plain text editor with tabs, find/replace and session restore.
import { fs, h, store, toast, modal, prompt, pickFile, pickSave, dropdown, basename, bus } from "../core.js";

export async function mount(el) {
  const root = h("div", { class: "np-root", tabindex: "-1" });
  el.append(root);
  const tabsBar = h("div", { class: "np-tabs" });
  const menubar = h("div", { class: "np-menubar" });
  const findInput = h("input", { class: "input", placeholder: "Tìm" });
  const replInput = h("input", { class: "input", placeholder: "Thay bằng" });
  const caseChk = h("input", { type: "checkbox" });
  const cnt = h("span", { class: "cnt" });
  const replWrap = h("span", { style: { display: "contents" } });
  const findbar = h("div", { class: "np-findbar" },
    findInput,
    h("button", { class: "btn", title: "Tìm trước (Shift+F3)", onclick: () => findNext(-1) }, "↑"),
    h("button", { class: "btn", title: "Tìm tiếp (F3)", onclick: () => findNext(1) }, "↓"),
    h("label", { class: "check" }, caseChk, "Phân biệt hoa/thường"),
    cnt,
    replWrap,
    h("span", { class: "tb-spacer" }),
    h("button", { class: "icon-btn", title: "Đóng (Esc)", onclick: () => closeFind() }, "✕"));
  replWrap.append(replInput,
    h("button", { class: "btn", onclick: () => replaceOne() }, "Thay"),
    h("button", { class: "btn", onclick: () => replaceAll() }, "Thay tất cả"));
  const editHost = h("div", { class: "np-edit" });
  const sbPos = h("div", { class: "sb" });
  const sbChars = h("div", { class: "sb" });
  const sbZoom = h("div", { class: "sb click", title: "Đặt lại zoom", onclick: () => setZoom(100) });
  const sbEol = h("div", { class: "sb click", title: "Đổi kiểu xuống dòng", onclick: () => toggleEol() });
  const sbEnc = h("div", { class: "sb click", title: "Đổi encoding khi lưu", onclick: (e) => pickEncoding(e.currentTarget) });
  const status = h("div", { class: "np-status" }, sbPos, h("div", { class: "grow" }), sbChars, sbZoom, sbEol, sbEnc);
  root.append(tabsBar, menubar, findbar, editHost, status);

  const settings = store.get("notepad.settings", { wrap: false, zoom: 100, status: true });
  let tabs = [];
  let active = null;
  let seq = 0;

  // ---------- menus ----------
  const menus = {
    "File": () => [
      { label: "Tab mới", hint: "Ctrl+N", action: () => newTab() },
      { label: "Mở…", hint: "Ctrl+O", action: () => openDialog() },
      "-",
      { label: "Lưu", hint: "Ctrl+S", action: () => save(active) },
      { label: "Lưu thành…", hint: "Ctrl+Shift+S", action: () => save(active, true) },
      { label: "Lưu tất cả", hint: "Ctrl+Alt+S", action: () => saveAll() },
      "-",
      { label: "Mở trong Code", disabled: !active?.path, action: () => bus.emit("open-in-code", active.path) },
      "-",
      { label: "Đóng tab", hint: "Ctrl+W", action: () => closeTab(active) },
    ],
    "Edit": () => [
      { label: "Hoàn tác", hint: "Ctrl+Z", action: () => exec("undo") },
      { label: "Làm lại", hint: "Ctrl+Y", action: () => exec("redo") },
      "-",
      { label: "Cắt", hint: "Ctrl+X", action: () => exec("cut") },
      { label: "Sao chép", hint: "Ctrl+C", action: () => exec("copy") },
      { label: "Dán", hint: "Ctrl+V", action: () => paste() },
      { label: "Xoá", hint: "Del", action: () => exec("delete") },
      "-",
      { label: "Tìm…", hint: "Ctrl+F", action: () => openFind(false) },
      { label: "Tìm tiếp", hint: "F3", action: () => findNext(1) },
      { label: "Tìm trước", hint: "Shift+F3", action: () => findNext(-1) },
      { label: "Thay thế…", hint: "Ctrl+H", action: () => openFind(true) },
      { label: "Đi tới dòng…", hint: "Ctrl+G", action: () => gotoLine() },
      "-",
      { label: "Chọn tất cả", hint: "Ctrl+A", action: () => { ta().focus(); ta().select(); } },
      { label: "Ngày/giờ", hint: "F5", action: () => insertText(new Date().toLocaleString()) },
    ],
    "View": () => [
      { label: "Phóng to", hint: "Ctrl++", action: () => setZoom(settings.zoom + 10) },
      { label: "Thu nhỏ", hint: "Ctrl+-", action: () => setZoom(settings.zoom - 10) },
      { label: "Zoom mặc định", hint: "Ctrl+0", action: () => setZoom(100) },
      "-",
      { label: (settings.wrap ? "✓ " : "    ") + "Tự xuống dòng (Word wrap)", action: () => { settings.wrap = !settings.wrap; applySettings(); } },
      { label: (settings.status ? "✓ " : "    ") + "Thanh trạng thái", action: () => { settings.status = !settings.status; applySettings(); } },
    ],
  };
  for (const [name, items] of Object.entries(menus)) {
    menubar.append(h("button", { onclick: (e) => dropdown(e.currentTarget, items()) }, name));
  }

  // ---------- tabs ----------
  const ta = () => active?.ta;
  function makeTa(t) {
    const area = h("textarea", { spellcheck: "false", wrap: "off" });
    area.value = t.content;
    area.addEventListener("input", () => { t.dirty = true; t.content = area.value; renderTabs(); updateStatus(); persistSoon(); });
    area.addEventListener("keyup", updateStatus);
    area.addEventListener("click", updateStatus);
    area.addEventListener("select", updateStatus);
    area.addEventListener("keydown", (e) => {
      if (e.key === "Tab" && !e.ctrlKey) { e.preventDefault(); insertText("\t"); }
    });
    t.ta = area;
    return area;
  }
  function newTab(data = {}) {
    const t = { id: ++seq, path: data.path || null, title: data.title || (data.path ? basename(data.path) : untitledName()), content: data.content || "", encoding: data.encoding || "utf-8", eol: data.eol || "CRLF", dirty: !!data.dirty, mtime: data.mtime || 0 };
    makeTa(t);
    tabs.push(t);
    activate(t);
    persistSoon();
    return t;
  }
  function untitledName() {
    let n = 1;
    while (tabs.some((t) => !t.path && t.title === (n === 1 ? "Không tiêu đề" : `Không tiêu đề ${n}`))) n++;
    return n === 1 ? "Không tiêu đề" : `Không tiêu đề ${n}`;
  }
  function activate(t) {
    active = t;
    editHost.replaceChildren(t.ta);
    applySettings();
    renderTabs();
    updateStatus();
    setTimeout(() => t.ta.focus(), 0);
    store.set("notepad.active", tabs.indexOf(t));
  }
  function renderTabs() {
    tabsBar.replaceChildren(
      ...tabs.map((t) => h("div", { class: "np-tab" + (t === active ? " active" : "") + (t.dirty ? " dirty" : ""), title: t.path || t.title, onclick: () => activate(t), onauxclick: (e) => { if (e.button === 1) closeTab(t); } },
        h("span", { class: "nm" }, t.title),
        h("span", { class: "x", onclick: (e) => { e.stopPropagation(); closeTab(t); } }, "✕"))),
      h("button", { class: "np-add", title: "Tab mới (Ctrl+N)", onclick: () => newTab() }, "+"));
  }
  async function closeTab(t) {
    if (!t) return;
    if (t.dirty && (t.path || t.content)) {
      const r = await modal({ title: "Notepad", body: `Lưu thay đổi của "${t.title}"?`, buttons: [{ label: "Huỷ", value: "cancel" }, { label: "Không lưu", value: "no" }, { label: "Lưu", value: "yes", primary: true }] });
      if (!r || r === "cancel") return;
      if (r === "yes" && !(await save(t))) return;
    }
    const i = tabs.indexOf(t);
    tabs.splice(i, 1);
    if (!tabs.length) newTab();
    else if (t === active) activate(tabs[Math.min(i, tabs.length - 1)]);
    else renderTabs();
    persistSoon();
  }

  // ---------- files ----------
  async function openPath(path) {
    const existing = tabs.find((t) => t.path && t.path.toLowerCase() === path.toLowerCase());
    if (existing) return activate(existing);
    try {
      const r = await fs.read(path);
      if (r.binary) return toast("Không mở được file nhị phân", "error");
      const t = newTab({ path, content: r.content.replace(/\r\n/g, "\n"), encoding: r.encoding, eol: r.eol, mtime: r.mtime });
      // Replace a pristine empty tab
      const blank = tabs.find((x) => x !== t && !x.path && !x.dirty && !x.content);
      if (blank) { tabs.splice(tabs.indexOf(blank), 1); renderTabs(); }
      recent(path);
    } catch (e) {
      toast(e.message, "error");
    }
  }
  async function openDialog() {
    const p = await pickFile("Mở file", active?.path || "");
    if (p) openPath(p);
  }
  async function save(t, as = false) {
    if (!t) return false;
    let path = t.path;
    if (!path || as) {
      path = await pickSave(t.path ? basename(t.path) : (t.title.startsWith("Không tiêu đề") ? "untitled.txt" : t.title), t.path || "");
      if (!path) return false;
    }
    const text = t.eol === "CRLF" ? t.ta.value.replace(/\r?\n/g, "\r\n") : t.ta.value;
    try {
      await fs.write(path, text, t.encoding);
      t.path = path; t.title = basename(path); t.dirty = false;
      renderTabs(); persistSoon(); recent(path);
      toast("Đã lưu " + t.title, "ok", 1500);
      return true;
    } catch (e) {
      toast("Lưu lỗi: " + e.message, "error");
      return false;
    }
  }
  async function saveAll() { for (const t of tabs) if (t.dirty && t.path) await save(t); }
  function recent(p) { const r = store.get("notepad.recent", []).filter((x) => x !== p); r.unshift(p); store.set("notepad.recent", r.slice(0, 15)); }

  // ---------- editing helpers ----------
  function exec(cmd) { ta().focus(); document.execCommand(cmd); }
  async function paste() { ta().focus(); try { insertText(await navigator.clipboard.readText()); } catch { document.execCommand("paste"); } }
  function insertText(s) { ta().focus(); document.execCommand("insertText", false, s); }
  async function gotoLine() {
    const lines = ta().value.split("\n");
    const v = await prompt("Đi tới dòng", String(curLine()), { label: `Số dòng (1 - ${lines.length})` });
    const n = parseInt(v, 10);
    if (!n) return;
    const idx = lines.slice(0, Math.min(n, lines.length) - 1).reduce((a, l) => a + l.length + 1, 0);
    ta().focus(); ta().setSelectionRange(idx, idx);
    scrollToCaret();
    updateStatus();
  }
  function curLine() { return ta().value.slice(0, ta().selectionStart).split("\n").length; }
  function scrollToCaret() {
    const a = ta();
    const line = curLine();
    const lh = parseFloat(getComputedStyle(a).lineHeight) || 20;
    a.scrollTop = Math.max(0, (line - 5) * lh);
  }

  // ---------- find / replace ----------
  function openFind(withReplace) {
    findbar.classList.add("open");
    replWrap.style.display = withReplace ? "contents" : "none";
    const sel = ta().value.slice(ta().selectionStart, ta().selectionEnd);
    if (sel && !sel.includes("\n")) findInput.value = sel;
    findInput.focus(); findInput.select();
    countMatches();
  }
  function closeFind() { findbar.classList.remove("open"); ta().focus(); }
  const norm = (s) => (caseChk.checked ? s : s.toLowerCase());
  function countMatches() {
    const q = findInput.value;
    if (!q) return (cnt.textContent = "");
    const text = norm(ta().value), nq = norm(q);
    let n = 0, i = 0;
    while ((i = text.indexOf(nq, i)) !== -1) { n++; i += nq.length; }
    cnt.textContent = n ? `${n} kết quả` : "Không tìm thấy";
  }
  function findNext(dir) {
    const q = findInput.value;
    if (!q) return openFind(false);
    const a = ta(), text = norm(a.value), nq = norm(q);
    let i = dir > 0 ? text.indexOf(nq, a.selectionEnd) : text.lastIndexOf(nq, a.selectionStart - 1);
    if (i === -1) i = dir > 0 ? text.indexOf(nq) : text.lastIndexOf(nq);
    if (i === -1) { cnt.textContent = "Không tìm thấy"; return false; }
    a.focus(); a.setSelectionRange(i, i + q.length);
    scrollToCaret(); updateStatus();
    findInput.focus();
    return true;
  }
  function replaceOne() {
    const a = ta(), q = findInput.value;
    if (!q) return;
    const sel = a.value.slice(a.selectionStart, a.selectionEnd);
    if (norm(sel) === norm(q)) { a.focus(); document.execCommand("insertText", false, replInput.value); }
    findNext(1); countMatches();
  }
  function replaceAll() {
    const a = ta(), q = findInput.value;
    if (!q) return;
    const re = new RegExp(q.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), caseChk.checked ? "g" : "gi");
    const n = (a.value.match(re) || []).length;
    if (!n) return;
    a.focus(); a.select();
    document.execCommand("insertText", false, a.value.replace(re, () => replInput.value));
    toast(`Đã thay ${n} chỗ`, "ok", 1500); countMatches();
  }
  findInput.addEventListener("input", countMatches);
  caseChk.addEventListener("change", countMatches);
  findInput.addEventListener("keydown", (e) => {
    if (e.key === "Enter") { e.preventDefault(); findNext(e.shiftKey ? -1 : 1); }
    if (e.key === "Escape") closeFind();
  });
  replInput.addEventListener("keydown", (e) => { if (e.key === "Enter") { e.preventDefault(); replaceOne(); } if (e.key === "Escape") closeFind(); });

  // ---------- status / settings ----------
  function updateStatus() {
    if (!active) return;
    const a = ta();
    const before = a.value.slice(0, a.selectionStart);
    const line = before.split("\n").length;
    const col = a.selectionStart - before.lastIndexOf("\n");
    const selLen = a.selectionEnd - a.selectionStart;
    sbPos.textContent = `Dòng ${line}, Cột ${col}` + (selLen ? ` (đã chọn ${selLen})` : "");
    sbChars.textContent = `${a.value.length.toLocaleString()} ký tự`;
    sbZoom.textContent = settings.zoom + "%";
    sbEol.textContent = active.eol === "CRLF" ? "Windows (CRLF)" : "Unix (LF)";
    sbEnc.textContent = { "utf-8": "UTF-8", "utf-8-bom": "UTF-8 with BOM", "utf-16le": "UTF-16 LE", "utf-16be": "UTF-16 BE", "windows-1252": "ANSI" }[active.encoding] || active.encoding;
  }
  function applySettings() {
    for (const t of tabs) {
      t.ta.classList.toggle("wrap", settings.wrap);
      t.ta.setAttribute("wrap", settings.wrap ? "soft" : "off");
      t.ta.style.fontSize = (14 * settings.zoom) / 100 + "px";
    }
    status.style.display = settings.status ? "" : "none";
    store.set("notepad.settings", settings);
    updateStatus();
  }
  function setZoom(z) { settings.zoom = Math.max(30, Math.min(400, z)); applySettings(); }
  function toggleEol() { active.eol = active.eol === "CRLF" ? "LF" : "CRLF"; active.dirty = true; renderTabs(); updateStatus(); }
  function pickEncoding(anchor) {
    const set = (e) => () => { active.encoding = e; active.dirty = true; renderTabs(); updateStatus(); };
    dropdown(anchor, [
      { label: "UTF-8", action: set("utf-8") }, { label: "UTF-8 with BOM", action: set("utf-8-bom") },
      { label: "UTF-16 LE", action: set("utf-16le") }, { label: "UTF-16 BE", action: set("utf-16be") }, { label: "ANSI (Windows-1252)", action: set("windows-1252") },
    ]);
  }

  // ---------- session persistence ----------
  let persistTimer = null;
  function persistSoon() {
    clearTimeout(persistTimer);
    persistTimer = setTimeout(() => {
      store.set("notepad.tabs", tabs.map((t) => ({ path: t.path, title: t.title, encoding: t.encoding, eol: t.eol, dirty: t.dirty, content: t.dirty || !t.path ? t.ta.value : undefined })));
      store.set("notepad.active", tabs.indexOf(active));
    }, 400);
  }
  window.addEventListener("beforeunload", () => { clearTimeout(persistTimer); store.set("notepad.tabs", tabs.map((t) => ({ path: t.path, title: t.title, encoding: t.encoding, eol: t.eol, dirty: t.dirty, content: t.dirty || !t.path ? t.ta.value : undefined }))); });

  async function restore() {
    const saved = store.get("notepad.tabs", []);
    for (const s of saved) {
      if (s.path && !s.dirty) {
        try {
          const r = await fs.read(s.path);
          if (!r.binary) { newTab({ path: s.path, content: r.content.replace(/\r\n/g, "\n"), encoding: r.encoding, eol: r.eol }); continue; }
        } catch { /* file gone */ }
        continue;
      }
      newTab({ ...s, content: s.content || "" });
    }
    if (!tabs.length) newTab();
    const ai = store.get("notepad.active", 0);
    activate(tabs[Math.min(Math.max(ai, 0), tabs.length - 1)]);
  }

  // ---------- shortcuts ----------
  root.addEventListener("keydown", (e) => {
    const k = e.key.toLowerCase();
    const c = e.ctrlKey || e.metaKey;
    const map = [
      [c && !e.shiftKey && k === "n", () => newTab()],
      [c && k === "o", () => openDialog()],
      [c && e.altKey && k === "s", () => saveAll()],
      [c && e.shiftKey && k === "s", () => save(active, true)],
      [c && !e.shiftKey && !e.altKey && k === "s", () => save(active)],
      [c && k === "w", () => closeTab(active)],
      [c && k === "f", () => openFind(false)],
      [c && k === "h", () => openFind(true)],
      [c && k === "g", () => gotoLine()],
      [c && (k === "=" || k === "+"), () => setZoom(settings.zoom + 10)],
      [c && k === "-", () => setZoom(settings.zoom - 10)],
      [c && k === "0", () => setZoom(100)],
      [k === "f3", () => findNext(e.shiftKey ? -1 : 1)],
      [k === "f5", () => insertText(new Date().toLocaleString())],
      [c && k === "tab", () => { const i = tabs.indexOf(active); activate(tabs[(i + (e.shiftKey ? -1 : 1) + tabs.length) % tabs.length]); }],
    ];
    for (const [cond, fn] of map) if (cond) { e.preventDefault(); e.stopPropagation(); fn(); return; }
  });
  root.addEventListener("wheel", (e) => { if (e.ctrlKey) { e.preventDefault(); setZoom(settings.zoom + (e.deltaY < 0 ? 10 : -10)); } }, { passive: false });

  await restore();
  return {
    openPath,
    onShow() { setTimeout(() => ta()?.focus(), 0); },
  };
}
