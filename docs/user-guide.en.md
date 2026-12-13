# DevSuite user guide

**English** · [Tiếng Việt](user-guide.vi.md)

DevSuite puts ten developer tools in one window, plus a launcher for the Arke file explorer. Pick a tool in the left sidebar or press its shortcut. The moon button at the bottom switches between dark and light themes.

| Shortcut | Tool | Shortcut | Tool |
|---|---|---|---|
| Ctrl+1 | Database | Ctrl+6 | Calendar |
| Ctrl+2 | API | Ctrl+7 | Mermaid |
| Ctrl+3 | Code | Ctrl+8 | Linux |
| Ctrl+4 | Git | Ctrl+9 | OneDrive |
| Ctrl+5 | Terminal | Ctrl+0 | Arke |

The Notepad tab is gone: Code does its job (see section 3). Drafts you had in Notepad were moved into Code as unsaved tabs the first time this version started.

**Appearance:** DevSuite starts with a white background. Click the moon button at the bottom of the sidebar to pick a background: White, Paper (warm), Mist (soft blue), Mint, Rose, Dark, Midnight (navy), Graphite (black), or **Auto** to follow Windows' light/dark setting.

> **Note:** DevSuite's own screens (Code, Git, Terminal, Calendar, Mermaid, Linux, OneDrive) are labelled in Vietnamese. This guide uses English names and gives the Vietnamese label in brackets where it helps, for example **Issues** [*Vấn đề*].

Every tool keeps its state while you switch: open files, terminal sessions, query tabs and review notes are still there when you come back.

**A tool in its own window (native app):** right-click a tool in the sidebar and choose **Open in its own window** [*Mở trong cửa sổ riêng*], pick *Own window: open …* [*Cửa sổ riêng: mở …*] in the command palette (Ctrl+K), or press **Ctrl+Alt+P** for the tool in front. Every tool except Calendar and Arke can do this.

- The main window then shows the next tool. If you select the popped-out tool there, it says where the tool went, with **Go to that window** [*Đến cửa sổ đó*] and **Back to the main window** [*Đưa về cửa sổ chính*].
- The thin bar on top of the own window has a pin button (**Always on top** [*Luôn ở trên cùng*]) and a button that brings the tool back. Ctrl+Alt+P in that window, or closing it, also brings it back.
- A popped-out tool cannot be one side of the split view.
- Own windows open again on the next start, at the place and size they had.
- Ctrl+Alt+L locks DevSuite from an own window too. While DevSuite is locked, own windows are hidden; they come back after unlocking.

---

## 1. Database (Navicat-style)

The Database tool is Strata DB Studio. It supports MySQL/MariaDB, PostgreSQL, SQLite, SQL Server, MongoDB, Redis and Elasticsearch/OpenSearch.

1. Click **New connection**, pick the engine and enter host, port, user and password. You can also connect through an SSH tunnel.
2. Click **Test**, then **Save**.
3. Double-click the connection to open it. Expand databases, tables, collections or indices in the tree.
4. Open a **query tab** to run SQL, Mongo shell commands, Redis commands or Elasticsearch DSL queries. Results show in a grid that you can edit, filter and export.
5. **Reload and auto reload:** a table tab and a query tab have a **Reload** button (F5 in a table) and an **Auto** list: off, 5 s, 10 s, 30 s, 1 min or 5 min. Auto reload pauses while you have unsaved edits or a dialog open, and in a query tab it only runs read-only queries (SELECT, SHOW, find, GET…). The choice is kept per tab.
6. **Duplicate:** right-click a table and choose **Duplicate table…** (collection, index or key for MongoDB, Elasticsearch and Redis), give the new name and pick **Structure and data** or **Structure only**. Right-click a database and choose **Duplicate database…** to copy a whole MySQL, PostgreSQL, MongoDB or SQLite database. MySQL uses `CREATE TABLE … LIKE`, PostgreSQL copies with `CREATE DATABASE … TEMPLATE` (nobody else may be connected to the source), SQLite writes a copy of the file next to it, and MongoDB copies in the background.

