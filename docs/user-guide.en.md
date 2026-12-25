# DevSuite user guide

**English** · [Tiếng Việt](user-guide.vi.md)

DevSuite puts your everyday developer tools in one window, along with the Arke file explorer. Pick a tool in the left sidebar or press its shortcut.

The installer sets up two apps. The **WebView app** (`devsuite.exe`), opened by the *DevSuite* shortcuts, has the ten tools in the table below. The **native app** (`devsuite-native.exe`), *DevSuite Native* in the Start menu, draws every tool itself and adds **Toolbox** and **Gõ Việt**. Parts marked *native app* apply only to that build; where such a part differs from the text above it, it is the one that holds there.

| Shortcut | Tool | Shortcut | Tool |
|---|---|---|---|
| Ctrl+1 | Database | Ctrl+6 | Calendar |
| Ctrl+2 | API | Ctrl+7 | Mermaid |
| Ctrl+3 | Code | Ctrl+8 | Linux |
| Ctrl+4 | Git | Ctrl+9 | OneDrive |
| Ctrl+5 | Terminal | Ctrl+0 | Arke |

In the native app the numbers follow the sidebar order, which you can change by dragging. By default Ctrl+0 opens **Toolbox** [*Tiện ích*], and Arke and Gõ Việt have no number. Ctrl+digit does nothing while Alt or Shift is held, so typing `@` or `{` with AltGr in a text box does not switch tools. In a short window the sidebar's tool list scrolls; in a narrow one the wide sidebar shows as icon + text for the time being.

The Notepad tab is gone: Code does its job (see section 3). Drafts you had in Notepad were moved into Code as unsaved tabs the first time this version started.

**Appearance:** DevSuite starts with a white background. Click the moon button at the bottom of the sidebar (native app: Settings › Appearance) to pick a background: White, Paper (warm), Mist (soft blue), Mint, Rose, Dark, Midnight (navy), Graphite (black), or **Auto** to follow Windows' light/dark setting.

**Settings (native app):** the gear button at the foot of the sidebar, or **Ctrl+,**, opens and closes the settings. They have five tabs, and the command palette can open each one:

- **Appearance** [*Giao diện*]: theme cards, a custom background and accent colour, Windows' accent colour, light or dark with Windows, and the theme editor.
- **Display** [*Hiển thị*]: language (Vietnamese or English), density, text size and high contrast. Zooming with Ctrl+= / Ctrl+- is kept as the text size.
- **Sidebar** [*Thanh bên*]: its style, the order of the tools and which ones are shown.
- **Security** [*Bảo mật*] and **Backup** [*Sao lưu*]: see *Lock and backup* below.

> **Note:** The native app can show everything in English (Settings › Display). In the WebView app, DevSuite's own screens (Code, Git, Terminal, Calendar, Mermaid, Linux, OneDrive) are labelled in Vietnamese. This guide uses English names and gives the Vietnamese label in brackets where it helps, for example **Issues** [*Vấn đề*].

Every tool keeps its state while you switch: open files, terminal sessions, query tabs and review notes are still there when you come back.

**A tool in its own window (native app):** right-click a tool in the sidebar and choose **Open in its own window** [*Mở trong cửa sổ riêng*], pick *Own window: open …* [*Cửa sổ riêng: mở …*] in the command palette (Ctrl+K), or press **Ctrl+Alt+P** for the tool in front. Every tool except Calendar and Arke can do this.

- In the sidebar, **Shift+click** a tool to open it in its own window, or **Ctrl+click** it to open it in the right half of the split view.
- The main window then shows the next tool. If you select the popped-out tool there, it says where the tool went, with **Go to that window** [*Đến cửa sổ đó*] and **Move back to main window** [*Đưa về cửa sổ chính*].
- The thin bar on top of the own window has a pin button (**Always on top** [*Luôn ở trên cùng*]) and a button that brings the tool back. Ctrl+Alt+P in that window, or closing it, also brings it back.
- A popped-out tool cannot be one side of the split view.
- **Split view:** **Ctrl+\** shows two tools side by side, closes the split again, and next time brings back the same pair. While Code has the keyboard, the key splits its editor instead.
- Own windows open again on the next start, at the place and size they had.
- Ctrl+Alt+L locks DevSuite from an own window too. While DevSuite is locked, own windows are hidden; they come back after unlocking.
- If locking was refused because Windows Hello was not available (for example in a Remote Desktop session), DevSuite checks again on its own, at most once a minute, so locking works again without a restart. The lock screen scrolls in a short window.

**Command palette, shortcuts and notifications (native app):**

- In the command palette (Ctrl+K), start with `>` to search only commands and settings. **Ctrl+Shift+C** copies the selected item's path (or its name). With the box empty, **Delete** (or the × that shows on hover) removes a recent entry. Hover the footer to see every palette key.
- The palette is also a calculator: a query that is a sum (`2*(3+4)`, `0xff+1`, `= sqrt(2)`) shows its value on top, and **Enter** or **Ctrl+Shift+C** copies it. An entry cut short shows its whole title and description on hover.
- The palette finds Toolbox pages by name and by related words in Vietnamese or English (`password`, `compare`, `decode`). **Ctrl+Enter** runs the selected item and keeps the palette open.
- **F1** lists the shortcuts of every tool. Type to filter; Esc clears the filter first, then closes. The group of the tool on screen comes right after the general one.
- The notification panel filters by kind (all, errors, success, info) and by text, copies one note or all of them, and needs a second click for **Clear all** [*Xoá hết*]. A note from an earlier day shows its date. When the panel is wide enough, the Errors, Success and Info filters show how many notes of that kind there are; right-click a note to copy its text.

**Lock and backup (native app):**

- **Ctrl+Alt+L** locks DevSuite; Windows Hello (face, fingerprint or PIN) unlocks it. In Settings › Security it can also lock at start and after 5, 15, 30 or 60 idle minutes.
- Settings › Backup copies the tools' settings, Linux hosts and database connections to `DevSuite Backup` in your OneDrive, **without passwords**. **Back up now** [*Sao lưu ngay*] does it at once; an option does it when DevSuite closes, once a day. The newest 20 backups of each PC are kept.
- **Restore this backup…** [*Khôi phục bản sao lưu này…*] first lists what differs from this PC. Untick what you do not want to change. Linux hosts and connections are only added, never replaced. DevSuite then restarts.
- **Undo restore…** [*Hoàn tác khôi phục…*] brings the earlier settings back for 7 days after a restore, and an undone restore can be done again. The settings replaced are kept in `before-restore` in the data folder.
- Files that are damaged or too large are left out of a backup and named. A damaged backup stays in the list, marked, and does not stop you from restoring its good parts.

**If a settings file is damaged (native app):** DevSuite never writes over a settings file it cannot read. A file that does not parse is copied next to itself as `<name>.bad-<time>` and the tool starts with its defaults; a file that is locked or unreadable is left alone for that run. For the main `native.json`, a red banner above the tools offers **Reload** [*Đọc lại*] (after you fix or restore the file) or **Overwrite** [*Ghi đè*] (the `.bad` copy stays).

**First start (native app):** a card asks for the language, the look and whether to use Vietnamese typing; DevSuite touches the keyboard only after you answer. **Reminder:** once a day a message names the tasks and calendar dates due today (turn it off in Settings). **Backup folder:** Settings › Backup lets you choose another folder instead of OneDrive. Unsaved texts in Code and commit message drafts are not part of a backup.

---

## 1. Database

The Database tool is Strata DB Studio. It supports MySQL/MariaDB, PostgreSQL, SQLite, MongoDB, Redis and Elasticsearch/OpenSearch.

1. Click **New connection**, pick the engine and enter host, port, user and password. You can also connect through an SSH tunnel.
2. Click **Test**, then **Save**.
3. Double-click the connection to open it. Expand databases, tables, collections or indices in the tree.
4. Open a **query tab** to run SQL, Mongo shell commands, Redis commands or Elasticsearch DSL queries. Results show in a grid that you can edit, filter and export.
5. **Reload and auto reload:** a table tab and a query tab have a **Reload** button (F5 in a table) and an **Auto** list: off, 5 s, 10 s, 30 s, 1 min or 5 min. Auto reload pauses while you have unsaved edits or a dialog open, and in a query tab it only runs read-only queries (SELECT, SHOW, find, GET…). The choice is kept per tab.
6. **Duplicate:** right-click a table and choose **Duplicate table…** (collection, index or key for MongoDB, Elasticsearch and Redis), give the new name and pick **Structure and data** or **Structure only**. Right-click a database and choose **Duplicate database…** to copy a whole MySQL, PostgreSQL, MongoDB or SQLite database. MySQL uses `CREATE TABLE … LIKE`, PostgreSQL copies with `CREATE DATABASE … TEMPLATE` (nobody else may be connected to the source), SQLite writes a copy of the file next to it, and MongoDB copies in the background.

**Elasticsearch:** enter the HTTP address (for example `http://localhost:9200`) and the user and password if security is on. Indices show in the tree. You can open documents in the grid or run `GET /index/_search` style requests in the query tab.

**In the native app:**

