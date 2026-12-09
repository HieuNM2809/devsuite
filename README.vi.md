# DevSuite

[English](README.md) · **Tiếng Việt**

DevSuite là ứng dụng desktop Windows viết bằng **Rust** (Tauri v2 + Axum), gộp mười công cụ lập trình vào một cửa sổ, với trình quản lý file Arke nhúng ngay bên trong:

| Thanh bên | Giống | Là gì |
|---|---|---|
| **Database** (Ctrl+1) | Navicat | Strata DB Studio (`navicat_fake`), liên kết dạng thư viện Rust: MySQL, PostgreSQL, SQLite, SQL Server, MongoDB, Redis, **Elasticsearch / OpenSearch**… Tự tải lại dữ liệu bảng và truy vấn chỉ đọc (5 giây đến 5 phút), nhân đôi bảng / collection / index / key hoặc cả database |
| **API** (Ctrl+2) | Postman | Relay (`fakepostman`), chạy như tiến trình con. Mở ra là dùng được — không cần đăng nhập. Tự lưu request; dán lệnh cURL (bash, cmd hoặc PowerShell) vào ô URL để nhập |
| **Code** (Ctrl+3) | Visual Studio Code | Monaco editor, Explorer, tìm & thay trong thư mục, Source Control, xem trước Markdown/ảnh, git gutter, terminal thật. Tự lưu (sau một khoảng trễ hoặc khi đổi focus; bấm mục trên thanh trạng thái). Thay cho tab Notepad cũ |
| **Git** (Ctrl+4) | Fork + diff WebStorm | **Review code** cho branch và working tree với trình so sánh hai bên kiểu WebStorm (F7 chuyển thay đổi, sửa trực tiếp working tree, vấn đề và nhận xét ngay trên dòng), phân tích code trước khi commit, đồ thị commit, stage file/hunk, blame, lịch sử file, branch, remote, tag, stash |
| **Terminal** (Ctrl+5) | Windows Terminal | Tab cmd, PowerShell, PowerShell 7, Git Bash, WSL trên ConPTY thật. Nút mở nhanh AI agent: Claude Code, Codex, Gemini CLI, Copilot CLI, Qwen Code, OpenCode (chưa cài thì lệnh cài được gõ sẵn) |
| **Lịch** (Ctrl+6) | Google Calendar | Google Calendar, Google Tasks và Google Keep (ghi chú) ngay trong tab. Đăng nhập Google một lần, phiên được giữ lại |
| **Mermaid** (Ctrl+7) | Mermaid Live Editor | Vẽ sơ đồ với xem trước trực tiếp, mẫu cho 11 loại sơ đồ, mở/lưu `.mmd`, xuất SVG/PNG. Mermaid cũng hiển thị trong xem trước Markdown của Code |
| **Linux** (Ctrl+8) | Bảng quản trị Linux | Quản lý server qua SSH: tổng quan (CPU, RAM, ổ đĩa, mạng, cổng, Docker), tiến trình, dịch vụ systemd, nhật ký (journalctl / file), chạy lệnh có sudo, tab terminal SSH |
| **OneDrive** (Ctrl+9) | OneDrive trong File Explorer | Duyệt thư mục OneDrive kèm trạng thái Files On-Demand, giữ file trên máy hoặc giải phóng dung lượng, mở file bằng Code/Mermaid, OneDrive trên web trong cửa sổ riêng |
| **Arke** (Ctrl+0) | File Explorer | [Arke](https://github.com/Koimsurai/Arke), trình quản lý file nhanh viết bằng Rust, vẽ bằng GPU. Tìm bản đã cài hoặc tải bản portable chính thức từ GitHub Releases (kiểm tra SHA-256), mở thư mục từ Code, Git, OneDrive trong Arke. Trong bản desktop, cửa sổ Arke được gắn ngay trong tab (Pop out trả lại thành cửa sổ thường) |

**Giao diện:** mặc định nền trắng; nút mặt trăng chọn nền (White, Paper, Mist, Mint, Rose, Dark, Midnight, Graphite) hoặc Auto theo Windows.

Các công cụ gọi được nhau: mở file từ Git sang Code, mở repository của thư mục Code sang Git, mở terminal tại repository, v.v.

- **Hướng dẫn sử dụng:** [docs/user-guide.vi.md](docs/user-guide.vi.md) · [User guide (English)](docs/user-guide.en.md)
- **Nhật ký thay đổi:** [docs/CHANGELOG.vi.md](docs/CHANGELOG.vi.md) · [Changelog (English)](docs/CHANGELOG.md)

## Cài đặt

Tải `DevSuite-<phiên bản>-setup.exe` rồi chạy. Bộ cài cài cho người dùng hiện tại (không cần quyền quản trị) vào `%LOCALAPPDATA%\Programs\DevSuite`, tạo lối tắt trong Start menu (và Desktop nếu chọn) và một mục trong *Settings → Apps* để gỡ cài đặt. Bộ cài có tiếng Anh và tiếng Việt.

Yêu cầu: Windows 10/11 x64, Microsoft Edge WebView2 Runtime (Windows 11 có sẵn; nếu thiếu, bộ cài sẽ mở trang tải), và **Git for Windows** trong `PATH` để dùng công cụ Git.

Bản build cũng tạo gói portable `dist\DevSuite.zip`: giải nén ở đâu cũng được rồi chạy `devsuite.exe`.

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
```

Mọi xử lý nặng — phân tích output git, bố cục đồ thị commit, tách diff thành hunk, blame, kiểm tra review, tìm file, Markdown — đều chạy bằng Rust; các lệnh git độc lập của một yêu cầu chạy song song trên nhiều luồng. Phía giao diện chỉ vẽ kết quả.

| Crate | Vai trò |
|---|---|
| `crates/suite` (`devsuite-server`) | Thư viện server + binary `devsuite-web` (chạy trong trình duyệt) |
| `crates/desktop` (`devsuite`) | Ứng dụng desktop Tauri: hộp thoại mở/lưu native, webview con cho Google Calendar/Tasks/Keep, gắn cửa sổ Arke, cửa sổ phụ (OneDrive web) |
| `crates/relay` (`relay-server`) | Build server Relay trực tiếp từ `..\fakepostman\server-rs\src` |

Giao diện Relay (`fakepostman\public`) và dữ liệu mẫu (`fakepostman\seed`) được nhúng lúc build và giải nén vào `%APPDATA%\DevSuite\relay`. Lần chạy đầu, DevSuite tự tạo tài khoản Relay riêng (`devsuite`, mật khẩu ngẫu nhiên lưu ở `%APPDATA%\DevSuite\relay\devsuite-account.json`) và tự đăng nhập tab API. Kết nối database dùng chung với ứng dụng Strata chạy riêng.

## Build từ mã nguồn

Cần Rust (toolchain GNU — xem `rust-toolchain.toml`), WinLibs MinGW-w64 ở `D:\rust\mingw64\bin` (hoặc đặt `MINGW_BIN`) và Git. Hai thư mục `navicat_fake` và `fakepostman` phải nằm cạnh thư mục này:

```powershell
git clone https://github.com/HieuNM2809/navicat_fake.git ..\navicat_fake
git clone https://github.com/HieuNM2809/relay-api-client.git ..\fakepostman
```

Giao diện Strata (`navicat_fake\web\dist`) phải được build trước (`npm run build` trong `navicat_fake\web`).

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build.ps1                       # bản release
powershell -ExecutionPolicy Bypass -File scripts\build.ps1 -Debug                # bản debug
powershell -ExecutionPolicy Bypass -File scripts\build.ps1 -Package              # + dist\DevSuite.zip
powershell -ExecutionPolicy Bypass -File scripts\build.ps1 -Installer            # + dist\DevSuite-<phiên bản>-setup.exe
powershell -ExecutionPolicy Bypass -File scripts\build.ps1 -TargetDir C:\build\devsuite   # đặt cache build ở ổ khác
```

`-Installer` dùng NSIS 3 (`makensis`): đặt `NSIS_HOME`, thêm `makensis` vào `PATH`, hoặc để script tự tìm ở `%LOCALAPPDATA%\DevSuite-build\tools\nsis-3.11`. Script bộ cài: `installer\devsuite.nsi`.

`scripts\vendor.ps1` tải Monaco Editor, xterm.js và Mermaid vào `web\public\vendor` (tự chạy khi thiếu). Unit test Rust: `cargo test -p devsuite-server`.

## Chạy

- Desktop: `devsuite.exe` (`relay-server.exe` và `WebView2Loader.dll` phải nằm cùng thư mục).
- Trình duyệt: `devsuite-web.exe [--port 5180] [--no-open] [--no-token]` rồi mở địa chỉ được in ra (có kèm token).

## Bảo mật

- Server chỉ lắng nghe trên 127.0.0.1 và mọi lời gọi API đều cần token ngẫu nhiên.
- Mật khẩu SSH được mã hoá bằng Windows DPAPI (chỉ tài khoản Windows của bạn giải mã được). Host key được ghi nhớ ở lần kết nối đầu (`%APPDATA%\DevSuite\linux\known_hosts.json`); key bị đổi sẽ bị từ chối.
- Markdown được hiển thị không kèm HTML thô; Mermaid chạy với `securityLevel: "strict"`.

## Giấy phép

MIT — xem [LICENSE](LICENSE).

Arke là chương trình riêng của Koimsurai, giấy phép AGPL-3.0. DevSuite không chứa mã của Arke; DevSuite chỉ tải bản phát hành chính thức khi bạn yêu cầu và khởi chạy nó như một tiến trình riêng; khi gắn vào tab, DevSuite chỉ đặt cửa sổ Arke vào trong cửa sổ DevSuite.
