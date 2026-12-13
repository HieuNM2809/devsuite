# Changelog

[Tiếng Việt](CHANGELOG.vi.md)

## Unreleased (after 0.2.0)

Built as `dist\DevSuite-0.2.0-setup.exe`. The version number has not been raised yet.

### Native app: tools in their own window
- Any tool except Calendar and Arke can move into its own window: right-click it in the sidebar (**Open in its own window**), use the command palette, or press **Ctrl+Alt+P**. Ctrl+Alt+P in that window, its back button, or closing it brings the tool back.
- The main window shows where the tool went, with **Go to that window** and **Back to the main window**. A popped-out tool is never one half of the split view.
- Each own window has an **Always on top** pin. Own windows open again on the next start, at their last place and size.
- Ctrl+Alt+L locks from an own window too. Own windows are hidden while DevSuite is locked and come back after unlocking.
- Arke never docks into an own window, and the keyboard follows Terminal when it moves between windows.

### Native app: Toolbox pages
- New **Markdown** page: editor with a format bar and shortcuts, live preview with synced scroll, contents panel, word and reading-time counts, open / save `.md`, export and copy HTML.
- **JSON:** compare with a second document by path, repair broken JSON (comments, quotes, bare keys, commas, `True` / `None` / `NaN`, unclosed brackets), Go struct and JSON Schema output, JavaScript / Python path copy.
- **Regex:** line-by-line test tab, find-all code for JavaScript, Python, Go, Java, C# and PHP, saved patterns.
- **Programmer calculator:** variables, more functions and a function list, IEEE-754 inspector, Alt+1 … Alt+5 switch tabs.
- **Encoding and hashes:** HS256 / HS384 / HS512 JWT signature check (the secret stays in memory), HMAC with MD5 to SHA-512 and MAC compare, Base64 image preview, URL parts with a query table.
- **Time:** world clock, relative and written-out inputs, ISO week, working days without Vietnamese public holidays, 5 to 50 next cron runs.
- **Text:** wrap at N columns, unique lines with counts, keep or drop matching lines, word stats.
- **Text compare:** copy one change as a patch, reload files (F5), Alt+↑ / Alt+↓, Ctrl+Shift+C, Ctrl+S.
- **Notes:** tags with `#tag` search, export to `.md` (Ctrl+Shift+S), pin with Ctrl+Shift+P. **Snippets:** nested folders, language colour dots, `${1:text}` tab stops.
- **System monitor:** per-core CPU bars, network and disk throughput, process tree.
- **Log viewer:** tabs, bookmarks (Ctrl+F2, F2 / Shift+F2), saved highlight rules, export of the shown lines.
- **Environment variables:** user PATH editor on a draft, written only after a reviewed diff and a confirmation, with a backup first; copy variables as PowerShell, cmd or bash.
- **Colours:** 50–950 scale, export as CSS, SCSS, Tailwind or JSON, named palettes.
- **Images:** EXIF info, expected file size, batch convert with progress (never overwrites).
- **QR codes:** scan from a picture, batch export to a folder, logo in the middle, read-back check.
- Page settings are written to a temporary file and then renamed into place.

### Native app: Gõ Việt
- Engine simulator: type keys and see what the input method makes with the current settings.
- A key card for Telex, VNI and VIQR, and live examples for tone place and spell check.
- Converter: Telex / VNI keys to marked text, Unicode → VIQR and VIQR → Unicode.
- Abbreviations can follow capitals (`Vn` → *Việt Nam*, `VN` → *VIỆT NAM*; off by default), can be searched with Ctrl+F, and rows with a problem are marked. Delete all needs a second click.

### Native app: Calendar
- The header shows today's Vietnamese lunar date. Click it for a month of solar and lunar days; a day opens in Google Calendar.
- Day / week / month / schedule switcher and a **New event** button on the Calendar page. Keys while DevSuite has the keyboard: D, W, M, A (views), T (today), N or C (new event), R or F5 (reload). A popup lists them.