**Elasticsearch:** enter the HTTP address (for example `http://localhost:9200`) and the user and password if security is on. Indices show in the tree. You can open documents in the grid or run `GET /index/_search` style requests in the query tab.

**In the native app:**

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

- Query history shows how long each run took and how many rows it returned, or its error.
- **Elasticsearch, more:**
  - The search page has a **query builder** (Ctrl+B): rows of field, operator and value joined by AND or OR. The bool query is shown before it is applied; you can copy it or open it in the Console (it is not run there).
  - **Saved searches** per connection. Deleting one takes a second click.
  - **Overview** and **Nodes** can refresh on their own at an interval you pick (read-only requests), and show the time of the last update.
  - The mapping tree shows field types. Click a field to copy its path; right-click to copy the path or type, or to send the field to the query builder.
  - The document pane can copy the `GET` request of the document.

Connections are shared with the standalone Strata app.

## 2. API (Postman-style)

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
  | Ctrl+D | Duplicate the tab |
  | Ctrl+Tab / Ctrl+Shift+Tab, Ctrl+PageDown / Ctrl+PageUp | Next / previous tab |
  | Ctrl+L | Go to the URL box |
  | F3 / Shift+F3 | Next / previous match when searching the response |

## 3. Code (VS Code-style)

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

### Comparing changes (WebStorm-style diff viewer)

Every diff in the Git tool opens in a side-by-side comparison like WebStorm's **Show Diff**. This includes Review, Local Changes, commit details and file history.

- The **old version is on the left and the new one on the right**, with syntax highlighting and word-level changes.
  - The titles above each side say which version it is: merge base, commit, *Index (staged)* or *Working tree*.
  - Lines that do not exist on one side are hatched.
- **F7 / Shift+F7** (or **▼ / ▲**) jumps to the next or previous change. The counter shows *Change 2/5* [*Thay đổi 2/5*].
- **Two panes / One column** [*Hai bên / Một cột*] switches between side-by-side and inline layout.
- **Ignore whitespace** [*Bỏ qua khoảng trắng*] hides changes that are only indentation or trailing spaces.
- **Collapse unchanged** [*Thu gọn đoạn không đổi*] folds the parts that did not change.
- **The working-tree side can be edited.** Fix a line right in the diff, as in WebStorm. Ctrl+S saves. Edits are also saved automatically when you open another file.
- In Review, issues are highlighted on their line with the message at the end of the line, a coloured dot in the gutter and a mark on the scrollbar. Comments appear as blocks under their line. To add one, click a line number or right-click → *Add review comment*.
- **Compare / Git diff** [*So sánh / Diff git*] in the file header switches to the classic unified git diff. Use it to stage or discard single hunks. The choice is remembered.

### Analyze code before commit

Like WebStorm's commit dialog, the **Analyze code** [*Phân tích code*] box under the commit message is ticked by default. When you press **Commit**, DevSuite checks only the **staged** lines with the same rules as Review: secrets, `debugger`, `console.log`, conflict markers, new TODOs and so on. If something is found, a dialog lists it with file, line and code. You can **Cancel**, **Review it** (opens Review of your working tree), or **Commit anyway**.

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

