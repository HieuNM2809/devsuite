# Native Rust UI (devsuite-native)

`crates/native` is DevSuite drawn by Rust on the GPU (egui), with no WebView. Tools call the
Rust backend (`devsuite_server`) as plain functions instead of HTTP + JavaScript.

## Status

| Tool | Native | Notes |
| --- | --- | --- |
| Shell: sidebar, Ctrl+1..0, background presets | done | Same 8 presets as the WebView app, saved in `native.json` |
| OneDrive | done | List, sort, filter, breadcrumb, keep on device / free up space, open, reveal, open in Arke |
| Arke | done | Docked into the native window through `arke_dock` |
| Git | next | Backend already Rust (`git.rs`); needs a diff view |
| Linux, Calendar | next | Linux: SSH list and actions. Calendar: Google pages open in the browser |
| Database, API | later | Large UIs (Strata, Relay); port screen by screen |
| Code, Terminal, Mermaid | last | Need a native editor and terminal emulator to replace Monaco, xterm and Mermaid |

Until a tool is ported, its tab offers to open the WebView app.

## Build

```powershell
cargo build --release -p devsuite-native
```

The release build needs about 3 GB of free space in the target folder.
