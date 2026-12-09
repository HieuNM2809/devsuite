# Native Rust UI (devsuite-native)

`crates/native` is DevSuite drawn by Rust on the GPU (egui), with no WebView. Tools call the
Rust backend (`devsuite_server`) in the same process: plain functions, or its routes called
through `backend.rs` (tower oneshot, no socket) instead of HTTP + JavaScript.

Renderer: OpenGL (glow). Release build, measured: window in about 0.8 s, about 106 MB RAM
(51 MB private). The WebView app uses about 200 MB plus about 860 MB in WebView2.

## Status

| Tool | Native | Notes |
| --- | --- | --- |
| Shell: sidebar, Ctrl+1..0, background presets | done | Same 8 presets as the WebView app, saved in `native.json` |
| OneDrive | done | List, sort, filter, breadcrumb, keep on device / free up space, open, reveal, open in Arke |
| Arke | done | Docked into the native window through `arke_dock` |
| Linux | done | Servers, add/edit (password encrypted with DPAPI), overview, processes (kill), services (start/stop/restart/status), network, Docker, ports, run command, SSH in Windows Terminal |
| Git | done | Repo tabs, branches/remotes/tags/stashes, commit graph, commit details with colored diff, stage/unstage/discard, commit, stash, fetch/pull/push, checkout/merge/cherry-pick/revert |
| Calendar | done | Google Calendar, Tasks and Keep in one WebView2 child window, created only when this tab opens and freed 3 minutes after you leave it (~315 MB while open). Own profile: sign in to Google once |
| Database | done (core) | Strata engine in-process, same profiles as the Strata app: connections (add/edit/test/delete), database and object tree with filter, table data (WHERE filter, sort, 200-row pages), structure, DDL, SQL query tabs (Ctrl+Enter, runs the selection), result grids. Not yet: editing cells, export/import, ER diagram, Redis key editor |
| API | done (core) | Reads the Relay workspace (collections, environments, globals) with DevSuite's built-in session, sends requests straight from Rust (reqwest), saves back on Ctrl+S. Methods, {{variables}} and dynamic ones ($guid, $timestamp, $isoTimestamp, $randomInt), :path variables, params synced with the URL, headers, raw/JSON/urlencoded/form-data text/GraphQL bodies, auth inherit/bearer/basic/API key, JSON highlighting. Not yet: pre-request and test scripts, file uploads, OAuth 2, WebSocket, runner, mocks |
| Code, Terminal, Mermaid | last | Need a native editor and terminal emulator to replace Monaco, xterm and Mermaid |

Until a tool is ported, its tab offers to open the WebView app.

## Testing without a visible window

`DEVSUITE_NATIVE_SHOT=<file.bmp>` renders the app off-screen, saves a screenshot after 5 s and
quits. `DEVSUITE_NATIVE_TOOL=<Git|Linux|OneDrive|…>` picks the tab.
`DEVSUITE_NATIVE_STRATA_DIR=<folder>` uses a separate connection store, and
`DEVSUITE_NATIVE_DB_OPEN=<db>/<table>[;<sql>]` opens that table (and runs the query) on its first connection.
`DEVSUITE_NATIVE_API_SEND=<url>` opens a new GET request for that URL in the API tab and sends it.

## Build

```powershell
cargo build --release -p devsuite-native
```

The release build needs about 3 GB of free space in the target folder.
