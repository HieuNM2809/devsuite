# Changelog

[Tiếng Việt](CHANGELOG.vi.md)

## Unreleased: pass 6 and the audit fixes

Changes made after the build described in the next entry. The version number has not been raised yet.

### Native app: all tools
- **Settings files are never wiped.** If `native.json` cannot be read or parsed, it is copied to `native.json.bad-<time>`, nothing is written over it, and a red banner offers **Reload** [*Đọc lại*] or **Overwrite** [*Ghi đè*]. The same rule now covers the settings of Git, Code, OneDrive, Mermaid, Calendar, Toolbox and its pages, Database production markers and saved queries, and Elasticsearch connections. A broken file is set aside as `.bad-<time>`; a file that is locked or unreadable is simply not written that run.
- **Saves are atomic everywhere:** a temporary file with its own name, flushed to disk, then renamed. A crash or full disk leaves the old file or the new one, never half of one. The rename is retried briefly when an antivirus or OneDrive holds the file.
- **Backups:** secret-looking Terminal profile variables are left out of the OneDrive backup (restore takes them from this PC); files over 64 MB are skipped so a backup can always be restored; restart after a restore waits until the app has fully closed.
- **Less CPU while idle:** spinners, skeletons, toasts and the lock screen no longer redraw the window non-stop, and most auto-refreshes pause while the window is minimised.
- **Readable status colours:** green, amber and red text keeps 4.5:1 contrast in every theme. Buttons are 30 px high, and destructive confirmations use one red button style.
- **Backend calls never hang:** a crash in a background call becomes an error instead of an endless "loading", calls time out, and error messages mask passwords and tokens.
- Vietnamese spelling in the UI is now consistent: *Xoá*, *Huỷ*, *Sao chép*, *Làm mới*.

### Native app: command palette, shortcuts sheet and notifications
- **Palette:** start the query with `>` to search only commands and settings. Ctrl+Shift+C copies the selected item's path (or name). Remove a recent entry with Delete or its ×. Hover the footer for all palette keys.
- **F1 sheet:** new groups for the palette, Linux and Elasticsearch, more API and Calendar keys. Esc clears the filter before closing.
- **Notifications:** filter by kind (all, errors, success, info) and by text, copy all, copy one. **Clear all** takes a second click. Notes from an earlier day show their date.

### Native app: Terminal
- **New:** closing a tab that is running a command, or a live SSH or AI session, asks first. **Reopen closed tab** (tab menu, or the button on the empty page). Tab menu: duplicate, move left / right, close others, close tabs to the right. Ctrl+Tab / Ctrl+Shift+Tab switch tabs. When scrolled back, a pill shows how many lines back you are; click it or press Ctrl+Shift+End to go to the end.
- **Fixed (security):** pasted text can no longer end a bracketed paste early and run the rest as typed keys. SSH targets are checked (no leading `-`, no spaces). Built-in shells start from their full system paths, and relative `PATH` folders are skipped. A dropped file name with quotes is quoted safely for PowerShell. New tabs and agents start in the folder reported by DevSuite's own shell hook, so program output cannot choose it.
- **Fixed:** a broken `native-terminal.json` is no longer replaced by defaults.

### Native app: Code
- **New:** **Discard changes** per file in Source Control (tracked files go back to HEAD; new files go to the Recycle Bin). The search panel can clear results, collapse / expand all, and copy paths, `path:line:col` and lines. **Copy relative path** in the Source Control menu. The commit button shows *Committing…*.
- **Fixed (data loss):** a failed commit or a failed save from the close dialog no longer drops your edits. Explorer **Delete** sends items to the Recycle Bin in the background and keeps unsaved tabs open. Saves keep the file's attributes and permissions.
- **Fixed:** a slow older search no longer replaces newer results; a failed `git status` shows the error instead of "Loading…"; case-only renames work and invalid names are explained; auto-save timers no longer keep the window busy.

### Native app: Git
- **New:** the view refreshes when the window gets focus back. Merge editor: **Alt+1 … Alt+4** pick ours / theirs / both / both (theirs first), **Ctrl+S** saves, copy buttons on each side, **Clear all picks** [*Bỏ chọn hết*], and a shortcut card.
- **Fixed (security):** unsafe submodule paths (absolute, UNC, `..`) are ignored. Branch, tag, rename and remote names are checked against git's rules, a leading `-` is refused, and clone passes `--` before the URL.
- **Fixed (data loss):** a history rewrite re-checks the repository right before it starts, and **Abandon, back to <branch>** keeps unstaged edits. The merge editor writes the whole file or nothing, asks if the file changed elsewhere, keeps an unclosed conflict's base text and keeps the file's line endings. **Add to .gitignore** keeps the file's encoding and line endings.
- **Fixed:** closing a tab asks while a command runs or the merge editor has unsaved work; closing a tab on the left no longer switches repository; F5 no longer stacks refreshes.

