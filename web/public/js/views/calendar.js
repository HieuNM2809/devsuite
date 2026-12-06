// Calendar: the real Google Calendar.
// calendar.google.com refuses to run inside frames, so the full app opens in its own DevSuite
// window (desktop; your Google sign-in is kept between runs) or in the default browser.
// The tab itself shows Google's official embed view of one or more calendars.
import { h, store, api, getConfig, toast } from "../core.js";

const APP_URL = "https://calendar.google.com/calendar/u/0/r";

export async function mount(el) {
  const cfg = await getConfig().catch(() => ({}));
  const st = store.get("calendar", { ids: "", mode: "WEEK" });
  const tz = Intl.DateTimeFormat().resolvedOptions().timeZone || "Asia/Ho_Chi_Minh";
  const root = h("div", { class: "cal-root" });
  el.append(root);

  const openApp = async (inWindow) => {
    try {
      const r = await api("/open-url", { body: { url: APP_URL, title: "Google Calendar", window: inWindow } });
      if (!r.window) toast("Đã mở Google Calendar trong trình duyệt", "ok");
    } catch (e) { toast(e.message, "error"); }
  };

  const idsIn = h("input", { class: "input", placeholder: "Calendar ID, ví dụ ban@gmail.com (nhiều lịch: cách nhau dấu phẩy)", value: st.ids, style: { flex: 1 } });
  const modeSel = h("select", { class: "input", style: { width: "130px" } },
    h("option", { value: "WEEK" }, "Tuần"), h("option", { value: "MONTH" }, "Tháng"), h("option", { value: "AGENDA" }, "Lịch trình"));
  modeSel.value = st.mode;
  const frameHost = h("div", { class: "cal-frame" });
  const save = () => { st.ids = idsIn.value.trim(); st.mode = modeSel.value; store.set("calendar", st); render(); };
  idsIn.addEventListener("keydown", (e) => { if (e.key === "Enter") save(); });
  modeSel.onchange = save;

  root.append(
    h("div", { class: "cal-bar" },
      h("b", {}, "Google Calendar"),
      cfg.appWindows ? h("button", { class: "btn primary", title: "Mở bản đầy đủ của Google Calendar trong cửa sổ riêng (đăng nhập được giữ lại)", onclick: () => openApp(true) }, "Mở Google Calendar") : null,
      h("button", { class: "btn" + (cfg.appWindows ? "" : " primary"), onclick: () => openApp(false) }, "Mở trong trình duyệt"),
      h("span", { class: "tb-sep" }),
      idsIn, modeSel,
      h("button", { class: "btn", onclick: save }, "Hiển thị"),
      h("button", { class: "btn", title: "Tải lại", onclick: () => render(true) }, "↻")),
    frameHost);

  function render(force) {
    const ids = st.ids.split(/[,;\s]+/).filter(Boolean);
    if (!ids.length) {
      frameHost.replaceChildren(h("div", { class: "cal-help" },
        h("h2", {}, "Lịch Google trong DevSuite"),
        h("p", {}, "Google không cho nhúng trang calendar.google.com đầy đủ vào ứng dụng khác, nên DevSuite có hai cách dùng:"),
        h("ol", {},
          h("li", {}, h("b", {}, "Mở Google Calendar"), cfg.appWindows ? " — bản đầy đủ (tạo, sửa sự kiện) trong cửa sổ DevSuite riêng. Đăng nhập Google một lần, lần sau tự vào." : " — bản đầy đủ trong trình duyệt mặc định."),
          h("li", {}, h("b", {}, "Xem lịch ngay trong tab này"), " — nhập Calendar ID (thường là địa chỉ Gmail của bạn) rồi bấm Hiển thị. Lịch riêng tư chỉ hiện sự kiện khi bạn đã đăng nhập Google; nếu không, hãy bật \"Cung cấp công khai\" trong Cài đặt lịch hoặc dùng cách 1.")),
        h("div", { class: "field-row" },
          h("button", { class: "btn primary", onclick: () => openApp(!!cfg.appWindows) }, "Mở Google Calendar"))));
      return;
    }
    const q = new URLSearchParams({ ctz: tz, mode: st.mode, showPrint: "0", showTitle: "0", wkst: "2", hl: "vi" });
    const src = "https://calendar.google.com/calendar/embed?" + q + ids.map((id) => "&src=" + encodeURIComponent(id)).join("");
    const old = frameHost.querySelector("iframe");
    if (old && old.dataset.src === src && !force) return;
    const f = h("iframe", { src, "data-src": src, referrerpolicy: "no-referrer-when-downgrade", allow: "fullscreen" });
    frameHost.replaceChildren(f);
  }
  render();
  return { onShow() {} };
}
