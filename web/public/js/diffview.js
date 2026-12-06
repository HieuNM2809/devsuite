// Side-by-side diff viewer in the style of JetBrains IDEs (WebStorm "Show Diff"):
// Monaco diff editor with syntax highlighting and word-level changes, side-by-side or unified,
// F7 / Shift+F7 to jump between changes, ignore whitespace, collapse unchanged fragments,
// an editable right side for working-tree files (Ctrl+S saves), review findings shown at the end
// of their line, and review comments shown as blocks under their line (click a line number or
// the gutter to add one).
import { h, store, esc } from "./core.js";
import { loadMonaco, languageFor } from "./monaco.js";

const SEV_LABEL = { error: "Lỗi", warning: "Cảnh báo", info: "Gợi ý" };
const settings = () => store.get("diff.settings", { sideBySide: true, ignoreWs: false, collapse: false });
const saveSettings = (s) => store.set("diff.settings", s);

/**
 * Mounts a diff viewer into `host` (replaces its children).
 * opts: { path, original, modified, editable, onSave(text) -> Promise, head (extra header nodes),
 *         findings: [{line, sev, msg, rule}] (modified side), comments: [{key:"n12"|"o3", line, text, time}],
 *         onAddComment(key, line, code), onDeleteComment(index), focusLine, note }
 * Returns { dispose(), setComments(list), layout() }.
 */
