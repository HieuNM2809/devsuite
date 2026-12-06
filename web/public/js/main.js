// DevSuite shell: activity bar, view switching, theme, global shortcuts.
import { bus, store, getConfig, h, toast, api } from "./core.js";

const views = {
  db: () => import("./views/embed.js").then((m) => m.mountDatabase),
  api: () => import("./views/embed.js").then((m) => m.mountApi),
  code: () => import("./views/code.js").then((m) => m.mount),
  git: () => import("./views/git.js").then((m) => m.mount),
  notepad: () => import("./views/notepad.js").then((m) => m.mount),
  terminal: () => import("./views/terminal.js").then((m) => m.mount),
  calendar: () => import("./views/calendar.js").then((m) => m.mount),
  mermaid: () => import("./views/mermaid.js").then((m) => m.mount),
  linux: () => import("./views/linux.js").then((m) => m.mount),
  onedrive: () => import("./views/onedrive.js").then((m) => m.mount),
  arke: () => import("./views/arke.js").then((m) => m.mount),
};
const mounted = {};
const order = ["db", "api", "code", "git", "notepad", "terminal", "calendar", "mermaid", "linux", "onedrive", "arke"];
let current = null;

export async function show(name) {
  if (!views[name]) return;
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
bus.on("open-in-notepad", async (path) => (await show("notepad")).openPath?.(path));
bus.on("open-in-git", async (dir) => (await show("git")).openRepo?.(dir));
bus.on("git-file-history", async (path, mode) => (await show("git")).fileHistory?.(path, mode));
bus.on("terminal-at", async (dir, profile) => (await show("terminal")).newTab?.(dir, profile));
bus.on("open-in-mermaid", async (path) => (await show("mermaid")).openPath?.(path));
bus.on("ssh-terminal", async (id, name) => (await show("terminal")).openSsh?.(id, name));
// Arke (external file explorer): open the folder in Arke, or show the Arke tab when it is not installed yet.
bus.on("open-in-arke", async (path) => {
  try { await api("/arke/open", { body: { path } }); toast("Đã mở trong Arke", "ok"); }
  catch (e) { toast(e.message, "error"); (await show("arke")).focusInstall?.(); }
});

document.querySelectorAll(".act[data-view]").forEach((b) => b.addEventListener("click", () => show(b.dataset.view)));

// Theme
function applyTheme(t) {
  document.documentElement.dataset.theme = t;
  store.set("theme", t);
  bus.emit("theme", t);
}
applyTheme(store.get("theme", "dark"));
document.getElementById("theme-toggle").addEventListener("click", () => applyTheme(document.documentElement.dataset.theme === "dark" ? "light" : "dark"));

// Ctrl+1..9, Ctrl+0 switch apps
document.addEventListener("keydown", (e) => {
  if (e.ctrlKey && !e.shiftKey && !e.altKey && /^[0-9]$/.test(e.key) && order[(+e.key + 9) % 10]) {
    e.preventDefault();
    show(order[(+e.key + 9) % 10]);
  }
});

getConfig().catch((e) => toast("Không kết nối được DevSuite server: " + e.message, "error"));
show(store.get("view", "code"));
