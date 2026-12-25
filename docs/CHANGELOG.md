# Changelog

[Tiếng Việt](CHANGELOG.vi.md)

## Unreleased: pass 15

Changes from pass 15 of the native app: the everyday features still missing were added, and the changes that write or delete user data were read again by a separate reviewer. The version number has not been raised yet.

**After updating:** backups made before this pass may hold unsaved Code texts (a `.env` file, for example) and commit message drafts. Delete the ones you do not need.

### Native app: shell and backup
- **New:** a card on first start asks for language, look and Vietnamese typing; the keyboard is touched only after your answer. A daily message names what is due today: tasks and calendar dates (can be turned off in the settings). A notification opens the tool it came from.
- **New (backup):** a folder other than OneDrive can be chosen. A restore first says what closing would lose, and it, like undoing it, keeps this PC's lock, window place and unsaved texts. **Fixed:** unsaved texts are no longer put in a backup.
- **Fixed:** in split view a dropped file reaches only the pane under the pointer. Scripts and collection runs go on while locked or minimised. Closing also asks about unsaved JSON, pictures and Database cells.

### Native app: Code, Git and Terminal
- **Code, new:** a right-click menu in the editor, F3 / Shift+F3, F12 to a definition, `file:line` in Ctrl+P, stage and unstage per file, and **File history** and **Blame** of a file, which open in Git.
- **Git, new:** bring one file back to a commit's version (always asks), stash only the selected files, earlier HEAD positions (reflog), a graph of the current branch only.
- **Git, fixed (data loss):** discarding no longer empties a file added with `git add -N`. With several `=======` lines the merge editor finds the right one, or asks. In a rebase, "ours" and "theirs" are named by what they are.
- **Terminal, new:** save a command as a snippet; the taskbar flashes when a long command ends. **Fixed:** the path of a dropped file is quoted for the shell it goes to, ssh included.

### Native app: Database, Elasticsearch and API
- **Database, new:** SSH tunnel in the connection form, row limit, find and replace in the SQL editor, scripts to copy, rename, empty or drop a table (opened, never run), running queries. **Fixed:** the write guard sees PostgreSQL comments that end in a lone carriage return; an edit made while a save failed halfway is kept.
- **Elasticsearch, new:** on a production cluster every write asks first. Typed from / to times, export of up to 10,000 hits, documents around the open one, find in the console's answer.
- **API, new:** shared auth and variables for a collection or folder, moving and ordering of requests, details of each run, request notes. **Fixed:** what is typed during a save is kept, a silent Relay gives up after 60 seconds, secrets in XML bodies stay out of the history, cURL import reads `-T`.

### Native app: Linux and OneDrive
- **Linux, new:** reload, enable and disable a service; Docker read with sudo; starter commands; servers from `~/.ssh/config`. **Fixed:** ending a process checks on the server that the PID is still the same process, and dangerous commands are recognised inside `bash -c '…'`.
- **OneDrive, fixed (data loss):** a folder can no longer be pasted over the folder it lies in, and **Replace** covers only the files the question named.

### Native app: Toolbox
- **JSON:** Ctrl+S writes to the opened file, with its encoding and line ends, and asks when another program changed it. **Markdown, fixed (security):** "Copy HTML" runs no scripts.
- **Formatter, fixed:** SQL placeholders, templates in HTML, Less and YAML come out with the same meaning; half an HTML page gets no extra end tags.
- **Table, new:** sort by several columns. **Fixed:** in Table and Code, "Overwrite" agrees only to the version on disk at that moment. **Logs, new:** open `.gz`. **Compare, new:** recent pairs. **Fake data, new:** SQL Server.
- **Images, new:** cover or pixelate an area. **Colours, new:** recently picked colours. **Environment, new:** add, edit or delete one user variable, with a review and a backup file.
- **Tasks, new:** repeating tasks and search. **Calculator:** explains a decimal comma and rewrites it on a click. **Time:** reads a pasted column of dates. **Timers:** Space pauses countdowns.
- **Regex and Unicode, new:** open or drop a text file. **Encode:** very large pastes no longer freeze the page. **Network, new:** copy a ping command.

## Unreleased: pass 14

Changes from pass 14 of the native app: every page was finished, then read again by separate reviewers, and what they found was fixed. The version number has not been raised yet.

**After updating:** backups made before this pass may hold commands run on Linux servers and passwords in JDBC addresses. Delete them and change any password that was in one. Type the password again for a Linux host that was switched from key to password with the password left empty.

### Native app: shell, lock and backup
- **New:** closing DevSuite asks once, listing running work (terminals, git, SQL, SSH, API, OneDrive copies) and unsaved Compare and Table edits. A Windows shutdown is never held up.
- **Fixed:** timers ring after a restart, while minimised and while locked (the lock screen does not name them). Work goes on while the window is minimised or another tool is shown. A window is no longer placed where there is no monitor.
- **Fixed (backup):** a restore keeps this PC's lock settings. The history of commands run on servers and passwords in JDBC addresses are left out.

### Native app: Code, Git and Terminal
- **Code, fixed:** **Replace all** in a folder leaves alone a file another program wrote after the search, and tells you (WebView app too). A folder that can't be read is no longer shown as empty. In the Vietnamese UI the usual Windows file errors are in Vietnamese.
- **Code, new:** **Commit** takes the staged files when there are any. **Fixed:** each line keeps its own line end; replace in files always searches again first; discard, rename and delete wait for a save in progress.
- **Git, fixed:** continuing after a conflict keeps message lines that begin with `#`; Cancel wins over a held Enter; ours, theirs and Skip ask first; a broken branch no longer empties the history. The merge editor asks about a `=======` left by hand.
- **Terminal, new:** `Foo.cs(12,5)` and `"x.py", line 12` open at the line, and wrapped links open whole. **Fixed (security):** unusual line breaks in pasted text or in a dropped file's name can no longer run a command.

### Native app: Database, Elasticsearch and API
- **Database, fixed:** the production guard sees statements hidden by nested comments and `DROP/**/TABLE`, and asks when it is unsure. A run that leaves a transaction open is refused. Closing a tab during a save, import or export asks. The formatter keeps every operator whole.
- **Elasticsearch, fixed:** history and saved searches that cannot be read are never overwritten; secrets are cut from saved requests in more forms; live tail goes on after a failed round.
- **API, fixed:** a failed save leaves the collection as it was and the edits in their tabs. Hidden secrets ("••••") are never sent. cURL import understands joined options and `@file` bodies, and snippets include files and forms.

