# Native Rust UI (devsuite-native)

`crates/native` is DevSuite drawn by Rust on the GPU with egui, and no WebView. Tools call the
Rust backend (`devsuite_server`) in the same process: either as plain functions, or through its
routes called by `backend.rs` (a tower oneshot call, no socket). There is no HTTP and no
JavaScript between the UI and the backend.

## Why

| | Native (egui, OpenGL) | WebView app (Tauri + WebView2) |
| --- | --- | --- |
| Window shown | about 0.8 s | 2 to 3 s |
| Memory | about 110 MB with Database and API loaded | about 200 MB, plus about 860 MB in WebView2 |
| Exe | one 67 MB release exe | exe plus `web/` and WebView2 |

The Calendar tab is the one exception. It hosts Google's own pages in a WebView2 child window, and
that window costs about 315 MB while the tab is open.

## Layout of the code

| File | What it holds |
| --- | --- |
| `main.rs` | Window, sidebar (Ctrl+1..0), animated tool switch, appearance presets, test switches |
| `theme.rs` | The 8 presets shared with the WebView app, widget style, fonts (Segoe UI, Consolas) |
| `backend.rs` | The DevSuite router and the Strata router run in-process on a 2-thread tokio runtime. `get`/`post`/`spawn` return `Pending`, which the UI polls each frame |
| `onedrive.rs`, `linux.rs`, `git.rs`, `calendar.rs`, `database.rs`, `api.rs`, `mermaid.rs`, `terminal.rs` | One file per tool |

Each tool is created the first time its tab opens. Its settings are saved next to the
WebView app's in `%APPDATA%\DevSuite`: `native.json`, `native-git.json`, `native-mermaid.json` and `native-terminal.json`.

## Look and motion

- Widgets have rounded corners and grow slightly on hover. Popups and menus cast soft shadows,
  and scrollbars float over the content.
- In the sidebar, the selected-tool pill slides to the tool you pick. Icons lift and brighten
  on hover and dip when pressed.
- Switching tools fades the new tool in (180 ms).
- Mermaid draws its diagram on a card with a shadow, over a dotted canvas you can pan, with a
  floating zoom bar and short-lived toasts.

## Status

| Tool | State | Native today |
| --- | --- | --- |
| Shell | done | Sidebar, Ctrl+1..0, 8 background presets, animations |
| OneDrive | done | List, sort, filter, breadcrumb, parent folder, keep on device / free up space, open, show in Explorer, copy path, open in Arke |
| Arke | done | Arke's window docked inside the native window (`arke_dock`) |
| Linux | done | Servers (add/edit/delete; passwords encrypted with DPAPI), overview, processes (kill), services (start/stop/restart/status), network, Docker, ports, run command, SSH in Windows Terminal |
| Git | done (core) | Repo tabs, branches/remotes/tags/stashes, commit graph, commit details with colored diff, stage/unstage/discard, commit, stash apply/pop/drop, fetch/pull (incl. --ff-only)/push, checkout/merge/cherry-pick/revert, delete branch, copy SHA |
| Calendar | done | Google Calendar, Tasks and Keep in a WebView2 child window, created when the tab opens and freed 3 minutes after you leave it. It has its own profile, so you sign in to Google once |
| Database | done (core) | Strata engine in-process, with the same connection profiles as the Strata app: connections (add/edit/test/delete), database and object tree with filter, table data (WHERE filter, sort, 200-row pages), structure, DDL, SQL query tabs (Ctrl+Enter runs the selection), result grids |
| API | done (core) | Reads the Relay workspace (collections, environments, globals) with DevSuite's built-in session, sends requests from Rust (reqwest), saves back to Relay on Ctrl+S. Supports {{variables}} including $guid/$timestamp/$isoTimestamp/$randomInt, :path variables, params synced with the URL, headers, raw/JSON/urlencoded/form-data text/GraphQL bodies, auth inherit/bearer/basic/API key, highlighted JSON response |
| Mermaid | done | Drawn in pure Rust: mermaid-rs-renderer turns the text into SVG, resvg turns it into pixels. Line numbers and syntax colors, templates, open/save `.mmd`, copy/export SVG and PNG, pan, Ctrl+wheel zoom, fit, 1:1, sharp re-render after zooming, colors that follow the preset |
| Code | not started | |
| Terminal | done (core) | Shells in ConPTY (portable-pty) parsed by vt100 and drawn by egui: PowerShell 7, Windows PowerShell, cmd, Git Bash, WSL; tabs with the shell's title, default shell, 256 colors and true color, wide characters, scrollback (5000 lines, wheel or Shift+PageUp/Down), select with the mouse (double-click selects a word), Ctrl+C copies a selection or interrupts, Ctrl+V / right-click paste, bracketed paste, font size (Ctrl+= / Ctrl+-), clear, restart after exit, "Open terminal here" from OneDrive |

