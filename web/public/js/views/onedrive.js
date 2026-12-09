// OneDrive: browse the OneDrive sync folders on this PC with their Files On-Demand state,
// open files in DevSuite (Code / Mermaid) or their default app, keep files on this
// device or free up space, and open OneDrive on the web in its own window.
import { h, store, toast, api, getConfig, contextMenu, copyText, bus, fmtSize, relTime, fmtDate, extname, basename, join } from "../core.js";

const WEB_URL = "https://onedrive.live.com/";
const TEXT = new Set(["txt", "md", "markdown", "json", "js", "ts", "jsx", "tsx", "css", "scss", "html", "htm", "xml", "yml", "yaml", "toml", "ini", "cfg", "conf", "log", "csv", "sql", "py", "rs", "go", "java", "kt", "cs", "php", "rb", "sh", "ps1", "bat", "cmd", "c", "h", "cpp", "hpp", "vue", "svelte", "env", "gitignore", "dockerfile", "png", "jpg", "jpeg", "gif", "svg", "webp", "bmp", "ico"]);
const STATE = {
  cloud: ["☁", "Chỉ trên mạng (tải về khi mở)"],
  local: ["✓", "Có trên máy này"],
  pinned: ["●", "Luôn giữ trên máy này"],
};
const icon = (it) => (it.dir ? "📁" : ({ pdf: "📕", doc: "📘", docx: "📘", xls: "📗", xlsx: "📗", csv: "📗", ppt: "📙", pptx: "📙", zip: "🗜", rar: "🗜", "7z": "🗜", png: "🖼", jpg: "🖼", jpeg: "🖼", gif: "🖼", svg: "🖼", webp: "🖼", mp4: "🎞", mov: "🎞", mp3: "🎵" })[extname(it.name)] || "📄");