### Native app: API, Code, Database, Elasticsearch, Terminal
- **API:** Rust (reqwest) code snippet and Copy as; Copy as cURL with variables filled in; the filled-in URL under the URL bar; history filter by result and **Send again**; response header filter; Ctrl+T, Ctrl+W, Ctrl+D, Ctrl+L and Ctrl+Tab / Ctrl+PageDown tab keys, with a shortcuts popup.
- **Code:** clickable breadcrumbs with symbols, reopen a closed tab (Ctrl+Shift+T), go to bracket (`Ctrl+Shift+\`), close tabs to the right, close saved tabs.
- **Database:** row detail panel (Ctrl+D), columns sized to their content, SQL snippet menu, shortcuts popup, run time and row count in the query history.
- **Elasticsearch:** query builder (Ctrl+B), saved searches per connection, auto refresh of Overview and Nodes, mapping tree with types and path copy, copy a document's `GET` request.
- **Terminal:** saved commands (Ctrl+Shift+P; pasted at the prompt, never run), send keys to both panes of a split, tab colours, bell marker, save output to a file, shortcuts list.

### Native app: Git, Linux, Mermaid, OneDrive
- **Git:** push, pull with rebase, detached checkout, cherry-pick and revert ask first; the push dialog says where and how many commits; `author:` and `path:` in the history search; ahead / behind on branch hover; keyboard shortcuts with a card (Ctrl+Shift+S asks before stashing); an unreadable repository shows Retry.
- **Linux:** pinned servers, copy `user@host` or the `ssh` command, a confirmation before risky commands (`rm`, `systemctl stop`, `docker rm`, …), a filter for saved commands and history, run time and server under the output, F5 and Ctrl+F, copy a process's command line or PID.
- **Mermaid:** find and replace (Ctrl+F / Ctrl+H), recent files, stacked layout, an error banner that jumps to the line, a filter in the samples menu.
- **OneDrive:** kind filter, sort by type, breadcrumb drop-downs, a selection bar for several items (Recycle Bin asks first), folder summary, safer rename (invalid names are flagged, an extension change asks), **Open with…** and **Copy name**.

### Native app: Toolbox [*Tiện ích*]
- A new tool in the sidebar with 23 utility pages in five groups:
  - **Development:** JSON, programmer calculator, code formatter (SQL, XML/HTML, CSS, YAML ↔ JSON, query ↔ JSON), fake data, encoding and hashes, unit converter, time and generators (timestamps, cron, UUID, passwords).
  - **Text:** text tools (case, Vietnamese marks, lines, find and replace, lorem), Unicode characters, regex tester, text compare, Markdown.
  - **System:** system monitor (CPU, memory, processes, ports), log viewer for files of any size, environment variables and PATH, network (IP/CIDR, DNS, TCP port check, adapters).
  - **Design:** colours with a contrast check, images (resize, crop, convert, ICO, data URI, SVG to PNG), QR codes.
  - **Notes:** timers (stopwatch, countdowns, Pomodoro), cheat sheets, Markdown notes and todos, snippets.
- A search box above the list finds a page by name or description, with or without Vietnamese marks. Enter opens the first match.
- The list folds to icons with the menu button, and on its own in a narrow window.
- Ctrl+PageUp / Ctrl+PageDown go to the previous / next page.
- Each page saves its settings to `native-tb-<name>.json` in the app data folder. Timers keep running, and ring, while another tool is in front.

### Native app: Code
- Split the editor with `Ctrl+\`: two editor groups, drag a tab between them, Ctrl+Alt+arrows move a tab.
- Go to symbol with Ctrl+Shift+O (Rust, JS/TS, Python, Go, C#, Java/Kotlin and Markdown headings).
- Replace in folder shows a preview per file, with checkboxes, before anything is written.
- Compare the open file with HEAD side by side. Unsaved edits show live.

### Native app: Terminal
- Rename a tab by double-clicking it, or from its menu.
- A right-click menu in the pane: copy, paste, select all, copy the last command's output, find, clear, split.
- Ctrl+0 resets the font size.
- When the last tab closes, an empty page offers buttons to open a new shell.

### Native app: Database and Elasticsearch
- Database tree search with Ctrl+P (Esc clears). It opens the nodes that hold a match.
- Right-click a table for a SELECT, INSERT or CREATE script in a new query tab. Scripts are never run for you.
- In result grids, Ctrl+C copies as TSV and Ctrl+Shift+C copies with the column names.
- Loading table data, structure, DDL, queries, EXPLAIN, ER diagrams and schema compare shows a card with **Cancel**. A write that was already sent is waited for.
- Deleting a saved connection asks first.
- Elasticsearch has a cluster overview: health, shard allocation, unassigned shards with their reason, and a read-only allocation explain when you click one. The node grid shows roles, heap, CPU and disk.
- The Elasticsearch console has a snippet menu, more endpoints and a history per connection. A `_bulk` request with deletes asks first.
- Search results switch between table and JSON, pick their columns, and export the page as CSV or JSON.

### Native app: theme editor
- Appearance > **Tuỳ chỉnh giao diện…** shows a live preview, contrast ratios with AA/AAA marks and one-click fixes.
- A list of saved themes: edit, duplicate, rename, delete (after a confirmation), import and export.
- `native-themes.json` is protected: a file that cannot be read is copied aside as `.bad-<time>` and is not overwritten until you choose to.

### Arke inside DevSuite
- In the desktop app, the Arke tab docks Arke's own window inside DevSuite. Arke no longer opens in a separate window.
- Arke runs a single window per user. If that window is already open, DevSuite docks it into the tab. **Pop out** gives it back as a normal window with its tabs, and so does closing DevSuite.
- The bar above Arke has **Open folder…**, **Re-dock**, **Pop out** and **Setup**. Setup holds the download and settings page.
- **Open in Arke** from Code, Git and OneDrive opens the folder as a new tab in the docked Arke.
- Arke steps aside while a DevSuite menu or dialog is open.
- New shortcut: Ctrl+0.

### Terminal: AI agents
- One-click tabs for **Claude Code**, **Codex**, **Gemini CLI**, **Copilot CLI**, **Qwen Code** and **OpenCode**. Each opens in the current tab's folder; right-click a button to choose another folder.
- A CLI that is not installed shows dimmed. Clicking it opens PowerShell with the install command typed in. Nothing runs until you press Enter.
- The agent list and its commands are fixed on the server: the page only sends an id, never a command line.

### Calendar: Google Calendar, Tasks and Keep
- The three Google apps open inside the tab, in child webviews of the desktop app.
- They use DevSuite's WebView2 profile, so you sign in to Google once and stay signed in.
- **Reload**, **Home** and **Open in window** buttons.
- The browser build keeps the embedded calendar view.

### Code
- **Auto save** has three modes: *after delay* (the default, saves 1 s after you stop typing), *on focus change* and *off*. Click **Auto Save** in the status bar to switch.
- Notepad has been removed: Code does its job. The first time this version starts, Notepad drafts move into Code as unsaved tabs.

### Database (Strata)
- **Reload** plus an **Auto** setting (off, 5 s, 10 s, 30 s, 1 min, 5 min) in table tabs, query tabs and the server monitor.
  - The setting is kept per tab.
  - Auto reload pauses while there are unsaved edits, while a dialog is open, and while the tab or window is hidden.
  - Query tabs only re-run read-only queries.
- **Duplicate table…** copies a table, collection, index or key, with or without its data.
- **Duplicate database…** copies a whole database. Each engine uses its own copy method:

  | Engine | How the database is copied |
  |---|---|
  | MySQL | `CREATE TABLE … LIKE` and `INSERT … SELECT` |
  | PostgreSQL | `CREATE DATABASE … TEMPLATE` |
  | SQLite | `VACUUM INTO`, which writes a new file next to the old one |
  | MongoDB | DevSuite's background transfer job |

### API (Relay)
- Paste a cURL command into the URL bar and the request is filled in. Commands copied from bash, Windows cmd (`^` line breaks) and PowerShell (`curl.exe`, backtick line breaks) all work.
- An **Auto save** checkbox next to Save. When it is ticked, a saved request is written 0.8 s after the last change.
  - Requests in read-only shared collections are not saved.
  - Pending saves are written when a tab closes or the page reloads.

### Look and feel
- **One background everywhere:** the preset now also colors the Database and API apps (their own theme button is hidden inside DevSuite), the Code and Mermaid editors, the diff viewer and all terminals. Switching updates every tool at once.
- **OneDrive tab restyled:** card list with fixed columns, status badges, grouped toolbar buttons, search box and clickable breadcrumb.
- The default background is now white.
- New background presets: White, Paper, Mist, Mint, Rose, Dark, Midnight, Graphite, and **Auto**, which follows Windows. Pick one with the moon button.
- Buttons are softer and slightly translucent, with hover lift, press feedback and focus rings. These effects are off when Windows asks for reduced motion.
- Text added in this release is in English.

### Fixes
- The resize cursor no longer stays stuck after you drag a splitter.
- The user guides gave a garbled default Arke download path. It now reads `%LOCALAPPDATA%\DevSuite\tools\Arke`.

### How this was tested
All checks used the debug build and the release `devsuite.exe`, driven through WebView2 DevTools and Playwright. Test data was removed afterwards.

| Area | Check | Result |
|---|---|---|
| All tabs | Opened each of the 10 tabs in the release build | Pass |
| Arke | Docked a running Arke, opened a folder from another tab (new Arke tab), hid it on tab switch, used Pop out to give it back | Pass |
| Terminal | Agent buttons list installed and missing CLIs; Claude Code started in its own tab | Pass |
| Calendar | The Google sign-in page loaded inside the tab | Pass (sign-in itself was left to the user) |
| Code | Typing in an open file saved it to disk without Ctrl+S | Pass |
| Appearance | The menu lists all presets and switching applies them | Pass |
| Strata | With Auto at 5 s, a row inserted from outside appeared in the grid on its own | Pass |
| Strata | Duplicated a SQLite table with its data (same schema, 3 rows) and the whole SQLite database (new file) | Pass |
| Relay | A pasted multi-line cURL filled in method and URL | Pass |
| Relay | With auto save on, an edited saved request was written and kept after a reload | Pass |
| Not tested | Duplicate on MySQL, PostgreSQL, MongoDB, Elasticsearch and Redis | Would change real databases |
