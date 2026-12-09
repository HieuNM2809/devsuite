
# DevSuite

**English** · [Tiếng Việt](README.vi.md)

DevSuite is a Windows desktop app written in **Rust** (Tauri v2 + Axum) that puts ten developer tools in one window, plus a launcher for the Arke file explorer:

| Sidebar | Works like | What it is |
|---|---|---|
| **Database** (Ctrl+1) | Navicat | Strata DB Studio (`navicat_fake`), linked in as a Rust library: MySQL, PostgreSQL, SQLite, SQL Server, MongoDB, Redis, **Elasticsearch / OpenSearch** and more |
| **API** (Ctrl+2) | Postman | Relay (`fakepostman`), run as a child process. Opens signed in — no login screen |
| **Code** (Ctrl+3) | Visual Studio Code | Monaco editor, Explorer, search & replace in files, Source Control, Markdown/image preview, git gutter, real terminal |
| **Git** (Ctrl+4) | Fork + WebStorm diff | **Code review** of branches and working trees with a WebStorm-style side-by-side diff (F7 navigation, editable working tree, inline issues and comments), code analysis before commit, commit graph, file/hunk staging, blame, file history, branches, remotes, tags, stashes |
| **Notepad** (Ctrl+5) | Windows 11 Notepad | Tabs, find/replace, go to line, encodings, CRLF/LF, session restore |
| **Terminal** (Ctrl+6) | Windows Terminal | cmd, PowerShell, PowerShell 7, Git Bash and WSL tabs on a real ConPTY |
| **Calendar** (Ctrl+7) | Google Calendar | The real Google Calendar in its own window, plus Google's embed view in the tab |
| **Mermaid** (Ctrl+8) | Mermaid Live Editor | Diagram editor with live preview, templates for 11 diagram types, open/save `.mmd`, export SVG/PNG. Mermaid also renders in Markdown previews in Code |
| **Linux** (Ctrl+9) | Linux admin panel | Manage servers over SSH: overview (CPU, memory, disks, network, ports, Docker), processes, systemd services, logs (journalctl / files), run commands with sudo, SSH terminal tabs |
| **OneDrive** (Ctrl+0) | OneDrive in File Explorer | Browse your OneDrive folders with their Files On-Demand state, keep files on this device or free up space, open files in Code/Notepad/Mermaid, OneDrive on the web in its own window |
| **Arke** | File Explorer | Launcher for [Arke](https://github.com/Koimsurai/Arke), a fast GPU-drawn file explorer written in Rust. Finds an installed copy or downloads the official portable exe from GitHub Releases (SHA-256 checked), opens folders from Code, Git and OneDrive in it. Arke runs in its own window |

The tools call each other: open a file from Git in Code, open the repository of a Code folder in Git, open a terminal at a repository, and so on.

- **User guide:** [docs/user-guide.en.md](docs/user-guide.en.md) · [Hướng dẫn sử dụng](docs/user-guide.vi.md)

## Install

Download `DevSuite-<version>-setup.exe` and run it. It installs for the current user (no administrator rights) into `%LOCALAPPDATA%\Programs\DevSuite`, adds Start menu (and optionally Desktop) shortcuts and an entry in *Settings → Apps* to uninstall it. The installer is in English or Vietnamese.

Requirements: Windows 10/11 x64, Microsoft Edge WebView2 Runtime (built into Windows 11; the installer offers the download if it is missing), and **Git for Windows** on `PATH` for the Git tool.

A portable zip (`dist\DevSuite.zip`) is also produced by the build: unzip anywhere and run `devsuite.exe`.

## Architecture

```
devsuite.exe (Tauri, WebView2)
 └─ DevSuite server (Axum on 127.0.0.1:<random port>, random token on every /api call)
     ├─ /                   web UI (web/public, embedded in the binary with rust-embed)
     ├─ /api/fs/*           read/write/search/replace files (Code, Notepad)
     ├─ /api/git/snapshot   status + refs + log + commit-graph layout in one call (Rust)
     ├─ /api/git/review     code review: range stats, changed files, automatic checks (Rust)
     ├─ /api/git/diff|commit|blame|history|gutter|show   parsed in Rust
     ├─ /api/md/render      Markdown → safe HTML (pulldown-cmark)
     ├─ /api/term           WebSocket ↔ ConPTY terminal
     ├─ /api/linux/*        SSH (russh): hosts, overview, exec, WebSocket ↔ remote PTY
     ├─ /api/onedrive/*     OneDrive folders, Files On-Demand state, pin / free up space
     ├─ /api/arke/*         find / download (SHA-256 checked) / launch Arke
     ├─ Strata server (navicat_fake) on its own port, same process
     └─ relay-server.exe (fakepostman) as a child process, killed with DevSuite (Job Object)
```

All heavy work — parsing git output, laying out the commit graph, splitting diffs into hunks, blame, review checks, searching files, Markdown — runs in Rust. Independent git commands of one request run in parallel threads. The browser side only draws.

| Crate | Role |
|---|---|
| `crates/suite` (`devsuite-server`) | Server library + `devsuite-web` binary (runs the suite in your browser) |
| `crates/desktop` (`devsuite`) | Tauri desktop app: native open/save dialogs, extra windows (Google Calendar, OneDrive web) |
| `crates/relay` (`relay-server`) | Builds Relay's server straight from `..\fakepostman\server-rs\src` |

Relay's UI (`fakepostman\public`) and sample data (`fakepostman\seed`) are embedded at build time and extracted to `%APPDATA%\DevSuite\relay`. On first start DevSuite creates its own Relay account (`devsuite`, random password in `%APPDATA%\DevSuite\relay\devsuite-account.json`) and signs the API tab in automatically. Database connections are shared with the standalone Strata app.

## Build from source

Needs Rust (GNU toolchain, see `rust-toolchain.toml`), WinLibs MinGW-w64 at `D:\rust\mingw64\bin` (or set `MINGW_BIN`) and Git. `navicat_fake` and `fakepostman` must sit next to this folder:

```powershell
git clone https://github.com/HieuNM2809/navicat_fake.git ..\navicat_fake
git clone https://github.com/HieuNM2809/relay-api-client.git ..\fakepostman
```

Strata's UI (`navicat_fake\web\dist`) must be built first (`npm run build` in `navicat_fake\web`).

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build.ps1                       # release build
powershell -ExecutionPolicy Bypass -File scripts\build.ps1 -Debug                # debug build
powershell -ExecutionPolicy Bypass -File scripts\build.ps1 -Package              # + dist\DevSuite.zip
powershell -ExecutionPolicy Bypass -File scripts\build.ps1 -Installer            # + dist\DevSuite-<version>-setup.exe
powershell -ExecutionPolicy Bypass -File scripts\build.ps1 -TargetDir C:\build\devsuite   # build cache on another drive
```

`-Installer` uses NSIS 3 (`makensis`): set `NSIS_HOME`, put `makensis` on `PATH`, or let the script look in `%LOCALAPPDATA%\DevSuite-build\tools\nsis-3.11`. The installer script is `installer\devsuite.nsi`.

`scripts\vendor.ps1` downloads Monaco Editor, xterm.js and Mermaid into `web\public\vendor` (runs automatically when missing). Rust unit tests: `cargo test -p devsuite-server`.

## Run

- Desktop: `devsuite.exe` (`relay-server.exe` and `WebView2Loader.dll` must be in the same folder).
- Browser: `devsuite-web.exe [--port 5180] [--no-open] [--no-token]`, then open the printed address (it contains the access token).

## Security notes

- The server listens only on 127.0.0.1 and every API call needs the random token.
- SSH passwords are encrypted with Windows DPAPI (only your Windows account can decrypt them). Host keys are pinned on first connect (`%APPDATA%\DevSuite\linux\known_hosts.json`); a changed key is refused.
- Markdown is rendered without raw HTML; Mermaid runs with `securityLevel: "strict"`.

## License

MIT — see [LICENSE](LICENSE).

Arke is a separate program by Koimsurai under AGPL-3.0. DevSuite does not include its code; it downloads the official release on request and starts it as its own process.