export async function mountDiffView(host, opts) {
  const monaco = await loadMonaco();
  const st = settings();
  const lang = languageFor(monaco, opts.path || "");
  const origModel = monaco.editor.createModel(opts.original ?? "", lang);
  const modModel = monaco.editor.createModel(opts.modified ?? "", lang);
  let savedVersion = modModel.getAlternativeVersionId();
  let flush = async () => {};

  const counter = h("span", { class: "dv-counter muted" });
  const saveBtn = opts.editable ? h("button", { class: "btn primary", style: { display: "none" }, title: "Lưu file (Ctrl+S)" }, "Lưu") : null;
  const modeSel = h("select", { class: "input dv-mode", title: "Kiểu hiển thị" },
    h("option", { value: "split" }, "Hai bên"), h("option", { value: "unified" }, "Một cột"));
  modeSel.value = st.sideBySide ? "split" : "unified";
  const chk = (label, key, title) => {
    const i = h("input", { type: "checkbox", checked: st[key] || null });
    i.onchange = () => { st[key] = i.checked; saveSettings(st); apply(); };
    return h("label", { class: "check", title }, i, label);
  };
  const bar = h("div", { class: "dv-bar" },
    h("button", { class: "btn", title: "Thay đổi trước (Shift+F7)", onclick: () => go(-1) }, "▲"),
    h("button", { class: "btn", title: "Thay đổi sau (F7)", onclick: () => go(1) }, "▼"),
    counter, modeSel,
    chk("Bỏ qua khoảng trắng", "ignoreWs", "Không tính khác biệt chỉ do khoảng trắng đầu/cuối dòng"),
    chk("Thu gọn đoạn không đổi", "collapse", "Ẩn các đoạn code không thay đổi"),
    h("span", { class: "tb-spacer" }),
    opts.editable ? h("span", { class: "muted dv-edit-hint" }, "Có thể sửa trực tiếp bên phải") : null,
    saveBtn);
  const titles = h("div", { class: "dv-titles" }, h("span", {}, opts.leftTitle || "Trước"), h("span", {}, opts.rightTitle || "Sau"));
  const edHost = h("div", { class: "dv-editor" });
  host.replaceChildren(...(opts.head ? [opts.head] : []), bar, ...(opts.note ? [h("div", { class: "rv-hint muted" }, opts.note)] : []), titles, edHost);

  const editor = monaco.editor.createDiffEditor(edHost, {
    automaticLayout: true, readOnly: !opts.editable, originalEditable: false,
    renderSideBySide: st.sideBySide, ignoreTrimWhitespace: st.ignoreWs,
    hideUnchangedRegions: { enabled: st.collapse },
    renderOverviewRuler: true, glyphMargin: true, lineDecorationsWidth: 6,
    minimap: { enabled: false }, scrollBeyondLastLine: false, fontSize: 13,
    theme: document.documentElement.dataset.theme === "light" ? "vs" : "vs-dark",
    renderIndicators: true, diffWordWrap: "off", useInlineViewWhenSpaceIsLimited: false,
  });
  editor.setModel({ original: origModel, modified: modModel });
  const mod = editor.getModifiedEditor(), org = editor.getOriginalEditor();
  modeSel.onchange = () => { st.sideBySide = modeSel.value === "split"; saveSettings(st); apply(); };
  function apply() {
    editor.updateOptions({ renderSideBySide: st.sideBySide, ignoreTrimWhitespace: st.ignoreWs, hideUnchangedRegions: { enabled: st.collapse } });
    titles.style.display = st.sideBySide ? "" : "none";
  }
  apply();

  // ---- change navigation (F7 / Shift+F7, like JetBrains) ----
  let changes = [];
  const lineOf = (c) => c.modifiedEndLineNumber === 0 ? Math.max(1, c.modifiedStartLineNumber) : c.modifiedStartLineNumber;
  function current() {
    const ln = mod.getPosition()?.lineNumber || 1;
    let idx = -1;
    changes.forEach((c, i) => { if (lineOf(c) <= ln) idx = i; });
    return idx;
  }
  function updateCounter() {
    const n = changes.length;
    counter.textContent = n ? `Thay đổi ${Math.max(1, current() + 1)}/${n}` : "Không có khác biệt";
  }
  function go(dir) {
    if (!changes.length) return;
    const ln = mod.getPosition()?.lineNumber || 0;
    let target = dir > 0 ? changes.find((c) => lineOf(c) > ln) : [...changes].reverse().find((c) => lineOf(c) < ln);
    if (!target) target = dir > 0 ? changes[0] : changes[changes.length - 1];
    const l = lineOf(target);
    mod.setPosition({ lineNumber: l, column: 1 });
    mod.revealLineInCenter(l);
    mod.focus();
    updateCounter();
  }
  let firstDiff = true;
  editor.onDidUpdateDiff(() => {
    changes = editor.getLineChanges() || [];
    updateCounter();
    if (firstDiff) {
      firstDiff = false;
      if (opts.focusLine) { mod.revealLineInCenter(opts.focusLine); mod.setPosition({ lineNumber: opts.focusLine, column: 1 }); }
      else if (changes.length) { const l = lineOf(changes[0]); mod.revealLineInCenter(l); mod.setPosition({ lineNumber: l, column: 1 }); }
      updateCounter();
    }
  });
  mod.onDidChangeCursorPosition(updateCounter);
  for (const ed of [mod, org]) {
    ed.addCommand(monaco.KeyCode.F7, () => go(1));
    ed.addCommand(monaco.KeyMod.Shift | monaco.KeyCode.F7, () => go(-1));
  }

  // ---- editable working tree side ----
  if (opts.editable) {
    const dirty = () => modModel.getAlternativeVersionId() !== savedVersion;
    const refreshDirty = () => { saveBtn.style.display = dirty() ? "" : "none"; };
    modModel.onDidChangeContent(refreshDirty);
    const save = async () => {
      if (!dirty()) return;
      try { await opts.onSave(modModel.getValue()); savedVersion = modModel.getAlternativeVersionId(); refreshDirty(); } catch { /* onSave reports */ }
    };
    saveBtn.onclick = save;
    flush = save;
    mod.addCommand(monaco.KeyMod.CtrlCmd | monaco.KeyCode.KeyS, save);
  }

  // ---- findings: highlighted line + message at the end of the line (modified side) ----
  const findDecos = mod.createDecorationsCollection([]);
  function drawFindings() {
    const byLine = new Map();
    for (const f of opts.findings || []) if (f.line > 0) (byLine.get(f.line) || byLine.set(f.line, []).get(f.line)).push(f);
    const decos = [];
    for (const [line, list] of byLine) {
      if (line > modModel.getLineCount()) continue;
      const sev = list.some((f) => f.sev === "error") ? "error" : list.some((f) => f.sev === "warning") ? "warning" : "info";
      decos.push({
        range: new monaco.Range(line, 1, line, modModel.getLineMaxColumn(line)),
        options: {
          isWholeLine: true, className: "dv-find-line dv-sev-" + sev, glyphMarginClassName: "dv-glyph dv-sev-" + sev,
          hoverMessage: list.map((f) => ({ value: `**${SEV_LABEL[f.sev]}**: ${f.msg} \`${f.rule}\`` })),
          overviewRuler: { color: sev === "error" ? "#e5534b" : sev === "warning" ? "#d6a83a" : "#4f8cff", position: monaco.editor.OverviewRulerLane.Right },
          after: { content: "   ⚠ " + list.map((f) => f.msg).join(" · "), inlineClassName: "dv-find-msg dv-sev-" + sev },
        },
      });
    }
    findDecos.set(decos);
  }
  drawFindings();

  // ---- comments: view zones under the commented line ----
  let comments = opts.comments || [];
  const zones = { n: [], o: [] };
  function drawComments() {
    for (const [ed, side] of [[mod, "n"], [org, "o"]]) {
      ed.changeViewZones((acc) => {
        zones[side].forEach((id) => acc.removeZone(id));
        zones[side] = [];
        const lines = new Map();
        comments.forEach((c, i) => {
          if (!c.key?.startsWith(side)) return;
          const ln = +c.key.slice(1);
          (lines.get(ln) || lines.set(ln, []).get(ln)).push([c, i]);
        });
        for (const [ln, list] of lines) {
          const dom = h("div", { class: "dv-cmt-zone" });
          dom.innerHTML = list.map(([c, i]) => `<div class="rv-cmt-box"><span class="rv-cmt-meta">💬 Dòng ${c.line} · ${esc(new Date(c.time).toLocaleString())}</span><button class="icon-btn" data-del="${i}" title="Xoá nhận xét">✕</button><div class="rv-cmt-text">${esc(c.text)}</div></div>`).join("");
          dom.onmousedown = (e) => e.stopPropagation();
          dom.onclick = (e) => { const b = e.target.closest("[data-del]"); if (b) opts.onDeleteComment?.(+b.dataset.del); };
          const textLines = list.reduce((a, [c]) => a + c.text.split("\n").length, 0);
          zones[side].push(acc.addZone({ afterLineNumber: Math.min(ln, ed.getModel().getLineCount()), heightInPx: 18 * textLines + 46 * list.length + 6, domNode: dom }));
        }
      });
    }
  }
  if (opts.onAddComment) {
    const T = monaco.editor.MouseTargetType;
    for (const [ed, side] of [[mod, "n"], [org, "o"]]) {
      ed.onMouseDown((e) => {
        if (![T.GUTTER_LINE_NUMBERS, T.GUTTER_GLYPH_MARGIN, T.GUTTER_LINE_DECORATIONS].includes(e.target.type)) return;
        const ln = e.target.position?.lineNumber;
        if (ln) opts.onAddComment(side + ln, ln, ed.getModel().getLineContent(ln));
      });
      ed.addAction({ id: "devsuite.review.comment", label: "Thêm nhận xét review cho dòng này", contextMenuGroupId: "navigation", contextMenuOrder: 0,
        run: () => { const ln = ed.getPosition()?.lineNumber; if (ln) opts.onAddComment(side + ln, ln, ed.getModel().getLineContent(ln)); } });
    }
  }
  drawComments();

  const onTheme = () => monaco.editor.setTheme(document.documentElement.dataset.theme === "light" ? "vs" : "vs-dark");
  const mo = new MutationObserver(onTheme);
  mo.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] });

  return {
    editor,
    editable: !!opts.editable,
    isDirty: () => !!opts.editable && modModel.getAlternativeVersionId() !== savedVersion,
    // Saves pending edits (called before the viewer is replaced, like WebStorm's autosave).
    flush: () => flush(),
    setComments(list) { comments = list || []; drawComments(); },
    layout() { editor.layout(); },
    dispose() { mo.disconnect(); editor.dispose(); origModel.dispose(); modModel.dispose(); },
  };
}
