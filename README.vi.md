# DevSuite

[English](README.md) · **Tiếng Việt**

DevSuite là ứng dụng desktop Windows viết bằng **Rust**, gộp một bộ công cụ lập trình vào một cửa sổ. Có hai giao diện dùng chung một backend Rust (`devsuite-server`):

- **Bản native** (`devsuite-native.exe`): Rust tự vẽ bằng GPU với egui, không dùng WebView. Có mọi công cụ bên dưới, kể cả Tiện ích và Gõ Việt.
- **Bản WebView** (`devsuite.exe`, Tauri v2 + Axum + WebView2): bản mà các lối tắt chính mở. Có các công cụ bên dưới, trừ Tiện ích và Gõ Việt.

| Thanh bên | Bản native | Bản WebView | Làm gì |
|---|---|---|---|
| **Database** | Ctrl+1 | Ctrl+1 | Strata DB Studio (`navicat_fake`), liên kết dạng thư viện Rust: MySQL/MariaDB, PostgreSQL, SQLite, MongoDB, Redis và **Elasticsearch / OpenSearch** (trang xem cụm và REST console). Tab truy vấn, lưới kết quả sửa được, chốt chặn trước khi ghi vào kết nối production; bản WebView thêm tự tải lại và nhân đôi bảng hoặc database |
| **API** | Ctrl+2 | Ctrl+2 | Relay (`fakepostman`), mở ra là đã đăng nhập. Collection, environment, test, lịch sử, dán và nhập cURL, sinh code, xuất Postman v2.1; bản native còn nhập file OpenAPI, Insomnia, HAR, `.http` và mở phiên WebSocket / SSE |
| **Code** | Ctrl+3 | Ctrl+3 | Editor có Explorer, mở nhanh file, tìm và thay trong thư mục, Source Control, đi tới symbol, chia đôi editor (bản native), xem trước Markdown và ảnh, tự lưu, terminal tích hợp |
| **Git** | Ctrl+4 | Ctrl+4 | **Review code** cho branch và working tree với trình so sánh hai bên (bản WebView; bản native hiện diff gộp một cột), phân tích code trước khi commit (bản WebView), đồ thị commit, stage file và hunk, blame, lịch sử file, branch, remote, tag, stash, trình gộp 3 chiều (bản native) |
| **Terminal** | Ctrl+5 | Ctrl+5 | Tab cmd, PowerShell, PowerShell 7, Git Bash và WSL trên ConPTY thật: SSH, mở nhanh CLI AI agent; bản native thêm chia khung, khối lệnh và đoạn lệnh đã lưu |
| **Lịch** | Ctrl+6 | Ctrl+6 | Google Calendar, Tasks và Keep ngay trong tab; bản native thêm ngày âm lịch và lịch vạn niên |
| **Mermaid** | Ctrl+7 | Ctrl+7 | Vẽ sơ đồ với xem trước trực tiếp, mẫu, tìm và thay, mở / lưu `.mmd`, xuất SVG / PNG |
| **Linux** | Ctrl+8 | Ctrl+8 | Quản lý server qua SSH: tổng quan (CPU, RAM, ổ đĩa, mạng, cổng, Docker), tiến trình, dịch vụ systemd, nhật ký, chạy lệnh có sudo, terminal SSH |
| **OneDrive** | Ctrl+9 | Ctrl+9 | Thư mục OneDrive kèm trạng thái Files On-Demand: giữ trên máy hoặc giải phóng dung lượng, mở; bản native còn đổi tên, sao chép và di chuyển |
| **Tiện ích** | Ctrl+0 | – | 24 trang tiện ích: JSON, máy tính, định dạng mã, dữ liệu mẫu, hash, đổi đơn vị, thời gian, văn bản, Unicode, regex, so sánh văn bản, Markdown, Bảng CSV, giám sát hệ thống, xem log, biến môi trường, mạng, màu sắc, ảnh, mã QR, hẹn giờ, tra cứu nhanh, ghi chú, đoạn mã |
| **Arke** | (thanh bên) | Ctrl+0 | Trình khởi chạy [Arke](https://github.com/Koimsurai/Arke), trình quản lý file nhanh viết bằng Rust, vẽ bằng GPU. Tìm bản đã cài hoặc tải bản portable chính thức từ GitHub Releases (kiểm tra SHA-256) và gắn cửa sổ của nó vào tab |
| **Gõ Việt** | (thanh bên) | – | Bộ gõ tiếng Việt cho mọi ứng dụng: Telex và VNI, kiểu đặt dấu, kiểm tra chính tả (không đụng vào từ tiếng Anh), từ tắt, chuyển đổi văn bản |

Trong bản native, Ctrl+1 … Ctrl+9 và Ctrl+0 theo thứ tự trên thanh bên, có thể đổi bằng cách kéo thả; bảng trên là thứ tự mặc định. Ctrl+K mở command palette, F1 liệt kê mọi phím tắt, Ctrl+\ đặt hai công cụ cạnh nhau, và mọi công cụ trừ Lịch và Arke đều tách được ra cửa sổ riêng (Ctrl+Alt+P).

**Giao diện:** mặc định nền trắng; nút mặt trăng chọn nền (White, Paper, Mist, Mint, Rose, Dark, Midnight, Graphite) hoặc Auto theo Windows. Ở bản native, phần này nằm trong Cài đặt (Ctrl+,), cùng theme tự tạo, cỡ chữ, chế độ tương phản cao và ngôn ngữ (tiếng Việt hoặc tiếng Anh).

Các công cụ gọi được nhau: mở file từ Git sang Code, mở repository của thư mục Code sang Git, mở terminal tại repository, v.v.

- **Hướng dẫn sử dụng:** [docs/user-guide.vi.md](docs/user-guide.vi.md) · [User guide (English)](docs/user-guide.en.md)
- **Nhật ký thay đổi:** [docs/CHANGELOG.vi.md](docs/CHANGELOG.vi.md) · [Changelog (English)](docs/CHANGELOG.md)
- **Bên trong bản native (tiếng Anh):** [docs/native-ui.md](docs/native-ui.md)

## Cài đặt

Tải `DevSuite-<phiên bản>-setup.exe` rồi chạy. Bộ cài cài cả hai bản cho người dùng hiện tại (không cần quyền quản trị) vào `%LOCALAPPDATA%\Programs\DevSuite`. Lối tắt **DevSuite** trong Start menu (và trên Desktop nếu chọn) mở bản WebView, còn **DevSuite Native** trong Start menu mở bản native. Ngoài ra có một mục trong *Settings → Apps* để gỡ cài đặt. Bộ cài có tiếng Anh và tiếng Việt.

Yêu cầu: Windows 10/11 x64, Microsoft Edge WebView2 Runtime (Windows 11 có sẵn; nếu thiếu, bộ cài sẽ mở trang tải), và **Git for Windows** trong `PATH` để dùng công cụ Git.

Bản build cũng tạo gói portable `dist\DevSuite.zip`: giải nén ở đâu cũng được rồi chạy `devsuite.exe` hoặc `devsuite-native.exe`.

Nếu DevSuite đang chạy từ thư mục cài đặt, bộ cài và trình gỡ cài đặt sẽ hỏi trước, rồi đóng nó theo cách bình thường để nó kịp lưu trạng thái. Nếu nó vẫn mở, chúng dừng lại và không thay đổi gì. Gỡ cài đặt vẫn giữ dữ liệu của bạn, trừ khi bạn chọn xoá.

## Kiến trúc

```
devsuite.exe (Tauri, WebView2)
 └─ DevSuite server (Axum trên 127.0.0.1:<cổng ngẫu nhiên>, mọi /api cần token ngẫu nhiên)
     ├─ /                   giao diện web (web/public, nhúng vào binary bằng rust-embed)
     ├─ /api/fs/*           đọc/ghi/tìm/thay file (Code)
     ├─ /api/git/snapshot   status + refs + log + bố cục đồ thị commit trong một lần gọi (Rust)
     ├─ /api/git/review     review code: thống kê, file thay đổi, kiểm tra tự động (Rust)
     ├─ /api/git/diff|commit|blame|history|gutter|show   phân tích bằng Rust
     ├─ /api/md/render      Markdown → HTML an toàn (pulldown-cmark)
     ├─ /api/term           WebSocket ↔ terminal ConPTY
     ├─ /api/linux/*        SSH (russh): server, tổng quan, chạy lệnh, WebSocket ↔ PTY từ xa
     ├─ /api/onedrive/*     thư mục OneDrive, trạng thái Files On-Demand, giữ trên máy / giải phóng
     ├─ /api/arke/*         tìm / tải (kiểm tra SHA-256) / khởi chạy / gắn Arke
     ├─ Strata server (navicat_fake) trên cổng riêng, cùng tiến trình
     └─ relay-server.exe (fakepostman) là tiến trình con, tự tắt theo DevSuite (Job Object)

devsuite-native.exe (egui, OpenGL)
 ├─ cùng router DevSuite và Strata chạy trong tiến trình, gọi trực tiếp (không HTTP, không socket)
 ├─ relay-server.exe là tiến trình con, gọi qua HTTP trên 127.0.0.1 (API)
 └─ Strata server cũng có cổng riêng, kèm token ngẫu nhiên (khởi động cùng backend, giao diện không dùng)
```

Mọi xử lý nặng — phân tích output git, bố cục đồ thị commit, tách diff thành hunk, blame, kiểm tra review, tìm file, Markdown — đều chạy bằng Rust; các lệnh git độc lập của một yêu cầu chạy song song trên nhiều luồng. Phía giao diện chỉ vẽ kết quả.

| Crate | Vai trò |
|---|---|
| `crates/suite` (`devsuite-server`) | Thư viện server + binary `devsuite-web` (chạy trong trình duyệt) |
| `crates/desktop` (`devsuite-desktop`, tạo ra `devsuite.exe`) | Ứng dụng desktop Tauri: hộp thoại mở/lưu native, webview con cho Google Calendar/Tasks/Keep, gắn cửa sổ Arke, cửa sổ phụ (OneDrive web) |
| `crates/native` (`devsuite-native`) | Ứng dụng native egui: mọi công cụ vẽ bằng Rust (Lịch hiện trang của Google trong WebView2, Arke được gắn vào tab), thêm Tiện ích và Gõ Việt (xem [docs/native-ui.md](docs/native-ui.md)) |
| `crates/relay` (`relay-server`) | Build server Relay trực tiếp từ `..\fakepostman\server-rs\src` |

Giao diện Relay (`fakepostman\public`) được nhúng lúc build và giải nén vào `%APPDATA%\DevSuite\relay`. Thư mục `seed` của Relay cố ý không được nhúng vì chứa collection riêng của người phát triển, nên bản cài mới bắt đầu với workspace trống. Lần chạy đầu, DevSuite tự tạo tài khoản Relay riêng (`devsuite`, mật khẩu ngẫu nhiên lưu ở `%APPDATA%\DevSuite\relay\devsuite-account.json`) và tự đăng nhập tab API. Kết nối database dùng chung với ứng dụng Strata chạy riêng.

## Build từ mã nguồn

Cần Rust (toolchain GNU — xem `rust-toolchain.toml`), WinLibs MinGW-w64 ở `D:\rust\mingw64\bin` (hoặc đặt `MINGW_BIN`) và Git. Hai thư mục `navicat_fake` và `fakepostman` phải nằm cạnh thư mục này:

```powershell
git clone https://github.com/HieuNM2809/navicat_fake.git ..\navicat_fake
git clone https://github.com/HieuNM2809/relay-api-client.git ..\fakepostman
```

Giao diện Strata (`navicat_fake\web\dist`) phải được build trước (`npm run build` trong `navicat_fake\web`).

Tất cả (cả hai bản, `devsuite-web.exe` và `relay-server.exe`):

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build.ps1                       # bản release
powershell -ExecutionPolicy Bypass -File scripts\build.ps1 -Debug                # bản debug
powershell -ExecutionPolicy Bypass -File scripts\build.ps1 -Package              # + dist\DevSuite.zip
powershell -ExecutionPolicy Bypass -File scripts\build.ps1 -Installer            # + dist\DevSuite-<phiên bản>-setup.exe
powershell -ExecutionPolicy Bypass -File scripts\build.ps1 -TargetDir C:\build\devsuite   # đặt cache build ở ổ khác
```

`-Installer` dùng NSIS 3 (`makensis`): đặt `NSIS_HOME`, thêm `makensis` vào `PATH`, hoặc để script tự tìm ở `%LOCALAPPDATA%\DevSuite-build\tools\nsis-3.11`. Script bộ cài: `installer\devsuite.nsi`.

`scripts\vendor.ps1` tải các script editor, terminal và Mermaid mà giao diện web dùng vào `web\public\vendor` (tự chạy khi thiếu).

Chỉ bản native:

```powershell
cargo build --release -p devsuite-native
```

Bản release cần khoảng 3 GB trống trong thư mục target.

Unit test Rust: `cargo test -p devsuite-server` và `cargo test -p devsuite-native`.

## Chạy

- Bản native: `devsuite-native.exe` (`WebView2Loader.dll` phải nằm cùng thư mục, và cả `relay-server.exe` để dùng công cụ API; công cụ Lịch cần WebView2 runtime).
- Bản WebView: `devsuite.exe` (`relay-server.exe` và `WebView2Loader.dll` phải nằm cùng thư mục).
- Trình duyệt: `devsuite-web.exe [--port 5180] [--no-open] [--no-token]` rồi mở địa chỉ được in ra (có kèm token).

## Bảo mật

- Server chỉ lắng nghe trên 127.0.0.1 và mọi lời gọi API đều cần token ngẫu nhiên. Bản native gọi backend ngay trong tiến trình và không mở cổng nào cho nó; riêng Strata server (token ngẫu nhiên) và `relay-server.exe` (đăng nhập riêng) vẫn lắng nghe trên 127.0.0.1.
- Mật khẩu SSH được mã hoá bằng Windows DPAPI (chỉ tài khoản Windows của bạn giải mã được). Host key được ghi nhớ ở lần kết nối đầu (`%APPDATA%\DevSuite\linux\known_hosts.json`); key bị đổi sẽ bị từ chối.
- Markdown được hiển thị không kèm HTML thô; Mermaid chạy với `securityLevel: "strict"`.
- Bản native khoá được bằng Windows Hello (Ctrl+Alt+L), không bao giờ ghi đè file cài đặt mà nó không đọc được, và che bí mật trong file lịch sử API và trong thông báo lỗi.

## Giấy phép

MIT — xem [LICENSE](LICENSE).

Arke là chương trình riêng của Koimsurai, giấy phép AGPL-3.0. DevSuite không chứa mã của Arke; DevSuite chỉ tải bản phát hành chính thức khi bạn yêu cầu và khởi chạy nó như một tiến trình riêng; khi gắn vào tab, DevSuite chỉ đặt cửa sổ Arke vào trong cửa sổ DevSuite.