- Auto reload, duplicating a table or database, and setting up an SSH tunnel are only in the WebView app; a tunnel already set there is kept.
- **Ctrl+P** searches the tree. Matches are highlighted and the nodes that hold them open; Esc clears the search.
- Right-click a table for a **SELECT**, **INSERT** or **CREATE** script. It opens in a new query tab and is not run until you run it.
- In a result grid, **Ctrl+C** copies the selected cells as TSV and **Ctrl+Shift+C** copies them with the column names.
- While data, a structure, DDL or a query is loading, the card shows **Cancel** [*Huỷ*]. A write that was already sent is waited for.
- An Elasticsearch connection opens a cluster view. **Overview** shows health, shard allocation and the node grid (roles, heap, CPU, disk); click an unassigned shard to see why it is not allocated (read only). The console has a snippet menu and keeps a history per connection. A `_bulk` request with deletes asks first. Search results switch between table and JSON, let you pick columns, and export the page as CSV or JSON.
- Result grid columns start as wide as their content. **Ctrl+D** (or a click on the **#** header, or the cell menu) opens the **row detail** panel: the current row as a form, with a field filter, previous / next row, copy a value and copy the row as a JSON object.
- The query editor has a snippet menu that inserts a template at the cursor (the table-size query matches the engine), and a keyboard button that lists the shortcuts:

  | Keys | Action |
  |---|---|
  | Ctrl+Enter | Run the statement at the cursor or the selection |
  | Ctrl+Shift+Enter | Run the whole script |
  | Ctrl+E | Execution plan |
  | Ctrl+Shift+F | Format SQL |
  | Tab / Enter | Accept a table, column or keyword suggestion |
  | Ctrl+F | Filter the result rows |
  | Ctrl+C / Ctrl+Shift+C | Copy the selected cells / with the column names |
  | Shift+Enter | Show the cell's value |
  | Ctrl+D | Show / hide the row detail panel |
  | Ctrl+V | In a table: paste cells at the selection |
  | F4 | In a table: open the row the foreign key points to |
  | Ctrl+/ | Comment / uncomment the lines under the cursor or selection |

- Query history shows how long each run took and how many rows it returned, or its error.
- In a table's data view, the footer picks **rows per page** (100, 200, 500 or 1000); click the page number to type the page to go to. Changing page or refreshing never throws away unsaved cell edits: save or discard them first.
- **Production connections:** a statement that writes (including `EXEC`, `COPY`, `SELECT … INTO` and `EXPLAIN ANALYZE`) asks first. If the file that marks production connections cannot be read, every connection asks before a write until it is fixed.
- Deleting a saved query asks first, in the row itself.
- **Elasticsearch, more:**
  - The search page has a **query builder** (Ctrl+B): rows of field, operator and value joined by AND or OR. The bool query is shown before it is applied; you can copy it or open it in the Console (it is not run there).
  - **Saved searches** per connection. Deleting one takes a second click.
  - **Overview** and **Nodes** can refresh on their own at an interval you pick (read-only requests), and show the time of the last update.
  - The mapping tree shows field types. Click a field to copy its path; right-click to copy the path or type, or to send the field to the query builder.
  - The document pane can copy the `GET` request of the document.
  - **Console keys:** **Ctrl+I** (or **Format** [*Định dạng*]) formats the JSON body of the request at the cursor or of the selected ones, **Ctrl+/** comments the selected lines with `#`, **Ctrl+↑ / Ctrl+↓** jump to the previous / next request, and **cURL** copies the selected requests as `curl` commands (`$ES_URL` stands for the cluster address). The keyboard icon in the console toolbar lists them.
  - Console edits are saved from any view and when the tab closes. Auto refresh pauses while the window is minimised.
  - Discover has a **live tail**: it searches the first page again on an interval, like following a log (read-only; paused on later pages and while a document is open).
  - The index list has a select-all box for the indices shown, totals of the shown and selected indices, and a button that copies the selected names. Names for a new index or alias are checked against Elasticsearch's rules as you type.
- Right-click a connection for **Duplicate connection…** [*Nhân bản kết nối…*]: it opens a new form with the same settings except the password. The form disables **Save** and **Test** and says why when the port is wrong, the host is missing or no SQLite file is given. Deleting a connection says how many of its open tabs close with it.
- In a table's data view, **SQL** opens the SELECT of the page shown (filter, sort, page) in a new query tab without running it, and **Copy column names** [*Sao chép tên các cột*] copies the shown columns, comma-separated and quoted for the engine. If the data fails to load, a retry button appears. The cell menu's *copy row as JSON* includes your unsaved edits.
- Clicking a history entry or a saved query puts it in the editor, or in a new tab when the editor already holds other text; **Ctrl+click** always opens a new tab. The tab menu has **Close tabs to the right**.
- Import into a table is refused while it has unsaved edits or a save is running. Import reads UTF-16 and UTF-8 files with a BOM.
- **Editing cells:** **Tab / Shift+Tab** save the cell and edit the next / previous one. Leaving a cell unchanged never alters it, and a cleared number becomes NULL. **Ctrl+S** also saves the cell you are typing in.
- **Ctrl+V** pastes cells copied from a spreadsheet at the selection and adds rows when needed; nothing is written until you save. The cell menu sets NULL or an **empty string** on every selected cell.
- **F4**, or **Open the row in table …** [*Mở dòng trong bảng …*] in the cell menu, opens the row a foreign key points to.
- SQL is coloured in the editor, the DDL and the preview of changes. The table that is open is marked in the tree.
- **Execution plans:** MySQL / MariaDB show their costs; PostgreSQL plans flag row estimates far from the actual count and sorts that spilled to disk. The summary names the costliest step, and the plan can be expanded or collapsed all at once.
- **Completion** offers tables first after `FROM`, `JOIN`, `INTO` and `UPDATE`, and the columns of the statement's own tables first elsewhere.
- Closing a tab (Ctrl+W, ×, middle click, close others / to the right) while a cell is still being typed in asks first too. The tab menu has **Recently closed tabs** (the last 10, SQL on hover); when every tab is closed, the empty view offers **Reopen closed tab**.
- A column header menu in the grid has **Copy values as IN (…)**: the distinct, non-NULL values of the rows shown, such as `(1, 2, 'a')`; rows marked for deletion are left out.
- For Redis and MongoDB on a production connection, any command not known to only read (`DEL`, `SET`, `deleteMany`, `insertOne`, …) asks first; `drop`, `dropDatabase`, and `deleteMany` / `remove` / `updateMany` with an empty filter are flagged as risky. Ctrl+Enter runs the Redis or MongoDB statement at the cursor. In MySQL, `--` is only a comment when a space follows it, so `select 1--1; drop table t` can no longer hide the DROP.
- **Elasticsearch, more again:** in Discover, previous / next document buttons and the **↑ / ↓** keys step through documents while one is open. The index list can be copied as TSV for a spreadsheet. A bulk action on many indices is sent in batches (the header shows the batch running; a failed batch stops the rest and says how many were skipped), a new action while one is running waits in a queue, and refresh / flush / clear cache / force merge skip closed indices. Clearing the console history takes a second click.
  - **Discover:** click or drag on the histogram to look at one span only.
  - When the cluster refuses a document, template, index or alias, the dialog comes back with what you typed and the reason. Closing a dialog with unsent edits asks first.
  - Answers where some shards or documents failed are reported as failures. Lists that cannot be loaded show the error and a retry button.
  - A long request shows how many seconds it has taken and has **Stop waiting** [*Dừng chờ*]; the cluster may still finish it.
  - **Manage** has a filter and **New alias** [*Alias mới*]. Force merge and rollover ask first.

Connections are shared with the standalone Strata app.

**Also in the native app:** the connection form has an SSH tunnel part. You can choose how many rows a query returns at most. The SQL editor has **Ctrl+F** and **Ctrl+H**. The table menu opens scripts to copy, rename, empty or drop a table in the editor; DevSuite never runs them by itself. On an Elasticsearch cluster marked as production, every write asks first.

## 2. API

The API tool is Relay. It opens already signed in, so there is no login screen. DevSuite keeps its own local account.

- Create **collections** and **requests**. Each request has a method, URL, params, headers, body and auth.
- Use **environments** with `{{variable}}` placeholders.
- Send a request with **Ctrl+Enter**. The response panel shows status, time, size, headers and a formatted body.
- History, import from cURL/Postman collections and code snippets are in the side menus.
- **Paste a cURL command** straight into the URL bar: the method, URL, headers and body are filled in. Commands copied from bash, Windows cmd (`^` line breaks) and PowerShell (`curl.exe`, backtick line breaks) all work.
- **Auto save:** with the **Auto save** box next to **Save** ticked, changes to a saved request are written about a second after you stop typing. A new request must be saved once first. Requests in read-only shared collections are not saved.

**In the native app:**

- Code snippets and **Copy as** include **Rust (reqwest, async)** with headers, basic auth, body, file and multipart parts.
- **Copy as → cURL (variables filled in)** [*cURL (đã điền biến)*] takes the values from the active environment, the collection and the globals.
- Under the URL bar, the URL with its `{{variables}}` and `:path` variables filled in is shown when it differs from what you typed. Click it to copy.
- **History** filters by result (All, 2xx, 4xx, 5xx, Errors), and a row's menu has **Send again**.
- Response headers have a filter, copy one value, and copy all.
- The keyboard button lists the shortcuts:

  | Keys | Action |
  |---|---|
  | Ctrl+Enter | Send the request |
  | Ctrl+S | Save to Relay |
  | Ctrl+T / Ctrl+W | New request tab / close the tab |
  | Esc | Cancel the request being sent |
  | Ctrl+Shift+T | Reopen the last closed tab, with its edits |
  | Ctrl+D | Duplicate the tab |
  | Ctrl+Tab / Ctrl+Shift+Tab, Ctrl+PageDown / Ctrl+PageUp | Next / previous tab |
  | Ctrl+L | Go to the URL box |
  | F3 / Shift+F3 | Next / previous match when searching the response |

- Right-click a collection or folder for **Export to Postman v2.1…** [*Xuất ra Postman v2.1…*]. WebSocket and SSE requests are left out, and the message says so. OAuth 2.0 settings are kept when a Postman collection is imported.
- Tests and captures accept JSONPath such as `$..id`, `items[*].n`, `items[-1]` and `['a.b']`. A malformed path fails the check.
- The sidebar search also matches the method (for example `post`), hides folders with no match, and shows everything inside a folder whose name matches. Esc clears it.
- The request's right-click menu has **Copy URL** [*Sao chép URL*]. In **Save As**, Enter saves.
- The history file (`native-api-history.json`) masks passwords in URLs, secret query parameters, params and form fields, secret JSON keys and OAuth token replies. The history shown in the app is unchanged. Sending a history entry again takes the hidden values from the saved request; if they cannot be found, nothing is sent and the app says which field to fill in.
- **Generated variables:** `{{$guid}}` and `{{$randomInt}}` are random on every use. New ones: `{{$randomAlphaNumeric}}`, `{{$randomBoolean}}` and `{{$randomEmail}}` (at example.com). An unknown `{{$name}}` shows in red.
- When a name appears twice in one scope, the last enabled row is used (as the duplicate warning says). The active environment is remembered after a restart, and the environment menu can duplicate or delete an environment.
- The tab menu has **Close tabs to the right** and **Close tabs without changes** [*Đóng các tab không có thay đổi*]. Closing a tab stops its request.
- **Runner:** **Run failed requests again** [*Chạy lại request lỗi*] sends only the requests that had an HTTP error or a failed test, and **Pause** [*Nghỉ*] waits the given milliseconds between requests (for rate-limited APIs; Stop works during the pause).
- In the response's JSON tree, right-click a value to **add a check** (equals this value, or the path exists; judged at once) or to **set a variable from this value** after each response.
- **Import `.http` / `.rest` files** from VS Code REST Client or JetBrains (variables, `###` blocks, headers and bodies). OpenAPI import follows each operation's `security`.
- A cURL command is read only when it is pasted into the URL box, so you can type `curl ` as a URL. GraphQL variables that are not valid JSON are flagged.
- **More imports:** exports of Insomnia 10 and later (`collection.insomnia.rest/5.0` YAML: folders, requests, auth, the base environment, path parameters; WebSocket and gRPC are left out) and Hoppscotch JSON exports (folders, params, headers, bodies, auth, variables). Postman export and import keep the file path of form-data file parts and binary bodies. `.http` files accept lower-case methods.
- The response's JSONPath filter takes slices (`[1:3]`, `[-2:]`, `[::-1]`) and unions (`['a','b']`, `[0,2]`).
- In the console, each part of an entry (headers, bodies, error) has a copy button; credentials stay masked while hidden. Header names with stray spaces are trimmed when sent. The response toolbar wraps in a narrow window.
- Open tabs come back after a restart. Opening a request while the runner is working leaves it running; **Back to the Runner** [*Quay lại Runner*] returns to it.
- In a narrow pane you see either the list or the content; a button in the header switches between them.
- Bulk edit also works for environments and keeps descriptions, secret marks and files.
- If the Relay service is missing or stopped, the page says why and what to do. New requests can still be sent, but collections and environments cannot be opened or saved.

**Also in the native app:** collections and folders have settings of their own: auth shared by the requests inside, and the variables of the collection. Requests and folders can be moved to another folder, up or down. Click a row of a run to see what was sent and received. A request can have a description.

## 3. Code

- **Open folder** shows the Explorer. Recent folders are listed on the welcome screen. **Ctrl+O** opens a single file and **Ctrl+N** creates a new one.
- **Ctrl+P** opens a file quickly. **Ctrl+Shift+P** opens the command palette. **Ctrl+Shift+F** searches and replaces in the whole folder.
- **Ctrl+S** saves and **Ctrl+W** closes the tab. **Ctrl+B** toggles the sidebar. **Ctrl+`** opens the built-in terminal.
- **Source Control** lets you stage, unstage, discard and commit. The editor gutter marks added, changed and deleted lines.
- **Markdown preview** renders the page safely and draws ```` ```mermaid ```` blocks as diagrams. `.mmd` files also preview as diagrams. Images preview directly.
- Right-click a file to use **Git: File history / Blame**, open it in Git, Mermaid or Arke, or reveal it.
- **Auto save:** the **Auto Save** item in the status bar switches between *after delay* (saves a second after you stop typing, the default), *on focus change* (saves when you leave the editor, the window or the Code tab) and *off*. Untitled files are not auto-saved: save them once with Ctrl+S.
- **In the native app:** `Ctrl+\` splits the editor into two groups (drag a tab across, or move it with Ctrl+Alt+arrows). **Ctrl+Shift+O** lists the symbols of the file (functions, types, Markdown headings) to jump to. **Replace all** in the folder first shows a preview per file with checkboxes. The **Open changes** [*Mở thay đổi*] button compares the file with HEAD side by side, including unsaved edits.
- **Breadcrumbs (native app):** the path above the editor is clickable. A folder reveals it in the Explorer, the file name opens Go to Symbol, and the symbols around the caret jump to their place. Leading folders fold into "…" when the row is narrow.
- **Ctrl+Shift+T** reopens the last closed tab at its old caret (also in the tab menu and the command palette). `Ctrl+Shift+\` jumps to the matching bracket and back. The tab menu has **Close tabs to the right** [*Đóng các tab bên phải*] and **Close saved tabs** [*Đóng các tab đã lưu*]; the palette has *View: close saved editors* [*View: Đóng các editor đã lưu*].
- **Source Control (native app):** right-click a changed file for **Discard changes…** [*Huỷ thay đổi…*] (asks first): a tracked file goes back to HEAD, a new file goes to the Recycle Bin. Renames and conflicts are left to Git. The menu also has **Copy relative path** [*Copy đường dẫn tương đối*].
- **Delete** in the Explorer (native app) moves items to the Recycle Bin and leaves tabs with unsaved changes open.
- The search panel (native app) can clear its results and collapse or expand all files. Right-click a file to copy its path or open it, or a hit to copy the line or `path:line:col`.
- If a commit or a save from the close dialog fails, the tab keeps your edits and stays open.
- **Go Back / Go Forward (native app):** **Alt+← / Alt+→** return along jumps of 10 lines or more and tab switches.
- **File: Revert File** [*File: Hoàn nguyên file*] in the command palette throws away unsaved changes and reads the file from disk again. It is one undo step (Ctrl+Z brings the edits back); for a file too big to undo it asks first.
- **Ctrl+G** accepts `line:column`. The command palette can sort lines ascending or descending, delete duplicate lines, and change case (UPPER, lower, Title Case), on the selected lines or the whole file.
- A file changed on disk is reloaded with its own line endings and encoding. The terminal panel's stop button asks before closing a busy tab.
- **Find in selection:** the lines of the find scope are shaded in the editor. The scope moves with text typed before it and grows or shrinks with edits inside it; a new multi-line selection followed by Ctrl+F moves the scope there, and the scope never carries over to another tab. In a narrow find bar the status is just `0 / 0` and a warning sign (full text on hover).
- In the preview, HTTP(S) and `mailto:` links open in the browser whatever their case; relative links never follow a drive, a root or a `\\server` network path, so no Windows login is sent anywhere.
- **Explorer (native app):** files show their git status by colour and letter. Arrow keys move, **Enter** opens, **F2** renames and **Delete** deletes.
- **Ctrl+C / Ctrl+X** with nothing selected take the whole line. **Ctrl+Shift+F** searches for the selected text.
- In a narrow pane the sidebar folds away; **Ctrl+B** or the status bar button opens it over the editor, and Esc closes it. Diffs are then shown in one column.
- If another program changed the open file, saving asks whether to overwrite it or use the file on disk.

**Also in the native app:** a right-click menu in the editor; **F3 / Shift+F3** go to the next / previous match; **F12** goes to the definition of the name at the caret; **Ctrl+P** takes `src/a.rs:12` or `a.cs(12,5)`. **File history** and **Blame**, in Explorer or the command palette, open that file in Git.

## 4. Git: code review first

Open a repository with **Open repository** or from Code ("Open in Git"). The Git tool opens in **Review** mode.

### Reviewing changes

1. At the top, pick **what to review** (a branch, or *Working tree* for uncommitted changes) and **what it goes into** [*→ vào*] (usually `main`/`master`). DevSuite compares from the merge base, like a pull request. **⇄** swaps the two sides and **↻** runs the review again.
2. The summary shows the number of commits and files, lines added and removed, how many files you have viewed, and how many comments you made.
3. The left panel has three tabs:
   - **Files** [*File*]: every changed file with +/− counts. Tick **viewed** [*đã xem*] when you are done with a file.
   - **Issues** [*Vấn đề*]: automatic checks on added lines, ranked error → warning → info. Click an issue to jump to its line.
   - **Commits**: the commits in the range.
4. The right panel shows the diff of the selected file. Issues appear inline under their line. **Click a line number to add a comment.** Use **Alt+↑ / Alt+↓** to move between files.
5. **Copy report** [*Copy báo cáo*] puts a Markdown review (summary, issues, your comments by file and line) on the clipboard. **Export report…** [*Xuất báo cáo…*] saves it as a `.md` file to paste into a pull request or chat.

Comments and "viewed" marks are saved per repository and range, so you can stop and come back.

### Comparing changes (side-by-side diff viewer)

Every diff in the Git tool opens in a side-by-side comparison. This includes Review, Local Changes, commit details and file history.

- The **old version is on the left and the new one on the right**, with syntax highlighting and word-level changes.
  - The titles above each side say which version it is: merge base, commit, *Index (staged)* or *Working tree*.
  - Lines that do not exist on one side are hatched.
- **F7 / Shift+F7** (or **▼ / ▲**) jumps to the next or previous change. The counter shows *Change 2/5* [*Thay đổi 2/5*].
- **Two panes / One column** [*Hai bên / Một cột*] switches between side-by-side and inline layout.
- **Ignore whitespace** [*Bỏ qua khoảng trắng*] hides changes that are only indentation or trailing spaces.
- **Collapse unchanged** [*Thu gọn đoạn không đổi*] folds the parts that did not change.
- **The working-tree side can be edited.** Fix a line right in the diff. Ctrl+S saves. Edits are also saved automatically when you open another file.
- In Review, issues are highlighted on their line with the message at the end of the line, a coloured dot in the gutter and a mark on the scrollbar. Comments appear as blocks under their line. To add one, click a line number or right-click → *Add review comment*.
- **Compare / Git diff** [*So sánh / Diff git*] in the file header switches to the classic unified git diff. Use it to stage or discard single hunks. The choice is remembered.

### Analyze code before commit

The **Analyze code** [*Phân tích code*] box under the commit message is ticked by default. When you press **Commit**, DevSuite checks only the **staged** lines with the same rules as Review: secrets, `debugger`, `console.log`, conflict markers, new TODOs and so on. If something is found, a dialog lists it with file, line and code. You can **Cancel**, **Review it** (opens Review of your working tree), or **Commit anyway**.

**Automatic checks include:**

- Merge conflict markers.
- Private keys, AWS keys and access tokens.
- Hard-coded passwords and secrets, and committed `.env` or key files.
- `debugger`, `console.log`, `dbg!`, `todo!` and `.unwrap()`.
- Focused tests (`it.only`, `fdescribe`) and stray debug prints in PHP, Python, Java and Go.
- `SELECT *` and `eval`.
- TODO/FIXME, very long lines and trailing spaces.

### Other Git features

- **Commits**: a commit graph with branch lanes, commit details and the file diff. Load more history at the bottom.
- **Changes**: stage or unstage whole files or single **hunks**, discard changes, and commit (Ctrl+Enter). You can amend the last commit.
- **Blame / File history**: right-click a file. Blame shows who changed each line and in which commit. History follows renames.
- **Branches, remotes, tags and stashes** in the sidebar: checkout, create, merge, rebase, delete, push and pull. Right-click a branch and choose **Review** to review it into the current branch. Right-click a remote to fetch, edit or remove it, or use **Add remote…**.

### In the native app

- Review has the Files, Issues and Commits tabs and the report. Line comments, the side-by-side diff, editing inside a diff and the *Analyze code* box are only in the WebView app; the native app shows a unified diff.
- **Asks first:** push (from the toolbar, a branch, a tag or all tags), pull with rebase, and checkout of a commit (detached), cherry-pick and revert from the graph. The push dialog says where the commits go and how many there are.
- The history search understands `author:name` and `path:part` (only commits that touch that path, on every branch, any case).
- Hover a branch to see how far it is ahead of or behind HEAD.
- **Filter branches, tags…** [*Lọc branch, tag…*] above the sidebar lists narrows branches, remotes and tags.
- Changed pictures are shown **before** and **after** in the diff. A picture still in Git LFS says it has not been downloaded.
- **Stage all** asks first while files are in conflict, because staging marks them as resolved. **Unstage all** keeps a merge in progress. Double-click a file in conflict to open the merge editor.
- A repository that cannot be read shows the error with **Retry** instead of loading forever.
- The keyboard button on the toolbar lists the shortcuts. Apart from Ctrl+F they do nothing while you type in a text field.

  | Keys | Action |
  |---|---|
  | Ctrl+F | Search commits (`author:`, `path:`) |
  | F5 | Refresh |
  | ↑ ↓ PgUp PgDn Home End | Move through the commit graph |
  | Ctrl+click | Compare the clicked commit with the selected one |
  | Ctrl+Shift+U | Uncommitted changes |
  | Ctrl+Shift+H | Go to the HEAD commit |
  | Ctrl+Enter | Commit (while typing the message) |
  | Ctrl+Shift+Enter | Commit & Push (while typing the message) |
  | Ctrl+Shift+F | Fetch |
  | Ctrl+Shift+L | Pull (fast-forward only) |
  | Ctrl+Shift+P | Push (asks first) |
  | Ctrl+Shift+S | Stash (asks first) |
  | Ctrl+B | New branch at HEAD |
  | Ctrl+Shift+T | New tag at HEAD |
  | Esc | Close the viewer / clear the search box |

- The view refreshes itself when the DevSuite window gets the focus back.
- The branch, tag, remote and rename dialogs check the name as you type (git's rules, names already in use, no leading `-`) and say what is wrong under the field.
- Closing a repository tab asks first while a command is running or the merge editor has unsaved work.
- **Merge editor:** for the current conflict, **Alt+1** takes ours, **Alt+2** theirs, **Alt+3** both, **Alt+4** both with theirs first; **Ctrl+S** saves. Each side of a conflict has a copy button, **Clear all picks** [*Bỏ chọn hết*] starts over, and the keyboard button lists the keys. If the file was changed elsewhere since you opened it, saving asks first.
- **Auto-merge** [*Tự gộp N xung đột*] in the merge editor merges, line by line, the conflicts where both sides are the same, one side is unchanged from the base, or the two sides changed different lines; the rest are left for you. **Ctrl+Y** (or Ctrl+Shift+Z) redoes an undone pick, so undo never loses hand edits. Each conflict shows the line where it starts in the file.
- **Diff options:** context lines (3, 10, 30 or the whole file), ignore whitespace (for diffs you cannot stage from), and **Copy diff** [*Sao chép diff*], which copies the file's diff as a patch. The choices are remembered.
- **Clone** suggests the folder name from local paths and `user@host:path` URLs too, and is disabled with a reason when the URL is missing, the target folder does not exist or a non-empty folder of that name is already there. **Merge** from a branch or remote menu asks first.
- **Commit & Push** (the button next to Commit, or **Ctrl+Shift+Enter** while typing the message) commits and then pushes to the upstream; a branch with no upstream is pushed to the remote and gets one. The message clears as soon as the commit is made. The button is disabled with a reason while amending (changing a pushed commit needs a force push).
- **Open commit on the web** (the commit's menu in the graph, or the **Web** button in the commit details) opens the commit's page on GitHub, GitLab, Bitbucket, Azure DevOps or Gitea.
- **Go to the HEAD commit** (**Ctrl+Shift+H**) selects the HEAD commit in the graph, clearing the search filter if there is one.
- Commit message drafts are kept per repository across restarts (also when the tab closes).
- In a narrow pane the graph drops the author, then the date, then the SHA column (shown on hover) instead of drawing over the lanes; under 720 px the toolbar leaves out the Terminal and Code buttons. The graph's scroll position is kept per repository tab. Long paths are cut from the front so the file name stays (full path on hover).
- SHA-256 repositories work: search, compare, go to HEAD, undo and amend accept 64-digit ids. **Run again** in Review keeps the files ticked as viewed and the file shown. File history or blame that fails to load shows the error with **Retry**.
- **Merge editor, more:** **Alt+5** auto-merges the current conflict (when the two sides changed different lines). Each side tints the lines it changed. **F8** (or a button on the Result tab) selects the next conflict marker line in the result. A `<<<<<<<` block that never closes counts as unresolved, so the file cannot be saved and marked resolved with markers left in it; the editor says why and offers a button to the Result tab. Ctrl+S with conflicts left says why nothing was saved. Changed words are marked inside edited lines. When the file changed on disk you can load it again, which drops the choices made so far.

**Also in the native app:** in the details of a commit, right-click a file to restore it to that version or to the one before the commit; this overwrites the current content, so it always asks. You can stash only the selected files, list the earlier positions of HEAD (reflog), and show the graph of the current branch only.

## 5. Terminal

Real terminals on Windows ConPTY: **cmd**, **PowerShell**, **PowerShell 7**, **Git Bash** and **WSL**, whichever are installed.

- **+** opens a new tab, and **⌄** picks the profile.
- Ctrl+Shift+T opens a new tab and Ctrl+Shift+W closes it. Ctrl+= and Ctrl+− change the font size.
- Copy by selecting text. Paste with Ctrl+V or right-click.
- **SSH tabs** opened from the Linux tool appear here too.
- **In the native app:** double-click a tab to rename it. Right-click in the terminal for copy, paste, select all, **copy the last command's output**, find, clear and split. Ctrl+0 resets the font size. After the last tab closes, buttons on the empty page open a new shell.
- **Saved commands (native app):** **Ctrl+Shift+P** (or the snippet button) opens the saved command list [*Đoạn lệnh đã lưu*]. Filter by name or command, pick with ↑ / ↓ and Enter or a click. The command is pasted at the prompt of the current tab as one line and is **not run**: you check it and press Enter. Add, edit and delete (delete asks first) in the same list. Code's terminal panel uses the same list.
- **Send keys to both panes** [*Gửi phím tới cả hai khung*]: in a split, tick it (pane menu or the checkbox) and what you type in one half also goes to the other. An amber bar warns while it is on, with a button to turn it off.
- **Tab colour:** the tab menu gives a tab a colour bar, or removes it.
- A tab whose program rang the bell (BEL) and that you have not looked at since gets a marker.
- **Save output to file…** [*Lưu output ra file…*] (tab or pane menu) saves the whole scrollback and screen as a text file named `terminal-<tab title>-<date>-<time>.txt` by default.
- The info button on the tab bar lists the keys: Ctrl+Shift+T new tab, Ctrl+Shift+W close, **Ctrl+Tab / Ctrl+Shift+Tab** next / previous tab, Ctrl+= / Ctrl+- / Ctrl+0 font size, Ctrl+Shift+F find, Ctrl+Shift+P saved commands, Ctrl+Shift+↑ / ↓ jump between commands, Alt+Shift+D split, Ctrl+click opens a link.
- **Closing a busy tab** (a command still running, or a live SSH or AI session) asks first and lists what would stop.
- **Reopen closed tab** [*Mở lại tab vừa đóng*], in the tab menu or on the empty page after the last tab closes, opens the last closed tab again with its shell, folder, name and colour. The tab menu also has **Duplicate tab**, **Move left** / **Move right**, **Close others** and **Close tabs to the right**.
- When you scroll back, a pill shows how many lines back you are. Click it, or press **Ctrl+Shift+End**, to go to the end.
- **AI agents:** the buttons on the right of the tab bar open **Claude Code**, **Codex**, **Gemini CLI**, **Copilot CLI**, **Qwen Code** or **OpenCode** in a new tab, in the current tab's folder (right-click a button to pick another folder). A dimmed button means that CLI is not installed: clicking it opens a PowerShell tab with the install command typed in (for example `npm install -g @anthropic-ai/claude-code`) so you can review it and press Enter. **↻** checks again after installing.
- **Mouse in full-screen programs:** programs that ask for the mouse (vim with `mouse=a`, htop, lazygit, fzf) get clicks, drags and the wheel. Hold **Shift** to select text instead.
- When the shell ends, its exit code is shown; press **Enter** in the pane or click the button to start it again. A restarted tab keeps its name and colour.
- **Ctrl+Shift+Home / Ctrl+Shift+End** scroll to the top / end. With many tabs, titles are shortened to share the strip, with the full title in the tooltip. The tab menu has **Copy folder path** [*Sao chép đường dẫn thư mục*] and **Open folder in Explorer** [*Mở thư mục trong Explorer*].
- **Ctrl+Alt+1 … Ctrl+Alt+8** go to that tab, **Ctrl+Alt+9** to the last one. **Ctrl+wheel** over a pane changes the font size.
- **Scrollback lines (new tabs)** in the ⌄ menu picks 1 000, 5 000, 10 000 or 20 000 lines for tabs opened afterwards (open tabs keep theirs).
- A long command that finishes while the Terminal is hidden is announced at once, not when you come back. The timer of a running command ticks every second (every 30 seconds past an hour); durations of an hour or more read `2h 02m`.
- **Shift+Delete** sends Delete as usual (it used to quit nano or start a bash Ctrl+X chord).
- **Split:** drag the divider to resize the two panes; **Alt+arrow** moves to the other pane.
- The **scrollbar** marks failed commands and search matches. **Esc** closes the find bar. **Shift+click** extends a selection.
- **Shift+Enter** starts a new line without running the command (the AI agents; PowerShell only where the Windows console supports it).
- A tab you have not renamed shows the running command or the folder.
- In a narrow window (such as a popped-out tab): find, clear, saved commands, split and the key help fold into one **More actions** menu, the AI agent buttons fold into one chip, and dialogs fit the window.

**Also in the native app:** save a command you ran as a snippet. When a long command ends while DevSuite is not in front, its taskbar button flashes (can be turned off).

## 6. Calendar

The tab shows **Google Calendar**, **Google Tasks** and **Google Keep** (notes) right inside DevSuite. Pick one with the buttons at the top.

- Sign in to Google the first time. The sign-in is kept, so next time the pages open signed in.
- **Reload** reloads the page, **Home** goes back to its start page, and **Open in window** opens it in a separate window.
- While a DevSuite menu or dialog is open, the page steps aside and comes back when it closes.
- In browser mode (devsuite-web) the tab shows Google's embed view of a calendar instead.

**In the native app:**

- The header shows today's date with its **Vietnamese lunar date** (worked out on your PC, for UTC+7). Click it (or press **L**) for a month of solar and lunar days. Click a day to see it; click it again, or press **Enter**, to open it in Google Calendar. Arrow keys pick a day, PgUp / PgDn change the month (Shift: the year) and Home goes to today.
- On the Calendar page, a view switcher (day, week, month, schedule) and a **New event** [*Sự kiện mới*] button.
- The keyboard button lists the keys. While DevSuite has the keyboard (a click in the Google page takes it away): **R** or **F5** reload, **D / W / M / A** day, week, month or schedule view, **T** today, **N** or **C** new event. Ctrl+= / Ctrl+− / Ctrl+0 zoom the page even while the page has the keyboard. Click in the page to type there; Google's own shortcuts then work.
- In a narrow window the buttons show only their icons.
- **Lunar almanac:** under the grid of the lunar month popup, the selected day (or today) shows its solar and lunar dates, Can Chi, solar term (*tiết khí*), the six auspicious hours (*giờ hoàng đạo*) with their times, whether the day is auspicious (*ngày hoàng đạo*) or not (*ngày hắc đạo*), and its holidays; the copy button puts it all on the clipboard. **Upcoming** [*Sắp tới*] counts down to the next four holidays; click one to show it in the grid. The wheel or a touchpad swipe turns one month at a time, within 1900–2100.
- **Saved lunar dates** [*Ngày đã lưu*] (death anniversaries, lunar birthdays): the bell button in the day panel opens the converter on that lunar day; give it a name (for example *Giỗ ông nội*) to have it every year. Up to 100 dates; the pencil button changes the name or the date. They get a dot in the month grid, show in tooltips and the day panel, and count down in **Upcoming** with the holidays. Deleting one takes a second click. **Export lunar dates** [*Xuất ngày âm lịch*] writes them for the next 10 years to an `.ics` file to import into Google Calendar (Settings › Import & export).
- The day panel also shows the ISO week and how far the day is from today (*Hôm qua*, *N ngày trước*, *Còn N ngày*). The wheel turns the month only over the grid; in a large enough window the holidays, converter and saved dates sit in a second column, otherwise everything under the grid scrolls inside the popup. Leap months are marked in the grid.
- Saved lunar dates are sorted by lunar month and day. **Copy list** of the coming years starts with a heading that says which lunar date it lists.

## 7. Mermaid

A diagram editor: write Mermaid code on the left and see the diagram on the right as you type.

- **Templates ▾** offers flowchart, sequence, class, state, ER, Gantt, pie, mindmap, Git graph, timeline and architecture diagrams.
- **New / Open… / Save / Save as…** work with `.mmd` files. Ctrl+S saves.
- Zoom with **− / +**, Ctrl+wheel, **Fit** or **1:1**. Drag the splitter to resize the panels.
- **Copy SVG**, **Export SVG** and **Export PNG** (2× resolution, on the theme background).
- Syntax errors show under the diagram, and the last good diagram stays visible.
- Mermaid diagrams also render in Markdown previews in Code, and `.mmd` files from Code or OneDrive open here.
- **In the native app:** **Ctrl+F** / **Ctrl+H** open a find bar over the editor (match highlights, match case, previous / next, replace, replace all). A **recent files** menu lists the `.mmd` files you opened or saved. The editor and preview can sit side by side or stacked, each with its own splitter. The error banner shows the line and column; click it to jump there. The samples menu has a filter box. Outside the text boxes, **+ / −** zoom, **0** fits and **1** shows the actual size. The Share menu has **Copy Mermaid code** [*Copy mã Mermaid*].
- **Before losing work (native app):** New, Open, Recent, a sample, and opening a file from Code or OneDrive ask first when the open file has unsaved changes (save, discard or cancel). Saving over a file that changed on disk asks whether to overwrite or reload. **Replace all** keeps the old text in History, and clearing History asks first.
- **More in the native app:** **Ctrl+G** goes to a line or `line:column`. Drop a `.mmd`, `.mermaid`, `.md` or `.txt` file on the editor to open it. The status line shows the line, column and selection, and the shapes of the caret's line are outlined in the preview. History rows show the lines added / removed against the current text; a pinned version must be unpinned before it can be deleted, and History keeps at most 8 MB of versions. When the open file changes on disk and nothing is unsaved, it reloads by itself (the old text stays in History). Alt+↑ / ↓ and Shift+Alt+↑ / ↓ (move and duplicate lines) keep the file's Windows line endings. On start, the sample diagram never counts as an unsaved edit, so Ctrl+S cannot write it over the open file.
- **Errors that help (native app):** a bracket, quote, `|label|` or block that is never closed is reported with its line and column, and a button adds what is missing.
- In a narrower window the less used buttons move into **More** [*Thêm*]; in a very narrow pane the editor sits above the diagram.

## 8. Linux: server administration over SSH

### Adding a server

Click **+ Add** [*+ Thêm*] and enter:

- Name, host, port (22) and user.
- Authentication: a **password**, or a **private key** file (with its passphrase if any).
- A group, used to organise the list.

Click **Test connection** [*Kiểm tra kết nối*]. The first time, DevSuite shows the server's host key fingerprint and remembers it. If the key changes later, the connection is refused, which protects you from man-in-the-middle attacks. Passwords are encrypted with Windows DPAPI and never stored in plain text.

### Tabs

- **Overview**: refreshes every 5 seconds.
  - Hostname, OS, kernel and uptime.
  - CPU usage and load.
  - Memory and swap.
  - Disks.
  - Network interfaces.
  - Listening ports.
  - Docker containers.
  - Logged-in users.
- **Processes**: top processes by CPU or memory, with a filter. Right-click a process to stop it (`kill -15`) or force-stop it (`kill -9`).
- **Services**: systemd services with state. Start, stop, restart, reload, enable or disable a service, view its status, or open its log. This needs a server that runs systemd.
- **Logs**: `journalctl` (all, or one unit) or the tail of any log file, with a grep filter and an optional sudo.
- **Run command**: run any command, with quick buttons for common checks and a history. Tick **sudo** to run as root. DevSuite sends the saved password to `sudo -S` on standard input, so it never appears in the command line.
- **>_ SSH terminal** opens a full interactive shell in a Terminal tab.

Right-click a server in the list to open a terminal, edit, duplicate, copy the `ssh` command or delete it.

**In the native app:**

- Right-click a server to **pin** it to the top of the list, or to copy `user@host` or the `ssh` command.
- **Run command** asks first, showing the exact command, when it can delete, stop, kill or reboot something (for example `rm`, `systemctl stop`, `docker rm`).
- Services have start, stop, restart, status and log. To reload, enable or disable one, use **Run command**.
- The saved commands / history menu has a filter. The line under the output says how long the command took and on which server.
- **F5** refreshes. **Ctrl+F** goes to the open tab's filter, or to the server search.
- Right-click a process to copy its command line or PID.
- Lists say so when nothing matches, and a list that fails to load offers a retry.
- **Ctrl+1 … Ctrl+6** switch between the server's tabs, and the keyboard button in the header lists all shortcuts. Esc clears any filter box.
- In the server form, **Ctrl+Enter** saves and **Esc** cancels; Ctrl+Enter also saves in the saved-command editor. Ports outside 1–65535 are refused, and a save error shows inside the form.
- The Docker list has a filter by name, image or ID (Ctrl+F), and each container has a button to copy its ID.
- Several confirmed actions can run at once; each running line names its server. Deleting a saved command or clearing the history takes a second click.
- The user and host are checked before an SSH window opens: only plain characters are accepted, so a saved server cannot inject a command.
- In the server form, paste `user@host:port` or a whole `ssh -p 2222 user@host` command into the host field: it is split into host, user and port.
- A server that stops answering is retried on its own, waiting longer after each failure (the overview says when). A failed login is **not** retried by itself, because repeated failures can make the server block your PC.
- The **↻** button on the line under the output runs the command again (only on the server it ran on). The Processes tab shows the total of the processes shown. Deleting a server also deletes its saved command history.
- **Logs** tab: journal and Docker logs can be limited by time (**Any time**, **Last 15 minutes**, **Last hour**, **Last 6 hours**, **Last 24 hours**); log files are still read by line count. ANSI colour codes are removed from logs and command output, and every filter hit is highlighted.
- The **Processes** tab has a button that copies the table shown as TSV (paste into Excel). The process and service tables fill a tall pane.
- In the server list, servers of one group always sit together under one heading (servers without a group first). A selected server removed elsewhere is no longer read in the background. Saved output is named after the command that actually ran.
- In a narrow pane, below 640 px the five service action buttons become one menu, and the Docker list hides its status column (shown on hover).
- The risky-command check also catches commands after `do`, `then`, `if`, … and writes to `/dev/vd*`, `xvd*`, `hd*` and `mmcblk*`.
- **Overview alerts** are buttons: they open the page that explains them (failed services, stopped containers, busy processes). A full disk fills in a command that finds the biggest folders, without running it.
- **Stop waiting** [*Dừng chờ*] ends the wait for a long command; the command may go on running on the server. A command is waited for at most 10 minutes.
- **F8** pauses or resumes the log, and **Ctrl+S** saves the log or the command output to a file. A log you may not read offers **Retry with sudo** [*Thử lại với sudo*].
- Each running container has a button that opens a shell in it (`docker exec`).
- The server form asks before dropping unsaved changes.

**Also in the native app:** reload, enable and disable a service from the "…" menu; read Docker with sudo when the login may not; fill the server form from `~/.ssh/config`. Before a process is ended, the server checks that the PID is still the process in the list.

## 9. OneDrive

DevSuite shows the OneDrive folders that the Windows OneDrive app syncs on this PC, both personal and work/school accounts.

- The **Status** column shows ☁ online-only, ✓ available on this device, or ● always keep on this device.
- Double-click a folder to open it. Use **↑** or Backspace to go up, and the breadcrumb to jump back. Filter by name and sort by any column.
- Double-click a file:
  - Text and code files open in **Code**.
  - `.mmd` files open in **Mermaid**.
  - Other files open in their default Windows app.
- **Right-click** an item (Ctrl+click selects several):
  - **Always keep on this device** downloads the item and keeps it.
  - **Free up space** makes it online-only again.
  - You can also open it in Code, Terminal, Git or Arke, reveal it in Explorer, or copy the path.
- **OneDrive on the web** opens onedrive.live.com in its own window, for sharing links, the recycle bin and version history.

If no OneDrive folder is found, install and sign in to the Windows OneDrive app, or use OneDrive on the web.

**In the native app:**

- A **kind filter** in the toolbar: folders, pictures, documents, media, archives or code.
- **Sort by type** (extension), from the grid or the list's icon column. The sort is remembered.
- Each **›** in the breadcrumb drops down the folders next to it, so you can jump sideways.
- With two or more items selected, a **selection bar** offers: open the files, copy the paths (Ctrl+Shift+C), keep on device, free up space, folder size, move to the Recycle Bin (asks first), and clear the selection.
- With nothing selected, the details panel sums up the folder by sync state and shows the drive's free space.
- **Rename** (F2) selects the name without the extension, warns about invalid or reserved Windows names as you type, and asks before changing the extension. An unchanged name does nothing.
- The right-click menu also has **Open with…** (the Windows dialog) and **Copy name**.
- **Cut and paste:** Esc with nothing selected cancels a pending cut. Copying any other text also ends a cut, so a later Ctrl+V cannot move the cut items by accident. A paste is refused when two items have the same name, or when a folder would land inside itself.
- **Go to path** [*Đi tới đường dẫn*] (**Ctrl+L**, or the more menu): paste a full path or type a subfolder name. A file opens its folder with the file selected. Only places inside OneDrive.
- The kind menu also filters by sync state: online only, on this device, always kept.
- **Properties…** [*Thuộc tính…*] (**Alt+Enter**, or the item menu) opens the Windows Properties sheet.
- **New folder** suggests a free name (*Thư mục mới (2)*). Renaming keeps pinned folders, recent files and a pending cut in step. F5 on a folder that was deleted or renamed elsewhere opens its nearest parent.
- The modified column (*3 ngày trước*, *Hôm qua 09:12*) shows the exact date and time on hover; an unknown time is blank instead of 01/01/1970. In search results, a long name no longer hides the folder it is in.
- **Always keep on this device** and **Free up space** on a folder apply to that folder and everything inside it, and no longer change items of the same name elsewhere.

## 10. Arke (file explorer)

[Arke](https://github.com/Koimsurai/Arke) is a fast file explorer for Windows, written in Rust and drawn on the GPU. It is a separate program (AGPL-3.0); DevSuite finds it, downloads it and shows it inside the Arke tab.

- **Docked Arke:** in the desktop app, opening the tab starts Arke and docks its window in the tab. When Arke is already running, DevSuite docks that window instead. The bar above it has **Open folder…**, **Re-dock** (if the window is misplaced), **Pop out** (gives Arke back as a normal window, with its tabs) and **Setup** (the download and settings page below; **Back to Arke** returns). Arke is given back as a normal window when DevSuite closes. In browser mode Arke opens in its own window.

- **Finding Arke:** DevSuite looks in this order: the exe you chose, DevSuite's download folder, an installed copy (Settings › Apps), Scoop, then `PATH`. The status card shows the version, where it was found and the exe path.
- **Download:** pick a folder (default `%LOCALAPPDATA%\DevSuite\tools\Arke`) and click **Download and install** [*Tải và cài Arke*]. DevSuite fetches the latest portable `arke-<version>.exe` (x64 or ARM64) from GitHub Releases and checks it against the published SHA-256 before saving it as `arke.exe`. If the checksum is missing or does not match, the file is discarded. The same button updates a downloaded copy; installer and Scoop copies update themselves.
- **Choose exe** [*Chọn exe khác…*] points DevSuite at an `arke.exe` you already have.
- **Quick open** lists your home folders, recent Code folders, recent Git repositories and OneDrive. Click one to open it in the docked Arke.
- **In the native app** there is no setup page: download Arke or choose its exe in the WebView app, then restart the native app so it finds it.
- **Open in Arke** [*Mở trong Arke*] is also in the right-click menus of the Code explorer, OneDrive and Git changes, and on the Git toolbar. For a file, Arke opens the folder that contains it.

Arke runs one window per user: a folder opened from DevSuite becomes a new tab in it.

## 11. Toolbox [*Tiện ích*] (native app)

Small developer utilities, one page each, in the native app's sidebar. The list on the left groups the pages:

| Group | Pages |
|---|---|
| Development [*Lập trình*] | JSON, programmer calculator, code formatter, fake data, encoding and hashes, unit converter, time and generators (timestamps, cron, UUID, passwords) |
| Text [*Văn bản*] | Text tools, Unicode characters, regex tester, text compare, Markdown, CSV table |
| System [*Hệ thống*] | System monitor, log viewer, environment variables and PATH, network (IP/CIDR, DNS, port check) |
| Design [*Thiết kế*] | Colours, images, QR codes |
| Notes [*Ghi chép*] | Timers and Pomodoro, cheat sheets, notes and todos, snippets |

- **Find a page:** type in the search box at the top of the list [*Tìm tiện ích…*]. Names and descriptions match in Vietnamese or English, with or without marks. ↑ / ↓ move through the matches, Enter opens the first one, Esc clears. **Ctrl+Shift+F** puts the cursor in the search box. Results are ranked by how well they match, and words typed together without marks (for example `mahoa`) are still found. Related words work too (`password`, `compare`, `decode`). Results show each page's description; in the full list, hover a page to read it.
- **Pin a page:** hover a page and click its star, or right-click it and choose **Pin to top**; pinned pages sit at the top of the list. With no page chosen, the overview has filter chips per group and the pinned pages first.
- **Ctrl+PageUp / Ctrl+PageDown** go to the previous / next page.
- **Fold the list:** the menu button at the top right folds the list to icons. It also folds on its own when the window is narrow.
- Each page remembers its work while DevSuite runs, and saves its settings to `native-tb-<name>.json` in the data folder (for example your notes, snippets, saved colours or timers).
- Handy keys on the pages: F3 / Shift+F3 next / previous match (regex, log viewer), F7 / Shift+F7 next / previous change (text compare), Ctrl+Enter generate (fake data, time) or copy (snippets), Ctrl+N new note or snippet, Space / L / R start, lap and reset on the stopwatch.
- Timers keep running while you use another tool, and show a toast when they end.
- Many pages have a keyboard icon whose tooltip lists the page's shortcuts.

### What the pages can do

- **Markdown:** an editor with Markdown colours and a format bar (heading, bold, italic, strikethrough, code, link, quote, lists, checklist, table, rule), a live preview with synced scrolling and a draggable split (double-click resets it), a contents panel that moves both panes, word / character / line counts and reading time. Open and save `.md`, export HTML, copy HTML. The draft is kept between runs. Keys: Ctrl+O open, Ctrl+S save, Ctrl+Shift+S save as, Ctrl+Shift+C copy HTML, Ctrl+B / Ctrl+I bold / italic, Ctrl+E code, Ctrl+K link, Ctrl+Shift+X strikethrough, Ctrl+Shift+8 list, Ctrl+Shift+L checklist. **Enter** continues a bullet, numbered, task or quote line (Enter on an empty item ends the list); **Tab / Shift+Tab** nest and un-nest list items; the **H** button picks heading 1–6 or plain text. Click a checkbox in the preview to tick it in the source. Pasting a URL over selected text makes a link. Drop a `.md` file to open it, or an image to insert a link to it. Preview links to other `.md` files open them. **Ctrl+Enter** ticks or unticks the task boxes of the selected lines (making them tasks first), **Enter** after an opening ```` ``` ```` adds the closing fence, and **Alt+Shift+↑ / ↓** duplicate the selected lines. Typing `*` `_` `` ` `` `~` `"` `(` or `[` over selected text wraps it (`*` twice: bold). **Check links** [*Kiểm tra liên kết*], in the **Tools** menu with scroll sync and the word goal, lists links to missing headings and to local files or images that do not exist; click one to select it in the editor. Windows line endings are kept. When the open file is changed by another program, a bar offers **Keep my version** [*Giữ bản đang soạn*] or **Reload** (asks first), and saving over such a file asks first. Right-click a heading in the contents panel to copy a `[title](#anchor)` link to it. `file://` images that name another machine (`file://server/…`) are not loaded, so no Windows login is sent; `file://C:/…` still works. The **Insert** menu [*Chèn*] adds images from disk, tables, quotes, callouts, code blocks and footnotes. A **pasted screenshot** is saved in an `images` folder next to the document, so save the document first. The preview shows callouts (`> [!NOTE]`, with a title or foldable) and `==highlight==`, and says when an image is missing. The **Export** menu has HTML, a print version and save as.
- **JSON:** a **Compare** [*So sánh*] tab diffs the document against a second one by path (objects by key, arrays by index, `1` equals `1.0`), with a filter, a copyable report and "show in tree". **Repair JSON** [*Sửa JSON*] fixes comments, single or curly quotes, bare keys, missing or trailing commas, `True` / `None` / `NaN`, numbers such as `+1`, `.5` or `0x1F`, and unclosed brackets. Also makes Go structs and JSON Schema, and copies a path as JavaScript or Python. **Ctrl+F** searches keys and values in the tree (Enter / Shift+Enter step through the results, Esc clears). Ctrl+O opens a file, Ctrl+S saves, and generated code has a **Save…** button. Very long lines and big files go to a read-only viewer so the page stays responsive. **Merge into an array** [*Gộp thành mảng*] turns JSON Lines / NDJSON (or several JSON documents in a row) into one array, and **Array → JSON Lines** [*Mảng → JSON Lines*] does the reverse (both under **Transform** [*Biến đổi*], both undoable). The path at the cursor is shown; click it to copy. JSONPath slices take a step (`[::2]`, `[::-1]`). Repair also fixes escapes (`\x41`, a lone `\`, control characters) and digit separators (`1_000`). Tree and query result rows have **Show in editor** to put the editor cursor on that node. **Undo** and **Redo** go through up to 20 steps, and a cleared box can be put back. **Expand nested JSON strings** (under **Transform**, undoable) replaces strings that hold a JSON object or array with the value itself, at every depth. Code generation can output YAML. Recursive schemas check documents deeper than 32 levels. In a narrow pane the splitter between the stacked panes can be dragged. For CSV, **Rows from** [*Bảng lấy từ*] picks the list whose items become the rows (the longest list of objects by default). The query box offers examples from your document and the next keys; **Tab** takes the first one. UTF-16 files open.
- **Regex:** a **Per line** [*Từng dòng*] tab tests each line (contains a match, or matches the whole line), filters, and copies the matching or non-matching lines. The copy menu gives find-all code for JavaScript, Python, Go, Java, C# and PHP. **Saved patterns** keep their flags, replace template, tests and test text (the first 20 KB); saving under the same name overwrites. A button makes the Replace result the new test text, with undo, and clearing the test text can be undone. Replace has a **List** [*Liệt kê*] output: one line per match, built from the replacement (empty = the whole match). **Recently used patterns** [*Mẫu dùng gần đây*] (history button) keeps the valid patterns you used, and a button inserts the highlighted test text into the pattern with special characters escaped. **Undo load** [*Hoàn tác nạp mẫu*] brings back what a loaded pattern replaced. A search that takes long shows its time and a **Stop** link [*Dừng tìm*]. With no match, the page says which flag would give one and offers to turn it on. Click a line in the per-line list to go to it in the text.
- **Programmer calculator:** variables (`x = 5`, listed and clickable), `gcd`, `lcm`, `exp`, `hypot`, a list of functions and constants to insert, and an **IEEE-754** tab (f32 / f64, clickable bits coloured by field, exact decimal value, neighbours, ULP). Clearing history or variables asks first. Alt+1 … Alt+6 switch tabs. More functions: postfix `n!`, `fact`, `ncr`, `npr`, `cbrt`, `log2`, `trunc`, `sign`, `asin`, `acos`, `atan`, `atan2`, `deg`, `rad`, `popcnt`, and `rol` / `ror(x, n[, bits])`, with RoL / RoR buttons on the bit grid. Quantities add up: `1h 30min`, `1d 2h 3m 4.5s`, `5 MB 300 KB` (`m` after hours reads as minutes). History rows have a copy button on hover. Brackets nested deeper than 64 levels give an error. The value table has an **As text** row: the bytes as ASCII and the Unicode character with that code. **Copy the whole history** copies one `expression = result` line each; past 6 entries the history gets a filter box. The input line, `ans` and the fields of the converter and percent tabs survive a restart. Copying a result with a unit takes the full value (`1.536 KB`, not the `1.54 KB` shown). In a narrow window the tab bar scrolls sideways. **Percent:** `200 + 10%` is 220 and `10% of 200` is 20. `round(x, n)` rounds to n decimals, `log(x, base)` takes a base, and a trailing `=` is accepted. The size and time tabs read units and sums (`1.5 GB + 300 MB`, `1h 30m`).
- **Encoding and hashes:** checks the signature of an HS256 / HS384 / HS512 JWT with a secret you type (kept in memory only), HMAC with MD5, SHA-1, SHA-256, SHA-384 or SHA-512 and a MAC compare, an image preview when Base64 decodes to a picture, and a URL split into parts with a query table. Ctrl+O opens a file, Ctrl+Shift+C copies the result. Hashes include SHA-384, CRC-32 and an **SRI** row (the `integrity` value for `<script>` tags); the compare box accepts `sha256-` / `sha384-` / `sha512-` strings. Dropping a file switches to file hashing. **Copy all** [*Sao chép tất cả*] copies every hash, one `ALGO: hex` line each; Ctrl+Shift+C copies SHA-256 or the hash that matched. Base64 encode can output a `data:<mime>;base64,…` URL. Text hashes and HMAC pick line endings (Keep / LF / CRLF) so a text's hash matches the file's. Text modes open a text file into the input (Ctrl+O, the folder button or a drop; UTF-8 or UTF-16 with a BOM, up to 10 MB). Decoded bytes can be viewed as text or hex; **Copy hex** copies binary data, and results can be saved to a file. UTF-16 text (as in `powershell -EncodedCommand`) is read. The compare box accepts webhook signature headers (`sha256=…`, `t=…,v1=…`) and a whole `SHA256SUMS` file. The HMAC key can be given as Base64.
- **Time and generators:** a world clock of the cities you choose (with daylight saving, now or at the typed moment), relative and written-out inputs (`3 days ago`, `hôm qua`, `+2h`, `14:30`, `1 May 2024`, nginx log times), the ISO week, working days that skip Vietnamese public holidays (including lunar Tết and Hùng Kings' Day) with a list of them, and 5 / 10 / 20 / 50 next cron runs. **Add city…** [*Thêm thành phố…*] opens a search by name (with or without marks) or offset (`+7`, `UTC+5:30`); Enter adds the first match. The world clock has a copy-all button, and clicking an hour in the meeting planner copies that hour for every city. The converter also shows Excel dates, .NET ticks and Windows FILETIME. It also reads `@1700000000`, Discord `<t:…:R>` tags, JavaScript `Date.toString()` text and log times with comma milliseconds, and shows an HTTP date (RFC 7231) and a Discord timestamp. A bare number is shown as seconds, milliseconds, microseconds and nanoseconds; click a row to read the number in that unit. **Now** and clearing the converter reset the unit. Durations take decimals (`1.5h`, `PT1.5S`). A whole crontab line can be pasted; its command is kept. Working days can **include the last day** [*Tính cả ngày cuối*]. Times in quotes or brackets and `2:30 pm` are read.
- **Text tools:** wrap at N columns, unique lines and duplicate counts (optionally ignoring case), keep or drop the lines that match a search, and stats (distinct words, average word length, longest line, top 10 words). **Collapse spaces** [*Gộp khoảng trắng*] turns runs of spaces and tabs into one space. Drop a text file on the page to load it. Line tools keep Windows line endings. Find has an **Extract matches** [*Trích chỗ khớp*] mode with ready-made patterns (email, URL, number, IPv4, phone, date). Clear, sample, swap, a dropped file and list A/B changes can be undone (click again to redo). Ctrl+Shift+S (use the result as input) no longer replaces the input with an empty or failed result. Big inputs are counted off the UI thread. With **Ignore case and leading/trailing spaces** on, unique lines, duplicate counts and list comparison treat precomposed (NFC) and decomposed (NFD) spellings as one; distinct words and top words also count the two spellings once. Extracted matches can be listed once each. In a regex replacement, `\n`, `\t` and `$1` work. Each tool has a sample that suits it.
- **Text compare:** copy the patch of one change only (pick it with F7), reload the files from disk (F5, asks if you edited them). Keys: F7 / Shift+F7 or Alt+↓ / Alt+↑ next / previous change, Ctrl+F find in both texts, Ctrl+Shift+C copy the patch, Ctrl+S save the edited file (or the patch if no file was edited), Ctrl+Shift+V paste the clipboard into the empty side, Shift+wheel scrolls sideways. **Alt+← / Alt+→** (or the toolbar arrows) copy the selected change to the left or right side, and an opened file you edited can be saved back (marked •). UTF-16 files open. Clear, paste and opening a file keep the old text as one undo step (undo / redo button), and while comparing **Ctrl+Z / Ctrl+Y** step back and forward through all copied changes. Click a changed row to select its change; right-click to copy a line, copy the change across or copy its patch. The **Options** menu [*Tuỳ chọn*] holds what to ignore, how changes are highlighted, folding of identical lines, and **Show spaces and tabs**. Texts that differ only in line endings are reported as such. Saving over a file another program changed asks first.
- **Unicode characters:** a single hex digit looks itself up (`a` is the letter, not U+000A); byte lists that are valid UTF-8 and UTF-16 code units with surrogate pairs decode to their characters. Right-click a character in the table to remove every occurrence from the text (undoable). **Copy all** [*Sao chép tất cả*] copies every notation of a character, one `name<Tab>value` line each; long values are shown cut, and their copy button takes all of them. The length tab lists at most 12 code points per visible character (the rest as `+N`), so one huge zalgo cluster no longer freezes the page. The lookup keeps the characters you used recently, and **Enter** opens the first result of a name search.
- **Notes:** tags (chips in the editor and the list, `#tag` in the search), export a note to `.md`. Keys: Ctrl+N new note, Ctrl+F search, Ctrl+E edit / view, Ctrl+Shift+P pin / unpin, Ctrl+Shift+S export. Renaming a note updates `[[old title]]` links in other notes. A single trash item can be deleted forever (asks first). The editor shows a word count. **Ctrl+D** (or the menu) duplicates a note. While you search, the list shows the matching line of each note. In the editor, **Enter** continues lists, task lists and quotes, and **Ctrl+B / Ctrl+I** wrap the selection in bold / italic. A new note made under a tag filter gets that tag. A note titled like a Windows device name (*Con*, *Nul*, *Aux*, *Prn*, *COM1*, …) still exports: the file name gets a `_`. The undo bar stays while the pointer is on it. **↑ / ↓** pick the previous / next note. The rendered view shows tables. A note you empty goes to the trash with its earlier text. If the notes file cannot be read, the page offers to try again or to **start a new notebook** [*Bắt đầu sổ mới*]; the old file is copied aside before the first save.
- **Snippets:** nested folders with filter chips, a colour dot per language, and numbered `${1:text}` tab stops, asked for in order in the fill-in form. Star favourites (Ctrl+Shift+S or the star button) and show only them with the **★** chip. Rows have a right-click menu, and **Delete** deletes the selected snippet (asks first). The fill-in form moves on with **Enter**, and **Ctrl+Enter** copies. Each group of filters takes one row; **+N** shows the rest.
- **System monitor:** a small bar per CPU core, network and disk throughput graphs, and a process tree you can fold. The sort, view and tab are remembered. Keys: Ctrl+F find a process, ↑ / ↓ select, ← / → fold / unfold in the tree, Delete end the selected process (asks first). A read-only **Startup** [*Khởi động*] tab lists the apps that start with Windows (Run, RunOnce and the Startup folders): Ctrl+F search, Ctrl+C copy the command, F5 reload. Turn them on or off in Windows Settings. A **By app** [*Theo ứng dụng*] list adds up the processes of one program (Chrome, VS Code, Node); click it to filter the process list by that name. A listening port that a browser can reach has a button that opens it (for example `http://localhost:3000`). Hover a process name to see how long it has been running (the End process dialog says it too). Delete ends a process only when it is visible in the list. In a narrow window a pause / play button replaces the Auto switch. **F5** refreshes every tab.
- **Log viewer:** several files as tabs, bookmarks per file (a dot in the gutter and a mark on the scrollbar), saved highlight rules (regex → colour), and export of the lines shown to a new file. Keys: Ctrl+O open, Ctrl+W close the tab, Ctrl+Tab / Ctrl+Shift+Tab switch tabs, Ctrl+F filter, F3 / Shift+F3 next / previous match, Ctrl+G go to line, Ctrl+F2 bookmark the line, F2 / Shift+F2 next / previous bookmark, Ctrl+C copy the selected text or lines, Ctrl+A select all, Enter open / fold JSON, Ctrl+Home / Ctrl+End top / bottom, Ctrl+Shift+S export. A **time range** (From / To; ISO 8601, Apache, syslog or plain times) keeps the lines whose timestamp falls inside it, and a **chart** shows line counts by level over time: click a column to filter to that span, Shift+click to widen the range. An **Exclude…** [*Loại trừ…*] box hides lines that match it (text, or a regex when `.*` is on; Esc clears it). Right-click a line to filter from or up to its time, or (when filtered) to **Show this line in the whole file** [*Xem dòng này trong toàn bộ file*]. **Recent filters** [*Bộ lọc đã dùng*] keeps the last 20 filter texts with their regex switch. A button opens the file's folder. The status bar shows the time spanned by a multi-line selection. A time without a date takes the date of the stamp before it, and moves to the next day when it is more than half a day earlier than that stamp (a log that prints the date once and runs past midnight). Clearing all bookmarks takes a second click. In "only matching lines" mode the *N new lines* pill counts only new matching lines. Ctrl+End on an empty view (empty file, no match yet) starts following. A matching last line that is still being written comes with its context lines above it. Drag inside a line, or double-click a word, to **select text**; the line's menu can copy it, filter by it, exclude it or colour it. nginx and Apache access lines get a level from their status (5xx error, 4xx warning). JSON lines take their time from their time field, Unix time included. Export waits until the file has been read and filtered, so no line is missing.
- **Environment variables:** a **user PATH editor** that works on a draft: reorder (Alt+↑ / Alt+↓), add, remove (Delete), drop repeated and missing folders. Nothing is written until you have reviewed the changes and confirmed; the old value is backed up first, and only your user PATH is changed. Copy variables as PowerShell, cmd or bash, and filter PATH (Ctrl+F). The **system PATH** is shown read-only. **Export .env…** saves your user variables as a `.env` file (secret values only if you tick it). **Import .env…** shows what would be added or changed and writes only the ticked rows, after backing up those rows. Variables that change how programs start (`NODE_OPTIONS`, `LD_PRELOAD`, `GIT_SSH`, …) start unticked, with a warning. A filter button shows only the variables whose value points to a folder or file that no longer exists (for example a `JAVA_HOME` of an uninstalled JDK). The Tools list has **Copy report** [*Sao chép báo cáo*] (one line per tool: version and path) and a button per tool that finds every copy on PATH in the **Which** [*Tìm lệnh*] tab. `.env` files saved by Windows PowerShell 5.1 (UTF-16) import, `PWD` / `OLDPWD` are not masked as secrets, and only the newest 10 PATH backups are kept. Closing a changed PATH draft takes a second click. Right-click a variable for its menu, for example to copy `NAME=value`.
- **Colours:** a 50–950 shade scale, an export card (scale, harmony, saved swatches or a saved palette) as CSS, SCSS, Tailwind or JSON, to copy or save to a file, and **named palettes**. Deleting a palette or clearing all asks first. **Import from text…** finds every hex, rgb, hsl, hsv and oklch value in pasted CSS, SCSS, Tailwind or JSON, to save as a palette or as saved colours. Outside text boxes: Ctrl+V pastes a colour, Ctrl+Shift+C copies its hex code, Ctrl+Shift+S saves it. The contrast card shows the **APCA** Lc value next to the WCAG ratio. Colour codes include Android (`#AARRGGBB`), Flutter / Compose (`Color(0x…)`) and SwiftUI, and `0xAARRGGBB` can be pasted. A **GLSL** row (`vec3` / `vec4`, channels from 0 to 1) can be pasted back too. Deleting a palette, a saved colour or all saved colours offers **Undo**, and **Ctrl+Z** undoes the latest delete. **Import from text…** also reads `Color(0xAARRGGBB)`, `vec3()` / `vec4()` and `hsb()`. Disabled buttons (the eyedropper outside Windows, gradient stop limits, the palette limit) say why on hover. H, S, V and alpha can be typed. A palette can be renamed, and colours added to it or removed (up to 64).
- **Images:** an **Info** tab (camera, lens, dates, exposure, aperture, ISO, focal length, GPS, author, copyright, ICC profile; copy all), the expected file size on the Export tab, and a **Batch** tab that converts many files (pick or drop) to PNG, JPEG, WebP, BMP, GIF or ICO with a quality and a longest-side limit, with progress and Stop. Existing files are never overwritten (`name-2.ext`). Redo with Ctrl+Y or Ctrl+Shift+Z; Ctrl+Shift+C copies the image. The batch tab lists every failed file. Drag on the preview to draw the crop. Then drag inside it to move it, or an edge or corner to resize it; **Shift+drag** draws a new one, **Enter** crops and **Esc** drops it. You can also pick **Ratio…** [*Tỉ lệ…*] for the largest centred crop at that ratio. **R / Shift+R** rotate right / left. Saving adds the right extension and never replaces another file without asking. Export settings are kept. Saving or copying while colour adjustments are not applied says they are not included. While the overwrite, favicon or replace question is open, shortcuts (Ctrl+Z, R, Ctrl+S, …) do nothing, so the image about to be saved is not changed behind the dialog. Opening another image over unsaved edits offers **Save, then open…** [*Lưu rồi mở…*].
- **QR codes:** **scan** a QR code from a picture (Ctrl+O, drop, or paste with Ctrl+V), a **batch** mode that saves one code per line to a folder as PNG or SVG, a **logo** in the middle (PNG, clipboard or SVG; error correction goes to H), and a badge that shows whether the code reads back correctly. **Copy SVG code** puts the SVG on the clipboard. Wi-Fi passwords and `otpauth://` codes are never kept in the history. Batch lines can have two columns (file name, Tab, content; paste from Excel) to name each file, and **Import from file…** [*Nhập từ file…*] adds the lines of a `.txt`, `.csv` or `.tsv` file. PNG / SVG saves suggest a name from the content (for example `qr-example-com.png`), never from a secret. Scanning also takes SVG / SVGZ files (such as the SVGs this page saves), and transparent parts of a picture count as white, so a black code on a transparent PNG is found (also by **Find QR code** on the Images page). In a batch you can step through the codes, and a dropped text or CSV file joins the list. A scanned link has **Open link** [*Mở liên kết*].
- **Code formatter:** **Detect** [*Nhận dạng*] (Ctrl+Shift+F) picks the mode from the input. After Sample, Clear, Swap or opening a file replaced the input, **Undo** [*Hoàn tác*] (Ctrl+Z outside the editor) brings it back. Drop a file on the page to open it. **Detect on paste** [*Tự nhận dạng khi dán*] (on by default) picks the mode when you paste into an empty input. YAML → JSON reads several `---` documents as a list, and **List → several documents (---)** [*Mảng → nhiều tài liệu (---)*] writes a top-level list as one YAML document per item. The output header shows the size change. Disabled buttons say why on hover. **Alt+Z** (the **Wrap lines** button) turns line wrapping on or off for both panes and is saved with the options. UTF-16 files with a BOM (such as SSMS scripts) open. SQL: a `--` comment after a comma, after SELECT / SET / VALUES or after the `(` of CREATE TABLE stays on its line; PostgreSQL arrays (`a[1]`, `ARRAY['a', 'b']`, `a[1:2]`) get no added spaces or line breaks. HTML wraps only at its own spaces and never changes the text. File and text buttons sit in the pane headers, and options that do not fit move into a menu. SQL procedures (`BEGIN`, `IF`, `LOOP`, `CASE`) are indented, and `DELIMITER`, `GO` and `COPY` data are kept. YAML → JSON reads anchors, aliases and `<<` merges.
- **Fake data:** a **Character pattern** [*Mẫu ký tự*] column: `#` digit, `@` lower case, `^` upper case, `*` letter or digit, `\` keeps the next character (for example `ORD-####-^^`). Ctrl+Z undoes loading a preset, deleting a column or clearing all columns. New **Gender** [*Giới tính*] and **Username** [*Tên đăng nhập*] columns match the person in the same row. Right-click a preview cell to copy it or its row as TSV. A new **From columns** column type: `{column}` inserts that column's value from the same row, `{#}` is the row number, and `{{` / `}}` write braces (for example `{Họ} {Tên} <{Email}>`). Date-time columns can be written as Unix seconds or milliseconds. A "to" bound given as `HH:MM` includes that whole minute. Duplicate column names are compared ignoring case, for Vietnamese letters too (`Tên` and `TÊN`). **From CREATE TABLE, JSON, CSV…** [*Từ CREATE TABLE, JSON, CSV…*] makes the columns from a pasted table definition, JSON object or CSV header. When columns are wrong, the result pane lists them; click one to go to it.
- **Unit converter:** Alt+↑ / Alt+↓ step through the categories. The quick box adds up several quantities of one kind (`5 ft 11 in to cm`, `1 h 30 min in min`, `2 lb 3 oz`), and Esc clears it. A new **Power** category: mW, W, kW, MW, hp, PS/CV, BTU/h, kcal/h, ft·lbf/s (quick box: `150 CV to kW`). The quick box has a swap button, **Ctrl+Enter** pins the result, and the copy button copies the number (hold **Shift** to include the unit). A result past the floating-point range is an error, and a temperature below absolute zero gets a warning. Units include EB / EiB, micrograms, carats, and *chỉ* and *lượng* of gold.
- **Network:** links without a host (`mailto:`, `tel:`, `file:`, `javascript:`) are read correctly, and replacing or clearing the merge list can be undone. Tabs switch with **Alt+1 … Alt+7**. The IP / CIDR tab has a **VLSM** planner [*Chia theo số host (VLSM)*]: type host counts (for example `50, 20, 10`) to get subnets sized for them, copyable as TSV, and a button copies the whole detail card as text. In the merge list, a line starting with `!` excludes that network (for example `0.0.0.0/0` then `!10.0.0.0/8` for a VPN AllowedIPs list), and entries that lie inside another or repeat are listed. The URL tab shows the real host when a `\` hides it (`https://good.com\@evil.com`) and **Clean link** [*Link sạch*] copies the link without `utm_*`, `fbclid`, `gclid` and similar parameters. The port check counts errors and copies all results as TSV. Esc clears the HTTP code search. Each address in a DNS result has an **Open in CIDR calculator** button. A `://` after a path, query, `@` or `\` (`a.com/?next=https://b`) is no longer taken for the scheme, and the DNS and port fields read `\` as `/` like the URL tab, so `good.com\@evil.com` is checked as `good.com`. With a short wait, Windows shows a closed port as timed out; choose 3 s to tell a closed port from a filtered one. *This PC* can be copied as text.
- **Timers:** in Pomodoro, **S** skips the current phase, and auto-start is set separately for breaks and for work. Running countdowns and Pomodoro show when they will end (*Xong lúc HH:MM*), and the countdown list can pause or resume all. Countdowns and the Pomodoro in progress survive a restart; one that ended while the app was closed says so, and a repeating one counts the missed rounds. `@14:30` or `lúc 14h30` counts down to that clock time (also in presets). Deleting a countdown that was started takes a second click. **Run again**, **Off**, or turning repeat on for a finished countdown starts the round count over. Adding a minute to a countdown changes only the current round. The stopwatch shows the average, fastest and slowest lap.
- **Cheat sheets:** right-click an entry to copy it, star it, or copy a built-in one into your own sheet to edit. **F2** edits and **Delete** deletes your selected entry. Your entries can be exported and imported as JSON. A **Recent** [*Gần đây*] list keeps the entries you copied. If the data file cannot be read, a banner says changes are not saved and offers **Reload** (entries added meanwhile are kept) or **Overwrite** (the old file is copied aside first). **Shift+Enter** (or Shift+click) fills in the `<…>` blanks of an entry, then copies it. While you search, click a sheet to see only its results.
- **CSV table** [*Bảng CSV*]: open, edit and filter CSV / TSV, and convert to JSON, SQL, Markdown or HTML. **Ctrl+S** saves back to the file (keeping its delimiter, line endings and BOM) and **Ctrl+Shift+S** saves as. Select a block with Shift+arrows, Shift+click, a mouse drag or Ctrl+A; Ctrl+C / Ctrl+X copy or cut it as TSV, Delete clears it, and the status bar shows its sum and average. Ctrl+Y redoes, **Ctrl+H** finds and replaces in the shown rows, and Ctrl+arrow jumps to the edge of the table. **Ctrl+D** fills down (copies the selection's first row, or the row above, into the rows below). Files that are not UTF-8 are read as Windows-1258 (Vietnamese) or Windows-1252; the **Encoding** [*Bảng mã*] choice in the Source text tab changes it, and saving writes UTF-8 with a BOM. Column stats list the most frequent values (click to filter). The header menu copies the column's distinct shown values as an SQL `IN (…)` list. Hover a cell drawn cut short to see its full text. Ctrl+V into a table with headers but no rows adds the rows. The cell menu has **Hide rows with this value** (adds a `!=` filter for that value on the column). The `=`, `!=`, `>`, … filters compare ids longer than 18 digits exactly (order or card numbers), so they no longer match neighbouring ids. A file refused as too big stays in the recent list. **Ctrl+G** goes to a row by number. **Ctrl+Space / Shift+Space** select the column / row, dragging the row numbers selects rows, and **#** selects everything. **Insert**, **Delete** and **Clean up** are menus. Saving over a file another program changed asks first.

**Also:** JSON remembers the opened file: **Ctrl+S** writes to it and **Ctrl+Shift+S** saves to another one. Table sorts by several columns with **Shift+click** on the headers. The log viewer opens `.gz`. Images can cover or pixelate the selected area. Environment can add, edit or delete one user variable, with a review step and a backup file. Tasks can repeat every day, working day, week or month.

## 12. Gõ Việt (native app)

A Vietnamese input method for every app on the PC, with a page of its own in the sidebar.

- **Kiểu gõ:** Telex or VNI. **Đặt dấu:** modern (*hoà, thuý*) or classic (*hòa, thúy*) tone place. **Spell check** [*Kiểm tra chính tả*] leaves words that cannot be Vietnamese as typed, so English words stay intact.
- Switch Vietnamese / English with **Ctrl+Shift** (press and release on its own) or **Alt+Z**, or click the V / E icon in the tray (right-click for its menu). Type a mark key twice to undo the mark (`ass` → `as`); `z` (Telex) or `0` (VNI) removes the tone.
- Excluded apps, and on/off remembered per app.
- **Abbreviations** [*Từ tắt*]: one word, replaced as you type. **Ctrl+F** searches them, Esc clears the search. Rows with a problem (empty, containing a space, or a repeat of an earlier one) are marked. **Delete all** needs a second click. The option *follow capitals* [*Theo chữ hoa khi gõ*] (off by default) makes `Vn` give *Việt Nam* and `VN` give *VIỆT NAM*.
- **Words kept as typed** [*Từ luôn giữ nguyên*]: English words whose keys spell a Vietnamese syllable (`test` would give *tét*) go back to the keys you typed when the word ends. Add your own words, or press **Add common code words** [*Thêm từ lập trình hay gặp*].
- Marks may be typed late in the word: `vietej` gives *việt* and `motoj` gives *một*. `sddt` gives *sđt* and `HDDND` gives *HĐND*. After Space, **Backspace** goes back into the word before, and you can go on typing it.
- **Engine simulation** [*Mô phỏng bộ máy*]: type keys and see the text the input method would produce with the current settings (abbreviations included, when they are on), for example `Vieejt` → *Việt*. Keys typed there are not changed by the hook while DevSuite's window has focus.
- A card shows the keys of Telex, VNI and VIQR. Live examples show the effect of the tone place and spell check options.
- **Converter:** Telex or VNI keys to marked text, **Unicode → VIQR** (`Việt Nam` → `Vie^.t Nam`) and **VIQR → Unicode**. Two buttons convert between letters with separate accent marks and single precomposed letters (*Tổ hợp → dựng sẵn* / *Dựng sẵn → tổ hợp*); **Undo** [*Hoàn tác*] reverts the last conversion. **Dấu kiểu mới** / **Dấu kiểu cũ** move tone marks in a text to the modern or classic place (*hòa* → *hoà* and back); non-Vietnamese words stay as they are.
- Keys sent by other programs (password managers, remote or on-screen keyboards) end the word being typed, so the input method never deletes text it did not type. Digits stick to the word and do not expand abbreviations (`ko1` stays `ko1`).
- **Abbreviations, more:** an abbreviation still expands when its letters are mark keys: `sw` works although the screen shows *sư*, and an abbreviation written `đc` is found when you type `ddc`. Line breaks and tabs in the replacement are sent as the Enter and Tab keys. `{date}`, `{time}`, `{year}` and `{weekday}` in the replacement are filled in when it expands. Rows that can never expand (punctuation, or digits with Telex) are flagged.
- **Abbreviations, more again:** deleting one row or all rows offers **Undo** [*Hoàn tác*] for 20 seconds while the list is unchanged. **Add abbreviation** [*Thêm từ tắt*] for an abbreviation that already exists with other text shows the old text and needs a second click to replace it; the button is disabled while the key is empty. A search typed without marks finds marked words (`viet` finds *Việt Nam*). Esc clears the abbreviation search and the app search.
- The status card shows the app you typed in last, with a one-click button to exclude it (or take it back); Windows shell processes are not offered.
- On a narrow page the cards stack in one column and the key chart shows only the method in use.
- Backspace in capitals, or with the classic tone place, no longer freezes the word being typed (later keys used to come out as plain letters with no marks). Unicode ⇄ VIQR keeps a `đ` inside a word and words with a second tone mark.
- If another Vietnamese input method is running, the page says so and names its process: stop one of the two.

---

## Where data is stored

Everything is in `%APPDATA%\DevSuite`:

| Folder | Contents |
|---|---|
| `relay\` | API collections, environments and history, plus DevSuite's local Relay account |
| `linux\` | Servers (`hosts.json`, with DPAPI-encrypted secrets) and pinned host keys (`known_hosts.json`) |
| `arke.json` | The Arke exe and download folder you chose |
| `native-*.json` | Native app settings, for example `native-toolbox.json`, `native-tb-<name>.json` (Toolbox pages) and `native-themes.json` (custom themes) |
| (WebView storage) | UI settings, recent folders, review comments and the Mermaid draft |

Database connections are stored by Strata in its own folder.

A native settings file that could not be read is kept next to itself as `<name>.bad-<time>` (see *If a settings file is damaged* at the top).

## Upgrading and uninstalling

- To upgrade, run the new installer over the old version. Your choice of shortcuts is kept.
- If DevSuite is running, setup and uninstall ask first and then close it normally.
- To uninstall, use Windows Settings › Apps. The uninstaller asks whether to delete your data as well: `%APPDATA%\DevSuite` and `%LOCALAPPDATA%\dev.devsuite.app`. The default answer is **No**. A silent uninstall keeps all data.

## Troubleshooting

| Problem | Fix |
|---|---|
| Window is blank | Install the Microsoft Edge WebView2 Runtime. |
| Git tool says git not found | Install Git for Windows and make sure `git` is on `PATH`. |
| SSH: "host key changed" | The server was reinstalled or something is intercepting the connection. If you trust the change, remove that host's entry from `known_hosts.json`. |
| Services tab is empty | The server does not use systemd (for example Alpine or a container). Use **Run command** or **Logs** with a file. |
| OneDrive state does not change | The OneDrive app must be running and signed in. "Free up space" on a file that is open in another app waits until it is closed. |
| Arke download fails | DevSuite needs to reach github.com. A "SHA-256 mismatch" means the file was changed on the way; nothing is installed. |
| A red banner says the settings file could not be read (native app) | `native.json` was damaged and was copied to `native.json.bad-<time>`. Fix or restore the file and click **Reload**, or click **Overwrite** to keep the current settings. |
| Browser mode | Run `devsuite-web.exe` and open the printed address. File dialogs then become simple path prompts. |
