// Code: VS Code-like editor — explorer, search, source control, Monaco tabs, integrated terminal,
// quick open (Ctrl+P), command palette (Ctrl+Shift+P).
import {
  fs, git, h, store, toast, prompt, confirmBox, pickFolder, pickFile, contextMenu, splitter, basename, dirname, join,
  extname, bus, copyText, fuzzy, token, esc, getConfig, api,
} from "../core.js";
import { loadMonaco, languageFor } from "../monaco.js";
import { renderMarkdown } from "../markdown.js";
import { renderMermaid, renderMermaidBlocks } from "../mermaid.js";

const IMG_EXT = new Set(["png", "jpg", "jpeg", "gif", "bmp", "webp", "svg", "ico", "avif"]);
import { currentView } from "../main.js";

const FT = { js: "js", jsx: "js", mjs: "js", cjs: "js", ts: "ts", tsx: "ts", rs: "rs", go: "go", py: "py", json: "json", html: "html", htm: "html", vue: "html", css: "css", scss: "css", less: "css", md: "md", sql: "sql", java: "java", kt: "java", php: "php", c: "c", h: "c", cpp: "c", hpp: "c", cs: "cs", sh: "sh", ps1: "sh", bat: "sh", xml: "xml", yml: "yml", yaml: "yml", toml: "yml", png: "img", jpg: "img", jpeg: "img", gif: "img", svg: "img", ico: "img" };
const ftIcon = (name) => { const e = extname(name); const c = FT[e] || "txt"; return h("span", { class: "ic ft-" + c }, e === "json" ? "{}" : c === "img" ? "▣" : c === "txt" ? "≡" : e.slice(0, 2).toUpperCase() || "≡"); };
const I = (d) => `<svg viewBox="0 0 24 24">${d}</svg>`;