### Native app: Linux and OneDrive
- **Linux, fixed:** dangerous commands are recognised behind sudo, ssh, docker/kubectl exec, continued lines and quoted options. Output always names its host. A saved key passphrase is no longer sent as a password. Commands that leave a background job report their real result.
- **OneDrive, new:** drop files from Explorer to copy them in; Ctrl+C copies the files themselves. **Fixed:** a paste or rename never replaces a file nobody was asked about; keeping on the device and freeing up space no longer freeze the window.

### Native app: Toolbox and typing
- **Compare, new:** two folders can be compared. **Fixed:** files keep their encoding and line ends, unsaved edits stay in the undo steps, and patches apply with `git apply`.
- **Table, new:** duplicate rows, copy with headers. **Fixed:** turning the header off gives the first row back, a paste never spills into the next column, long numbers and dates sort correctly, and codes with leading zeros stay text in SQL.
- **Log viewer, fixed:** a replaced log is recognised, blank rows come back after a network drive reconnects, and an export never writes over a source.
- **Markdown:** exports carry their images and diagrams and run no scripts; saving asks when another program changed the file. **Mermaid, new:** several diagrams in one file.
- **Notes and snippets, new:** a due date menu, Tab in lists. **Fixed:** Enter no longer deletes when Cancel has the focus.
- **Fixed elsewhere:** ending a process checks it is still the same one; typed Calendar and Keep text survives leaving the page; durations, hex bytes, colour profiles, calculator percentages and SQL parameters come out right.
- **Vietnamese typing, fixed:** Alt+Z passes through in left-out apps, and abbreviations with `#`, `;`, backslashes or edge spaces survive export and import.

## Unreleased: pass 13

Changes from pass 13 of the native app: every tool and Toolbox page was gone through for bugs, data loss, narrow windows and missing everyday features. The version number has not been raised yet.

### Native app: shell
- **New:** settings are in tabs, and the command palette has an entry for each tab. Ctrl+\ brings back the last split pair (except in Code), and the Ctrl+= / Ctrl+- zoom is kept as the text size. The palette ranks whole words over scattered letters, so `cron`, `uuid` or `git` find the right page first.
- **Fixed:** the background and accent colour pickers no longer close the settings and themselves. The settings popup is no longer cut at 400 px. Arke steps aside while the palette, settings or a dialog lies over it. In split view, a click in a dialog over the other pane no longer takes the keyboard away from its tool.
- **Look:** clearer check marks, radio dots, outlines and focus rings; contrast mode reaches Database and API; main buttons react to hover and focus; long toasts stay longer. In English, a count of one reads "1 file", not "1 files".

### Native app: lock and backup
- **New:** the restore dialog lists what differs in each part, and each part can be left out. The last restore can be undone for 7 days. Backups also hold calendar dates, units, timers, Database environments and Elasticsearch searches.
- **Fixed:** a damaged part no longer blocks the rest of a restore; damaged backups are listed instead of vanishing and do not count as today's backup; an empty backup is refused, and a full disk is reported plainly.

### Native app: Toolbox
- **Changed:** the list shows one line per page, with the description as a tooltip, so nearly every page fits. Search also knows related words such as `password` or `compare`, in English and Vietnamese.

### Native app: Database and Elasticsearch
- **Database, new:** F4 or the cell menu opens the row a foreign key points to; cells copied from a spreadsheet can be pasted; NULL or an empty string can be set on every selected cell; Tab / Shift+Tab edit the next / previous cell; SQL is coloured in the editor, the DDL and the SQL preview.
- **Database, fixed (data loss):** a cell opened and left unchanged stays as it was (NULL used to become an empty string, and `12.50` became `12.5`). Ctrl+S while typing saves that cell too, and a cell scrolled out of view keeps its text.
- **Database, fixed:** Structure shows every column in a narrow window; the open table is marked in the tree.
- **Elasticsearch, new:** drag or click the histogram to zoom; a local time column; a filter in the index picker and in Manage; data streams in the picker; create an alias; **Stop waiting** for a slow request.
- **Elasticsearch, fixed:** a document, template, index or alias the cluster refuses opens again with what was typed and the reason. Answers with failed shards or failed documents are no longer reported as OK. Load errors show a retry button instead of loading for ever. Closing an edited dialog asks, and so do force merge and rollover.

### Native app: API
- **New:** open tabs come back after a restart; variables set from responses are saved; bulk edit works for environments.
- **Fixed:** nested variables always resolve, and `:id` no longer changes `:idx`. cURL copied from a browser is read correctly. Bulk edit keeps descriptions, secret marks and files. A request sent again from the history gets its hidden secrets from the saved request, or the send stops and says why. A missing or stopped Relay service is explained, with what to do.
- **Narrow panes:** under 680 px the pane shows either the list or the content, with a switch in the header.
- **Changed:** the app no longer carries built-in API collections.

### Native app: Code and Git
- **Code, new:** git colours and letters in the Explorer, with arrow keys, Enter, F2 and Del; Ctrl+C / Ctrl+X without a selection take the whole line; Ctrl+Shift+F searches for the selection.
- **Code, fixed:** in panes under 520 px the sidebar opens over the editor (Ctrl+B) instead of squeezing it. Diffs have line numbers in the git view, fit narrow panes and no longer lose removed lines that start with `-- `. The find bar no longer covers the first lines, switching tabs keeps the scroll position, and quick open no longer stays on "indexing".
- **Git, new:** pictures are shown before and after; a filter for branches, remotes and tags in the sidebar.
- **Git, fixed:** **Unstage all** keeps a merge in progress, and **Stage all** asks when files are in conflict. A file named `[x].t` is no longer treated as a pattern that also matches `x.t`. Renames show as renames. Picked lines and an unfinished amend survive a refresh. The commit box stays in view in a low pane.
- **Merge editor:** changed words are marked inside edited lines, and the file can be reloaded when it changed on disk. **Fixed (data loss):** a second base marker no longer drops text of the base version.
- **Text compare, new:** a calmer toolbar, Ctrl+F also in folded lines, Ctrl+Z / Ctrl+Y through all copied changes. **Fixed:** files that differ only in line ends are no longer called identical; saving asks when the file changed on disk and keeps its line ends.

