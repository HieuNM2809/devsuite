// Database (Strata, Navicat-like) and API (Relay, Postman-like) are full apps served by
// their own servers inside DevSuite; they are embedded here as frames.
import { getConfig, h } from "../core.js";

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
  return frame(el, c.relayUrl, "API");
}