- **Asks first:** push (from the toolbar, a branch, a tag or all tags), pull with rebase, and checkout of a commit (detached), cherry-pick and revert from the graph. The push dialog says where the commits go and how many there are.
- The history search understands `author:name` and `path:part` (only commits that touch that path, on every branch, any case).
- Hover a branch to see how far it is ahead of or behind HEAD.
- A repository that cannot be read shows the error with **Retry** instead of loading forever.
- The keyboard button on the toolbar lists the shortcuts. Apart from Ctrl+F they do nothing while you type in a text field.

  | Keys | Action |
  |---|---|
  | Ctrl+F | Search commits (`author:`, `path:`) |
  | F5 | Refresh |
  | ↑ ↓ PgUp PgDn Home End | Move through the commit graph |
  | Ctrl+click | Compare the clicked commit with the selected one |
  | Ctrl+Shift+U | Uncommitted changes |
  | Ctrl+Enter | Commit (while typing the message) |
  | Ctrl+Shift+F | Fetch |
  | Ctrl+Shift+L | Pull (fast-forward only) |
  | Ctrl+Shift+P | Push (asks first) |
  | Ctrl+Shift+S | Stash (asks first) |
  | Ctrl+B | New branch at HEAD |
  | Ctrl+Shift+T | New tag at HEAD |
  | Esc | Close the viewer / clear the search box |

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
- The info button on the tab bar lists the keys: Ctrl+Shift+T new tab, Ctrl+Shift+W close, Ctrl+= / Ctrl+- / Ctrl+0 font size, Ctrl+Shift+F find, Ctrl+Shift+P saved commands, Ctrl+Shift+↑ / ↓ jump between commands, Alt+Shift+D split, Ctrl+click opens a link.
- **AI agents:** the buttons on the right of the tab bar open **Claude Code**, **Codex**, **Gemini CLI**, **Copilot CLI**, **Qwen Code** or **OpenCode** in a new tab, in the current tab's folder (right-click a button to pick another folder). A dimmed button means that CLI is not installed: clicking it opens a PowerShell tab with the install command typed in (for example `npm install -g @anthropic-ai/claude-code`) so you can review it and press Enter. **↻** checks again after installing.

## 6. Calendar

The tab shows **Google Calendar**, **Google Tasks** and **Google Keep** (notes) right inside DevSuite. Pick one with the buttons at the top.

- Sign in to Google the first time. The sign-in is kept, so next time the pages open signed in.
- **Reload** reloads the page, **Home** goes back to its start page, and **Open in window** opens it in a separate window.
- While a DevSuite menu or dialog is open, the page steps aside and comes back when it closes.
- In browser mode (devsuite-web) the tab shows Google's embed view of a calendar instead.

**In the native app:**

- The header shows today's date with its **Vietnamese lunar date** (worked out on your PC, for UTC+7). Click it for a month of solar and lunar days; click a day to open it in Google Calendar.
- On the Calendar page, a view switcher (day, week, month, schedule) and a **New event** [*Sự kiện mới*] button.
- The keyboard button lists the keys. While DevSuite has the keyboard (a click in the Google page takes it away): **R** or **F5** reload, **D / W / M / A** day, week, month or schedule view, **T** today, **N** or **C** new event. Ctrl+= / Ctrl+− / Ctrl+0 zoom the page even while the page has the keyboard. Click in the page to type there; Google's own shortcuts then work.
- In a narrow window the buttons show only their icons.

## 7. Mermaid

A diagram editor: write Mermaid code on the left and see the diagram on the right as you type.

- **Templates ▾** offers flowchart, sequence, class, state, ER, Gantt, pie, mindmap, Git graph, timeline and architecture diagrams.
- **New / Open… / Save / Save as…** work with `.mmd` files. Ctrl+S saves.
- Zoom with **− / +**, Ctrl+wheel, **Fit** or **1:1**. Drag the splitter to resize the panels.
- **Copy SVG**, **Export SVG** and **Export PNG** (2× resolution, on the theme background).
- Syntax errors show under the diagram, and the last good diagram stays visible.
- Mermaid diagrams also render in Markdown previews in Code, and `.mmd` files from Code or OneDrive open here.
- **In the native app:** **Ctrl+F** / **Ctrl+H** open a find bar over the editor (match highlights, match case, previous / next, replace, replace all). A **recent files** menu lists the `.mmd` files you opened or saved. The editor and preview can sit side by side or stacked, each with its own splitter. The error banner shows the line and column; click it to jump there. The samples menu has a filter box.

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
- The saved commands / history menu has a filter. The line under the output says how long the command took and on which server.
- **F5** refreshes. **Ctrl+F** goes to the open tab's filter, or to the server search.
- Right-click a process to copy its command line or PID.
- Lists say so when nothing matches, and a list that fails to load offers a retry.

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

