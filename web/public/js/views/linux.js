// Linux Admin: manage Linux servers over SSH (the SSH client runs in Rust).
// Saved hosts on the left; for the selected host: overview (CPU, memory, disks, network, ports,
// Docker), processes, systemd services with logs, log viewer, command runner and SSH terminal.
import { h, store, toast, api, modal, confirmBox, copyText, bus, fmtSize, esc, contextMenu } from "../core.js";
import { currentView } from "../main.js";

const QUICK = [
  ["Dung lượng ổ đĩa", "df -h"],
  ["Bộ nhớ", "free -h"],
  ["Top CPU", "top -bn1 | head -n 25"],
  ["Cổng đang nghe", "ss -tulpn"],
  ["Thư mục lớn nhất trong /var", "du -xh /var 2>/dev/null | sort -rh | head -n 20"],
  ["Đăng nhập gần đây", "last -n 20"],
  ["Docker containers", "docker ps -a"],
  ["Cập nhật có sẵn (apt)", "apt list --upgradable 2>/dev/null | head -n 50"],
  ["Firewall (ufw)", "ufw status verbose"],
  ["Crontab", "crontab -l"],
  ["Lỗi hệ thống gần đây", "journalctl -p err -n 100 --no-pager"],
  ["Dịch vụ lỗi", "systemctl --failed --no-pager"],
];

const pct = (a, b) => (b ? Math.round((a / b) * 100) : 0);
const bar = (p) => h("div", { class: "lx-bar" + (p >= 90 ? " crit" : p >= 75 ? " warn" : "") }, h("div", { style: { width: Math.min(100, p) + "%" } }));
function dur(s) {
  s = Math.floor(s);
  const d = Math.floor(s / 86400), hh = Math.floor((s % 86400) / 3600), m = Math.floor((s % 3600) / 60);
  return (d ? d + " ngày " : "") + (hh ? hh + " giờ " : "") + m + " phút";
}

