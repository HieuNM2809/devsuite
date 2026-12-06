// Git: Fork-like Git client — repository tabs, branches/remotes/tags/stashes sidebar, commit graph,
// commit details with diffs, local changes with file and hunk staging, fetch/pull/push/stash.
import {
  git as runGit, fs, h, store, toast, modal, prompt, confirmBox, alertBox, pickFolder, pickSave, contextMenu, dropdown, splitter,
  basename, dirname, join, bus, copyText, relTime, fmtDate, esc, api,
} from "../core.js";
import { currentView } from "../main.js";
import { mountDiffView } from "../diffview.js";

const COLORS = ["#4f8cff", "#e5534b", "#5fb760", "#d6a83a", "#a77bdb", "#44b3c2", "#e08a3c", "#d46ba8", "#8fbf3f", "#6c8ebf"];
const ROW_H = 26, LANE_W = 14;
const I = (d) => `<svg viewBox="0 0 24 24">${d}</svg>`;
const ICONS = {
  fetch: I('<path d="M12 4v11M7 10l5 5 5-5M5 20h14"/>'),
  pull: I('<path d="M12 3v13M6 10l6 6 6-6"/><circle cx="12" cy="20" r="1.5"/>'),
  push: I('<path d="M12 21V8M6 14l6-6 6 6"/><path d="M5 4h14"/>'),
  stash: I('<path d="M4 7h16v4H4zM6 11v8h12v-8M10 15h4"/>'),
  pop: I('<path d="M4 13h16v4H4zM12 3v7M9 7l3 3 3-3"/>'),
  branch: I('<circle cx="6" cy="5" r="2"/><circle cx="6" cy="19" r="2"/><circle cx="18" cy="7" r="2"/><path d="M6 7v10M18 9c0 4-6 3-11 7"/>'),
  merge: I('<circle cx="6" cy="5" r="2"/><circle cx="6" cy="19" r="2"/><circle cx="18" cy="15" r="2"/><path d="M6 7v10M7 6c3 6 6 8 9 9"/>'),
  term: I('<path d="M4 6l6 6-6 6M12 18h8"/>'),
  code: I('<path d="M8 7l-5 5 5 5M16 7l5 5-5 5"/>'),
  arke: I('<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>'),
  refresh: I('<path d="M20 11a8 8 0 1 0-2.3 5.7M20 5v6h-6"/>'),
  tag: I('<path d="M3 12V4h8l10 10-8 8z"/><circle cx="7.5" cy="8.5" r="1.3"/>'),
  remote: I('<path d="M4 15a5 5 0 0 1 3-9 6 6 0 0 1 11 2 4 4 0 0 1 0 8H7"/>'),
  changes: I('<path d="M6 3h9l4 4v14H6z"/><path d="M10 13h5M12.5 10.5v5"/>'),
  commits: I('<circle cx="12" cy="12" r="3"/><path d="M12 3v6M12 15v6"/>'),
  review: I('<path d="M3 12s3.5-6 9-6 9 6 9 6-3.5 6-9 6-9-6-9-6z"/><circle cx="12" cy="12" r="2.5"/>'),
};

