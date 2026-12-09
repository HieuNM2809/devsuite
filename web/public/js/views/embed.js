// Database (Strata, Navicat-like) and API (Relay, Postman-like) are full apps served by
// their own servers inside DevSuite; they are embedded here as frames.
import { getConfig, h, token, bus, palette } from "../core.js";

// The embedded apps follow DevSuite's background preset: DevSuite posts its palette (colors
// only) to the frame when it loads, when it asks for it, and after every change.
const frames = new Set();
const send = (f) => f.contentWindow?.postMessage({ type: "devsuite:theme", palette: palette() }, "*");
bus.on("theme", () => frames.forEach(send));
window.addEventListener("message", (e) => {
  if (e.data?.type !== "devsuite:theme-request") return;
  for (const f of frames) if (f.contentWindow === e.source) send(f);
});

function frame(el, url, title) {
  const f = h("iframe", { class: "embed", src: url, title, allow: "clipboard-read; clipboard-write" });
  f.addEventListener("load", () => send(f));
  frames.add(f);
  el.append(f);
  return {
    reload() { f.src = url; },
  };
}

export async function mountDatabase(el) {
  const c = await getConfig();
  return frame(el, c.strataUrl, "Database");
}

export async function mountApi(el) {
  const c = await getConfig();
  if (!c.relayUrl) {
    el.append(h("div", { class: "embed-msg" },
      h("h3", {}, "API client chưa chạy"),
      h("p", {}, "Không khởi động được relay-server. Hãy kiểm tra file relay-server.exe nằm cạnh DevSuite."),
      h("pre", {}, c.relayError || "")));
    return {};
  }
  // /api/relay-login sets the session cookie of DevSuite's built-in account, then redirects
  // to Relay: no login screen.
  const t = token();
  return frame(el, "/api/relay-login" + (t ? "?token=" + encodeURIComponent(t) : ""), "API");
}