export async function mount(el) {
  let hosts = [];
  let sel = null; // host
  let tab = store.get("linux.tab", "overview");
  let ov = null; // last overview
  let timer = 0;
  let svcFilter = "", procFilter = "";
  const histKey = "linux.history";

  const list = h("div", { class: "lx-hosts" });
  const main = h("div", { class: "lx-main" });
  el.append(h("div", { class: "lx-root" },
    h("div", { class: "lx-side" },
      h("div", { class: "lx-side-head" }, h("b", {}, "Linux servers"), h("button", { class: "btn primary", onclick: () => editHost() }, "+ Thêm")),
      list),
    main));

  async function loadHosts() {
    hosts = (await api("/linux/hosts").catch(() => ({ hosts: [] }))).hosts;
    if (sel) sel = hosts.find((x) => x.id === sel.id) || null;
    renderHosts();
  }
  function renderHosts() {
    if (!hosts.length) {
      list.replaceChildren(h("div", { class: "empty" }, "Chưa có server nào.", h("br"), "Bấm “+ Thêm” để thêm server SSH."));
    } else {
      const groups = {};
      for (const x of hosts) (groups[x.group || "Server"] ||= []).push(x);
      list.replaceChildren(...Object.entries(groups).flatMap(([g, items]) => [
        h("div", { class: "lx-group" }, g),
        ...items.map((x) => h("div", { class: "lx-host" + (sel?.id === x.id ? " sel" : ""), onclick: () => select(x), ondblclick: () => bus.emit("ssh-terminal", x.id, x.name),
          oncontextmenu: (e) => contextMenu(e, [
            { label: "Mở terminal SSH", action: () => bus.emit("ssh-terminal", x.id, x.name) },
            { label: "Sửa…", action: () => editHost(x) },
            { label: "Nhân bản…", action: () => editHost({ ...x, id: "", name: x.name + " (copy)", hasSecret: false }) },
            { label: "Copy lệnh ssh", action: () => copyText(`ssh ${x.port !== 22 ? `-p ${x.port} ` : ""}${x.user}@${x.host}`) },
            "-",
            { label: "Xoá…", danger: true, action: async () => { if (await confirmBox("Xoá server", `Xoá "${x.name}" khỏi danh sách?`, "Xoá", true)) { await api("/linux/hosts/delete", { body: { id: x.id } }); if (sel?.id === x.id) sel = null; await loadHosts(); render(); } } },
          ]) },
          h("div", { class: "lx-host-name" }, x.name),
          h("div", { class: "muted lx-host-addr" }, `${x.user}@${x.host}${x.port !== 22 ? ":" + x.port : ""}`))),
      ]));
    }
  }
  function select(x) { sel = x; ov = null; store.set("linux.last", x?.id); renderHosts(); render(); }

  async function editHost(x = {}) {
    const f = (k, v, ph, type = "text") => h("input", { class: "input", value: v ?? "", placeholder: ph, type });
    const name = f("name", x.name, "web-01 (tuỳ chọn)");
    const host = f("host", x.host, "192.168.1.10 hoặc server.example.com");
    const port = f("port", x.port || 22, "22", "number");
    const user = f("user", x.user, "root / ubuntu");
    const group = f("group", x.group, "Production / Staging (tuỳ chọn)");
    const auth = h("select", { class: "input" }, h("option", { value: "password" }, "Mật khẩu"), h("option", { value: "key" }, "Private key (OpenSSH)"));
    auth.value = x.auth || "password";
    const secret = f("secret", "", x.hasSecret ? "•••••• (để trống = giữ nguyên)" : "", "password");
    const keyPath = f("key", x.keyPath, "%USERPROFILE%\\.ssh\\id_ed25519 (để trống = mặc định)");
    const secretLbl = h("div", { class: "label", style: { marginTop: "8px" } });
    const keyRow = h("div", {}, h("div", { class: "label", style: { marginTop: "8px" } }, "File private key"), keyPath);
    const sync = () => { secretLbl.textContent = auth.value === "key" ? "Passphrase của key (nếu có)" : "Mật khẩu"; keyRow.style.display = auth.value === "key" ? "" : "none"; };
    auth.onchange = sync; sync();
    const ok = await modal({ title: x.id ? "Sửa server" : "Thêm server SSH", width: "520px", body: h("div", {},
      h("div", { class: "label" }, "Tên hiển thị"), name,
      h("div", { class: "lx-form-row" }, h("div", { style: { flex: 1 } }, h("div", { class: "label", style: { marginTop: "8px" } }, "Host"), host), h("div", { style: { width: "90px" } }, h("div", { class: "label", style: { marginTop: "8px" } }, "Cổng"), port)),
      h("div", { class: "label", style: { marginTop: "8px" } }, "User"), user,
      h("div", { class: "label", style: { marginTop: "8px" } }, "Xác thực"), auth,
      keyRow, secretLbl, secret,
      h("div", { class: "label", style: { marginTop: "8px" } }, "Nhóm"), group,
      h("div", { class: "muted", style: { fontSize: "11.5px", marginTop: "10px" } }, "Mật khẩu được mã hoá bằng Windows DPAPI (chỉ tài khoản Windows này giải mã được). Host key được ghi nhớ ở lần kết nối đầu tiên; nếu sau đó thay đổi, DevSuite sẽ từ chối kết nối.")),
    buttons: [{ label: "Huỷ", value: false }, { label: "Lưu", value: true, primary: true }] });
    if (!ok) return;
    try {
      const body = { id: x.id || "", name: name.value, host: host.value, port: +port.value || 22, user: user.value, auth: auth.value, keyPath: keyPath.value, group: group.value };
      if (secret.value || !x.hasSecret) body.secret = secret.value;
      const r = await api("/linux/hosts", { body });
      await loadHosts();
      select(hosts.find((y) => y.id === r.host.id));
    } catch (e) { toast(e.message, "error"); }
  }

  // ---------- main area ----------
  const TABS = [["overview", "Tổng quan"], ["procs", "Tiến trình"], ["services", "Dịch vụ"], ["logs", "Nhật ký"], ["run", "Chạy lệnh"]];
  function render() {
    clearTimeout(timer);
    if (!sel) {
      main.replaceChildren(h("div", { class: "lx-empty" },
        h("h2", {}, "Linux System Administration"),
        h("p", { class: "muted" }, "Quản lý server Linux qua SSH: tài nguyên CPU/RAM/ổ đĩa, tiến trình, dịch vụ systemd, nhật ký, chạy lệnh (kể cả sudo) và terminal SSH."),
        h("button", { class: "btn primary", onclick: () => editHost() }, "+ Thêm server")));
      return;
    }
    const head = h("div", { class: "lx-head" },
      h("div", {}, h("b", {}, sel.name), h("span", { class: "muted", style: { marginLeft: "8px" } }, `${sel.user}@${sel.host}:${sel.port}`)),
      h("div", { class: "lx-tabs" }, ...TABS.map(([id, label]) => h("button", { class: "rv-tab" + (tab === id ? " on" : ""), onclick: () => { tab = id; store.set("linux.tab", id); render(); } }, label))),
      h("span", { class: "tb-spacer" }),
      h("button", { class: "btn", onclick: () => bus.emit("ssh-terminal", sel.id, sel.name) }, ">_ Terminal SSH"),
      h("button", { class: "btn", onclick: () => testConn() }, "Kiểm tra kết nối"),
      h("button", { class: "btn", onclick: () => editHost(sel) }, "Sửa"));
    const body = h("div", { class: "lx-body" });
    main.replaceChildren(head, body);
    if (tab === "run") return renderRun(body);
    if (tab === "logs") return renderLogs(body);
    if (ov) drawTab(body);
    else body.replaceChildren(h("div", { class: "empty" }, "Đang kết nối…"));
    refresh(body);
  }
  async function testConn() {
    try { const r = await api("/linux/test", { body: { id: sel.id } }); toast("Kết nối OK\n" + r.uname, "ok"); } catch (e) { toast(e.message, "error"); }
  }
  async function refresh(body) {
    const host = sel, myTab = tab;
    try {
      const r = await api("/linux/overview", { body: { id: host.id } });
      if (sel !== host || tab !== myTab || !body.isConnected) return;
      ov = r;
      drawTab(body);
    } catch (e) {
      if (sel !== host || !body.isConnected) return;
      body.replaceChildren(h("div", { class: "lx-error" }, h("b", {}, "Không kết nối được"), h("pre", {}, e.message),
        h("button", { class: "btn", onclick: () => render() }, "Thử lại"), " ", h("button", { class: "btn", onclick: () => editHost(sel) }, "Sửa thông tin")));
      return;
    }
    // live refresh while the Overview / Processes tab is visible
    if (["overview", "procs"].includes(myTab)) timer = setTimeout(() => { if (currentView() === "linux" && body.isConnected && sel === host && tab === myTab && !document.hidden) refresh(body); else if (body.isConnected) timer = setTimeout(() => refresh(body), 5000); }, 5000);
  }
  function drawTab(body) {
    if (tab === "overview") return drawOverview(body);
    if (tab === "procs") return drawProcs(body);
    if (tab === "services") return drawServices(body);
  }
  function card(title, ...children) { return h("div", { class: "lx-card" }, h("div", { class: "lx-card-title" }, title), ...children); }
  function drawOverview(body) {
    const o = ov, m = o.mem;
    const cpu = o.cpu == null ? null : Math.round(o.cpu);
    const loadPct = o.load.length ? Math.round((o.load[0] / o.ncpu) * 100) : 0;
    body.replaceChildren(h("div", { class: "lx-grid" },
      card("Hệ thống",
        h("div", { class: "kv" }, h("b", {}, "Hostname"), h("span", {}, o.hostname), h("b", {}, "HĐH"), h("span", {}, o.os), h("b", {}, "Kernel"), h("span", {}, `${o.kernel} (${o.arch})`),
          h("b", {}, "Uptime"), h("span", {}, dur(o.uptime)), h("b", {}, "Người dùng"), h("span", {}, o.users.length ? o.users.map((u) => u.split(/\s+/)[0]).join(", ") : "—"))),
      card("CPU", h("div", { class: "lx-big" }, cpu == null ? "—" : cpu + "%"), bar(cpu || 0),
        h("div", { class: "muted lx-sub" }, `${o.ncpu} lõi · load ${o.load.map((x) => x.toFixed(2)).join(" / ")} (${loadPct}%)`)),
      card("Bộ nhớ", h("div", { class: "lx-big" }, pct(m.used, m.total) + "%"), bar(pct(m.used, m.total)),
        h("div", { class: "muted lx-sub" }, `${fmtSize(m.used)} / ${fmtSize(m.total)} · cache ${fmtSize(m.cached + m.buffers)}`),
        m.swapTotal ? h("div", { class: "muted lx-sub" }, `Swap ${fmtSize(m.swapUsed)} / ${fmtSize(m.swapTotal)} (${pct(m.swapUsed, m.swapTotal)}%)`) : null),
      card("Ổ đĩa", o.disks.length ? h("table", { class: "lx-table" }, h("tbody", {}, ...o.disks.map((d) => h("tr", {},
        h("td", { title: d.fs }, d.mount), h("td", { style: { width: "45%" } }, bar(d.pct)), h("td", { class: "num" }, d.pct + "%"), h("td", { class: "num muted" }, `${fmtSize(d.used)} / ${fmtSize(d.size)}`))))) : h("div", { class: "muted" }, "Không có dữ liệu")),
      card("Mạng", h("table", { class: "lx-table" }, h("tbody", {}, ...o.net.map((n) => h("tr", {}, h("td", {}, n.iface), h("td", { class: n.state === "UP" ? "ok" : "muted" }, n.state), h("td", { class: "mono" }, n.addrs.join("  "))))))),
      card(`Cổng đang nghe (${o.ports.length})`, h("div", { class: "lx-ports" }, ...o.ports.map((p) => h("span", { class: "lx-chip" }, `${p.proto} ${p.local}`)))),
      o.docker.length ? card(`Docker (${o.docker.length})`, h("table", { class: "lx-table" }, h("tbody", {}, ...o.docker.map((d) => h("tr", {}, h("td", {}, d.name), h("td", { class: "muted" }, d.image), h("td", { class: /^Up/.test(d.status) ? "ok" : "bad" }, d.status)))))) : null,
      o.systemd ? card("Dịch vụ", (() => {
        const failed = o.services.filter((s) => s.active === "failed");
        return h("div", {}, h("div", { class: "lx-big" }, `${o.services.filter((s) => s.sub === "running").length} đang chạy`),
          h("div", { class: failed.length ? "bad" : "muted" }, failed.length ? `${failed.length} lỗi: ${failed.map((s) => s.name).join(", ")}` : "Không có dịch vụ lỗi"),
          h("button", { class: "btn", style: { marginTop: "8px" }, onclick: () => { tab = "services"; render(); } }, "Quản lý dịch vụ"));
      })()) : null));
  }
  function drawProcs(body) {
    const q = h("input", { class: "input", placeholder: "Lọc tiến trình…", value: procFilter, style: { width: "260px" } });
    const tbody = h("tbody");
    const fill = () => {
      const f = procFilter.toLowerCase();
      tbody.replaceChildren(...ov.processes.filter((p) => !f || p.cmd.toLowerCase().includes(f) || p.user.toLowerCase().includes(f) || String(p.pid) === f).map((p) => h("tr", {
        oncontextmenu: (e) => contextMenu(e, [
          { label: `Dừng (kill -15 ${p.pid})`, action: () => killProc(p, 15) },
          { label: `Buộc dừng (kill -9 ${p.pid})`, danger: true, action: () => killProc(p, 9) },
          { label: "Copy PID", action: () => copyText(String(p.pid)) },
        ]) },
        h("td", { class: "num" }, p.pid), h("td", {}, p.user), h("td", { class: "num" }, p.cpu.toFixed(1)), h("td", { class: "num" }, p.mem.toFixed(1)),
        h("td", { class: "num" }, fmtSize(p.rss)), h("td", { class: "num" }, p.time), h("td", { class: "mono" }, p.cmd),
        h("td", {}, h("button", { class: "icon-btn", title: "Dừng tiến trình", onclick: () => killProc(p, 15) }, "✕")))));
    };
    q.oninput = () => { procFilter = q.value; fill(); };
    fill();
    body.replaceChildren(h("div", { class: "lx-toolbar" }, q, h("span", { class: "muted" }, "Top 30 theo CPU · tự làm mới 5 giây · chuột phải để kill")),
      h("div", { class: "lx-scroll" }, h("table", { class: "lx-table lx-data" },
        h("thead", {}, h("tr", {}, ...["PID", "User", "CPU %", "MEM %", "RSS", "Thời gian", "Lệnh", ""].map((x) => h("th", {}, x)))), tbody)));
  }
  async function killProc(p, sig) {
    if (!(await confirmBox("Dừng tiến trình", `Gửi tín hiệu ${sig} tới ${p.pid} (${p.cmd})?`, "Dừng", sig === 9))) return;
    const r = await runCmd(`kill -${sig} ${p.pid}`, p.user !== sel.user);
    if (r) toast(r.code === 0 ? "Đã gửi tín hiệu" : (r.stderr || r.stdout), r.code === 0 ? "ok" : "error");
  }
  function drawServices(body) {
    if (!ov.systemd) return body.replaceChildren(h("div", { class: "empty" }, "Server không dùng systemd."));
    const q = h("input", { class: "input", placeholder: "Lọc dịch vụ…", value: svcFilter, style: { width: "260px" } });
    const only = h("select", { class: "input", style: { width: "160px" } }, h("option", { value: "" }, "Tất cả"), h("option", { value: "running" }, "Đang chạy"), h("option", { value: "failed" }, "Lỗi"), h("option", { value: "inactive" }, "Đã dừng"));
    only.value = store.get("linux.svcOnly", "");
    const tbody = h("tbody");
    const fill = () => {
      const f = svcFilter.toLowerCase(), o = only.value;
      tbody.replaceChildren(...ov.services.filter((s) => (!f || s.name.toLowerCase().includes(f) || s.desc.toLowerCase().includes(f)) && (!o || (o === "running" ? s.sub === "running" : o === "failed" ? s.active === "failed" : s.active === "inactive"))).map((s) => h("tr", {},
        h("td", {}, h("span", { class: "lx-dot " + (s.active === "active" ? "ok" : s.active === "failed" ? "bad" : "off") }), s.name),
        h("td", { class: s.active === "failed" ? "bad" : s.active === "active" ? "ok" : "muted" }, `${s.active} (${s.sub})`),
        h("td", { class: "muted" }, s.desc),
        h("td", { class: "lx-actions" },
          s.active !== "active" ? h("button", { class: "btn", onclick: () => svc("start", s) }, "Start") : h("button", { class: "btn", onclick: () => svc("stop", s) }, "Stop"),
          h("button", { class: "btn", onclick: () => svc("restart", s) }, "Restart"),
          h("button", { class: "btn", onclick: (e) => contextMenu(e, [
            { label: "Reload", action: () => svc("reload", s) },
            { label: "Enable (tự chạy khi khởi động)", action: () => svc("enable", s) },
            { label: "Disable", action: () => svc("disable", s) },
            { label: "Xem trạng thái", action: () => showOut(`systemctl status ${s.name}`, `systemctl status ${s.name} --no-pager -l`) },
          ]) }, "⋯"),
          h("button", { class: "btn", onclick: () => { logUnit = s.name; tab = "logs"; render(); } }, "Log")))));
    };
    q.oninput = () => { svcFilter = q.value; fill(); };
    only.onchange = () => { store.set("linux.svcOnly", only.value); fill(); };
    fill();
    body.replaceChildren(h("div", { class: "lx-toolbar" }, q, only, h("button", { class: "btn", onclick: () => { ov = null; render(); } }, "↻ Làm mới")),
      h("div", { class: "lx-scroll" }, h("table", { class: "lx-table lx-data" }, h("thead", {}, h("tr", {}, ...["Dịch vụ", "Trạng thái", "Mô tả", ""].map((x) => h("th", {}, x)))), tbody)));
  }
  async function svc(action, s) {
    if (["stop", "restart", "disable"].includes(action) && !(await confirmBox("systemctl " + action, `systemctl ${action} ${s.name}?`, action, action === "stop"))) return;
    const r = await runCmd(`systemctl ${action} ${s.name}`, true);
    if (!r) return;
    toast(r.code === 0 ? `${action} ${s.name}: xong` : (r.stderr || r.stdout || "Lỗi"), r.code === 0 ? "ok" : "error");
    ov = null; render();
  }
  async function runCmd(cmd, sudo = false, timeout) {
    try { return await api("/linux/exec", { body: { id: sel.id, cmd, sudo, timeout } }); } catch (e) { toast(e.message, "error"); return null; }
  }
  async function showOut(title, cmd, sudo = false) {
    const pre = h("pre", { class: "lx-out" }, "Đang chạy…");
    modal({ title, width: "900px", body: pre });
    const r = await runCmd(cmd, sudo);
    pre.textContent = r ? (r.stdout + (r.stderr ? "\n" + r.stderr : "")).trim() || "(không có output)" : "Lỗi";
  }

  // ---------- logs ----------
  let logUnit = "";
  function renderLogs(body) {
    const unit = h("input", { class: "input", placeholder: "Dịch vụ (vd nginx) — trống = toàn hệ thống", value: logUnit, style: { width: "260px" } });
    const lines = h("select", { class: "input", style: { width: "110px" } }, ...[100, 300, 1000, 3000].map((n) => h("option", { value: n }, n + " dòng")));
    lines.value = store.get("linux.logLines", "300");
    const prio = h("select", { class: "input", style: { width: "140px" } }, h("option", { value: "" }, "Mọi mức"), h("option", { value: "err" }, "Chỉ lỗi"), h("option", { value: "warning" }, "Cảnh báo trở lên"));
    const file = h("input", { class: "input", placeholder: "hoặc file log: /var/log/nginx/error.log", style: { width: "280px" } });
    const grep = h("input", { class: "input", placeholder: "Lọc (grep)", style: { width: "160px" } });
    const sudo = h("input", { type: "checkbox" });
    const out = h("pre", { class: "lx-out lx-log" }, "Chọn nguồn log rồi bấm Xem.");
    const quote = (s) => "'" + s.replace(/'/g, "'\\''") + "'";
    const go = async () => {
      logUnit = unit.value.trim();
      store.set("linux.logLines", lines.value);
      const n = +lines.value;
      let cmd = file.value.trim() ? `tail -n ${n} ${quote(file.value.trim())}` : `journalctl --no-pager -n ${n} -o short-iso${logUnit ? " -u " + quote(logUnit) : ""}${prio.value ? " -p " + prio.value : ""}`;
      if (grep.value.trim()) cmd += ` | grep -i -- ${quote(grep.value.trim())}`;
      out.textContent = "Đang tải…";
      const r = await runCmd(cmd, sudo.checked);
      if (!r) { out.textContent = "Lỗi"; return; }
      const text = (r.stdout || r.stderr || "(trống)").replace(/\r/g, "");
      out.innerHTML = esc(text).replace(/^.*\b(error|err|fail(ed|ure)?|fatal|panic|critical)\b.*$/gim, (l) => `<span class="bad">${l}</span>`).replace(/^.*\b(warn(ing)?)\b.*$/gim, (l) => `<span class="warn">${l}</span>`);
      out.scrollTop = out.scrollHeight;
    };
    [unit, file, grep].forEach((i) => i.addEventListener("keydown", (e) => e.key === "Enter" && go()));
    body.replaceChildren(h("div", { class: "lx-toolbar" }, unit, prio, lines, file, grep, h("label", { class: "check" }, sudo, "sudo"), h("button", { class: "btn primary", onclick: go }, "Xem"), h("button", { class: "btn", onclick: () => copyText(out.textContent) }, "Copy")), out);
    if (logUnit) go();
  }

  // ---------- command runner ----------
  function renderRun(body) {
    const hist = store.get(histKey, []);
    const cmd = h("textarea", { class: "input lx-cmd", placeholder: "Lệnh shell, ví dụ: df -h && free -m   (Ctrl+Enter để chạy)" });
    const sudo = h("input", { type: "checkbox" });
    const out = h("pre", { class: "lx-out" });
    const status = h("span", { class: "muted" });
    const go = async () => {
      const c = cmd.value.trim();
      if (!c) return;
      const hs = [c, ...store.get(histKey, []).filter((x) => x !== c)].slice(0, 30);
      store.set(histKey, hs);
      status.textContent = "Đang chạy…";
      const t0 = performance.now();
      const r = await runCmd(c, sudo.checked, 600);
      if (!r) { status.textContent = "Lỗi"; return; }
      status.textContent = `exit ${r.code ?? "?"} · ${Math.round(performance.now() - t0)} ms`;
      status.className = r.code === 0 ? "ok" : "bad";
      out.textContent = (r.stdout + (r.stderr ? (r.stdout ? "\n" : "") + r.stderr : "")) || "(không có output)";
    };
    cmd.onkeydown = (e) => { if (e.key === "Enter" && e.ctrlKey) { e.preventDefault(); go(); } };
    body.replaceChildren(
      h("div", { class: "lx-run" },
        h("div", { class: "lx-run-left" },
          cmd,
          h("div", { class: "lx-toolbar" }, h("button", { class: "btn primary", onclick: go }, "▶ Chạy"), h("label", { class: "check" }, sudo, "Chạy bằng sudo"), status, h("span", { class: "tb-spacer" }), h("button", { class: "btn", onclick: () => copyText(out.textContent) }, "Copy output")),
          out),
        h("div", { class: "lx-run-right" },
          h("div", { class: "lx-group" }, "Lệnh nhanh"),
          ...QUICK.map(([label, c]) => h("div", { class: "lx-quick", title: c, onclick: () => { cmd.value = c; go(); } }, label)),
          hist.length ? h("div", { class: "lx-group" }, "Lịch sử") : null,
          ...hist.slice(0, 15).map((c) => h("div", { class: "lx-quick mono", title: c, onclick: () => { cmd.value = c; cmd.focus(); } }, c)))));
    cmd.focus();
  }

  await loadHosts();
  if (hosts.length) select(hosts.find((x) => x.id === store.get("linux.last")) || hosts[0]);
  else render();
  return {
    onShow() { if (sel && !main.querySelector(".lx-run, .lx-log")) render(); },
  };
}