### Native app: Database and Elasticsearch
- **Database, new:** rows per page (100 / 200 / 500 / 1000), type a page number to jump there, **Ctrl+/** toggles comments in the query editor.
- **Database, fixed:** changing page or refreshing no longer throws away unsaved cell edits. Filter values such as `nan` or `-007` are quoted. Deleting a saved query asks first. Query editors are written to disk on exit.
- **Database, fixed (safety):** more statements count as writes for the production guard (EXEC, DO, COPY, LOAD, `SELECT … INTO`, `EXPLAIN ANALYZE`, VACUUM and others). If the production markers file is broken, every connection asks before a write. `DEVSUITE_NATIVE_DB_ENV` can never relabel a production connection.
- **Elasticsearch, new:** console **Ctrl+I** formats the request body, **Ctrl+/** comments lines, **Ctrl+↑ / Ctrl+↓** jump between requests, **cURL** copies the selected requests as `curl` commands, and a keyboard button lists the console keys.
- **Elasticsearch, fixed:** console edits made from another view, or just before closing, are saved. Large answers are no longer rebuilt on every frame. A connection file that cannot be read is never overwritten. Auto-refresh pauses while minimised.

### Native app: API
- **New:** export a collection or folder as Postman v2.1 (right-click). OAuth 2.0 auth is kept when importing. Tests and captures accept full JSONPath (`$..id`, `items[*].n`, `items[-1]`). The sidebar search matches the method too, hides folders with no match, and Esc clears it. **Copy URL** in the request menu. Enter saves in Save As.
- **New:** the API screens are now in Vietnamese, with method and status colours readable in every theme.
- **Fixed (security):** `native-api-history.json` masks passwords in URLs, secret query parameters, secret params, form fields and JSON keys, and OAuth token replies.
- **Fixed:** two saves at once can no longer undo each other; a new response no longer shows the previous body; `CURL` and `curl.exe` imports work and a bad command leaves no empty tab; `200` vs `200.0` checks agree; a malformed JSON path fails. Live WebSocket / SSE streams stop redrawing the window while the page is hidden.

### Native app: Linux, OneDrive, Mermaid, Calendar
- **Linux, new:** Ctrl+1 … Ctrl+6 switch tabs, a keyboard button lists the shortcuts, Ctrl+Enter / Esc in the server form, a Docker filter (Ctrl+F) and a copy-ID button per container.
- **Linux, fixed:** user and host are checked before an SSH window opens (no shell or option injection). Several confirmed actions can run at once. Ports outside 1–65535 are refused. Deleting a saved command or clearing history takes two clicks. Esc clears every filter box.
- **OneDrive, new:** Esc cancels a pending cut.
- **OneDrive, fixed (data loss):** copying other text now ends a cut, so a later Ctrl+V cannot move the cut files. Two sources with the same name are refused. An existing `*.devsuite-part` file is never overwritten. A folder can no longer be pasted into itself through a short name, junction or `.\`.
- **Mermaid, new:** + / − zoom, 0 fits, 1 shows actual size (outside text boxes). **Copy Mermaid code** in the Share menu.
- **Mermaid, fixed (data loss):** New, Open, Recent, Sample and opening from Code or OneDrive ask before dropping unsaved changes; saving over a file changed on disk asks; Clear history asks; Replace all keeps the old text in History. A dead render worker no longer leaves "Đang vẽ…" forever, and a bad colour no longer crashes it.
- **Calendar, new:** the lunar popup is an almanac: the selected day's solar term (*tiết khí*), auspicious hours (*giờ hoàng đạo*) and holidays, with a copy button, plus an **Upcoming** [*Sắp tới*] list of the next holidays with a countdown.
- **Calendar, fixed:** a touchpad swipe turns one month at a time; navigation stays within 1900–2100; clicking a day opens the browser when the embedded view failed.

### Native app: Gõ Việt
- **New:** the converter has **Decomposed → precomposed** and **Precomposed → decomposed** (NFD ⇄ NFC), a one-step **Undo** [*Hoàn tác*] and a Clear button.
- **Fixed:** keys typed by other programs (password managers, remote or on-screen keyboards) end the current word, so the hook never deletes text it did not type. Digits no longer expand abbreviations (`ko1` stays `ko1`). `Ww` keeps the capital (`Wwindows` → `Windows`). Text with separate accent marks converts correctly.

### Native app: Code syntax colours
- New colour roles: string escapes, regex literals, CSS selectors and values, C / C++ / C# preprocessor lines, Batch variables and labels.
- About 70 more file extensions and names map to the nearest highlighter (Zig, Elixir, Julia, Perl, shaders, ERB, Jinja, Sass and more).
- Fixed: comments right after a number, Bash here-strings, `url(//…)` in CSS, C++ digit separators, `.5` and `-1px`.

### Native app: Toolbox pages
- **JSON:** tree search (Ctrl+F, Enter / Shift+Enter, Esc), Ctrl+O / Ctrl+S, **Save…** for generated code. Fixed freezes on long lines, big CSV and large copies; saves are atomic and off the UI thread; the big viewer no longer steals pastes meant for other fields.
- **Regex:** use the Replace result as the new test text (with undo). Only one search runs at a time; Clear can be undone.
- **Programmer calculator:** `n!`, `fact`, `ncr`, `npr`, `cbrt`, `log2`, `trunc`, `sign`, `asin` / `acos` / `atan` / `atan2`, `deg`, `rad`, `popcnt`, `rol` / `ror` and RoL / RoR buttons. Fixed `-0` in the IEEE-754 tab.
- **Encoding and hashes:** SHA-384, CRC-32 and an SRI (`sha384-…`) row; the compare box accepts SRI strings. Dropping a file switches to file hashing.
- **Code formatter:** **Detect** [*Nhận dạng*] (Ctrl+Shift+F) picks the mode from the content, **Undo** [*Hoàn tác*] (Ctrl+Z) restores the input after Sample, Clear, Swap or Open, drag and drop a file.
- **Fake data:** a **Character pattern** [*Mẫu ký tự*] column (`#` digit, `@` lower, `^` upper, `*` either, e.g. `ORD-####-^^`) and Ctrl+Z after deleting columns or loading a preset. Values like `007` keep their zeros.
- **Units:** Alt+↑ / Alt+↓ step through categories; a warning below absolute zero.
- **Time:** a city search popup (by name or offset such as `+7`), 30 more cities, copy the world clock, click a meeting-planner hour to copy it for every city, Excel / .NET ticks / FILETIME rows. Far-future years no longer crash the page.
- **Text:** **Squeeze spaces** [*Gộp khoảng trắng*] line tool and drop a text file to load it. Windows line endings are kept.
- **Unicode:** a shortcut tooltip; edits made while a big text is analysed are no longer lost.
- **Network:** `mailto:`, `tel:`, `javascript:` and `file:` links are read correctly; the merge list has undo.
- **Text compare:** copy a change to the left or right (Alt+← / Alt+→) and save an edited file back. UTF-16 files open.
- **Markdown:** Enter continues lists, quotes and tasks; Tab / Shift+Tab nest list items; the **H** button picks a heading level; preview checkboxes can be clicked; pasting a URL over selected text makes a link; drop a `.md` file to open it or an image to link it; preview links to `.md` files open them. Fixed an image reload loop and kept the draft safe on exit and when its file is broken.
- **CSV table:** save back to the file (Ctrl+S, Ctrl+Shift+S save as; delimiter, line endings and BOM kept), block selection (Shift+arrows, drag, Ctrl+A) with copy, cut, clear and sum / average, redo (Ctrl+Y), find and replace (Ctrl+H), Ctrl+arrow to the table edge. Fixed: pasted blank cells shifting rows, and exports clearing the "unsaved" flag.
- **Notes:** renaming a note updates `[[links]]` to it; delete a single trash item forever; word count. A failed save is retried and written on close.
- **Snippets:** favourites (★ filter, Ctrl+Shift+S). An unreadable library shows **Retry** / **Start a new library** and is never overwritten.
- **Timers:** Pomodoro **S** skips the phase, separate auto-start for breaks and work, *Done at HH:MM* for running timers, pause / resume all countdowns.
- **Cheat sheets:** right-click an entry to copy, star or copy a built-in into your own sheet; F2 edits and Delete deletes your entries; import and export your entries as JSON.
- **System monitor:** a read-only **Startup** tab (Run, RunOnce and Startup folders; Ctrl+F, Ctrl+C, F5).
- **Log viewer:** a time range (From / To) and a level chart over time; click a column to filter to that span.
- **Environment variables:** the system PATH (read-only), **Export .env…** and **Import .env…** with a review of the differences. Variables that can change how programs start (`NODE_OPTIONS`, `LD_PRELOAD`, `GIT_SSH`, …) start unticked with a warning. The backup holds only the rows being written.
- **Colours:** **Import from text** finds every colour code in pasted CSS, SCSS, Tailwind or JSON. Ctrl+V pastes a colour, Ctrl+Shift+C copies the hex code, Ctrl+Shift+S saves it.
- **Images:** redo (Ctrl+Y / Ctrl+Shift+Z), Ctrl+Shift+C copies the image, the batch tab lists failed files. Undo memory is capped, saves are atomic, and huge SVGs open scaled down.
- **QR codes:** **Copy SVG code**. Wi-Fi passwords and one-time-password (`otpauth://`) codes are never kept in the history.

### How this was checked
Every change was compile-checked against this branch, and new logic has unit tests. None of the UI changes in this entry has been tried in a running app yet.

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