export async function mount(el) {
  const monaco = await loadMonaco();
  const root = h("div", { class: "code-root" });
  el.append(root);

  // ---------- layout ----------
  const sideTabs = h("div", { class: "code-sidetabs" });
  const paneExplorer = h("div", { class: "code-pane" });
  const paneSearch = h("div", { class: "code-pane" });
  const paneScm = h("div", { class: "code-pane" });
  const side = h("div", { class: "code-side" }, sideTabs, paneExplorer, paneSearch, paneScm);
  const tabsBar = h("div", { class: "tabs" });
  const crumb = h("div", { class: "breadcrumb" });
  const editorHost = h("div", { class: "editor-host" });
  const monacoEl = h("div", { style: { position: "absolute", inset: "0" } });
  const diffEl = h("div", { style: { position: "absolute", inset: "0", display: "none" } });
  const htmlEl = h("div", { class: "html-view", style: { display: "none" } });
  const welcome = h("div", { class: "welcome" });
  editorHost.append(monacoEl, diffEl, htmlEl, welcome);
  const editorWrap = h("div", { class: "code-editor-wrap" }, tabsBar, crumb, editorHost);
  const termTabs = h("div", { class: "term-tabs" });
  const termHost = h("div", { class: "term-host" });
  const panel = h("div", { class: "panel" },
    h("div", { class: "panel-head" }, h("button", { class: "ptab active" }, "Terminal"), termTabs, h("span", { class: "tb-spacer" }),
      h("button", { class: "icon-btn", title: "Terminal mới", html: I('<path d="M12 5v14M5 12h14"/>'), onclick: () => newTerminal() }),
      h("button", { class: "icon-btn", title: "Đóng terminal", html: I('<path d="M5 7h14M10 11v6M14 11v6M6 7l1 13h10l1-13M9 7V4h6v3"/>'), onclick: () => killTerminal(activeTerm) }),
      h("button", { class: "icon-btn", title: "Ẩn panel (Ctrl+`)", html: I('<path d="M6 9l6 6 6-6"/>'), onclick: () => togglePanel(false) })),
    termHost);
  const hsplit = h("div", { class: "hsplit" });
  const center = h("div", { class: "code-center" }, editorWrap, hsplit, panel);
  const vsplit = h("div", { class: "vsplit" });
  const sbBranch = h("div", { class: "sb click", title: "Mở trong Git", onclick: () => state.root && bus.emit("open-in-git", state.root) });
  const sbErrors = h("div", { class: "sb" });
  const sbPos = h("div", { class: "sb click", title: "Đi tới dòng", onclick: () => runEditorAction("editor.action.gotoLine") });
  const sbIndent = h("div", { class: "sb" });
  const sbEnc = h("div", { class: "sb" });
  const sbEol = h("div", { class: "sb click", title: "Đổi CRLF/LF", onclick: () => toggleEol() });
  const sbLang = h("div", { class: "sb click", title: "Đổi ngôn ngữ", onclick: () => pickLanguage() });
  // Auto save (like VS Code files.autoSave): off | afterDelay | onFocusChange. Untitled files are never auto saved.
  const AUTO_MODES = { off: "Auto Save: Off", afterDelay: "Auto Save: After delay", onFocusChange: "Auto Save: On focus change" };
  let autoSave = store.get("code.autoSave", "afterDelay");
  const AUTO_DELAY = 1000;
  const sbAuto = h("div", { class: "sb click", title: "Click to change auto save (Off / After delay / On focus change)", onclick: () => cycleAutoSave() });
  const statusbar = h("div", { class: "statusbar" }, sbBranch, sbErrors, h("div", { class: "grow" }), sbAuto, sbPos, sbIndent, sbEnc, sbEol, sbLang,
    h("div", { class: "sb click", title: "Terminal (Ctrl+`)", onclick: () => togglePanel() }, "⌨"));
  root.append(h("div", { class: "code-main" }, side, vsplit, center), statusbar);
  splitter(vsplit, side, { key: "code.side", min: 160, max: 700 });
  splitter(hsplit, panel, { vertical: true, invert: true, key: "code.panel", min: 80, max: 900 });

  const state = { root: null, expanded: new Set(), tabs: [], active: null, sel: null, branch: "" };
  const settings = store.get("code.settings", { fontSize: 14, wordWrap: "off", minimap: true });

  // ---------- Monaco ----------
  const editorOpts = () => ({
    fontFamily: "Cascadia Code, JetBrains Mono, Consolas, monospace", fontSize: settings.fontSize, fontLigatures: true,
    minimap: { enabled: settings.minimap }, wordWrap: settings.wordWrap, automaticLayout: true, smoothScrolling: true,
    renderWhitespace: "selection", bracketPairColorization: { enabled: true }, guides: { bracketPairs: true },
    scrollBeyondLastLine: true, cursorBlinking: "smooth", stickyScroll: { enabled: true }, tabSize: 4, detectIndentation: true,
  });
  const theme = () => (document.documentElement.dataset.theme === "light" ? "vs" : "vs-dark");
  monaco.editor.setTheme(theme());
  bus.on("theme", () => { monaco.editor.setTheme(theme()); termTheme(); });
  const editor = monaco.editor.create(monacoEl, { ...editorOpts(), model: null });
  const diffEditor = monaco.editor.createDiffEditor(diffEl, { ...editorOpts(), readOnly: true, renderSideBySide: true, originalEditable: false });
  const K = monaco.KeyMod, KC = monaco.KeyCode;
  editor.addCommand(K.CtrlCmd | KC.KeyS, () => save(state.active));
  editor.addCommand(K.CtrlCmd | K.Alt | KC.KeyS, () => saveAll());
  editor.addCommand(K.CtrlCmd | KC.KeyP, () => quickOpen());
  editor.addCommand(K.CtrlCmd | K.Shift | KC.KeyP, () => palette());
  editor.addCommand(K.CtrlCmd | K.Shift | KC.KeyF, () => showPane("search"));
  editor.addCommand(K.CtrlCmd | K.Shift | KC.KeyE, () => showPane("explorer"));
  editor.addCommand(K.CtrlCmd | K.Shift | KC.KeyG, () => showPane("scm"));
  editor.addCommand(K.CtrlCmd | KC.KeyB, () => toggleSide());
  editor.addCommand(K.CtrlCmd | KC.Backquote, () => togglePanel());
  editor.addCommand(K.CtrlCmd | KC.KeyW, () => closeTab(state.active));
  editor.addCommand(K.CtrlCmd | KC.KeyN, () => newUntitled());
  editor.addCommand(K.CtrlCmd | KC.KeyO, () => openFileDialog());
  editor.addCommand(K.CtrlCmd | KC.Tab, () => cycleTab(1));
  editor.addCommand(K.CtrlCmd | K.Shift | KC.Tab, () => cycleTab(-1));
  for (let i = 0; i <= 9; i++) editor.addCommand(K.CtrlCmd | (KC.Digit0 + i), () => import("../main.js").then((m) => m.order[(i + 9) % 10] && m.show(m.order[(i + 9) % 10])));
  renderAutoSave();
  editor.onDidBlurEditorText(() => autoSaveOnBlur());
  window.addEventListener("blur", () => { flushAutoSave(); autoSaveOnBlur(); });
  editor.onDidChangeCursorPosition(updateStatus);
  editor.onDidChangeCursorSelection(updateStatus);
  monaco.editor.onDidChangeMarkers(() => updateStatus());

  // ---------- side panes ----------
  const panes = { explorer: paneExplorer, search: paneSearch, scm: paneScm };
  const paneNames = { explorer: "Explorer", search: "Search", scm: "Source Control" };
  for (const k of Object.keys(panes)) sideTabs.append(h("button", { "data-pane": k, onclick: () => showPane(k) }, paneNames[k]));
  function showPane(k) {
    if (side.style.display === "none") toggleSide(true);
    sideTabs.querySelectorAll("button").forEach((b) => b.classList.toggle("active", b.dataset.pane === k));
    Object.entries(panes).forEach(([n, p]) => p.classList.toggle("active", n === k));
    store.set("code.pane", k);
    if (k === "search") setTimeout(() => searchInput.focus(), 0);
    if (k === "scm") refreshScm();
  }
  function toggleSide(force) {
    const show = force ?? side.style.display === "none";
    side.style.display = show ? "" : "none";
    vsplit.style.display = show ? "" : "none";
  }

  // ---------- explorer ----------
  const explorerTitle = h("span", { class: "grow" }, "Chưa mở thư mục");
  const tree = h("div", { class: "tree", tabindex: "0" });
  paneExplorer.append(
    h("div", { class: "side-title" }, explorerTitle,
      h("button", { class: "icon-btn", title: "File mới", html: I('<path d="M6 3h8l4 4v14H6zM12 11v6M9 14h6"/>'), onclick: () => createIn(selectedDir(), false) }),
      h("button", { class: "icon-btn", title: "Thư mục mới", html: I('<path d="M3 6h6l2 2h10v11H3zM12 11v6M9 14h6"/>'), onclick: () => createIn(selectedDir(), true) }),
      h("button", { class: "icon-btn", title: "Làm mới", html: I('<path d="M20 11a8 8 0 1 0-2.3 5.7M20 5v6h-6"/>'), onclick: () => renderTree() }),
      h("button", { class: "icon-btn", title: "Thu gọn tất cả", html: I('<path d="M7 9l5-5 5 5M7 15l5 5 5-5"/>'), onclick: () => { state.expanded.clear(); renderTree(); } }),
      h("button", { class: "icon-btn", title: "Mở thư mục…", html: I('<path d="M3 6h6l2 2h10v11H3z"/>'), onclick: () => openFolderDialog() })),
    tree);
  const dirCache = new Map();
  async function listDir(p, force) {
    if (!force && dirCache.has(p)) return dirCache.get(p);
    const r = await fs.list(p).catch(() => ({ entries: [] }));
    dirCache.set(p, r.entries);
    return r.entries;
  }
  function selectedDir() {
    if (!state.root) return null;
    if (!state.sel) return state.root;
    return state.sel.dir ? state.sel.path : dirname(state.sel.path);
  }
  async function renderTree(force = true) {
    if (force) dirCache.clear();
    if (!state.root) {
      tree.replaceChildren(h("div", { class: "empty" }, h("p", {}, "Chưa mở thư mục nào."), h("button", { class: "btn primary", onclick: () => openFolderDialog() }, "Mở thư mục")));
      return;
    }
    const rows = [];
    const walk = async (dir, depth) => {
      for (const e of await listDir(dir)) {
        rows.push({ e, depth });
        if (e.dir && state.expanded.has(e.path)) await walk(e.path, depth + 1);
      }
    };
    await walk(state.root, 0);
    const dirtySet = new Set(state.tabs.filter((t) => t.dirty).map((t) => t.path));
    tree.replaceChildren(...rows.map(({ e, depth }) => {
      const row = h("div", { class: "tree-row" + (state.sel?.path === e.path ? " sel" : "") + (dirtySet.has(e.path) ? " dirty" : ""), style: { paddingLeft: 8 + depth * 14 + "px" }, title: e.path },
        h("span", { class: "tw" }, e.dir ? (state.expanded.has(e.path) ? "▾" : "▸") : ""),
        e.dir ? h("span", { class: "ic ft-dir" }, "▰") : ftIcon(e.name),
        h("span", { class: "nm" }, e.name));
      row.onclick = () => {
        state.sel = e;
        if (e.dir) { state.expanded.has(e.path) ? state.expanded.delete(e.path) : state.expanded.add(e.path); saveSession(); renderTree(false); }
        else { openFile(e.path, undefined, { preview: true }); renderTree(false); }
      };
      row.ondblclick = () => { if (!e.dir) openFile(e.path); };
      row.oncontextmenu = (ev) => { state.sel = e; renderTree(false); entryMenu(ev, e); };
      return row;
    }));
  }
  tree.oncontextmenu = (ev) => { if (ev.target === tree && state.root) entryMenu(ev, { path: state.root, dir: true, name: basename(state.root) }); };
  function entryMenu(ev, e) {
    const dir = e.dir ? e.path : dirname(e.path);
    contextMenu(ev, [
      { label: "File mới…", action: () => createIn(dir, false) },
      { label: "Thư mục mới…", action: () => createIn(dir, true) },
      "-",
      !e.dir && { label: "Mở", action: () => openFile(e.path) },
      { label: "Mở Terminal tại đây", action: () => newTerminal(dir) },
      e.dir && { label: "Mở trong Git", action: () => bus.emit("open-in-git", e.path) },
      { label: e.dir ? "Mở trong Arke" : "Mở thư mục chứa trong Arke", action: () => bus.emit("open-in-arke", e.path) },
      !e.dir && { label: "Git: Lịch sử file", action: () => bus.emit("git-file-history", e.path, "history") },
      !e.dir && { label: "Git: Blame", action: () => bus.emit("git-file-history", e.path, "blame") },
      "-",
      { label: "Copy đường dẫn", action: () => copyText(e.path) },
      { label: "Copy đường dẫn tương đối", action: () => copyText(relPath(e.path)) },
      "-",
      e.path !== state.root && { label: "Đổi tên…", hint: "F2", action: () => renameEntry(e) },
      e.path !== state.root && { label: "Xoá", hint: "Del", danger: true, action: () => deleteEntry(e) },
    ]);
  }
  tree.addEventListener("keydown", (ev) => {
    if (!state.sel || state.sel.path === state.root) return;
    if (ev.key === "F2") { ev.preventDefault(); renameEntry(state.sel); }
    if (ev.key === "Delete") { ev.preventDefault(); deleteEntry(state.sel); }
  });
  const relPath = (p) => (state.root && p.toLowerCase().startsWith(state.root.toLowerCase()) ? p.slice(state.root.length).replace(/^[\\/]/, "").replace(/\\/g, "/") : p);
  async function createIn(dir, isDir) {
    if (!dir) return openFolderDialog();
    const name = await prompt(isDir ? "Thư mục mới" : "File mới", "", { label: "Tên (có thể gồm thư mục con, vd: src/app.js)" });
    if (!name) return;
    const p = join(dir, name.replace(/\//g, "\\"));
    try {
      await fs.create(p, isDir);
      state.expanded.add(dir);
      await renderTree();
      if (!isDir) openFile(p);
    } catch (e) { toast(e.message, "error"); }
  }
  async function renameEntry(e) {
    const name = await prompt("Đổi tên", e.name || basename(e.path));
    if (!name || name === basename(e.path)) return;
    const to = join(dirname(e.path), name);
    try {
      await fs.rename(e.path, to);
      for (const t of state.tabs) {
        if (t.path && (t.path === e.path || t.path.startsWith(e.path + "\\") || t.path.startsWith(e.path + "/"))) {
          t.path = to + t.path.slice(e.path.length);
          t.name = basename(t.path);
        }
      }
      renderTabs(); renderTree();
    } catch (err) { toast(err.message, "error"); }
  }
  async function deleteEntry(e) {
    if (!(await confirmBox("Xoá", `Xoá vĩnh viễn "${e.name || basename(e.path)}"${e.dir ? " và toàn bộ nội dung" : ""}?\nKhông thể hoàn tác.`, "Xoá", true))) return;
    try {
      await fs.remove(e.path);
      for (const t of [...state.tabs]) if (t.path && t.path.startsWith(e.path)) closeTab(t, true);
      state.sel = null;
      renderTree();
    } catch (err) { toast(err.message, "error"); }
  }

  // ---------- folders ----------
  async function openFolder(dir, { restore = false } = {}) {
    if (!dir) return;
    const st = await fs.stat(dir);
    if (!st.exists || !st.dir) return toast("Thư mục không tồn tại: " + dir, "error");
    state.root = dir.replace(/[\\/]+$/, "") || dir;
    if (!restore) state.expanded.clear();
    explorerTitle.textContent = basename(state.root);
    explorerTitle.title = state.root;
    const rec = store.get("code.recent", []).filter((x) => x !== state.root);
    rec.unshift(state.root);
    store.set("code.recent", rec.slice(0, 12));
    fileIndex = null;
    saveSession();
    renderTree();
    refreshBranch();
    renderWelcome();
    showPane(store.get("code.pane", "explorer"));
  }
  async function openFolderDialog() { const d = await pickFolder("Mở thư mục", state.root || ""); if (d) openFolder(d); }
  async function openFileDialog() { const f = await pickFile("Mở file", state.root || ""); if (f) openFile(f); }
  async function refreshBranch() {
    state.branch = "";
    if (state.root) {
      const r = await git(state.root, ["rev-parse", "--abbrev-ref", "HEAD"], { allowFail: true }).catch(() => null);
      if (r && r.code === 0) state.branch = r.stdout.trim();
    }
    sbBranch.textContent = state.branch ? "⎇ " + state.branch : state.root ? basename(state.root) : "Chưa mở thư mục";
  }

  // ---------- tabs / files ----------
  function tabFor(path) { return state.tabs.find((t) => t.path && t.path.toLowerCase() === path.toLowerCase()); }
  const opening = new Map(); // path -> pending load, so a click + double-click opens one tab
  async function openFile(path, line, opts = {}) {
    const key = path.toLowerCase();
    while (opening.has(key)) await opening.get(key);
    const p = openFileInner(path, line, opts);
    opening.set(key, p.catch(() => {}));
    try { return await p; } finally { opening.delete(key); }
  }
  async function openFileInner(path, line, { preview = false } = {}) {
    let t = tabFor(path);
    if (!t && IMG_EXT.has(extname(path))) {
      t = { path, name: basename(path), html: true, preview, render: () => h("div", { class: "img-view" },
        h("img", { src: "/api/fs/raw?" + new URLSearchParams({ path, token: token() }), onload: (e) => { e.target.parentElement.querySelector(".img-info").textContent = `${e.target.naturalWidth} × ${e.target.naturalHeight}`; } }),
        h("div", { class: "img-info muted" })) };
      const prev = state.tabs.find((x) => x.preview && !x.dirty);
      if (preview && prev) { state.tabs.splice(state.tabs.indexOf(prev), 1, t); disposeTab(prev); } else state.tabs.push(t);
    }
    if (!t) {
      let r;
      try { r = await fs.read(path); } catch (e) { return toast(e.message, "error"); }
      if (r.binary) return toast("File nhị phân — không mở được trong editor", "error");
      // A new preview replaces the current preview tab. Dispose that one first: it may own a
      // model this file would otherwise pick up from getModel() just before it is disposed.
      const prev = preview ? state.tabs.find((x) => x.preview && !x.dirty) : null;
      const at = prev ? state.tabs.indexOf(prev) : -1;
      if (prev) disposeTab(prev);
      const uri = monaco.Uri.file(path);
      let model = monaco.editor.getModel(uri);
      if (!model || model.isDisposed()) model = monaco.editor.createModel(r.content, languageFor(monaco, path), uri);
      t = { path, name: basename(path), model, encoding: r.encoding, mtime: r.mtime, dirty: false, saved: model.getAlternativeVersionId(), preview };
      model.onDidChangeContent(() => { t.dirty = model.getAlternativeVersionId() !== t.saved; t.preview = false; renderTabs(); persistDirtySoon(); bus.emit("code-model-changed", t); scheduleAutoSave(t); });
      if (prev) state.tabs.splice(at, 1, t);
      else state.tabs.push(t);
    } else if (!preview) t.preview = false;
    activate(t);
    if (t.html) return saveSession();
    if (line) { editor.revealLineInCenter(line); editor.setPosition({ lineNumber: line, column: 1 }); }
    if (!preview || line) editor.focus();
    saveSession();
    updateGutter(t);
  }
  // git gutter: added / modified / deleted markers vs HEAD, refreshed on open and save
  async function updateGutter(t) {
    if (!t?.model || !t.path) return;
    // ranges computed in Rust: [kind 0 add | 1 modify | 2 delete, start line, count]
    const r = await api("/git/gutter", { body: { path: t.path } }).catch(() => null);
    const decos = [];
    for (const [kind, start, n] of r?.ranges || []) {
      if (kind === 2) decos.push({ range: new monaco.Range(start, 1, start, 1), options: { linesDecorationsClassName: "gg-del", overviewRuler: { color: "#e5534b", position: 1 } } });
      else decos.push({ range: new monaco.Range(start, 1, start + n - 1, 1), options: { isWholeLine: true, linesDecorationsClassName: kind === 0 ? "gg-add" : "gg-mod", overviewRuler: { color: kind === 0 ? "#5fb760" : "#4f8cff", position: 1 } } });
    }
    if (t.model.isDisposed()) return;
    t.gutterIds = t.model.deltaDecorations(t.gutterIds || [], decos);
  }
  function openMarkdownPreview(src) {
    if (!src?.model) return;
    const id = "md:" + (src.path || src.name);
    let t = state.tabs.find((x) => x.id === id);
    if (!t) {
      t = { id, name: "Preview " + src.name, html: true, src, render: () => {
        const el = h("div", { class: "md-view", html: t.lastHtml || "" });
        const text = src.model.getValue();
        // .mmd files preview as one diagram; Markdown previews draw their ```mermaid blocks.
        const job = /^(mmd|mermaid)$/.test(extname(src.path || src.name))
          ? renderMermaid(text).then((svg) => `<div class="mermaid-block">${svg}</div>`, (e) => `<div class="mermaid-block error">Mermaid: ${esc(e.message || String(e))}</div>`)
          : renderMarkdown(text);
        job.then(async (html) => { el.innerHTML = html; await renderMermaidBlocks(el); t.lastHtml = el.innerHTML; }).catch((e) => { el.textContent = e.message; });
        return el;
      } };
      let timer = 0;
      const sub = src.model.onDidChangeContent(() => { clearTimeout(timer); timer = setTimeout(() => { if (state.active === t) activate(t, true); }, 150); });
      t.dispose = () => sub.dispose();
      state.tabs.splice(state.tabs.indexOf(src) + 1, 0, t);
    }
    activate(t);
  }
  let untitledSeq = 0;
  function newUntitled(content = "", title = "") {
    const name = title || `Untitled-${++untitledSeq}`;
    const model = monaco.editor.createModel(content, "plaintext");
    const t = { path: null, name, model, encoding: "utf-8", dirty: content.length > 0, saved: model.getAlternativeVersionId() };
    model.onDidChangeContent(() => { t.dirty = model.getValueLength() > 0; renderTabs(); });
    state.tabs.push(t);
    activate(t);
    editor.focus();
  }
  function openDiffTab(title, original, modified, path) {
    const id = "diff:" + title;
    let t = state.tabs.find((x) => x.id === id);
    const lang = languageFor(monaco, path || title);
    if (t) { t.orig.setValue(original); t.mod.setValue(modified); }
    else {
      t = { id, name: title, diff: true, orig: monaco.editor.createModel(original, lang), mod: monaco.editor.createModel(modified, lang), path: null, srcPath: path };
      state.tabs.push(t);
    }
    activate(t);
  }
  function activate(t, keepScroll = false) {
    if (state.active && !state.active.diff && !state.active.html && state.active.model) state.active.view = editor.saveViewState();
    state.active = t;
    welcome.style.display = t ? "none" : "";
    htmlEl.style.display = t?.html ? "" : "none";
    if (!t) { editor.setModel(null); monacoEl.style.display = ""; diffEl.style.display = "none"; }
    else if (t.html) {
      monacoEl.style.display = "none"; diffEl.style.display = "none";
      const top = htmlEl.scrollTop;
      htmlEl.replaceChildren(t.render());
      if (keepScroll) htmlEl.scrollTop = top;
    } else if (t.diff) {
      monacoEl.style.display = "none"; diffEl.style.display = "";
      diffEditor.setModel({ original: t.orig, modified: t.mod });
    } else {
      diffEl.style.display = "none"; monacoEl.style.display = "";
      editor.setModel(t.model);
      if (t.view) editor.restoreViewState(t.view);
    }
    crumb.replaceChildren(t ? (t.path ? relPath(t.path).split("/").join("  ›  ") : t.name) : "",
      ...(t?.model && /^(md|markdown|mmd|mermaid)$/.test(extname(t.path || t.name)) ? [h("button", { class: "crumb-btn", title: "Mở preview (Ctrl+Shift+V)", onclick: () => openMarkdownPreview(t) }, "⧉ Preview")] : []));
    renderTabs(); updateStatus();
  }
  function renderTabs() {
    tabsBar.replaceChildren(...state.tabs.map((t) => {
      const el = h("div", { class: "tab" + (t === state.active ? " active" : "") + (t.dirty ? " dirty" : ""), title: t.path || t.name, draggable: "true" },
        t.diff ? h("span", { class: "tab-ic", style: { color: "var(--purple)" } }, "±") : t.id?.startsWith("md:") ? h("span", { class: "tab-ic ft-md" }, "⧉") : ftIcon(t.name),
        h("span", { class: "tab-name", style: t.preview ? { fontStyle: "italic" } : null }, t.name),
        h("span", { class: "tab-x", onclick: (e) => { e.stopPropagation(); closeTab(t); } }, "✕"));
      el.onclick = () => activate(t);
      el.ondblclick = () => { t.preview = false; renderTabs(); };
      el.onauxclick = (e) => { if (e.button === 1) closeTab(t); };
      el.oncontextmenu = (e) => contextMenu(e, [
        { label: "Đóng", hint: "Ctrl+W", action: () => closeTab(t) },
        { label: "Đóng các tab khác", action: () => state.tabs.filter((x) => x !== t).forEach((x) => closeTab(x)) },
        { label: "Đóng tất cả", action: () => [...state.tabs].forEach((x) => closeTab(x)) },
        "-",
        t.path && { label: "Copy đường dẫn", action: () => copyText(t.path) },
        t.path && { label: "Hiện trong Explorer", action: () => revealInTree(t.path) },
        t.path && { label: "Git: Lịch sử file", action: () => bus.emit("git-file-history", t.path, "history") },
      ]);
      el.ondragstart = (e) => { e.dataTransfer.setData("text/tab", String(state.tabs.indexOf(t))); };
      el.ondragover = (e) => e.preventDefault();
      el.ondrop = (e) => { const from = +e.dataTransfer.getData("text/tab"); const to = state.tabs.indexOf(t); if (from === to || isNaN(from)) return; const [m] = state.tabs.splice(from, 1); state.tabs.splice(to, 0, m); renderTabs(); };
      return el;
    }));
    tabsBar.querySelector(".tab.active")?.scrollIntoView({ block: "nearest", inline: "nearest" });
    const dirtyNow = state.tabs.some((t) => t.dirty);
    tree.querySelectorAll(".tree-row").forEach((r) => r.classList.toggle("dirty", dirtyNow && state.tabs.some((t) => t.dirty && t.path === r.title)));
  }
  function disposeTab(t) {
    if (t.diff) { t.orig.dispose(); t.mod.dispose(); } else if (t.html) t.dispose?.(); else t.model?.dispose();
    for (const x of [...state.tabs]) if (x.src === t) closeTab(x); // its markdown preview
  }
  async function closeTab(t, force = false) {
    if (!t) return;
    if (t.dirty && !force) {
      const r = await import("../core.js").then((m) => m.modal({ title: "Code", body: `Lưu thay đổi của "${t.name}"?`, buttons: [{ label: "Huỷ", value: "cancel" }, { label: "Không lưu", value: "no" }, { label: "Lưu", value: "yes", primary: true }] }));
      if (!r || r === "cancel") return;
      if (r === "yes" && !(await save(t))) return;
    }
    const i = state.tabs.indexOf(t);
    if (i < 0) return;
    state.tabs.splice(i, 1);
    if (state.active === t) activate(state.tabs[Math.min(i, state.tabs.length - 1)] || null);
    else renderTabs();
    disposeTab(t);
    saveSession(); persistDirtySoon();
  }
  function cycleTab(d) {
    if (!state.tabs.length) return;
    const i = state.tabs.indexOf(state.active);
    activate(state.tabs[(i + d + state.tabs.length) % state.tabs.length]);
  }
  async function save(t) {
    if (!t || t.diff || t.html) return false;
    if (!t.path) {
      const p = await import("../core.js").then((m) => m.pickSave(t.name + ".txt", state.root ? join(state.root, t.name + ".txt") : ""));
      if (!p) return false;
      t.path = p; t.name = basename(p);
      monaco.editor.setModelLanguage(t.model, languageFor(monaco, p));
    }
    try {
      const r = await fs.write(t.path, t.model.getValue(), t.encoding);
      t.saved = t.model.getAlternativeVersionId(); t.dirty = false; t.mtime = r.mtime; t.preview = false;
      renderTabs(); saveSession(); persistDirtySoon(); updateGutter(t);
      if (state.root && t.path.startsWith(state.root)) { dirCache.delete(dirname(t.path)); refreshScmSoon(); }
      return true;
    } catch (e) { toast("Lưu lỗi: " + e.message, "error"); return false; }
  }
  async function saveAll() { for (const t of state.tabs) if (t.dirty) await save(t); }
  function renderAutoSave() { sbAuto.textContent = autoSave === "off" ? "Auto Save: Off" : autoSave === "afterDelay" ? "● Auto Save" : "● Auto Save (focus)"; sbAuto.classList.toggle("on", autoSave !== "off"); sbAuto.title = AUTO_MODES[autoSave] + " (click to change)"; }
  function cycleAutoSave() {
    const order = ["off", "afterDelay", "onFocusChange"];
    autoSave = order[(order.indexOf(autoSave) + 1) % order.length];
    store.set("code.autoSave", autoSave);
    renderAutoSave();
    toast(AUTO_MODES[autoSave], "ok");
    if (autoSave === "afterDelay") for (const t of state.tabs) scheduleAutoSave(t);
  }
  const autoTimers = new Map();
  function scheduleAutoSave(t) {
    if (autoSave !== "afterDelay" || !t?.path || !t.dirty) return;
    clearTimeout(autoTimers.get(t));
    autoTimers.set(t, setTimeout(() => { autoTimers.delete(t); if (t.dirty && state.tabs.includes(t)) save(t); }, AUTO_DELAY));
  }
  /** Saves at once whatever "after delay" was still waiting to save. */
  function flushAutoSave() { for (const [t, h] of autoTimers) { clearTimeout(h); autoTimers.delete(t); if (t.dirty && state.tabs.includes(t)) save(t); } }
  async function autoSaveOnBlur() {
    if (autoSave !== "onFocusChange") return;
    for (const t of state.tabs) if (t.dirty && t.path) await save(t);
  }
  async function revealInTree(p) {
    if (!state.root || !p.toLowerCase().startsWith(state.root.toLowerCase())) return;
    let d = dirname(p);
    while (d.length > state.root.length) { state.expanded.add(d); d = dirname(d); }
    state.sel = { path: p, dir: false, name: basename(p) };
    showPane("explorer");
    await renderTree(false);
    tree.querySelector(".tree-row.sel")?.scrollIntoView({ block: "center" });
  }

  // reload files changed on disk (when not dirty)
  async function checkExternalChanges() {
    for (const t of state.tabs) {
      if (!t.path || t.diff || t.html || t.dirty) continue;
      const s = await fs.stat(t.path).catch(() => null);
      if (s && s.exists && s.mtime && t.mtime && s.mtime !== t.mtime) {
        const r = await fs.read(t.path).catch(() => null);
        if (r && !r.binary) { t.model.setValue(r.content); t.saved = t.model.getAlternativeVersionId(); t.dirty = false; t.mtime = r.mtime; }
      }
    }
    renderTabs();
  }

  // ---------- status ----------
  function updateStatus() {
    const t = state.active;
    const m = t && !t.diff ? t.model : null;
    if (!m) { sbPos.textContent = ""; sbIndent.textContent = ""; sbEnc.textContent = ""; sbEol.textContent = ""; sbLang.textContent = t?.diff ? "Diff" : ""; sbErrors.textContent = ""; return; }
    const p = editor.getPosition();
    const sel = editor.getSelection();
    const selLen = sel && !sel.isEmpty() ? m.getValueInRange(sel).length : 0;
    sbPos.textContent = p ? `Ln ${p.lineNumber}, Col ${p.column}` + (selLen ? ` (${selLen} selected)` : "") : "";
    const o = m.getOptions();
    sbIndent.textContent = o.insertSpaces ? `Spaces: ${o.tabSize}` : `Tab Size: ${o.tabSize}`;
    sbEnc.textContent = { "utf-8": "UTF-8", "utf-8-bom": "UTF-8 with BOM", "utf-16le": "UTF-16 LE", "utf-16be": "UTF-16 BE", "windows-1252": "Windows 1252" }[t.encoding] || t.encoding;
    sbEol.textContent = m.getEOL() === "\r\n" ? "CRLF" : "LF";
    const lang = monaco.languages.getLanguages().find((l) => l.id === m.getLanguageId());
    sbLang.textContent = lang?.aliases?.[0] || m.getLanguageId();
    const marks = monaco.editor.getModelMarkers({ resource: m.uri });
    const errs = marks.filter((x) => x.severity === monaco.MarkerSeverity.Error).length;
    const warns = marks.filter((x) => x.severity === monaco.MarkerSeverity.Warning).length;
    sbErrors.textContent = `⊗ ${errs}  ⚠ ${warns}`;
  }
  function toggleEol() {
    const m = state.active?.model;
    if (!m) return;
    m.pushEOL(m.getEOL() === "\r\n" ? monaco.editor.EndOfLineSequence.LF : monaco.editor.EndOfLineSequence.CRLF);
    updateStatus();
  }
  function pickLanguage() {
    const m = state.active?.model;
    if (!m) return;
    quickPick(monaco.languages.getLanguages().map((l) => ({ label: l.aliases?.[0] || l.id, desc: l.id, run: () => { monaco.editor.setModelLanguage(m, l.id); updateStatus(); } })), "Chọn ngôn ngữ");
  }
  function runEditorAction(id) { editor.focus(); editor.getAction(id)?.run(); }
  function applySettings() { editor.updateOptions(editorOpts()); diffEditor.updateOptions(editorOpts()); store.set("code.settings", settings); }

  // ---------- search pane ----------
  const searchInput = h("input", { class: "input", placeholder: "Tìm kiếm (Enter)" });
  const opt = (label, title, key) => { const b = h("button", { title, class: store.get("code.search." + key, false) ? "on" : "" }, label); b.onclick = () => { b.classList.toggle("on"); store.set("code.search." + key, b.classList.contains("on")); doSearch(); }; return b; };
  const optCase = opt("Aa", "Phân biệt hoa/thường", "case"), optWord = opt("ab", "Nguyên từ", "word"), optRe = opt(".*", "Regex", "regex");
  const searchInfo = h("div", { class: "muted", style: { fontSize: "12px" } });
  const replaceInput = h("input", { class: "input", placeholder: "Thay bằng (Ctrl+Enter = thay tất cả)" });
  const replaceBtn = h("button", { class: "btn", title: "Thay tất cả kết quả và lưu xuống file", onclick: () => doReplaceAll() }, "Thay tất cả");
  let lastResults = [];
  const searchResults = h("div", { class: "search-results" });
  paneSearch.append(h("div", { class: "side-title" }, h("span", { class: "grow" }, "Tìm trong thư mục")),
    h("div", { class: "search-box" }, h("div", { class: "search-input" }, searchInput, h("div", { class: "opts" }, optCase, optWord, optRe)), h("div", { class: "field-row" }, replaceInput, replaceBtn), searchInfo), searchResults);
  replaceInput.addEventListener("keydown", (e) => { if (e.key === "Enter" && e.ctrlKey) doReplaceAll(); });
  async function doReplaceAll() {
    const q = searchInput.value;
    if (!q || !state.root) return;
    if (!lastResults.length) await doSearch();
    if (!lastResults.length) return toast("Không có kết quả để thay", "error");
    const n = lastResults.reduce((a, f) => a + f.matches.length, 0);
    const ok = await confirmBox("Thay thế trong thư mục", `Thay ${n} chỗ "${q}" bằng "${replaceInput.value}" trong ${lastResults.length} file?\nFile đang mở chưa lưu sẽ được bỏ qua.`, "Thay tất cả", true);
    if (!ok) return;
    const dirty = new Set(state.tabs.filter((t) => t.dirty && t.path).map((t) => t.path.toLowerCase()));
    const paths = lastResults.map((f) => f.path).filter((p) => !dirty.has(p.toLowerCase()));
    try {
      const r = await api("/fs/replace", { body: { q, replacement: replaceInput.value, paths, case: optCase.classList.contains("on"), word: optWord.classList.contains("on"), regex: optRe.classList.contains("on") } });
      toast(`Đã thay ${r.count} chỗ trong ${r.files} file` + (r.errors?.length ? `\nLỗi: ${r.errors.join(", ")}` : ""), r.errors?.length ? "error" : "ok");
      await checkExternalChanges();
      doSearch(); refreshScmSoon();
    } catch (e) { toast(e.message, "error"); }
  }
  searchInput.addEventListener("keydown", (e) => { if (e.key === "Enter") doSearch(); });
  async function doSearch() {
    const q = searchInput.value;
    lastResults = [];
    if (!q) { searchResults.replaceChildren(); searchInfo.textContent = ""; return; }
    if (!state.root) { searchInfo.textContent = "Mở một thư mục trước."; return; }
    searchInfo.textContent = "Đang tìm…";
    try {
      const r = await fs.search(state.root, q, { case: optCase.classList.contains("on"), word: optWord.classList.contains("on"), regex: optRe.classList.contains("on") });
      lastResults = r.results;
      searchInfo.textContent = `${r.total} kết quả trong ${r.results.length} file` + (r.total >= 5000 ? " (đã giới hạn)" : "");
      searchResults.replaceChildren(...r.results.map((f) => {
        const lines = h("div", {}, f.matches.map((m) => {
          const pre = m.text.slice(Math.max(0, m.col - 1 - 30), m.col - 1);
          const hit = m.text.slice(m.col - 1, m.col - 1 + m.len);
          const post = m.text.slice(m.col - 1 + m.len, m.col - 1 + m.len + 120);
          return h("div", { class: "sr-line", title: `${m.line}: ${m.text.trim()}`, onclick: () => openFile(f.path, m.line), html: `${esc(pre.trimStart())}<mark>${esc(hit)}</mark>${esc(post)}` });
        }));
        const head = h("div", { class: "sr-file", onclick: () => { lines.style.display = lines.style.display === "none" ? "" : "none"; } }, ftIcon(basename(f.path)), basename(f.path), h("span", { class: "muted" }, relPath(dirname(f.path))), h("span", { class: "badge", style: { marginLeft: "auto" } }, f.matches.length));
        return h("div", {}, head, lines);
      }));
    } catch (e) { searchInfo.textContent = e.message; }
  }

  // ---------- source control pane ----------
  const scmList = h("div", { class: "tree scm-list" });
  const scmMsg = h("textarea", { class: "input", rows: 3, placeholder: "Commit message (Ctrl+Enter để commit)" });
  paneScm.append(h("div", { class: "side-title" }, h("span", { class: "grow" }, "Source Control"),
    h("button", { class: "icon-btn", title: "Làm mới", html: I('<path d="M20 11a8 8 0 1 0-2.3 5.7M20 5v6h-6"/>'), onclick: () => refreshScm() }),
    h("button", { class: "icon-btn", title: "Mở trong Git", html: I('<circle cx="6" cy="5" r="2"/><circle cx="6" cy="19" r="2"/><circle cx="18" cy="8" r="2"/><path d="M6 7v10M18 10c0 4-6 3-11 6"/>'), onclick: () => state.root && bus.emit("open-in-git", state.root) })),
  h("div", { class: "search-box" }, scmMsg, h("button", { class: "btn primary", onclick: () => scmCommit() }, "✓ Commit tất cả")), scmList);
  scmMsg.addEventListener("keydown", (e) => { if (e.key === "Enter" && e.ctrlKey) scmCommit(); });
  let scmTimer;
  const refreshScmSoon = () => { clearTimeout(scmTimer); scmTimer = setTimeout(refreshScm, 600); };
  async function refreshScm() {
    if (!paneScm.classList.contains("active")) return;
    if (!state.root) return scmList.replaceChildren(h("div", { class: "empty" }, "Chưa mở thư mục."));
    const r = await git(state.root, ["status", "--porcelain=v1", "-z", "-uall"], { allowFail: true }).catch(() => null);
    if (!r || r.code !== 0) return scmList.replaceChildren(h("div", { class: "empty" }, "Thư mục không phải git repository.", h("br"), h("button", { class: "btn", style: { marginTop: "8px" }, onclick: async () => { await git(state.root, ["init"]); refreshScm(); refreshBranch(); } }, "Khởi tạo repository")));
    const top = (await git(state.root, ["rev-parse", "--show-toplevel"])).stdout.trim().replace(/\//g, "\\");
    const parts = r.stdout.split("\0").filter(Boolean);
    const items = [];
    for (let i = 0; i < parts.length; i++) {
      const x = parts[i][0], y = parts[i][1], p = parts[i].slice(3);
      if (x === "R" || x === "C") i++;
      items.push({ x, y, p, full: join(top, p.replace(/\//g, "\\")) });
    }
    if (!items.length) return scmList.replaceChildren(h("div", { class: "empty" }, "Không có thay đổi."));
    scmList.replaceChildren(...items.map((it) => {
      const st = it.x === "?" ? "U" : (it.y !== " " ? it.y : it.x);
      return h("div", { class: "tree-row", style: { paddingLeft: "10px" }, title: it.p, onclick: () => openScmDiff(top, it), oncontextmenu: (e) => contextMenu(e, [
        { label: "Mở file", action: () => openFile(it.full) },
        { label: "Xem diff", action: () => openScmDiff(top, it) },
        { label: "Mở trong Git", action: () => bus.emit("open-in-git", top) },
      ]) }, ftIcon(basename(it.p)), h("span", { class: "nm" }, basename(it.p)), h("span", { class: "muted", style: { fontSize: "11px", overflow: "hidden", textOverflow: "ellipsis" } }, dirname(it.p) === it.p ? "" : dirname(it.p)),
        h("span", { class: "st", style: { color: { M: "var(--yellow)", A: "var(--green)", D: "var(--red)", U: "var(--green)", R: "var(--purple)" }[st] || "var(--fg2)" } }, st));
    }));
  }
  async function openScmDiff(top, it) {
    const head = it.x === "?" || it.x === "A" ? "" : (await git(top, ["show", "HEAD:" + it.p], { allowFail: true })).stdout;
    let cur = "";
    if (it.y !== "D" && !(it.x === "D" && it.y === " ")) { const r = await fs.read(it.full).catch(() => null); cur = r && !r.binary ? r.content : ""; }
    openDiffTab(basename(it.p) + " (HEAD ↔ Working)", head, cur, it.p);
  }
  async function scmCommit() {
    const msg = scmMsg.value.trim();
    if (!msg) return toast("Nhập commit message", "error");
    try {
      await saveAll();
      await git(state.root, ["add", "-A"]);
      await git(state.root, ["commit", "-F", "-"], { input: msg });
      scmMsg.value = "";
      toast("Đã commit", "ok");
      refreshScm(); bus.emit("git-changed", state.root);
    } catch (e) { toast(e.message, "error"); }
  }

  // ---------- terminal ----------
  const terms = [];
  let activeTerm = null;
  let termSeq = 0;
  const xtermTheme = () => document.documentElement.dataset.theme === "light"
    ? { background: "#ffffff", foreground: "#1f2328", cursor: "#1f2328", selectionBackground: "#cfe0ff" }
    : { background: "#1e1f22", foreground: "#dfe1e5", cursor: "#dfe1e5", selectionBackground: "#2f4a7a" };
  function termTheme() { for (const t of terms) t.term.options.theme = xtermTheme(); }
  function togglePanel(force) {
    const show = force ?? panel.classList.contains("hidden");
    panel.classList.toggle("hidden", !show);
    hsplit.style.display = show ? "" : "none";
    store.set("code.panel", show);
    if (show) { if (!terms.length) newTerminal(); else { fitActive(); activeTerm?.term.focus(); } }
    else editor.focus();
  }
  function newTerminal(cwd) {
    if (panel.classList.contains("hidden")) { panel.classList.remove("hidden"); hsplit.style.display = ""; store.set("code.panel", true); }
    const Terminal = window.Terminal, FitAddon = window.FitAddon?.FitAddon;
    if (!Terminal) return toast("xterm.js chưa được tải", "error");
    const box = h("div");
    termHost.append(box);
    const term = new Terminal({ fontFamily: "Cascadia Code, Consolas, monospace", fontSize: 13, cursorBlink: true, theme: xtermTheme(), scrollback: 5000, allowProposedApi: true });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(box);
    const t = { id: ++termSeq, term, fit, box, cwd: cwd || state.root || "", name: "" };
    t.name = (cwd ? basename(cwd) : state.root ? basename(state.root) : "terminal") + " " + t.id;
    terms.push(t);
    selectTerm(t);
    const proto = location.protocol === "https:" ? "wss" : "ws";
    const q = new URLSearchParams({ token: token(), cwd: t.cwd, cols: term.cols, rows: term.rows });
    const ws = new WebSocket(`${proto}://${location.host}/api/term?${q}`);
    ws.binaryType = "arraybuffer";
    t.ws = ws;
    const enc = new TextEncoder();
    ws.onmessage = (e) => term.write(typeof e.data === "string" ? e.data : new Uint8Array(e.data));
    ws.onclose = () => { term.write("\r\n\x1b[90m[Tiến trình đã kết thúc — nhấn phím bất kỳ để đóng]\x1b[0m\r\n"); t.dead = true; };
    term.onData((d) => { if (t.dead) return killTerminal(t); if (ws.readyState === 1) ws.send(enc.encode(d)); });
    term.onResize(({ cols, rows }) => { if (ws.readyState === 1) ws.send(JSON.stringify({ resize: [cols, rows] })); });
    ws.onopen = () => { fitActive(); ws.send(JSON.stringify({ resize: [term.cols, term.rows] })); };
    term.attachCustomKeyEventHandler((e) => {
      if (e.type !== "keydown") return true;
      if (e.ctrlKey && e.key === "`") { togglePanel(false); return false; }
      if (e.ctrlKey && e.shiftKey && e.key.toLowerCase() === "c") { const s = term.getSelection(); if (s) navigator.clipboard.writeText(s); return false; }
      if (e.ctrlKey && e.key.toLowerCase() === "c" && term.hasSelection()) { navigator.clipboard.writeText(term.getSelection()); term.clearSelection(); return false; }
      if (e.ctrlKey && e.key.toLowerCase() === "v") { navigator.clipboard.readText().then((s) => ws.readyState === 1 && ws.send(enc.encode(s))); return false; }
      if (e.ctrlKey && e.shiftKey && e.key.toLowerCase() === "p") { palette(); return false; }
      if (e.ctrlKey && !e.shiftKey && e.key.toLowerCase() === "p") { quickOpen(); return false; }
      return true;
    });
    renderTermTabs();
    setTimeout(() => term.focus(), 50);
    return t;
  }
  function selectTerm(t) {
    activeTerm = t;
    for (const x of terms) x.box.classList.toggle("active", x === t);
    renderTermTabs();
    setTimeout(fitActive, 0);
  }
  function killTerminal(t) {
    if (!t) return;
    try { t.ws?.close(); } catch {}
    t.term.dispose(); t.box.remove();
    terms.splice(terms.indexOf(t), 1);
    if (activeTerm === t) activeTerm = terms[terms.length - 1] || null;
    if (activeTerm) selectTerm(activeTerm);
    else togglePanel(false);
    renderTermTabs();
  }
  function renderTermTabs() {
    termTabs.replaceChildren(...terms.map((t) => h("div", { class: "term-tab" + (t === activeTerm ? " active" : ""), onclick: () => { selectTerm(t); t.term.focus(); } },
      "⌨ " + t.name, h("span", { class: "x", onclick: (e) => { e.stopPropagation(); killTerminal(t); } }, "✕"))));
  }
  function fitActive() { try { activeTerm?.fit.fit(); } catch {} }
  window.addEventListener("resize", fitActive);
  window.addEventListener("suite-resize", fitActive);
  new ResizeObserver(fitActive).observe(termHost);

  // ---------- quick open / palette ----------
  let fileIndex = null;
  async function quickOpen() {
    if (!state.root) return openFileDialog();
    if (!fileIndex) fileIndex = (await fs.files(state.root)).files;
    const recent = state.tabs.filter((t) => t.path).map((t) => relPath(t.path));
    quickPick(null, "Tìm file theo tên… (gõ : để đi tới dòng)", (q) => {
      if (q.startsWith(":")) { const n = parseInt(q.slice(1), 10); return n ? [{ label: `Đi tới dòng ${n}`, run: () => { editor.revealLineInCenter(n); editor.setPosition({ lineNumber: n, column: 1 }); editor.focus(); } }] : []; }
      const list = q ? fileIndex.map((f) => [fuzzy(q, f), f]).filter((x) => x[0] >= 0).sort((a, b) => b[0] - a[0]).slice(0, 80).map((x) => x[1]) : [...new Set([...recent, ...fileIndex.slice(0, 60)])];
      return list.map((f) => ({ label: f.split("/").pop(), desc: f, icon: ftIcon(f), run: () => openFile(join(state.root, f.replace(/\//g, "\\"))) }));
    });
  }
  const commands = () => [
    { label: "File: Mở thư mục…", key: "", run: openFolderDialog },
    { label: "File: Mở file…", key: "Ctrl+O", run: openFileDialog },
    { label: "File: File mới (Untitled)", key: "Ctrl+N", run: newUntitled },
    { label: "File: Lưu", key: "Ctrl+S", run: () => save(state.active) },
    { label: "File: Lưu tất cả", key: "Ctrl+Alt+S", run: saveAll },
    { label: "File: Đóng thư mục", run: () => { state.root = null; explorerTitle.textContent = "Chưa mở thư mục"; saveSession(); renderTree(); refreshBranch(); renderWelcome(); } },
    { label: "View: Đóng editor", key: "Ctrl+W", run: () => closeTab(state.active) },
    { label: "View: Đóng tất cả editor", run: () => [...state.tabs].forEach((t) => closeTab(t)) },
    { label: "View: Bật/tắt Terminal", key: "Ctrl+`", run: () => togglePanel() },
    { label: "Terminal: Terminal mới", run: () => newTerminal() },
    { label: "Terminal: Mở cmd tại thư mục (app Terminal)", run: () => bus.emit("terminal-at", state.root || "", "cmd") },
    { label: "View: Bật/tắt Sidebar", key: "Ctrl+B", run: () => toggleSide() },
    { label: "View: Explorer", key: "Ctrl+Shift+E", run: () => showPane("explorer") },
    { label: "View: Tìm trong thư mục", key: "Ctrl+Shift+F", run: () => showPane("search") },
    { label: "View: Source Control", key: "Ctrl+Shift+G", run: () => showPane("scm") },
    { label: "View: Bật/tắt Word Wrap", key: "Alt+Z", run: () => { settings.wordWrap = settings.wordWrap === "on" ? "off" : "on"; applySettings(); } },
    { label: "View: Bật/tắt Minimap", run: () => { settings.minimap = !settings.minimap; applySettings(); } },
    { label: "View: Phóng to chữ editor", run: () => { settings.fontSize++; applySettings(); } },
    { label: "View: Thu nhỏ chữ editor", run: () => { settings.fontSize = Math.max(8, settings.fontSize - 1); applySettings(); } },
    { label: "Editor: Đi tới dòng…", key: "Ctrl+G", run: () => runEditorAction("editor.action.gotoLine") },
    { label: "Editor: Format Document", key: "Shift+Alt+F", run: () => runEditorAction("editor.action.formatDocument") },
    { label: "Editor: Tìm", key: "Ctrl+F", run: () => runEditorAction("actions.find") },
    { label: "Editor: Thay thế", key: "Ctrl+H", run: () => runEditorAction("editor.action.startFindReplaceAction") },
    { label: "Editor: Đổi ngôn ngữ…", run: pickLanguage },
    { label: "Editor: Đổi CRLF/LF", run: toggleEol },
    { label: "Markdown: Mở preview", key: "Ctrl+Shift+V", run: () => openMarkdownPreview(state.active?.src || state.active) },
    { label: "Search: Thay thế trong thư mục", key: "Ctrl+Shift+H", run: () => { showPane("search"); setTimeout(() => replaceInput.focus(), 0); } },
    { label: "Editor: Command palette của Monaco", key: "F1", run: () => runEditorAction("editor.action.quickCommand") },
    { label: "Git: Mở repository trong Git", run: () => state.root && bus.emit("open-in-git", state.root) },
    { label: "Explorer: Hiện file hiện tại", run: () => state.active?.path && revealInTree(state.active.path) },
    ...store.get("code.recent", []).map((d) => ({ label: "Mở gần đây: " + basename(d), desc: d, run: () => openFolder(d) })),
  ];
  function palette() {
    quickPick(null, "> Lệnh…", (q) => commands().map((c) => [q ? fuzzy(q, c.label) : 0, c]).filter((x) => x[0] >= 0).sort((a, b) => b[0] - a[0]).map((x) => x[1]));
  }
  function quickPick(items, placeholder, filter) {
    document.querySelectorAll(".qp").forEach((x) => x.remove());
    const input = h("input", { placeholder });
    const list = h("div", { class: "qp-list" });
    const box = h("div", { class: "qp" }, input, list);
    document.body.append(box);
    let cur = [], sel = 0;
    const close = () => { box.remove(); document.removeEventListener("mousedown", off, true); };
    const off = (e) => { if (!box.contains(e.target)) close(); };
    setTimeout(() => document.addEventListener("mousedown", off, true), 0);
    const render = () => {
      const q = input.value;
      cur = filter ? filter(q) : items.filter((i) => !q || fuzzy(q, i.label + " " + (i.desc || "")) >= 0);
      sel = Math.min(sel, Math.max(0, cur.length - 1));
      list.replaceChildren(...cur.slice(0, 200).map((it, i) => h("div", { class: "qp-item" + (i === sel ? " sel" : ""), onmousedown: (e) => { e.preventDefault(); close(); it.run(); } },
        it.icon || null, h("span", {}, it.label), it.desc ? h("span", { class: "qp-desc" }, it.desc) : null, it.key ? h("span", { class: "qp-key" }, it.key) : null)));
      list.querySelector(".sel")?.scrollIntoView({ block: "nearest" });
    };
    input.oninput = () => { sel = 0; render(); };
    input.onkeydown = (e) => {
      if (e.key === "ArrowDown") { sel = Math.min(sel + 1, cur.length - 1); render(); e.preventDefault(); }
      else if (e.key === "ArrowUp") { sel = Math.max(sel - 1, 0); render(); e.preventDefault(); }
      else if (e.key === "Enter") { const it = cur[sel]; close(); it?.run(); }
      else if (e.key === "Escape") { close(); editor.focus(); }
    };
    render();
    input.focus();
  }

  // ---------- welcome ----------
  async function renderWelcome() {
    const rec = store.get("code.recent", []);
    const c = await getConfig().catch(() => ({}));
    welcome.replaceChildren(
      h("h1", {}, "DevSuite Code"),
      h("div", { class: "links" },
        h("button", { class: "btn primary", onclick: () => openFolderDialog() }, "Mở thư mục…"),
        h("button", { class: "btn", onclick: () => openFileDialog() }, "Mở file…"),
        h("button", { class: "btn", onclick: () => newUntitled() }, "File mới"),
        h("button", { class: "btn", onclick: () => newTerminal(state.root || c.home) }, "Terminal")),
      rec.length ? h("div", { class: "recent" }, h("div", { class: "muted" }, "Gần đây"), ...rec.slice(0, 6).map((d) => h("a", { title: d, onclick: () => openFolder(d) }, d))) : null,
      h("div", { class: "keys" },
        h("span", {}, "Mở nhanh file"), h("span", {}, h("kbd", {}, "Ctrl+P")),
        h("span", {}, "Command palette"), h("span", {}, h("kbd", {}, "Ctrl+Shift+P")),
        h("span", {}, "Tìm trong thư mục"), h("span", {}, h("kbd", {}, "Ctrl+Shift+F")),
        h("span", {}, "Terminal"), h("span", {}, h("kbd", {}, "Ctrl+`")),
        h("span", {}, "Chuyển ứng dụng"), h("span", {}, h("kbd", {}, "Ctrl+1 … Ctrl+9, Ctrl+0"))));
  }

  // ---------- session ----------
  function saveSession() {
    store.set("code.session", { root: state.root, expanded: [...state.expanded], tabs: state.tabs.filter((t) => t.path).map((t) => t.path), active: state.active?.path || null });
  }
  let dirtyTimer;
  function persistDirtySoon() {
    clearTimeout(dirtyTimer);
    dirtyTimer = setTimeout(() => store.set("code.dirty", state.tabs.filter((t) => t.dirty && t.path).map((t) => ({ path: t.path, content: t.model.getValue() }))), 800);
  }
  async function restoreSession() {
    const s = store.get("code.session", null);
    if (s?.root) { s.expanded?.forEach((d) => state.expanded.add(d)); await openFolder(s.root, { restore: true }); }
    for (const p of s?.tabs || []) await openFile(p).catch(() => {});
    for (const d of store.get("code.dirty", [])) {
      const t = tabFor(d.path);
      if (t && t.model.getValue() !== d.content) t.model.setValue(d.content); // keeps it dirty
    }
    const a = s?.active && tabFor(s.active);
    if (a) activate(a);
  }

  // Workbench shortcuts: captured before Monaco / xterm see the key, like VS Code does.
  document.addEventListener("keydown", (e) => {
    if (currentView() !== "code" || document.querySelector(".overlay, .qp")) return;
    if (!(e.ctrlKey || e.metaKey)) return;
    const code = e.code, s = e.shiftKey, a = e.altKey;
    const run = (fn) => { e.preventDefault(); e.stopPropagation(); fn(); };
    if (code === "Backquote" || e.key === "`") return run(() => togglePanel());
    if (code === "KeyP") return run(s ? palette : quickOpen);
    if (code === "KeyB" && !s) return run(() => toggleSide());
    if (s && code === "KeyF") return run(() => showPane("search"));
    if (s && code === "KeyE") return run(() => showPane("explorer"));
    if (s && code === "KeyG") return run(() => showPane("scm"));
    if (code === "KeyS") return run(() => (a ? saveAll() : save(state.active)));
    if (code === "KeyW" && !s) return run(() => closeTab(state.active));
    if (code === "KeyO" && !s) return run(() => openFileDialog());
    if (code === "KeyN" && !s && !termHost.contains(document.activeElement)) return run(() => newUntitled());
    if (code === "Tab") return run(() => cycleTab(s ? -1 : 1));
    if (s && code === "KeyV" && state.active?.model && !termHost.contains(document.activeElement)) return run(() => openMarkdownPreview(state.active));
    if (s && code === "KeyH") return run(() => { showPane("search"); setTimeout(() => replaceInput.focus(), 0); });
  }, true);
  window.addEventListener("beforeunload", (e) => { if (state.tabs.some((t) => t.dirty)) { persistDirtySoon(); e.preventDefault(); } });
  bus.on("git-changed", () => { refreshBranch(); refreshScmSoon(); checkExternalChanges(); });

  panel.classList.toggle("hidden", !store.get("code.panel", false));
  hsplit.style.display = panel.classList.contains("hidden") ? "none" : "";
  showPane(store.get("code.pane", "explorer"));
  renderTree();
  renderWelcome();
  refreshBranch();
  await restoreSession();
  if (!panel.classList.contains("hidden")) newTerminal();

  return {
    openFile: (p, line) => openFile(p, line),
    openFolder: (d) => openFolder(d),
    newTerminal: (d) => newTerminal(d),
    importDrafts: (list) => { for (const d of list) newUntitled(d.content, d.title); },
    onHide() { flushAutoSave(); autoSaveOnBlur(); },
    onShow() { editor.layout(); fitActive(); checkExternalChanges(); refreshBranch(); if (state.root) renderTree(); if (paneScm.classList.contains("active")) refreshScm(); if (state.active?.model) updateGutter(state.active); },
  };
}
