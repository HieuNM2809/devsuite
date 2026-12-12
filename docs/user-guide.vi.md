# Hướng dẫn sử dụng DevSuite

[English](user-guide.en.md) · **Tiếng Việt**

DevSuite gộp mười công cụ lập trình vào một cửa sổ, kèm trình khởi chạy cho trình quản lý file Arke. Chọn công cụ ở thanh bên trái hoặc bấm phím tắt. Nút mặt trăng ở dưới cùng đổi giao diện sáng/tối.

| Phím tắt | Công cụ | Phím tắt | Công cụ |
|---|---|---|---|
| Ctrl+1 | Database | Ctrl+6 | Lịch |
| Ctrl+2 | API | Ctrl+7 | Mermaid |
| Ctrl+3 | Code | Ctrl+8 | Linux |
| Ctrl+4 | Git | Ctrl+9 | OneDrive |
| Ctrl+5 | Terminal | Ctrl+0 | Arke |

Tab Notepad đã bỏ: Code làm thay việc của nó (xem mục 3). Bản nháp trong Notepad được chuyển sang Code thành tab chưa lưu ở lần đầu chạy phiên bản này.

**Giao diện:** DevSuite mặc định nền trắng. Bấm nút mặt trăng ở cuối thanh bên để chọn nền: White, Paper (ấm), Mist (xanh nhạt), Mint, Rose, Dark, Midnight (xanh đêm), Graphite (đen), hoặc **Auto** theo chế độ sáng/tối của Windows.

Mỗi công cụ giữ nguyên trạng thái khi bạn chuyển qua lại. File đang mở, phiên terminal, tab truy vấn và ghi chú review vẫn còn khi quay lại.

---

## 1. Database (kiểu Navicat)

Công cụ Database là Strata DB Studio. Nó hỗ trợ MySQL/MariaDB, PostgreSQL, SQLite, SQL Server, MongoDB, Redis và Elasticsearch/OpenSearch.

1. Bấm **New connection**, chọn loại CSDL, nhập host, cổng, user và mật khẩu. Có thể kết nối qua SSH tunnel.
2. Bấm **Test**, rồi **Save**.
3. Bấm đúp vào kết nối để mở. Mở rộng database, bảng, collection hoặc index trên cây.
4. Mở **tab truy vấn** để chạy SQL, lệnh Mongo, lệnh Redis hoặc truy vấn DSL của Elasticsearch. Kết quả hiện trong bảng, có thể sửa, lọc và xuất.
5. **Tải lại và tự tải lại:** tab bảng và tab truy vấn có nút **Reload** (F5 trong tab bảng) và danh sách **Auto**: tắt, 5 giây, 10 giây, 30 giây, 1 phút hoặc 5 phút. Tự tải lại tạm dừng khi bạn đang sửa chưa lưu hoặc đang mở hộp thoại; trong tab truy vấn chỉ chạy lại truy vấn chỉ đọc (SELECT, SHOW, find, GET…). Lựa chọn được nhớ theo từng tab.
6. **Nhân đôi:** chuột phải vào bảng, chọn **Duplicate table…** (collection, index hoặc key với MongoDB, Elasticsearch, Redis), nhập tên mới rồi chọn **Structure and data** (cấu trúc và dữ liệu) hoặc **Structure only** (chỉ cấu trúc). Chuột phải vào database, chọn **Duplicate database…** để sao chép cả database MySQL, PostgreSQL, MongoDB hoặc SQLite. MySQL dùng `CREATE TABLE … LIKE`, PostgreSQL sao chép bằng `CREATE DATABASE … TEMPLATE` (không ai khác được kết nối vào database nguồn), SQLite ghi bản sao file ngay cạnh file gốc, MongoDB sao chép chạy nền.

**Elasticsearch:** nhập địa chỉ HTTP (ví dụ `http://localhost:9200`), kèm user và mật khẩu nếu có bật bảo mật. Các index hiện trên cây. Bạn xem document trong bảng hoặc chạy request kiểu `GET /index/_search` trong tab truy vấn.