export async function mount(el) {
  const root = h("div", { class: "git-root" });
  el.append(root);
  const repoTabs = h("div", { class: "repo-tabs" });
  const busyEl = h("div", { class: "busy", style: { display: "none" } }, h("span", { class: "spinner" }), h("span", { class: "busy-text" }));
  const toolbar = h("div", { class: "toolbar", style: { position: "relative" } });
  const body = h("div", { class: "git-body" });
  root.append(repoTabs, toolbar, body);

  let repos = store.get("git.repos", []); // [{path}]
  let cur = null; // current repo state
  const states = new Map();

  // ---------- helpers ----------
  const g = (args, opts) => runGit(cur.path, args, opts);
  let busyCount = 0;
  async function busy(text, fn) {
    busyCount++;
    busyEl.style.display = "flex";
    busyEl.querySelector(".busy-text").textContent = text;
    try { return await fn(); } finally { if (--busyCount === 0) busyEl.style.display = "none"; }
  }
  async function op(text, args, { refresh = true, quiet = false, input } = {}) {
    try {
      const r = await busy(text, () => g(args, { input }));
      const out = (r.stdout + "\n" + r.stderr).trim();
      if (!quiet) toast(out ? `${text}: xong\n${out.split("\n").slice(-4).join("\n")}` : `${text}: xong`, "ok");
      return r;
    } catch (e) {
      alertBox(`${text} thất bại`, e.message);
      return null;
    } finally {
      if (refresh) { await reload(); bus.emit("git-changed", cur.path); }
    }
  }

  // ---------- repos ----------
  function saveRepos() { store.set("git.repos", repos); store.set("git.active", cur?.path || null); }
  async function openRepo(path) {
    if (!path) return;
    const r = await runGit(path, ["rev-parse", "--show-toplevel"], { allowFail: true }).catch((e) => ({ code: 1, stderr: e.message }));
    if (r.code !== 0) {
      if (await confirmBox("Không phải git repository", `${path}\nkhông nằm trong git repository. Khởi tạo repository mới tại đây?`, "git init")) {
        try { await runGit(path, ["init"]); return openRepo(path); } catch (e) { return alertBox("git init thất bại", e.message); }
      }
      return;
    }
    const top = r.stdout.trim().replace(/\//g, "\\");
    if (!repos.some((x) => x.path.toLowerCase() === top.toLowerCase())) repos.push({ path: top });
    const rec = store.get("git.recent", []).filter((x) => x.toLowerCase() !== top.toLowerCase());
    rec.unshift(top); store.set("git.recent", rec.slice(0, 15));
    await selectRepo(repos.find((x) => x.path.toLowerCase() === top.toLowerCase()).path);
  }
  async function selectRepo(path) {
    if (!states.has(path)) states.set(path, { path, view: "review", showAll: true, filter: "", commits: [], status: null, refs: null, selSha: null, selFile: null, selChange: null });
    cur = states.get(path);
    saveRepos();
    renderTabs();
    renderLayout();
    await reload();
  }
  function closeRepo(path) {
    repos = repos.filter((x) => x.path !== path);
    states.delete(path);
    if (cur?.path === path) { cur = null; if (repos.length) return selectRepo(repos[repos.length - 1].path); }
    saveRepos(); renderTabs(); renderLayout();
  }
  function renderTabs() {
    repoTabs.replaceChildren(
      ...repos.map((r) => h("div", { class: "repo-tab" + (cur?.path === r.path ? " active" : ""), title: r.path, onclick: () => selectRepo(r.path), onauxclick: (e) => e.button === 1 && closeRepo(r.path) },
        basename(r.path), h("span", { class: "x", onclick: (e) => { e.stopPropagation(); closeRepo(r.path); } }, "✕"))),
      h("div", { class: "repo-tab add", title: "Mở / clone repository", onclick: (e) => dropdown(e.currentTarget, [
        { label: "Mở repository…", action: async () => openRepo(await pickFolder("Mở repository")) },
        { label: "Clone repository…", action: () => cloneDialog() },
        { label: "Khởi tạo repository mới…", action: () => initDialog() },
      ]) }, "+"));
  }
  async function cloneDialog() {
    const url = h("input", { class: "input", placeholder: "https://github.com/user/repo.git" });
    const dir = h("input", { class: "input", value: store.get("git.cloneDir", "") });
    const ok = await modal({ title: "Clone repository", width: "520px", body: h("div", {},
      h("div", { class: "label" }, "URL"), url,
      h("div", { class: "label", style: { marginTop: "8px" } }, "Thư mục cha"),
      h("div", { class: "field-row" }, dir, h("button", { class: "btn", onclick: async () => { const d = await pickFolder("Chọn thư mục"); if (d) dir.value = d; } }, "…"))),
    buttons: [{ label: "Huỷ", value: false }, { label: "Clone", value: true, primary: true }] });
    if (!ok || !url.value.trim() || !dir.value.trim()) return;
    store.set("git.cloneDir", dir.value.trim());
    const name = basename(url.value.trim()).replace(/\.git$/, "");
    try {
      await busy("Đang clone…", () => runGit(dir.value.trim(), ["clone", "--progress", url.value.trim(), name]));
      toast("Clone xong", "ok");
      openRepo(join(dir.value.trim(), name));
    } catch (e) { alertBox("Clone thất bại", e.message); }
  }
  async function initDialog() {
    const d = await pickFolder("Chọn thư mục cho repository mới");
    if (!d) return;
    try { await runGit(d, ["init"]); openRepo(d); } catch (e) { alertBox("git init thất bại", e.message); }
  }

  // ---------- layout ----------
  const side = h("div", { class: "git-side" });
  const vsplit = h("div", { class: "vsplit" });
  const main = h("div", { class: "git-main" });
  splitter(vsplit, side, { key: "git.side", min: 160, max: 500 });

  function renderLayout() {
    if (!cur) {
      toolbar.style.display = "none";
      const rec = store.get("git.recent", []);
      body.replaceChildren(h("div", { class: "git-empty" },
        h("h2", {}, "DevSuite Git"),
        h("div", { class: "muted" }, "Client Git kiểu Fork: đồ thị commit, stage từng hunk, branch, stash, fetch/pull/push."),
        h("div", { class: "field-row" },
          h("button", { class: "btn primary", onclick: async () => openRepo(await pickFolder("Mở repository")) }, "Mở repository"),
          h("button", { class: "btn", onclick: () => cloneDialog() }, "Clone"),
          h("button", { class: "btn", onclick: () => initDialog() }, "Khởi tạo")),
        rec.length ? h("div", {}, h("div", { class: "muted", style: { margin: "10px 0 4px" } }, "Gần đây"), ...rec.slice(0, 8).map((p) => h("div", { class: "recent-repo", onclick: () => openRepo(p) }, p))) : null));
      return;
    }
    toolbar.style.display = "";
    body.replaceChildren(side, vsplit, main);
    renderToolbar();
  }
  function tb(icon, label, title, fn, disabled) {
    return h("button", { class: "tb-btn", title, disabled, onclick: fn }, h("span", { html: ICONS[icon] }), label);
  }
  function renderToolbar() {
    const st = cur.status;
    const ahead = st?.ahead || 0, behind = st?.behind || 0;
    toolbar.replaceChildren(
      tb("review", "Review", "Review code: so sánh với branch đích", () => setView("review")),
      h("div", { class: "tb-sep" }),
      tb("fetch", "Fetch", "git fetch --all --prune", () => op("Fetch", ["fetch", "--all", "--prune"])),
      tb("pull", behind ? `Pull ↓${behind}` : "Pull", "git pull", (e) => pullMenu(e.currentTarget)),
      tb("push", ahead ? `Push ↑${ahead}` : "Push", "git push", () => pushDialog()),
      h("div", { class: "tb-sep" }),
      tb("stash", "Stash", "Cất thay đổi (git stash)", () => stashDialog()),
      tb("pop", "Pop", "Lấy lại stash mới nhất", () => op("Stash pop", ["stash", "pop"]), !(cur.refs?.stashes?.length)),
      h("div", { class: "tb-sep" }),
      tb("branch", "Branch", "Tạo branch mới", () => newBranchDialog()),
      tb("merge", "Merge", "Merge branch vào branch hiện tại", (e) => mergeMenu(e.currentTarget)),
      h("div", { class: "tb-sep" }),
      tb("term", "Terminal", "Mở terminal tại repository", () => bus.emit("terminal-at", cur.path)),
      tb("code", "Code", "Mở repository trong Code", () => bus.emit("open-folder-in-code", cur.path)),
      tb("arke", "Arke", "Mở thư mục repository trong Arke", () => bus.emit("open-in-arke", cur.path)),
      h("div", { class: "tb-spacer" }),
      h("div", { class: "muted", style: { marginRight: "10px", fontSize: "12px" } }, st ? (st.head ? `⎇ ${st.head}` : "HEAD tách rời") + (st.upstream ? `  →  ${st.upstream}` : "") : ""),
      tb("refresh", "Làm mới", "Làm mới (F5)", () => reload()),
      busyEl);
  }
  function pullMenu(anchor) {
    dropdown(anchor, [
      { label: "Pull (mặc định)", action: () => op("Pull", ["pull"]) },
      { label: "Pull --rebase", action: () => op("Pull --rebase", ["pull", "--rebase"]) },
      { label: "Pull --ff-only", action: () => op("Pull --ff-only", ["pull", "--ff-only"]) },
    ]);
  }
  function mergeMenu(anchor) {
    const head = cur.status?.head;
    const items = (cur.refs?.locals || []).filter((b) => b.name !== head).map((b) => ({ label: b.name, action: () => mergeRef(b.name) }));
    const rem = (cur.refs?.remotes || []).filter((b) => !b.name.endsWith("/HEAD")).slice(0, 30).map((b) => ({ label: b.name, action: () => mergeRef(b.name) }));
    dropdown(anchor, items.length || rem.length ? [...items, items.length && rem.length ? "-" : null, ...rem] : [{ label: "Không có branch khác", disabled: true }]);
  }

  // ---------- loading (parsing + graph layout run in Rust: /api/git/snapshot) ----------
  async function reload() {
    if (!cur) return;
    const repo = cur;
    try {
      const snap = await api("/git/snapshot", { body: { repo: repo.path, all: repo.showAll, limit: repo.limit || 2000 } });
      if (repo !== cur) return;
      Object.assign(cur, { status: snap.status, refs: snap.refs, rows: snap.rows, count: snap.count, more: snap.more });
      if (cur.review && cur.review.data && !cur.review.head) cur.review.data = null; // working tree may have changed
      cur.graphW = Math.min(snap.lanes, 16) * LANE_W + 8;
      renderToolbar();
      renderSide();
      renderMain();
    } catch (e) {
      toast(e.message, "error");
    }
  }
  async function loadMore() {
    cur.limit = (cur.limit || 2000) + 2000;
    const top = listEl?.scrollTop || 0;
    await busy("Đang tải thêm commit…", reload);
    if (listEl) listEl.scrollTop = top;
  }
  // Parsed diff from Rust: { binary, hunks: [{ header, head, old, new, lines }] }
  const diffOf = (args) => api("/git/diff", { body: { repo: cur.path, args } });

  // ---------- side-by-side diff (WebStorm style) ----------
  // A "pair" names the two versions of a file: { orig, mod }, each { rev, path } (git object),
  // { worktree: true, path } (file on disk, editable) or { empty: true } (does not exist).
  let activeDv = null, dvSeq = 0;
  function closeDv() {
    if (activeDv?.isDirty()) activeDv.flush(); // autosave edits made in the diff (reads the text before disposing)
    activeDv?.dispose(); activeDv = null;
  }
  const splitMode = () => store.get("git.diffMode", "split") === "split";
  async function loadSide(s) {
    if (!s || s.empty) return { content: "" };
    if (s.worktree) {
      const r = await fs.read(join(cur.path, s.path.replace(/\//g, "\\"))).catch((e) => ({ error: e.message }));
      if (r.binary) return { binary: true };
      return r.error ? { content: "", missing: true } : { content: r.content, encoding: r.encoding };
    }
    return api("/git/show", { body: { repo: cur.path, rev: s.rev, path: s.path } }).catch((e) => ({ content: "", error: e.message }));
  }
  /** Header of a diff panel: status, path, view mode switch, history/blame/open buttons. */
  function diffHead({ title, status, pair, rerender, extra }) {
    return h("div", { class: "diff-file-head" },
      h("span", { class: "st-badge st-" + (status === "?" ? "Q" : status || "M") }, status === "?" ? "+" : status || "M"), h("span", { class: "grow" }, title || ""),
      ...(extra || []),
      pair && rerender ? segToggle(rerender) : null,
      title && cur ? h("button", { class: "btn", onclick: () => showFileView(title, "history") }, "Lịch sử") : null,
      title && cur && status !== "D" && status !== "?" ? h("button", { class: "btn", onclick: () => showFileView(title, "blame") }, "Blame") : null,
      title && cur ? h("button", { class: "btn", onclick: () => bus.emit("open-in-code", join(cur.path, title.replace(/\//g, "\\"))) }, "Mở trong Code") : null);
  }
  /** Mounts the Monaco diff viewer for a pair into `target`. `dv` = extra viewer options. */
  async function sideBySide(target, pair, { head, dv = {}, fallback } = {}) {
    const my = ++dvSeq;
    closeDv();
    target.classList.remove("diff-wrap");
    target.classList.add("dv-host");
    target.replaceChildren(head, h("div", { class: "empty" }, "Đang tải…"));
    const [a, b] = await Promise.all([loadSide(pair.orig), loadSide(pair.mod)]);
    if (my !== dvSeq) return null;
    if (a.binary || b.binary) { target.replaceChildren(head, h("div", { class: "empty" }, "File nhị phân — không so sánh nội dung được.")); return null; }
    if (a.tooLarge || b.tooLarge) { target.classList.remove("dv-host"); return fallback?.(); }
    const path = pair.mod.path || pair.orig.path || "";
    const label = (s) => s.empty ? "(không có)" : s.worktree ? "Working tree (đang sửa)" : s.rev === ":" ? "Index (đã stage)" : /^[0-9a-f]{40}$/.test(s.rev) ? s.rev.slice(0, 7) : s.rev;
    const inst = await mountDiffView(target, {
      path, original: a.content, modified: b.content, head,
      leftTitle: `${label(pair.orig)}${pair.orig.path && pair.orig.path !== path ? " · " + pair.orig.path : ""}`, rightTitle: label(pair.mod),
      editable: !!pair.mod.worktree && !b.missing,
      onSave: async (text) => {
        try { await fs.write(join(cur.path, path.replace(/\//g, "\\")), text, b.encoding); toast("Đã lưu " + path, "ok"); bus.emit("git-changed", cur.path); }
        catch (e) { toast(e.message, "error"); throw e; }
      },
      ...dv,
    });
    if (my !== dvSeq) { inst.dispose(); return null; }
    activeDv = inst;
    return inst;
  }
  /** Shows one file's change: side-by-side when a pair is known and that mode is on, else the unified table. */
  async function showDiff(target, o) {
    const rerender = () => showDiff(target, o);
    if (o.pair && splitMode()) return sideBySide(target, o.pair, { head: diffHead({ ...o, rerender }), fallback: () => unified() });
    return unified();
    async function unified() {
      const my = ++dvSeq;
      closeDv();
      target.classList.remove("dv-host");
      const d = await o.table().catch((e) => ({ error: e.message, hunks: [] }));
      if (my !== dvSeq) return;
      renderDiff(target, d, { ...o, rerender });
    }
  }

  // ---------- graph ----------
  function graphSvg(c) {
    const { idx, segs } = c.g;
    const x = (i) => i * LANE_W + LANE_W / 2 + 2;
    const mid = ROW_H / 2;
    const col = (i) => COLORS[i % COLORS.length];
    let s = "";
    for (const [a, b, kind, color] of segs) {
      const y1 = kind === 2 ? mid : 0, y2 = kind === 1 ? mid : ROW_H;
      const x1 = x(a), x2 = x(b);
      s += x1 === x2 ? `<line x1="${x1}" y1="${y1}" x2="${x2}" y2="${y2}" stroke="${col(color)}" stroke-width="2"/>`
        : `<path d="M${x1} ${y1} C ${x1} ${(y1 + y2) / 2}, ${x2} ${(y1 + y2) / 2}, ${x2} ${y2}" stroke="${col(color)}" stroke-width="2" fill="none"/>`;
    }
    const dot = c.wip
      ? `<circle cx="${x(idx)}" cy="${mid}" r="4.5" fill="var(--bg)" stroke="${col(idx)}" stroke-width="2" stroke-dasharray="2 2"/>`
      : c.parents.length > 1 ? `<circle cx="${x(idx)}" cy="${mid}" r="4" fill="var(--bg)" stroke="${col(idx)}" stroke-width="2.5"/>`
        : `<circle cx="${x(idx)}" cy="${mid}" r="4.5" fill="${col(idx)}"/>`;
    return `<svg width="${cur.graphW}" height="${ROW_H}">${s}${dot}</svg>`;
  }

  // ---------- sidebar ----------
  const collapsed = store.get("git.collapsed", { tags: true });
  function renderSide() {
    const r = cur.refs, st = cur.status;
    if (!r || !st) return;
    const nChanges = st.staged.length + st.unstaged.length;
    const sec = (key, title, count, children) => {
      const open = !collapsed[key];
      return [h("div", { class: "sec", onclick: () => { collapsed[key] = open; store.set("git.collapsed", collapsed); renderSide(); } }, h("span", {}, (open ? "▾ " : "▸ ") + title), h("span", {}, count)), ...(open ? [children].flat() : [])];
    };
    const item = (icon, name, opts = {}) => h("div", { class: "item" + (opts.sel ? " sel" : "") + (opts.head ? " head" : "") + (opts.cls ? " " + opts.cls : ""), title: opts.title || name, onclick: opts.click, ondblclick: opts.dbl, oncontextmenu: opts.ctx },
      h("span", { html: ICONS[icon] || "" }), h("span", { class: "nm" }, name), opts.extra || null);
    // remotes grouped
    const byRemote = {};
    for (const b of r.remotes) { const [rm, ...rest] = b.name.split("/"); if (rest.join("/") === "HEAD") continue; (byRemote[rm] ||= []).push({ ...b, short: rest.join("/") }); }
    side.replaceChildren(
      item("review", "Review code", { sel: cur.view === "review", click: () => setView("review"), title: "So sánh branch / working tree với branch đích, kiểm tra tự động, nhận xét theo dòng" }),
      item("changes", "Thay đổi chưa commit", { sel: cur.view === "changes", click: () => setView("changes"), extra: nChanges ? h("span", { class: "badge" }, nChanges) : null }),
      item("commits", "Tất cả commit", { sel: cur.view === "commits", click: () => setView("commits") }),
      ...sec("branches", "Branches", r.locals.length, r.locals.map((b) => item("branch", b.name, {
        head: b.head, title: b.name + (b.upstream ? ` → ${b.upstream}` : ""),
        extra: b.track ? h("span", { class: "trk" }, b.track.replace("[", "").replace("]", "").replace("ahead ", "↑").replace("behind ", "↓")) : null,
        click: () => jumpTo(b.sha), dbl: () => !b.head && checkout(b.name), ctx: (e) => branchMenu(e, b),
      }))),
      ...sec("remotes", "Remotes", r.remoteNames.length, Object.keys(byRemote).length ? Object.entries(byRemote).map(([rm, list]) => h("div", {},
        item("remote", rm, { title: cur.refs.remoteUrls?.[rm] || rm, ctx: (e) => remoteMenu(e, rm) }),
        h("div", { class: "group" }, list.map((b) => item("branch", b.short, { title: b.name, click: () => jumpTo(b.sha), dbl: () => checkoutRemote(b.name), ctx: (e) => remoteBranchMenu(e, b) }))))) : r.remoteNames.map((rm) => item("remote", rm, { ctx: (e) => remoteMenu(e, rm) }))).concat(collapsed.remotes ? [] : [h("div", { class: "item add-item", onclick: () => remoteDialog() }, h("span", {}, "＋"), h("span", { class: "nm" }, "Thêm remote…"))]),
      ...sec("tags", "Tags", r.tags.length, r.tags.map((t) => item("tag", t.name, { click: () => jumpTo(t.sha), ctx: (e) => tagMenu(e, t) }))),
      ...sec("stashes", "Stashes", r.stashes.length, r.stashes.map((s) => item("stash", s.msg, { title: `${s.ref}: ${s.msg}`, sel: cur.view === "commits" && cur.selSha === s.sha, click: () => { setView("commits", false); selectCommit({ sha: s.sha, stash: s }); }, ctx: (e) => stashMenu(e, s) }))),
    );
  }
  function setView(v, render = true) {
    cur.view = v;
    if (render) { renderSide(); renderMain(); }
  }

  // ---------- main area ----------
  let listEl, diffEl, filesEl, infoEl;
  function renderMain() {
    closeDv(); ++dvSeq;
    if (cur.view === "changes") return renderChanges();
    if (cur.view === "file") return renderFileView();
    if (cur.view === "review") return renderReview();
    renderCommits();
  }

  // ===== commits view =====
  function renderCommits() {
    const filterIn = h("input", { class: "input", placeholder: "Lọc theo message, tác giả, SHA…", value: cur.filter });
    filterIn.oninput = () => { cur.filter = filterIn.value; drawList(true); };
    const allChk = h("input", { type: "checkbox" });
    allChk.checked = cur.showAll;
    allChk.onchange = async () => { cur.showAll = allChk.checked; await reload(); };
    listEl = h("div", { class: "commit-list", tabindex: "0" });
    const spacer = h("div", { style: { position: "relative" } });
    listEl.append(spacer);
    listEl.onscroll = () => drawList();
    listEl.onkeydown = (e) => {
      const rows = visibleRows();
      const i = rows.findIndex((c) => c.sha === cur.selSha);
      if (e.key === "ArrowDown" && i < rows.length - 1) { e.preventDefault(); selectCommit(rows[i + 1]); ensureVisible(i + 1); }
      if (e.key === "ArrowUp" && i > 0) { e.preventDefault(); selectCommit(rows[i - 1]); ensureVisible(i - 1); }
    };
    const top = h("div", { class: "git-top" },
      h("div", { class: "commit-filter" }, filterIn, h("label", { class: "check" }, allChk, "Tất cả branch"), h("span", { class: "tb-spacer" }), h("span", { class: "muted", style: { fontSize: "12px" } }, `${cur.count} commit`), cur.more ? h("button", { class: "btn", style: { marginLeft: "6px" }, title: "Tải thêm 2000 commit cũ hơn", onclick: () => loadMore() }, "Tải thêm") : null),
      h("div", { class: "commit-head-row" }, h("span", { style: { flex: 1, paddingLeft: "10px" } }, "Mô tả"), h("span", { style: { width: "150px" } }, "Tác giả"), h("span", { style: { width: "130px" } }, "Ngày"), h("span", { style: { width: "70px" } }, "SHA")),
      listEl);
    const hs = h("div", { class: "hsplit" });
    infoEl = h("div", { class: "details-info" });
    filesEl = h("div", { class: "file-list" });
    diffEl = h("div", { class: "diff-view" });
    const filesBox = h("div", { class: "details-files" }, infoEl, filesEl);
    const fs2 = h("div", { class: "vsplit" });
    const bottom = h("div", { class: "git-bottom" }, h("div", { class: "details" }, filesBox, fs2, diffEl));
    splitter(hs, bottom, { vertical: true, invert: true, key: "git.bottom", min: 100, max: 1200 });
    splitter(fs2, filesBox, { key: "git.files", min: 180, max: 700 });
    main.replaceChildren(top, hs, bottom);
    drawList(true);
    if (cur.selSha) { const c = cur.rows.find((x) => x.sha === cur.selSha); if (c) selectCommit(c, true); else if (cur.selStash) selectCommit({ sha: cur.selSha, stash: cur.selStash }, true); else showNoCommit(); }
    else showNoCommit();
  }
  function showNoCommit() { infoEl.replaceChildren(h("div", { class: "muted" }, "Chọn một commit để xem chi tiết.")); filesEl.replaceChildren(); diffEl.replaceChildren(); }
  let filtered = null;
  function visibleRows() { return filtered || cur.rows || []; }
  function ensureVisible(i) {
    const y = i * ROW_H;
    if (y < listEl.scrollTop) listEl.scrollTop = y;
    else if (y + ROW_H > listEl.scrollTop + listEl.clientHeight) listEl.scrollTop = y + ROW_H - listEl.clientHeight;
  }
  function drawList(recompute) {
    if (!listEl) return;
    if (recompute) {
      const q = cur.filter.trim().toLowerCase();
      filtered = q ? cur.rows.filter((c) => !c.wip && (c.subject.toLowerCase().includes(q) || c.author.toLowerCase().includes(q) || c.sha.startsWith(q) || (c.email || "").toLowerCase().includes(q))) : null;
    }
    const rows = visibleRows();
    const spacer = listEl.firstChild;
    spacer.style.height = rows.length * ROW_H + "px";
    const start = Math.max(0, Math.floor(listEl.scrollTop / ROW_H) - 10);
    const end = Math.min(rows.length, start + Math.ceil(listEl.clientHeight / ROW_H) + 25);
    const frag = [];
    const showGraph = !filtered;
    for (let i = start; i < end; i++) {
      const c = rows[i];
      const refs = (cur.refs?.bySha[c.sha] || []).slice().sort((a, b) => ["head", "local", "remote", "tag"].indexOf(a.type) - ["head", "local", "remote", "tag"].indexOf(b.type));
      const stash = cur.refs?.stashes.find((s) => s.sha === c.sha);
      const row = h("div", { class: "commit-row" + (c.sha === cur.selSha ? " sel" : "") + (c.wip ? " wip" : ""), style: { top: i * ROW_H + "px" } },
        showGraph ? h("div", { class: "c-graph", html: graphSvg(c) }) : h("div", { style: { width: "10px" } }),
        h("div", { class: "c-msg" }, ...refs.map((r) => h("span", { class: "ref " + r.type, title: r.name }, (r.type === "tag" ? "🏷 " : "") + r.name)), stash ? h("span", { class: "ref stash" }, stash.ref) : null, h("span", { class: "subj", title: c.subject }, c.subject)),
        h("div", { class: "c-author", title: c.email || "" }, c.author),
        h("div", { class: "c-date", title: c.wip ? "" : fmtDate(c.time) }, c.wip ? "" : relTime(c.time)),
        h("div", { class: "c-sha" }, c.wip ? "" : c.sha.slice(0, 7)));
      row.onclick = () => selectCommit(c);
      row.ondblclick = () => { if (c.wip) setView("changes"); };
      row.oncontextmenu = (e) => { if (!c.wip) { selectCommit(c); commitMenu(e, c); } };
      frag.push(row);
    }
    spacer.replaceChildren(...frag);
  }
  function jumpTo(sha) {
    if (cur.view !== "commits") setView("commits");
    cur.filter = "";
    const rows = visibleRows();
    const i = rows.findIndex((c) => c.sha === sha);
    if (i === -1) return toast(cur.more ? "Commit chưa được tải — bấm \"Tải thêm\" để tải commit cũ hơn" : "Không tìm thấy commit trong danh sách", "error");
    selectCommit(rows[i]);
    listEl.scrollTop = Math.max(0, i * ROW_H - listEl.clientHeight / 2);
    drawList();
  }
  async function selectCommit(c, keepFile = false) {
    if (c.wip) { cur.selSha = "WIP"; drawList(); return showWipSummary(); }
    if (cur.selSha !== c.sha) keepFile = false;
    cur.selSha = c.sha;
    cur.selStash = c.stash || null;
    drawList();
    if (!infoEl) return;
    const sha = c.sha;
    // meta + changed files (vs first parent; stash: plus untracked files) parsed in Rust
    const d = await api("/git/commit", { body: { repo: cur.path, sha, stash: !!c.stash } }).catch((e) => { toast(e.message, "error"); return null; });
    if (!d || cur.selSha !== sha) return;
    const parents = d.parents;
    infoEl.replaceChildren(
      h("div", { class: "kv" },
        h("b", {}, "SHA"), h("a", { title: "Copy", onclick: () => copyText(d.sha) }, d.sha.slice(0, 12)),
        h("b", {}, "Tác giả"), h("span", {}, `${d.author} <${d.email}>`),
        h("b", {}, "Ngày"), h("span", {}, fmtDate(d.time) + (d.committer !== d.author ? `  (commit bởi ${d.committer})` : "")),
        parents.length ? h("b", {}, parents.length > 1 ? "Parents" : "Parent") : null,
        parents.length ? h("span", {}, ...parents.map((p) => h("a", { onclick: () => jumpTo(p), style: { marginRight: "8px" } }, p.slice(0, 7)))) : null),
      h("div", { class: "msg" }, d.subject, d.body ? h("div", { class: "body" }, d.body) : null));
    const base = d.base;
    const files = d.files;
    cur.commitFiles = files;
    filesEl.replaceChildren(...files.map((f) => fileRow(f, () => showCommitFile(sha, base, f), (e) => contextMenu(e, [
      { label: "Mở file trong Code", action: () => bus.emit("open-in-code", join(cur.path, f.path.replace(/\//g, "\\"))) },
      { label: "Lịch sử file", action: () => showFileView(f.path, "history") },
      { label: "Blame", disabled: f.st === "D", action: () => showFileView(f.path, "blame", sha) },
      { label: "Copy đường dẫn", action: () => copyText(f.path) },
      { label: "Khôi phục file về phiên bản này", action: () => op("Checkout file", ["checkout", sha, "--", f.path]) },
    ]))));
    const pick = (keepFile && files.find((f) => f.path === cur.selFile)) || files[0];
    if (pick) showCommitFile(sha, base, pick); else diffEl.replaceChildren(h("div", { class: "empty" }, "Commit không thay đổi file nào."));
  }
  function fileRow(f, click, ctx, extra) {
    const name = basename(f.path), dir = f.path.includes("/") ? f.path.slice(0, f.path.lastIndexOf("/")) : "";
    const badge = f.st === "?" ? "+" : f.st;
    const row = h("div", { class: "file-row" + (cur.selFile === f.path ? " sel" : ""), title: (f.orig ? f.orig + " → " : "") + f.path },
      h("span", { class: "st-badge st-" + (f.st === "?" ? "Q" : f.st) }, badge), h("span", { class: "fname" }, name), h("span", { class: "fdir" }, dir), extra || null);
    row.onclick = () => { row.parentElement?.querySelectorAll(".file-row.sel").forEach((x) => x.classList.remove("sel")); row.classList.add("sel"); click(); };
    if (ctx) row.oncontextmenu = ctx;
    return row;
  }
  async function showCommitFile(sha, base, f) {
    cur.selFile = f.path;
    const args = f.untrackedOf ? ["show", "--format=", f.untrackedOf, "--", f.path]
      : base ? ["diff", "-M", base, sha, "--", ...(f.orig ? [f.orig] : []), f.path] : ["show", "--format=", "-M", sha, "--", f.path];
    const pair = f.untrackedOf ? { orig: { empty: true }, mod: { rev: f.untrackedOf, path: f.path } }
      : { orig: base ? { rev: base, path: f.orig || f.path } : { empty: true }, mod: f.st === "D" ? { empty: true, path: f.path } : { rev: sha, path: f.path } };
    if (base && f.st === "A") pair.orig = { empty: true };
    showDiff(diffEl, { title: f.path, status: f.st, pair, table: () => diffOf(args) });
  }
  function showWipSummary() {
    const st = cur.status;
    infoEl.replaceChildren(h("div", {}, h("b", {}, "Thay đổi chưa commit"), h("div", { class: "muted" }, `${st.staged.length} file đã stage, ${st.unstaged.length} file chưa stage`), h("button", { class: "btn primary", style: { marginTop: "8px" }, onclick: () => setView("changes") }, "Mở Local Changes")));
    filesEl.replaceChildren(...[...st.staged, ...st.unstaged].map((f) => fileRow(f, () => { setView("changes"); })));
    diffEl.replaceChildren();
  }

  // ===== changes view =====
  function renderChanges() {
    const st = cur.status;
    if (!st) return;
    const unstagedList = h("div", { class: "file-list" });
    const stagedList = h("div", { class: "file-list" });
    diffEl = h("div", { class: "diff-view" });
    const msg = h("textarea", { class: "input", placeholder: "Commit message (Ctrl+Enter)" });
    msg.value = cur.draftMsg || "";
    msg.oninput = () => (cur.draftMsg = msg.value);
    const amend = h("input", { type: "checkbox" });
    amend.checked = !!cur.amend;
    amend.onchange = async () => {
      cur.amend = amend.checked;
      if (amend.checked && !msg.value.trim()) { const r = await g(["log", "-1", "--format=%B"], { allowFail: true }); msg.value = r.stdout.trim(); cur.draftMsg = msg.value; }
    };
    const pushAfter = h("input", { type: "checkbox" });
    pushAfter.checked = store.get("git.pushAfter", false);
    pushAfter.onchange = () => store.set("git.pushAfter", pushAfter.checked);
    const analyze = h("input", { type: "checkbox" });
    analyze.checked = store.get("git.analyze", true);
    analyze.onchange = () => store.set("git.analyze", analyze.checked);
    const commitBtn = h("button", { class: "btn primary", disabled: !st.staged.length && !amend.checked }, st.staged.length ? `Commit ${st.staged.length} file` : "Commit");
    const doCommit = async () => {
      if (!msg.value.trim()) return toast("Nhập commit message", "error");
      if (!st.staged.length && !amend.checked) return toast("Chưa có file nào được stage", "error");
      if (analyze.checked && st.staged.length && !(await preCommitCheck())) return;
      const args = ["commit", "-F", "-"];
      if (amend.checked) args.push("--amend");
      const r = await op("Commit", args, { input: msg.value, quiet: true, refresh: false });
      if (r) {
        cur.draftMsg = ""; cur.amend = false;
        toast("Đã commit: " + msg.value.split("\n")[0], "ok");
        if (pushAfter.checked) await pushCurrent();
      }
      await reload(); bus.emit("git-changed", cur.path);
    };
    commitBtn.onclick = doCommit;
    msg.onkeydown = (e) => { if (e.key === "Enter" && e.ctrlKey) doCommit(); };

    const conflictBar = st.conflicts ? h("div", { class: "changes-sec-head", style: { color: "var(--orange)" } }, `⚠ ${st.conflicts} file xung đột`, h("span", { class: "grow" }),
      h("button", { class: "btn", onclick: () => op("Merge --abort", ["merge", "--abort"]) }, "Huỷ merge"),
      h("button", { class: "btn", onclick: () => op("Rebase --abort", ["rebase", "--abort"]) }, "Huỷ rebase"),
      h("button", { class: "btn", onclick: () => op("Rebase --continue", ["-c", "core.editor=true", "rebase", "--continue"]) }, "Tiếp tục rebase")) : null;

    const left = h("div", { class: "changes-left" },
      conflictBar,
      h("div", { class: "changes-sec" },
        h("div", { class: "changes-sec-head" }, `Chưa stage (${st.unstaged.length})`, h("span", { class: "grow" }),
          st.unstaged.length ? h("button", { class: "btn", onclick: () => op("Stage tất cả", ["add", "-A"], { quiet: true }) }, "Stage tất cả") : null),
        unstagedList),
      h("div", { class: "changes-sec" },
        h("div", { class: "changes-sec-head" }, `Đã stage (${st.staged.length})`, h("span", { class: "grow" }),
          st.staged.length ? h("button", { class: "btn", onclick: () => unstage(st.staged.map((f) => f.path)) }, "Bỏ stage tất cả") : null),
        stagedList),
      h("div", { class: "commit-box" }, msg,
        h("div", { class: "row" }, h("label", { class: "check" }, amend, "Amend"), h("label", { class: "check" }, pushAfter, "Push sau khi commit"),
          h("label", { class: "check", title: "Như WebStorm: kiểm tra các dòng đã stage (secret, debug còn sót, TODO, xung đột…) trước khi commit" }, analyze, "Phân tích code"),
          h("span", { class: "tb-spacer" }), commitBtn)));
    const vs = h("div", { class: "vsplit" });
    splitter(vs, left, { key: "git.changes", min: 240, max: 800 });
    main.replaceChildren(h("div", { class: "changes" }, left, vs, diffEl));

    const fullPath = (p) => join(cur.path, p.replace(/\//g, "\\"));
    unstagedList.replaceChildren(...st.unstaged.map((f) => fileRow(f, () => showChange(f, false), (e) => contextMenu(e, [
      { label: "Stage", action: () => op("Stage", ["add", "--", f.path], { quiet: true }) },
      { label: f.untracked ? "Xoá file (chưa được track)" : "Huỷ thay đổi (discard)", danger: true, action: () => discard([f]) },
      "-",
      f.conflict && { label: "Đánh dấu đã giải quyết", action: () => op("Resolve", ["add", "--", f.path], { quiet: true }) },
      f.conflict && { label: "Dùng bản của mình (ours)", action: () => op("Ours", ["checkout", "--ours", "--", f.path], { quiet: true }) },
      f.conflict && { label: "Dùng bản của họ (theirs)", action: () => op("Theirs", ["checkout", "--theirs", "--", f.path], { quiet: true }) },
      f.conflict && "-",
      { label: "Mở trong Code", action: () => bus.emit("open-in-code", fullPath(f.path)) },
      { label: "Mở trong Notepad", action: () => bus.emit("open-in-notepad", fullPath(f.path)) },
      { label: "Hiện trong Arke", action: () => bus.emit("open-in-arke", fullPath(f.path)) },
      !f.untracked && { label: "Lịch sử file", action: () => showFileView(f.path, "history") },
      { label: "Copy đường dẫn", action: () => copyText(f.path) },
      f.untracked && { label: "Thêm vào .gitignore", action: () => ignore(f.path) },
    ]), h("button", { class: "icon-btn act-x", title: "Stage", onclick: (e) => { e.stopPropagation(); op("Stage", ["add", "--", f.path], { quiet: true }); } }, "+"))));
    stagedList.replaceChildren(...st.staged.map((f) => fileRow(f, () => showChange(f, true), (e) => contextMenu(e, [
      { label: "Bỏ stage", action: () => unstage([f.path]) },
      { label: "Mở trong Code", action: () => bus.emit("open-in-code", fullPath(f.path)) },
      { label: "Copy đường dẫn", action: () => copyText(f.path) },
    ]), h("button", { class: "icon-btn act-x", title: "Bỏ stage", onclick: (e) => { e.stopPropagation(); unstage([f.path]); } }, "−"))));
    for (const el of [unstagedList, stagedList]) el.ondblclick = (e) => { const row = e.target.closest(".file-row"); if (!row) return; const i = [...el.children].indexOf(row); const f = (el === unstagedList ? st.unstaged : st.staged)[i]; if (f) el === unstagedList ? op("Stage", ["add", "--", f.path], { quiet: true }) : unstage([f.path]); };

    const sel = cur.selChange && (cur.selChange.staged ? st.staged : st.unstaged).find((f) => f.path === cur.selChange.path);
    const first = sel ? [sel, cur.selChange.staged] : st.unstaged[0] ? [st.unstaged[0], false] : st.staged[0] ? [st.staged[0], true] : null;
    if (first) { cur.selFile = first[0].path; showChange(first[0], first[1]); [...(first[1] ? stagedList : unstagedList).children].forEach((r) => r.classList.toggle("sel", r.title.endsWith(first[0].path))); }
    else diffEl.replaceChildren(h("div", { class: "empty" }, "Không có thay đổi. Working tree sạch."));
  }
  async function showChange(f, staged) {
    cur.selChange = { path: f.path, staged };
    cur.selFile = f.path;
    if (f.untracked) {
      return showDiff(diffEl, { title: f.path, status: "?", pair: { orig: { empty: true }, mod: { worktree: true, path: f.path } }, table: async () => {
        const r = await fs.read(join(cur.path, f.path.replace(/\//g, "\\")));
        if (r.binary) return { binary: true, hunks: [] };
        const lines = r.content.replace(/\r\n/g, "\n").split("\n");
        if (lines[lines.length - 1] === "") lines.pop();
        return { binary: false, hunks: lines.length ? [{ header: [], head: `@@ -0,0 +1,${lines.length} @@`, old: 0, new: 1, lines: lines.map((l) => "+" + l) }] : [] };
      } });
    }
    // Staged: HEAD ↔ index. Unstaged: index ↔ working tree (editable, like WebStorm).
    const hasHead = cur.status?.oid && cur.status.oid !== "(initial)";
    const pair = f.conflict ? null : staged
      ? { orig: hasHead && f.st !== "A" ? { rev: "HEAD", path: f.orig || f.path } : { empty: true }, mod: f.st === "D" ? { empty: true, path: f.path } : { rev: ":", path: f.path } }
      : { orig: { rev: ":", path: f.path }, mod: f.st === "D" ? { empty: true, path: f.path } : { worktree: true, path: f.path } };
    showDiff(diffEl, { title: f.path, status: f.st, hunks: f.conflict ? null : staged ? "staged" : "unstaged", pair,
      table: () => diffOf(staged ? ["diff", "--cached", "-M", "--", f.path] : ["diff", "--", f.path]) });
  }
  // "Analyze code" before commit (as in WebStorm's commit dialog): run the review checks on the
  // staged lines only. Errors, warnings and new TODOs stop the commit until the user decides.
  async function preCommitCheck() {
    let r;
    try { r = await busy("Đang phân tích code trước khi commit…", () => api("/git/review", { body: { repo: cur.path, base: "HEAD", staged: true } })); }
    catch (e) { toast("Không phân tích được: " + e.message, "error"); return true; }
    const list = r.findings.filter((x) => x.sev !== "info" || x.rule === "todo")
      .sort((a, b) => SEV_ORDER[a.sev] - SEV_ORDER[b.sev] || a.path.localeCompare(b.path) || a.line - b.line);
    if (!list.length) return true;
    const count = (s) => list.filter((x) => x.sev === s).length;
    const body = h("div", { class: "pc-body" },
      h("div", { style: { marginBottom: "8px" } }, `Phân tích ${r.files.length} file đã stage: `,
        ...["error", "warning", "info"].filter(count).map((s) => h("span", { class: "rv-badge sev-" + s, style: { marginRight: "6px" } }, `${s === "info" ? "TODO" : SEV_LABEL[s]}: ${count(s)}`))),
      h("div", { class: "pc-list" }, ...list.slice(0, 200).map((x) => h("div", { class: "rv-finding" },
        h("div", {}, h("span", { class: "rv-badge sev-" + x.sev }, SEV_LABEL[x.sev]), " ", x.msg, h("span", { class: "muted" }, ` (${x.rule})`)),
        h("div", { class: "muted fv-meta" }, `${x.path}${x.line ? ":" + x.line : ""}`),
        x.text ? h("code", { class: "rv-code" }, x.text.trim()) : null))));
    const v = await modal({ title: "Phân tích code trước khi commit", width: "720px", body, buttons: [
      { label: "Huỷ", value: false },
      { label: "Xem lại trong Review", value: "review" },
      { label: count("error") ? "Vẫn commit" : "Commit", value: true, primary: !count("error"), danger: !!count("error") },
    ] });
    if (v === "review") { startReview(defaultBase(), ""); return false; }
    return v === true;
  }
  async function unstage(paths) {
    const hasHead = cur.status?.oid && cur.status.oid !== "(initial)";
    await op("Bỏ stage", hasHead ? ["restore", "--staged", "--", ...paths] : ["rm", "--cached", "-r", "-q", "--", ...paths], { quiet: true });
  }
  async function discard(files) {
    if (!(await confirmBox("Huỷ thay đổi", `Huỷ thay đổi của ${files.length === 1 ? files[0].path : files.length + " file"}?\nKhông thể hoàn tác.`, "Huỷ thay đổi", true))) return;
    const untracked = files.filter((f) => f.untracked).map((f) => f.path);
    const tracked = files.filter((f) => !f.untracked).map((f) => f.path);
    if (tracked.length) await op("Discard", ["checkout", "--", ...tracked], { quiet: true });
    if (untracked.length) await op("Xoá file", ["clean", "-f", "--", ...untracked], { quiet: true });
  }
  async function ignore(path) {
    const gi = join(cur.path, ".gitignore");
    const r = await fs.read(gi).catch(() => ({ content: "" }));
    const content = (r.content || "").replace(/\s*$/, "");
    await fs.write(gi, (content ? content + "\n" : "") + path + "\n");
    reload();
  }

  // ---------- diff renderer ----------
  function renderDiff(target, d, { title, status, hunks, pair, rerender } = {}) {
    const wrap = store.get("git.diffWrap", false);
    target.classList.remove("dv-host");
    target.classList.toggle("diff-wrap", wrap);
    const head = diffHead({ title, status, pair, rerender, extra: [
      h("label", { class: "check" }, h("input", { type: "checkbox", checked: wrap || null, onchange: (e) => { store.set("git.diffWrap", e.target.checked); target.classList.toggle("diff-wrap", e.target.checked); } }), "Wrap")] });
    if (d.error) { target.replaceChildren(head, h("div", { class: "empty" }, d.error)); return; }
    if (d.binary && !d.hunks.length) { target.replaceChildren(head, h("div", { class: "empty" }, "File nhị phân đã thay đổi.")); return; }
    if (!d.hunks.length) { target.replaceChildren(head, h("div", { class: "empty" }, "Không có khác biệt (hoặc chỉ đổi mode).")); return; }
    const LIMIT = 6000;
    let shown = 0;
    // Built as one HTML string: much faster than thousands of DOM calls for big diffs.
    let html = "";
    const btnHtml = (i) => !hunks ? "" : `<span class="hunk-btns">${hunks === "unstaged" ? `<button class="btn" data-act="stage" data-i="${i}">Stage hunk</button><button class="btn" data-act="discard" data-i="${i}">Huỷ hunk</button>` : `<button class="btn" data-act="unstage" data-i="${i}">Bỏ stage hunk</button>`}</span>`;
    d.hunks.forEach((hk, i) => {
      let oldN = hk.old, newN = hk.new;
      html += `<tr class="hunk"><td class="ln"></td><td class="ln"></td><td class="code">${btnHtml(i)}${esc(hk.head)}</td></tr>`;
      for (const raw of hk.lines) {
        if (++shown > LIMIT) continue;
        const l = raw.endsWith("\r") ? raw.slice(0, -1) : raw;
        const ch = l[0], body = esc(l.slice(1));
        if (ch === "+") html += `<tr class="add"><td class="ln"></td><td class="ln">${newN++}</td><td class="code">+${body}</td></tr>`;
        else if (ch === "-") html += `<tr class="del"><td class="ln">${oldN++}</td><td class="ln"></td><td class="code">-${body}</td></tr>`;
        else if (ch === "\\") html += `<tr class="meta"><td class="ln"></td><td class="ln"></td><td class="code">${esc(l)}</td></tr>`;
        else html += `<tr><td class="ln">${oldN++}</td><td class="ln">${newN++}</td><td class="code"> ${body}</td></tr>`;
      }
    });
    if (shown > LIMIT) html += `<tr class="meta"><td></td><td></td><td class="code">… còn ${shown - LIMIT} dòng nữa không hiển thị</td></tr>`;
    const table = h("table", { class: "diff-table" }, h("tbody", { html }));
    table.onclick = async (e) => {
      const b = e.target.closest("button[data-act]");
      if (!b) return;
      const hk = d.hunks[+b.dataset.i];
      if (b.dataset.act === "stage") applyHunk(hk, ["apply", "--cached", "--whitespace=nowarn", "-"], "Stage hunk");
      else if (b.dataset.act === "unstage") applyHunk(hk, ["apply", "--cached", "-R", "--whitespace=nowarn", "-"], "Unstage hunk");
      else if (await confirmBox("Huỷ hunk", "Huỷ thay đổi trong hunk này? Không thể hoàn tác.", "Huỷ hunk", true)) applyHunk(hk, ["apply", "-R", "--whitespace=nowarn", "-"], "Discard hunk");
    };
    target.replaceChildren(head, table);
  }
  async function applyHunk(hunk, args, label) {
    const patch = [...hunk.header, hunk.head, ...hunk.lines].join("\n") + "\n";
    await op(label, args, { input: patch, quiet: true });
  }

  // ===== file view: history (git log --follow) and blame, parsed in Rust =====
  async function showFileView(path, mode = "history", rev) {
    cur.fileView = { path, mode, rev };
    setView("file");
  }
  async function renderFileView() {
    const fv = cur.fileView;
    if (!fv) return setView("commits");
    const tabs = h("div", { class: "fv-tabs" },
      h("button", { class: "btn" + (fv.mode === "history" ? " primary" : ""), onclick: () => { fv.mode = "history"; renderFileView(); } }, "Lịch sử"),
      h("button", { class: "btn" + (fv.mode === "blame" ? " primary" : ""), onclick: () => { fv.mode = "blame"; renderFileView(); } }, "Blame"),
      h("b", { style: { margin: "0 8px" } }, fv.path), fv.rev && fv.mode === "blame" ? h("span", { class: "muted" }, "@ " + fv.rev.slice(0, 7)) : null,
      h("span", { class: "tb-spacer" }),
      h("button", { class: "btn", onclick: () => bus.emit("open-in-code", join(cur.path, fv.path.replace(/\//g, "\\"))) }, "Mở trong Code"),
      h("button", { class: "btn", onclick: () => setView("commits") }, "✕ Đóng"));
    const bodyEl = h("div", { class: "fv-body" }, h("div", { class: "empty" }, "Đang tải…"));
    main.replaceChildren(h("div", { class: "file-view" }, tabs, bodyEl));
    if (fv.mode === "blame") {
      const r = await api("/git/blame", { body: { repo: cur.path, path: fv.path, rev: fv.rev || null } }).catch((e) => ({ error: e.message }));
      if (cur.fileView !== fv || fv.mode !== "blame") return;
      if (r.error) return bodyEl.replaceChildren(h("div", { class: "empty" }, r.error));
      const hue = (i) => `hsl(${(i * 67 + 200) % 360} 40% 55% / .08)`;
      let html = "", prev = -1;
      r.lines.forEach(([ci, text], n) => {
        const cm = r.commits[ci];
        const first = ci !== prev;
        prev = ci;
        const info = first ? `<span class="bl-sha" data-sha="${cm.sha}">${cm.sha.startsWith("0000000") ? "chưa commit" : cm.sha.slice(0, 7)}</span> <span class="bl-au">${esc(cm.author)}</span> <span class="bl-dt">${cm.time ? relTime(cm.time) : ""}</span>` : "";
        html += `<tr style="background:${hue(ci)}" title="${esc(cm.summary)}"><td class="bl-info${first ? " first" : ""}">${info}</td><td class="ln">${n + 1}</td><td class="code">${esc(text)}</td></tr>`;
      });
      const table = h("table", { class: "diff-table blame-table" }, h("tbody", { html }));
      table.onclick = (e) => { const s = e.target.closest("[data-sha]"); if (s && !s.dataset.sha.startsWith("0000000")) { setView("commits"); jumpTo(s.dataset.sha); } };
      bodyEl.replaceChildren(h("div", { class: "diff-view" }, table));
      return;
    }
    const r = await api("/git/history", { body: { repo: cur.path, path: fv.path } }).catch((e) => ({ error: e.message }));
    if (cur.fileView !== fv || fv.mode !== "history") return;
    if (r.error) return bodyEl.replaceChildren(h("div", { class: "empty" }, r.error));
    if (!r.commits.length) return bodyEl.replaceChildren(h("div", { class: "empty" }, "File chưa có commit nào."));
    const list = h("div", { class: "file-list fv-list" });
    const dv = h("div", { class: "diff-view" });
    const show = async (cm, row) => {
      list.querySelectorAll(".sel").forEach((x) => x.classList.remove("sel"));
      row.classList.add("sel");
      const args = cm.parents[0] ? ["diff", "-M", cm.parents[0], cm.sha, "--", ...(cm.orig ? [cm.orig] : []), cm.path] : ["show", "--format=", cm.sha, "--", cm.path];
      const pair = { orig: cm.parents[0] && cm.st !== "A" ? { rev: cm.parents[0], path: cm.orig || cm.path } : { empty: true }, mod: cm.st === "D" ? { empty: true, path: cm.path } : { rev: cm.sha, path: cm.path } };
      showDiff(dv, { title: cm.path, status: cm.st, pair, table: () => diffOf(args) });
    };
    list.append(...r.commits.map((cm) => {
      const row = h("div", { class: "fv-row", title: cm.sha },
        h("div", { class: "fv-subj" }, h("span", { class: "st-badge st-" + cm.st }, cm.st), " ", cm.subject),
        h("div", { class: "muted fv-meta" }, `${cm.sha.slice(0, 7)} · ${cm.author} · ${relTime(cm.time)}` + (cm.orig ? ` · ${cm.orig} → ${cm.path}` : "")));
      row.onclick = () => show(cm, row);
      row.ondblclick = () => { setView("commits"); jumpTo(cm.sha); };
      row.oncontextmenu = (e) => contextMenu(e, [
        { label: "Xem commit trong đồ thị", action: () => { setView("commits"); jumpTo(cm.sha); } },
        { label: "Blame tại commit này", disabled: cm.st === "D", action: () => showFileView(cm.path, "blame", cm.sha) },
        { label: "Khôi phục file về phiên bản này", disabled: cm.st === "D", action: () => op("Checkout file", ["checkout", cm.sha, "--", cm.path]) },
        { label: "Copy SHA", action: () => copyText(cm.sha) },
      ]);
      return row;
    }));
    const vs = h("div", { class: "vsplit" });
    splitter(vs, list, { key: "git.fvlist", min: 220, max: 700 });
    bodyEl.replaceChildren(h("div", { class: "changes" }, list, vs, dv));
    show(r.commits[0], list.firstChild);
  }

  // ===== code review: compare a branch (or the working tree) with its target branch =====
  // Range stats, changed files and automatic checks come from Rust (/api/git/review).
  // Line comments and "viewed" marks are kept per repo + branch pair in local storage.
  const SEV_ORDER = { error: 0, warning: 1, info: 2 };
  const SEV_LABEL = { error: "Lỗi", warning: "Cảnh báo", info: "Gợi ý" };
  function defaultBase() {
    const head = cur.status?.head;
    const names = (cur.refs?.locals || []).map((b) => b.name);
    for (const n of ["main", "master", "develop", "dev"]) if (names.includes(n) && n !== head) return n;
    for (const n of ["origin/main", "origin/master", "origin/develop"]) if ((cur.refs?.remotes || []).some((b) => b.name === n)) return n;
    return names.find((n) => n !== head) || names[0] || "HEAD";
  }
  // On a main branch: review the newest other branch into it; otherwise the working tree into main.
  function defaultReview() {
    const head = cur.status?.head, mains = ["main", "master", "develop", "dev"];
    if (head && mains.includes(head)) {
      const other = (cur.refs?.locals || []).filter((b) => !mains.includes(b.name)).map((b) => b.name)[0];
      if (other) return { base: head, head: other };
    }
    return { base: defaultBase(), head: "" };
  }
  const reviewKey = () => `${cur.path}|${cur.review.base}|${cur.review.head || "WORKTREE"}`;
  function reviewNotes() {
    const all = store.get("git.reviews", {});
    return all[reviewKey()] || { comments: {}, viewed: {} };
  }
  function saveNotes(n) {
    const all = store.get("git.reviews", {});
    all[reviewKey()] = n;
    store.set("git.reviews", all);
  }
  function startReview(base, head) {
    cur.review = { base, head: head || "", data: null, sel: null, tab: "files" };
    setView("review");
  }
  async function renderReview() {
    const rv = (cur.review ||= { ...defaultReview(), data: null, sel: null, tab: "files" });
    const refNames = [...(cur.refs?.locals || []).map((b) => b.name), ...(cur.refs?.remotes || []).filter((b) => !b.name.endsWith("/HEAD")).map((b) => b.name), ...(cur.refs?.tags || []).map((t) => t.name)];
    const headSel = h("select", { class: "input", style: { width: "220px" } },
      h("option", { value: "" }, `Working tree (${cur.status?.head || "HEAD"} + chưa commit)`), ...refNames.map((n) => h("option", { value: n }, n)));
    headSel.value = rv.head;
    const baseSel = h("select", { class: "input", style: { width: "180px" } }, ...refNames.map((n) => h("option", { value: n }, n)));
    baseSel.value = rv.base;
    const run = () => { rv.head = headSel.value; rv.base = baseSel.value; rv.data = null; rv.sel = null; renderReview(); };
    headSel.onchange = run; baseSel.onchange = run;
    const summary = h("span", { class: "muted rv-summary" });
    const bar = h("div", { class: "rv-bar" },
      h("b", {}, "Review"), headSel, h("span", { class: "muted" }, "→ vào"), baseSel,
      h("button", { class: "btn", title: "Đổi chiều so sánh", onclick: () => { if (!headSel.value) return; const b = baseSel.value; baseSel.value = headSel.value; headSel.value = b; run(); } }, "⇄"),
      h("button", { class: "btn", title: "Chạy lại", onclick: run }, "↻"),
      summary, h("span", { class: "tb-spacer" }),
      h("button", { class: "btn", onclick: () => exportReview(false) }, "Copy báo cáo"),
      h("button", { class: "btn primary", onclick: () => exportReview(true) }, "Xuất báo cáo…"));
    const listEl = h("div", { class: "rv-list" });
    const dv = h("div", { class: "diff-view" });
    const tabsEl = h("div", { class: "rv-tabs" });
    const left = h("div", { class: "rv-left", style: { width: store.get("git.rvlist", 340) + "px" } }, tabsEl, listEl);
    const vs = h("div", { class: "vsplit" });
    splitter(vs, left, { key: "git.rvlist", min: 240, max: 800 });
    main.replaceChildren(h("div", { class: "file-view" }, bar, h("div", { class: "fv-body" }, h("div", { class: "changes" }, left, vs, dv))));
    if (!rv.data) {
      listEl.replaceChildren(h("div", { class: "empty" }, "Đang phân tích…"));
      try {
        rv.data = await busy("Đang phân tích thay đổi…", () => api("/git/review", { body: { repo: cur.path, base: rv.base, head: rv.head } }));
      } catch (e) {
        listEl.replaceChildren(h("div", { class: "empty" }, e.message));
        return;
      }
      if (cur.view !== "review" || cur.review !== rv) return;
    }
    const d = rv.data;
    const notes = reviewNotes();
    const nComments = Object.values(notes.comments).reduce((a, l) => a + l.length, 0);
    const nViewed = d.files.filter((f) => notes.viewed[f.path]).length;
    const bySev = (s) => d.findings.filter((f) => f.sev === s).length;
    rv.updateSummary = () => renderSummary();
    renderSummary();
    function renderSummary() {
    const notes = reviewNotes();
    const nComments = Object.values(notes.comments).reduce((a, l) => a + l.length, 0);
    const nViewed = d.files.filter((f) => notes.viewed[f.path]).length;
    summary.replaceChildren(
      `${d.commits.length} commit · ${d.stats.files} file · `, h("span", { class: "add-n" }, `+${d.stats.add}`), " ", h("span", { class: "del-n" }, `−${d.stats.del}`),
      ` · đã xem ${nViewed}/${d.files.length} · ${nComments} nhận xét`);
    }
    const findingsByPath = {};
    for (const f of d.findings) (findingsByPath[f.path] ||= []).push(f);
    const tab = (id, label) => h("button", { class: "rv-tab" + (rv.tab === id ? " on" : ""), onclick: () => { rv.tab = id; renderReview(); } }, label);
    tabsEl.replaceChildren(
      tab("files", `File (${d.files.length})`),
      tab("findings", `Vấn đề (${d.findings.length})`),
      tab("commits", `Commit (${d.commits.length})`));
    const worst = (list) => list?.reduce((w, f) => (SEV_ORDER[f.sev] < SEV_ORDER[w] ? f.sev : w), "info");
    const openFile = (f, line) => { rv.sel = f.path; listEl.querySelectorAll(".sel").forEach((x) => x.classList.toggle("sel", x.dataset.path === f.path)); showReviewFile(dv, f, findingsByPath[f.path] || [], line); };

    if (rv.tab === "files") {
      if (!d.files.length) listEl.replaceChildren(h("div", { class: "empty" }, `Không có khác biệt giữa ${rv.head || "working tree"} và ${rv.base}.`));
      else listEl.replaceChildren(...d.files.map((f) => {
        const fl = findingsByPath[f.path];
        const nc = notes.comments[f.path]?.length || 0;
        const chk = h("input", { type: "checkbox", checked: notes.viewed[f.path] || null, title: "Đã xem", onclick: (e) => e.stopPropagation(), onchange: (e) => {
          const n = reviewNotes();
          if (e.target.checked) n.viewed[f.path] = true; else delete n.viewed[f.path];
          saveNotes(n); row.classList.toggle("viewed", e.target.checked); rv.updateSummary?.();
        } });
        const name = basename(f.path), dir = f.path.includes("/") ? f.path.slice(0, f.path.lastIndexOf("/")) : "";
        const row = h("div", { class: "rv-file" + (rv.sel === f.path ? " sel" : "") + (notes.viewed[f.path] ? " viewed" : ""), "data-path": f.path, title: (f.orig ? f.orig + " → " : "") + f.path, onclick: () => openFile(f) },
          chk, h("span", { class: "st-badge st-" + f.st }, f.st), h("span", { class: "fname" }, name), h("span", { class: "fdir" }, dir),
          fl ? h("span", { class: "rv-badge sev-" + worst(fl), title: `${fl.length} vấn đề` }, fl.length) : null,
          nc ? h("span", { class: "rv-badge cmt", title: `${nc} nhận xét` }, "💬" + nc) : null,
          h("span", { class: "rv-stat" }, f.binary ? "bin" : h("span", {}, h("span", { class: "add-n" }, "+" + f.add), " ", h("span", { class: "del-n" }, "−" + f.del))));
        return row;
      }));
    } else if (rv.tab === "findings") {
      const sorted = d.findings.slice().sort((a, b) => SEV_ORDER[a.sev] - SEV_ORDER[b.sev] || a.path.localeCompare(b.path) || a.line - b.line);
      listEl.replaceChildren(...(sorted.length ? [
        h("div", { class: "rv-sevsum" }, ...["error", "warning", "info"].map((s) => h("span", { class: "rv-badge sev-" + s }, `${SEV_LABEL[s]}: ${bySev(s)}`))),
        ...sorted.map((x) => h("div", { class: "rv-finding", onclick: () => { const f = d.files.find((y) => y.path === x.path); if (f) openFile(f, x.line); } },
          h("div", {}, h("span", { class: "rv-badge sev-" + x.sev }, SEV_LABEL[x.sev]), " ", x.msg),
          h("div", { class: "muted fv-meta" }, `${x.path}${x.line ? ":" + x.line : ""}`),
          x.text ? h("code", { class: "rv-code" }, x.text.trim()) : null)),
      ] : [h("div", { class: "empty" }, "Không phát hiện vấn đề nào trong các dòng được thêm. 👍")]));
    } else {
      listEl.replaceChildren(...(d.commits.length ? d.commits.map((cm) => h("div", { class: "fv-row", title: cm.sha, onclick: () => { setView("commits"); jumpTo(cm.sha); } },
        h("div", { class: "fv-subj" }, cm.subject),
        h("div", { class: "muted fv-meta" }, `${cm.sha.slice(0, 7)} · ${cm.author} · ${relTime(cm.time)}`))) : [h("div", { class: "empty" }, "Chưa có commit nào (chỉ có thay đổi chưa commit).")]));
    }
    const sel = d.files.find((f) => f.path === rv.sel) || d.files[0];
    if (sel && rv.tab === "files") openFile(sel);
    else if (!d.files.length) dv.replaceChildren(h("div", { class: "empty" }, "Không có gì để review."));
  }

  async function showReviewFile(target, f, findings, focusLine) {
    if (splitMode()) return showReviewSplit(target, f, findings, focusLine);
    closeDv(); ++dvSeq;
    target.classList.remove("dv-host");
    const rv = cur.review;
    const args = ["diff", "-M", "--no-color", ...rv.data.spec, "--", ...(f.orig ? [f.orig] : []), f.path];
    const d = await diffOf(args).catch((e) => ({ error: e.message, hunks: [] }));
    if (cur.review !== rv || rv.sel !== f.path) return;
    const draw = () => {
      if (!rv.data || cur.review !== rv) return;
      const notes = reviewNotes();
      const comments = notes.comments[f.path] || [];
      const idx = rv.data.files.findIndex((x) => x.path === f.path);
      const nav = (k) => { const nf = rv.data.files[idx + k]; if (nf) { rv.sel = nf.path; renderReview(); } };
      const viewed = h("input", { type: "checkbox", checked: notes.viewed[f.path] || null, onchange: (e) => {
        const n = reviewNotes();
        if (e.target.checked) n.viewed[f.path] = true; else delete n.viewed[f.path];
        saveNotes(n);
        if (e.target.checked && rv.data.files[idx + 1]) nav(1); else renderReview();
      } });
      const head = h("div", { class: "diff-file-head" },
        h("span", { class: "st-badge st-" + f.st }, f.st), h("span", { class: "grow" }, (f.orig ? f.orig + " → " : "") + f.path),
        h("label", { class: "check" }, viewed, "Đã xem"),
        h("button", { class: "btn", disabled: idx <= 0, title: "File trước (Alt+↑)", onclick: () => nav(-1) }, "↑"),
        h("button", { class: "btn", disabled: idx >= rv.data.files.length - 1, title: "File sau (Alt+↓)", onclick: () => nav(1) }, "↓"),
        h("button", { class: "btn", title: "Nhận xét chung cho file", onclick: () => addComment(f.path, 0, "", draw) }, "💬 Nhận xét"),
        segToggle(() => showReviewFile(target, f, findings)),
        h("button", { class: "btn", onclick: () => bus.emit("open-in-code", join(cur.path, f.path.replace(/\//g, "\\")), focusLine || undefined) }, "Mở trong Code"));
      const cmtRows = (key) => comments.map((c, i) => [c, i]).filter(([c]) => c.key === key).map(([c, i]) =>
        `<tr class="rv-cmt"><td class="ln"></td><td class="ln"></td><td class="code"><div class="rv-cmt-box"><span class="rv-cmt-meta">💬 ${c.line ? "Dòng " + c.line + " · " : ""}${esc(fmtDate(c.time / 1000))}</span><button class="icon-btn" data-del="${i}" title="Xoá nhận xét">✕</button><div class="rv-cmt-text">${esc(c.text)}</div></div></td></tr>`).join("");
      const findRows = (line) => findings.filter((x) => x.line === line).map((x) =>
        `<tr class="rv-find sev-${x.sev}"><td class="ln"></td><td class="ln"></td><td class="code">⚠ ${SEV_LABEL[x.sev]}: ${esc(x.msg)} <span class="muted">(${x.rule})</span></td></tr>`).join("");
      let html = findRows(0) + cmtRows("file");
      if (d.error) html += `<tr class="meta"><td></td><td></td><td class="code">${esc(d.error)}</td></tr>`;
      else if (!d.hunks.length) html += `<tr class="meta"><td></td><td></td><td class="code">${f.binary ? "File nhị phân." : "Không có khác biệt nội dung (đổi tên / mode)."}</td></tr>`;
      let shown = 0;
      for (const hk of d.hunks) {
        let o = hk.old, n = hk.new;
        html += `<tr class="hunk"><td class="ln"></td><td class="ln"></td><td class="code">${esc(hk.head)}</td></tr>`;
        for (const raw of hk.lines) {
          if (++shown > 8000) break;
          const l = raw.endsWith("\r") ? raw.slice(0, -1) : raw;
          const ch = l[0], body = esc(l.slice(1));
          if (ch === "+") { html += `<tr class="add" data-k="n${n}" data-line="${n}"><td class="ln"></td><td class="ln rv-ln">${n}</td><td class="code">+${body}</td></tr>` + findRows(n) + cmtRows("n" + n); n++; }
          else if (ch === "-") { html += `<tr class="del" data-k="o${o}" data-line="${o}"><td class="ln rv-ln">${o}</td><td class="ln"></td><td class="code">-${body}</td></tr>` + cmtRows("o" + o); o++; }
          else if (ch === "\\") html += `<tr class="meta"><td class="ln"></td><td class="ln"></td><td class="code">${esc(l)}</td></tr>`;
          else { html += `<tr data-k="n${n}" data-line="${n}"><td class="ln rv-ln">${o}</td><td class="ln rv-ln">${n}</td><td class="code"> ${body}</td></tr>` + cmtRows("n" + n); o++; n++; }
        }
      }
      const table = h("table", { class: "diff-table rv-table" }, h("tbody", { html }));
      table.onclick = async (e) => {
        const del = e.target.closest("[data-del]");
        if (del) {
          const n = reviewNotes();
          n.comments[f.path].splice(+del.dataset.del, 1);
          if (!n.comments[f.path].length) delete n.comments[f.path];
          saveNotes(n); draw(); rv.updateSummary?.(); return;
        }
        const tr = e.target.closest("tr[data-k]");
        if (tr && e.target.closest(".rv-ln")) addComment(f.path, +tr.dataset.line, tr.dataset.k, draw, tr.querySelector(".code")?.textContent);
      };
      target.replaceChildren(head, h("div", { class: "rv-hint muted" }, "Bấm vào số dòng để thêm nhận xét."), table);
      if (focusLine) {
        const row = table.querySelector(`tr[data-k="n${focusLine}"]`);
        if (row) { row.scrollIntoView({ block: "center" }); row.classList.add("rv-focus"); }
        focusLine = 0;
      }
    };
    draw();
  }
  // Side-by-side review (WebStorm "Show Diff" with review comments): base = merge base,
  // right = the branch under review or the working tree (editable). Findings are shown at the end
  // of their line; comments as blocks under the line; F7 / Shift+F7 jump between changes.
  async function showReviewSplit(target, f, findings, focusLine) {
    const rv = cur.review;
    const idx = rv.data.files.findIndex((x) => x.path === f.path);
    const nav = (k) => { const nf = rv.data.files[idx + k]; if (nf) { rv.sel = nf.path; renderReview(); } };
    const notes = reviewNotes();
    const viewed = h("input", { type: "checkbox", checked: notes.viewed[f.path] || null, onchange: (e) => {
      const n = reviewNotes();
      if (e.target.checked) n.viewed[f.path] = true; else delete n.viewed[f.path];
      saveNotes(n);
      if (e.target.checked && rv.data.files[idx + 1]) nav(1); else renderReview();
    } });
    let inst = null;
    const fileBox = h("div", { class: "rv-file-notes" });
    const drawFileNotes = () => {
      const list = (reviewNotes().comments[f.path] || []).map((c, i) => [c, i]).filter(([c]) => c.key === "file");
      fileBox.replaceChildren(
        ...findings.filter((x) => !x.line).map((x) => h("div", { class: "rv-find sev-" + x.sev, style: { padding: "4px 10px" } }, `⚠ ${SEV_LABEL[x.sev]}: ${x.msg} (${x.rule})`)),
        ...list.map(([c, i]) => h("div", { class: "rv-cmt-box", style: { margin: "6px 10px" } },
          h("span", { class: "rv-cmt-meta" }, "💬 Nhận xét chung · " + fmtDate(c.time / 1000)),
          h("button", { class: "icon-btn", title: "Xoá nhận xét", onclick: () => delCmt(i) }, "✕"),
          h("div", { class: "rv-cmt-text" }, c.text))));
    };
    const refresh = () => { inst?.setComments(reviewNotes().comments[f.path] || []); drawFileNotes(); rv.updateSummary?.(); };
    const delCmt = (i) => {
      const n = reviewNotes();
      n.comments[f.path]?.splice(i, 1);
      if (!n.comments[f.path]?.length) delete n.comments[f.path];
      saveNotes(n); refresh();
    };
    const head = h("div", {},
      h("div", { class: "diff-file-head" },
        h("span", { class: "st-badge st-" + f.st }, f.st), h("span", { class: "grow" }, (f.orig ? f.orig + " → " : "") + f.path),
        h("label", { class: "check" }, viewed, "Đã xem"),
        h("button", { class: "btn", disabled: idx <= 0, title: "File trước (Alt+↑)", onclick: () => nav(-1) }, "↑"),
        h("button", { class: "btn", disabled: idx >= rv.data.files.length - 1, title: "File sau (Alt+↓)", onclick: () => nav(1) }, "↓"),
        h("button", { class: "btn", title: "Nhận xét chung cho file", onclick: () => addComment(f.path, 0, "", refresh) }, "💬 Nhận xét"),
        segToggle(() => showReviewFile(target, f, findings)),
        h("button", { class: "btn", onclick: () => bus.emit("open-in-code", join(cur.path, f.path.replace(/\//g, "\\")), focusLine || undefined) }, "Mở trong Code")),
      fileBox);
    drawFileNotes();
    const pair = {
      orig: f.st === "A" ? { empty: true } : { rev: rv.data.mergeBase, path: f.orig || f.path },
      mod: f.st === "D" ? { empty: true, path: f.path } : rv.head ? { rev: rv.head, path: f.path } : { worktree: true, path: f.path },
    };
    inst = await sideBySide(target, pair, {
      head,
      dv: {
        findings, comments: notes.comments[f.path] || [], focusLine,
        note: "Bấm số dòng (hoặc chuột phải → Thêm nhận xét) để nhận xét · F7 / Shift+F7: thay đổi sau / trước" + (rv.head ? "" : " · Bên phải sửa được, Ctrl+S để lưu"),
        onAddComment: (key, line, code) => addComment(f.path, line, key, refresh, code),
        onDeleteComment: delCmt,
      },
      fallback: () => { store.set("git.diffMode", "table"); toast("File quá lớn cho chế độ song song — chuyển sang Unified", "info"); showReviewFile(target, f, findings, focusLine); },
    });
  }
  function segToggle(rerender) {
    const seg = (v, label, tip) => h("button", { class: "btn seg" + (store.get("git.diffMode", "split") === v ? " on" : ""), title: tip, onclick: () => { store.set("git.diffMode", v); rerender(); } }, label);
    return h("span", { class: "seg-group" }, seg("split", "So sánh", "Trình so sánh kiểu WebStorm: tô màu cú pháp, F7 chuyển thay đổi, sửa trực tiếp"), seg("table", "Diff git", "Diff gộp kiểu git — stage / huỷ từng hunk"));
  }
  async function addComment(path, line, key, redraw, code) {
    const text = await prompt(line ? `Nhận xét dòng ${line}` : "Nhận xét cho file", "", { multiline: true, label: code ? code.slice(0, 160) : path });
    if (!text?.trim()) return;
    const n = reviewNotes();
    (n.comments[path] ||= []).push({ key: key || "file", line, text: text.trim(), code: code ? code.slice(0, 200) : "", time: Date.now() });
    saveNotes(n);
    redraw();
    cur.review?.updateSummary?.();
  }
  async function exportReview(toFile) {
    const rv = cur.review;
    if (!rv?.data) return;
    const d = rv.data, n = reviewNotes();
    const L = [];
    L.push(`# Code review: \`${rv.head || cur.status?.head + " (working tree)"}\` → \`${rv.base}\``, "");
    L.push(`- Repository: ${basename(cur.path)}`, `- Merge base: \`${d.mergeBase.slice(0, 10)}\``, `- ${d.commits.length} commit, ${d.stats.files} file, +${d.stats.add} / −${d.stats.del}`,
      `- Đã xem: ${d.files.filter((f) => n.viewed[f.path]).length}/${d.files.length} file`, `- Ngày review: ${fmtDate(Date.now() / 1000)}`, "");
    if (d.commits.length) { L.push("## Commit", ""); for (const c of d.commits) L.push(`- \`${c.sha.slice(0, 7)}\` ${c.subject} — ${c.author}`); L.push(""); }
    L.push(`## Vấn đề tự động phát hiện (${d.findings.length})`, "");
    if (!d.findings.length) L.push("Không có.", "");
    for (const s of ["error", "warning", "info"]) {
      const list = d.findings.filter((f) => f.sev === s);
      if (!list.length) continue;
      L.push(`### ${SEV_LABEL[s]} (${list.length})`, "");
      for (const f of list) L.push(`- \`${f.path}${f.line ? ":" + f.line : ""}\` ${f.msg}${f.text ? ` — \`${f.text.trim().replace(/`/g, "'").slice(0, 120)}\`` : ""}`);
      L.push("");
    }
    const files = Object.keys(n.comments).filter((p) => n.comments[p].length);
    L.push(`## Nhận xét (${files.reduce((a, p) => a + n.comments[p].length, 0)})`, "");
    if (!files.length) L.push("Không có.", "");
    for (const p of files) {
      L.push(`### ${p}`, "");
      for (const c of n.comments[p].slice().sort((a, b) => a.line - b.line)) {
        L.push(`- ${c.line ? `**Dòng ${c.line}**` : "**Chung**"}: ${c.text.replace(/\n/g, "\n  ")}`);
        if (c.code) L.push(`  \`\`\`\n  ${c.code}\n  \`\`\``);
      }
      L.push("");
    }
    L.push("## File thay đổi", "", "| File | Trạng thái | + | − | Đã xem |", "|---|---|---|---|---|");
    for (const f of d.files) L.push(`| ${f.path} | ${f.st} | ${f.add} | ${f.del} | ${n.viewed[f.path] ? "✔" : ""} |`);
    const md = L.join("\n") + "\n";
    if (!toFile) return copyText(md, "Đã copy báo cáo review (Markdown)");
    const name = `review-${(rv.head || cur.status?.head || "worktree").replace(/[^\w.-]+/g, "_")}-vs-${rv.base.replace(/[^\w.-]+/g, "_")}.md`;
    const path = await pickSave(name, join(cur.path, name));
    if (!path) return;
    try { await fs.write(path, md); toast("Đã lưu " + path, "ok"); } catch (e) { toast(e.message, "error"); }
  }

  // ---------- remotes ----------
  async function remoteDialog(existing) {
    const name = h("input", { class: "input", value: existing?.name || (cur.refs.remoteNames.length ? "" : "origin"), placeholder: "origin" });
    const url = h("input", { class: "input", value: existing ? cur.refs.remoteUrls?.[existing.name] || "" : "", placeholder: "https://github.com/user/repo.git" });
    const ok = await modal({ title: existing ? `Sửa remote "${existing.name}"` : "Thêm remote", width: "520px", body: h("div", {},
      h("div", { class: "label" }, "Tên"), name, h("div", { class: "label", style: { marginTop: "8px" } }, "URL"), url),
    buttons: [{ label: "Huỷ", value: false }, { label: existing ? "Lưu" : "Thêm", value: true, primary: true }] });
    const n = name.value.trim(), u = url.value.trim();
    if (!ok || !n || !u) return;
    if (!existing) return op("Thêm remote", ["remote", "add", n, u], { quiet: true }).then((r) => r && op(`Fetch ${n}`, ["fetch", n, "--prune"]));
    if (n !== existing.name && !(await op("Đổi tên remote", ["remote", "rename", existing.name, n], { quiet: true }))) return;
    if (u !== cur.refs.remoteUrls?.[existing.name]) await op("Đổi URL remote", ["remote", "set-url", n, u], { quiet: true });
  }
  function remoteMenu(e, rm) {
    contextMenu(e, [
      { label: `Fetch ${rm}`, action: () => op(`Fetch ${rm}`, ["fetch", rm, "--prune"]) },
      { label: "Sửa remote (tên / URL)…", action: () => remoteDialog({ name: rm }) },
      { label: "Copy URL", action: () => copyText(cur.refs.remoteUrls?.[rm] || "") },
      { label: "Thêm remote khác…", action: () => remoteDialog() },
      "-",
      { label: "Xoá remote…", danger: true, action: async () => { if (await confirmBox("Xoá remote", `Xoá remote "${rm}" (chỉ trong repository này)?`, "Xoá", true)) op("Xoá remote", ["remote", "remove", rm]); } },
    ]);
  }

  // ---------- operations ----------
  async function checkout(name) {
    await op(`Checkout ${name}`, ["checkout", name]);
  }
  async function checkoutRemote(full) {
    const short = full.split("/").slice(1).join("/");
    const local = cur.refs.locals.find((b) => b.name === short);
    if (local) return checkout(short);
    await op(`Checkout ${short}`, ["checkout", "-b", short, "--track", full]);
  }
  async function mergeRef(ref) {
    const head = cur.status?.head || "HEAD";
    const ff = h("select", { class: "input" }, h("option", { value: "" }, "Mặc định (fast-forward nếu được)"), h("option", { value: "--no-ff" }, "Luôn tạo merge commit (--no-ff)"), h("option", { value: "--ff-only" }, "Chỉ fast-forward (--ff-only)"), h("option", { value: "--squash" }, "Squash"));
    const ok = await modal({ title: "Merge", body: h("div", {}, h("div", { class: "confirm-text" }, `Merge "${ref}" vào "${head}"`), h("div", { class: "label", style: { marginTop: "8px" } }, "Kiểu merge"), ff), buttons: [{ label: "Huỷ", value: false }, { label: "Merge", value: true, primary: true }] });
    if (!ok) return;
    await op(`Merge ${ref}`, ["-c", "core.editor=true", "merge", "--no-edit", ...(ff.value ? [ff.value] : []), ref]);
  }
  async function rebaseOnto(ref) {
    if (!(await confirmBox("Rebase", `Rebase "${cur.status?.head}" lên "${ref}"?`, "Rebase"))) return;
    await op(`Rebase lên ${ref}`, ["-c", "core.editor=true", "rebase", ref]);
  }
  async function newBranchDialog(at) {
    const name = h("input", { class: "input", placeholder: "feature/ten-branch" });
    const co = h("input", { type: "checkbox", checked: true });
    const ok = await modal({ title: "Tạo branch", body: h("div", {},
      h("div", { class: "label" }, "Tên branch"), name,
      h("div", { class: "muted", style: { margin: "6px 0", fontSize: "12px" } }, "Từ: " + (at ? at.slice(0, 7) : cur.status?.head || "HEAD")),
      h("label", { class: "check" }, co, "Checkout sau khi tạo")),
    buttons: [{ label: "Huỷ", value: false }, { label: "Tạo", value: true, primary: true }] });
    const n = name.value.trim();
    if (!ok || !n) return;
    await op(`Tạo branch ${n}`, co.checked ? ["checkout", "-b", n, ...(at ? [at] : [])] : ["branch", n, ...(at ? [at] : [])]);
  }
  async function stashDialog() {
    const msgIn = h("input", { class: "input", placeholder: "Mô tả (tuỳ chọn)" });
    const untracked = h("input", { type: "checkbox", checked: true });
    const staged = h("input", { type: "checkbox" });
    const ok = await modal({ title: "Stash", body: h("div", {}, msgIn, h("label", { class: "check", style: { marginTop: "8px" } }, untracked, "Gồm cả file chưa track (-u)"), h("label", { class: "check" }, staged, "Chỉ các thay đổi đã stage (--staged)")), buttons: [{ label: "Huỷ", value: false }, { label: "Stash", value: true, primary: true }] });
    if (!ok) return;
    const args = ["stash", "push"];
    if (untracked.checked && !staged.checked) args.push("-u");
    if (staged.checked) args.push("--staged");
    if (msgIn.value.trim()) args.push("-m", msgIn.value.trim());
    await op("Stash", args);
  }
  async function pushCurrent() {
    const st = cur.status;
    if (!st.head) return toast("HEAD đang tách rời — không push được", "error");
    if (st.upstream) return op("Push", ["push"]);
    const rm = cur.refs.remoteNames[0];
    if (!rm) return alertBox("Push", "Repository chưa có remote. Thêm remote: git remote add origin <url>");
    return op(`Push ${st.head} → ${rm}`, ["push", "-u", rm, st.head]);
  }
  async function pushDialog() {
    const st = cur.status;
    if (!st?.head) return toast("HEAD đang tách rời — không push được", "error");
    const remotes = cur.refs.remoteNames;
    if (!remotes.length) {
      const url = await prompt("Thêm remote 'origin'", "", { label: "Repository chưa có remote. Nhập URL:" });
      if (!url) return;
      if (!(await op("Thêm remote", ["remote", "add", "origin", url.trim()], { quiet: true }))) return;
      return pushDialog();
    }
    const rmSel = h("select", { class: "input" }, remotes.map((r) => h("option", { value: r }, r)));
    if (st.upstream) rmSel.value = st.upstream.split("/")[0];
    const branchIn = h("input", { class: "input", value: st.upstream ? st.upstream.split("/").slice(1).join("/") : st.head });
    const up = h("input", { type: "checkbox", checked: !st.upstream });
    const tags = h("input", { type: "checkbox" });
    const force = h("input", { type: "checkbox" });
    const ok = await modal({ title: `Push "${st.head}"`, body: h("div", {},
      h("div", { class: "label" }, "Remote"), rmSel,
      h("div", { class: "label", style: { marginTop: "8px" } }, "Branch đích"), branchIn,
      h("label", { class: "check", style: { marginTop: "8px" } }, up, "Đặt upstream (-u)"),
      h("label", { class: "check" }, tags, "Push cả tags"),
      h("label", { class: "check" }, force, "Force (--force-with-lease)")),
    buttons: [{ label: "Huỷ", value: false }, { label: "Push", value: true, primary: true }] });
    if (!ok) return;
    const args = ["push"];
    if (up.checked) args.push("-u");
    if (tags.checked) args.push("--tags");
    if (force.checked) args.push("--force-with-lease");
    args.push(rmSel.value, `${st.head}:${branchIn.value.trim() || st.head}`);
    await op("Push", args);
  }

  // ---------- context menus ----------
  function branchMenu(e, b) {
    const head = cur.status?.head;
    contextMenu(e, [
      { label: "Checkout", disabled: b.head, action: () => checkout(b.name) },
      { label: `Merge "${b.name}" vào "${head}"`, disabled: b.head || !head, action: () => mergeRef(b.name) },
      { label: `Rebase "${head}" lên "${b.name}"`, disabled: b.head || !head, action: () => rebaseOnto(b.name) },
      "-",
      { label: `Review "${b.name}" → ${defaultBase()}`, disabled: b.name === defaultBase(), action: () => startReview(defaultBase(), b.name) },
      head && !b.head && { label: `Review "${head}" so với "${b.name}"`, action: () => startReview(b.name, head) },
      "-",
      { label: "Tạo branch từ đây…", action: () => newBranchDialog(b.name) },
      { label: "Đổi tên…", action: async () => { const n = await prompt("Đổi tên branch", b.name); if (n && n !== b.name) op("Đổi tên branch", ["branch", "-m", b.name, n.trim()]); } },
      b.head && { label: "Push…", action: () => pushDialog() },
      b.upstream && !b.head && { label: `Fast-forward từ ${b.upstream}`, action: () => op("Fast-forward", ["fetch", ".", `${b.upstream}:${b.name}`]) },
      "-",
      { label: "Copy tên", action: () => copyText(b.name) },
      { label: "Xoá…", danger: true, disabled: b.head, action: async () => {
        const force = h("input", { type: "checkbox" });
        const ok = await modal({ title: "Xoá branch", body: h("div", {}, h("div", { class: "confirm-text" }, `Xoá branch "${b.name}"?`), h("label", { class: "check", style: { marginTop: "8px" } }, force, "Xoá kể cả khi chưa merge (-D)")), buttons: [{ label: "Huỷ", value: false }, { label: "Xoá", value: true, danger: true }] });
        if (ok) op("Xoá branch", ["branch", force.checked ? "-D" : "-d", b.name]);
      } },
    ]);
  }
  function remoteBranchMenu(e, b) {
    const [rm, ...rest] = b.name.split("/");
    contextMenu(e, [
      { label: "Checkout (tạo branch local theo dõi)", action: () => checkoutRemote(b.name) },
      { label: `Review "${b.name}" → ${defaultBase()}`, action: () => startReview(defaultBase(), b.name) },
      { label: `Merge vào "${cur.status?.head}"`, disabled: !cur.status?.head, action: () => mergeRef(b.name) },
      { label: `Rebase "${cur.status?.head}" lên đây`, disabled: !cur.status?.head, action: () => rebaseOnto(b.name) },
      "-",
      { label: "Copy tên", action: () => copyText(b.name) },
      { label: "Xoá branch trên remote…", danger: true, action: async () => { if (await confirmBox("Xoá branch remote", `Xoá "${rest.join("/")}" trên remote "${rm}"?`, "Xoá", true)) op("Xoá branch remote", ["push", rm, "--delete", rest.join("/")]); } },
    ]);
  }
  function tagMenu(e, t) {
    contextMenu(e, [
      { label: "Checkout", action: () => checkout(t.name) },
      { label: "Push tag", disabled: !cur.refs.remoteNames.length, action: () => op("Push tag", ["push", cur.refs.remoteNames[0], `refs/tags/${t.name}`]) },
      { label: "Copy tên", action: () => copyText(t.name) },
      "-",
      { label: "Xoá tag…", danger: true, action: async () => { if (await confirmBox("Xoá tag", `Xoá tag "${t.name}" (local)?`, "Xoá", true)) op("Xoá tag", ["tag", "-d", t.name]); } },
    ]);
  }
  function stashMenu(e, s) {
    contextMenu(e, [
      { label: "Apply", action: () => op("Stash apply", ["stash", "apply", s.ref]) },
      { label: "Pop", action: () => op("Stash pop", ["stash", "pop", s.ref]) },
      { label: "Tạo branch từ stash…", action: async () => { const n = await prompt("Tên branch", ""); if (n) op("Stash branch", ["stash", "branch", n.trim(), s.ref]); } },
      "-",
      { label: "Xoá stash…", danger: true, action: async () => { if (await confirmBox("Xoá stash", `Xoá ${s.ref}: ${s.msg}?`, "Xoá", true)) op("Stash drop", ["stash", "drop", s.ref]); } },
    ]);
  }
  function commitMenu(e, c) {
    const head = cur.status?.head;
    contextMenu(e, [
      { label: "Checkout commit này (detached)", action: async () => { if (await confirmBox("Checkout", `Checkout ${c.sha.slice(0, 7)}? HEAD sẽ ở trạng thái tách rời.`, "Checkout")) checkout(c.sha); } },
      { label: "Tạo branch tại đây…", action: () => newBranchDialog(c.sha) },
      { label: "Tạo tag tại đây…", action: async () => {
        const name = h("input", { class: "input", placeholder: "v1.0.0" });
        const msg = h("input", { class: "input", placeholder: "Message (để trống = lightweight tag)" });
        const ok = await modal({ title: "Tạo tag", body: h("div", {}, name, msg), buttons: [{ label: "Huỷ", value: false }, { label: "Tạo", value: true, primary: true }] });
        if (ok && name.value.trim()) op("Tạo tag", msg.value.trim() ? ["tag", "-a", name.value.trim(), "-m", msg.value.trim(), c.sha] : ["tag", name.value.trim(), c.sha]);
      } },
      "-",
      { label: "Cherry-pick", action: () => op("Cherry-pick", ["cherry-pick", ...(c.parents.length > 1 ? ["-m", "1"] : []), c.sha]) },
      { label: "Revert", action: () => op("Revert", ["-c", "core.editor=true", "revert", "--no-edit", ...(c.parents.length > 1 ? ["-m", "1"] : []), c.sha]) },
      { label: `Reset "${head || "HEAD"}" về đây…`, action: async () => {
        const mode = h("select", { class: "input" }, h("option", { value: "--mixed" }, "Mixed — giữ thay đổi, bỏ stage"), h("option", { value: "--soft" }, "Soft — giữ thay đổi đã stage"), h("option", { value: "--hard" }, "Hard — XOÁ mọi thay đổi"));
        const ok = await modal({ title: "Reset", body: h("div", {}, h("div", { class: "confirm-text" }, `Reset branch hiện tại về ${c.sha.slice(0, 7)} "${c.subject}"`), mode), buttons: [{ label: "Huỷ", value: false }, { label: "Reset", value: true, danger: true }] });
        if (ok) op("Reset", ["reset", mode.value, c.sha]);
      } },
      { label: "Interactive: sửa message commit mới nhất…", disabled: c.sha !== cur.status?.oid, action: async () => { const m = await prompt("Sửa commit message", (await g(["log", "-1", "--format=%B"])).stdout.trim(), { multiline: true }); if (m) op("Amend message", ["commit", "--amend", "--only", "-F", "-"], { input: m }); } },
      "-",
      { label: "Copy SHA", action: () => copyText(c.sha) },
      { label: "Copy message", action: () => copyText(c.subject) },
    ]);
  }

  // ---------- keys / focus ----------
  document.addEventListener("keydown", (e) => {
    if (currentView() !== "git" || !cur || document.querySelector(".overlay")) return;
    if (e.key === "F5" || (e.ctrlKey && e.key.toLowerCase() === "r")) { e.preventDefault(); if (cur.review) cur.review.data = null; reload(); }
    if (cur.view === "review" && e.altKey && (e.key === "ArrowDown" || e.key === "ArrowUp") && cur.review?.data && !(activeDv?.editable && e.target.closest?.(".monaco-editor"))) {
      e.preventDefault();
      const fl = cur.review.data.files, i = fl.findIndex((f) => f.path === cur.review.sel), nf = fl[i + (e.key === "ArrowDown" ? 1 : -1)];
      if (nf) { cur.review.sel = nf.path; renderReview(); }
    }
  });
  // Refresh when coming back to the window, unless the diff editor holds unsaved edits.
  window.addEventListener("focus", () => { if (currentView() === "git" && cur && !activeDv?.isDirty()) reload(); });
  bus.on("git-changed", (p) => { if (cur && p && cur.path.toLowerCase().startsWith(p.toLowerCase()) && currentView() !== "git") cur.stale = true; });

  renderTabs();
  const last = store.get("git.active", null);
  if (last && repos.some((r) => r.path === last)) await selectRepo(last);
  else if (repos.length) await selectRepo(repos[0].path);
  else renderLayout();

  async function fileHistory(full, mode = "history") {
    const r = await api("/git/toplevel", { body: { path: dirname(full) } }).catch(() => null);
    if (!r?.toplevel) return toast("File không nằm trong git repository", "error");
    await openRepo(r.toplevel);
    const top = cur.path.replace(/\\/g, "/").toLowerCase();
    const rel = full.replace(/\\/g, "/").slice(top.length).replace(/^\//, "");
    showFileView(rel, mode);
  }

  return {
    openRepo,
    fileHistory,
    onShow() { if (cur) reload(); },
  };
}