### Native app: Terminal and Linux
- **Terminal, new:** a scroll bar with marks for failed commands and matches; the split divider can be dragged, and Alt+arrow changes pane; Shift+click extends the selection; tabs show the running command or folder.
- **Terminal, fixed:** Alt+letter was sent twice; Enter or Esc that closes a dialog no longer reaches the shell; Alt+C / Alt+R in Find no longer type into the field; slow wheel and touchpad scrolling is no longer lost.
- **Linux, new:** alerts on the overview open the page that explains them; a shell in a container; logs can be read again with sudo; Terminal, Edit and Delete in the server menu.
- **Linux, fixed:** a failed login is no longer retried by itself, which could get the PC blocked by fail2ban. Unsaved changes in the server form are asked about. A command can run for 10 minutes, and **Stop waiting** ends the wait earlier.

### Native app: OneDrive, Mermaid, Calendar
- **OneDrive, fixed:** long names are cut in dialogs, renaming keeps the filter, and F5 waits for open dialogs.
- **Mermaid, new:** an unclosed bracket, quote or block is an error with its line and column, and one click repairs it. Sequence diagrams draw `-)` and `-x` messages; git diagrams join tagged merges and cherry-picks; Gantt charts read `dateFormat`, `excludes` and `axisFormat`.
- **Mermaid, fixed:** a new AI diagram asks before it replaces unsaved changes and no longer keeps the open file. Panes under 560 px put the editor above the diagram.
- **Calendar, new:** a click on a day shows its almanac, with its good or bad day star; a second click opens it in Google Calendar. Saved lunar dates can be edited. The lunar popup uses two columns where there is room.
- **Calendar, fixed:** the converter was a year off for January 1900 and the end of lunar 2100; "saved" is no longer shown when the save failed.

### Native app: Gõ Việt
- **New:** a list of words that always stay as typed, with common code words added in one press; `sđt`, `QĐ`, `HĐND` and `HĐLĐ` are typed with đ (`HDD` and `TDD` stay); Backspace after a space goes on with the word before.
- **Fixed:** English words such as lists, tests, deeper and reference stay whole, and `tesst`, `sofft` give test, soft. Marks typed late still give the word (`dduwocwj`, `vietej`).

### Native app: Toolbox pages
- **JSON:** choose the array that becomes the CSV rows; suggestions while typing a query (Tab); up to 20 undo steps; UTF-16 files open. Fixed: Compare and Schema no longer stretch past the right edge.
- **CSV table:** go to row (Ctrl+G), select a column or row (Ctrl+Space / Shift+Space), and labelled Insert, Delete and Clean up menus. **Fixed (data loss):** saving asks when another program changed the file. Reading the text again with another delimiter keeps the file and its encoding.
- **Code formatter:** a two-row toolbar and a larger result pane. SQL procedures, `CASE`, `DELIMITER` and `COPY` data are laid out without losing anything. Fixed: HTML, XML and CSS output keeps its meaning; YAML to JSON reads anchors, aliases and `<<` merges.
- **Fake data:** columns guessed from CREATE TABLE, JSON or a CSV header; wrong columns are listed, and a click goes to each.
- **Log viewer:** select text inside a line; levels from the HTTP status of nginx / Apache lines; Unix times in JSON lines. Fixed: export refuses while the file is still being read or filtered, because the new file missed lines; F3 starts at the lines on screen.
- **Regex:** common patterns on the first screen; a long search can be stopped; when nothing matches, the page says which flag would help; loading a pattern can be undone. Fixed: `$` matches before a Windows line end, and `\n`, `\t` work in the replacement.
- **Time:** decimal durations (`1.5h`, `PT1.5S`), whole crontab lines, times in quotes; working days can count the last day; holidays for 2026 and 2027 updated, and Vancouver stays on daylight time from March 2026.
- **Timers and Cheat sheets:** mean, fastest and slowest lap; Shift+Enter fills the `<blanks>` of a cheat sheet entry before copying; 35 entries added and wrong ones corrected. Fixed: changing a Pomodoro length no longer ends the running phase; a failed save is reported and tried again.
- **Colours, Images, QR codes:** the crop area moves and resizes by its edges; **Save, then open** before unsaved edits are replaced; palettes can be renamed and changed; step through the codes of a batch; open a scanned link.
- **Encoding and hashes:** decoded bytes as text or hex; checks webhook signatures and a whole SHA256SUMS file; the HMAC key can be Base64; UTF-16 text is read. Fixed: gzip data with several parts is read whole.
- **Text tools and Unicode:** a sample for each text tool; each match listed once; recent characters. Fixed: sentences no longer break at the dot in `example.com` or `3.5`; Unicode undo keeps the current text.
- **Calculator and Unit converter:** `200 + 10%` is 220, `round(x, n)`, `log(1000, 10)`; more units, such as EB, carat, chỉ and lượng. Fixed: the inHg factor was wrong; the Down key no longer wipes the typed line.
- **Markdown:** named toolbar buttons; Insert, Export and Tools menus; a pasted screenshot is saved in `images/` next to the document; Obsidian callouts and `==highlight==`. **Fixed (data loss):** New and Open no longer drop text typed while the "save first" question is open. **Fixed (security):** an image path can no longer point at a network share.
- **Notes and Snippets:** tables in the note view; Ctrl+Enter copies a filled snippet. **Fixed (data loss):** changes are saved at least every 3 seconds while typing, and failed saves are retried; an emptied note goes to the trash with its text; a notes file that cannot be read shows an error page instead of an empty list; task text, dates and tags still being typed are kept when you switch.
- **Environment variables, System monitor, Network:** a right-click menu on variables; copy "This machine" as text; F5 refreshes every System monitor tab. Fixed: closing a changed PATH draft takes a second click; the port check says that a short wait can show a closed port as a timeout.

### What was checked
The app was built with all of these changes, and new logic has unit tests. Not every UI change in this section has been seen in the running app.

## Unreleased: pass 12

Changes from pass 12 of the native app, mostly layout and readability in wide and narrow windows. The version number has not been raised yet.