**Trong bản native:**

- **Ctrl+P** tìm trong cây. Kết quả được tô sáng và các nút chứa nó tự mở ra; Esc để xoá ô tìm.
- Chuột phải vào bảng để tạo script **SELECT**, **INSERT** hoặc **CREATE**. Script mở trong tab truy vấn mới và chỉ chạy khi bạn bấm chạy.
- Trong lưới kết quả, **Ctrl+C** sao chép các ô đang chọn dạng TSV, **Ctrl+Shift+C** sao chép kèm tên cột.
- Khi đang tải dữ liệu, cấu trúc, DDL hoặc truy vấn, thẻ chờ có nút **Huỷ**. Lệnh ghi đã gửi đi thì vẫn chờ cho xong.
- Kết nối Elasticsearch mở trang xem cụm. **Tổng quan** hiện tình trạng cụm, phân bổ shard và lưới node (vai trò, heap, CPU, ổ đĩa); bấm vào shard chưa được gán để xem lý do (chỉ đọc). Console có menu đoạn mẫu và lưu lịch sử riêng cho từng kết nối. Request `_bulk` có lệnh xoá sẽ hỏi lại trước. Kết quả tìm kiếm chuyển giữa bảng và JSON, chọn được cột, và xuất trang hiện tại ra CSV hoặc JSON.

Kết nối dùng chung với ứng dụng Strata chạy riêng.

## 2. API (kiểu Postman)

Công cụ API là Relay. Mở ra là đã đăng nhập sẵn, không có màn hình login. DevSuite tự giữ một tài khoản cục bộ riêng.

- Tạo **collection** và **request**. Mỗi request có method, URL, params, headers, body và auth.
- Dùng **environment** với biến `{{tên_biến}}`.
- Gửi request bằng **Ctrl+Enter**. Khung response hiện status, thời gian, dung lượng, headers và body đã định dạng.
- Lịch sử, import cURL/collection Postman và sinh code nằm ở các menu bên.
- **Dán lệnh cURL** thẳng vào ô URL: method, URL, headers và body được điền sẵn. Lệnh copy từ bash, cmd của Windows (xuống dòng bằng `^`) và PowerShell (`curl.exe`, xuống dòng bằng dấu backtick) đều dùng được.
- **Tự lưu:** khi tick ô **Auto save** cạnh nút **Save**, thay đổi của request đã lưu được ghi sau khoảng một giây ngừng gõ. Request mới phải lưu một lần trước. Request trong collection chia sẻ chỉ đọc thì không được lưu.

## 3. Code (kiểu VS Code)

