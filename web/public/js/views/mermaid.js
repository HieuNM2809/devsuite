// Mermaid: live diagram editor — Monaco on the left, rendered diagram on the right.
// Templates for every common diagram type, open/save .mmd files, export SVG / PNG, zoom.
import { h, store, toast, fs, pickFile, pickSave, copyText, bus, basename, dropdown } from "../core.js";
import { loadMonaco } from "../monaco.js";
import { renderMermaid } from "../mermaid.js";

const TEMPLATES = {
  "Flowchart": `flowchart LR
    A[Người dùng] -->|HTTP| B(API Gateway)
    B --> C{Đã đăng nhập?}
    C -->|Có| D[Service]
    C -->|Không| E[Trang login]
    D --> F[(Database)]`,
  "Sequence": `sequenceDiagram
    autonumber
    actor U as Người dùng
    participant W as Web
    participant A as API
    participant D as DB
    U->>W: Bấm "Đặt hàng"
    W->>A: POST /orders
    A->>D: INSERT order
    D-->>A: id = 42
    A-->>W: 201 Created
    W-->>U: Hiện mã đơn #42`,
  "Class": `classDiagram
    class Order {
      +int id
      +Date createdAt
      +total() decimal
    }
    class OrderItem {
      +int qty
      +decimal price
    }
    Order "1" *-- "many" OrderItem
    Customer "1" --> "many" Order`,
  "State": `stateDiagram-v2
    [*] --> Draft
    Draft --> Review: submit
    Review --> Approved: approve
    Review --> Draft: request changes
    Approved --> Merged: merge
    Merged --> [*]`,
  "ER": `erDiagram
    CUSTOMER ||--o{ ORDER : places
    ORDER ||--|{ ORDER_ITEM : contains
    PRODUCT ||--o{ ORDER_ITEM : "ordered in"
    CUSTOMER {
      int id PK
      string name
      string email
    }
    ORDER {
      int id PK
      int customer_id FK
      date created_at
    }`,
  "Gantt": `gantt
    title Kế hoạch phát hành
    dateFormat YYYY-MM-DD
    section Phát triển
    Thiết kế        :a1, 2026-01-05, 7d
    Code            :a2, after a1, 14d
    section Kiểm thử
    Review code     :b1, after a2, 3d
    QA              :b2, after b1, 5d
    section Phát hành
    Deploy          :milestone, after b2, 0d`,
  "Pie": `pie title Thời gian trong tuần
    "Code" : 45
    "Review" : 20
    "Họp" : 15
    "Debug" : 20`,
  "Mindmap": `mindmap
  root((DevSuite))
    Database
      MySQL
      PostgreSQL
      Elasticsearch
    API
    Code
    Git
      Review
      Blame
    Linux Admin`,
  "Git graph": `gitGraph
    commit
    branch feature
    checkout feature
    commit
    commit
    checkout main
    merge feature
    commit`,
  "Timeline": `timeline
    title Lịch sử dự án
    2024 : Ý tưởng
    2025 : Bản beta : Người dùng đầu tiên
    2026 : Phát hành 1.0`,
  "Architecture": `flowchart TB
    subgraph Client
      UI[Web UI]
    end
    subgraph Server
      API[Axum API] --> GIT[git engine]
      API --> DB[(SQLite)]
    end
    UI -- WebSocket --> API`,
};