### Native app: shell
- **New:** the command palette finds Toolbox pages. Settings open beside the sidebar and with Ctrl+,. Search boxes have a button that clears the text.
- **Fixed:** a short sidebar scrolls by whole tools, with arrows and a count for the hidden ones; split panes keep 320 px when the window has room for two. The strip of page colour under headers is gone, disabled buttons are readable, monospace text sits level with its neighbours, and symbols missing from the monospace font are drawn. The shortcut sheet uses the window's height, and the theme editor fits small windows.
- **Notifications, lock and backup:** long notifications are cut to 6 lines with "show all", and copying one no longer adds another. On the lock screen, Enter on another button no longer asks for Windows Hello. The backup list keeps its height inside Settings.

### Native app: Toolbox
- **Fixed:** the list button works in a narrow window; the list scrolls to the open page; cards are evenly spaced.

### Native app: Database and Elasticsearch
- **Database, new:** a list of databases beside the Database boxes, copy DDL or open it in a query, a file picker for SQLite, a **+** in the tab strip.
- **Database, fixed:** rows are editable only when the page shows every primary key column. The connection form is not replaced while it holds typed changes. Toolbars wrap instead of widening the view, and the welcome page fits 900x600.
- **Elasticsearch, new:** console and JSON answers in colours; frequent values of a field, with a filter for or against each.
- **Elasticsearch, fixed (data loss):** editing or deleting a document uses the index it was found in, not the index box as edited since. **Fixed:** every column and action fits the window, a closed index shows "—" instead of 0, and F5 keeps the time field and sort.

### Native app: API
- **New:** Ctrl+Shift+T reopens the last closed tabs with their edits.
- **Fixed:** pointing at a row of the key / value table no longer crashes the app. Wrap works in Pretty and Raw. Save works again for a request deleted elsewhere. Every request and response pane fits a narrow window.

### Native app: Code and Git
- **Code, new:** files and folders dropped on the window open.
- **Code, fixed (data loss):** saving, auto save and commit stop when another program changed the file, and ask whether to overwrite it or use the file on disk; unsaved drafts are kept when their file cannot be read. **Fixed:** the search row no longer widens the sidebar over the editor, line numbers are level with the code, and the find bar and start page fit narrow panes.
- **Git, new:** the changed part of an edited line is highlighted; a folder picker for open and clone; a stage / unstage button on each file row.
- **Git, fixed:** the commit box is always in view; panes no longer push over each other; blame shows every row.
- **Merge editor and Text compare, fixed:** side by side blocks keep the first line's indentation, unchanged runs open with a click, and Text compare no longer stretches past the window.

### Native app: Terminal and Linux
- **Terminal, new:** a close button on the ended notice, and a setting that closes a tab when its shell exits cleanly.
- **Terminal, fixed:** a shell that ended is now noticed on Windows, so its exit code, Enter to restart and the command timer work. Box drawing, blocks and Powerline symbols fill their cells without gaps; Chinese, Japanese and Korean text and bold are drawn; text keeps at least 3:1 contrast with its cell.
- **Linux, new:** a line wrap switch for logs and command output; a file picker for the key file.
- **Linux, fixed:** a service status no longer drops the output of a running command. Overview cards and chips fit the pane, services and Docker use icon buttons, and disk names line up.

### Native app: OneDrive, Mermaid, Calendar
- **OneDrive, fixed:** the filter box and the toolbar buttons wrap whole in a narrow pane.
- **Mermaid, new:** right-click the diagram to turn a flowchart across or down.
- **Mermaid, fixed:** lines meet shapes squarely and carry their labels; ER crow's feet point at their boxes; spacing and colours are tidied in the other diagram types.
- **Calendar, new:** click the month title to jump to any month; a dot on the date button when a saved lunar date is due within 3 days.
- **Calendar, fixed:** the part under the lunar grid uses the window's height, and a saved date opens on its next year.

### Native app: Gõ Việt
- **New:** `đc`, `đt`, `đk`, `ĐHQG` and names such as Đắk Lắk and Krông are typed with their marks; abbreviations can hold several lines.
- **Fixed:** status chips no longer break letter by letter, the abbreviation list keeps its height, converter Undo no longer drops edits, and settings that could not be read are copied aside before the first save.

### Native app: Toolbox pages
- **JSON:** drop a JSON or CSV file on the page to open it. Fixed: toolbar buttons no longer stack into a column, and actions stay in view in low panes.
- **CSV table:** move a column left or right from the header menu, with undo. Fixed: opening or closing with a cell still in edit asks first; a locked or offline file stays in the recent list.
- **Code formatter:** previous / next change (F7 / Shift+F7). Fixed: in SQL two minus signs never join into a comment; Undo after swap or open restores the mode; files with Windows line ends are saved with them.
- **Fake data:** click a preview header to go to its column. Fixed: nested templates are limited in length, a dead run is not restarted forever, and the preview header stays in place.
- **Log viewer:** a horizontal scroll bar, match marks on the scroll bar and a clear-filters button. Fixed: colour codes are dropped, so levels are found in console logs; a line taller than the view scrolls to its end; a new filter keeps the place.
- **Regex:** undo for a deleted saved pattern, match position k / n, and a notice when a copy holds only the first results. Fixed: Replace and Split output is a tab in a narrow window, where three panels drew over each other.
- **Time:** UUID v1 / v6 / v7, ULID and ObjectId are read as times; cron weekdays by name; the nearest meeting hours when none are shared. Fixed: the last rows of generated lists are no longer cut.
- **Timers and Cheat sheets:** the stopwatch and its laps survive a restart, and resetting one with laps takes a second click. Fixed: the running Pomodoro chip is no longer hidden under the sound list.
- **Colours, Images, QR codes:** find the highest JPEG quality under a size limit. Fixed: an overwrite question is dropped when another image opens; an SVG that fails to open keeps the typed source; a narrow window shows the QR form first.
- **Encoding and hashes:** offers Decode for encoded input and the JWT reader for a token. Fixed: options move to the next line together with their labels.
- **Text tools and Unicode:** open a text file and save the result; characters no font can draw show their code. Fixed: Unicode chips no longer wrap to one letter per line.
- **Calculator and Unit converter:** fixed: a comma that cannot group thousands (`0,125`) is read as a decimal comma instead of being dropped; the selected category no longer runs behind the content.
- **Markdown:** a contents menu in narrow windows; the panes scroll together by heading. Fixed: Ctrl+Z after opening a file no longer brings the previous document back into it.
- **Notes and Snippets:** notes show checklist progress. **Fixed (data loss):** Ctrl+Z no longer brings another item's text into the open one.
- **Environment variables, System monitor, Network:** copy the shown variables as a JSON object. Fixed: cards and buttons no longer run past the right edge; Esc clears the variable and startup search boxes.