## 10. Arke (file explorer)

[Arke](https://github.com/Koimsurai/Arke) is a fast file explorer for Windows, written in Rust and drawn on the GPU. It is a separate program (AGPL-3.0); DevSuite finds it, downloads it and shows it inside the Arke tab.

- **Docked Arke:** in the desktop app, opening the tab starts Arke and docks its window in the tab. When Arke is already running, DevSuite docks that window instead. The bar above it has **Open folder…**, **Re-dock** (if the window is misplaced), **Pop out** (gives Arke back as a normal window, with its tabs) and **Setup** (the download and settings page below; **Back to Arke** returns). Arke is given back as a normal window when DevSuite closes. In browser mode Arke opens in its own window.

- **Finding Arke:** DevSuite looks in this order: the exe you chose, DevSuite's download folder, an installed copy (Settings › Apps), Scoop, then `PATH`. The status card shows the version, where it was found and the exe path.
- **Download:** pick a folder (default `%LOCALAPPDATA%\DevSuite\tools\Arke`) and click **Download and install** [*Tải và cài Arke*]. DevSuite fetches the latest portable `arke-<version>.exe` (x64 or ARM64) from GitHub Releases and checks it against the published SHA-256 before saving it as `arke.exe`. If the checksum is missing or does not match, the file is discarded. The same button updates a downloaded copy; installer and Scoop copies update themselves.
- **Choose exe** [*Chọn exe khác…*] points DevSuite at an `arke.exe` you already have.
- **Quick open** lists your home folders, recent Code folders, recent Git repositories and OneDrive. Click one to open it in the docked Arke.
- **Open in Arke** [*Mở trong Arke*] is also in the right-click menus of the Code explorer, OneDrive and Git changes, and on the Git toolbar. For a file, Arke opens the folder that contains it.

Arke runs one window per user: a folder opened from DevSuite becomes a new tab in it.

## 11. Toolbox [*Tiện ích*] (native app)

Small developer utilities, one page each, in the native app's sidebar. The list on the left groups the pages:

| Group | Pages |
|---|---|
| Development [*Lập trình*] | JSON, programmer calculator, code formatter, fake data, encoding and hashes, unit converter, time and generators (timestamps, cron, UUID, passwords) |
| Text [*Văn bản*] | Text tools, Unicode characters, regex tester, text compare, Markdown |
| System [*Hệ thống*] | System monitor, log viewer, environment variables and PATH, network (IP/CIDR, DNS, port check) |
| Design [*Thiết kế*] | Colours, images, QR codes |
| Notes [*Ghi chép*] | Timers and Pomodoro, cheat sheets, notes and todos, snippets |

- **Find a page:** type in the search box at the top of the list [*Tìm tiện ích…*]. Names and descriptions match in Vietnamese or English, with or without marks. ↑ / ↓ move through the matches, Enter opens the first one, Esc clears.
- **Ctrl+PageUp / Ctrl+PageDown** go to the previous / next page.
- **Fold the list:** the menu button at the top right folds the list to icons. It also folds on its own when the window is narrow.
- Each page remembers its work while DevSuite runs, and saves its settings to `native-tb-<name>.json` in the data folder (for example your notes, snippets, saved colours or timers).
- Handy keys on the pages: F3 / Shift+F3 next / previous match (regex, log viewer), F7 / Shift+F7 next / previous change (text compare), Ctrl+Enter generate (fake data, time) or copy (snippets), Ctrl+N new note or snippet, Space / L / R start, lap and reset on the stopwatch.
- Timers keep running while you use another tool, and show a toast when they end.

### What the pages can do

- **Markdown** (new page): an editor with Markdown colours and a format bar (heading, bold, italic, strikethrough, code, link, quote, lists, checklist, table, rule), a live preview with synced scrolling and a draggable split (double-click resets it), a contents panel that moves both panes, word / character / line counts and reading time. Open and save `.md`, export HTML, copy HTML. The draft is kept between runs. Keys: Ctrl+O open, Ctrl+S save, Ctrl+Shift+S save as, Ctrl+Shift+C copy HTML, Ctrl+B / Ctrl+I bold / italic, Ctrl+E code, Ctrl+K link, Ctrl+Shift+X strikethrough, Ctrl+Shift+8 list, Ctrl+Shift+L checklist.
- **JSON:** a **Compare** [*So sánh*] tab diffs the document against a second one by path (objects by key, arrays by index, `1` equals `1.0`), with a filter, a copyable report and "show in tree". **Repair JSON** [*Sửa JSON*] fixes comments, single or curly quotes, bare keys, missing or trailing commas, `True` / `None` / `NaN`, numbers such as `+1`, `.5` or `0x1F`, and unclosed brackets. Also makes Go structs and JSON Schema, and copies a path as JavaScript or Python.
- **Regex:** a **Line by line** [*Từng dòng*] tab tests each line (contains a match, or matches the whole line), filters, and copies the matching or non-matching lines. The copy menu gives find-all code for JavaScript, Python, Go, Java, C# and PHP. **Saved patterns** keep their flags and replace template.
- **Programmer calculator:** variables (`x = 5`, listed and clickable), `gcd`, `lcm`, `exp`, `hypot`, a list of functions and constants to insert, and an **IEEE-754** tab (f32 / f64, clickable bits coloured by field, exact decimal value, neighbours, ULP). Clearing history or variables asks first. Alt+1 … Alt+5 switch tabs.
- **Encoding and hashes:** checks the signature of an HS256 / HS384 / HS512 JWT with a secret you type (kept in memory only), HMAC with MD5, SHA-1, SHA-256, SHA-384 or SHA-512 and a MAC compare, an image preview when Base64 decodes to a picture, and a URL split into parts with a query table. Ctrl+O opens a file, Ctrl+Shift+C copies the result.
- **Time and generators:** a world clock of the cities you choose (with daylight saving, now or at the typed moment), relative and written-out inputs (`3 days ago`, `hôm qua`, `+2h`, `14:30`, `1 May 2024`, nginx log times), the ISO week, working days that skip Vietnamese public holidays (including lunar Tết and Hùng Kings' Day) with a list of them, and 5 / 10 / 20 / 50 next cron runs.
- **Text tools:** wrap at N columns, unique lines and duplicate counts (optionally ignoring case), keep or drop the lines that match a search, and stats (distinct words, average word length, longest line, top 10 words).
- **Text compare:** copy the patch of one change only (pick it with F7), reload the files from disk (F5, asks if you edited them). Keys: F7 / Shift+F7 or Alt+↓ / Alt+↑ next / previous change, Ctrl+Shift+C copy the patch, Ctrl+S save the patch, Shift+wheel scrolls sideways.
- **Notes:** tags (chips in the editor and the list, `#tag` in the search), export a note to `.md`. Keys: Ctrl+N new note, Ctrl+F search, Ctrl+E edit / view, Ctrl+Shift+P pin / unpin, Ctrl+Shift+S export.
- **Snippets:** nested folders with filter chips, a colour dot per language, and VS Code style `${1:text}` tab stops, asked for in order in the fill-in form.
- **System monitor:** a small bar per CPU core, network and disk throughput graphs, and a process tree you can fold. The sort, view and tab are remembered. Keys: Ctrl+F find a process, ↑ / ↓ select, ← / → fold / unfold in the tree, Delete end the selected process (asks first).
- **Log viewer:** several files as tabs, bookmarks per file (a dot in the gutter and a mark on the scrollbar), saved highlight rules (regex → colour), and export of the lines shown to a new file. Keys: Ctrl+O open, Ctrl+W close the tab, Ctrl+Tab / Ctrl+Shift+Tab switch tabs, Ctrl+F filter, F3 / Shift+F3 next / previous match, Ctrl+G go to line, Ctrl+F2 bookmark the line, F2 / Shift+F2 next / previous bookmark, Ctrl+C copy the selected lines, Ctrl+A select all, Enter open / fold JSON, Ctrl+Home / Ctrl+End top / bottom, Ctrl+Shift+S export.
- **Environment variables:** a **user PATH editor** that works on a draft: reorder (Alt+↑ / Alt+↓), add, remove (Delete), drop repeated and missing folders. Nothing is written until you have reviewed the changes and confirmed; the old value is backed up first, and only your user PATH is changed. Copy variables as PowerShell, cmd or bash, and filter PATH (Ctrl+F).
- **Colours:** a 50–950 shade scale, an export card (scale, harmony, saved swatches or a saved palette) as CSS, SCSS, Tailwind or JSON, to copy or save to a file, and **named palettes**. Deleting a palette or clearing all asks first.
- **Images:** an **Info** tab (camera, lens, dates, exposure, aperture, ISO, focal length, GPS, author, copyright, ICC profile; copy all), the expected file size on the Export tab, and a **Batch** tab that converts many files (pick or drop) to PNG, JPEG, WebP, BMP, GIF or ICO with a quality and a longest-side limit, with progress and Stop. Existing files are never overwritten (`name-2.ext`).
- **QR codes:** **scan** a QR code from a picture (Ctrl+O, drop, or paste with Ctrl+V), a **batch** mode that saves one code per line to a folder as PNG or SVG, a **logo** in the middle (PNG, clipboard or SVG; error correction goes to H), and a badge that shows whether the code reads back correctly.

## 12. Gõ Việt (native app)

A Vietnamese input method for every app on the PC, with a page of its own in the sidebar.

- **Kiểu gõ:** Telex or VNI. **Đặt dấu:** modern (*hoà, thuý*) or classic (*hòa, thúy*) tone place. **Spell check** [*Kiểm tra chính tả*] leaves words that cannot be Vietnamese as typed, so English words stay intact.
- Switch Vietnamese / English with **Ctrl+Shift** (press and release on its own) or **Alt+Z**, or click the V / E icon in the tray (right-click for its menu). Type a mark key twice to undo the mark (`ass` → `as`); `z` (Telex) or `0` (VNI) removes the tone.
- Excluded apps, and on/off remembered per app.
- **Abbreviations** [*Từ tắt*]: one word, replaced as you type. **Ctrl+F** searches them, Esc clears the search. Rows with a problem (empty, containing a space, or a repeat of an earlier one) are marked. **Delete all** needs a second click. The option *follow capitals* [*Theo chữ hoa khi gõ*] (off by default) makes `Vn` give *Việt Nam* and `VN` give *VIỆT NAM*.
- **Engine simulator** [*Mô phỏng bộ máy*]: type keys and see the text the input method would produce with the current settings (abbreviations not included), for example `Vieejt` → *Việt*. Keys typed there are not changed by the hook while DevSuite's window has focus.
- A card shows the keys of Telex, VNI and VIQR. Live examples show the effect of the tone place and spell check options.
- **Converter:** Telex or VNI keys to marked text, **Unicode → VIQR** (`Việt Nam` → `Vie^.t Nam`) and **VIQR → Unicode**.
- If another Vietnamese input method is running, the page says so: stop one of the two.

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

The uninstaller asks whether to delete `%APPDATA%\DevSuite`.

## Troubleshooting

| Problem | Fix |
|---|---|
| Window is blank | Install the Microsoft Edge WebView2 Runtime. |
| Git tool says git not found | Install Git for Windows and make sure `git` is on `PATH`. |
| SSH: "host key changed" | The server was reinstalled or something is intercepting the connection. If you trust the change, remove that host's entry from `known_hosts.json`. |
| Services tab is empty | The server does not use systemd (for example Alpine or a container). Use **Run command** or **Logs** with a file. |
| OneDrive state does not change | The OneDrive app must be running and signed in. "Free up space" on a file that is open in another app waits until it is closed. |
| Arke download fails | DevSuite needs to reach github.com. A "SHA-256 mismatch" means the file was changed on the way; nothing is installed. |
| Browser mode | Run `devsuite-web.exe` and open the printed address. File dialogs then become simple path prompts. |
