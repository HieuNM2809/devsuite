# DevSuite

Một ứng dụng desktop viết bằng **Rust** (Tauri v2 + Axum) gộp sáu công cụ lập trình vào một cửa sổ:

| Thanh bên | Giống | Nguồn |
|---|---|---|
| **Database** (Ctrl+1) | Navicat | `D:\HieuNM\navicat_fake` (Strata DB Studio) — liên kết dạng thư viện Rust, chạy ngay trong tiến trình |
| **API** (Ctrl+2) | Postman | `D:\HieuNM\fakepostman` (Relay) — build `relay-server` từ mã nguồn gốc, chạy như tiến trình con |
| **Code** (Ctrl+3) | Visual Studio Code | Mới: Monaco Editor, Explorer, Search, Source Control, terminal thật (ConPTY + xterm.js) |
| **Git** (Ctrl+4) | Fork | Mới: đồ thị commit, stage từng file/hunk, branch, remote, tag, stash, merge/rebase/cherry-pick/reset |
| **Notepad** (Ctrl+5) | Notepad Windows 11 | Mới: nhiều tab, tìm/thay, đi tới dòng, encoding, CRLF/LF, tự khôi phục phiên |
| **Terminal** (Ctrl+6) | Windows Terminal / cmd | Mới: nhiều tab cmd, PowerShell, PowerShell 7, Git Bash, WSL trên PTY thật; chuột phải để copy/dán |

Các ứng dụng gọi được nhau: mở file từ Git/Notepad sang Code, mở repository từ Code sang Git, nút Terminal trong Git mở cmd tại repository, v.v.

Relay dùng thư mục dữ liệu riêng `%APPDATA%\DevSuite\relay\data`; đặt biến môi trường `DEVSUITE_RELAY_DATA=D:\HieuNM\fakepostman\data` để dùng lại tài khoản và collection sẵn có.

## Kiến trúc

```
devsuite.exe (Tauri, WebView2)
 └─ DevSuite server (Axum, 127.0.0.1:<ngẫu nhiên>, token ngẫu nhiên)
     ├─ /            giao diện web/public (nhúng vào binary bằng rust-embed)
     ├─ /api/fs/*    đọc/ghi/tìm file (Code, Notepad)
     ├─ /api/git/*   chạy git (Git, Source Control)
     ├─ /api/term    WebSocket ↔ PTY (terminal)
     ├─ Strata server (navicat_fake) trên cổng riêng, cùng tiến trình
     └─ relay-server.exe (fakepostman) — tiến trình con, tự tắt khi DevSuite tắt (Job Object)
```

| Crate | Vai trò |
|---|---|
| `crates/suite` (`devsuite-server`) | Thư viện server + binary `devsuite-web` (chạy trong trình duyệt) |
| `crates/desktop` (`devsuite`) | Ứng dụng desktop Tauri, hộp thoại mở/lưu file native |
| `crates/relay` (`relay-server`) | Build server Relay trực tiếp từ `..\fakepostman\server-rs\src` |

Giao diện Relay (`fakepostman\public`) và dữ liệu mẫu (`fakepostman\seed`) được nhúng vào binary lúc build và giải nén vào `%APPDATA%\DevSuite\relay` khi chạy. Dữ liệu Relay (tài khoản, collection) nằm ở `%APPDATA%\DevSuite\relay\data`. Kết nối database dùng chung file cấu hình với Strata DB Studio.

## Build

Cần: Rust (toolchain GNU — xem `rust-toolchain.toml`), WinLibs MinGW-w64 ở `D:\rust\mingw64\bin` (hoặc đặt `MINGW_BIN`), Git, WebView2 Runtime.
Hai thư mục `..\navicat_fake` và `..\fakepostman` phải nằm cạnh thư mục này:

```powershell
git clone https://github.com/HieuNM2809/navicat_fake.git ..\navicat_fake
git clone https://github.com/HieuNM2809/relay-api-client.git ..\fakepostman
```

Giao diện Strata (`navicat_fake\web\dist`) phải được build sẵn (`npm run build` trong `navicat_fake\web`).

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build.ps1                 # bản release
powershell -ExecutionPolicy Bypass -File scripts\build.ps1 -Debug          # bản debug
powershell -ExecutionPolicy Bypass -File scripts\build.ps1 -Package        # + dist\DevSuite.zip
powershell -ExecutionPolicy Bypass -File scripts\build.ps1 -TargetDir C:\build\devsuite   # cache build sang ổ khác
```

`scripts\vendor.ps1` tải Monaco Editor và xterm.js vào `web\public\vendor` (tự chạy khi thiếu).

## Chạy

- Desktop: `devsuite.exe` (cần `relay-server.exe` nằm cùng thư mục).
- Trình duyệt: `devsuite-web.exe [--port 5180] [--no-open]` rồi mở đường dẫn in ra (có token).

## Phím tắt chính

| Phím | Tác dụng |
|---|---|
| Ctrl+1 … Ctrl+6 | Chuyển Database / API / Code / Git / Notepad / Terminal |
| Terminal: Ctrl+Shift+T, Ctrl+Shift+W, Ctrl+Tab, Ctrl+= / Ctrl+- | Tab mới, đóng tab, chuyển tab, cỡ chữ |
| Code: Ctrl+P / Ctrl+Shift+P | Mở nhanh file / Command palette |
| Code: Ctrl+Shift+F, Ctrl+Shift+G, Ctrl+B, Ctrl+\` | Tìm trong thư mục, Source Control, ẩn/hiện sidebar, terminal |
| Git: F5 | Làm mới |
| Notepad: Ctrl+N/O/S/W, Ctrl+F/H/G, F3, F5 | Tab mới, mở, lưu, đóng, tìm, thay, đi tới dòng, tìm tiếp, chèn ngày giờ |