### What was checked
Every change was compiled, and new logic has unit tests. Not every UI change in this section has been tried in the running app; the System monitor, Network, Environment variables and OneDrive pages were changed by reading the code.

## Unreleased: pass 11 and the rest of pass 10

Changes from pass 11, plus the pass 10 changes not in the next section. The version number has not been raised yet.

### Native app: shell
- **New:** in the sidebar, Ctrl+click opens a tool in the right half of the split view and Shift+click opens it in its own window. The notification filters show a count per kind. The backup list has a button that opens the backup folder in Explorer.
- **Fixed:** Ctrl+digit no longer fires with AltGr (typing `@` in a text box used to switch tools). The sidebar scrolls in a short window and shows as icon + text in a narrow one. The notification right-click menu opens. A lock refused because Windows Hello was missing (for example after Remote Desktop) is checked again, at most once a minute, so no restart is needed; the lock screen scrolls in a short window. Links, weak text, warnings and errors reach 4.5:1 contrast on every surface; custom themes are taken as light or dark by their text colour; theme files with a BOM load. Long names in trees and section titles are cut with "…", and toasts fit narrow windows.
- **Fixed (security):** OneDrive backups also drop passwords in connection strings (`Password=`, `Pwd=`, including quoted and `{…}` values), not only passwords in URLs.

### Native app: Toolbox
- **New:** search results are ranked by match, and words typed together without marks (`mahoa`) are found; Ctrl+Shift+F goes to the search box. Pin pages with the star or the right-click menu; the overview has group filter chips and the pinned pages.

### Native app: Database and Elasticsearch
- **Database, new:** a **Recently closed tabs** menu and a **Reopen closed tab** button; **Copy values as IN (…)** in the column header menu. For Redis and MongoDB, writes on a production connection ask first, and Ctrl+Enter runs the statement at the cursor.
- **Database, fixed (data loss):** closing a tab while a cell is still being typed in now asks instead of dropping the cell.
- **Database, fixed:** in MySQL `--` needs a space after it to be a comment, so `select 1--1; drop table t` can no longer hide the DROP; `E'…'` escapes only on PostgreSQL; BULK INSERT, SHUTDOWN, RESTORE and INSTALL count as writes. The `IN (…)` copy leaves out rows marked for deletion. After a close, the main view no longer lands on a tab that is in its own window. Execution plans and the welcome cards fit narrow panes.
- **Elasticsearch, new:** step through documents in Discover with previous / next buttons or ↑ / ↓; copy the index list as TSV.
- **Elasticsearch, fixed:** a bulk action on many indices is sent in batches that fit the request line, a new action waits in a queue instead of dropping the request in flight, and closed indices are skipped; clearing the console history takes a second click. The header, Discover, Console and Manage wrap in a narrow window; dialogs fit the window; export file names drop every character Windows refuses.

### Native app: API
- **New:** import Insomnia 10+ exports (v5 YAML) and Hoppscotch exports. The JSONPath filter takes slices and unions (`[1:3]`, `[::-1]`, `['a','b']`, `[0,2]`). The console has a copy button per section.
- **Fixed:** form-data file parts and binary bodies no longer lose their path on Postman export / import. YAML: the quote in `don't` no longer hides a comment or runs a flow list to the end of the file. Header names with stray spaces are trimmed instead of refused; a body cut at 50 MB no longer ends inside a character. A page with no `</head>` still previews. History secrets are masked off the UI thread. The response toolbar wraps in a narrow window.

### Native app: Code and Git
- **Code, new:** the **find in selection** scope is shaded and follows edits.
- **Code, fixed:** the scope no longer carries over to another tab; a new selection plus Ctrl+F moves the scope there. **Fixed (security):** preview links never follow a `\\server` path, so no Windows login is sent; upper-case `HTTPS://` links open.
- **Git, new:** **Commit & Push** (Ctrl+Shift+Enter), **Open commit on the web** (GitHub, GitLab, Bitbucket, Azure DevOps, Gitea), **Go to the HEAD commit** (Ctrl+Shift+H), commit message drafts kept per repository across restarts, SHA-256 repositories.
- **Git, fixed:** a narrow graph drops columns instead of drawing over the lanes; graph scroll is kept per tab; the close question no longer moves to another repository; **Run again** in Review keeps the viewed marks; file history / blame errors offer a retry; shortcuts wait while a dialog is open; long paths are cut from the front to keep the file name.
- **Merge editor, new:** Alt+5 auto-merges the current conflict, F8 goes to the next conflict marker in the result, and each side tints the lines it changed.
- **Merge editor, fixed (data loss):** a `<<<<<<<` block that never closes counts as unresolved, so the file can no longer be saved and marked resolved with markers in it. Side colours are readable in the light theme; the narrow layout wraps.
- **Git (backend), fixed:** staging a hunk of a non-UTF-8 file (TCVN3, VNI, Windows-1252) keeps every byte; git output is capped; `rebase -i` no longer hangs waiting for an editor.

### Native app: Terminal and Linux
- **Terminal, new:** Ctrl+Alt+1…8 go to a tab, Ctrl+Alt+9 to the last; Ctrl+wheel changes the font size; **Scrollback lines (new tabs)** in the ⌄ menu; the running-command timer ticks every second.
- **Terminal, fixed:** Shift+Delete sends Delete instead of Ctrl+X; a long command that ends while the Terminal is hidden is announced at once; a shell title ending in `/` no longer gives an empty tab title. Narrow windows: buttons fold into a **More actions** menu, the AI buttons into one chip, and dialogs fit the window.
- **Linux, new:** limit journal / Docker logs by time (last 15 minutes, hour, 6 hours, 24 hours); copy the process table as TSV.
- **Linux, fixed:** servers of one group stay together; a server removed elsewhere is no longer read in the background; saved output is named after the command that ran; tables fill a tall pane; ANSI colour codes are removed from logs and output; filter hits are highlighted; the risky-command check also catches commands after `do` / `then` / `if` and writes to `/dev/vd*`, `xvd*`, `hd*`, `mmcblk*`. **Fixed (security, backend):** a damaged `known_hosts.json` no longer makes every key trusted; the sudo password can never reach the running command through stdin; a DPAPI failure no longer saves an empty password.