export async function mount(el) {
  const cfg = await getConfig().catch(() => ({}));
  const roots = (await api("/onedrive/roots").catch(() => ({ roots: [] }))).roots;
  let cwd = store.get("onedrive.cwd", null);
  if (!cwd || !roots.some((r) => cwd.toLowerCase().startsWith(r.path.toLowerCase()))) cwd = roots[0]?.path || null;
  let items = [], filter = "", selected = new Set(), sort = store.get("onedrive.sort", { key: "name", asc: true });

  const root = h("div", { class: "od-root" });
  el.append(root);
  const openWeb = async () => {
    try { await api("/open-url", { body: { url: WEB_URL, title: "OneDrive", window: true } }); } catch (e) { toast(e.message, "error"); }
  };

  if (!roots.length) {
    root.append(h("div", { class: "lx-empty" },
      h("h2", {}, "OneDrive"),
      h("p", { class: "muted" }, "Không tìm thấy thư mục OneDrive trên máy này. Hãy cài và đăng nhập ứng dụng OneDrive của Windows, hoặc dùng OneDrive trên web."),
      h("button", { class: "btn primary", onclick: openWeb }, cfg.appWindows ? "Mở OneDrive (cửa sổ riêng)" : "Mở OneDrive trên web")));
    return {};
  }

  const crumbs = h("div", { class: "od-crumbs" });
  const search = h("input", { class: "input od-search", placeholder: "Lọc trong thư mục…" });
  search.oninput = () => { filter = search.value.toLowerCase(); draw(); };
  const rootSel = h("select", { class: "input od-rootsel" }, ...roots.map((r) => h("option", { value: r.path }, r.name)));
  rootSel.onchange = () => go(rootSel.value);
  const info = h("span", { class: "od-info" });
  const tbody = h("tbody");
  const th = (key, label, cls) => h("th", { class: "sortable " + (cls || ""), onclick: () => { sort = { key, asc: sort.key === key ? !sort.asc : true }; store.set("onedrive.sort", sort); draw(); } }, label + (sort.key === key ? (sort.asc ? " ▲" : " ▼") : ""));
  const thead = h("thead");
  root.append(
    h("div", { class: "od-bar" },
      h("div", { class: "od-title" }, h("span", { class: "od-logo" }, "☁"), h("b", {}, "OneDrive")),
      rootSel,
      h("div", { class: "od-group" },
        h("button", { class: "btn od-icon", title: "Lên thư mục cha (Backspace)", onclick: () => up() }, "↑"),
        h("button", { class: "btn od-icon", title: "Làm mới", onclick: () => go(cwd) }, "↻")),
      search, h("span", { class: "tb-spacer" }),
      h("div", { class: "od-group" },
        h("button", { class: "btn", title: "Mở thư mục này trong File Explorer", onclick: () => api("/open-path", { body: { path: cwd } }).catch((e) => toast(e.message, "error")) }, "Explorer"),
        h("button", { class: "btn", title: "Mở thư mục này trong Code", onclick: () => bus.emit("open-folder-in-code", cwd) }, "Code"),
        h("button", { class: "btn", title: "Mở thư mục này trong Arke", onclick: () => bus.emit("open-in-arke", cwd) }, "Arke")),
      h("button", { class: "btn primary", onclick: openWeb }, "OneDrive trên web")),
    h("div", { class: "od-sub" }, crumbs, h("span", { class: "tb-spacer" }), info),
    h("div", { class: "od-card" },
      h("div", { class: "od-list" }, h("table", { class: "od-table" },
        h("colgroup", {}, h("col", { style: { width: "44px" } }), h("col", {}), h("col", { style: { width: "210px" } }), h("col", { style: { width: "150px" } }), h("col", { style: { width: "110px" } })),
        thead, tbody))),
    h("div", { class: "od-legend" }, ...Object.entries(STATE).map(([k, [i, t]]) => h("span", { class: "od-badge od-" + k }, i, " ", t)),
      h("span", { class: "od-hint" }, "Chuột phải: giữ trên máy / giải phóng dung lượng, mở bằng Code, Arke…")));

  async function go(path) {
    try {
      const r = await api("/onedrive/list", { body: { path } });
      cwd = r.path; items = r.items; selected.clear();
      store.set("onedrive.cwd", cwd);
      const rt = roots.find((x) => cwd.toLowerCase().startsWith(x.path.toLowerCase()));
      if (rt) rootSel.value = rt.path;
      search.value = ""; filter = "";
      draw();
    } catch (e) { toast(e.message, "error"); }
  }
  function up() {
    const rt = roots.find((x) => cwd.toLowerCase().startsWith(x.path.toLowerCase()));
    if (!rt || cwd.toLowerCase() === rt.path.toLowerCase()) return;
    go(cwd.slice(0, cwd.lastIndexOf("\\")) || rt.path);
  }
  function drawCrumbs() {
    const rt = roots.find((x) => cwd.toLowerCase().startsWith(x.path.toLowerCase()));
    const rel = cwd.slice(rt.path.length).split("\\").filter(Boolean);
    const parts = [h("a", { onclick: () => go(rt.path) }, rt.name)];
    let p = rt.path;
    for (const seg of rel) { p = join(p, seg); const target = p; parts.push(h("span", { class: "od-sep" }, "›"), h("a", { onclick: () => go(target) }, seg)); }
    crumbs.replaceChildren(...parts);
  }
  function openItem(it) {
    if (it.dir) return go(it.path);
    const ext = extname(it.name);
    if (ext === "mmd" || ext === "mermaid") return bus.emit("open-in-mermaid", it.path);
    if (TEXT.has(ext) || TEXT.has(it.name.toLowerCase())) return bus.emit("open-in-code", it.path);
    api("/open-path", { body: { path: it.path } }).catch((e) => toast(e.message, "error"));
  }
  async function pin(list, keep) {
    const r = await api("/onedrive/pin", { body: { paths: list.map((x) => x.path), keep } }).catch((e) => ({ errors: [e.message] }));
    toast(r.errors?.length ? r.errors.join("\n") : keep ? "Đã đặt: luôn giữ trên máy này (OneDrive sẽ tải về)" : "Đã giải phóng dung lượng (chỉ giữ trên mạng)", r.errors?.length ? "error" : "ok");
    setTimeout(() => go(cwd), 800);
  }
  function menu(e, it) {
    if (!selected.has(it.path)) { selected = new Set([it.path]); draw(); }
    const sel = items.filter((x) => selected.has(x.path));
    contextMenu(e, [
      { label: it.dir ? "Mở thư mục" : "Mở", action: () => openItem(it) },
      !it.dir && { label: "Mở trong Code", action: () => bus.emit("open-in-code", it.path) },
      !it.dir && { label: "Mở bằng ứng dụng mặc định", action: () => api("/open-path", { body: { path: it.path } }) },
      it.dir && { label: "Mở thư mục trong Code", action: () => bus.emit("open-folder-in-code", it.path) },
      it.dir && { label: "Mở Terminal tại đây", action: () => bus.emit("terminal-at", it.path) },
      it.dir && { label: "Mở trong Git", action: () => bus.emit("open-in-git", it.path) },
      { label: it.dir ? "Mở trong Arke" : "Mở thư mục chứa trong Arke", action: () => bus.emit("open-in-arke", it.path) },
      { label: "Hiện trong Explorer", action: () => api("/open-path", { body: { path: it.path, reveal: true } }) },
      "-",
      { label: `Luôn giữ trên máy này${sel.length > 1 ? ` (${sel.length})` : ""}`, action: () => pin(sel, true) },
      { label: `Giải phóng dung lượng${sel.length > 1 ? ` (${sel.length})` : ""}`, action: () => pin(sel, false) },
      "-",
      { label: "Copy đường dẫn", action: () => copyText(it.path) },
    ]);
  }
  function draw() {
    drawCrumbs();
    thead.replaceChildren(h("tr", {}, h("th", {}), th("name", "Tên"), th("state", "Trạng thái"), th("mtime", "Sửa đổi", "num"), th("size", "Kích thước", "num")));
    const k = sort.key, dir = sort.asc ? 1 : -1;
    const shown = items.filter((x) => !filter || x.name.toLowerCase().includes(filter)).sort((a, b) =>
      (b.dir - a.dir) || (k === "name" ? a.name.localeCompare(b.name, undefined, { numeric: true, sensitivity: "base" }) : k === "state" ? a.state.localeCompare(b.state) : (a[k] - b[k])) * dir);
    const total = shown.filter((x) => !x.dir).reduce((a, x) => a + x.size, 0);
    info.textContent = `${shown.length} mục · ${fmtSize(total)} · ${shown.filter((x) => x.state === "cloud").length} chỉ trên mạng`;
    tbody.replaceChildren(...(shown.length ? shown.map((it) => {
      const [si, st] = STATE[it.state] || ["", ""];
      const tr = h("tr", { class: "od-row" + (selected.has(it.path) ? " sel" : ""), title: it.path,
        onclick: (e) => {
          if (e.ctrlKey) selected.has(it.path) ? selected.delete(it.path) : selected.add(it.path);
          else selected = new Set([it.path]);
          draw();
        },
        ondblclick: () => openItem(it), oncontextmenu: (e) => menu(e, it) },
        h("td", { class: "od-ic" }, icon(it)), h("td", { class: "od-name" }, it.name),
        h("td", { title: st }, si ? h("span", { class: "od-badge od-" + it.state }, si, " ", st) : ""),
        h("td", { class: "num muted", title: fmtDate(it.mtime) }, relTime(it.mtime)),
        h("td", { class: "num muted" }, it.dir ? "" : fmtSize(it.size)));
      return tr;
    }) : [h("tr", {}, h("td", { colspan: 5, class: "od-empty" }, filter ? "Không có mục khớp." : "Thư mục trống."))]));
  }
  root.addEventListener("keydown", (e) => { if (e.key === "Backspace" && document.activeElement !== search) up(); });
  await go(cwd);
  return { onShow() { go(cwd); } };
}
