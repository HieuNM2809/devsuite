# Native Rust UI (devsuite-native)

`crates/native` is DevSuite drawn by Rust on the GPU with egui, and no WebView. Tools call the
Rust backend (`devsuite_server`) in the same process: either as plain functions, or through its
routes called by `backend.rs` (a tower oneshot call, no socket). There is no HTTP and no
JavaScript between the UI and the backend. The one exception is the API tool, which reads and saves
its workspace over HTTP on 127.0.0.1, in the `relay-server.exe` the backend starts.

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
| `main.rs` | Window, sidebar (Ctrl+1..0), animated tool switch, split view, popout windows (one egui viewport per popped-out tool), the settings popup and its tabs, Arke docking, screenshot runs |
| `theme.rs` | The 8 presets shared with the WebView app, widget style (13 px text, 26 px controls, 5 px corners, as in `web/public/css/app.css`), fonts (Segoe UI, Consolas) |
| `icons.rs` | The WebView app's line icons (24×24 SVG paths, stroke 1.75), rasterised once per size by resvg and tinted per use |
| `kit.rs` | Shared widgets in the WebView app's style: toolbar buttons (icon over label), icon buttons, list sections with a count and an add button, tree rows, 30 px buttons (`btn`, `primary_btn`, `danger_btn`), themed status text colours, `spinner`, loading cards, empty states, toasts. See [Shared helpers](#shared-helpers) |
| `palette.rs` | The app-wide command palette (Ctrl+K) |
| `shell.rs` | The shortcut sheet (F1), the notification centre, Windows' accent colour |
| `i18n.rs` | The English texts. The code writes Vietnamese: see [Shared helpers](#shared-helpers) |
| `preview.rs` | Code's Markdown and image preview |
| `backend.rs` | The DevSuite router and the Strata router run in-process on a 2-thread tokio runtime. `get`/`post`/`spawn` return `Pending`, which the UI polls each frame |
| `onedrive.rs`, `linux.rs`, `git.rs`, `calendar.rs`, `database.rs`, `api.rs`, `mermaid.rs`, `terminal.rs`, `code.rs` | One file per tool |
| `dbx.rs` | Database extras: dev / staging / prod environments and the write guard, risky statements, copy and export formats, SQL formatter and completion, EXPLAIN trees, ER diagrams, schema compare, import readers |
| `apix.rs` | API extras: importers, Postman export, request history, response diff, timing, live WebSocket / SSE sessions |
| `vietkey.rs`, `vnengine.rs` | Gõ Việt: the hooks, tray icon and page, and the typing engine |
| `elastic.rs` | The Elasticsearch cluster view inside Database: overview, nodes, indices, document search, REST console |
| `toolbox.rs`, `tb_*.rs` | Toolbox [*Tiện ích*]: the searchable page list in `toolbox.rs`, one `tb_<name>.rs` file per page |
| `gitmerge.rs` | Git's 3-way merge editor: conflict blocks side by side, pick ours / theirs / both, editable result |
| `secure.rs` | Lock with Windows Hello, settings backup and restore through OneDrive |
| `syntax.rs` | Code's syntax colors: one hand-written single-pass lexer for 42 languages and file types (no regex, no syntect), cached per text so typing only re-lexes when the text changes |

Each tool is created the first time its tab opens. Settings and data are saved next to the WebView
app's in `%APPDATA%\DevSuite`:

| Files | Tool |
| --- | --- |
| `native.json`, `native-themes.json` | The app shell; custom themes |
| `native-git.json` | Git: open and recent repositories, commit templates, commit drafts |
| `native-code.json` | Code: open folder, tabs, unsaved drafts |
| `native-terminal.json` | Terminal: tabs, own profiles, colours |
| `native-mermaid.json`, `native-mermaid-history.json` | Mermaid |
| `native-db-env.json`, `-db-history`, `-db-saved`, `-db-tabs` | Database: which connections are dev / staging / prod, query history, saved queries, open query tabs |
| `native-elastic-history.json`, `native-es-console.json`, `-es-prefs`, `-es-searches` | Elasticsearch |
| `native-api-history.json`, `native-api-tabs.json` | API: history (secrets masked), open tabs |
| `native-linux.json`, `native-linux-snippets.json` | Linux: pinned servers and view settings; saved commands and command history |
| `native-onedrive.json`, `native-calendar.json`, `native-vietkey.json` | OneDrive, Calendar (saved lunar dates), Gõ Việt |
| `native-toolbox.json` | Toolbox: last page, folded list |
| `native-tb-<name>.json`, `native-sysmon.json` | One per Toolbox page that has settings or data |

These files are written with `theme::write_atomic` (a temporary file, then a rename), and a file
that cannot be read or parsed is never written over: see [Shared helpers](#shared-helpers).

## Shared helpers

Tool code uses these instead of its own versions:

| Helper | What it is for |
| --- | --- |
| `kit::ok_text(p)`, `kit::warn_text(p)`, `kit::bad_text(p)` | Green, amber and red for status **text** and thin marks. Each is the base colour pushed (with `theme::readable`) to 4.5:1 contrast on `p.bg` in the current theme. The fixed `kit::GREEN`, `kit::RED` and `kit::AMBER` are only for fills, icons and strokes; plain amber is about 2.5:1 on light themes. |
| `kit::btn(ui, p, icon, label)` | A normal outlined 30 px button with an optional icon (empty label for an icon-only square). |
| `kit::primary_btn` / `kit::danger_btn(ui, p, icon, label)` | Painted 30 px accent and red buttons: the main action of a view, and destructive confirmations (delete, overwrite, force). `kit::primary(text, p)` is the same accent button as a widget, for `ui.add`, `ui.add_enabled` and `ui.add_sized` (it takes `.min_size`); it reacts to hover, press and keyboard focus. |
| `kit::spinner(ui, size, color)` | A small ring of 8 dots that steps 10 times a second. Use it instead of `egui::Spinner` or `ui.spinner()`, which repaint the whole app every frame. It holds still (one repaint a second) while the window is unfocused and stops while it is minimised. `kit::loading` and the skeleton shimmer follow the same rules. In a fixed rect: `ui.put(rect, \|ui: &mut egui::Ui\| kit::spinner(ui, size, color))`. |
| `i18n::t("…")`, `i18n::tf(format!("…"))` | Every text on screen, written in Vietnamese. With English chosen, `t` looks the text up in the table of `i18n.rs` and `tf` matches the finished text against its templates, so a template needs some literal text besides its placeholders, and both languages need the same placeholders. A noun after the count 1 is made singular there ("1 files" is shown as "1 file"): no plural code in the tools. |
| `theme::write_atomic(path, data)` | Every settings or document save. It writes a temp file next to the target with a name of its own (`.<name>.tmp-<pid>-<counter>`, created new), so two threads saving the same file never share one; flushes it to disk; then renames it over the target through `theme::replace_file`, which retries for about 0.3 s while Windows reports the target busy (antivirus, OneDrive, an editor). A path without a file name is refused. `tb_image::write_bytes_atomic` is the byte version, and `code::save_file` replaces documents with `ReplaceFileW` so their attributes and ACL are kept. |
| `theme::load_or_keep::<T>(path, backup) -> Kept<T>` | Reading a JSON settings file without ever losing it. Missing or blank: `T::default()`. Parses: the value. Cannot be read (locked, no access): defaults and `blocked`, no copy. Does not parse: defaults, `blocked`, and with `backup` a copy at `<name>.bad-<ms>`. `Kept` has `value`, `problem` (translated text for a toast or banner), `blocked` and `copy`. A tool writes only while not `blocked`, shows `problem`, and offers *reload* (call again with `backup: copy.is_none()`) or *overwrite* (clear `blocked`; the copy stays). Give `T` `#[serde(default)]` on every field so files from older or newer builds still parse, and pass `backup: false` in tests and screenshot runs. `toolbox::load_settings` (Toolbox pages, Calendar) and `code::load_settings` (Code, Git) follow the same rules; `tb_notes::copy_aside` makes numbered `.bad-<time>` copies that never overwrite an earlier one. |

Nothing is written, copied or relaunched in a screenshot run (`DEVSUITE_NATIVE_SHOT`).

## Look and motion

The native UI follows the WebView app's look: the same sidebar (64 px, line icons over a label,
accent-tinted pill with a bar on the left), toolbars of icon-over-label buttons, compact 13 px
text, and lists with small uppercase section titles.

- Text uses Segoe UI with its Semibold and Bold faces for titles, like the WebView app's 600/700
  weights.
- Database has Strata's top bar (Strata DB Studio, + Connection, New query, search), its welcome
  page and a status bar; API has Relay's top bar, a home page with a greeting banner, counts,
  recent requests and quick actions, and a status bar.
- Git shows the commit table with Description / Author / Date / SHA columns, relative dates and
  outlined ref labels, and the commit details under the graph (files on the left, diff on the
  right), with "Uncommitted changes" and "All commits" at the top of the left list.
- Terminal has the WebView app's flat tab strip with the shortcut hint on the right; Linux puts its
  tabs in the header row and starts the overview with a System card.
- Tabs in a view are underlined (Linux, Database table views).
- Buttons and inputs have 5 px corners; popups and menus cast soft shadows, and scrollbars float
  over the content.
- In the sidebar, the selected-tool pill slides to the tool you pick.
- Results of Git operations, cURL import and OneDrive renames show as toasts in the bottom-right
  corner (4 s, errors 8 s, long texts longer; click to dismiss). The notification centre keeps them.
- Ctrl+K (or a click on the logo) opens the command palette: go to a tool, change the theme, open
  a folder in Code, open a repository in Git, open a terminal, open a Toolbox page or a settings tab. In the Terminal tab Ctrl+K is left
  to the shell.
- Switching tools fades the new tool in (180 ms).
- Settings (Ctrl+,) is a popup with five tabs: Giao diện, Hiển thị, Thanh bên, Bảo mật and Sao lưu
  (Appearance, Display, Sidebar, Security, Backup). Colour pickers open in place: a popup of their
  own would close the settings.
- Ctrl+\ splits the window between two tools, and closes the split or brings the same pair back.
- Settings > Giao diện > Tuỳ chỉnh giao diện… opens the theme editor: colour fields with a live preview
  (toolbar, buttons, a field, table rows, highlighted code), WCAG contrast ratios with AA/AAA
  chips and one-click fixes ("Tự sửa tương phản"), and the list of saved themes (edit,
  duplicate, rename, delete after a confirmation, import, export, reset to the base preset).
  `native-themes.json` is written to a temp file and then renamed. A file that does not parse is
  copied to `native-themes.json.bad-<time>`, nothing is saved over it, and the editor shows a
  banner: read it again (merged with the themes in memory) or overwrite it on the next save.
- Mermaid draws its diagram on a card with a shadow, over a dotted canvas you can pan, with a
  floating zoom bar and short-lived toasts.

## Popout windows

Every tool except Calendar and Arke (`splittable()` in `main.rs`) can live in its own OS window.
Each popped-out tool is an egui viewport (`ViewportId::from_hash_of(("devsuite-popout", label))`)
drawn with `show_viewport_immediate`, so it shares the tool's state with the main window.

- Open one from the sidebar's right-click menu (*Mở trong cửa sổ riêng*), the command palette
  (*Cửa sổ riêng: mở …*) or Ctrl+Alt+P, which is read before any tool sees the keys. The main
  window moves on to the next tool; selecting the popped tool there shows a placeholder with
  *Đến cửa sổ đó* (focus it) and *Đưa về cửa sổ chính*.
- The window's 30 px header has the tool name, an always-on-top pin and a back button. Ctrl+Alt+P
  in the window, the back button or closing it puts the tool back; Ctrl+Alt+L locks from there.
- `native.json` keeps the popped tools (`popouts`), the pinned ones (`popout_top`) and each
  window's last position and size (`popout_rects`, in points; minimised windows are not
  recorded). They are opened again on the next start.