Until a tool is ported, its tab offers to open the WebView app.

## Not ported yet

This list compares the native tools with the WebView app (`web/public/js/views`), Strata and Relay.
Until these exist natively, use the WebView app for them.

### Whole tools

- **Code** (Monaco in the WebView app). Missing: the explorer, editor tabs, quick open (Ctrl+P),
  search and replace across a folder, go to line, format, CRLF/LF, language switch, Markdown
  preview (with Mermaid blocks), Source Control panel, built-in terminal panel, AI agent
  launchers, open in Git or Arke.


### Terminal

- SSH tabs to the Linux tool's servers, the AI agent launcher bar.
- Mouse reporting for full-screen apps (vim, htop mouse clicks), search in the output, clickable links.

### Git

- Blame, file history, restore a file to a commit's version.
- Create a branch or tag (from a commit or a stash), rename branch, delete or push tags, delete
  remote branches.
- Reset (soft/mixed/hard), pull --rebase.
- Clone a repository, init a new repository.
- Add, edit and remove remotes.
- Conflict resolution (ours/theirs, mark resolved).
- Add to .gitignore.
- Review mode with comments, and the pre-commit code analysis.
- Load older commits beyond the first page.
- Open a file in Code.

### Linux

- Disable a service (enable exists), reload, filter a service's log (grep).
- Copy PID, copy the ssh command, duplicate a server.

### OneDrive

- Open in Code (waits for the Code tool), open in Git.

### Arke

- Download, update or choose a different `arke.exe`. The native app reports when Arke is
  missing and points to the WebView app.
- Opening Arke in its own window instead of docked.

### Database (compared with the Strata app)

- Editing cells, inserting and deleting rows.
- Export and import (CSV, JSON, SQL), ER diagram, Redis key editor, MongoDB document editor,
  Elasticsearch query tools.

### API (compared with the Relay app)

- Pre-request and test scripts, the collection runner, mock servers, WebSocket requests.
- File fields in form-data, binary bodies, OAuth 2 and Digest auth, client certificates.
- Importing cURL, OpenAPI and Postman files, history, cookies.
- Team workspace, users and roles.
- Creating, renaming and deleting folders and collections. New requests are saved into the first
  collection.

### Mermaid

- Nothing is missing from the WebView version. The renderer is a Rust reimplementation, so a few
  diagrams can look slightly different from mermaid.js.

## Testing without a visible window

These environment switches let the app be checked without taking over the screen:

| Switch | Effect |
| --- | --- |
| `DEVSUITE_NATIVE_SHOT=<file.bmp>` | Renders the window off-screen, saves a screenshot after 5 s, quits |
| `DEVSUITE_NATIVE_TOOL=<Git\|Linux\|OneDrive\|…>` | Opens that tab |
| `DEVSUITE_NATIVE_STRATA_DIR=<folder>` | Uses a separate Database connection store |
| `DEVSUITE_NATIVE_DB_OPEN=<db>/<table>[;<sql>]` | Opens that table (and runs the query) on the first connection |
| `DEVSUITE_NATIVE_API_SEND=<url>` | Opens a new GET request for that URL in the API tab and sends it |
| `DEVSUITE_NATIVE_TERM_RUN=<command>` | Types that command into the first terminal tab |
| `DEVSUITE_NATIVE_MERMAID=<template>` | Starts the Mermaid tab on that template (Flowchart, Sequence, ER, Gantt, …) |

## Build

```powershell
cargo build --release -p devsuite-native
```

The release build needs about 3 GB of free space in the target folder. The Calendar tab needs the
WebView2 runtime, which ships with Windows 11. The API tab needs `relay-server.exe` next to the exe,
just like the WebView app does.
