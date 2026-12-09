// Calendar: Google Calendar, Tasks and Keep inside DevSuite.
// Google refuses to run these apps in iframes, so the desktop app lays a real child webview over
// this tab's area (POST /api/embed). They share DevSuite's WebView2 profile: sign in to Google once
// and Calendar (with its Tasks / Keep side panels), Tasks and Keep all stay signed in.
// In the browser build there is no child webview: the tab shows Google's embed view of public or
// signed-in calendars and opens the full apps in the default browser.
import { h, store, api, getConfig, toast } from "../core.js";

const PAGES = [
  { id: "calendar", label: "Calendar", url: "https://calendar.google.com/calendar/u/0/r" },
  { id: "tasks", label: "Tasks", url: "https://tasks.google.com/tasks/" },
  { id: "keep", label: "Keep (notes)", url: "https://keep.google.com/" },
];

export async function mount(el) {
  const cfg = await getConfig().catch(() => ({}));
  return cfg.embed ? mountEmbedded(el, cfg) : mountBrowser(el, cfg);
}

// ---------- desktop: real Google apps in child webviews ----------
function mountEmbedded(el, cfg) {
  const st = store.get("calendar.embed", { page: "calendar" });
  const root = h("div", { class: "cal-root" });
  const host = h("div", { class: "cal-frame cal-embed-host" },
    h("div", { class: "cal-embed-hint" }, h("div", { class: "spinner" }), "Opening Google… Sign in once; DevSuite remembers it."));
  const seg = h("div", { class: "seg-group" });
  let visible = false;
  let covered = false;
  let last = "";

  const page = () => PAGES.find((p) => p.id === st.page) || PAGES[0];
  const rect = () => {
    const r = host.getBoundingClientRect();
    return { x: Math.round(r.left), y: Math.round(r.top), w: Math.round(r.width), h: Math.round(r.height) };
  };
  const call = (action, extra = {}) => api("/embed", { body: { action, id: page().id, ...extra } });

  // The webview sits on top of the page, so it steps aside while a DevSuite dialog or menu is open.
  const blocked = () => !!document.querySelector(".overlay, .ctx-menu");
  async function place(force) {
    if (!visible || !host.isConnected) return;
    const r = rect();
    if (r.w < 20 || r.h < 20) return;
    if (blocked()) {
      if (!covered) { covered = true; call("hide").catch(() => {}); }
      return;
    }
    const key = `${page().id}:${r.x},${r.y},${r.w},${r.h}`;
    if (!force && !covered && key === last) return;
    covered = false;
    last = key;
    try { await call("show", { url: page().url, ...r }); }
    catch (e) { toast(e.message, "error"); }
  }
  function select(id) {
    st.page = id;
    store.set("calendar.embed", st);
    seg.querySelectorAll("button").forEach((b) => b.classList.toggle("on", b.dataset.id === id));
    last = "";
    place(true);
  }
  for (const p of PAGES) seg.append(h("button", { class: "btn seg" + (p.id === st.page ? " on" : ""), "data-id": p.id, onclick: () => select(p.id) }, p.label));

  root.append(
    h("div", { class: "cal-bar" },
      h("b", {}, "Google"), seg,
      h("span", { class: "tb-spacer" }),
      h("button", { class: "btn", title: "Reload this page", onclick: () => call("reload").catch((e) => toast(e.message, "error")) }, "↻ Reload"),
      h("button", { class: "btn", title: "Back to the start page", onclick: () => call("navigate", { url: page().url }).catch((e) => toast(e.message, "error")) }, "Home"),
      cfg.appWindows ? h("button", { class: "btn", title: "Open in a separate window", onclick: () => api("/open-url", { body: { url: page().url, title: "Google " + page().label, window: true } }).catch((e) => toast(e.message, "error")) }, "Open in window") : null),
    host);
  el.append(root);

  new ResizeObserver(() => place()).observe(host);
  window.addEventListener("resize", () => place());
  new MutationObserver(() => {
    if (!visible) return;
    if (blocked() !== covered) place(true);
  }).observe(document.body, { childList: true });

  return {
    onShow() { visible = true; last = ""; requestAnimationFrame(() => place(true)); },
    onHide() { visible = false; last = ""; api("/embed", { body: { action: "hide-all" } }).catch(() => {}); },
  };
}