- While DevSuite is locked, the windows stay alive but hidden, and keep their place.
- A popped tool is taken out of the split view, Arke never docks into a popout, the keyboard
  follows Terminal when it moves, and screenshot runs (`DEVSUITE_NATIVE_SHOT`) open no popouts.

## Status

| Tool | State | Native today |
| --- | --- | --- |
| Shell | done | Sidebar, Ctrl+1..0, 8 background presets, animations, split view, popout windows (Ctrl+Alt+P; every tool but Calendar and Arke) |
| OneDrive | done | List, sort, filter, breadcrumb, parent folder, keep on device / free up space, open, show in Explorer, copy path, open in Arke, kind filter, sort by type, breadcrumb drop-downs, selection bar (open, copy paths, keep / free, folder size, Recycle Bin after a confirmation), folder summary, checked rename, Open with…, copy name, details panel, grid view, large-file and duplicate reports |
| Arke | done | Arke's window docked inside the native window (`arke_dock`), or released to a window of its own; it hides while the palette, settings or a dialog lies over it |
| Linux | done | Servers (add/edit/delete; passwords encrypted with DPAPI), overview, processes (kill), services (start/stop/restart/status/log), network, Docker (start/stop/restart/remove, logs, a shell in a container), ports, logs (a file, journalctl or Docker; follow, filter), run command (asks first for risky commands such as `rm`, `systemctl stop`, `docker rm`; saved commands, history per server), duplicate a server, alerts that open the page explaining them, pinned servers, copy `user@host` / ssh command / PID / process command line, F5 and Ctrl+F, SSH in the Terminal tool or in Windows Terminal |
| Git | done (core) | Repo tabs, branches/remotes/tags/stashes with a filter, commit graph, commit details with colored diff, pictures before / after, stage/unstage/discard of files, hunks and picked lines, commit (templates, amend), reorder / reword / squash / drop commits not pushed yet, code review of a branch or the working tree (files, findings, commits; tick files as seen), compare two refs, blame, file history, stash apply/pop/drop, fetch/pull (incl. --ff-only)/push, checkout/merge/cherry-pick/revert, delete branch, restore a file from a commit, stash selected files, reflog, copy SHA |
| Calendar | done | Google Calendar, Tasks and Keep in a WebView2 child window, created when the tab opens and freed 3 minutes after you leave it. It has its own profile, so you sign in to Google once. The header shows today's Vietnamese lunar date (computed locally, UTC+7) with a solar / lunar popup: a click on a day shows its almanac, plus holidays, a converter and saved lunar dates that can be edited; the Calendar page has a view switcher, a new-event button and D / W / M / A, T, N / C, R / F5 keys while egui has the keyboard |
| Database | done (core) | Strata engine in-process, with the same connection profiles as the Strata app: connections (add/edit/test/delete; delete asks first), database and object tree with search (Ctrl+P, Esc clears; opens the nodes that hold a match), copy name, script SELECT / INSERT / CREATE into a new query tab (never run), table data (WHERE filter, sort, pages of 100, 200, 500 or 1000 rows), structure, DDL, SQL query tabs (Ctrl+Enter runs the selection), result grids (Ctrl+C copies as TSV, Ctrl+Shift+C with the column names, Ctrl+F focuses the filter), loading cards with Cancel for data, structure, DDL, read-only queries, EXPLAIN, ER and schema compare; SQL colours in the editor and DDL, cells edited in the grid (Tab goes on, paste from a spreadsheet, NULL or empty for a selection), F4 opens the row a foreign key points to |
| Elasticsearch | done (core) | Inside Database: cluster overview (health banner, shard allocation bar, unassigned shards with their reason and a read-only allocation explain on click, node grid with roles, heap, CPU and disk), nodes, indices, document search (table or JSON, column picker, export the page as CSV or JSON), REST console (snippet menu, more endpoints such as `_count`, `_bulk`, `_cat/*`, `_mget`; `_bulk` with deletes asks first; history per connection with times and a filter), a histogram to zoom by dragging, Manage (aliases, templates, ILM, snapshots, data streams); an edit the cluster refuses opens again with what was typed |
| API | done (core) | Reads the Relay workspace (collections, environments, globals) with DevSuite's built-in session, sends requests from Rust (reqwest), saves back to Relay on Ctrl+S. Supports {{variables}} including $guid/$timestamp/$isoTimestamp/$randomInt, :path variables, params synced with the URL, headers, raw / JSON / urlencoded / form-data (text and files) / binary / GraphQL bodies, auth inherit / bearer / basic / API key / OAuth 2.0 (client credentials, password), no-code tests and variables captured from a response, a collection runner, WebSocket and SSE sessions, cookies, history, timing and response diff, code snippets, import (Postman, OpenAPI / Swagger, Insomnia, Hoppscotch, HAR, `.http`, `.env`, cURL) and Postman v2.1 export; new, renamed, duplicated and deleted collections and folders; open tabs come back after a restart |
| Mermaid | done | Drawn in pure Rust: mermaid-rs-renderer turns the text into SVG, resvg turns it into pixels. Line numbers and syntax colors, 23 templates, an Insert menu, outline, history, config, errors with their line and column and a one-click repair for an unclosed bracket, open/save `.mmd`, copy/export SVG and PNG, pan, Ctrl+wheel zoom, fit, 1:1, sharp re-render after zooming, colors that follow the preset |
| Code | done (core) | Explorer (new file/folder, rename F2, delete, copy path, open in Terminal/Git/Arke), tabs (preview tab, dirty dot, middle-click close, close others/all), editor with line numbers, syntax colors, current line, git change bars, Tab/Shift+Tab indent, auto-indent on Enter, Ctrl+/ comment, word wrap (Alt+Z), font size; find/replace in the file (Ctrl+F/H, case/word/regex), go to line (Ctrl+G), search and replace in the folder (Ctrl+Shift+F/H; replace all first shows a preview per file with checkboxes), two editor groups (`Ctrl+\`, drag a tab between groups, Ctrl+Alt+arrows move it), go to symbol (Ctrl+Shift+O: Rust, JS/TS, Python, Go, C#, Java/Kotlin, Markdown headings), side-by-side changes against git HEAD that follow unsaved edits, quick open (Ctrl+P), command palette (Ctrl+Shift+P), Source Control (changes, diff tab, commit all, init), terminal panel (Ctrl+`), status bar (branch, position, indent, encoding, CRLF/LF, language), auto save (off / after delay / on focus change), encodings kept on save, files changed on disk reloaded, session and unsaved drafts restored, outline, sticky scroll, minimap, Zen mode, multiple cursors, git status colours in the Explorer; under 520 px the sidebar opens over the editor |
| Terminal | done (core) | Shells in ConPTY (portable-pty) parsed by vt100 and drawn by egui: PowerShell 7, Windows PowerShell, cmd, Git Bash, WSL; tabs with the shell's title, default shell, 256 colors and true color, wide characters, scrollback (5000 lines, or 1000 to 20000; wheel or Shift+PageUp/Down), select with the mouse (double-click selects a word), Ctrl+C copies a selection or interrupts, Ctrl+V / right-click paste, bracketed paste, font size (Ctrl+= / Ctrl+- / Ctrl+0 resets), rename a tab (double-click it or use its menu), right-click menu in a pane (copy, paste, select all, copy the last command's output, find, clear, split), an empty state with open buttons after the last tab closes, clear, restart after exit, "Open terminal here" from OneDrive, quick launch of the AI agent CLIs found on this PC, mouse reporting for full-screen apps (Shift selects text instead), saved commands, own shell profiles, a scrollbar with ticks for failed commands and matches, a movable split, own colors (dark by default on any app theme; presets, follow the app, or custom background and text) |
| Toolbox | done | 24 utility pages behind one searchable list, see [Toolbox](#toolbox) below |
| Gõ Việt | done | Vietnamese input method for every app: Telex and VNI, modern or classic tone place, spell check that keeps English words, undo by typing a mark twice, Ctrl+Shift or Alt+Z to switch, V/E tray icon with a menu, excluded apps, on/off remembered per app, abbreviations, try box, text converter (Telex / VNI keys to marks, Unicode ⇄ VIQR), engine simulator, Telex / VNI / VIQR key card, abbreviations that can follow capitals (Vn → Việt Nam, VN → VIỆT NAM), a list of words that always stay as typed, đ in consonant abbreviations (sđt, HĐND) |

Every tool now has a native tab. The lists below are what the other apps still do better.

## Not ported yet

This list compares the native tools with the WebView app (`web/public/js/views`), Strata and Relay.
Until these exist natively, use those apps for them.

### Code (compared with the WebView app's editor)

- IntelliSense (no language server), error markers, format document (the Toolbox page
  *Định dạng mã* formats pasted text or a file), bracket pair colours, code folding.
- More than two editor groups. The Source Control diff tab is a unified diff; the view of the file
  against HEAD is side by side.
- Files over 2 MB have no syntax colours, and files over 1 MB no outline.

Multiple cursors: Ctrl+D selects the word and then its next match, Alt+click adds a cursor,
Ctrl+Alt+Up/Down adds one on the line above / below, Esc goes back to one.

### Terminal

Nothing is missing. Notes on how it works:

Split panes (split button or Alt+Shift+D) sit side by side or stacked. The shell menu lists saved SSH
connections together with the hosts in `~/.ssh/config` (read only). No password is stored; ssh asks
for it in the terminal.

Command blocks come from shell integration (OSC 133 marks). PowerShell starts with a small hook
(`-EncodedCommand`, run after the user's profile) that wraps `prompt` and `PSConsoleHostReadLine`;
Command Prompt gets the marks through `PROMPT`. Git Bash, and bash in WSL, start with
`--rcfile` pointing at `bash-integration.sh` in the data folder. That file loads the usual login files, then sets `PROMPT_COMMAND` and `PS0`. Each command gets a coloured bar (running, ok,
failed) and a rule above it. Hovering a block shows its exit code and time with Copy command, Copy
output and Run again. Failed commands keep a red "✗ code" tag. Ctrl+Shift+Up / Down jumps between
commands. The history button lists the tab's commands. A tab whose command finished while it was in
the background gets a green or red dot, and a command that ran 10 s or more shows a toast when it
finishes out of view. New tabs, splits, agents and restored tabs open in the folder reported by DevSuite's own hooks (`OSC 133;P;<nonce>;Cwd=<path>`, with a per-session nonce), so program output cannot choose it. OSC 9;9 and OSC 7 are still read, but only for display (tab tooltip, link resolution, the save-output dialog's folder).
A WSL distro whose login shell is not bash starts without the hook.

Links are underlined under the pointer: Ctrl+click opens a URL in the browser, or a file path
(relative to the shell folder, with `:line:col` or without) in Code at that line.

Search in the output is native: Ctrl+Shift+F opens a find bar over the scrollback and the screen
(Enter / Shift+Enter for next / previous, match case), and matches are highlighted.

### Gõ Việt

`vnengine.rs` is the typing engine. It has no Windows code and has tests. Each word is rebuilt
from all its keys, then only the difference is sent: delete the changed end, type the new end. With
this, undoing a mark, editing with Backspace and restoring an English word all work the same way.
`vietkey.rs` runs a low-level keyboard hook and a mouse hook on its own thread. A key that changes
the word is swallowed and the change is typed with SendInput (Unicode). Our own input is tagged so
the hook skips it. A mouse click or a new window in front starts a new word. The same thread owns
the tray icon, a V or E drawn with resvg: click to switch, right-click for the menu. It starts with
DevSuite unless another Vietnamese input method is running; the tab then
says so. Settings live in `native-vietkey.json`. The sidebar shows a V/E badge while it runs.

### Git

- Restore a file to a commit's version, edit a remote's URL (add and remove exist).
- Comments in a code review, side-by-side text diffs.
- Reordering commits that are already pushed or that include a merge: use `git rebase` in Terminal.

Native extras: drag a commit in the graph onto another to cherry-pick it, rebase onto it or merge
its branch (each asks first), and resolve conflicts in the 3-way merge editor ("Gộp…" on a
conflicted file, or the button on the merge banner); saving it runs `git add`.

### Linux

- Enable, disable or reload a service: use Run command.

### OneDrive

- Nothing is missing. The native tab also renames (F2), creates folders and previews Markdown and
  images in Code.

### Arke

- Download, update or choose a different `arke.exe`. The native app reports when Arke is
  missing and points to the WebView app.

### Database (compared with the Strata app)

- Redis key editor, MongoDB document editor.

Import (CSV, TSV, JSON, Excel), ER diagrams, EXPLAIN and table / column suggestions while typing
are native, and Elasticsearch connections open the cluster view in `elastic.rs`.

The native tab edits cells, inserts, duplicates and deletes rows (with an SQL preview before
saving), exports tables and results, and keeps a query history (History button; the last 300
queries in `%APPDATA%\DevSuite\native-db-history.json`).

### API (compared with the Relay app)

- Pre-request and test scripts (the native tests are no-code assertions), mock servers.
- Digest auth, client certificates.
- Team workspace, users and roles.

cURL works natively: paste a `curl` command into the URL box (or use the import button) to fill
the method, URL, headers, body and basic auth; the copy button puts the request on the clipboard
as a `curl` command.

### Mermaid

- Nothing is missing from the WebView version. The renderer is a Rust reimplementation, so a few
  diagrams can look slightly different from mermaid.js.

Native extras: hover a shape to outline it and click it to select its line in the editor; the AI
button writes or changes a diagram from a description through the Claude CLI signed in on the PC
(or `ANTHROPIC_API_KEY`), and a render error offers "Sửa bằng AI". The quadrant chart is recolored
on dark pages so its labels stay readable.

## Toolbox

Toolbox [*Tiện ích*] is a tool of its own in the sidebar. A list on the left holds the pages in
five groups; each page's state is made the first time it is shown and kept while the app runs.

- The search box at the top of the list matches the name and description in Vietnamese or
  English, with or without Vietnamese marks, and hidden search words ("password", "decode"…). Up / Down move through the matches, Enter opens the
  first one, Esc clears.
- Rows show the name only, with the description as a tooltip; search results show the description.
- The menu button in the header folds the list to icons only. It also folds on its own when the
  window is narrower than about 760 px.
- Ctrl+PageUp / Ctrl+PageDown go to the previous / next page (among those the search shows).
- The last page and the folded state are kept in `native-toolbox.json`. Pages with settings or
  data keep them in `native-tb-<name>.json` in the app data folder. Nothing is written in a
  screenshot run (`DEVSUITE_NATIVE_SHOT`), and `DEVSUITE_TOOLBOX_PAGE=<id>` opens a page.

| Group | Page (file) | What it does |
| --- | --- | --- |
| Lập trình | JSON (`tb_json`) | Validates as you type (line and column), Format (Shift+Alt+F), Minify (Shift+Alt+M), sort keys, escape, tree with path copy, JSONPath-style query, JSON ⇄ CSV, TypeScript and Rust (serde) types; keeps key order and numbers as written; compare with a second document by path, repair broken JSON, Go structs and JSON Schema, JavaScript / Python path copy; CSV from any array in the document, suggested query keys (Tab), up to 20 undo steps |
| | Máy tính lập trình (`tb_calc`) | Expressions with overflow reported, DEC / HEX / BIN / OCT for a word size, clickable 64-bit grid, history, size / duration / base converters; variables (`x = 5`), gcd / lcm / exp / hypot, postfix `n!`, fact / ncr / npr, cbrt / log2 / trunc / sign, asin / acos / atan / atan2, deg / rad, popcnt, rol / ror (and RoL / RoR on the bit grid), function list, IEEE-754 tab (f32 / f64 bits, exact value, neighbours, ULP); Alt+1 … 6 switch tabs; per cent as on a pocket calculator (`200 + 10%` is 220) |
| | Định dạng mã (`tb_format`) | SQL (MySQL, PostgreSQL, SQL Server), XML / HTML and CSS pretty-print or minify, YAML ⇄ JSON, query string ⇄ JSON; errors with line and column; Ctrl+Shift+C copies the result; DELIMITER, GO, psql commands and COPY data kept in SQL; YAML anchors and merges |
| | Dữ liệu mẫu (`tb_fake`) | Fake data from typed columns as JSON, NDJSON, CSV, SQL INSERT (MySQL, PostgreSQL, SQLite) or a Markdown table; seeded, so the same seed gives the same data; Ctrl+Enter generates; columns guessed from CREATE TABLE, JSON or a CSV header |
| | Mã hoá & Hash (`tb_encode`) | Base64, URL, HTML entities, Unicode escapes, Hex; Base32 / Base58 / Ascii85; gzip / zlib / deflate of decoded bytes; reads a JWT (never sent anywhere) and builds / signs one with HS256 / HS384 / HS512; MD5 / SHA-1 / SHA-256 / SHA-384 / SHA-512 / CRC-32 of text or a file, an SRI (`sha384-…`) value, and a compare box that accepts hex or SRI; HMAC with MD5 / SHA-1 / SHA-256 / SHA-384 / SHA-512 and MAC compare; HS256 / HS384 / HS512 JWT signature check with a secret kept in memory; Base64 image preview; URL parts and query table; Ctrl+O, Ctrl+Shift+C; decoded bytes as text or hex; the compare box also takes webhook signatures (`sha256=…`, `t=…,v1=…`) and a SHA256SUMS file |
| | Đổi đơn vị (`tb_units`) | 15 categories (data size and rate, time, length, mass, temperature, CSS, power, …); a quick box reads text such as "5 GiB in MB" or "5 GB at 100 Mbps" |
| | Thời gian & Tạo mã (`tb_time`) | Timestamps (s / ms / µs / ns, ISO 8601, RFC 2822, local / UTC, relative), time differences, cron in words with the next 5 / 10 / 20 / 50 runs, UUID v4 / v7, passwords with entropy, random strings and numbers; world clock with DST rules; relative and written-out inputs ("3 days ago", "hôm qua", "+2h", nginx log time); ISO week; working days without Vietnamese public holidays (lunar Tết, Hùng Kings' Day); pasted crontab lines, decimal durations, working days with or without the last day |
| Văn bản | Xử lý văn bản (`tb_text`) | Case conversion, Vietnamese tools (remove marks, slug, NFC / NFD, TCVN3 and VNI to Unicode), line tools, counts, find and replace, lorem ipsum in Latin or Vietnamese; wrap at N columns, unique lines with duplicate counts, keep / drop matching lines, word stats; Ctrl+Shift+C copies, Ctrl+Shift+S uses the result as input; a sample for each tool |
| | Ký tự Unicode (`tb_unicode`) | Every character with its code point, UTF-8 / UTF-16, category and name; finds and cleans invisible characters; NFC / NFD; lookup by code with escapes for many languages; recent characters |
| | Kiểm tra Regex (`tb_regex`) | Live matches and groups, Replace and Split modes, a token-by-token explanation, cheat sheet and common patterns; line-by-line tab (contains / whole line, copy matching or non-matching lines), find-all code for JavaScript / Python / Go / Java / C# / PHP, saved patterns in `native-tb-regex.json`; F3 / Shift+F3 next / previous match, Alt+I / M / S / X / U toggle flags; a Stop link for a slow search, a hint when another flag would match, undo after loading a pattern |
| | So sánh văn bản (`tb_diff`) | Two texts or files side by side or unified, word or character highlights, ignore whitespace / case / blank lines, minimap, copy or save a patch, or the patch of one change only; reload files from disk (F5); F7 / Shift+F7 or Alt+↓ / Alt+↑ next / previous change, Ctrl+Shift+C copy patch, Ctrl+S save patch; find (Ctrl+F) and undo of several copied changes |
| | Markdown (`tb_markdown`) | Editor with Markdown colours and a format bar (Ctrl+B / I / E / K, Ctrl+Shift+X / 8 / L), live preview through `preview::markdown` with synced scroll and a draggable split, contents panel that moves both panes, word / character / line counts and reading time; open / save `.md` (Ctrl+O, Ctrl+S, Ctrl+Shift+S) and export HTML on worker threads, copy HTML (Ctrl+Shift+C); draft kept in `native-tb-markdown.json`; Insert menu (images, callouts, code block, footnote), pasted screenshots saved in `images/` next to the document, Obsidian callouts and `==highlight==` |
| | Bảng CSV (`tb_table`) | Open, edit and filter CSV / TSV, convert to JSON, SQL, Markdown or HTML; save back to the file on a worker thread with an atomic write, keeping delimiter, line endings and BOM (Ctrl+S, Ctrl+Shift+S); block selection with copy / cut / clear and sum / average; undo and redo (Ctrl+Y); find and replace in the shown rows (Ctrl+H); go to row (Ctrl+G), column statistics; asks before saving over a file changed on disk |
| Hệ thống | Giám sát hệ thống (`tb_sysmon`) | CPU and memory with sparklines, disks, process list (Ctrl+F filters), listening ports with their process, End process after a confirmation (refuses critical processes and DevSuite); per-core CPU bars, network and disk throughput sparklines, process tree (← / → fold), sort / view / tab kept in `native-sysmon.json` |
| | Xem file log (`tb_logview`) | Read-only viewer for logs of any size (UTF-8 or UTF-16), follows growth like `tail -f`, text or regex filter with level toggles; Ctrl+O open, Ctrl+F filter, Ctrl+G go to line, F3 / Shift+F3 next / previous match; several files as tabs (Ctrl+W, Ctrl+Tab), bookmarks per file (Ctrl+F2, F2 / Shift+F2), saved highlight rules (regex → colour), export the shown lines (Ctrl+Shift+S); select text inside a line, levels from the HTTP status of access logs, time field of JSON lines |
| | Biến môi trường (`tb_env`) | Variables with where they come from (user, machine, process), secrets masked, PATH checks (missing, repeated, shadowed), "which", installed tools with their versions; copy variables as PowerShell / cmd / bash; user PATH editor on a draft (reorder with Alt+↑ / ↓, add, drop repeated and missing folders) that writes HKCU only after a reviewed diff and a confirmation, backs up the old value first, and never writes in screenshot runs or tests; Ctrl+F search, F5 refresh; import and export `.env` files |
| | Mạng (`tb_net`) | IPv4 / IPv6 subnet calculator, DNS lookup, TCP port check (only when asked, at most 1024 ports), this PC's adapters; merge networks into the fewest CIDR blocks, URL inspector, HTTP status codes |
| Thiết kế | Màu sắc (`tb_color`) | Picker, hex / rgb() / hsl() / hsv() / oklch() / CSS names, WCAG contrast with the nearest passing colour, palettes, saved swatches, screen eyedropper; 50–950 scale; export (scale, harmony, swatches or a saved palette) as CSS / SCSS / Tailwind / JSON; named palettes; palettes can be renamed and edited |
| | Ảnh (`tb_image`) | Open, paste or drop an image; zoom, pan, pick colours; resize, crop, rotate, flip; save as PNG, JPEG, WebP, BMP, GIF or ICO; data URI; SVG to PNG; Ctrl+O, Ctrl+S, Ctrl+Z; Info tab with EXIF (camera, exposure, GPS, ICC profile); expected size on export; Batch tab converting many files on a worker thread with progress and Stop, never overwriting (`name-2.ext`); crop by its edges (Enter cuts, Esc drops it) |
| | Mã QR (`tb_qr`) | QR codes for text, links, Wi-Fi, contacts, e-mail and phone, made by our own encoder; nothing is sent anywhere; scans a picked, dropped or pasted picture (Ctrl+O, Ctrl+V); batch preset saves one code per line to a folder as PNG or SVG; logo in the middle (level H); every code is read back in the background and shows a badge; calendar events; batch names from a CSV file; open a scanned link |
| Ghi chép | Hẹn giờ (`tb_timer`) | Stopwatch with laps (Space start / stop, L lap, R reset), labelled countdowns, Pomodoro; timers keep running and ring with a toast while another tool is in front; lap mean, fastest and slowest |
| | Tra cứu nhanh (`tb_cheat`) | Built-in sheets (Git, Docker, shell, PowerShell, SQL, regex, HTTP, Vim, Markdown, cron, kubectl, SSH); search without marks (Ctrl+F), click to copy, Ctrl+D stars an entry; Shift+Enter fills the `<blanks>` before copying; own entries |
| | Ghi chú (`tb_notes`) | Markdown notes (pinned first, search, tickable checkboxes) and a todo list with due dates, priorities and filters; deleted items go to a trash first; tags (`#tag` search), export a note to `.md`; Ctrl+N new note, Ctrl+E edit / view, Ctrl+Shift+P pin, Ctrl+Shift+S export; tables in the rendered view; an emptied note goes to the trash |
| | Đoạn mã (`tb_snippets`) | Snippet library with language and tag filters, `${name}` / `${name:default}` placeholders filled before copying, numbered `${1:text}` tab stops, nested folders, language colour dots, JSON import / export; Ctrl+N new, Ctrl+Enter copy |

## Security and backup

- Lock: Settings > Bảo mật locks DevSuite when it starts and / or after 5–60 idle minutes;
  Ctrl+Alt+L locks now. Unlocking asks Windows Hello (face, fingerprint or PIN). The options are
  off when Windows Hello is not set up.
- Passwords: the Database tool's key (`secret.key` of Strata) moves into Windows Credential
  Manager (`Strata/secret.key`) the first time it is read, and the file then only says so. Linux
  host passwords stay DPAPI-encrypted.
- Backup: Settings > Sao lưu copies the tool settings, Linux hosts and DB connections (without
  passwords) to `OneDrive\DevSuite Backup\<computer>\<date>`, by hand or once a day on exit; the
  newest 20 per computer are kept. The restore dialog lists what differs, part by part; each part can
  be left out, and a damaged one always is. Restore applies on the next start (DevSuite restarts),
  keeps the replaced files in `%APPDATA%\DevSuite\before-restore`, and only adds DB connections
  and Linux hosts this PC does not have. The last restore can be undone for 7 days. Terminal profile variables that look secret are written to the backup as
  `# NAME=<not backed up>`; a restore takes them from this PC's current file when it has them.
  Files over 64 MB are left out, so every backup can be restored. The relaunch after a restore
  happens only after the app has closed.
- Error text from backend calls is scrubbed of passwords in connection URLs, `password=` /
  `secret` / `*_token` values and `Bearer` / `Basic` credentials. The API history file masks
  secrets before it is written.

## Testing without a visible window

A screenshot run lets the app be checked without taking over the screen. It starts with
`DEVSUITE_NATIVE_SHOT=<file.bmp>`: the window opens off-screen, takes no input or focus, saves one
picture and quits (after 60 s at the latest). It skips the lock, opens no popouts and saves no settings.

It still **reads** the settings and data of the person running it. Set `DEVSUITE_NATIVE_DATA_DIR`
and `DEVSUITE_NATIVE_STRATA_DIR` to empty folders (or made-up data) so nothing private ends up in a
picture, and use the `_DEMO` switches for the pages that show this PC.

```powershell
$env:DEVSUITE_NATIVE_SHOT = "C:\shots\json.bmp"
$env:DEVSUITE_NATIVE_DATA_DIR = "C:\shots\data"
$env:DEVSUITE_NATIVE_STRATA_DIR = "C:\shots\strata"
$env:DEVSUITE_NATIVE_TOOL = "Toolbox"
$env:DEVSUITE_TOOLBOX_PAGE = "json"
$env:DEVSUITE_NATIVE_JSON = "sample"
devsuite-native.exe
```

Theme and language come from `native.json` in the data folder (`"preset"`, `"lang": "en"`). Most
Toolbox switches work only in a screenshot run; many of the others also act in a normal one, so do
not leave them set. In the tables, `=1` means any value.

### The run and the shell

| Switch | Effect |
| --- | --- |
| `DEVSUITE_NATIVE_SHOT=<file.bmp>` | Makes this a screenshot run |
| `DEVSUITE_NATIVE_SHOT_DELAY=<s>` | Seconds before the picture is taken (default 5, at most 30) |
| `DEVSUITE_NATIVE_SHOT_SIZE=<w>x<h>` | Window size (default 1400x900, at least 900x560) |
| `DEVSUITE_NATIVE_DATA_DIR=<folder>` | Settings and data folder instead of `%APPDATA%\DevSuite` |
| `DEVSUITE_NATIVE_STRATA_DIR=<folder>` | A separate Database connection store |
| `DEVSUITE_NATIVE_BACKUP_DIR=<folder>` | Backs up there instead of OneDrive |
| `DEVSUITE_NATIVE_TOOL=<tool>` | Opens that tool: Database, API, Code, Git, Terminal, Calendar, Mermaid, Linux, OneDrive, Arke, Vietkey (Gõ Việt), Toolbox |
| `DEVSUITE_NATIVE_SPLIT=<tool>` | That tool on the right, in split view |
| `DEVSUITE_NATIVE_SIDEBAR=compact\|normal\|wide` | Sidebar width |
| `DEVSUITE_NATIVE_PANEL=shortcuts\|notes\|settings\|settings-<tab id>\|settings-color` | Opens that panel; tab ids: look, display, sidebar, security, backup. With `BACKUP_DIR` also `backup`, `backup-restore`, `backup-delete`, `backup-undo` |
| `DEVSUITE_NATIVE_NOTES=1` | Fills the notification centre with samples |
| `DEVSUITE_NATIVE_PALETTE=1` or `=<query>` | Opens the command palette, with that query |
| `DEVSUITE_NATIVE_THEME_EDITOR=1\|rename\|delete\|taken` | Opens the theme editor; the last three on that state of the first saved theme |
| `DEVSUITE_NATIVE_LOCK=1\|nohello\|busy\|error` | The lock screen in that state, without asking Windows Hello |

### Tools

| Switch | Effect |
| --- | --- |
| `DEVSUITE_NATIVE_DB_OPEN=<db>/<table>[;<sql>]` | Opens that table (and runs the query) on the first connection |
| `DEVSUITE_NATIVE_DB_VIEW=form\|compare\|tree\|structure\|ddl` | Connection form, schema compare, tree; the last two with `DB_OPEN` |
| `DEVSUITE_NATIVE_DB_FILTER=<column>` | Opens the filter and sort builders |
| `DEVSUITE_NATIVE_DB_EDIT=mark\|preview\|save\|export=<format>` | Makes sample edits in the open table. **`save` writes them to the database**: throwaway databases only |
| `DEVSUITE_NATIVE_DB_SEL=cells\|form\|view` | Selects a few cells of the result grid, alone or with the row details or the value viewer |
| `DEVSUITE_NATIVE_DB_FK=1` | Follows the first foreign key of the first row of the open table |
| `DEVSUITE_NATIVE_DB_ER=<db>`, `DEVSUITE_NATIVE_DB_ER_FILTER=<text>` | ER diagram, filtered |
| `DEVSUITE_NATIVE_DB_EXPLAIN=<db>;<sql>` | The plan of that query |
| `DEVSUITE_NATIVE_DB_ENV=dev\|staging\|prod` | Shows connections with that environment; a production one keeps its mark |
| `DEVSUITE_NATIVE_EXPORT_TO=<folder>` | Exports go there without a save dialog |
| `DEVSUITE_NATIVE_ES=<view>` | Cluster view of the first Elasticsearch connection: nodes, indices, search, rest, manage, templates, ilm, snapshots, aliases, streams, doc, json, builder, zoom, run, selected, create, mapping, settings, compare, delete, editor |
| `DEVSUITE_NATIVE_API_SEND=<url>` | Opens a new GET request for that URL and sends it |
| `DEVSUITE_NATIVE_API_VIEW=<view>` | With `API_SEND`: tests, runner, code, console, timing, diff, history, auth, headers, body, vars, settings, cookies, jar, env. Alone: import |
| `DEVSUITE_NATIVE_API_IMPORT=<file>` | Imports a file in memory (never saved) |
| `DEVSUITE_NATIVE_API_LIVE=ws\|sse` | A live session against a local demo server |
| `DEVSUITE_NATIVE_API_OPEN=<request id>` | Opens **and sends** a saved request |
| `DEVSUITE_NATIVE_CODE_OPEN=<folder or file>` | Opens it and does not save the Code session |
| `DEVSUITE_NATIVE_CODE_DEMO=<list>` | With `CODE_OPEN`: search=<q>, filter=<file filter>, replace=<text>, find=<q>, multi=<word>, open=<file>, create=<name>, rename, delete, close, scm, quick, palette, term, outline, side, diff, wrap, minimap, changes, split, zen, preview, preview-side |
| `DEVSUITE_NATIVE_GIT_REPO=<path>` | Opens a repository without saving the list |
| `DEVSUITE_NATIVE_GIT_DEMO=<state>` | blame=<path>, history=<path>, file=<path>, merge=<path>, commit=<full sha>, review=<base>..<head>, compare=<a>..<b>, drop=<a>..<b>, refs=<filter>, branch, reset, open, tabs |
| `DEVSUITE_NATIVE_GIT_MERGE=picked\|result` | The merge editor with every conflict taken from ours, or on the result tab |
| `DEVSUITE_NATIVE_TERM_PROFILE=<id>` | Shell of the first tab (pwsh, powershell, cmd, gitbash, wsl) |
| `DEVSUITE_NATIVE_TERM_RUN=<command>` | **Runs** that command in the first tab |
| `DEVSUITE_NATIVE_TERM_FIND=<text>` | Opens the find bar on that text |
| `DEVSUITE_NATIVE_TERM_COLORS=<preset>` | That colour preset, with the colour menu open |
| `DEVSUITE_NATIVE_TERM_DIALOG=paste\|close\|profile\|snippet` | That dialog |
| `DEVSUITE_NATIVE_TERM_SPLIT`, `_SSHFORM`, `_SNIPPETS`, `_PROFILES`, `_HOVER` (`=1`) | Split view, SSH form, saved commands, profile editor, the last command block drawn as hovered |
| `DEVSUITE_NATIVE_CALENDAR=<list>` | page, signin, busy, lunar, months, conv, edit, year, day:YYYY-MM-DD, keys, error, loading, slow |
| `DEVSUITE_NATIVE_MERMAID=<template>` | Starts on that template (Flowchart, Sequence, ER, Gantt, …) |
| `DEVSUITE_NATIVE_MERMAID_THEME=<theme>`, `DEVSUITE_NATIVE_MERMAID_SIDE=config\|history\|outline` | Diagram theme; side tab |
| `DEVSUITE_NATIVE_MERMAID_AI=<text>` | Opens the AI dialog with that text (sends nothing) |
| `DEVSUITE_NATIVE_LINUX_DEMO=<state>` | Made-up servers, nothing connects: overview, processes, services, network, docker, logs, logs-error, command, command-stopped, confirm, confirm-run, snippet, form, form-key, add, delete, error, auth |
| `DEVSUITE_NATIVE_ONEDRIVE_DEMO=<state>` | Made-up folders, nothing is read from this PC: list, grid, details, search, empty, rename, delete, large, dupes, … (`open_demo` in `onedrive.rs`) |
| `DEVSUITE_NATIVE_VIETKEY_SHOW=<any of import, texts, long, replace>`, `DEVSUITE_NATIVE_VIETKEY_SCROLL=<points>` | Gõ Việt's dialogs and lower cards |

### Toolbox pages

`DEVSUITE_TOOLBOX_PAGE` takes a page id: json, calc, format, fake, encode, units, time, text, unicode,
regex, diff, markdown, table-csv, sysmon, logs, env, net, color, image, qr, timer, cheat, notes, snippets.

| Switch | Effect |
| --- | --- |
| `DEVSUITE_TOOLBOX_PAGE=<id>`, `DEVSUITE_TOOLBOX_FIND=<query>` | Opens that page; searches the page list |
| `DEVSUITE_NATIVE_JSON=sample\|full\|bad\|menu\|find\|next\|file:<path>` | JSON |
| `DEVSUITE_NATIVE_FORMAT_DEMO=sample\|diff\|error\|menu\|keys`, `DEVSUITE_NATIVE_FORMAT_FILE=<path>` | Formatter |
| `DEVSUITE_NATIVE_FAKE_VIEW=table\|text\|paste\|sets` | Fake data |
| `DEVSUITE_NATIVE_ENC_INPUT`, `_ENC_KEY`, `_ENC_EXPECTED` (`=<text>`) | Encode & Hash: input, HMAC / JWT key, value to compare. Made-up keys only |
| `DEVSUITE_NATIVE_TIME_INPUT`, `_TIME_A`, `_TIME_B` (`=<text>`), `_TIME_DIFF=add\|format` | Time |
| `DEVSUITE_NATIVE_TEXT_DEMO=1` | Text, with the tool's sample |
| `DEVSUITE_NATIVE_UNICODE_DEMO=<code>`, `=name:<name>[\|<code>]` or `=cmp:<a>\|<b>` | Unicode, with the sample text and that lookup, or text a compared with b |
| `DEVSUITE_NATIVE_REGEX=<list>` | replace, list, split, lines, tests, explain, tree, error, nomatch, hint, text, long, slow, library, saved, recent, cheat |
| `DEVSUITE_NATIVE_DIFF=<left>\|<right>[\|input\|side\|unified[\|options\|more\|pick\|find=<text>]]` | Text compare on two files: the view, then what is open |
| `DEVSUITE_NATIVE_MD_FIND=<query>`, `DEVSUITE_NATIVE_MD_OPEN=<menu>` | Markdown: find bar; recent, tools, export, toc, heading, insert or confirm |
| `DEVSUITE_TABLE_SHOT=<state>` | CSV table: grid, block, filter, nomatch, replace, edit, source, stats, csv, json, md, sql, html, goto, overwrite, delcol, big |
| `DEVSUITE_NATIVE_LOGVIEW_OPEN=<file>[\|<file>…]`, `DEVSUITE_NATIVE_LOGVIEW_SET=<state>` | Log viewer: files, then parts split by `&&` (`q=…`, `ex=…`, `from=…`, `to=…`, `levels=EW`, `sel=5-9`, `json=5`, `part=<line>:<from>-<to>`, regex, follow, rules) |
| `DEVSUITE_NATIVE_SYSMON_DEMO`, `_ENV_DEMO`, `_NET_DEMO` (`=<state>`) | System monitor, environment variables, network with made-up data; nothing is read from this PC. States: `open_demo` in each file |
| `DEVSUITE_NATIVE_COLOR_SCROLL=<points>` | Colours, scrolled down |
| `DEVSUITE_NATIVE_IMAGE_OPEN=<file>`, `_IMAGE_TAB=<1-6>`, `_IMAGE_CROP=<x>,<y>,<w>,<h>` | Image |
| `DEVSUITE_NATIVE_QR_TAB=<form>`, `_QR_TEXT=<text>`, `_QR_SCAN=<picture>` | QR code: Text, Wifi, Contact, Email, Phone, Event or Batch |
| `DEVSUITE_NATIVE_CHEAT_QUERY=<text>`, `DEVSUITE_NATIVE_CHEAT_OPEN=new\|edit\|delete\|fill:<entry>\|only:<sheet>` | Cheat sheets; `CHEAT_OPEN` needs `DATA_DIR` |
| `DEVSUITE_NATIVE_NOTES_VIEW=todo\|trash\|read\|purge` | Notes |
| `DEVSUITE_NATIVE_SNIPPET_OPEN`, `_FILL`, `_FILTERS` (`=1`) | Snippets: editor in a narrow window, fill form, every filter |

### Relay

These two work in both apps, in any run:

| Variable | Effect |
| --- | --- |
| `DEVSUITE_RELAY_EXE=<path>` | The `relay-server.exe` to start instead of the one next to DevSuite |
| `DEVSUITE_RELAY_DATA=<folder>` | An existing Relay data folder, to reuse its accounts and collections |

## Build

```powershell
cargo build --release -p devsuite-native
```

The release build needs about 3 GB of free space in the target folder. The Calendar tab needs the
WebView2 runtime, which ships with Windows 11. `WebView2Loader.dll` must be next to the exe,
and `relay-server.exe` too for the API tab, just like for the WebView app.

`scripts\build.ps1` builds this app together with the others; `-Package` and `-Installer` pack it with
both files. The installer gives it its own Start menu shortcut, *DevSuite Native*.