export async function mount(el) {
  const monaco = await loadMonaco();
  const st = store.get("mermaid", { code: TEMPLATES["Flowchart"], path: null, split: 45 });
  let path = st.path, dirty = false, zoom = 1, autoFit = true, lastSvg = "";

  const editorHost = h("div", { class: "mm-editor" });
  const preview = h("div", { class: "mm-canvas" });
  const errBox = h("div", { class: "mm-error", style: { display: "none" } });
  const previewWrap = h("div", { class: "mm-preview" }, preview, errBox);
  const title = h("span", { class: "mm-title" });
  const zoomLbl = h("span", { class: "muted", style: { minWidth: "44px", textAlign: "center" } }, "100%");
  const fitZoom = () => {
    const s = preview.querySelector("svg"), vb = s?.viewBox?.baseVal;
    if (!vb?.width) return 1;
    return Math.min(1, (previewWrap.clientWidth - 48) / vb.width, (previewWrap.clientHeight - 48) / vb.height);
  };
  const setZoom = (z, manual = true) => {
    if (manual) autoFit = false; zoom = Math.min(4, Math.max(0.2, z)); preview.style.transform = `scale(${zoom})`; zoomLbl.textContent = Math.round(zoom * 100) + "%"; };
  const bar = h("div", { class: "mm-bar" },
    h("b", {}, "Mermaid"), title,
    h("button", { class: "btn", onclick: (e) => dropdown(e.currentTarget, Object.keys(TEMPLATES).map((k) => ({ label: k, action: () => setCode(TEMPLATES[k], true) }))) }, "Mẫu ▾"),
    h("button", { class: "btn", onclick: () => newDoc() }, "Mới"),
    h("button", { class: "btn", onclick: () => openDoc() }, "Mở…"),
    h("button", { class: "btn", onclick: () => saveDoc(false) }, "Lưu"),
    h("button", { class: "btn", onclick: () => saveDoc(true) }, "Lưu thành…"),
    h("span", { class: "tb-spacer" }),
    h("button", { class: "btn", title: "Thu nhỏ", onclick: () => setZoom(zoom - 0.1) }, "−"), zoomLbl,
    h("button", { class: "btn", title: "Phóng to", onclick: () => setZoom(zoom + 0.1) }, "+"),
    h("button", { class: "btn", title: "Vừa khung", onclick: () => { autoFit = true; setZoom(fitZoom(), false); } }, "Vừa"),
    h("button", { class: "btn", title: "Kích thước thật", onclick: () => setZoom(1) }, "1:1"),
    h("button", { class: "btn", onclick: () => lastSvg && copyText(lastSvg, "Đã copy SVG") }, "Copy SVG"),
    h("button", { class: "btn", onclick: () => exportSvg() }, "Xuất SVG"),
    h("button", { class: "btn primary", onclick: () => exportPng() }, "Xuất PNG"));
  const body = h("div", { class: "mm-body" }, editorHost, h("div", { class: "vsplit mm-split" }), previewWrap);
  el.append(h("div", { class: "mm-root" }, bar, body));
  editorHost.style.width = st.split + "%";
  const split = body.querySelector(".mm-split");
  split.onpointerdown = (e) => {
    if (e.button !== 0) return;
    e.preventDefault();
    const r = body.getBoundingClientRect();
    try { split.setPointerCapture(e.pointerId); } catch {}
    document.body.classList.add("resizing-h");
    const move = (ev) => { st.split = Math.min(80, Math.max(15, ((ev.clientX - r.left) / r.width) * 100)); editorHost.style.width = st.split + "%"; editor.layout(); };
    let done = false;
    const up = () => {
      if (done) return;
      done = true;
      for (const t of ["pointermove", "pointerup", "pointercancel", "lostpointercapture"]) split.removeEventListener(t, t === "pointermove" ? move : up);
      window.removeEventListener("blur", up);
      document.body.classList.remove("resizing-h");
      store.set("mermaid", st);
    };
    split.addEventListener("pointermove", move);
    for (const t of ["pointerup", "pointercancel", "lostpointercapture"]) split.addEventListener(t, up);
    window.addEventListener("blur", up);
  };

  const editor = monaco.editor.create(editorHost, {
    value: st.code, language: "markdown", automaticLayout: true, minimap: { enabled: false }, fontSize: 13,
    theme: document.documentElement.dataset.theme === "light" ? "vs" : "vs-dark", wordWrap: "on", scrollBeyondLastLine: false,
  });
  bus.on("theme", (t) => { monaco.editor.setTheme(t === "light" ? "vs" : "vs-dark"); render(); });
  let timer = 0, renderSeq = 0;
  editor.onDidChangeModelContent(() => {
    dirty = true; updateTitle();
    st.code = editor.getValue(); store.set("mermaid", st);
    clearTimeout(timer); timer = setTimeout(render, 250);
  });
  editor.addCommand(monaco.KeyMod.CtrlCmd | monaco.KeyCode.KeyS, () => saveDoc(false));
  // wheel zoom on the preview
  previewWrap.addEventListener("wheel", (e) => { if (e.ctrlKey) { e.preventDefault(); setZoom(zoom * (e.deltaY < 0 ? 1.1 : 0.9)); } }, { passive: false });

  async function render() {
    const my = ++renderSeq;
    const code = editor.getValue();
    if (!code.trim()) { preview.replaceChildren(); errBox.style.display = "none"; return; }
    try {
      const svg = await renderMermaid(code);
      if (my !== renderSeq) return;
      lastSvg = svg;
      preview.innerHTML = svg;
      const s = preview.querySelector("svg"), vb = s?.viewBox?.baseVal;
      if (vb?.width) { s.setAttribute("width", vb.width); s.setAttribute("height", vb.height); s.style.maxWidth = "none"; }
      if (autoFit) setZoom(fitZoom(), false);
      errBox.style.display = "none";
    } catch (e) {
      if (my !== renderSeq) return;
      errBox.textContent = String(e.message || e);
      errBox.style.display = "block"; // keep the last good diagram visible
    }
  }
  function updateTitle() { title.textContent = (path ? basename(path) : "Chưa lưu") + (dirty ? " •" : ""); title.title = path || ""; }
  function setCode(code, asNew) {
    if (asNew) { path = null; st.path = null; }
    editor.setValue(code);
    dirty = !!asNew; updateTitle();
  }
  function newDoc() { setCode("flowchart TD\n    A[Bắt đầu] --> B[Kết thúc]\n", true); }
  async function openPath(p) {
    try {
      const r = await fs.read(p);
      path = p; st.path = p;
      editor.setValue(r.content);
      dirty = false; updateTitle(); store.set("mermaid", st);
    } catch (e) { toast(e.message, "error"); }
  }
  async function openDoc() { const p = await pickFile("Mở file Mermaid (.mmd)"); if (p) openPath(p); }
  async function saveDoc(as) {
    let p = path;
    if (as || !p) p = await pickSave(path ? basename(path) : "diagram.mmd");
    if (!p) return;
    try {
      await fs.write(p, editor.getValue());
      path = p; st.path = p; dirty = false; updateTitle(); store.set("mermaid", st);
      toast("Đã lưu " + p, "ok");
    } catch (e) { toast(e.message, "error"); }
  }
  const baseName = () => (path ? basename(path).replace(/\.[^.]+$/, "") : "diagram");
  async function exportSvg() {
    if (!lastSvg) return toast("Chưa có sơ đồ", "error");
    const p = await pickSave(baseName() + ".svg");
    if (!p) return;
    try { await fs.write(p, lastSvg); toast("Đã xuất " + p, "ok"); } catch (e) { toast(e.message, "error"); }
  }
  async function exportPng() {
    const svgEl = preview.querySelector("svg");
    if (!svgEl) return toast("Chưa có sơ đồ", "error");
    const box = svgEl.viewBox?.baseVal;
    const w = Math.ceil(box?.width || svgEl.getBoundingClientRect().width), hgt = Math.ceil(box?.height || svgEl.getBoundingClientRect().height);
    const scale = 2;
    const clone = svgEl.cloneNode(true);
    clone.setAttribute("width", w); clone.setAttribute("height", hgt);
    const xml = new XMLSerializer().serializeToString(clone);
    const img = new Image();
    img.src = "data:image/svg+xml;charset=utf-8," + encodeURIComponent(xml);
    try { await img.decode(); } catch { return toast("Không chuyển được sang PNG", "error"); }
    const c = document.createElement("canvas");
    c.width = w * scale; c.height = hgt * scale;
    const ctx = c.getContext("2d");
    ctx.fillStyle = document.documentElement.dataset.theme === "light" ? "#ffffff" : "#1e1f22";
    ctx.fillRect(0, 0, c.width, c.height);
    ctx.scale(scale, scale);
    ctx.drawImage(img, 0, 0, w, hgt);
    const p = await pickSave(baseName() + ".png");
    if (!p) return;
    const b64 = c.toDataURL("image/png").split(",")[1];
    try { await fs.write(p, b64, "base64"); toast("Đã xuất " + p, "ok"); } catch (e) { toast(e.message, "error"); }
  }

  updateTitle();
  render();
  return {
    openPath,
    onShow() { editor.layout(); },
  };
}