### Native app: OneDrive, Mermaid, Calendar
- **OneDrive, new:** hover the modified column for the exact date and time.
- **OneDrive, fixed (data loss):** **Always keep on this device** / **Free up space** on a folder used to change items of the same name elsewhere; they now apply to that folder and everything inside it. **Fixed:** a long name in search results no longer hides its folder; an unknown time is blank instead of 01/01/1970. The Arke install writes atomically and keeps the old copy when an update fails.
- **Mermaid, fixed (data loss):** on start, the sample diagram never counts as an edit, so Ctrl+S cannot write it over the file. **Fixed:** moving / duplicating lines keeps CRLF endings; the error banner fits a narrow pane.
- **Calendar, fixed:** saved lunar dates are sorted by lunar month and day; the copied list of coming years starts with a heading.

### Native app: Gõ Việt
- **New:** undo for deleted abbreviations (20 seconds); **Add** for an abbreviation that exists with other text needs a second click to replace it; abbreviation search without marks; the status card excludes the app typed in last with one click; a one-column layout on a narrow page; the process name of another input method is shown.
- **Fixed:** Backspace in capitals or with the classic tone place no longer freezes the word being typed. Unicode → VIQR → Unicode keeps a mid-word `đ` and a second tone mark. Esc clears the abbreviation and app searches. Settings are saved 400 ms later off the UI thread, so the abbreviation table no longer lags while typing; opening the page does not install the keyboard hook when starting with DevSuite is off.

