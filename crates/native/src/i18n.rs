//! English UI text. The native UI is written in Vietnamese (as the WebView app); with English
//! chosen, `t` / `tf` look each text up here. Texts with placeholders (`{}`, `{name}`) are
//! matched as templates. One setting for every tool (Settings → Language).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

static EN: AtomicBool = AtomicBool::new(false);

pub fn set_english(on: bool) {
    EN.store(on, Ordering::Relaxed);
}

pub fn english() -> bool {
    EN.load(Ordering::Relaxed)
}

/// Translates a fixed text.
pub fn t(s: &'static str) -> &'static str {
    if !english() {
        return s;
    }
    dict().get(s).copied().unwrap_or(s)
}

/// Translates a formatted text (matched against the templates).
pub fn tf(s: String) -> String {
    if !english() {
        return s;
    }
    english_of(s)
}

/// The English of a text built at run time: its own entry, else the first template that matches.
fn english_of(s: String) -> String {
    if let Some(e) = dict().get(s.as_str()) {
        return e.to_string();
    }
    static CACHE: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(v) = cache.lock().unwrap().get(&s) {
        return v.clone();
    }
    let mut out = s.clone();
    for (re, names, en) in templates() {
        if let Some(c) = re.captures(&s) {
            let mut r = String::new();
            let mut pos = 0usize;
            let mut rest = *en;
            while let Some(i) = rest.find('{') {
                r.push_str(&rest[..i]);
                let Some(j) = rest[i..].find('}') else { break };
                let name = &rest[i + 1..i + j];
                let name = name.split(':').next().unwrap_or("");
                let idx = if name.is_empty() {
                    let k = pos;
                    pos += 1;
                    names.iter().enumerate().filter(|(_, n)| n.is_empty()).nth(k).map(|(x, _)| x)
                } else {
                    names.iter().position(|n| n == name)
                };
                if let Some(v) = idx.and_then(|x| c.get(x + 1)) {
                    r.push_str(v.as_str());
                }
                rest = &rest[i + j + 1..];
            }
            r.push_str(rest);
            out = r;
            break;
        }
    }
    let mut g = cache.lock().unwrap();
    if g.len() > 4000 {
        g.clear();
    }
    g.insert(s, out.clone());
    out
}

fn templates() -> &'static Vec<(regex::Regex, Vec<String>, &'static str)> {
    static T: OnceLock<Vec<(regex::Regex, Vec<String>, &'static str)>> = OnceLock::new();
    T.get_or_init(|| {
        let ph = regex::Regex::new(r"\{([A-Za-z_0-9]*)(:[^}]*)?\}").unwrap();
        let mut v = Vec::new();
        for (vi, en) in dict() {
            if !vi.contains('{') {
                continue;
            }
            let mut pat = String::from("^");
            let mut names = Vec::new();
            let mut last = 0;
            let mut fixed = 0;
            for m in ph.captures_iter(vi) {
                let all = m.get(0).unwrap();
                pat.push_str(&regex::escape(&vi[last..all.start()]));
                pat.push_str("(.*?)");
                names.push(m.get(1).map_or("", |x| x.as_str()).to_string());
                fixed += all.start() - last;
                last = all.end();
            }
            // A key whose braces are not placeholders only matches itself, and `tf` looks that up first.
            if names.is_empty() {
                continue;
            }
            pat.push_str(&regex::escape(&vi[last..]));
            pat.push('$');
            fixed += vi.len() - last;
            if let Ok(re) = regex::RegexBuilder::new(&pat).dot_matches_new_line(true).build() {
                v.push((fixed, *vi, (re, names, *en)));
            }
        }
        // Most fixed text first, so a specific template wins over a generic one ("Lưu lỗi: {e}" over
        // "{label} lỗi: {text}"); the pattern's length would favour the one with more placeholders.
        // The key settles ties: the map has no order of its own.
        v.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
        v.into_iter().map(|x| x.2).collect()
    })
}

fn dict() -> &'static HashMap<&'static str, &'static str> {
    static D: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    D.get_or_init(|| {
        HashMap::from([
            ("Chưa cài Arke. Hãy tải Arke ở tab Arke của bản WebView.", "Arke is not installed. Use the Arke tab of the WebView app to download it."),
            ("Đang mở Arke…", "Starting Arke…"),
            ("Arke đã đóng.", "Arke was closed."),
            ("Tách ra", "Pop out"),
            ("Trả Arke về cửa sổ riêng", "Give Arke back as a normal window"),
            ("↻ Gắn lại", "↻ Re-dock"),
            ("Tách rồi gắn Arke lại", "Undock and dock Arke again"),
            ("Arke chưa được gắn vào.", "Arke is not docked."),
            ("Bảng lệnh (Ctrl+K)", "Command palette (Ctrl+K)"),
            (" — chưa có trong bản native", " — not ported yet"),
            ("Giao diện: nền và sáng/tối", "Appearance: background and light/dark"),
            ("Mở {}", "Go to {}"),
            ("Code: Mở thư mục…", "Code: Open folder…"),
            ("Git: Mở repository…", "Git: Open repository…"),
            ("Terminal: Tab mới", "Terminal: New tab"),
            ("Mở công cụ, đổi giao diện, chạy lệnh…", "Go to a tool, change the theme, run a command…"),
            ("Không có lệnh phù hợp", "No matching command"),
            ("Giao diện: {}", "Theme: {}"),
            ("{label} lỗi: {text}", "{label} failed: {text}"),
            ("{label} lỗi: {e}", "{label} failed: {e}"),
            ("{label}: xong", "{label}: done"),
            ("Không phải git repository: {}", "Not a git repository: {}"),
            ("Clone thất bại: {e}", "Clone failed: {e}"),
            ("Đóng", "Close"),
            ("Hiện trong Explorer", "Show in Explorer"),
            ("Mở trong Code", "Open in Code"),
            ("Mở trong Terminal", "Open in Terminal"),
            ("Mở repository", "Open a repository"),
            ("Mở", "Open"),
            ("Huỷ", "Cancel"),
            ("Đang clone…", "Cloning…"),
            ("Gần đây", "Recent"),
            ("Chỉ fast-forward (--ff-only)", "Fast-forward only"),
            ("Push lên upstream", "Push to upstream"),
            ("Push và đặt upstream", "Push and set upstream"),
            ("Cất thay đổi (git stash), gồm cả file chưa track", "Stash all changes, untracked files included"),
            ("Áp dụng và bỏ stash mới nhất", "Apply and drop the latest stash"),
            ("Branch mới tại HEAD", "New branch at HEAD"),
            ("Tag mới tại HEAD", "New tag at HEAD"),
            ("Thêm", "More"),
            ("Ghi đè branch trên remote bằng branch local? Commit người khác push sau lần fetch cuối vẫn được giữ (--force-with-lease).", "Overwrite the remote branch with your local one? Commits others pushed since your last fetch are kept safe (--force-with-lease)."),
            ("Thêm remote…", "Add remote…"),
            ("Push tất cả tag", "Push all tags"),
            ("Sửa .gitignore", "Edit .gitignore"),
            ("Mở terminal tại repository này", "Open a terminal in this repository"),
            ("Mở repository này trong Code", "Open this repository in Code"),
            ("Làm mới", "Refresh"),
            ("Làm mới (F5)", "Refresh (F5)"),
            ("Lọc theo nội dung, tác giả, SHA…", "Filter by message, author, SHA…"),
            ("Tải thêm", "Load more"),
            ("Đang {name} — {conflicts} file xung đột. Giải quyết, stage rồi tiếp tục.", "{name} in progress — {conflicts} conflicted file(s). Resolve them, stage, then continue."),
            ("Đang {name} — sẵn sàng tiếp tục.", "{name} in progress — ready to continue."),
            ("Huỷ bỏ", "Abort"),
            ("Huỷ {} và quay về trạng thái trước?", "Abort the {} and go back to where you were?"),
            ("Tiếp tục", "Continue"),
            ("Merge {name} vào branch hiện tại", "Merge {name} into current"),
            ("Rebase branch hiện tại lên {name}", "Rebase current onto {name}"),
            ("Rebase branch hiện tại lên {name}?", "Rebase the current branch onto {name}?"),
            ("Branch mới từ đây…", "New branch from here…"),
            ("Đổi tên…", "Rename…"),
            ("Push lên {remote}", "Push to {remote}"),
            ("Xoá {name}", "Delete {name}"),
            ("Xoá branch", "Delete branch"),
            ("Xoá cưỡng bức…", "Force delete…"),
            ("Xoá {name} dù còn commit chưa merge vào đâu? Các commit đó sẽ mất.", "Delete {name} even though it has commits not merged anywhere? Those commits will be lost."),
            ("Xoá cưỡng bức", "Force delete"),
            ("Copy tên", "Copy name"),
            ("Thêm remote", "Add remote"),
            ("Checkout thành {local}", "Checkout as {local}"),
            ("Xoá {local} trên {rem}…", "Delete {local} on {rem}…"),
            ("Xoá branch {local} trên remote {rem}? Người khác cũng sẽ mất branch này.", "Delete branch {local} on the remote {rem}? Others will lose it too."),
            ("Xoá", "Delete"),
            ("Gỡ remote {rem}…", "Remove remote {rem}…"),
            ("Gỡ remote {rem} khỏi repository này? Không có gì trên server bị xoá.", "Remove the remote {rem} from this repository? Nothing on the server is deleted."),
            ("Gỡ", "Remove"),
            ("Xoá tag", "Delete tag"),
            ("Xoá trên {remote}…", "Delete on {remote}…"),
            ("Xoá tag {name} trên remote {remote}?", "Delete tag {name} on the remote {remote}?"),
            ("Áp dụng", "Apply"),
            ("Bỏ…", "Drop…"),
            ("Bỏ {reference}? Thay đổi trong đó sẽ mất.", "Drop {reference}? Its changes will be lost."),
            ("Bỏ", "Drop"),
            ("Checkout commit này (detached)", "Checkout this commit"),
            ("Tạo branch tại đây…", "Create branch here…"),
            ("Tạo tag tại đây…", "Create tag here…"),
            ("Reset branch hiện tại về đây…", "Reset current branch to here…"),
            ("Rebase branch hiện tại lên đây…", "Rebase current onto here…"),
            ("Rebase branch hiện tại lên {}?", "Rebase the current branch onto {}?"),
            ("Thả lên một commit khác để cherry-pick, rebase hoặc merge", "Drop on another commit to cherry-pick, rebase or merge"),
            ("Cherry-pick {} vào {head}", "Cherry-pick {} onto {head}"),
            ("Cherry-pick {} \"{}\" vào {head}?", "Cherry-pick {} \"{}\" onto {head}?"),
            ("Rebase {head} lên {dst_label}", "Rebase {head} onto {dst_label}"),
            ("Rebase {head} lên {dst_label}? Các commit của {head} sẽ được viết lại.", "Rebase {head} onto {dst_label}? The commits of {head} will be rewritten."),
            ("Rebase {b} lên {dst_label}", "Rebase {b} onto {dst_label}"),
            ("Rebase {b} lên {dst_label}? Git sẽ checkout {b} trước.", "Rebase {b} onto {dst_label}? Git checks out {b} first."),
            ("Merge {b} vào {head}", "Merge {b} into {head}"),
            ("Merge {b} vào {head}?", "Merge {b} into {head}?"),
            ("Merge {} vào {head}", "Merge {} into {head}"),
            ("Merge {} vào {head}?", "Merge {} into {head}?"),
            ("Lịch sử file", "File history"),
            ("Copy đường dẫn", "Copy path"),
            ("Bỏ stage tất cả", "Unstage all"),
            ("Bỏ stage", "Unstage"),
            ("Stage tất cả", "Stage all"),
            ("Dùng bản của mình (ours)", "Use ours (current)"),
            ("Dùng ours", "Use ours"),
            ("Dùng bản của họ (theirs)", "Use theirs (incoming)"),
            ("Dùng theirs", "Use theirs"),
            ("Đánh dấu đã giải quyết", "Mark resolved"),
            ("Đã giải quyết", "Resolved"),
            ("Gộp…", "Merge…"),
            ("Mở trình gộp 3 bên", "Open the 3-way merge tool"),
            ("Gộp 3 bên", "3-way merge"),
            ("{done}/{total} xung đột đã chọn", "{done}/{total} conflicts picked"),
            ("Lưu & đánh dấu đã giải quyết", "Save & mark resolved"),
            ("Kết quả vẫn còn dấu xung đột <<<<<<< / >>>>>>>", "The result still has conflict markers <<<<<<< / >>>>>>>"),
            ("Lấy hết của họ", "Take all theirs"),
            ("Lấy hết của mình", "Take all ours"),
            ("Xung đột", "Conflicts"),
            ("Kết quả", "Result"),
            ("Đã sửa tay — chọn lại ở tab Xung đột sẽ ghi đè", "Edited by hand — picking again in the Conflicts tab overwrites it"),
            ("⋯ {} dòng giống nhau", "⋯ {} unchanged lines"),
            ("Xung đột {n}", "Conflict {n}"),
            ("Của mình", "Ours"),
            ("Của họ", "Theirs"),
            ("Cả hai", "Both"),
            ("Cả hai (họ trước)", "Both (theirs first)"),
            ("Bản gốc (base)", "Original (base)"),
            ("(trống)", "(empty)"),
            ("Huỷ thay đổi…", "Discard changes…"),
            ("Huỷ thay đổi trong {path}? Không thể hoàn tác.", "Discard your changes to {path}? This cannot be undone."),
            ("Huỷ thay đổi", "Discard"),
            ("Thêm vào .gitignore", "Add to .gitignore"),
            ("Xoá file…", "Delete file…"),
            ("Xoá file chưa track {path}? File không nằm trong git nên không khôi phục được.", "Delete the untracked file {path}? It is not in git, so it cannot be restored."),
            ("Chưa stage", "Unstaged"),
            ("Đã stage", "Staged"),
            ("Sửa commit cuối", "Amend last commit"),
            ("Thay commit cuối (message và file đã stage)", "Replace the last commit (message and staged files)"),
            ("Nhấp đúp vào file để stage hoặc bỏ stage.", "Double-click a file to stage or unstage it."),
            ("Đã thêm /{path} vào .gitignore", "Added /{path} to .gitignore"),
            ("Không ghi được .gitignore: {e}", "Could not write .gitignore: {e}"),
            ("Branch mới", "New branch"),
            ("Tag mới", "New tag"),
            ("Đổi tên branch", "Rename branch"),
            ("Reset branch hiện tại", "Reset current branch"),
            ("Checkout sau khi tạo", "Check out the new branch"),
            ("Tạo branch", "Create branch"),
            ("Message (tuỳ chọn: tạo annotated tag)", "Message (optional: makes an annotated tag)"),
            ("Tạo tag", "Create tag"),
            ("Đổi tên", "Rename"),
            ("Đưa branch hiện tại về {}.", "Move the current branch to {}."),
            ("Soft — giữ mọi thay đổi ở trạng thái stage", "Soft — keep all changes staged"),
            ("Mixed — giữ thay đổi trong working tree, chưa stage", "Mixed — keep changes in the working tree, unstaged"),
            ("Hard — XOÁ mọi thay đổi", "Hard — discard all changes"),
            ("Thay đổi chưa commit và các commit sau đó trên branch này sẽ mất.", "Uncommitted changes and later commits on this branch will be lost."),
            ("← Quay lại", "← Back"),
            ("Lịch sử", "History"),
            ("{} commit đã sửa file này — nhấp đúp để mở commit", "{} commit(s) touched this file — double-click to open the commit"),
            ("File nhị phân.", "Binary file"),
            ("Không có thay đổi", "No changes"),
            ("Không mở được {}: {e}", "Could not start {}: {e}"),
            ("↑ lùi {} dòng", "↑ {} lines back"),
            ("Tiến trình đã kết thúc.", "The process has exited."),
            ("Chạy lại", "Run again"),
            ("Tìm trong output", "Find in output"),
            ("Phân biệt hoa/thường", "Match case"),
            ("Không có kết quả", "No results"),
            ("Kết quả sau (Enter)", "Next match (Enter)"),
            ("Kết quả trước (Shift+Enter)", "Previous match (Shift+Enter)"),
            ("Đóng (Esc)", "Close (Esc)"),
            ("Đóng tab (Ctrl+Shift+W)", "Close (Ctrl+Shift+W)"),
            ("Terminal mới (Ctrl+Shift+T)", "New terminal (Ctrl+Shift+T)"),
            ("Chọn shell", "Choose a shell"),
            ("  ✓ mặc định", "  ✓ default"),
            ("Mặc định cho tab mới", "Default for new tabs"),
            ("Xoá màn hình và lịch sử cuộn", "Clear the screen and scrollback"),
            ("Tìm trong output (Ctrl+Shift+F)", "Find in output (Ctrl+Shift+F)"),
            ("Không có terminal nào đang mở. Bấm + để mở.", "All terminals are closed. Press + to open one."),
            ("Chia màn hình (Alt+Shift+D)", "Split pane (Alt+Shift+D)"),
            ("Chia dọc — cạnh nhau", "Split vertically — side by side"),
            ("Chia ngang — trên dưới", "Split horizontally — top and bottom"),
            ("Bỏ chia", "Remove split"),
            ("Sửa…", "Edit…"),
            ("Thêm kết nối SSH…", "Add SSH connection…"),
            ("Sửa kết nối SSH", "Edit SSH connection"),
            ("Kết nối SSH mới", "New SSH connection"),
            ("Máy", "Host"),
            ("File khoá", "Key file"),
            ("tuỳ chọn, vd. ~/.ssh/id_ed25519", "optional, e.g. ~/.ssh/id_ed25519"),
            ("Chọn…", "Browse…"),
            ("Mật khẩu (nếu có) bạn gõ trong terminal khi ssh hỏi — DevSuite không lưu mật khẩu.", "Type the password (if any) in the terminal when ssh asks — DevSuite does not store it."),
            ("Lưu & kết nối", "Save & connect"),
            ("Thêm server", "Add a server"),
            ("Chưa có server nào. Bấm + để thêm server SSH.", "No servers yet. Add one to see its CPU, memory, disks and services."),
            ("Chọn hoặc thêm một server.", "Pick or add a server."),
            ("Đang kết nối…", "Connecting…"),
            ("Thử lại", "Retry"),
            ("Tổng quan", "Overview"),
            ("Tiến trình", "Processes"),
            ("Dịch vụ", "Services"),
            ("Mạng & Docker", "Network & Docker"),
            ("Chạy lệnh", "Run command"),
            ("Tự làm mới mỗi 5 giây", "Refresh every 5 s"),
            ("Mở ssh trong Windows Terminal", "Open ssh in Windows Terminal"),
            ("Xoá server", "Delete server"),
            ("Sửa", "Edit"),
            ("Mở phiên ssh trong tab Terminal của DevSuite", "Open an ssh session in DevSuite's Terminal tab"),
            ("Người dùng", "User"),
            ("Lệnh", "Command"),
            ("Dừng", "Kill"),
            ("Lọc dịch vụ…", "Filter services…"),
            ("Trạng thái", "State"),
            ("Mô tả", "Description"),
            ("Lệnh shell, ví dụ: df -h", "Command, e.g. df -h"),
            ("Chạy", "Run"),
            ("Đang chạy…", "Running…"),
            ("Thêm server SSH", "Add server"),
            ("Sửa server", "Edit server"),
            ("Tên hiển thị", "Name"),
            ("192.168.1.10 hoặc server.example.com", "10.0.0.5 or example.com"),
            ("Cổng", "Port"),
            ("Đăng nhập bằng", "Sign in with"),
            ("Mật khẩu", "Password"),
            ("đã lưu (để trống để giữ nguyên)", "saved (leave empty to keep)"),
            ("Nhóm", "Group"),
            ("Production / Staging (tuỳ chọn)", "optional, e.g. Production"),
            ("Mật khẩu được mã hoá bằng Windows DPAPI: chỉ tài khoản Windows này giải mã được.", "The password is encrypted with Windows (DPAPI): only your Windows account can read it."),
            ("Lưu", "Save"),
            ("HỆ THỐNG", "SYSTEM"),
            ("Bộ nhớ", "Memory"),
            ("Dung lượng ổ đĩa", "Disks"),
            ("{pct:.0}% · trống {} / {} · {}", "{pct:.0}% · {} free of {} · {}"),
            ("Đang đăng nhập", "Signed in"),
            ("Card mạng", "Interfaces"),
            ("Cổng đang nghe", "Listening ports"),
            ("Luôn giữ trên máy này: OneDrive đang tải về", "Always kept on this device: OneDrive downloads it now"),
            ("Đã giải phóng dung lượng (chỉ giữ trên mạng)", "Space freed: online-only now"),
            ("Không tìm thấy thư mục OneDrive trên máy này. Hãy cài và đăng nhập ứng dụng OneDrive của Windows, hoặc dùng OneDrive trên web.", "No OneDrive folder on this PC. Install and sign in to the OneDrive app, or use OneDrive on the web."),
            ("Lên thư mục cha (Backspace)", "Parent folder (Backspace)"),
            ("Lọc trong thư mục…", "Filter this folder…"),
            ("OneDrive trên web", "OneDrive on the web"),
            ("Mở thư mục này trong Code", "Open this folder in Code"),
            ("Mở Terminal tại đây", "Open a terminal in this folder"),
            ("Mở thư mục này trong Arke", "Open this folder in Arke"),
            ("Mở thư mục này trong File Explorer", "Open this folder in File Explorer"),
            ("{} mục · {} · {} chỉ trên mạng", "{} items · {} · {} online-only"),
            ("Tên", "Name"),
            ("Sửa đổi", "Modified"),
            ("Kích thước", "Size"),
            ("Mở thư mục", "Open folder"),
            ("Mở trong Arke", "Open in Arke"),
            ("Mở thư mục chứa trong Arke", "Open containing folder in Arke"),
            ("Mở trong Mermaid", "Open in Mermaid"),
            ("Luôn giữ trên máy này{n}", "Always keep on this device{n}"),
            ("Giải phóng dung lượng{n}", "Free up space{n}"),
            ("Đổi tên…    F2", "Rename…    F2"),
            ("Xem trước trong Code", "Preview in Code"),
            ("Thư mục mới…", "New folder…"),
            ("Thư mục mới", "New folder"),
            ("Thư mục trống.", "This folder is empty."),
            ("Không có mục khớp.", "Nothing matches."),
            ("Chuột phải: giữ trên máy / giải phóng dung lượng, mở bằng Code, Arke…", "Right-click: keep on device / free up space, open in Arke…"),
            ("☁ Chỉ trên mạng", "☁ Online-only"),
            ("● Luôn giữ trên máy này", "● Always on this device"),
            ("✓ Có trên máy này", "✓ On this device"),
            ("Hôm nay %H:%M", "Today %H:%M"),
            ("{days} ngày trước", "{days} days ago"),
            ("Tạo", "Create"),
            ("Tên không hợp lệ: trống hoặc có một trong các ký tự \\ / : * ? \" < > |", "That name is not allowed: it is empty or has one of \\ / : * ? \" < > |"),
            ("{name} đã tồn tại", "{name} already exists"),
            ("Đã đổi tên thành {name}", "Renamed to {name}"),
            ("Đã tạo {name}", "Created {name}"),
            ("Không vẽ được sơ đồ (lỗi trình vẽ)", "The diagram could not be drawn (renderer error)"),
            ("Không mở được: {e}", "Could not open: {e}"),
            ("Đã lưu {}", "Saved {}"),
            ("Không lưu được: {e}", "Could not save: {e}"),
            ("Đã xuất {}", "Exported {}"),
            ("Không xuất được: {e}", "Could not export: {e}"),
            ("Mẫu", "Templates"),
            ("Mới", "New"),
            ("Mở file .mmd", "Open a .mmd file"),
            ("Lưu thành", "Save as"),
            ("Xuất PNG", "Export PNG"),
            ("Xuất SVG", "Export SVG"),
            ("Đã copy SVG vào clipboard", "SVG copied to the clipboard"),
            ("Đang vẽ…", "Drawing…"),
            ("Thu nhỏ (Ctrl+lăn chuột)", "Zoom out (Ctrl+wheel)"),
            ("Phóng to (Ctrl+lăn chuột)", "Zoom in (Ctrl+wheel)"),
            ("Vừa", "Fit"),
            ("Vừa khung (nhấp đúp vào vùng vẽ)", "Fit to the window (double-click the canvas)"),
            ("Kích thước thật", "Actual size"),
            ("Mở trong trình duyệt", "Open in browser"),
            ("Trang chủ", "Home"),
            ("Về trang đầu", "Back to the start page"),
            ("Tải lại", "Reload"),
            ("Không khởi động được WebView2: {e}", "Could not start WebView2: {e}"),
            ("Đang vẽ sơ đồ…", "Drawing diagram…"),
            ("Tự lưu: Tắt", "Auto Save: Off"),
            ("● Tự lưu", "● Auto Save"),
            ("● Tự lưu (khi rời)", "● Auto Save (focus)"),
            ("File: Mở thư mục…", "File: Open Folder…"),
            ("File: Mở file…", "File: Open File…"),
            ("File: File mới (Untitled)", "File: New Untitled File"),
            ("File: Lưu", "File: Save"),
            ("File: Lưu tất cả", "File: Save All"),
            ("File: Đóng thư mục", "File: Close Folder"),
            ("File: Bật/tắt tự lưu", "File: Toggle Auto Save"),
            ("View: Đóng editor", "View: Close Editor"),
            ("View: Đóng tất cả editor", "View: Close All Editors"),
            ("View: Bật/tắt Terminal", "View: Toggle Terminal"),
            ("Terminal: Terminal mới", "Terminal: New Terminal"),
            ("View: Bật/tắt Sidebar", "View: Toggle Sidebar"),
            ("View: Tìm trong thư mục", "View: Search in Folder"),
            ("View: Bật/tắt Word Wrap", "View: Toggle Word Wrap"),
            ("View: Bật/tắt Minimap", "View: Toggle Minimap"),
            ("View: Tăng cỡ chữ", "View: Bigger Editor Font"),
            ("View: Giảm cỡ chữ", "View: Smaller Editor Font"),
            ("Editor: Đi tới dòng…", "Editor: Go to Line…"),
            ("Editor: Tìm", "Editor: Find"),
            ("Editor: Thay thế", "Editor: Replace"),
            ("Editor: Bật/tắt comment dòng", "Editor: Toggle Line Comment"),
            ("Editor: Đổi ngôn ngữ…", "Editor: Change Language…"),
            ("Editor: Đổi CRLF/LF", "Editor: Toggle CRLF/LF"),
            ("Search: Thay thế trong thư mục", "Search: Replace in Folder"),
            ("Git: Mở repository trong Git", "Git: Open Repository in Git"),
            ("Explorer: Hiện file hiện tại", "Explorer: Reveal Active File"),
            ("Markdown: Mở preview", "Markdown: Open Preview to the Side"),
            ("Mở một thư mục trước.", "Open a folder first."),
            ("Đang tìm…", "Searching…"),
            ("Chưa mở thư mục.", "No folder open."),
            ("Đang tải…", "Loading…"),
            ("Nhập commit message", "Type a commit message first"),
            ("Lưu lỗi: {e}", "Save failed: {e}"),
            ("{total} kết quả trong {} file{}", "{total} results in {} files{}"),
            (" (đã giới hạn)", " (limit reached)"),
            // code.rs fills the last {} with " (đã giới hạn)" as it is: this longer template takes the whole text.
            ("{total} kết quả trong {} file (đã giới hạn)", "{total} results in {} files (limit reached)"),
            ("Không có thay đổi.", "No changes."),
            ("Không có khác biệt.", "No differences."),
            ("Đã commit", "Committed"),
            ("Mở file", "Open File"),
            ("Preview dùng cho file Markdown, Mermaid và SVG", "Preview works for Markdown, Mermaid and SVG files"),
            ("Ẩn panel (Ctrl+`)", "Hide panel (Ctrl+`)"),
            ("Dừng terminal", "Kill terminal"),
            ("Chưa mở thư mục", "No folder open"),
            ("Mở thư mục…", "Open Folder…"),
            ("Thu gọn tất cả", "Collapse All"),
            ("File mới…", "New File…"),
            ("Mở trong Git", "Open in Git"),
            ("Hiện trong Arke", "Reveal in Arke"),
            ("Copy đường dẫn tương đối", "Copy Relative Path"),
            ("Đổi tên…      F2", "Rename…      F2"),
            ("Xoá       Del", "Delete       Del"),
            ("Tìm kiếm (Enter)", "Search (Enter)"),
            ("Nguyên từ", "Match Whole Word"),
            ("Dùng biểu thức chính quy", "Use Regular Expression"),
            ("Thay thế", "Replace"),
            ("Thay tất cả", "Replace All"),
            ("Thay tất cả kết quả và lưu xuống file (Ctrl+Enter)", "Replace in every file found and save (Ctrl+Enter)"),
            ("Thư mục không phải git repository.", "This folder is not a git repository."),
            ("Khởi tạo repository", "Initialize Repository"),
            ("Commit message (Ctrl+Enter để commit)", "Message (Ctrl+Enter to commit)"),
            ("✓ Commit tất cả", "✓ Commit All"),
            ("Mở thay đổi", "Open Changes"),
            ("⧉ Mở preview", "⧉ Open Preview"),
            ("Mở bằng ứng dụng mặc định", "Open with the default app"),
            ("Trình soạn thảo native viết bằng Rust", "Editing evolved — in native Rust"),
            ("Mở file…", "Open File…"),
            ("File mới", "New File"),
            ("Mở nhanh file", "Quick open file"),
            ("Bảng lệnh", "Command palette"),
            ("Tìm trong thư mục", "Search in folder"),
            ("Bật/tắt Terminal", "Toggle terminal"),
            ("Chuyển ứng dụng", "Switch tool"),
            ("Đóng        Ctrl+W", "Close        Ctrl+W"),
            ("Đóng các tab khác", "Close Others"),
            ("Đóng tất cả", "Close All"),
            ("Không hiển thị được ảnh: {e}", "Could not show this image: {e}"),
            ("File nguồn đã đóng.", "The source file was closed."),
            ("Bật/tắt thay thế", "Toggle Replace"),
            ("Tìm", "Find"),
            ("Đã thay {n} chỗ", "Replaced {n} occurrences"),
            ("Bật/tắt Terminal (Ctrl+`)", "Toggle Terminal (Ctrl+`)"),
            ("Chọn ngôn ngữ", "Select Language Mode"),
            ("Đổi kiểu xuống dòng", "Toggle End of Line Sequence"),
            ("Dòng {l}, Cột {c} (đã chọn {n})", "Ln {l}, Col {c} ({n} selected)"),
            ("Dòng {l}, Cột {c}", "Ln {l}, Col {c}"),
            ("Đi tới dòng (Ctrl+G)", "Go to Line (Ctrl+G)"),
            ("Bấm để đổi kiểu tự lưu (Tắt / Sau một lúc / Khi rời editor)", "Click to change auto save (Off / After delay / On focus change)"),
            ("Đi tới dòng {n}", "Go to line {n}"),
            ("Nhập số dòng từ 1 đến {}", "Type a line number between 1 and {}"),
            ("Đang lập chỉ mục file…", "Indexing files…"),
            ("Mở gần đây: {}", "Open Recent: {}"),
            ("Tìm file theo tên… (gõ : để đi tới dòng)", "Search files by name (type : to go to a line)"),
            ("> Lệnh…", "> Type a command"),
            ("Tên (có thể gồm thư mục con, vd: src/app.js)", "name, or path/with/folders"),
            ("Xoá vĩnh viễn \"{}\"{}?", "Permanently delete \"{}\"{}?"),
            (" và toàn bộ nội dung", " and everything in it"),
            // The same for " và toàn bộ nội dung" in the delete question.
            ("Xoá vĩnh viễn \"{}\" và toàn bộ nội dung?", "Permanently delete \"{}\" and everything in it?"),
            ("Không thể hoàn tác.", "This cannot be undone."),
            ("Lưu thay đổi của \"{name}\"?", "Save the changes to \"{name}\"?"),
            ("Thay đổi sẽ mất nếu không lưu.", "Your changes are lost if you don't save them."),
            ("Thay thế trong thư mục", "Replace in Folder"),
            ("Thay {n} chỗ \"{}\" bằng \"{}\" trong {} file?", "Replace {n} occurrences of \"{}\" with \"{}\" in {} files?"),
            ("File đang mở chưa lưu sẽ được bỏ qua.", "Files with unsaved changes are skipped."),
            ("Không lưu", "Don't Save"),
            ("đã tồn tại", "already exists"),
            ("Đã có file hoặc thư mục trùng tên", "A file or folder with that name already exists"),
            ("Chọn một commit để xem thay đổi", "Select a commit to see its changes"),
            ("Thay đổi chưa commit", "Uncommitted changes"),
            // The backend names the first row of the commit graph.
            ("Thay đổi chưa commit ({n})", "Uncommitted changes ({n})"),
            ("Tất cả commit", "All commits"),
            ("Review thay đổi (working tree hoặc branch) trước khi merge vào branch đích: file, vấn đề tự phát hiện, commit", "Review changes (working tree or a branch) before merging into the target branch: files, detected issues, commits"),
            ("So sánh branch", "Compare branches"),
            ("So sánh hai branch: commit và file khác nhau", "Compare two branches: differing commits and files"),
            ("So sánh {name} với branch hiện tại", "Compare {name} with the current branch"),
            ("Tác giả", "Author"),
            ("Ngày", "Date"),
            ("vừa xong", "just now"),
            ("{} phút trước", "{} min ago"),
            ("{} giờ trước", "{} h ago"),
            ("{} ngày trước", "{} days ago"),
            ("Lỗi", "Error"),
            ("Cảnh báo", "Warning"),
            ("Gợi ý", "Hint"),
            ("So sánh", "Compare"),
            ("Working tree ({head_name} + chưa commit)", "Working tree ({head_name} + uncommitted)"),
            ("→ vào", "→ into"),
            ("Đổi chiều so sánh", "Swap sides"),
            ("· đã xem {}/{}", "· viewed {}/{}"),
            ("Copy báo cáo", "Copy report"),
            ("Đã copy báo cáo review", "Review report copied"),
            ("Đang phân tích thay đổi…", "Analysing changes…"),
            ("Vấn đề ({})", "Issues ({})"),
            ("Không có khác biệt giữa {} và {}.", "No differences between {} and {}."),
            // A review error written by the backend.
            ("Không tìm được điểm chung giữa {base} và {tip}: {err}", "No common ancestor of {base} and {tip}: {err}"),
            ("Đã xem", "Viewed"),
            ("Không phát hiện vấn đề nào trong các dòng được thêm.", "No issues found in the added lines."),
            ("Chưa có commit nào (chỉ có thay đổi chưa commit).", "No commits yet (only uncommitted changes)."),
            ("Xem commit trong đồ thị", "Show the commit in the graph"),
            ("File trước", "Previous file"),
            ("File sau", "Next file"),
            ("Không có gì để review.", "Nothing to review."),
            ("\nVấn đề:\n", "\nIssues:\n"),
            // Review findings written by the backend (crates/suite, gitx.rs); the Git tab shows them through tf.
            ("Còn dấu xung đột merge", "Merge conflict marker left in"),
            ("Khoá riêng tư (private key) trong mã nguồn", "Private key in the source"),
            ("Có vẻ là AWS access key", "Looks like an AWS access key"),
            ("Có vẻ là token/API key thật (GitHub, Slack, Google, Stripe…)", "Looks like a real token/API key (GitHub, Slack, Google, Stripe…)"),
            ("Mật khẩu / secret viết cứng trong code", "Hard-coded password / secret"),
            ("Câu lệnh debugger", "debugger statement"),
            ("console.log còn sót", "Leftover console.log"),
            ("Test bị focus (.only) — các test khác sẽ không chạy", "Focused test (.only) — the other tests will not run"),
            ("dbg!() còn sót", "Leftover dbg!()"),
            ("todo!() / unimplemented!() sẽ panic khi chạy", "todo!() / unimplemented!() panics at run time"),
            ("unwrap()/expect() có thể panic — cân nhắc xử lý lỗi", "unwrap()/expect() can panic — consider handling the error"),
            ("Hàm debug PHP còn sót", "Leftover PHP debug call"),
            ("breakpoint()/pdb còn sót", "Leftover breakpoint()/pdb"),
            ("System.out.println — nên dùng logger", "System.out.println — use a logger"),
            ("fmt.Println — nên dùng logger", "fmt.Println — use a logger"),
            ("SELECT * — nên liệt kê cột cụ thể", "SELECT * — list the columns you need"),
            ("eval() nguy hiểm", "eval() is dangerous"),
            ("TODO / FIXME mới thêm", "New TODO / FIXME"),
            ("File bí mật (.env / khoá) không nên commit", "Secret file (.env / key): do not commit it"),
            ("Dòng dài hơn 200 ký tự", "Line longer than 200 characters"),
            ("Khoảng trắng thừa cuối dòng", "Trailing whitespace"),
            ("Gắn lại", "Re-dock"),
            ("Lịch", "Calendar"),
            ("Mở {label} ({cmd}) trong tab mới", "Open {label} ({cmd}) in a new tab"),
            ("Ctrl+Shift+T tab mới · Ctrl+Shift+W đóng · Ctrl+= / Ctrl+- cỡ chữ · chuột phải: copy/dán", "Ctrl+Shift+T new tab · Ctrl+Shift+W close · Ctrl+= / Ctrl+- font size · right click: copy/paste"),
            ("Ngôn ngữ", "Language"),
            ("Giao diện", "Appearance"),
            ("Nền", "Background"),
            ("Màu nền tuỳ chỉnh", "Custom background"),
            ("Dùng nền chung cho mọi tool", "Same background for every tool"),
            ("Database và API dùng màu riêng (giống bản web)", "Database and API keep their own colours (as in the web app)"),
            ("Bỏ màu tuỳ chỉnh", "Clear custom colour"),
            ("Cài đặt: ngôn ngữ, giao diện, nền", "Settings: language, appearance, background"),
            ("Màu nhấn", "Accent colour"),
            ("%%{init}%% trong code được ưu tiên hơn.", "%%{init}%% in the code wins."),
            ("Tự vẽ", "Auto render"),
            ("Tự vẽ lại khi gõ (giống Auto sync của mermaid.live)", "Redraw while typing (like mermaid.live's Auto sync)"),
            ("Vẽ", "Render"),
            ("Có thay đổi chưa vẽ", "Changes not rendered yet"),
            ("Thoát", "Exit"),
            ("Toàn màn", "Full view"),
            ("Chỉ xem sơ đồ (Esc để thoát)", "Diagram only (Esc to leave)"),
            ("Tài liệu", "Docs"),
            ("Chia sẻ", "Share"),
            ("Copy link mermaid.live", "Copy mermaid.live link"),
            ("Đã copy link mermaid.live", "Copied the mermaid.live link"),
            ("Mở trên mermaid.live", "Open in mermaid.live"),
            ("Mở trình duyệt với nội dung sơ đồ này", "Opens the browser with this diagram"),
            ("Copy link ảnh PNG (mermaid.ink)", "Copy PNG image link (mermaid.ink)"),
            ("Đã copy link ảnh", "Copied the image link"),
            ("Copy link ảnh SVG (mermaid.ink)", "Copy SVG image link (mermaid.ink)"),
            ("Copy Markdown", "Copy Markdown"),
            ("Đã copy Markdown", "Copied as Markdown"),
            ("Link chứa toàn bộ nội dung sơ đồ.", "Links contain the whole diagram text."),
            ("Xuất", "Export"),
            ("Cỡ PNG", "PNG size"),
            ("Nền trong suốt", "Transparent background"),
            ("Xuất PNG…", "Export PNG…"),
            ("Xuất SVG…", "Export SVG…"),
            ("Copy ảnh PNG", "Copy PNG image"),
            ("Đã copy ảnh vào clipboard", "Copied the image to the clipboard"),
            ("Copy mã SVG", "Copy SVG code"),
            ("dòng", "lines"),
            ("ký tự", "chars"),
            ("Lỗi cú pháp", "Syntax error"),
            ("Vẽ trong", "Rendered in"),
            ("Cấu hình Mermaid (JSON), giống tab Config của mermaid.live.", "Mermaid configuration (JSON), like mermaid.live's Config tab."),
            ("Hỗ trợ: theme, themeVariables (primaryColor, lineColor, textColor, background, fontSize…), nodeSpacing, rankSpacing.", "Supported: theme, themeVariables (primaryColor, lineColor, textColor, background, fontSize…), nodeSpacing, rankSpacing."),
            ("⚠ JSON không hợp lệ: đang bỏ qua cấu hình", "⚠ Invalid JSON: the configuration is ignored"),
            ("Thứ tự ưu tiên: %%{init: {...}}%% trong code → Theme trên thanh công cụ → \"theme\" ở đây. Để Theme = \"Theo app\" thì \"theme\" ở đây mới có tác dụng.", "Order: %%{init: {...}}%% in the code → Theme in the toolbar → \"theme\" here. Set Theme to \"Follow app\" for \"theme\" here to apply."),
            ("Lưu phiên bản", "Save version"),
            ("Ghim nội dung hiện tại vào lịch sử", "Pin the current text in the history"),
            ("Đã lưu phiên bản", "Version saved"),
            ("Xoá hết (trừ đã ghim)", "Clear all (keep pinned)"),
            ("Tự lưu khi sơ đồ vẽ được (tối đa 1 lần/phút), khi mở file, đổi mẫu hoặc lưu.", "Saved automatically when the diagram renders (at most once a minute), on open, template change or save."),
            ("Chưa có phiên bản nào.", "No versions yet."),
            ("Khôi phục", "Restore"),
            ("Bỏ ghim", "Unpin"),
            ("Ghim", "Pin"),
            ("Copy nội dung", "Copy text"),
            ("Đã khôi phục phiên bản (bản trước đó vẫn nằm trong lịch sử)", "Version restored (the previous text is still in the history)"),
            ("Vừa khung", "Fit to view"),
            ("Bấm để xem đầy đủ", "Click for the full message"),
            ("Dòng {l}", "Line {l}"),
            ("Chép lệnh", "Copy command"),
            ("Gõ Việt", "Vietnamese"),
            ("+ Thêm", "+ Add"),
            ("Tìm theo tiêu đề, thẻ, mã…", "Search title, tags, code…"),
            ("Xóa tìm kiếm", "Clear search"),
            ("Đoạn mã mới (Ctrl+N)", "New snippet (Ctrl+N)"),
            ("Nhập", "Import"),
            ("Nhập từ tệp JSON", "Import from a JSON file"),
            ("Xuất toàn bộ ra tệp JSON", "Export everything to a JSON file"),
            ("Nhập đoạn mã", "Import snippets"),
            ("Xuất đoạn mã", "Export snippets"),
            ("Thẻ", "Tags"),
            ("Bỏ lọc", "Clear filters"),
            ("Chưa có đoạn mã nào", "No snippets yet"),
            ("Tạo đoạn mã đầu tiên hoặc nhập từ tệp JSON.", "Create your first snippet or import a JSON file."),
            ("Tạo đoạn mã", "New snippet"),
            ("Không tìm thấy đoạn mã phù hợp", "No matching snippets"),
            ("Thử từ khóa khác hoặc bỏ bớt bộ lọc.", "Try other words or remove some filters."),
            ("Chưa chọn đoạn mã", "No snippet selected"),
            ("Chọn một đoạn mã trong danh sách để xem và sửa.", "Pick a snippet in the list to view and edit it."),
            ("Xóa", "Delete"),
            ("Nhân bản", "Duplicate"),
            ("Sao chép", "Copy"),
            ("Sao chép mã (Ctrl+Enter)", "Copy the code (Ctrl+Enter)"),
            ("+ thẻ", "+ tag"),
            ("Bỏ thẻ", "Remove tag"),
            ("Mô tả ngắn (không bắt buộc)", "Short description (optional)"),
            ("Dán hoặc gõ mã ở đây…", "Paste or type code here…"),
            ("Tạo biến bằng", "Make placeholders with"),
            ("Biến:", "Placeholders:"),
            ("Điền giá trị", "Fill in values"),
            ("Xem trước", "Preview"),
            ("Sao chép bản gốc", "Copy template"),
            ("Đã sao chép bản gốc", "Template copied"),
            ("Hủy", "Cancel"),
            ("Xóa đoạn mã?", "Delete snippet?"),
            ("Đoạn mã mới", "New snippet"),
            (" (bản sao)", " (copy)"),
            ("(không tên)", "(untitled)"),
            ("Mặc định: {}", "Default: {}"),
            ("{} đoạn mã", "{} snippets"),
            ("{} / {} đoạn mã", "{} / {} snippets"),
            ("{} dòng · {} ký tự · {}", "{} lines · {} chars · {}"),
            ("Đã sao chép \"{}\"", "Copied \"{}\""),
            ("\"{}\" sẽ bị xóa khỏi thư viện. Không thể hoàn tác.", "\"{}\" will be removed from the library. This cannot be undone."),
            ("Đã nhập {} đoạn mã, bỏ qua {} trùng", "Imported {} snippets, skipped {} duplicates"),
            ("Đã xuất {} đoạn mã ra {}", "Exported {} snippets to {}"),
            ("Không nhập được: {}", "Import failed: {}"),
            ("Không xuất được: {}", "Export failed: {}"),
            ("Không lưu được thư viện đoạn mã: {}", "Could not save the snippet library: {}"),
            ("Không đọc được tệp đoạn mã: {}", "Could not read the snippet file: {}"),
            ("Tệp đoạn mã bị lỗi ({}), đã sao lưu sang {}", "The snippet file is damaged ({}); a copy was saved to {}"),
            ("Hoàn tác commit cuối, giữ thay đổi", "Undo last commit, keep changes"),
            ("Bỏ commit gần nhất nhưng giữ nguyên các tệp đã sửa.", "Drops the latest commit but keeps the edited files."),
            ("Tạo nhánh mới từ nhánh chính", "New branch from the main branch"),
            ("Lấy bản mới nhất rồi tạo nhánh.", "Fetches the latest, then creates the branch."),
            ("Xóa các nhánh local đã merge", "Delete merged local branches"),
            ("Xóa mọi nhánh local đã merge vào nhánh chính.", "Deletes every local branch merged into the main branch."),
            ("Chạy container với cổng và volume", "Run a container with a port and a volume"),
            ("Chạy nền, tự khởi động lại, gắn thư mục hiện tại.", "Runs in the background, restarts itself, mounts the current folder."),
            ("Mở shell trong container", "Open a shell in a container"),
            ("Dọn dẹp Docker", "Docker cleanup"),
            ("Xóa container dừng, image treo, mạng và cache build không dùng.", "Removes stopped containers, dangling images, unused networks and build cache."),
            ("Tìm bản ghi trùng lặp", "Find duplicate rows"),
            ("Các giá trị xuất hiện nhiều hơn một lần.", "Values that appear more than once."),
            ("Kích thước các bảng (PostgreSQL)", "Table sizes (PostgreSQL)"),
            ("20 bảng lớn nhất, gồm cả index.", "The 20 largest tables, indexes included."),
            ("Phân trang", "Pagination"),
            ("Tìm tiến trình đang dùng cổng", "Find the process using a port"),
            ("Cho biết tiến trình nào đang nghe trên một cổng.", "Shows which process listens on a port."),
            ("Tìm chữ trong các tệp", "Search text in files"),
            ("Tìm đệ quy, như grep -rn.", "Recursive search, like grep -rn."),
            ("Nén thư mục thành zip", "Zip a folder"),
            ("'+' là dấu cách (form)", "'+' is a space (form)"),
            ("Bỏ tệp, quay lại văn bản", "Remove the file, back to text"),
            ("Chuẩn", "Standard"),
            ("Chưa chọn tệp", "No file chosen"),
            ("Chưa có token", "No token yet"),
            ("Chưa tới thời điểm hiệu lực", "Not valid yet"),
            ("Chỉ giải mã ngay trên máy này: không kiểm tra chữ ký, không gửi đi đâu. Dù vậy, hạn chế dán token thật còn hiệu lực.", "Decoded on this computer only: the signature is not checked and nothing is sent anywhere. Still, avoid pasting real tokens that are still valid."),
            ("Chọn hoặc kéo thả một tệp: tính hash ngay trên máy, tệp lớn có thanh tiến độ.", "Choose or drop a file: hashed on this computer, with progress for big files."),
            ("Chọn tệp khác…", "Choose another file…"),
            ("Chọn tệp", "Choose a file"),
            ("Chọn tệp…", "Choose file…"),
            ("Chữ hoa", "Upper case"),
            ("Cách byte bằng dấu cách", "Space between bytes"),
            ("Còn hạn", "Not expired"),
            ("Có dấu = ở cuối", "= padding"),
            ("Cả URL", "Full URL"),
            ("Data URL thiếu dấu phẩy trước dữ liệu", "Data URL has no comma before the data"),
            ("Dán Base64 cần giải mã…", "Paste Base64 to decode…"),
            ("Dán HTML có &lt; &#233; …", "Paste HTML with &lt; &#233; …"),
            ("Dán JWT (eyJhbGciOi…), có thể kèm \"Bearer \"…", "Paste a JWT (eyJhbGciOi…), \"Bearer \" is fine…"),
            ("Dán chuỗi có %XX cần giải mã…", "Paste text with %XX to decode…"),
            ("Dán chuỗi có \\u00e9 \\u{1f600} …", "Paste text with \\u00e9 \\u{1f600} …"),
            ("Dán chuỗi hex, ví dụ 48 65 6c 6c 6f…", "Paste hex, e.g. 48 65 6c 6c 6f…"),
            ("Dán hash, ví dụ từ trang tải về…", "Paste a hash, e.g. from the download page…"),
            ("Dán một JWT để xem header, payload và thời hạn.", "Paste a JWT to see its header, payload and expiry."),
            ("Giải mã", "Decode"),
            ("Gõ hoặc dán thông điệp cần ký…", "Type or paste the message to sign…"),
            ("Gõ hoặc dán văn bản cần tính hash…", "Type or paste text to hash…"),
            ("Gõ hoặc dán văn bản, hoặc kéo thả một tệp vào đây…", "Type or paste text, or drop a file here…"),
            ("Gõ hoặc dán văn bản…", "Type or paste text…"),
            ("Hiện khoá", "Show key"),
            ("Hãy chọn một tệp, không phải thư mục", "Choose a file, not a folder"),
            ("Khoá bí mật", "Secret key"),
            ("Khoá chỉ nằm trong bộ nhớ của trang này, không được lưu hay gửi đi.", "The key stays in this page's memory only; it is never saved or sent."),
            ("Khoá dạng hex, ví dụ 0b0b0b…", "Key as hex, e.g. 0b0b0b…"),
            ("Khoá dạng văn bản", "Key as text"),
            ("Khoá:", "Key:"),
            ("Không có chữ ký", "No signature"),
            ("Không có exp", "No exp"),
            ("Không khớp với hash nào ở dưới", "Matches none of the hashes below"),
            ("Không ký (alg none)", "Unsigned (alg none)"),
            ("Ký tự cuối không hợp lệ (dữ liệu bị cắt?)", "Invalid last character (truncated data?)"),
            ("Kết quả dài: chỉ hiện một phần, nút Sao chép lấy toàn bộ.", "Long result: only part is shown, Copy takes all of it."),
            ("Kết quả hiện ngay khi bạn gõ.", "The result appears as you type."),
            ("Lưu dữ liệu đã giải mã", "Save decoded data"),
            ("Lưu tệp…", "Save file…"),
            ("Lẫn cả hai bảng chữ: '+' '/' (chuẩn) và '-' '_' (URL-safe)", "Mixes both alphabets: '+' '/' (standard) and '-' '_' (URL-safe)"),
            ("Mã hoá cả ký tự ngoài ASCII", "Also encode non-ASCII characters"),
            ("Mã hoá", "Encode"),
            ("Mở tệp…", "Open file…"),
            ("Nhận cả hai bảng chữ, có hoặc không có dấu =", "Accepts both alphabets, with or without = padding"),
            ("So với hash mong đợi", "Compare with expected hash"),
            ("Số dấu '=' ở cuối không đúng", "Wrong number of '=' at the end"),
            ("Thành phần", "Component"),
            ("Thông điệp (UTF-8)", "Message (UTF-8)"),
            ("Tệp", "File"),
            ("Văn bản (UTF-8)", "Text (UTF-8)"),
            ("Văn bản", "Text"),
            ("Xoá đầu vào", "Clear input"),
            ("exp · hết hạn", "exp · expires"),
            ("iat · phát hành", "iat · issued"),
            ("nbf · hiệu lực từ", "nbf · valid from"),
            ("ngoài phạm vi ngày", "out of date range"),
            ("như encodeURI: giữ : / ? # & =", "like encodeURI: keeps : / ? # & ="),
            ("như encodeURIComponent", "like encodeURIComponent"),
            ("Đang tính hash…", "Hashing…"),
            ("Đây là JWE (5 phần, đã mã hoá): không đọc được nội dung khi không có khoá", "This is a JWE (5 parts, encrypted): its content cannot be read without the key"),
            ("Đã huỷ", "Cancelled"),
            ("Đã hết hạn", "Expired"),
            ("Đã sao chép kết quả", "Result copied"),
            ("Đầu vào", "Input"),
            ("Đổi chỗ: đưa kết quả lên đầu vào và đảo chiều", "Swap: move the result to the input and reverse direction"),
            ("Độ dài không hợp lệ: thiếu hoặc thừa một ký tự", "Invalid length: one character missing or extra"),
            ("Ẩn khoá", "Hide key"),
            ("'%' ở vị trí {} không theo sau bởi 2 chữ số hex", "'%' at position {} is not followed by 2 hex digits"),
            ("Base64 không hợp lệ: {}", "Invalid Base64: {}"),
            ("Chữ ký: {} byte (không được kiểm tra)", "Signature: {} bytes (not verified)"),
            ("Dấu '=' chỉ được ở cuối (ký tự {})", "'=' is only allowed at the end (character {})"),
            ("Giờ máy: {} · {}", "Local time: {} · {}"),
            ("JWT cần 3 phần cách nhau bởi dấu chấm (header.payload.signature), ở đây có {}", "A JWT needs 3 dot-separated parts (header.payload.signature), this has {}"),
            ("Khoá hex không hợp lệ: {}", "Invalid hex key: {}"),
            ("Không khớp (cùng độ dài với {} nhưng khác giá trị)", "No match (same length as {} but a different value)"),
            ("Không lưu được tệp: {}", "Could not save the file: {}"),
            ("Không mở được tệp: {}", "Could not open the file: {}"),
            ("Khớp {}", "Matches {}"),
            ("Ký tự không hợp lệ '{}' ở vị trí {}", "Invalid character '{}' at position {}"),
            ("Ký tự không phải hex '{}' ở vị trí {}", "Non-hex character '{}' at position {}"),
            ("Kết quả không phải UTF-8 hợp lệ (byte lỗi ở vị trí {} sau khi giải mã)", "The result is not valid UTF-8 (bad byte at position {} after decoding)"),
            ("Lỗi đọc tệp: {}", "Error reading the file: {}"),
            ("Nửa cặp surrogate \\u{} ở vị trí {} thiếu nửa sau", "High surrogate \\u{} at position {} has no low half"),
            ("Nửa sau surrogate \\u{} ở vị trí {} đứng một mình", "Low surrogate \\u{} at position {} stands alone"),
            ("Số chữ số hex lẻ ({}): thiếu một chữ số", "Odd number of hex digits ({}): one digit missing"),
            ("Thiếu '}' sau \\u{ ở vị trí {}", "Missing '}' after \\u{ at position {}"),
            ("Tệp quá lớn ({}) để chuyển thành văn bản: tối đa 10 MB. Dùng Hash cho tệp lớn.", "The file is too big ({}) to turn into text: 10 MB at most. Use Hash for big files."),
            ("\\u ở vị trí {} cần đúng 4 chữ số hex", "\\u at position {} needs exactly 4 hex digits"),
            ("\\u{{}} ở vị trí {} không phải ký tự hợp lệ", "\\u{{}} at position {} is not a valid character"),
            ("{}: JSON không hợp lệ ({})", "{}: invalid JSON ({})"),
            ("{}: không phải văn bản UTF-8", "{}: not UTF-8 text"),
            ("Dữ liệu giải mã ({}) không phải văn bản UTF-8: byte lỗi đầu tiên ở vị trí {}. Có thể đây là tệp nhị phân, hãy lưu thành tệp.", "The decoded data ({}) is not UTF-8 text: first bad byte at position {}. It may be a binary file; save it as a file."),
            ("sau {} giây", "in {} s"),
            ("{} giây trước", "{} s ago"),
            ("sau {} phút", "in {} min"),
            ("sau {} giờ", "in {} h"),
            ("sau {} ngày", "in {} days"),
            ("{} ký tự · {} byte", "{} chars · {} bytes"),
            ("Đã sao chép {}", "Copied {}"),
            ("Lọc index hoặc alias…", "Filter indices or aliases…"),
            ("Hiện index ẩn (.)", "Show hidden indices (.)"),
            ("{} / {} index", "{} / {} indices"),
            ("+ Index mới", "+ New index"),
            ("Ngày tạo", "Created"),
            ("Không có index nào khớp", "No index matches"),
            ("Đổi bộ lọc, chọn Tất cả hoặc hiện index ẩn.", "Change the filter, pick All or show hidden indices."),
            ("Sửa document…", "Edit document…"),
            ("Chỉ sửa được khi tìm trong một index cụ thể (không phải mẫu, alias hay data stream).", "Documents can be edited only when searching one concrete index (not a pattern, alias or data stream)."),
            ("Chọn index rồi tìm", "Pick an index and search"),
            ("Để trống truy vấn để xem mọi document.", "Leave the query empty to see every document."),
            ("Chạy {} request", "Run {} requests"),
            ("Chạy các request trong vùng chọn, theo thứ tự, hoặc request tại con trỏ (Ctrl+Enter)", "Run the requests in the selection, in order, or the request at the cursor (Ctrl+Enter)"),
            ("Chạy tất cả", "Run all"),
            ("Chạy mọi request của console, từ trên xuống", "Run every request in the console, top to bottom"),
            ("Không gửi các request còn lại (request đang chạy vẫn chạy hết)", "Don't send the remaining requests (the running one still finishes)"),
            ("{} request được chọn", "{} requests selected"),
            ("KẾT QUẢ", "RESPONSE"),
            ("Thành công. Backend chưa trả mã HTTP của câu trả lời thành công.", "Success. The backend does not give the HTTP code of successful answers yet."),
            ("Đặt con trỏ vào một request (hoặc chọn nhiều request) rồi nhấn Ctrl+Enter để xem kết quả.", "Put the cursor in a request (or select several) and press Ctrl+Enter to see the result."),
            ("Document phải là một object JSON { … }.", "A document must be a JSON object { … }."),
            ("Dòng {}, cột {}: {}", "Line {}, column {}: {}"),
            ("{} khoá", "{} keys"),
            ("Cây", "Tree"),
            ("Kèm mặc định", "Include defaults"),
            ("Lọc khoá hoặc giá trị…", "Filter keys or values…"),
            ("Không có khoá nào khớp.", "No key matches."),
            ("MẶC ĐỊNH", "DEFAULTS"),
            ("Nhấp để sao chép", "Click to copy"),
            ("Sửa settings…", "Edit settings…"),
            ("Gửi PUT /index/_settings với các settings động (replicas, refresh_interval…)", "Send PUT /index/_settings with the dynamic settings (replicas, refresh_interval…)"),
            ("Sửa document", "Edit document"),
            ("Request sẽ gửi (thay toàn bộ _source của document):", "Request to send (replaces the document's whole _source):"),
            ("if_seq_no: nếu document đã bị sửa từ lúc mở, cluster từ chối (409) thay vì ghi đè.", "if_seq_no: if the document changed since it was opened, the cluster refuses (409) instead of overwriting."),
            ("Lưu document {}", "Save document {}"),
            ("JSON hợp lệ", "Valid JSON"),
            ("Lưu…", "Save…"),
            ("Định dạng", "Format"),
            ("Các request này xoá hoặc ghi đè dữ liệu. Chạy chúng?", "These requests delete or overwrite data. Run them?"),
            ("File: Bật/tắt xoá khoảng trắng cuối dòng khi lưu", "File: Toggle Trim Trailing Whitespace on Save"),
            ("Xoá khoảng trắng cuối dòng khi lưu: Bật", "Trim trailing whitespace on save: On"),
            ("Xoá khoảng trắng cuối dòng khi lưu: Tắt", "Trim trailing whitespace on save: Off"),
            ("Thu phóng trang. Bấm hoặc Ctrl+0 để về 100%", "Page zoom. Click or press Ctrl+0 to reset to 100%"),
            ("Quay lại", "Back"),
            ("Về danh sách thay đổi (hỏi trước nếu còn lựa chọn chưa lưu)", "Back to the changes (asks first if choices are unsaved)"),
            ("Chọn bản của họ cho mọi xung đột", "Use theirs for every conflict"),
            ("Chọn bản của mình cho mọi xung đột", "Use ours for every conflict"),
            ("Xung đột trước (Shift+F7, Alt+↑)", "Previous conflict (Shift+F7, Alt+↑)"),
            ("Xung đột sau (F7, Alt+↓)", "Next conflict (F7, Alt+↓)"),
            ("Xung đột {}/{total}", "Conflict {}/{total}"),
            ("Còn {remaining} xung đột", "{remaining} conflicts left"),
            ("Đã giải quyết hết", "All resolved"),
            ("{done}/{total} đã chọn", "{done}/{total} chosen"),
            ("Đã sửa tay", "Edited by hand"),
            ("chọn lại ở tab Xung đột sẽ hỏi trước khi ghi đè", "picking again in Conflicts asks before overwriting"),
            ("Chưa chọn", "Not chosen"),
            ("Nhấp lần nữa để bỏ chọn", "Click again to clear"),
            ("Dùng phần này trong kết quả", "Use this in the result"),
            ("Không có dấu xung đột trong file này", "No conflict markers in this file"),
            ("Có thể một bên đã xoá hoặc đổi tên file. Lưu để đánh dấu đã giải quyết, hoặc chọn bản của mình / của họ từ menu chuột phải của file.", "One side may have deleted or renamed the file. Save to mark it resolved, or pick ours / theirs from the file's right-click menu."),
            ("Ghi đè kết quả đã sửa tay?", "Overwrite the hand-edited result?"),
            ("Ghi đè", "Overwrite"),
            ("Bạn đã sửa tay tab Kết quả. Lấy hết {} sẽ dựng lại kết quả từ các lựa chọn và mất các chỉnh sửa đó.", "You edited the Result tab by hand. Taking all {} rebuilds the result from the picks and loses those edits."),
            ("Bạn đã sửa tay tab Kết quả. Chọn lại ở đây sẽ dựng lại kết quả từ các lựa chọn và mất các chỉnh sửa đó.", "You edited the Result tab by hand. Picking here rebuilds the result from the picks and loses those edits."),
            ("Bỏ thay đổi chưa lưu?", "Discard unsaved changes?"),
            ("Các lựa chọn và chỉnh sửa cho {} chưa được lưu. File trên đĩa giữ nguyên.", "Your choices and edits for {} are not saved. The file on disk stays as it is."),
            ("Bỏ và quay lại", "Discard and go back"),
            ("Lọc theo tiêu đề, tác giả, SHA…", "Filter by subject, author, SHA…"),
            ("Tìm trong tiêu đề, nội dung message, tác giả, SHA…", "Search subject, message body, author, SHA…"),
            ("Xoá bộ lọc", "Clear filter"),
            ("Tiêu đề", "Subject"),
            ("Cả nội dung", "Full message"),
            ("{} khớp nội dung", "{} message matches"),
            ("{} khớp nội dung, {} ngoài phần đã tải", "{} message matches, {} outside the loaded commits"),
            ("Tìm trong message lỗi: {}", "Message search failed: {}"),
            ("Không có commit nào khớp", "No matching commits"),
            ("Đang tìm trong nội dung message…", "Searching commit messages…"),
            ("Không commit nào đã tải có tiêu đề, nội dung, tác giả hay SHA chứa chuỗi này. Bấm Tải thêm để xem commit cũ hơn.", "No loaded commit has this in its subject, message, author or SHA. Use Load more for older commits."),
            ("Chọn \"Cả nội dung\" để tìm cả trong phần thân của message commit.", "Choose \"Full message\" to search commit message bodies too."),
            ("Chưa có commit nào", "No commits yet"),
            ("Stage file ở mục Thay đổi chưa commit rồi tạo commit đầu tiên.", "Stage files under Uncommitted changes, then make the first commit."),
            ("Đặt upstream…", "Set upstream…"),
            ("Đổi upstream…", "Change upstream…"),
            ("Đặt upstream", "Set upstream"),
            ("Bỏ theo dõi {up}", "Stop tracking {up}"),
            ("Bỏ upstream", "Unset upstream"),
            ("Chưa có branch nào trên remote — Fetch trước", "No remote branches yet — Fetch first"),
            ("Chọn branch remote để theo dõi, không push (git branch --set-upstream-to)", "Pick a remote branch to track, without pushing (git branch --set-upstream-to)"),
            ("Branch {branch} sẽ theo dõi branch remote này (pull, push, ↑↓). Không có gì được push.", "Branch {branch} will track this remote branch (pull, push, ↑↓). Nothing is pushed."),
            ("Clone thất bại: {}", "Clone failed: {}"),
            ("Khởi tạo ở đây", "Init here"),
            ("git init trong thư mục này", "git init in this folder"),
            ("vào thư mục", "into"),
            ("Bắt đầu từ commit hiện tại", "Starting at the current commit"),
            ("Bắt đầu từ {}", "Starting at {}"),
            ("Tại commit hiện tại", "At the current commit"),
            ("Tại {}", "At {}"),
            ("Nhấp đúp để mở commit", "Double-click to open the commit"),
            ("Không có thay đổi chưa stage.", "No unstaged changes."),
            ("Chưa stage file nào — nhấp đúp vào một file ở trên.", "Nothing staged — double-click a file above."),
            ("Commit này không đổi file nào.", "This commit changes no files."),
            ("Chữ trên nền", "Text on background"),
            ("Chữ trên bề mặt", "Text on surface"),
            ("Chữ trên nút", "Text on buttons"),
            ("Chữ trên thanh công cụ", "Text on toolbar"),
            ("Chữ phụ trên nền", "Secondary text on background"),
            ("Chữ phụ trên bề mặt", "Secondary text on surface"),
            ("Gợi ý trên nền", "Hints on background"),
            ("Chữ bị vô hiệu trên nền", "Disabled text on background"),
            ("Màu nhấn trên nền", "Accent on background"),
            ("Chữ trắng trên nút chính", "White text on primary button"),
            ("Vùng chọn so với nền", "Selection against background"),
            ("Chữ trên vùng chọn", "Text on selection"),
            ("Viền so với nền", "Border against background"),
            ("Tên hoặc màu không hợp lệ", "Invalid name or colour"),
            ("Giao diện của tôi", "My theme"),
            ("Ô nhập mẫu", "Sample input"),
            ("Bắt đầu từ", "Start from"),
            ("MÀU", "COLOURS"),
            ("Bề mặt", "Surface"),
            ("Viền", "Border"),
            ("XEM TRƯỚC", "PREVIEW"),
            ("ĐỘ TƯƠNG PHẢN", "CONTRAST"),
            ("Mọi cặp màu đều đủ tương phản (WCAG)", "Every colour pair has enough contrast (WCAG)"),
            ("⚠ {}: {}:1, cần {}:1", "⚠ {}: {}:1, needs {}:1"),
            ("Tự sửa tương phản", "Auto-fix contrast"),
            ("Chỉnh nhẹ chữ, nền và màu nhấn cho đến khi đủ tương phản", "Nudge text, background and accent until the contrast is enough"),
            ("Lưu và dùng", "Save and use"),
            ("Đã lưu giao diện {}", "Saved theme {}"),
            ("Nhập…", "Import…"),
            ("Nhập giao diện từ file JSON", "Import a theme from a JSON file"),
            ("Nhập giao diện", "Import theme"),
            ("Đã nhập {} giao diện", "Imported {} theme(s)"),
            ("File không có giao diện hợp lệ", "The file has no valid theme"),
            ("Xuất…", "Export…"),
            ("Lưu giao diện này ra file JSON", "Save this theme to a JSON file"),
            ("Xuất giao diện", "Export theme"),
            ("Xoá giao diện tuỳ chỉnh này", "Delete this custom theme"),
            ("Đã xoá giao diện {}", "Deleted theme {}"),
            ("Chữ phụ: mô tả ngắn", "Secondary: a short description"),
            ("Gợi ý: chữ mờ nhất", "Hint: the faintest text"),
            ("Chữ bị vô hiệu", "Disabled text"),
            ("Một liên kết", "A link"),
            ("Dòng đang chọn", "Selected row"),
            ("Nút", "Button"),
            ("Nút chính", "Primary"),
            ("Tuỳ chỉnh giao diện", "Customize theme"),
            ("Tuỳ chỉnh giao diện…", "Customize theme…"),
            ("Đã gõ lại lệnh — nhấn Enter để chạy", "Command typed in — press Enter to run"),
            ("Ghi chú", "Note"),
            ("Mẹo", "Tip"),
            ("Quan trọng", "Important"),
            ("Thận trọng", "Caution"),
            ("Đã huỷ xác minh. Bấm nút để thử lại.", "Verification was cancelled. Press the button to try again."),
            ("Windows Hello không dùng được lúc này: chưa thiết lập, bị chính sách tắt hoặc thiếu thiết bị.", "Windows Hello cannot be used right now: it is not set up, turned off by policy, or the device is missing."),
            ("Windows Hello đang bận. Thử lại sau giây lát.", "Windows Hello is busy. Try again in a moment."),
            ("Sai quá nhiều lần. Đợi một lúc rồi thử lại.", "Too many failed attempts. Wait a while, then try again."),
            ("Không mở được Windows Hello: {e}", "Could not open Windows Hello: {e}"),
            ("Windows Hello không trả lời. Thử lại.", "Windows Hello did not answer. Try again."),
            ("Không khoá được DevSuite: Windows Hello chưa được thiết lập trên máy này.", "Cannot lock DevSuite: Windows Hello is not set up on this PC."),
            ("Đã khoá lúc {t}", "Locked at {t}"),
            ("Mở khoá bằng Windows Hello", "Unlock with Windows Hello"),
            ("Mở cài đặt đăng nhập của Windows", "Open Windows sign-in settings"),
            ("Nhấn Enter để mở khoá", "Press Enter to unlock"),
            ("Không tạo được thư mục sao lưu: {e}", "Could not create the backup folder: {e}"),
            ("Không ghi được {f}: {e}", "Could not write {f}: {e}"),
            ("Không đọc được {f}: {e}", "Could not read {f}: {e}"),
            ("Bản sao lưu bị hỏng: {f} không đọc được hoặc không đúng định dạng.", "The backup is damaged: {f} cannot be read or has the wrong format."),
            ("Bản sao lưu chưa đầy đủ: thiếu {f}. Có thể OneDrive chưa tải xong, hãy thử lại sau.", "The backup is incomplete: {f} is missing. OneDrive may still be downloading it; try again later."),
            ("Bản sao lưu được tạo bởi DevSuite mới hơn (định dạng {v}). Hãy cập nhật DevSuite trước.", "This backup comes from a newer DevSuite (format {v}). Update DevSuite first."),
            ("Không đọc được {f} hiện tại nên không gộp được. Hãy sửa hoặc xoá file đó rồi thử lại.", "The current {f} cannot be read, so nothing can be merged into it. Fix or remove that file and try again."),
            ("Không giữ được bản sao của cài đặt hiện tại ({e}), nên chưa khôi phục gì.", "Could not keep a copy of the current settings ({e}), so nothing was restored."),
            ("Khôi phục dừng giữa chừng ({e}). Cài đặt cũ đã được đặt lại từ {d}.", "The restore stopped halfway ({e}). The previous settings were put back from {d}."),
            ("Đã khôi phục {n} file cài đặt, thêm {h} máy Linux và {c} kết nối DB", "Restored {n} settings files, added {h} Linux hosts and {c} DB connections"),
            ("Sẽ thay {n} file cài đặt, thêm {h} máy Linux và {c} kết nối DB.", "Replaces {n} settings files, adds {h} Linux hosts and {c} DB connections."),
            ("Không xoá: thư mục này không phải bản sao lưu của DevSuite.", "Not deleted: this folder is not a DevSuite backup."),
            ("Không xoá được bản sao lưu: {e}", "Could not delete the backup: {e}"),
            ("Đã xoá bản sao lưu {a}", "Deleted the backup of {a}"),
            ("Chưa có bản sao lưu nào.", "No backups yet."),
            ("Giữ {n} bản mới nhất của mỗi máy; bản cũ hơn được tự xoá.", "Keeps the {n} newest backups of each PC; older ones are deleted automatically."),
            ("{n} file · {s}", "{n} files · {s}"),
            ("{i} (máy này)", "{i} (this PC)"),
            ("Khôi phục bản sao lưu này…", "Restore this backup…"),
            ("Xoá bản sao lưu này…", "Delete this backup…"),
            ("Xoá bản sao lưu?", "Delete this backup?"),
            ("Thư mục của bản này bị xoá khỏi OneDrive. OneDrive còn giữ nó trong Thùng rác một thời gian.", "This backup's folder is deleted from OneDrive. OneDrive keeps it in its recycle bin for a while."),
            ("DevSuite sẽ đóng rồi mở lại với cài đặt của bản này. Cài đặt hiện tại được giữ trong thư mục before-restore. Máy Linux và kết nối DB chỉ được thêm nếu máy này chưa có, không kèm mật khẩu.", "DevSuite closes and starts again with this backup's settings. The current settings are kept in the before-restore folder. Linux hosts and DB connections are only added when this PC lacks them, without passwords."),
            ("SELECT * FROM …   (Ctrl+Enter chạy câu lệnh tại con trỏ hoặc đoạn đang chọn; Ctrl+Shift+Enter chạy tất cả; gợi ý bảng và cột khi gõ)", "SELECT * FROM …   (Ctrl+Enter runs the statement at the cursor or the selection; Ctrl+Shift+Enter runs everything; tables and columns are suggested as you type)"),
            ("Ctrl+Enter chạy request tại con trỏ. Mỗi request: một dòng METHOD /đường-dẫn, rồi body JSON.", "Ctrl+Enter runs the request at the cursor. Each request: a METHOD /path line, then a JSON body."),
            ("Trường text không sắp xếp / tổng hợp được: dùng trường .keyword của nó.", "Text fields can't be sorted or aggregated: use their .keyword field."),
            ("Vượt quá 10 000 kết quả: thu hẹp truy vấn hoặc dùng search_after.", "Beyond 10,000 hits: narrow the query or use search_after."),
            ("Index không tồn tại: kiểm tra tên (có thể dùng mẫu như logs-*).", "The index doesn't exist: check the name (patterns like logs-* work)."),
            ("Chưa đăng nhập được: kiểm tra user / mật khẩu hoặc API key của kết nối.", "Not authenticated: check the connection's user / password or API key."),
            ("Tài khoản không có quyền cho thao tác này.", "The account isn't allowed to do this."),
            ("Body sai cú pháp: kiểm tra JSON và tên các query.", "Malformed body: check the JSON and the query names."),
            ("Đã có một index (hoặc tài nguyên) cùng tên.", "An index (or resource) with this name already exists."),
            ("Cluster đang quá tải: thử lại sau.", "The cluster is overloaded: try again later."),
            ("Không tìm thấy: kiểm tra đường dẫn.", "Not found: check the path."),
            ("Không kết nối được tới cluster: kiểm tra địa chỉ, cổng và mạng.", "Can't reach the cluster: check the address, port and network."),
            ("Sao chép lỗi", "Copy error"),
            ("Mọi thời gian", "All time"),
            ("15 phút qua", "Last 15 minutes"),
            ("1 giờ qua", "Last hour"),
            ("24 giờ qua", "Last 24 hours"),
            ("7 ngày qua", "Last 7 days"),
            ("30 ngày qua", "Last 30 days"),
            ("1 năm qua", "Last year"),
            ("Sao chép giá trị", "Copy value"),
            ("Sao chép tên trường", "Copy field name"),
            ("Lọc theo giá trị này", "Filter for this value"),
            ("Loại trừ giá trị này", "Filter out this value"),
            ("Hiện / ẩn cột", "Show / hide column"),
            ("Sao chép JSON", "Copy JSON"),
            ("… và {} mục nữa", "… and {} more"),
            ("Mọi index · hoặc mẫu logs-*", "All indices · or a pattern like logs-*"),
            ("Chọn index", "Pick an index"),
            ("(không theo thời gian)", "(no time field)"),
            ("Trường thời gian: mới nhất trước, lọc theo khoảng thời gian", "Time field: newest first, filtered by the time range"),
            ("TRƯỜNG", "FIELDS"),
            ("Hiện cả document", "Show the whole document"),
            ("Lọc trường…", "Filter fields…"),
            ("Không có document nào khớp.", "No documents match."),
            ("Nhấp: sắp xếp theo cột này", "Click: sort by this column"),
            ("Xoá document…", "Delete document…"),
            ("Xoá document {} khỏi {}? Không hoàn tác được.", "Delete document {} from {}? This can't be undone."),
            ("Nhấp để sao chép _id", "Click to copy the _id"),
            ("Đã sao chép _id", "_id copied"),
            ("Truy vấn đang là JSON: hãy thêm điều kiện vào đó.", "The query is JSON: add the condition to it."),
            ("Chạy request tại con trỏ (Ctrl+Enter)", "Run the request at the cursor (Ctrl+Enter)"),
            ("Ví dụ", "Examples"),
            ("Chưa chạy request nào.", "No requests run yet."),
            ("Xoá lịch sử", "Clear history"),
            ("Request tại con trỏ", "Request at the cursor"),
            ("Sao chép kết quả", "Copy response"),
            ("Dạng cây", "Tree"),
            ("Đặt con trỏ vào một request rồi nhấn Ctrl+Enter để xem kết quả.", "Put the cursor in a request and press Ctrl+Enter to see the response."),
            ("Chưa có data stream. Data stream được tạo khi ghi vào một tên khớp index template có \"data_stream\": {}.", "No data streams. A data stream is created when you write to a name matching an index template with \"data_stream\": {}."),
            ("Xoá data stream {} cùng mọi backing index của nó?", "Delete data stream {} and all its backing indices?"),
            ("{} trường", "{} fields"),
            ("Index chưa có trường nào.", "The index has no fields yet."),
            ("Xác nhận", "Confirm"),
            ("Xoá document", "Delete document"),
            ("Gõ Việt: bật/tắt tiếng Việt", "Gõ Việt: toggle Vietnamese typing"),
            ("Gõ Việt: chạy bộ gõ", "Gõ Việt: start the input method"),
            ("Chuyển sang giao diện sáng", "Switch to the light theme"),
            ("Chuyển sang giao diện tối", "Switch to the dark theme"),
            ("Tệp đang mở trong Code", "Files open in Code"),
            ("Cài đặt", "Settings"),
            ("Không có kết quả cho “{}”", "No results for “{}”"),
            ("Thử từ khác hoặc ngắn hơn. Gõ không dấu cũng được.", "Try other or shorter words. Typing without accents works too."),
            ("↑↓ chọn   Tab đổi nhóm   Enter mở   Esc đóng", "↑↓ select   Tab next group   Enter open   Esc close"),
            ("{} kết quả", "{} results"),
            ("Tiếng Việt", "Vietnamese"),
            ("Kiểm tra chính tả", "Spell check"),
            ("Dấu kiểu mới (oà, uý)", "Modern tone placement (oà, uý)"),
            ("Cài đặt Gõ Việt…", "Vietnamese typing settings…"),
            ("Bộ gõ chưa chạy", "The input method is not running"),
            ("Khi chạy sẽ gõ tiếng Việt (V)", "Will type Vietnamese (V) once started"),
            ("Khi chạy sẽ gõ tiếng Anh (E)", "Will type English (E) once started"),
            ("Quay lại (Alt+←)", "Back (Alt+←)"),
            ("Tiến tới (Alt+→)", "Forward (Alt+→)"),
            ("Gõ để lọc thư mục này (Ctrl+F); Enter: tìm cả trong thư mục con", "Type to filter this folder (Ctrl+F); Enter: search subfolders too"),
            ("Tìm cả trong thư mục con (Enter)", "Search subfolders too (Enter)"),
            ("Đang tìm trong thư mục con… {} kết quả · {} thư mục", "Searching subfolders… {} results · {} folders"),
            ("{} kết quả trong thư mục con · đã xem {} thư mục", "{} results in subfolders · {} folders searched"),
            (" · chỉ giữ {} kết quả đầu", " · first {} results only"),
            (" · đã dừng", " · stopped"),
            (" · bỏ qua {} thư mục chưa có trên máy", " · {} folders not on this device skipped"),
            ("Đã chọn {} ({}) ·", "{} selected ({}) ·"),
            ("Đang chuyển vào Thùng rác…", "Moving to the Recycle Bin…"),
            ("Mở thư mục chứa", "Open containing folder"),
            ("Chuyển vào Thùng rác{n}…    Del", "Move to Recycle Bin{n}…    Del"),
            ("Không tìm thấy “{}”", "Nothing found for “{}”"),
            ("Đã tìm trong thư mục này và mọi thư mục con.", "Searched this folder and every folder under it."),
            ("Nhấn Enter trong ô lọc để tìm cả trong thư mục con.", "Press Enter in the filter box to search subfolders too."),
            ("Tìm trong thư mục con", "Search subfolders"),
            ("Chưa có file hay thư mục nào ở đây.", "No files or folders here yet."),
            ("Bàn phím: ↑ ↓ chọn (Shift: nhiều mục) · Enter mở · Backspace lên thư mục cha · Alt+← / Alt+→ quay lại / tiến tới · Del: Thùng rác · F2 đổi tên · Ctrl+A chọn hết · Ctrl+Shift+C copy đường dẫn · Ctrl+F lọc · gõ tên để nhảy tới", "Keyboard: ↑ ↓ select (Shift: several) · Enter open · Backspace parent folder · Alt+← / Alt+→ back / forward · Del: Recycle Bin · F2 rename · Ctrl+A select all · Ctrl+Shift+C copy paths · Ctrl+F filter · type a name to jump to it"),
            ("Đã copy {} đường dẫn", "Copied {} paths"),
            ("Chuyển “{}” vào Thùng rác?", "Move “{}” to the Recycle Bin?"),
            ("Chuyển {} mục vào Thùng rác?", "Move {} items to the Recycle Bin?"),
            ("… và {} mục khác", "… and {} more"),
            ("Khôi phục được từ Thùng rác của Windows. OneDrive cũng xoá bản trên mạng và trên các máy khác; bản đó vẫn khôi phục được từ Thùng rác của OneDrive trên web.", "You can restore it from the Windows Recycle Bin. OneDrive also deletes the online copy and the copies on your other PCs; those can be restored from the OneDrive recycle bin on the web."),
            ("Chuyển vào Thùng rác", "Move to Recycle Bin"),
            ("Không chuyển được vào Thùng rác.", "Could not move to the Recycle Bin."),
            ("Đã chuyển {n} mục vào Thùng rác", "Moved {n} items to the Recycle Bin"),
            ("Không chuyển được vào Thùng rác: đường dẫn không hợp lệ ({})", "Could not move to the Recycle Bin: invalid path ({})"),
            ("Không có mục nào để chuyển vào Thùng rác.", "Nothing to move to the Recycle Bin."),
            ("Đã dừng: có mục chưa được chuyển vào Thùng rác.", "Stopped: some items were not moved to the Recycle Bin."),
            ("Windows không chuyển được vào Thùng rác (mã {rc:#x}).", "Windows could not move it to the Recycle Bin (code {rc:#x})."),
            ("Chưa có mã sơ đồ: chọn một Mẫu hoặc gõ loại sơ đồ ở dòng đầu, vd. flowchart LR", "No diagram yet: pick a Template or type the diagram type on the first line, e.g. flowchart LR"),
            ("Front matter chưa đóng: thêm một dòng --- sau phần cấu hình", "Front matter is not closed: add a --- line after the settings"),
            ("Trình vẽ tích hợp không hỗ trợ loại sơ đồ \"{}\". Dòng đầu phải là loại sơ đồ: flowchart, sequenceDiagram, classDiagram, stateDiagram-v2, erDiagram, gantt, pie, mindmap, timeline, gitGraph…", "The built-in renderer does not support the diagram type \"{}\". The first line must be a diagram type: flowchart, sequenceDiagram, classDiagram, stateDiagram-v2, erDiagram, gantt, pie, mindmap, timeline, gitGraph…"),
            ("Editor: Chuyển dòng lên", "Editor: Move Line Up"),
            ("Editor: Chuyển dòng xuống", "Editor: Move Line Down"),
            ("Editor: Nhân bản dòng lên", "Editor: Copy Line Up"),
            ("Editor: Nhân bản dòng xuống", "Editor: Copy Line Down"),
            ("Editor: Xoá dòng", "Editor: Delete Line"),
            ("Editor: Chèn dòng bên dưới", "Editor: Insert Line Below"),
            ("Editor: Chèn dòng bên trên", "Editor: Insert Line Above"),
            ("Editor: Thụt lề dòng", "Editor: Indent Line"),
            ("Editor: Giảm thụt lề dòng", "Editor: Outdent Line"),
            ("Editor: Nối dòng", "Editor: Join Lines"),
            ("Đã kết nối", "Connected"),
            ("Xong: {what}", "Done: {what}"),
            ("Khởi động lại container {name}?", "Restart container {name}?"),
            ("Khởi động lại", "Restart"),
            ("Lệnh sẽ chạy trên server:", "This runs on the server:"),
            ("Nhật ký", "Logs"),
            ("Lọc theo lệnh, người dùng, PID…", "Filter by command, user, PID…"),
            ("{shown} / {total} tiến trình", "{shown} / {total} processes"),
            ("Đã chạy", "Elapsed"),
            ("Dừng tiến trình {pid}?", "Kill process {pid}?"),
            ("Buộc dừng ngay (SIGKILL, kill -9)", "Force it (SIGKILL, kill -9)"),
            ("Tất cả", "All"),
            ("Khởi động dịch vụ {name}?", "Start service {name}?"),
            ("Khởi động", "Start"),
            ("Dừng dịch vụ {name}?", "Stop service {name}?"),
            ("Dừng dịch vụ", "Stop service"),
            ("Khởi động lại dịch vụ {name}?", "Restart service {name}?"),
            ("Đường dẫn file, ví dụ /var/log/syslog", "File path, e.g. /var/log/syslog"),
            ("Unit, ví dụ nginx (trống: toàn bộ journal)", "Unit, e.g. nginx (empty: the whole journal)"),
            ("Tên container", "Container name"),
            ("Theo dõi", "Follow"),
            ("Đọc lại mỗi 3 giây", "Reload every 3 s"),
            ("Xem", "Show"),
            ("{n} / {total} dòng", "{n} / {total} lines"),
            ("Chọn file log, unit systemd hoặc container Docker rồi bấm Xem.", "Pick a log file, a systemd unit or a Docker container, then press Show."),
            ("{n} lần đo gần nhất: trung bình {avg:.0}%, cao nhất {max:.0}%", "Last {n} samples: average {avg:.0}%, peak {max:.0}%"),
            ("Bỏ chọn", "Clear selection"),
            ("Bỏ commit cuối, giữ thay đổi của nó ở trạng thái stage (git reset --soft HEAD~1)", "Remove the last commit and keep its changes staged (git reset --soft HEAD~1)"),
            ("Bỏ stage khối", "Unstage hunk"),
            ("Bỏ stage {n} dòng", "Unstage {n} lines"),
            ("Chưa có file nào được stage", "No files staged yet"),
            ("Commit cuối đã có trên upstream. Hoàn tác nó làm branch lệch với remote (sau đó phải force push). Vẫn hoàn tác?", "The last commit is already on the upstream. Undoing it makes the branch diverge from the remote (you will need to force push). Undo anyway?"),
            ("Copy nội dung commit", "Copy commit message"),
            ("Dòng tóm tắt nên ngắn hơn 72 ký tự", "Keep the summary under 72 characters"),
            ("Gồm cả file chưa track", "Include untracked files"),
            ("Hoàn tác commit cuối", "Undo last commit"),
            ("Hoàn tác commit này (giữ thay đổi)", "Undo this commit (keep changes)"),
            ("Hoàn tác commit", "Undo commit"),
            ("Huỷ khối thay đổi này trong {path}? Không thể hoàn tác.", "Discard this hunk in {path}? This cannot be undone."),
            ("Huỷ khối…", "Discard hunk…"),
            ("Huỷ mọi thay đổi chưa stage trong các file đã track? File chưa track và phần đã stage được giữ. Không thể hoàn tác.", "Discard all unstaged changes in tracked files? Untracked files and staged changes are kept. This cannot be undone."),
            ("Huỷ tất cả…", "Discard all…"),
            ("Huỷ {n} dòng đã chọn trong {path}? Không thể hoàn tác.", "Discard the {n} selected lines in {path}? This cannot be undone."),
            ("Huỷ {n} dòng…", "Discard {n} lines…"),
            ("Lời nhắn (tuỳ chọn)", "Message (optional)"),
            ("Mô tả (tuỳ chọn)", "Description (optional)"),
            ("Nhấp vào dòng +/− để chọn, Shift+nhấp để chọn một dải.", "Click +/− lines to pick them, Shift+click to pick a range."),
            ("Nhập tóm tắt commit", "Enter a commit summary"),
            ("Stage khối", "Stage hunk"),
            ("Stage {n} dòng", "Stage {n} lines"),
            ("Stash kèm lời nhắn…", "Stash with message…"),
            ("Stash thay đổi", "Stash changes"),
            ("Thay đổi chưa commit ({wip_n})", "Uncommitted changes ({wip_n})"),
            ("Tóm tắt commit", "Commit summary"),
            ("Xoá branch {name}? Git chỉ xoá khi nó đã được merge; nếu chưa, dùng Xoá cưỡng bức.", "Delete branch {name}? Git only deletes it if it is merged; otherwise use Force delete."),
            ("Xoá tag {name} ở máy này? Tag trên remote (nếu có) vẫn giữ.", "Delete the local tag {name}? The remote tag (if any) is kept."),
            ("Xoá {name}…", "Delete {name}…"),
            ("Xoá…", "Delete…"),
            ("mất upstream", "upstream gone"),
            ("{running} đang chạy — chờ xong rồi thử lại.", "{running} is still running — try again when it finishes."),
            ("Phím tắt: R hoặc F5", "Shortcut: R or F5"),
            ("Đăng nhập Google ở khung bên dưới; phiên được lưu riêng cho DevSuite.", "Sign in to Google below; the session is kept for DevSuite only."),
            ("Nội dung web không có trong ảnh chụp", "Web content is not in screenshots"),
            ("Google Calendar, Tasks và Keep hiện trong một cửa sổ WebView2 riêng mà ảnh chụp thử nghiệm không chụp được.", "Google Calendar, Tasks and Keep show in a separate WebView2 window that test screenshots do not capture."),
            ("Đang mở {name}…", "Opening {name}…"),
            ("Không hiện được trang web", "Cannot show the web page"),
            ("Cài Microsoft Edge WebView2 Runtime rồi bấm Thử lại, hoặc mở trong trình duyệt.", "Install the Microsoft Edge WebView2 Runtime and press Retry, or open it in your browser."),
            ("Không có kết nối mạng.", "No network connection."),
            ("Không kết nối được tới Google. Kiểm tra mạng, proxy hoặc tường lửa.", "Could not reach Google. Check the network, proxy or firewall."),
            ("Không tải được {name}", "Could not load {name}"),
            ("Trang tải lâu hơn bình thường. Kiểm tra mạng, hoặc mở trong trình duyệt.", "The page is taking longer than usual. Check the network, or open it in your browser."),
            ("Màu Terminal", "Terminal colors"),
            ("Tối", "Dark"),
            ("Đen (cmd)", "Black (cmd)"),
            ("Xanh đêm", "Night blue"),
            ("Xanh lá cổ điển", "Classic green"),
            ("Sáng", "Light"),
            ("Theo giao diện ứng dụng", "Follow the app theme"),
            ("Tự chọn màu", "Custom colors"),
            ("Chữ", "Text"),
            ("Không kết nối được server", "Can't reach the server"),
            ("Kiểm tra địa chỉ, cổng và server SSH có đang chạy.", "Check the address, the port and that the SSH server is running."),
            // Errors written by the backend's SSH code (crates/suite, linux.rs); the Linux tab shows them through tf.
            ("Không kết nối được {target}: {err}", "Can't connect to {target}: {err}"),
            ("Hết thời gian kết nối tới {target}", "Timed out connecting to {target}"),
            ("Host key của {target} đã THAY ĐỔI (hiện tại {key}). Có thể bị tấn công MITM hoặc server được cài lại. Xoá dòng của host trong {file} nếu bạn chắc chắn.", "The host key of {target} has CHANGED (now {key}). This may be a man-in-the-middle attack, or the server was reinstalled. Remove the host's line from {file} if you are sure."),
            ("Không tìm thấy private key", "No private key found"),
            ("Không đọc được key {path}: {err}", "Can't read the key {path}: {err}"),
            ("Chưa lưu mật khẩu cho host này", "No password saved for this host"),
            ("Đăng nhập SSH thất bại cho {user}", "SSH sign-in failed for {user}"),
            ("Không tìm thấy host", "Host not found"),
            ("Lệnh chạy quá {} giây", "The command ran for more than {} seconds"),
            ("{o} đang chạy. Hai bộ gõ cùng lúc sẽ bỏ dấu hai lần — hãy thoát {o} (chuột phải biểu tượng ở khay → Thoát) rồi Gõ Việt sẽ tự chạy.", "{o} is running. Two input methods at once mark every word twice — quit {o} (right-click its tray icon → Exit) and this one starts by itself."),
            ("Gõ Việt cũng đang chạy: hãy dừng một trong hai.", "This one is running too: stop one of them."),
            ("Gỡ hook bàn phím và biểu tượng khay", "Removes the keyboard hook and the tray icon"),
            ("Chạy bộ gõ", "Start the input method"),
            ("Bộ gõ tiếng Việt cho mọi ứng dụng", "Vietnamese typing in every app"),
            ("Gõ hoặc dán văn bản vào đây rồi bấm một nút bên dưới.", "Type or paste text here, then press a button below."),
            ("Đang gõ tiếng Việt", "Typing Vietnamese"),
            ("Đang gõ tiếng Anh (bộ gõ tắt)", "Typing English (input method off)"),
            ("Bấm để chuyển", "Click to switch"),
            ("đang chạy, có biểu tượng V/E ở khay hệ thống", "running, V/E icon in the tray"),
            ("chưa chạy", "not running"),
            ("bấm", "press"),
            ("để chuyển", "to switch"),
            ("Tắt tiếng Việt", "Turn Vietnamese off"),
            ("Bật tiếng Việt", "Turn Vietnamese on"),
            ("Dừng bộ gõ", "Stop the input method"),
            ("Gỡ hook bàn phím và biểu tượng khay cho tới khi mở lại tab này", "Removes the keyboard hook and tray icon until this tab is opened again"),
            ("Kiểu gõ", "Input method"),
            ("Đặt dấu kiểu mới (hoà, thuý thay vì hòa, thúy)", "Modern tone placement (hoà, thuý instead of hòa, thúy)"),
            ("Kiểm tra chính tả: giữ nguyên từ không phải tiếng Việt (class, windows)", "Spell check: keep words that are not Vietnamese as typed (class, windows)"),
            ("Nhớ bật/tắt riêng cho từng ứng dụng", "Remember on/off for each app"),
            ("Phát âm báo khi chuyển", "Beep when switching"),
            ("Chạy bộ gõ khi mở DevSuite", "Start with DevSuite"),
            ("Phím chuyển Việt/Anh", "Switch key"),
            ("Loại trừ ứng dụng", "Excluded apps"),
            ("Bộ gõ không can thiệp vào các ứng dụng này (game, phần mềm điều khiển từ xa…).", "The input method stays out of these apps (games, remote desktop…)."),
            ("Bỏ khỏi danh sách", "Remove from the list"),
            ("Chưa loại trừ ứng dụng nào.", "No apps excluded."),
            ("Ứng dụng vừa dùng", "Recent apps"),
            ("Chưa có — hãy gõ thử ở ứng dụng khác", "None yet — type in another app first"),
            ("Trạng thái đã nhớ theo ứng dụng:", "Remembered per app:"),
            ("Quên", "Forget"),
            ("Gõ thử", "Try it"),
            ("Gõ vào ô dưới đây (bộ gõ đang chạy nên ô này cũng như mọi ứng dụng khác).", "Type in the box below (it works here like in any other app)."),
            ("Bật tiếng Việt để gõ thử.", "Turn Vietnamese on to try it."),
            ("sắc huyền hỏi ngã nặng", "acute, grave, hook, tilde, dot"),
            ("xoá dấu", "remove the tone"),
            ("bỏ dấu vừa đặt: ass → as", "undo the mark: ass → as"),
            ("gõ 2 lần", "type twice"),
            ("Gõ tắt", "Abbreviations"),
            ("Bật gõ tắt (gõ từ tắt rồi Space hoặc dấu câu)", "Expand abbreviations (type one, then Space or punctuation)"),
            ("từ tắt", "abbreviation"),
            ("thay bằng", "replace with"),
            ("Chuyển đổi văn bản", "Convert text"),
            ("Bỏ dấu", "Remove marks"),
            ("VIẾT HOA", "UPPER CASE"),
            ("viết thường", "lower case"),
            ("Viết Hoa Đầu Từ", "Title Case"),
            ("Đã chép", "Copied"),
            ("Gõ Việt: bấm để chuyển Việt/Anh, chuột phải để mở cài đặt", "Vietnamese typing: click to switch, right-click for settings"),
            ("Ctrl+bấm để mở trong trình duyệt", "Ctrl+click to open in the browser"),
            ("Ctrl+bấm để mở trong Code", "Ctrl+click to open in Code"),
            ("Chép output", "Copy output"),
            ("Đã chép lệnh", "Command copied"),
            ("Đã chép {n} dòng output", "Copied {n} lines of output"),
            ("Cuộn tới lệnh này", "Scroll to this command"),
            ("đang chạy", "running"),
            ("xong", "done"),
            ("lỗi", "failed"),
            ("Lệnh đã chạy (Ctrl+Shift+↑ / ↓ để nhảy giữa các lệnh)", "Commands run (Ctrl+Shift+↑ / ↓ jumps between them)"),
            ("Chưa có lệnh nào. PowerShell và Command Prompt tự đánh dấu từng lệnh.", "No commands yet. PowerShell and Command Prompt mark each command."),
            ("AI", "AI"),
            ("Tạo hoặc sửa sơ đồ bằng Claude", "Create or edit the diagram with Claude"),
            ("Tạo sơ đồ bằng AI", "Create a diagram with AI"),
            ("Mô tả sơ đồ bạn muốn, Claude viết mã Mermaid. Dùng Claude CLI đã đăng nhập trên máy (hoặc biến ANTHROPIC_API_KEY).", "Describe the diagram; Claude writes the Mermaid code. Uses the Claude CLI signed in on this PC (or ANTHROPIC_API_KEY)."),
            ("vd. Luồng đăng nhập bằng OTP: người dùng, web, API, SMS gateway; có nhánh OTP sai 3 lần thì khoá", "e.g. OTP sign-in: user, web, API, SMS gateway; lock after 3 wrong codes"),
            ("Sửa sơ đồ đang mở (gửi kèm mã hiện tại)", "Edit the open diagram (sends the current code)"),
            ("Nội dung mô tả (và mã hiện tại nếu chọn sửa) sẽ được gửi tới Claude.", "The description (and the current code when editing) is sent to Claude."),
            ("Claude đang viết… {s} giây", "Claude is writing… {s} s"),
            ("AI đã vẽ xong — bản cũ nằm trong Lịch sử", "AI finished — the previous version is in History"),
            ("AI không trả về sơ đồ Mermaid", "AI did not return a Mermaid diagram"),
            ("Không gọi được Claude CLI:", "Could not run the Claude CLI:"),
            ("AI đang sửa…", "AI is fixing…"),
            ("Sửa bằng AI", "Fix with AI"),
            ("Gửi mã và lỗi tới Claude để sửa", "Send the code and the error to Claude"),
            ("Mở khoá DevSuite", "Unlock DevSuite"),
            ("Chưa xác minh được, thử lại.", "Not verified, try again."),
            ("DevSuite đang khoá", "DevSuite is locked"),
            ("Xác minh bằng Windows Hello (khuôn mặt, vân tay hoặc PIN) để tiếp tục.", "Verify with Windows Hello (face, fingerprint or PIN) to continue."),
            ("Đang chờ Windows Hello…", "Waiting for Windows Hello…"),
            ("Mở khoá", "Unlock"),
            ("Windows Hello chưa được thiết lập trên máy này.", "Windows Hello is not set up on this PC."),
            ("Không tìm thấy bản sao lưu để khôi phục", "The backup to restore was not found"),
            ("Đã khôi phục {n} file cài đặt, thêm {m} kết nối DB", "Restored {n} settings files, added {m} DB connections"),
            ("Bảo mật", "Security"),
            ("Windows Hello sẵn sàng", "Windows Hello is ready"),
            ("Windows Hello chưa được thiết lập", "Windows Hello is not set up"),
            ("Đang kiểm tra Windows Hello…", "Checking Windows Hello…"),
            ("Khoá khi mở DevSuite", "Lock when DevSuite starts"),
            ("Tự khoá sau", "Lock after"),
            ("Tắt", "Off"),
            ("5 phút", "5 min"),
            ("15 phút", "15 min"),
            ("30 phút", "30 min"),
            ("1 giờ", "1 hour"),
            ("Khoá ngay (Ctrl+Alt+L)", "Lock now (Ctrl+Alt+L)"),
            ("Mật khẩu DB nằm trong Windows Credential Manager; mật khẩu máy Linux mã hoá bằng DPAPI. Cả hai chỉ tài khoản Windows này mở được.", "DB passwords are kept in Windows Credential Manager; Linux host passwords are encrypted with DPAPI. Only this Windows account can open them."),
            ("Sao lưu (OneDrive)", "Backup (OneDrive)"),
            ("Không thấy thư mục OneDrive trên máy này.", "No OneDrive folder on this PC."),
            ("OneDrive đồng bộ thư mục này sang máy khác", "OneDrive syncs this folder to your other PCs"),
            ("Lần gần nhất: {a} · {m}", "Last: {a} · {m}"),
            ("Sao lưu ngay", "Back up now"),
            ("Khôi phục…", "Restore…"),
            ("Tự sao lưu khi thoát (mỗi ngày một lần)", "Back up when closing (once a day)"),
            ("Gồm cài đặt các tool, máy Linux và kết nối DB (không kèm mật khẩu).", "Includes tool settings, Linux hosts and DB connections (without passwords)."),
            ("Đã sao lưu vào {d}", "Backed up to {d}"),
            ("Khôi phục bản sao lưu?", "Restore this backup?"),
            ("DevSuite sẽ đóng rồi mở lại với cài đặt của bản này. Cài đặt hiện tại được giữ trong thư mục before-restore. Kết nối DB chỉ được thêm nếu máy này chưa có.", "DevSuite closes and starts again with this backup's settings. The current settings are kept in the before-restore folder. DB connections are only added when this PC lacks them."),
            ("Khôi phục và mở lại", "Restore and restart"),
            ("Khoá DevSuite (Windows Hello)", "Lock DevSuite (Windows Hello)"),
            ("Sao lưu cài đặt lên OneDrive", "Back up settings to OneDrive"),
            ("Theo app", "Follow app"),
            ("Trống", "Empty"),
            ("Màu riêng", "Custom colours"),
            ("Giãn rộng", "Spacious"),
            ("Tìm…", "Search…"),
            ("Kéo để đổi thứ tự · chuột phải: chia đôi, ẩn", "Drag to reorder · right click: split, hide"),
            ("Mở bên phải (chia đôi)", "Open on the right (split)"),
            ("Đóng chia đôi", "Close split view"),
            ("Ẩn khỏi thanh bên", "Hide from the sidebar"),
            ("Vẫn mở được bằng Ctrl+K; hiện lại trong Cài đặt", "Still opens with Ctrl+K; show it again in Settings"),
            ("Cài đặt: ngôn ngữ, giao diện, thanh bên, hiển thị", "Settings: language, appearance, sidebar, display"),
            ("Thông báo (Ctrl+Shift+N)", "Notifications (Ctrl+Shift+N)"),
            ("Phím tắt (F1)", "Keyboard shortcuts (F1)"),
            ("Đóng chia đôi (Ctrl+\\)", "Close split view (Ctrl+\\)"),
            ("Sáng/tối theo Windows", "Light/dark with Windows"),
            ("Windows đang tối thì dùng Dark, đang sáng thì dùng White (nếu giao diện đang chọn khác kiểu)", "Uses Dark when Windows is dark and White when it is light (if the chosen look is the other kind)"),
            ("Dùng màu nhấn của Windows", "Use Windows' accent colour"),
            ("Hiển thị", "Display"),
            ("Mật độ", "Density"),
            ("Cỡ chữ", "Text size"),
            ("Tương phản cao", "High contrast"),
            ("Thanh bên", "Sidebar"),
            ("Công cụ hiện trên thanh bên (kéo để đổi thứ tự):", "Tools on the sidebar (drag to reorder):"),
            ("Khôi phục thứ tự mặc định", "Restore the default order"),
            ("· bấm vào để dùng bàn phím ở đây", "· click to type here"),
            ("Đóng bên này", "Close this side"),
            ("Đổi chỗ hai bên", "Swap sides"),
            ("đang ẩn khỏi thanh bên", "hidden from the sidebar"),
            ("Xem phím tắt", "Show keyboard shortcuts"),
            ("Mở thông báo", "Open notifications"),
            ("Chia đôi: đổi chỗ hai bên", "Split view: swap sides"),
            ("Chia đôi: đóng", "Split view: close"),
            ("Bật/tắt tương phản cao", "Toggle high contrast"),
            ("Bật/tắt sáng/tối theo Windows", "Toggle light/dark with Windows"),
            ("Chia đôi: mở {} bên phải", "Split view: open {} on the right"),
            ("Cỡ chữ: {}%", "Text size: {}%"),
            ("Tìm công cụ, kết nối, request, thư mục, lệnh…", "Find tools, connections, requests, folders, commands…"),
            ("↑↓ chọn   Enter mở   Esc đóng", "↑↓ select   Enter open   Esc close"),
            ("{} mục", "{} items"),
            ("Phím tắt", "Keyboard shortcuts"),
            ("Lọc…", "Filter…"),
            ("Thông báo", "Notifications"),
            ("Xoá hết", "Clear all"),
            ("Chưa có thông báo", "No notifications yet"),
            ("Đã lưu request vào Relay", "Request saved to Relay"),
            ("Không kết nối được tới localhost:9200", "Can't connect to localhost:9200"),
            ("Kết quả lưu, gửi, lỗi… của các công cụ sẽ nằm ở đây.", "Saves, sends, errors… from every tool show up here."),
            ("Đang đọc repository…", "Reading the repository…"),
            ("Gọn", "Compact"),
            ("Thoáng", "Comfortable"),
            ("Chỉ icon", "Icons only"),
            ("Icon + chữ", "Icon + label"),
            ("Rộng", "Wide"),
            ("Thanh bên: chỉ icon", "Sidebar: icons only"),
            ("Thanh bên: icon + chữ", "Sidebar: icon + label"),
            ("Thanh bên: rộng", "Sidebar: wide"),
            ("Mật độ: gọn", "Density: compact"),
            ("Mật độ: vừa", "Density: normal"),
            ("Mật độ: thoáng", "Density: comfortable"),
            ("Công cụ", "Tools"),
            ("Kết nối DB", "DB connections"),
            ("API request", "API requests"),
            ("Thư mục gần đây", "Recent folders"),
            ("Repository gần đây", "Recent repositories"),
            ("Mẫu Mermaid", "Mermaid samples"),
            ("Chung", "General"),
            ("Bảng lệnh: công cụ, kết nối, request, thư mục, lệnh", "Command palette: tools, connections, requests, folders, commands"),
            ("Chuyển công cụ (theo thứ tự trên thanh bên)", "Switch tool (in sidebar order)"),
            ("Bật/tắt xem hai công cụ cạnh nhau", "Toggle two tools side by side"),
            ("Bảng phím tắt này", "This shortcut sheet"),
            ("Trung tâm thông báo", "Notification centre"),
            ("Bảng lệnh của Code", "Code's command palette"),
            ("Mở file / File mới", "Open file / New file"),
            ("Lưu / Lưu tất cả", "Save / Save all"),
            ("Đóng editor", "Close editor"),
            ("Tìm / Thay thế", "Find / Replace"),
            ("Đi tới dòng", "Go to line"),
            ("Bật/tắt comment dòng", "Toggle line comment"),
            ("Bật/tắt sidebar", "Toggle sidebar"),
            ("Explorer / Tìm trong thư mục / Source Control", "Explorer / Search in folder / Source Control"),
            ("Xem trước Markdown", "Markdown preview"),
            ("Chạy query (hoặc phần đang chọn)", "Run the query (or the selection)"),
            ("Bộ lọc (Filter Wizard)", "Filter Wizard"),
            ("Áp dụng bộ lọc", "Apply the filter"),
            ("Lưu thay đổi trong lưới", "Save grid changes"),
            ("Gửi request", "Send request"),
            ("Lưu vào Relay", "Save to Relay"),
            ("Request mới", "New request"),
            ("Đóng tab", "Close tab"),
            ("Commit (trong ô message)", "Commit (in the message box)"),
            ("Tab mới", "New tab"),
            ("Vẽ lại", "Render again"),
            ("Lưu file", "Save file"),
            ("Bật/tắt comment %%", "Toggle %% comment"),
            ("Ctrl+lăn chuột", "Ctrl+wheel"),
            ("Phóng to / thu nhỏ", "Zoom in / out"),
            ("Nhấp đúp", "Double-click"),
            ("Thoát toàn màn", "Leave full view"),
            ("Tab/Enter chèn · Esc đóng", "Tab/Enter inserts · Esc closes"),
            ("⚠ quét toàn bảng", "⚠ full table scan"),
            ("Đọc mọi dòng của bảng: cân nhắc thêm index cho điều kiện lọc / join", "Reads every row of the table: consider an index for the filter / join"),
            ("Lệnh này thay đổi dữ liệu trên kết nối production", "This statement changes data on a production connection"),
            ("Chạy trên production", "Run on production"),
            ("Đã dump vào", "Dumped to"),
            ("Nhập từ CSV / JSON / Excel…", "Import from CSV / JSON / Excel…"),
            ("Sơ đồ ER", "ER diagram"),
            ("So sánh schema…", "Compare schema…"),
            ("Dump SQL (cấu trúc + dữ liệu)…", "Dump SQL (structure + data)…"),
            ("Dump SQL (chỉ cấu trúc)…", "Dump SQL (structure only)…"),
            ("Môi trường", "Environment"),
            ("Không", "None"),
            ("Nhập dữ liệu", "Import data"),
            ("Không đọc được file", "Could not read the file"),
            ("File không có dòng dữ liệu", "The file has no data rows"),
            ("dòng vào", "rows into"),
            ("Đang nhập", "Importing"),
            ("Lưu thay đổi vào bảng", "Save changes to table"),
            ("Không đọc được kế hoạch thực thi", "Could not read the execution plan"),
            ("Kết nối production: lệnh thay đổi dữ liệu cần xác nhận", "Production connection: statements that change data ask first"),
            ("Kế hoạch thực thi dạng cây (Ctrl+E)", "Execution plan as a tree (Ctrl+E)"),
            ("Định dạng SQL (Ctrl+Shift+F)", "Format SQL (Ctrl+Shift+F)"),
            ("SELECT * FROM …   (Ctrl+Enter chạy; chọn một đoạn để chỉ chạy đoạn đó; gợi ý bảng và cột khi gõ)", "SELECT * FROM …   (Ctrl+Enter runs; select text to run only that; tables and columns are suggested as you type)"),
            ("Đang lấy kế hoạch thực thi…", "Getting the execution plan…"),
            ("Kế hoạch thực thi", "Execution plan"),
            ("Về kết quả", "Back to results"),
            ("bảng", "tables"),
            ("Chép Mermaid", "Copy Mermaid"),
            ("Dán vào tab Mermaid để sửa", "Paste into the Mermaid tab to edit"),
            ("Đã chép mã Mermaid", "Mermaid code copied"),
            ("Lưu PNG…", "Save PNG…"),
            ("Đang đọc cấu trúc database…", "Reading the database structure…"),
            ("Không có bảng", "No tables"),
            ("Database này chưa có bảng nào.", "This database has no tables yet."),
            ("Đã lưu", "Saved"),
            ("So sánh schema", "Compare schema"),
            ("Nguồn", "Source"),
            ("Đích", "Target"),
            ("Đổi nguồn và đích", "Swap source and target"),
            ("Hai schema giống nhau", "The schemas are the same"),
            ("bảng chỉ có ở nguồn", "table only in the source"),
            ("bảng chỉ có ở đích", "table only in the target"),
            ("cột chỉ có ở đích", "column only in the target"),
            ("SQL cho đích", "SQL for the target"),
            ("Chép", "Copy"),
            ("Mở trong tab Query", "Open in a query tab"),
            ("Xem lại rồi tự chạy; không có gì bị xoá", "Review, then run it yourself; nothing is dropped"),
            ("Dev", "Dev"),
            ("Staging", "Staging"),
            ("Production", "Production"),
            ("Template mới", "New template"),
            ("Policy ILM mới", "New ILM policy"),
            ("Repository mới", "New repository"),
            ("Tạo snapshot", "Take snapshot"),
            ("ILM có từ Elasticsearch 6.6 (OpenSearch dùng ISM: /_plugins/_ism).", "ILM exists since Elasticsearch 6.6 (OpenSearch uses ISM: /_plugins/_ism)."),
            ("Chưa có alias. Thêm alias từ tab Indices (menu của index).", "No aliases yet. Add one from the Indices tab (the index menu)."),
            ("Gỡ alias", "Remove alias"),
            ("Chưa có template.", "No templates yet."),
            ("Xoá template", "Delete template"),
            ("Chưa có policy.", "No policies yet."),
            ("Policy đang được index dùng", "The policy is used by indices"),
            ("Xoá policy", "Delete policy"),
            ("Chưa có repository. Tạo một repository (cần path.repo trong elasticsearch.yml với loại fs).", "No repositories yet. Create one (type fs needs path.repo in elasticsearch.yml)."),
            ("Repository chưa có snapshot.", "The repository has no snapshots."),
            ("Xoá snapshot", "Delete snapshot"),
            ("JSON không hợp lệ", "Invalid JSON"),
            ("Gửi", "Send"),
            ("Lọc bảng: orders, user…", "Filter tables: orders, user…"),
            ("đang vẽ", "drawing"),
            ("Sơ đồ chỉ vẽ tối đa 40 bảng: gõ tên để chọn bảng (kèm các bảng nối khoá ngoại)", "The diagram draws at most 40 tables: type names to pick tables (with the tables their foreign keys link)"),
        ])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Texts that read the same in both languages (product names): they need no entry.
    const SAME: &[&str] = &["Mermaid: {n}"];

    #[derive(PartialEq)]
    enum Tok {
        Id(String),
        Str(String),
        P(char),
    }

    /// A plain Rust lexer: identifiers, string literals (escapes resolved) and punctuation.
    /// Comments, char literals and the quote of a lifetime are dropped.
    fn lex(src: &str) -> Vec<Tok> {
        let c: Vec<char> = src.chars().collect();
        let at = |i: usize| c.get(i).copied().unwrap_or('\0');
        let mut out = Vec::new();
        let mut i = 0;
        while i < c.len() {
            let ch = c[i];
            if ch == '/' && at(i + 1) == '/' {
                while i < c.len() && c[i] != '\n' {
                    i += 1;
                }
            } else if ch == '/' && at(i + 1) == '*' {
                // Block comments nest.
                let mut depth = 0;
                while i < c.len() {
                    if c[i] == '/' && at(i + 1) == '*' {
                        depth += 1;
                        i += 2;
                    } else if c[i] == '*' && at(i + 1) == '/' {
                        depth -= 1;
                        i += 2;
                        if depth == 0 {
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
            } else if ch == '"' {
                let mut s = String::new();
                i += 1;
                while i < c.len() && c[i] != '"' {
                    if c[i] == '\\' {
                        i += 1;
                        match at(i) {
                            'n' => s.push('\n'),
                            'r' => s.push('\r'),
                            't' => s.push('\t'),
                            '0' => s.push('\0'),
                            'x' => {
                                let hex: String = c[(i + 1).min(c.len())..(i + 3).min(c.len())].iter().collect();
                                s.push(u8::from_str_radix(&hex, 16).map_or('?', char::from));
                                i += 2;
                            }
                            'u' => {
                                // \u{1F600}
                                let end = (i..c.len()).find(|&j| c[j] == '}').unwrap_or(c.len());
                                let hex: String = c[(i + 2).min(end)..end].iter().filter(|x| **x != '_').collect();
                                s.push(u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32).unwrap_or('?'));
                                i = end;
                            }
                            '\r' | '\n' => {
                                // A backslash at the end of a line joins the next line, without its indent.
                                while at(i + 1).is_whitespace() {
                                    i += 1;
                                }
                            }
                            other => s.push(other),
                        }
                    } else {
                        s.push(c[i]);
                    }
                    i += 1;
                }
                i += 1;
                out.push(Tok::Str(s));
            } else if ch == '\'' {
                if at(i + 1) == '\\' {
                    // '\n', '\'', '\u{…}'
                    i += 3;
                    while i < c.len() && c[i] != '\'' {
                        i += 1;
                    }
                    i += 1;
                } else if at(i + 2) == '\'' {
                    i += 3; // 'x': a quote inside must not open a string
                } else {
                    i += 1; // a lifetime
                }
            } else if ch.is_alphabetic() || ch == '_' {
                let start = i;
                while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_') {
                    i += 1;
                }
                let id: String = c[start..i].iter().collect();
                let mut open = i;
                while at(open) == '#' {
                    open += 1;
                }
                if (id == "r" || id == "br") && at(open) == '"' {
                    // Raw string: no escapes, ends at the quote followed by the same number of #.
                    let hashes = open - i;
                    let mut end = open + 1;
                    while end < c.len() && !(c[end] == '"' && (1..=hashes).all(|h| at(end + h) == '#')) {
                        end += 1;
                    }
                    out.push(Tok::Str(c[open + 1..end].iter().collect()));
                    i = end + 1 + hashes;
                } else {
                    out.push(Tok::Id(id));
                }
            } else {
                if !ch.is_whitespace() {
                    out.push(Tok::P(ch));
                }
                i += 1;
            }
        }
        out
    }

    /// (file, text) of every `t("…")` and of every `tf(format!("…"))` in src/*.rs; test code is left out.
    fn ui_texts() -> (Vec<(String, String)>, Vec<(String, String)>) {
        let (mut ts, mut tfs) = (Vec::new(), Vec::new());
        let mut files: Vec<_> = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src")).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "rs")).collect();
        files.sort();
        for path in files {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let src = std::fs::read_to_string(&path).unwrap();
            // A bare `t(` is this module's only where the file imports it: vnengine's tests have a `t` of their own.
            let bare = ["use crate::i18n::t;", "use crate::i18n::{", "= crate::i18n::t;"].iter().any(|x| src.contains(x));
            let toks = lex(&src);
            let id = |i: usize, s: &str| matches!(toks.get(i), Some(Tok::Id(x)) if x == s);
            let p = |i: usize, ch: char| toks.get(i) == Some(&Tok::P(ch));
            let mut i = 0;
            while i < toks.len() {
                if p(i, '#') && p(i + 1, '[') && id(i + 2, "cfg") && p(i + 3, '(') && id(i + 4, "test") && p(i + 5, ')') && p(i + 6, ']') {
                    // Skip the item under #[cfg(test)]: up to its `;`, or to the end of its `{ … }`.
                    while i < toks.len() && !p(i, '{') && !p(i, ';') {
                        i += 1;
                    }
                    let mut depth = 0;
                    while i < toks.len() {
                        depth += p(i, '{') as i32 - p(i, '}') as i32;
                        i += 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    continue;
                }
                let qualified = i >= 3 && id(i - 3, "i18n") && p(i - 2, ':') && p(i - 1, ':');
                let own = qualified || (bare && !(i >= 1 && (p(i - 1, '.') || p(i - 1, ':') || id(i - 1, "fn"))));
                if own && p(i + 1, '(') {
                    if let (true, Some(Tok::Str(s))) = (id(i, "t"), toks.get(i + 2)) {
                        ts.push((name.clone(), s.clone()));
                    }
                    if let (true, Some(Tok::Str(s))) = (id(i, "tf") && id(i + 2, "format") && p(i + 3, '!') && p(i + 4, '('), toks.get(i + 5)) {
                        tfs.push((name.clone(), s.clone()));
                    }
                }
                i += 1;
            }
        }
        (ts, tfs)
    }

    /// A `format!` literal as its text is at run time, with a mark where each value goes.
    fn sample(fmt: &str) -> String {
        let c: Vec<char> = fmt.chars().collect();
        let mut out = String::new();
        let mut i = 0;
        while i < c.len() {
            if (c[i] == '{' || c[i] == '}') && c.get(i + 1) == Some(&c[i]) {
                out.push(c[i]); // {{ and }} stand for one brace
                i += 2;
            } else if c[i] == '{' {
                while i < c.len() && c[i] != '}' {
                    i += 1;
                }
                out.push('\u{1}');
                i += 1;
            } else {
                out.push(c[i]);
                i += 1;
            }
        }
        out
    }

    #[test]
    fn every_t_literal_has_an_entry() {
        let (ts, _) = ui_texts();
        assert!(ts.len() > 300, "the scanner found only {} t(\"…\") calls", ts.len());
        let missing: Vec<String> = ts.iter().filter(|(_, s)| !dict().contains_key(s.as_str()) && !SAME.contains(&s.as_str())).map(|(f, s)| format!("{f}: {s:?}")).collect();
        assert!(missing.is_empty(), "t(\"…\") with no English in the i18n table:\n{}", missing.join("\n"));
    }

    #[test]
    fn every_tf_format_has_an_entry_or_a_template() {
        let (_, tfs) = ui_texts();
        assert!(tfs.len() > 50, "the scanner found only {} tf(format!(\"…\")) calls", tfs.len());
        let known = |s: &str| {
            let text = sample(s);
            SAME.contains(&s) || dict().contains_key(text.as_str()) || templates().iter().any(|(re, _, _)| re.is_match(&text))
        };
        let missing: Vec<String> = tfs.iter().filter(|(_, s)| !known(s)).map(|(f, s)| format!("{f}: {s:?}")).collect();
        assert!(missing.is_empty(), "tf(format!(\"…\")) with no entry and no template in the i18n table:\n{}", missing.join("\n"));
    }

    #[test]
    fn table_has_no_duplicate_keys() {
        // HashMap::from keeps the last of two equal keys and says nothing, so the keys are read from the source.
        let toks = lex(&std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/i18n.rs")).unwrap());
        let mut i = toks.windows(3).position(|w| w[0] == Tok::Id("from".into()) && w[1] == Tok::P('(') && w[2] == Tok::P('[')).expect("the table") + 3;
        let (mut seen, mut twice) = (std::collections::HashSet::new(), Vec::new());
        while let (Some(Tok::P('(')), Some(Tok::Str(k)), Some(Tok::P(',')), Some(Tok::Str(_)), Some(Tok::P(')'))) = (toks.get(i), toks.get(i + 1), toks.get(i + 2), toks.get(i + 3), toks.get(i + 4)) {
            if !seen.insert(k.as_str()) {
                twice.push(k.as_str());
            }
            i += 6; // the pair and its comma
        }
        assert!(seen.len() == dict().len(), "read {} keys from the source, the table has {}", seen.len(), dict().len());
        assert!(twice.is_empty(), "keys more than once in the i18n table:\n{}", twice.join("\n"));
    }

    #[test]
    fn a_specific_template_wins_and_backend_texts_translate() {
        assert_eq!(english_of("Lưu lỗi: disk full".into()), "Save failed: disk full");
        assert_eq!(english_of("Commit lỗi: nothing to commit".into()), "Commit failed: nothing to commit");
        assert_eq!(english_of("Không kết nối được 127.0.0.1:2222: refused (os error 10061)".into()), "Can't connect to 127.0.0.1:2222: refused (os error 10061)");
        assert_eq!(english_of("Thay đổi chưa commit (15)".into()), "Uncommitted changes (15)");
        assert_eq!(english_of("12 kết quả trong 3 file (đã giới hạn)".into()), "12 results in 3 files (limit reached)");
        assert_eq!(english_of("Rebase main lên topic? Các commit của main sẽ được viết lại.".into()), "Rebase main onto topic? The commits of main will be rewritten.");
        assert_eq!(english_of("SSH connection lost".into()), "SSH connection lost");
    }
}