// ---------- browser build: Google's embed view ----------
const APP_URL = PAGES[0].url;

function mountBrowser(el, cfg) {
  const st = store.get("calendar", { ids: "", mode: "WEEK" });
  const tz = Intl.DateTimeFormat().resolvedOptions().timeZone || "Asia/Ho_Chi_Minh";
  const root = h("div", { class: "cal-root" });
  el.append(root);

  const openApp = async (url, title) => {
    try {
      const r = await api("/open-url", { body: { url, title, window: !!cfg.appWindows } });
      if (!r.window) toast(`Opened ${title} in your browser`, "ok");
    } catch (e) { toast(e.message, "error"); }
  };

  const idsIn = h("input", { class: "input", placeholder: "Calendar ID, e.g. you@gmail.com (several: separate with commas)", value: st.ids, style: { flex: 1 } });
  const modeSel = h("select", { class: "input", style: { width: "130px" } },
    h("option", { value: "WEEK" }, "Week"), h("option", { value: "MONTH" }, "Month"), h("option", { value: "AGENDA" }, "Agenda"));
  modeSel.value = st.mode;
  const frameHost = h("div", { class: "cal-frame" });
  const save = () => { st.ids = idsIn.value.trim(); st.mode = modeSel.value; store.set("calendar", st); render(); };
  idsIn.addEventListener("keydown", (e) => { if (e.key === "Enter") save(); });
  modeSel.onchange = save;

  root.append(
    h("div", { class: "cal-bar" },
      h("b", {}, "Google Calendar"),
      ...PAGES.map((p, i) => h("button", { class: "btn" + (i === 0 ? " primary" : ""), onclick: () => openApp(p.url, "Google " + p.label) }, "Open " + p.label)),
      h("span", { class: "tb-sep" }),
      idsIn, modeSel,
      h("button", { class: "btn", onclick: save }, "Show"),
      h("button", { class: "btn", title: "Reload", onclick: () => render(true) }, "↻")),
    frameHost);

  function render(force) {
    const ids = st.ids.split(/[,;\s]+/).filter(Boolean);
    if (!ids.length) {
      frameHost.replaceChildren(h("div", { class: "cal-help" },
        h("h2", {}, "Google Calendar in DevSuite"),
        h("p", {}, "In the desktop app this tab shows the full Google Calendar, Tasks and Keep: sign in once and they stay signed in. In the browser build:"),
        h("ol", {},
          h("li", {}, h("b", {}, "Open Calendar / Tasks / Keep"), " opens the full Google app in your default browser."),
          h("li", {}, h("b", {}, "See a calendar in this tab"), ": enter a Calendar ID (usually your Gmail address) and click Show. Private calendars only show events while you are signed in to Google in this browser.")),
        h("div", { class: "field-row" }, h("button", { class: "btn primary", onclick: () => openApp(APP_URL, "Google Calendar") }, "Open Google Calendar"))));
      return;
    }
    const q = new URLSearchParams({ ctz: tz, mode: st.mode, showPrint: "0", showTitle: "0", wkst: "2" });
    const src = "https://calendar.google.com/calendar/embed?" + q + ids.map((id) => "&src=" + encodeURIComponent(id)).join("");
    const old = frameHost.querySelector("iframe");
    if (old && old.dataset.src === src && !force) return;
    frameHost.replaceChildren(h("iframe", { src, "data-src": src, referrerpolicy: "no-referrer-when-downgrade", allow: "fullscreen" }));
  }
  render();
  return { onShow() {} };
}