### Native app: Toolbox pages
- **JSON:** **Show in editor** from the tree and query results, **Redo**, YAML in code generation, **Expand nested JSON strings**. Fixed: recursive schemas check documents deeper than 32 levels; `minimum` / `maximum` compare exactly; a dead worker is not restarted every frame; Repair turns no-break spaces, `\v` and `\f` into spaces; the splitter drags when narrow.
- **Programmer calculator:** an **As text** row, copy the whole history, a history filter, and the input line and `ans` survive a restart. Fixed: copying a result with a unit takes the full value; history buttons no longer flicker; the tab bar scrolls when narrow; value tables are no longer squeezed into a sliver.
- **Unit converter:** a **Power** category, a swap button in the quick box, Shift when copying to include the unit. Fixed: Ctrl+Enter pins; an overflowing result is an error instead of "—"; pinned rows fit the narrow layout; the quick box keeps full precision.
- **Code formatter:** Alt+Z word wrap, UTF-16 files. Fixed: trailing SQL `--` comments stay put; PostgreSQL arrays; `CREATE FUNCTION f()` is not split; HTML wraps without changing the text; CSS minify drops empty declarations; line and character counts are no longer recomputed every frame.
- **Fake data:** a **From columns** column, date-times as Unix seconds / milliseconds. Fixed: duplicate column names compare ignoring case for Vietnamese letters too; an `HH:MM` "to" bound includes the whole minute; narrow column cards no longer clip their buttons.
- **Colours:** undo for deleting a palette, a saved colour or all of them (**Undo** button and Ctrl+Z); a GLSL row; import from text reads `Color(0x…)`, `vec3()` / `vec4()` and `hsb()`. Fixed: a change made just before leaving the page or closing the app is saved; scanning pasted text is no longer quadratic; disabled buttons say why.
- **QR codes and Images:** SVG / SVGZ pictures and transparent PNGs can be scanned. Fixed: Images shortcuts do nothing while the overwrite / replace question is open.
- **Markdown:** right-click a heading in the contents panel to copy a link to it. **Fixed (security):** `file://server/…` images are not loaded, so no Windows login is sent. Fixed: the contents panel escapes Markdown marks in titles; upper-case `HTTPS://` links open.
- **CSV table:** **Hide rows with this value**. Fixed: filters compare ids longer than 18 digits exactly; a file that is too big stays in the recent list.
- **Log viewer:** fixed: a matching last line still being written has its context lines; the *N new lines* pill counts matching lines; Ctrl+End on an empty view starts following; a time of day past midnight takes the next date.
- **Network:** a button that opens a DNS address in the CIDR calculator. Fixed: a `://` in the query is no longer taken for the scheme; the DNS and port fields read `\` as `/`; long labels in messages are clipped.
- **Time and Timers:** a bare number shows in all four units (s / ms / µs / ns); click one to pick it. Fixed: **Now** misread in the wrong unit as 1970; the zone menu stays on one line; a countdown's round count starts over when it runs again.
- **Text tools and Unicode:** fixed: loose compare and word counts treat NFC and NFD as one; a decomposed word keeps its last mark; stat cards fit narrow cards; a huge zalgo cluster no longer freezes the length tab.
- **Encoding and hashes:** fixed: a hex hash with one mistyped character is no longer read as Base64; pane header counts are cut before the buttons.
- **Text compare:** fixed: Ctrl+Z after undoing with the button no longer redoes the copied change.
- **Notes, Snippets, Cheat sheets:** fixed: notes titled *Con*, *Nul*, … export; the undo bar stays while the pointer is on it; Cheat sheets no longer retry a blocked save forever.
- **Environment variables and System monitor:** the run time is shown in the End process dialog. Fixed: a sort on a column hidden in the listening-ports view falls back to the port; the ports table and the toolbar status fit narrow panes.
- **Syntax colouring and palette:** fixed: Svelte / Vue / HTML full of unclosed `{` and long JS lines full of `/[` are no longer slow; a `#!` first line in Rust (cargo script) is a comment; Windows paths in descriptions are highlighted; a group cut at 50 entries shows its count (`50 / 230`).

### What was checked
Every change was compiled on its own branch, and new logic has unit tests. Not every UI change in this section has been tried in the running app.

## Unreleased: pass 9 and pass 10

Changes from passes 9 and 10 of the native app. The version number has not been raised yet.

### Native app: command palette
- **New:** a query that is a sum (`2*(3+4)`, `0xff+1`, `= sqrt(2)`) shows its value on top; Enter or Ctrl+Shift+C copies it. Entries cut short show their whole title and description on hover.
- **Fixed:** syntax colouring of long lines (Swift `#`, CSS `-` runs and `url(`, YAML `>`, nginx tags) no longer rescans the line per byte, which took seconds to minutes on 200 KB; no more panics cutting multi-byte characters in `.gitignore` escapes and unclosed Vue directives.

### Native app: Terminal
- **New:** programs that ask for the mouse (vim `mouse=a`, htop, lazygit, fzf) get clicks, drags and the wheel; Shift still selects text. An ended shell shows its exit code, and Enter or the button starts it again. Ctrl+Shift+Home / End scroll to the top / end. Tab menu: **Copy folder path**, **Open folder in Explorer**.
- **Fixed:** restarting a tab keeps its name and colour; tab shortcuts wait while a dialog is open; with many tabs, titles are cut to share the strip (full title in the tooltip).

### Native app: Code
- **New:** **Go Back / Go Forward** (Alt+← / Alt+→) over jumps of 10+ lines and tab switches. **File: Revert File** (one undo step; asks first when the file is too big to undo). Sort lines ascending / descending, delete duplicate lines, UPPER / lower / Title Case. Ctrl+G takes `line:column`.
- **Fixed:** reloading a file changed on disk takes its line endings and encoding, drops stale extra cursors and refreshes the change bars. The terminal panel's stop button asks before closing a busy tab. No panic in fuzzy matching on `İ`; new-file names are checked; Quick open `@` reuses the cached symbols; the find bar no longer steals Esc from dialogs; the Markdown / SVG preview is centred; dialogs fit narrow windows.

### Native app: Git
- **New:** diff options: context lines (3 / 10 / 30 / whole file), ignore whitespace for read-only diffs, **Copy diff** as a patch; saved. Merge editor: **Auto-merge** of simple conflicts line by line, redo (**Ctrl+Y**) so undo never loses hand edits, and the line each conflict starts at.
- **Fixed:** the diff pane draws only the rows in view and scrolls sideways for long lines; file lists are virtualised, so big diffs stay smooth. Clicking a Review finding scrolls to its line. Clone takes its folder name from local paths and `user@host:path` URLs and is disabled with a reason; Merge from a branch or remote menu asks first; Push all tags is disabled without a remote.

### Native app: Database and Elasticsearch
- **Database, new:** **Duplicate connection…**, **SQL** (open the page shown as a SELECT in a new tab), **Copy column names** (quoted), close tabs to the right, a retry button when data fails to load. History and saved queries open in a new tab instead of replacing other editor text (Ctrl+click: always). Plans: MySQL / MariaDB costs, PostgreSQL notes for row misestimates and sorts spilled to disk, the costliest step in the summary, expand / collapse all. Completion puts tables first after FROM / JOIN / INTO / UPDATE and the statement's own columns first elsewhere.
- **Database, fixed (data loss):** import into a table with unsaved edits or a save running is refused (it cleared the edits); no edits while the next page loads (they landed on the new page's rows); `BIGINT UNSIGNED` above i64 and numbers with more than 15 digits are sent as typed instead of rounded.
- **Database, fixed:** LIKE filters escape `%`, `_` and `!` (and `[` on SQL Server), MySQL literals double backslashes. A tree node left open with nothing loaded loads instead of showing a skeleton for ever. Schema compare results belong to the pair that was compared. A delete or save failure is shown. Import reads UTF-16 and UTF-8 BOM files, and CSV cells past the header get a column. MySQL `$a$` is a name, PostgreSQL `$$it's$$` is not an open quote, and a plain EXPLAIN is not doubled. Toolbars, filter rows and the connection form fit narrow windows.
- **Elasticsearch, new:** Discover live tail (searches page 1 again on an interval; paused on later pages or with a document open). Index list: select all shown, totals of shown and selected indices, copy selected names.
- **Elasticsearch, fixed:** index and alias names are checked by Elasticsearch's rules (a name with `/` or `?` sent another request); Discover index lists with spaces are trimmed; deleted indices drop out of the selection; JSON arrays over 500 items say how many are hidden; float epoch-ms times show as dates.

### Native app: API
- **New:** import `.http` / `.rest` files (VS Code REST Client, JetBrains). New generated variables `$randomAlphaNumeric`, `$randomBoolean`, `$randomEmail`. Tab menu: close tabs to the right, close tabs without changes. Environment menu: duplicate, delete. Runner: **Run failed requests again** and a **Pause** between requests. Right-click a value in the JSON tree to add a check or set a variable from it.
- **Fixed:** `{{$guid}}` repeated and `{{$randomInt}}` was a multiple of 100; both are random now, and an unknown `{{$name}}` shows red. The chosen environment is saved. Inside one scope the last enabled row of a name wins, as the duplicate warning said. Deleting a folder no longer leaves tabs pointing at nothing or closes an unsaved tab. Closing a tab stops its request. `$..id` in checks is a recursive path. Only a paste into the URL box is read as cURL, and options with a value no longer become the URL. GraphQL variables that are not JSON are flagged. OpenAPI import honours per-operation `security`. A proxy's HTML error page shows its status. Export names avoid Windows device names.

### Native app: Linux, OneDrive, Mermaid, Calendar
- **Linux, new:** paste `user@host:port` or a whole `ssh` command into the host field; lost servers are retried with growing waits; run the last command again; totals of the processes shown.
- **Linux, fixed:** a new server no longer shows the previous one's overview; a dropped read no longer leaves an amber dot; deleting a server also deletes its command history.
- **OneDrive, new:** **Go to path** (Ctrl+L), **Properties…** (Alt+Enter), a sync-state filter in the kind menu, free new-folder names (*Thư mục mới (2)*).
- **OneDrive, fixed:** renaming keeps pinned folders, recent files, history, the cut and search results in step; F5 on a folder gone elsewhere opens its nearest parent; search, paste and report workers never spin for ever; the toolbar, list and dialogs fit narrow tabs.
- **Mermaid, new:** Ctrl+G go to line or line:column; drop a file to open it; line / column in the status line; the caret line's shapes are outlined in the preview; History rows show +/− lines; the open file reloads when it changes on disk and nothing is unsaved.
- **Mermaid, fixed:** History is capped at 8 MB; renders no longer pile up; pinned versions cannot be deleted; a zoom no longer clears the error banner or saves broken text as a version; text restored at start shows as unsaved when it differs from the file.
- **Calendar, new:** saved yearly lunar dates (death anniversaries, lunar birthdays; up to 100) marked in the grid, listed in tooltips and the day panel, counted down in **Upcoming**, and exported for the next 10 years as an `.ics` file for Google Calendar. The day panel shows the ISO week and the distance from today.
- **Calendar, fixed:** the wheel turns the month only over the grid; everything under the grid scrolls inside the popup instead of running off the screen.

### Native app: Gõ Việt
- **New:** `{date}`, `{time}`, `{year}`, `{weekday}` in abbreviations; Enter and Tab in an abbreviation are sent as keys; the converter moves tone marks to the modern or classic place.
- **Fixed:** abbreviations whose letters are mark keys expand (`sw` shown as *sư*); rows that can never expand are flagged.

### Native app: Toolbox pages
- **JSON:** JSON Lines ⇄ array, the path at the cursor (click to copy), JSONPath slices with a step; Repair fixes escapes and `1_000`. Fixed: `uniqueItems` checks in linear time, and edits typed during a running action are kept.
- **Regex:** recent patterns, insert the selected test text as an escaped literal, a **List** output in Replace. Fixed: a panic in the Explain tab after shortening the pattern; leaving the pattern field no longer compiles a huge pattern on the UI thread.
- **Text compare:** undo for clear, paste and open; click a changed row to select it and right-click it for copy actions; the **·→** whitespace chip. Fixed (data loss): copying a change to one side keeps what was there as an undo step (Ctrl+Z).
- **Programmer calculator:** compound quantities (`1h 30min`, `5 MB 300 KB`), copy button in history. Fixed: brackets nested over 64 deep gave a stack overflow that closed the app.
- **Units:** compound quick conversions (`5 ft 11 in to cm`). Fixed: Esc clears the quick box.
- **Code formatter:** multi-document YAML, detect on paste, size change in the output header, reasons on disabled buttons. Fixed: a worker that cannot take a job no longer spins for ever.
- **Encoding and hashes:** `data:` URL output, line-ending choice for text hashes and HMAC, open text files into the input, **Copy all** hashes. Fixed: Base58 is ~20× faster (64 KB no longer freezes the page), oversized HTML entities decode to U+FFFD, URL parts and hash rows wrap at full width.
- **Time:** reads `@1700000000`, Discord tags, JavaScript dates and comma milliseconds; shows an HTTP date and a Discord timestamp. Fixed: adding years in a daylight-saving city near the last representable hour no longer panics.
- **Timers:** countdowns and the Pomodoro survive a restart; count down to a clock time (`@14:30`, `lúc 14h30`); deleting a started countdown takes a second click. Fixed: layouts that ran past the right edge.
- **Text:** extract matches with ready-made patterns; undo for clear, sample, swap, dropped files and list changes. Fixed: big-input counts run off the UI thread; a column range like `1-9999` stops at the last column; Ctrl+Shift+S no longer replaces the input with an empty or failed result; faster sorting.
- **Unicode:** remove a character everywhere (undoable), copy all notations. Fixed: a single hex digit looks itself up; UTF-8 byte lists and UTF-16 surrogates decode.
- **Markdown:** link check, wrap the selection with typed pairs, Ctrl+Enter task toggle, closing fence on Enter, Alt+Shift+↑ / ↓ duplicate lines. Fixed (data loss): Windows line endings are kept, files changed on disk are noticed and saves over them ask first. Fixed: the find bar, toolbar and status bar fit narrow panes; preview links to relative `.md` files in an unsaved document no longer open files from the app's folder.
- **CSV table:** legacy code pages (Windows-1258 / 1252), Ctrl+D fill down, frequent values in column stats, copy a column as an SQL `IN` list, full text of cut cells on hover. Fixed (data loss): renamed headers are kept on save; hidden cell edits are ended; deleting the only column is refused. Fixed: paste into a table with no rows; huge sums print in exponent form.
- **Notes:** duplicate (Ctrl+D), the matching line in search results, Enter continues lists and Ctrl+B / Ctrl+I in the editor. Fixed (data loss): **Delete forever** targets the right trash entry even after an undo; a failed background write is redone on close.
- **Snippets:** right-click menu, Delete asks. Fixed (data loss): **Start a new library** no longer writes over an unreadable file when no copy of it could be made.
- **Cheat sheets:** a **Recent** list of copied entries. Fixed (data loss): an unreadable data file is never overwritten (banner with Reload / Overwrite); Ctrl+N, F2 and Edit no longer replace a form with unsaved text.
- **Log viewer:** exclude filter, open folder, filter from / to a line's time, show a match in the whole file, filter history, time span of the selection. Fixed: a time of day takes the date of the stamp before it; a locked file head waits instead of re-indexing with a wrong encoding; background tabs stop working until picked; clearing all bookmarks takes a second click; huge lines stream on export.
- **Environment variables:** variables pointing to missing paths, a tools report, a find-on-PATH button per tool. Fixed (data loss): an unclosed quote in a `.env` no longer swallows the rest of the file; `.env` export is atomic. Fixed: UTF-16 `.env` import, `PWD` / `OLDPWD` not masked, only the newest 10 PATH backups kept, each tab keeps its own scroll.
- **System monitor:** group processes by app, open a listening port in the browser, process age on hover. Fixed: Delete only ends a visible process; toolbars and top lists no longer clip.
- **Network:** VLSM planner, overlap check in the merge list, `!` exclusions, clean links without tracking parameters, TSV copy of port results, copy the CIDR card. Tab keys moved from Ctrl+1–7 to **Alt+1–7**. Fixed: a `\` before the query is read as `/` as browsers do, so `https://good.com\@evil.com` shows its real host; IPv6 zones are accepted; IDN names go to the resolver in `xn--` form; a cancelled DNS lookup no longer leaves the old answer; Esc clears the HTTP code search.
- **Colours:** APCA contrast, Android / Flutter-Compose / SwiftUI codes, `0xAARRGGBB` parsing. Fixed: the gradient preview no longer sorts its stops once per pixel.
- **Fake data:** Gender and Username columns that match the row's person, copy a cell or row. Fixed: a broken `native-tb-fake.json` is kept, not overwritten; step-0 sequences are not a primary key.
- **Images:** drag-to-crop and ratio crops, R / Shift+R rotate. Fixed: saves add the right extension and never silently replace another file; export settings are saved; SVGZ data URIs hold the SVG text; saving with unapplied colour adjustments says so.
- **QR codes:** two-column batch lines name the files, import batch lines from `.txt` / `.csv` / `.tsv`, save names from the content. Fixed: the preset switch and wide preview fit short and narrow windows.

### How this was checked
Every change was compile-checked against its branch, and new pure logic has unit tests. The UI changes in this entry have not all been tried in a running app.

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
