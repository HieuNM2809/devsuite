// DevSuite shell: activity bar, view switching, theme, global shortcuts.
import { bus, store, getConfig, h, toast, api, contextMenu } from "./core.js";

const views = {
  db: () => import("./views/embed.js").then((m) => m.mountDatabase),
  api: () => import("./views/embed.js").then((m) => m.mountApi),
  code: () => import("./views/code.js").then((m) => m.mount),
  git: () => import("./views/git.js").then((m) => m.mount),
  terminal: () => import("./views/terminal.js").then((m) => m.mount),
  calendar: () => import("./views/calendar.js").then((m) => m.mount),
  mermaid: () => import("./views/mermaid.js").then((m) => m.mount),
  linux: () => import("./views/linux.js").then((m) => m.mount),
  onedrive: () => import("./views/onedrive.js").then((m) => m.mount),
  arke: () => import("./views/arke.js").then((m) => m.mount),
};
const mounted = {};
export const order = ["db", "api", "code", "git", "terminal", "calendar", "mermaid", "linux", "onedrive", "arke"];
let current = null;

export async function show(name) {
  if (!views[name]) return;
  const prev = current;
  if (prev && prev !== name && mounted[prev]) mounted[prev].then((c) => c.onHide?.());
  current = name;
  store.set("view", name);
  document.querySelectorAll(".act[data-view]").forEach((b) => b.classList.toggle("active", b.dataset.view === name));
  document.querySelectorAll(".view").forEach((v) => v.classList.toggle("active", v.dataset.view === name));
  const el = document.querySelector(`.view[data-view="${name}"]`);
  if (!mounted[name]) {
    mounted[name] = (async () => {
      try {
        const mount = await views[name]();
        return (await mount(el)) || {};
      } catch (e) {
        console.error(e);
        el.append(h("div", { class: "embed-msg" }, h("h3", {}, "Không tải được"), h("pre", {}, String(e.stack || e))));
        return {};
      }
    })();
  }
  const ctl = await mounted[name];
  ctl.onShow?.();
  return ctl;
}
export const currentView = () => current;

// Cross-app navigation
bus.on("open-in-code", async (path, line) => (await show("code")).openFile?.(path, line));
bus.on("open-folder-in-code", async (dir) => (await show("code")).openFolder?.(dir));
// Notepad was folded into Code: old callers still work.
bus.on("open-in-notepad", async (path) => (await show("code")).openFile?.(path));
bus.on("open-in-git", async (dir) => (await show("git")).openRepo?.(dir));
bus.on("git-file-history", async (path, mode) => (await show("git")).fileHistory?.(path, mode));
bus.on("terminal-at", async (dir, profile) => (await show("terminal")).newTab?.(dir, profile));
bus.on("open-in-mermaid", async (path) => (await show("mermaid")).openPath?.(path));
bus.on("ssh-terminal", async (id, name) => (await show("terminal")).openSsh?.(id, name));
// Arke (external file explorer): open the folder in Arke, or show the Arke tab when it is not installed yet.
bus.on("open-in-arke", async (path) => {
  // Desktop app: Arke is docked in its tab, so open the folder there.
  if ((await getConfig().catch(() => ({}))).embed) {
    const v = await show("arke");
    return v?.openIn?.(path);
  }
  try { await api("/arke/open", { body: { path } }); toast("Đã mở trong Arke", "ok"); }
  catch (e) { toast(e.message, "error"); (await show("arke")).focusInstall?.(); }
});

document.querySelectorAll(".act[data-view]").forEach((b) => b.addEventListener("click", () => show(b.dataset.view)));

// Appearance: a light or dark background preset. White is the default; Auto follows Windows.
const BACKGROUNDS = [
  { id: "white", label: "White", theme: "light" },
  { id: "paper", label: "Paper (warm)", theme: "light" },
  { id: "mist", label: "Mist (soft blue)", theme: "light" },
  { id: "mint", label: "Mint", theme: "light" },
  { id: "rose", label: "Rose", theme: "light" },
  { id: "dark", label: "Dark", theme: "dark" },
  { id: "midnight", label: "Midnight (navy)", theme: "dark" },
  { id: "graphite", label: "Graphite (black)", theme: "dark" },
];
const darkQuery = matchMedia("(prefers-color-scheme: dark)");
function applyAppearance(id) {
  const pick = id === "auto" ? (darkQuery.matches ? "dark" : "white") : id;
  const bg = BACKGROUNDS.find((b) => b.id === pick) || BACKGROUNDS[0];
  const root = document.documentElement;
  root.dataset.theme = bg.theme;
  if (bg.id === "white" || bg.id === "dark") delete root.dataset.bg;
  else root.dataset.bg = bg.id;
  store.set("appearance", id);
  store.set("theme", bg.theme);
  // Every tool (editors, terminals, Database and API frames) follows the preset.
  bus.emit("theme", bg.theme);
}
applyAppearance(store.get("appearance", "white"));
darkQuery.addEventListener("change", () => { if (store.get("appearance") === "auto") applyAppearance("auto"); });
document.getElementById("theme-toggle").addEventListener("click", (e) => {
  const cur = store.get("appearance", "white");
  const r = e.currentTarget.getBoundingClientRect();
  const item = (id, label) => ({ label, hint: cur === id ? "✓" : "", action: () => applyAppearance(id) });
  contextMenu({ preventDefault() {}, stopPropagation() {}, clientX: r.right + 6, clientY: Math.max(8, r.top - 330) }, [
    item("auto", "Auto (follow Windows)"), "-",
    ...BACKGROUNDS.filter((b) => b.theme === "light").map((b) => item(b.id, b.label)), "-",
    ...BACKGROUNDS.filter((b) => b.theme === "dark").map((b) => item(b.id, b.label)),
  ]);
});

// Ctrl+1..9, Ctrl+0 switch apps
document.addEventListener("keydown", (e) => {
  if (e.ctrlKey && !e.shiftKey && !e.altKey && /^[0-9]$/.test(e.key) && order[(+e.key + 9) % 10]) {
    e.preventDefault();
    show(order[(+e.key + 9) % 10]);
  }
});

getConfig().catch((e) => toast("Không kết nối được DevSuite server: " + e.message, "error"));
{
  const v = store.get("view", "code");
  show(views[v] ? v : "code");
}
// One-time rescue of unsaved Notepad drafts (Notepad was removed): they open as Untitled tabs in Code.
if (!store.get("notepad.migrated", false)) {
  const drafts = store.get("notepad.tabs", []).filter((t) => t.content && (t.dirty || !t.path));
  store.set("notepad.migrated", true);
  if (drafts.length) {
    show("code").then((c) => { c.importDrafts?.(drafts.map((d) => ({ content: d.content, title: d.title || "" }))); toast(`Notepad drafts moved to Code: ${drafts.length}`, "ok"); });
  }
}
