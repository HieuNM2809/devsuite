
# DevSuite

**English** · [Tiếng Việt](README.vi.md)

DevSuite is a Windows desktop app written in **Rust** that puts a set of developer tools in one window. It comes in two front ends that share the same Rust backend (`devsuite-server`):

- **Native app** (`devsuite-native.exe`): drawn by Rust on the GPU with egui, no WebView. It has every tool below, including Toolbox and Gõ Việt.
- **WebView app** (`devsuite.exe`, Tauri v2 + Axum + WebView2): the app the main shortcuts open. It has the tools below except Toolbox and Gõ Việt.

| Sidebar | Native app | WebView app | What it does |
|---|---|---|---|
| **Database** | Ctrl+1 | Ctrl+1 | Strata DB Studio (`navicat_fake`), linked in as a Rust library: MySQL/MariaDB, PostgreSQL, SQLite, MongoDB, Redis and **Elasticsearch / OpenSearch** (cluster view and REST console). Query tabs, editable result grids, a guard before writes on production connections; the WebView app adds auto reload and duplicating tables or databases |
| **API** | Ctrl+2 | Ctrl+2 | Relay (`fakepostman`), opened already signed in. Collections, environments, tests, history, cURL paste and import, code snippets, Postman v2.1 export; the native app also imports OpenAPI, Insomnia, HAR and `.http` files and opens WebSocket / SSE sessions |
| **Code** | Ctrl+3 | Ctrl+3 | Editor with Explorer, quick open, search and replace in a folder, Source Control, go to symbol, split editors (native app), Markdown and image preview, auto save, built-in terminal |
| **Git** | Ctrl+4 | Ctrl+4 | **Code review** of branches and working trees with a side-by-side diff (WebView app; unified in the native app), code analysis before commit (WebView app), commit graph, file and hunk staging, blame, file history, branches, remotes, tags, stashes, a 3-way merge editor (native app) |
| **Terminal** | Ctrl+5 | Ctrl+5 | cmd, PowerShell, PowerShell 7, Git Bash and WSL tabs on a real ConPTY: SSH, one-click AI agent CLIs; the native app adds split panes, command blocks and saved commands |
| **Calendar** [*Lịch*] | Ctrl+6 | Ctrl+6 | Google Calendar, Tasks and Keep inside the tab; the native app adds the Vietnamese lunar date and almanac |
| **Mermaid** | Ctrl+7 | Ctrl+7 | Diagram editor with live preview, templates, find and replace, open / save `.mmd`, SVG / PNG export |
| **Linux** | Ctrl+8 | Ctrl+8 | Servers over SSH: overview (CPU, memory, disks, network, ports, Docker), processes, systemd services, logs, commands with sudo, SSH terminals |
| **OneDrive** | Ctrl+9 | Ctrl+9 | Your OneDrive folders with their Files On-Demand state: keep on this device or free up space, open; the native app also renames, copies and moves |
| **Toolbox** [*Tiện ích*] | Ctrl+0 | – | 24 utility pages: JSON, calculator, formatter, fake data, hashes, units, time, text, Unicode, regex, text compare, Markdown, CSV table, system monitor, log viewer, environment variables, network, colours, images, QR codes, timers, cheat sheets, notes, snippets |
| **Arke** | (sidebar) | Ctrl+0 | Launcher for [Arke](https://github.com/Koimsurai/Arke), a fast GPU-drawn file explorer written in Rust. Finds an installed copy or downloads the official portable exe from GitHub Releases (SHA-256 checked) and docks its window in the tab |
| **Gõ Việt** | (sidebar) | – | A Vietnamese input method for every app: Telex and VNI, tone placement, spell check that leaves English words alone, abbreviations, a text converter |

In the native app, Ctrl+1 … Ctrl+9 and Ctrl+0 follow the sidebar order, which you can change by dragging; the table shows the default order. Ctrl+K opens the command palette, F1 lists every shortcut, Ctrl+\ shows two tools side by side, and any tool except Calendar and Arke can move into its own window (Ctrl+Alt+P).

**Appearance:** white by default; the moon button picks a background (White, Paper, Mist, Mint, Rose, Dark, Midnight, Graphite) or Auto, which follows Windows. In the native app this is in Settings (Ctrl+,), with your own themes, text size, contrast mode and the language (Vietnamese or English).

The tools call each other: open a file from Git in Code, open the repository of a Code folder in Git, open a terminal at a repository, and so on.

- **User guide:** [docs/user-guide.en.md](docs/user-guide.en.md) · [Hướng dẫn sử dụng](docs/user-guide.vi.md)
- **Changelog:** [docs/CHANGELOG.md](docs/CHANGELOG.md) · [Nhật ký thay đổi](docs/CHANGELOG.vi.md)
- **Native app internals:** [docs/native-ui.md](docs/native-ui.md)

## Install

Download `DevSuite-<version>-setup.exe` and run it. It installs both apps for the current user (no administrator rights) into `%LOCALAPPDATA%\Programs\DevSuite`. The **DevSuite** shortcut in the Start menu (and optionally on the Desktop) opens the WebView app, and **DevSuite Native** in the Start menu opens the native app. There is also an entry in *Settings → Apps* to uninstall it. The installer is in English or Vietnamese.

Requirements: Windows 10/11 x64, Microsoft Edge WebView2 Runtime (built into Windows 11; the installer offers the download if it is missing), and **Git for Windows** on `PATH` for the Git tool.

A portable zip (`dist\DevSuite.zip`) is also produced by the build: unzip anywhere and run `devsuite.exe` or `devsuite-native.exe`.

If DevSuite is running from the install folder, setup and the uninstaller ask first, then close it normally so it saves its state. If it stays open, they stop without changing anything. Uninstalling keeps your data unless you choose to delete it.

## Architecture

```
devsuite.exe (Tauri, WebView2)
 └─ DevSuite server (Axum on 127.0.0.1:<random port>, random token on every /api call)
     ├─ /                   web UI (web/public, embedded in the binary with rust-embed)
     ├─ /api/fs/*           read/write/search/replace files (Code)
     ├─ /api/git/snapshot   status + refs + log + commit-graph layout in one call (Rust)
     ├─ /api/git/review     code review: range stats, changed files, automatic checks (Rust)
     ├─ /api/git/diff|commit|blame|history|gutter|show   parsed in Rust
     ├─ /api/md/render      Markdown → safe HTML (pulldown-cmark)
     ├─ /api/term           WebSocket ↔ ConPTY terminal
     ├─ /api/linux/*        SSH (russh): hosts, overview, exec, WebSocket ↔ remote PTY
     ├─ /api/onedrive/*     OneDrive folders, Files On-Demand state, pin / free up space
     ├─ /api/arke/*         find / download (SHA-256 checked) / launch / dock Arke
     ├─ Strata server (navicat_fake) on its own port, same process
     └─ relay-server.exe (fakepostman) as a child process, killed with DevSuite (Job Object)

devsuite-native.exe (egui, OpenGL)
 ├─ the same DevSuite and Strata routers in-process, called directly (no HTTP, no socket)
 ├─ relay-server.exe as a child process, called over HTTP on 127.0.0.1 (API)
 └─ Strata server on its own port too, with a random token (started with the backend, not used by the UI)
```

All heavy work — parsing git output, laying out the commit graph, splitting diffs into hunks, blame, review checks, searching files, Markdown — runs in Rust. Independent git commands of one request run in parallel threads. The UI side only draws.

| Crate | Role |
|---|---|
| `crates/suite` (`devsuite-server`) | Server library + `devsuite-web` binary (runs the suite in your browser) |
| `crates/desktop` (`devsuite-desktop`, builds `devsuite.exe`) | Tauri desktop app: native open/save dialogs, child webviews for Google Calendar/Tasks/Keep, Arke docking, extra windows (OneDrive web) |
| `crates/native` (`devsuite-native`) | Native egui app: every tool drawn in Rust (Calendar shows Google's pages in WebView2, Arke is docked), plus Toolbox and Gõ Việt (see [docs/native-ui.md](docs/native-ui.md)) |
| `crates/relay` (`relay-server`) | Builds Relay's server straight from `..\fakepostman\server-rs\src` |

Relay's UI (`fakepostman\public`) is embedded at build time and extracted to `%APPDATA%\DevSuite\relay`. Its `seed` folder is left out on purpose: it holds the developer's own collections, so a new install starts with an empty workspace. On first start DevSuite creates its own Relay account (`devsuite`, random password in `%APPDATA%\DevSuite\relay\devsuite-account.json`) and signs the API tab in automatically. Database connections are shared with the standalone Strata app.

## Build from source

Needs Rust (GNU toolchain, see `rust-toolchain.toml`), WinLibs MinGW-w64 at `D:\rust\mingw64\bin` (or set `MINGW_BIN`) and Git. `navicat_fake` and `fakepostman` must sit next to this folder:

```powershell
git clone https://github.com/HieuNM2809/navicat_fake.git ..\navicat_fake
git clone https://github.com/HieuNM2809/relay-api-client.git ..\fakepostman
```

Strata's UI (`navicat_fake\web\dist`) must be built first (`npm run build` in `navicat_fake\web`).

Everything (both apps, `devsuite-web.exe` and `relay-server.exe`):

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build.ps1                       # release build
powershell -ExecutionPolicy Bypass -File scripts\build.ps1 -Debug                # debug build
powershell -ExecutionPolicy Bypass -File scripts\build.ps1 -Package              # + dist\DevSuite.zip
powershell -ExecutionPolicy Bypass -File scripts\build.ps1 -Installer            # + dist\DevSuite-<version>-setup.exe
powershell -ExecutionPolicy Bypass -File scripts\build.ps1 -TargetDir C:\build\devsuite   # build cache on another drive
```

`-Installer` uses NSIS 3 (`makensis`): set `NSIS_HOME`, put `makensis` on `PATH`, or let the script look in `%LOCALAPPDATA%\DevSuite-build\tools\nsis-3.11`. The installer script is `installer\devsuite.nsi`.

`scripts\vendor.ps1` downloads the editor, terminal and Mermaid scripts the web UI uses into `web\public\vendor` (runs automatically when missing).

Native app only:

```powershell
cargo build --release -p devsuite-native
```

The release build needs about 3 GB of free space in the target folder.

Rust unit tests: `cargo test -p devsuite-server` and `cargo test -p devsuite-native`.

## Run

- Native app: `devsuite-native.exe` (`WebView2Loader.dll` must be in the same folder, and `relay-server.exe` too for the API tool; the Calendar tool needs the WebView2 runtime).
- WebView app: `devsuite.exe` (`relay-server.exe` and `WebView2Loader.dll` must be in the same folder).
- Browser: `devsuite-web.exe [--port 5180] [--no-open] [--no-token]`, then open the printed address (it contains the access token).

## Security notes

- The server listens only on 127.0.0.1 and every API call needs the random token. The native app calls the backend in-process and opens no port for it; the Strata server (random token) and `relay-server.exe` (its own sign-in) still listen on 127.0.0.1.
- SSH passwords are encrypted with Windows DPAPI (only your Windows account can decrypt them). Host keys are pinned on first connect (`%APPDATA%\DevSuite\linux\known_hosts.json`); a changed key is refused.
- Markdown is rendered without raw HTML; Mermaid runs with `securityLevel: "strict"`.
- The native app can lock with Windows Hello (Ctrl+Alt+L), never writes over a settings file it cannot read, and masks secrets in the API history file and in error messages.

## License

MIT — see [LICENSE](LICENSE).

Arke is a separate program by Koimsurai under AGPL-3.0. DevSuite does not include its code; it downloads the official release on request and starts it as its own process. When docked in the tab, DevSuite only places Arke's window inside its own.
