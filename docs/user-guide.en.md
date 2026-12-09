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

Connections are shared with the standalone Strata app.

## 2. API (Postman-style)

The API tool is Relay. It opens already signed in, so there is no login screen. DevSuite keeps its own local account.

- Create **collections** and **requests**. Each request has a method, URL, params, headers, body and auth.
- Use **environments** with `{{variable}}` placeholders.
- Send a request with **Ctrl+Enter**. The response panel shows status, time, size, headers and a formatted body.
- History, import from cURL/Postman collections and code snippets are in the side menus.
- **Paste a cURL command** straight into the URL bar: the method, URL, headers and body are filled in. Commands copied from bash, Windows cmd (`^` line breaks) and PowerShell (`curl.exe`, backtick line breaks) all work.
- **Auto save:** with the **Auto save** box next to **Save** ticked, changes to a saved request are written about a second after you stop typing. A new request must be saved once first. Requests in read-only shared collections are not saved.

## 3. Code (VS Code-style)

- **Open folder** shows the Explorer. Recent folders are listed on the welcome screen. **Ctrl+O** opens a single file and **Ctrl+N** creates a new one.
- **Ctrl+P** opens a file quickly. **Ctrl+Shift+P** opens the command palette. **Ctrl+Shift+F** searches and replaces in the whole folder.
- **Ctrl+S** saves and **Ctrl+W** closes the tab. **Ctrl+B** toggles the sidebar. **Ctrl+`** opens the built-in terminal.
- **Source Control** lets you stage, unstage, discard and commit. The editor gutter marks added, changed and deleted lines.
- **Markdown preview** renders the page safely and draws ```` ```mermaid ```` blocks as diagrams. `.mmd` files also preview as diagrams. Images preview directly.
- Right-click a file to use **Git: File history / Blame**, open it in Git, Mermaid or Arke, or reveal it.
- **Auto save:** the **Auto Save** item in the status bar switches between *after delay* (saves a second after you stop typing, the default), *on focus change* (saves when you leave the editor, the window or the Code tab) and *off*. Untitled files are not auto-saved: save them once with Ctrl+S.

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

## 5. Terminal

Real terminals on Windows ConPTY: **cmd**, **PowerShell**, **PowerShell 7**, **Git Bash** and **WSL**, whichever are installed.

- **+** opens a new tab, and **⌄** picks the profile.
- Ctrl+Shift+T opens a new tab and Ctrl+Shift+W closes it. Ctrl+= and Ctrl+− change the font size.
- Copy by selecting text. Paste with Ctrl+V or right-click.
- **SSH tabs** opened from the Linux tool appear here too.
- **AI agents:** the buttons on the right of the tab bar open **Claude Code**, **Codex**, **Gemini CLI**, **Copilot CLI**, **Qwen Code** or **OpenCode** in a new tab, in the current tab's folder (right-click a button to pick another folder). A dimmed button means that CLI is not installed: clicking it opens a PowerShell tab with the install command typed in (for example `npm install -g @anthropic-ai/claude-code`) so you can review it and press Enter. **↻** checks again after installing.

## 6. Calendar

The tab shows **Google Calendar**, **Google Tasks** and **Google Keep** (notes) right inside DevSuite. Pick one with the buttons at the top.

- Sign in to Google the first time. The sign-in is kept, so next time the pages open signed in.
- **Reload** reloads the page, **Home** goes back to its start page, and **Open in window** opens it in a separate window.
- While a DevSuite menu or dialog is open, the page steps aside and comes back when it closes.
- In browser mode (devsuite-web) the tab shows Google's embed view of a calendar instead.

## 7. Mermaid

A diagram editor: write Mermaid code on the left and see the diagram on the right as you type.

- **Templates ▾** offers flowchart, sequence, class, state, ER, Gantt, pie, mindmap, Git graph, timeline and architecture diagrams.
- **New / Open… / Save / Save as…** work with `.mmd` files. Ctrl+S saves.
- Zoom with **− / +**, Ctrl+wheel, **Fit** or **1:1**. Drag the splitter to resize the panels.
- **Copy SVG**, **Export SVG** and **Export PNG** (2× resolution, on the theme background).
- Syntax errors show under the diagram, and the last good diagram stays visible.
- Mermaid diagrams also render in Markdown previews in Code, and `.mmd` files from Code or OneDrive open here.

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

## 10. Arke (file explorer)

[Arke](https://github.com/Koimsurai/Arke) is a fast file explorer for Windows, written in Rust and drawn on the GPU. It is a separate program (AGPL-3.0); DevSuite finds it, downloads it and shows it inside the Arke tab.

- **Docked Arke:** in the desktop app, opening the tab starts Arke and docks its window in the tab. When Arke is already running, DevSuite docks that window instead. The bar above it has **Open folder…**, **Re-dock** (if the window is misplaced), **Pop out** (gives Arke back as a normal window, with its tabs) and **Setup** (the download and settings page below; **Back to Arke** returns). Arke is given back as a normal window when DevSuite closes. In browser mode Arke opens in its own window.

- **Finding Arke:** DevSuite looks in this order: the exe you chose, DevSuite's download folder, an installed copy (Settings › Apps), Scoop, then `PATH`. The status card shows the version, where it was found and the exe path.
- **Download:** pick a folder (default `%LOCALAPPDATA%\DevSuite\tools\Arke`) and click **Download and install** [*Tải và cài Arke*]. DevSuite fetches the latest portable `arke-<version>.exe` (x64 or ARM64) from GitHub Releases and checks it against the published SHA-256 before saving it as `arke.exe`. If the checksum is missing or does not match, the file is discarded. The same button updates a downloaded copy; installer and Scoop copies update themselves.
- **Choose exe** [*Chọn exe khác…*] points DevSuite at an `arke.exe` you already have.
- **Quick open** lists your home folders, recent Code folders, recent Git repositories and OneDrive. Click one to open it in the docked Arke.
- **Open in Arke** [*Mở trong Arke*] is also in the right-click menus of the Code explorer, OneDrive and Git changes, and on the Git toolbar. For a file, Arke opens the folder that contains it.

Arke runs one window per user: a folder opened from DevSuite becomes a new tab in it.

---

## Where data is stored

Everything is in `%APPDATA%\DevSuite`:

| Folder | Contents |
|---|---|
| `relay\` | API collections, environments and history, plus DevSuite's local Relay account |
| `linux\` | Servers (`hosts.json`, with DPAPI-encrypted secrets) and pinned host keys (`known_hosts.json`) |
| `arke.json` | The Arke exe and download folder you chose |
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