- **Mở thư mục** để hiện Explorer. Thư mục gần đây nằm ở màn hình chào. **Ctrl+O** mở một file, **Ctrl+N** tạo file mới.
- **Ctrl+P** mở nhanh file. **Ctrl+Shift+P** mở command palette. **Ctrl+Shift+F** tìm và thay trong cả thư mục.
- **Ctrl+S** lưu, **Ctrl+W** đóng tab, **Ctrl+B** ẩn/hiện thanh bên, **Ctrl+`** mở terminal tích hợp.
- **Source Control** cho phép stage, unstage, huỷ thay đổi và commit. Lề editor đánh dấu dòng thêm, sửa và xoá.
- **Xem trước Markdown** hiển thị an toàn và vẽ khối ```` ```mermaid ```` thành sơ đồ. File `.mmd` cũng xem trước dạng sơ đồ. Ảnh xem trực tiếp.
- Chuột phải vào file để dùng **Git: Lịch sử file / Blame**, mở bằng Git, Mermaid hoặc Arke, hay hiện trong Explorer.
- **Tự lưu:** mục **Auto Save** trên thanh trạng thái chuyển giữa *after delay* (lưu sau một giây ngừng gõ, mặc định), *on focus change* (lưu khi rời editor, cửa sổ hoặc tab Code) và *off*. File chưa có tên thì không tự lưu: hãy lưu một lần bằng Ctrl+S.
- **Trong bản native:** `Ctrl+\` tách editor thành hai nhóm (kéo tab sang nhóm kia, hoặc chuyển bằng Ctrl+Alt+phím mũi tên). **Ctrl+Shift+O** liệt kê các symbol trong file (hàm, kiểu, tiêu đề Markdown) để nhảy tới. **Thay tất cả** trong thư mục cho xem trước từng file, có ô tick, trước khi ghi. Nút **Mở thay đổi** so sánh file với HEAD theo hai bên, tính cả phần chưa lưu.

## 4. Git: tập trung review code

Mở repository bằng **Mở repository** hoặc từ Code ("Mở trong Git"). Công cụ Git mở sẵn ở chế độ **Review**.

### Review thay đổi

1. Trên cùng, chọn **cần review** (một branch, hoặc *Working tree* cho thay đổi chưa commit) và **→ vào** branch đích (thường là `main`/`master`). DevSuite so sánh từ merge base, giống một pull request. Nút **⇄** đổi chiều, nút **↻** chạy lại.
2. Dòng tóm tắt cho biết số commit và file, số dòng thêm và bớt, số file đã xem và số nhận xét.
3. Khung trái có ba tab:
   - **File**: mọi file thay đổi kèm số +/−. Tick **đã xem** khi xong một file.
   - **Vấn đề**: kiểm tra tự động trên các dòng được thêm, xếp theo lỗi → cảnh báo → gợi ý. Bấm vào để nhảy tới dòng.
   - **Commit**: các commit trong khoảng so sánh.
4. Khung phải hiện diff của file đang chọn, các vấn đề hiện ngay dưới dòng tương ứng. **Bấm vào số dòng để thêm nhận xét.** **Alt+↑ / Alt+↓** chuyển file.
5. **Copy báo cáo** chép một bản review Markdown vào clipboard, gồm tóm tắt, vấn đề và nhận xét theo file và dòng. **Xuất báo cáo…** lưu ra file `.md` để dán vào pull request hoặc chat.

Nhận xét và dấu "đã xem" được lưu theo repository và khoảng so sánh, nên có thể dừng giữa chừng rồi quay lại.

### So sánh thay đổi (trình so sánh kiểu WebStorm)

Mọi diff trong công cụ Git đều mở trong trình so sánh hai bên giống **Show Diff** của WebStorm, gồm Review, Local Changes, chi tiết commit và lịch sử file.

- **Bản cũ bên trái, bản mới bên phải**, tô màu cú pháp và đánh dấu thay đổi tới từng từ.
  - Tiêu đề phía trên mỗi bên cho biết đó là bản nào: merge base, commit, *Index (đã stage)* hay *Working tree*.
  - Dòng không có ở một bên được gạch chéo.
- **F7 / Shift+F7** (hoặc nút **▼ / ▲**) nhảy tới thay đổi sau hoặc trước. Bộ đếm hiện *Thay đổi 2/5*.
- **Hai bên / Một cột** đổi giữa so sánh song song và gộp một cột.
- **Bỏ qua khoảng trắng** ẩn thay đổi chỉ do thụt lề hay dấu cách cuối dòng.
- **Thu gọn đoạn không đổi** gập các đoạn không thay đổi.
- **Bên working tree sửa được trực tiếp.** Sửa dòng ngay trong diff như WebStorm, Ctrl+S để lưu. Khi mở file khác, phần sửa cũng tự được lưu.
- Trong Review, vấn đề được tô sáng trên dòng của nó, thông báo hiện ở cuối dòng, kèm chấm màu ở lề và vạch trên thanh cuộn. Nhận xét hiện thành khối ngay dưới dòng. Muốn thêm nhận xét, bấm vào số dòng hoặc chuột phải → *Thêm nhận xét review*.
- **So sánh / Diff git** trên đầu file chuyển sang diff gộp kiểu git cổ điển, dùng khi cần stage hoặc huỷ từng hunk. Lựa chọn được ghi nhớ.

### Phân tích code trước khi commit

Giống hộp thoại commit của WebStorm, ô **Phân tích code** dưới ô commit message được bật sẵn. Khi bấm **Commit**, DevSuite chỉ kiểm tra **các dòng đã stage** bằng cùng bộ quy tắc của Review: secret, `debugger`, `console.log`, dấu xung đột, TODO mới… Nếu có vấn đề, một hộp thoại liệt kê file, dòng và đoạn code. Bạn có thể **Huỷ**, **Xem lại trong Review** (mở Review cho working tree), hoặc **Vẫn commit**.

**Các kiểm tra tự động gồm:**

- Dấu xung đột merge.
- Private key, AWS key và access token.
- Mật khẩu hoặc secret viết cứng, và file `.env` hay file khoá bị commit.
- `debugger`, `console.log`, `dbg!`, `todo!` và `.unwrap()`.
- Test bị focus (`it.only`, `fdescribe`) và lệnh in debug còn sót trong PHP, Python, Java, Go.
- `SELECT *` và `eval`.
- TODO/FIXME, dòng quá dài và khoảng trắng cuối dòng.

### Các chức năng Git khác

- **Commits**: đồ thị commit theo làn branch, chi tiết commit và diff từng file. Tải thêm lịch sử ở cuối danh sách.
- **Changes**: stage hoặc unstage cả file hay từng **hunk**, huỷ thay đổi, commit (Ctrl+Enter). Có thể amend commit cuối.
- **Blame / Lịch sử file**: chuột phải vào file. Blame cho biết ai sửa từng dòng và trong commit nào. Lịch sử theo được cả khi file đổi tên.
- **Branch, remote, tag, stash** ở thanh bên: checkout, tạo, merge, rebase, xoá, push và pull.
  - Chuột phải vào branch → **Review** để review branch đó vào branch hiện tại.
  - Chuột phải vào remote để fetch, sửa hoặc xoá. Dùng **Thêm remote…** để thêm remote mới.

## 5. Terminal

Terminal thật trên Windows ConPTY: **cmd**, **PowerShell**, **PowerShell 7**, **Git Bash** và **WSL**, tuỳ cái nào đã cài.

- **+** mở tab mới, **⌄** chọn profile.
- Ctrl+Shift+T mở tab mới, Ctrl+Shift+W đóng tab. Ctrl+= và Ctrl+− đổi cỡ chữ.
- Bôi đen để copy. Dán bằng Ctrl+V hoặc chuột phải.
- **Tab SSH** mở từ công cụ Linux cũng nằm ở đây.
- **Trong bản native:** nhấp đúp vào tab để đổi tên. Chuột phải trong terminal để sao chép, dán, chọn tất cả, **sao chép đầu ra của lệnh cuối**, tìm, xoá màn hình và chia khung. Ctrl+0 đưa cỡ chữ về mặc định. Khi đã đóng tab cuối cùng, trang trống có nút để mở shell mới.
- **AI agent:** các nút bên phải thanh tab mở **Claude Code**, **Codex**, **Gemini CLI**, **Copilot CLI**, **Qwen Code** hoặc **OpenCode** trong tab mới, tại thư mục của tab hiện tại (chuột phải vào nút để chọn thư mục khác). Nút mờ là CLI đó chưa cài: bấm vào sẽ mở tab PowerShell có sẵn lệnh cài (ví dụ `npm install -g @anthropic-ai/claude-code`) để bạn xem rồi bấm Enter. **↻** kiểm tra lại sau khi cài.

## 6. Lịch

Tab hiện **Google Calendar**, **Google Tasks** và **Google Keep** (ghi chú) ngay trong DevSuite. Chọn bằng các nút ở trên cùng.

- Lần đầu đăng nhập Google. Phiên đăng nhập được giữ lại, lần sau mở ra là đã đăng nhập.
- **Reload** tải lại trang, **Home** về trang đầu, **Open in window** mở trong cửa sổ riêng.
- Khi đang mở menu hoặc hộp thoại của DevSuite, trang tạm ẩn và hiện lại khi đóng.
- Ở chế độ trình duyệt (devsuite-web), tab hiện chế độ nhúng lịch của Google.

## 7. Mermaid

Trình vẽ sơ đồ: viết mã Mermaid bên trái, sơ đồ cập nhật ngay bên phải khi gõ.

- **Mẫu ▾** có flowchart, sequence, class, state, ER, Gantt, pie, mindmap, Git graph, timeline và kiến trúc.
- **Mới / Mở… / Lưu / Lưu thành…** làm việc với file `.mmd`. Ctrl+S để lưu.
- Zoom bằng **− / +**, Ctrl+lăn chuột, **Vừa** hoặc **1:1**. Kéo thanh chia để đổi kích thước hai khung.
- **Copy SVG**, **Xuất SVG** và **Xuất PNG** (độ phân giải 2×, nền theo giao diện).
- Lỗi cú pháp hiện dưới sơ đồ, sơ đồ đúng gần nhất vẫn được giữ.
- Sơ đồ Mermaid cũng hiện trong xem trước Markdown của Code. File `.mmd` từ Code hoặc OneDrive mở thẳng vào đây.

## 8. Linux: quản trị server qua SSH

### Thêm server

Bấm **+ Thêm** rồi nhập:

- Tên, host, cổng (22) và user.
- Xác thực: **mật khẩu**, hoặc file **private key** (kèm passphrase nếu có).
- Nhóm, dùng để sắp xếp danh sách.

Bấm **Kiểm tra kết nối**. Lần đầu, DevSuite hiện fingerprint host key của server và ghi nhớ nó. Nếu sau này key bị đổi, kết nối sẽ bị từ chối để chống tấn công man-in-the-middle. Mật khẩu được mã hoá bằng Windows DPAPI, không bao giờ lưu dạng chữ thường.

### Các tab

- **Tổng quan**: tự làm mới mỗi 5 giây.
  - Hostname, hệ điều hành, kernel, uptime.
  - % CPU và load.
  - RAM và swap.
  - Ổ đĩa.
  - Card mạng.
  - Cổng đang nghe.
  - Container Docker.
  - User đang đăng nhập.
- **Tiến trình**: các tiến trình tốn CPU hoặc RAM nhất, có ô lọc. Chuột phải để dừng (`kill -15`) hoặc buộc dừng (`kill -9`).
- **Dịch vụ**: các dịch vụ systemd kèm trạng thái. Có thể start, stop, restart, reload, enable, disable, xem status hoặc mở log. Cần server dùng systemd.
- **Nhật ký**: `journalctl` (toàn bộ hoặc một unit) hoặc phần cuối của một file log bất kỳ, có lọc grep và tuỳ chọn sudo.
- **Chạy lệnh**: chạy lệnh bất kỳ, có nút lệnh nhanh cho các kiểm tra thường dùng và lịch sử lệnh. Tick **sudo** để chạy bằng root. DevSuite đưa mật khẩu đã lưu vào `sudo -S` qua stdin, nên mật khẩu không xuất hiện trên dòng lệnh.
- **>_ Terminal SSH** mở shell tương tác đầy đủ trong một tab Terminal.

Chuột phải vào server trong danh sách để mở terminal, sửa, nhân bản, copy lệnh `ssh` hoặc xoá.

## 9. OneDrive

DevSuite hiện các thư mục OneDrive mà ứng dụng OneDrive của Windows đang đồng bộ trên máy, gồm cả tài khoản cá nhân và cơ quan/trường học.

- Cột **Trạng thái** cho biết ☁ chỉ trên mạng, ✓ có trên máy này, hoặc ● luôn giữ trên máy này.
- Bấm đúp vào thư mục để mở. Dùng **↑** hoặc Backspace để lên cấp, hoặc bấm đường dẫn để quay lại. Có thể lọc theo tên và sắp xếp theo mọi cột.
- Bấm đúp vào file:
  - File văn bản hoặc code mở trong **Code**.
  - File `.mmd` mở trong **Mermaid**.
  - File khác mở bằng ứng dụng mặc định của Windows.
- **Chuột phải** vào mục (Ctrl+click để chọn nhiều):
  - **Luôn giữ trên máy này** tải về và giữ lại.
  - **Giải phóng dung lượng** đưa về trạng thái chỉ trên mạng.
  - Ngoài ra có thể mở bằng Code, Terminal, Git hoặc Arke, hiện trong Explorer, hay copy đường dẫn.
- **OneDrive trên web** mở onedrive.live.com trong cửa sổ riêng, dùng để chia sẻ link, xem thùng rác và lịch sử phiên bản.

Nếu không tìm thấy thư mục OneDrive, hãy cài và đăng nhập ứng dụng OneDrive của Windows, hoặc dùng OneDrive trên web.

## 10. Arke (trình quản lý file)

[Arke](https://github.com/Koimsurai/Arke) là trình quản lý file nhanh cho Windows, viết bằng Rust và vẽ bằng GPU. Đây là chương trình riêng (giấy phép AGPL-3.0); DevSuite tìm, tải và hiển thị Arke ngay trong tab Arke.

- **Arke gắn trong tab:** trong bản desktop, mở tab sẽ khởi chạy Arke và gắn cửa sổ của nó vào tab. Nếu Arke đang chạy sẵn, DevSuite gắn chính cửa sổ đó. Thanh phía trên có **Open folder…** (mở thư mục), **Re-dock** (gắn lại nếu cửa sổ lệch chỗ), **Pop out** (trả Arke về cửa sổ thường, giữ nguyên các tab) và **Setup** (trang tải về và cài đặt bên dưới; **Back to Arke** để quay lại). Khi đóng DevSuite, Arke được trả lại thành cửa sổ thường. Ở chế độ trình duyệt, Arke mở trong cửa sổ riêng.

- **Tìm Arke:** DevSuite tìm theo thứ tự: file exe bạn đã chọn, thư mục tải về của DevSuite, bản đã cài (Settings › Apps), Scoop, rồi `PATH`. Thẻ trạng thái hiện phiên bản, nơi tìm thấy và đường dẫn exe.
- **Tải về:** chọn thư mục (mặc định `%LOCALAPPDATA%\DevSuite\tools\Arke`) rồi bấm **Tải và cài Arke**. DevSuite tải bản portable `arke-<phiên bản>.exe` mới nhất (x64 hoặc ARM64) từ GitHub Releases và so với mã SHA-256 được công bố trước khi lưu thành `arke.exe`. Thiếu mã hoặc mã không khớp thì file bị bỏ. Cùng nút này dùng để cập nhật bản đã tải; bản cài đặt và bản Scoop tự cập nhật.
- **Chọn exe khác…** dùng một `arke.exe` có sẵn.
- **Mở nhanh** liệt kê các thư mục cá nhân, thư mục Code gần đây, repository Git gần đây và OneDrive. Bấm vào để mở trong Arke đang gắn trong tab.
- **Mở trong Arke** còn có trong menu chuột phải của Explorer trong Code, OneDrive, danh sách thay đổi của Git, và nút **Arke** trên thanh công cụ Git. Với một file, Arke mở thư mục chứa file đó.

Arke chạy một cửa sổ cho mỗi người dùng: thư mục mở từ DevSuite thành tab mới trong cửa sổ đó.

## 11. Tiện ích (bản native)

Các tiện ích nhỏ cho lập trình viên, mỗi tiện ích một trang, nằm trên thanh bên của bản native. Danh sách bên trái chia trang theo nhóm:

| Nhóm | Trang |
|---|---|
| Lập trình | JSON, máy tính lập trình, định dạng mã, dữ liệu mẫu, mã hoá và hash, đổi đơn vị, thời gian và tạo mã (timestamp, cron, UUID, mật khẩu) |
| Văn bản | Xử lý văn bản, ký tự Unicode, kiểm tra regex, so sánh văn bản |
| Hệ thống | Giám sát hệ thống, xem file log, biến môi trường và PATH, mạng (IP/CIDR, DNS, kiểm tra cổng) |
| Thiết kế | Màu sắc, ảnh, mã QR |
| Ghi chép | Hẹn giờ và Pomodoro, tra cứu nhanh, ghi chú và việc cần làm, đoạn mã |

- **Tìm trang:** gõ vào ô **Tìm tiện ích…** ở đầu danh sách. Tên và mô tả khớp cả tiếng Việt lẫn tiếng Anh, gõ có dấu hay không dấu đều được. ↑ / ↓ chuyển giữa các kết quả, Enter mở kết quả đầu tiên, Esc xoá ô tìm.
- **Ctrl+PageUp / Ctrl+PageDown** chuyển sang trang trước / sau.
- **Thu gọn danh sách:** nút menu ở góc trên bên phải thu danh sách lại chỉ còn biểu tượng. Khi cửa sổ hẹp, danh sách cũng tự thu gọn.
- Mỗi trang giữ nguyên công việc khi DevSuite đang chạy, và lưu cài đặt riêng vào `native-tb-<tên>.json` trong thư mục dữ liệu (ví dụ ghi chú, đoạn mã, màu đã lưu hay hẹn giờ).
- Vài phím tắt trên các trang: F3 / Shift+F3 kết quả kế tiếp / trước (regex, xem log), F7 / Shift+F7 thay đổi kế tiếp / trước (so sánh văn bản), Ctrl+Enter tạo dữ liệu (dữ liệu mẫu, thời gian) hoặc sao chép (đoạn mã), Ctrl+N ghi chú hoặc đoạn mã mới, Space / L / R để chạy/dừng, ghi vòng và đặt lại đồng hồ bấm giờ.
- Hẹn giờ vẫn chạy khi bạn dùng công cụ khác, và hiện thông báo khi hết giờ.

---

## Dữ liệu được lưu ở đâu

Mọi thứ nằm trong `%APPDATA%\DevSuite`:

| Thư mục | Nội dung |
|---|---|
| `relay\` | Collection, environment và lịch sử API, cùng tài khoản Relay cục bộ của DevSuite |
| `linux\` | Danh sách server (`hosts.json`, secret mã hoá DPAPI) và host key đã ghi nhớ (`known_hosts.json`) |
| `arke.json` | File exe Arke và thư mục tải về bạn đã chọn |
| `native-*.json` | Cài đặt của bản native, ví dụ `native-toolbox.json`, `native-tb-<tên>.json` (các trang Tiện ích) và `native-themes.json` (giao diện tuỳ chỉnh) |
| (bộ nhớ WebView) | Cài đặt giao diện, thư mục gần đây, nhận xét review, bản nháp Mermaid |

Kết nối database do Strata lưu trong thư mục riêng của nó.

Khi gỡ cài đặt, bộ gỡ sẽ hỏi có xoá `%APPDATA%\DevSuite` không.

## Xử lý sự cố

| Vấn đề | Cách xử lý |
|---|---|
| Cửa sổ trắng | Cài Microsoft Edge WebView2 Runtime. |
| Git báo không tìm thấy git | Cài Git for Windows và đảm bảo lệnh `git` có trong `PATH`. |
| SSH báo "host key changed" | Server đã cài lại, hoặc có thứ gì đó đang chặn kết nối. Nếu tin tưởng thay đổi này, xoá mục của host đó trong `known_hosts.json`. |
| Tab Dịch vụ trống | Server không dùng systemd (ví dụ Alpine hoặc container). Hãy dùng **Chạy lệnh** hoặc **Nhật ký** với file log. |
| Trạng thái OneDrive không đổi | Ứng dụng OneDrive phải đang chạy và đã đăng nhập. "Giải phóng dung lượng" cho file đang mở ở ứng dụng khác sẽ chờ đến khi file được đóng. |
| Tải Arke bị lỗi | DevSuite cần truy cập được github.com. Lỗi "SHA-256 không khớp" nghĩa là file đã bị thay đổi trên đường tải; không có gì được cài. |
| Chế độ trình duyệt | Chạy `devsuite-web.exe` rồi mở địa chỉ được in ra. Khi đó hộp thoại chọn file sẽ là ô nhập đường dẫn đơn giản. |
