// Database (Strata, Navicat-like) and API (Relay, Postman-like) are full apps served by
// their own servers inside DevSuite; they are embedded here as frames.
import { getConfig, h, token } from "../core.js";

function frame(el, url, title) {
  const f = h("iframe", { class: "embed", src: url, title, allow: "clipboard-read; clipboard-write" });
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
