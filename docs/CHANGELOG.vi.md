# Nhật ký thay đổi

[English](CHANGELOG.md)

## Chưa phát hành (sau 0.2.0)

Đã build thành `dist\DevSuite-0.2.0-setup.exe`. Số phiên bản chưa được nâng.

### Bản native: công cụ trong cửa sổ riêng
- Mọi công cụ trừ Lịch và Arke đều tách được ra cửa sổ riêng: chuột phải trên thanh bên (**Mở trong cửa sổ riêng**), dùng command palette, hoặc bấm **Ctrl+Alt+P**. Bấm Ctrl+Alt+P trong cửa sổ đó, nút đưa về, hoặc đóng cửa sổ thì công cụ quay về.
- Cửa sổ chính cho biết công cụ đang ở đâu, kèm nút **Đến cửa sổ đó** và **Đưa về cửa sổ chính**. Công cụ đã tách không bao giờ là một nửa của chế độ chia đôi.
- Mỗi cửa sổ riêng có nút ghim **Luôn ở trên cùng**. Lần chạy sau, các cửa sổ riêng mở lại đúng vị trí và kích thước cũ.
- Ctrl+Alt+L khoá được từ cửa sổ riêng. Khi DevSuite khoá, các cửa sổ riêng bị ẩn và hiện lại sau khi mở khoá.
- Arke không bao giờ gắn vào cửa sổ riêng, và bàn phím đi theo Terminal khi nó chuyển giữa các cửa sổ.

### Bản native: các trang Tiện ích
- Trang **Markdown** mới: editor có thanh định dạng và phím tắt, xem trước trực tiếp với cuộn đồng bộ, khung mục lục, đếm từ và thời gian đọc, mở / lưu `.md`, xuất và sao chép HTML.
- **JSON:** so sánh với tài liệu thứ hai theo đường dẫn, sửa JSON hỏng (chú thích, dấu nháy, key không nháy, dấu phẩy, `True` / `None` / `NaN`, ngoặc chưa đóng), sinh struct Go và JSON Schema, chép đường dẫn dạng JavaScript / Python.
- **Regex:** tab thử từng dòng, code tìm tất cả cho JavaScript, Python, Go, Java, C# và PHP, mẫu đã lưu.
- **Máy tính lập trình:** biến, thêm hàm và danh sách hàm, xem số IEEE-754, Alt+1 … Alt+5 chuyển tab.
- **Mã hoá & Hash:** kiểm tra chữ ký JWT HS256 / HS384 / HS512 (secret chỉ giữ trong bộ nhớ), HMAC từ MD5 tới SHA-512 kèm so sánh MAC, xem ảnh từ Base64, tách URL kèm bảng query.
- **Thời gian:** đồng hồ thế giới, nhập thời gian tương đối hoặc viết chữ, tuần ISO, ngày làm việc trừ ngày lễ Việt Nam, 5 tới 50 lần chạy cron kế tiếp.
- **Văn bản:** ngắt dòng ở N cột, lọc dòng trùng kèm số lần, giữ hoặc bỏ dòng khớp, thống kê từ.
- **So sánh văn bản:** chép patch của một thay đổi, tải lại file (F5), Alt+↑ / Alt+↓, Ctrl+Shift+C, Ctrl+S.
- **Ghi chú:** thẻ và tìm bằng `#thẻ`, xuất ra `.md` (Ctrl+Shift+S), ghim bằng Ctrl+Shift+P. **Đoạn mã:** thư mục lồng nhau, chấm màu theo ngôn ngữ, tab stop `${1:text}`.
- **Giám sát hệ thống:** thanh CPU từng nhân, tốc độ mạng và ổ đĩa, cây tiến trình.
- **Xem file log:** nhiều thẻ, dấu trang (Ctrl+F2, F2 / Shift+F2), quy tắc tô màu đã lưu, xuất các dòng đang hiện.
- **Biến môi trường:** sửa PATH của người dùng trên bản nháp, chỉ ghi sau khi xem thay đổi và xác nhận, có sao lưu trước; chép biến dạng PowerShell, cmd hoặc bash.
- **Màu sắc:** thang 50–950, xuất CSS, SCSS, Tailwind hoặc JSON, bảng màu có tên.
- **Ảnh:** thông tin EXIF, dung lượng dự kiến, đổi định dạng hàng loạt có tiến độ (không ghi đè).
- **Mã QR:** đọc mã từ ảnh, xuất hàng loạt vào thư mục, logo ở giữa, kiểm tra đọc lại.
- Cài đặt của các trang được ghi ra file tạm rồi mới đổi tên thành file thật.

### Bản native: Gõ Việt
- Mô phỏng bộ máy: gõ phím và xem bộ gõ sẽ ra chữ gì với cài đặt hiện tại.
- Thẻ tra phím Telex, VNI và VIQR, ví dụ trực tiếp cho kiểu đặt dấu và kiểm tra chính tả.
- Chuyển đổi: phím Telex / VNI sang chữ có dấu, Unicode → VIQR và VIQR → Unicode.
- Từ tắt có thể theo chữ hoa (`Vn` → *Việt Nam*, `VN` → *VIỆT NAM*; mặc định tắt), tìm được bằng Ctrl+F, dòng có vấn đề được đánh dấu. Xoá tất cả phải bấm hai lần.

### Bản native: Lịch
- Thanh trên cùng hiện ngày âm lịch hôm nay. Bấm vào để xem cả tháng với ngày dương và ngày âm; bấm một ngày để mở trong Google Calendar.
- Nút đổi kiểu xem ngày / tuần / tháng / lịch biểu và nút **Sự kiện mới** ở trang Calendar. Phím khi DevSuite giữ bàn phím: D, W, M, A (kiểu xem), T (hôm nay), N hoặc C (sự kiện mới), R hoặc F5 (tải lại). Có popup liệt kê phím.

### Bản native: API, Code, Database, Elasticsearch, Terminal
- **API:** sinh code và Copy as dạng Rust (reqwest); Copy as cURL đã điền biến; URL đã điền biến dưới ô URL; lọc lịch sử theo kết quả và **Gửi lại**; lọc headers của response; phím Ctrl+T, Ctrl+W, Ctrl+D, Ctrl+L, Ctrl+Tab / Ctrl+PageDown, có popup phím tắt.
- **Code:** breadcrumb bấm được kèm symbol, mở lại tab vừa đóng (Ctrl+Shift+T), nhảy tới dấu ngoặc (`Ctrl+Shift+\`), đóng các tab bên phải, đóng các tab đã lưu.
- **Database:** bảng chi tiết dòng (Ctrl+D), cột rộng vừa nội dung, menu đoạn SQL mẫu, popup phím tắt, thời gian chạy và số dòng trong lịch sử truy vấn.
- **Elasticsearch:** bộ dựng truy vấn (Ctrl+B), tìm kiếm đã lưu theo kết nối, tự làm mới Tổng quan và Node, cây mapping có kiểu và chép đường dẫn, chép request `GET` của document.
- **Terminal:** đoạn lệnh đã lưu (Ctrl+Shift+P; dán vào dấu nhắc, không tự chạy), gửi phím tới cả hai khung khi chia, màu tab, dấu báo chuông, lưu output ra file, danh sách phím tắt.

### Bản native: Git, Linux, Mermaid, OneDrive
- **Git:** push, pull kiểu rebase, checkout detached, cherry-pick và revert đều hỏi trước; hộp thoại push cho biết đẩy lên đâu và bao nhiêu commit; `author:` và `path:` trong ô tìm lịch sử; rê chuột lên branch xem đi trước / sau HEAD; phím tắt kèm thẻ tra cứu (Ctrl+Shift+S hỏi trước khi stash); repository không đọc được thì có nút Thử lại.
- **Linux:** ghim server, chép `user@host` hoặc lệnh `ssh`, hỏi lại trước lệnh nguy hiểm (`rm`, `systemctl stop`, `docker rm`, …), lọc lệnh đã lưu và lịch sử, thời gian chạy và tên server dưới kết quả, F5 và Ctrl+F, chép dòng lệnh hoặc PID của tiến trình.
- **Mermaid:** tìm và thay (Ctrl+F / Ctrl+H), file gần đây, bố cục trên dưới, thanh lỗi nhảy tới dòng, ô lọc trong menu mẫu.
- **OneDrive:** lọc theo loại, sắp xếp theo loại, đường dẫn có danh sách thả xuống, thanh lựa chọn cho nhiều mục (đưa vào Thùng rác có hỏi trước), tổng hợp thư mục, đổi tên an toàn hơn (báo tên không hợp lệ, hỏi khi đổi phần mở rộng), **Mở bằng…** và **Chép tên**.

### Bản native: Tiện ích
- Công cụ mới trên thanh bên, gồm 23 trang tiện ích chia thành năm nhóm:
  - **Lập trình:** JSON, máy tính lập trình, định dạng mã (SQL, XML/HTML, CSS, YAML ↔ JSON, query ↔ JSON), dữ liệu mẫu, mã hoá và hash, đổi đơn vị, thời gian và tạo mã (timestamp, cron, UUID, mật khẩu).
  - **Văn bản:** xử lý văn bản (hoa/thường, bỏ dấu, xử lý dòng, tìm thay, lorem), ký tự Unicode, kiểm tra regex, so sánh văn bản, Markdown.
  - **Hệ thống:** giám sát hệ thống (CPU, bộ nhớ, tiến trình, cổng), xem file log dung lượng bao nhiêu cũng được, biến môi trường và PATH, mạng (IP/CIDR, tra DNS, kiểm tra cổng TCP, card mạng).
  - **Thiết kế:** màu sắc kèm kiểm tra độ tương phản, ảnh (đổi cỡ, cắt, đổi định dạng, ICO, data URI, SVG sang PNG), mã QR.
  - **Ghi chép:** hẹn giờ (bấm giờ, đếm ngược, Pomodoro), tra cứu nhanh, ghi chú Markdown và việc cần làm, đoạn mã.
- Ô tìm kiếm phía trên danh sách tìm trang theo tên hoặc mô tả, gõ có dấu hay không dấu đều được. Enter mở kết quả đầu tiên.
- Bấm nút menu để thu danh sách lại chỉ còn biểu tượng. Khi cửa sổ hẹp, danh sách tự thu gọn.
- Ctrl+PageUp / Ctrl+PageDown chuyển sang trang trước / sau.
- Mỗi trang lưu cài đặt riêng vào `native-tb-<tên>.json` trong thư mục dữ liệu của ứng dụng. Hẹn giờ vẫn chạy và vẫn báo khi bạn đang ở công cụ khác.

### Bản native: Code
- Tách editor bằng `Ctrl+\`: hai nhóm editor, kéo tab từ nhóm này sang nhóm kia, Ctrl+Alt+phím mũi tên để chuyển tab.
- Đi tới symbol bằng Ctrl+Shift+O (Rust, JS/TS, Python, Go, C#, Java/Kotlin và tiêu đề Markdown).
- Thay thế trong thư mục cho xem trước từng file, có ô tick, trước khi ghi.
- So sánh file đang mở với HEAD theo hai bên. Thay đổi chưa lưu hiện ngay.

### Bản native: Terminal
- Đổi tên tab bằng cách nhấp đúp vào tab, hoặc từ menu của tab.
- Menu chuột phải trong khung terminal: sao chép, dán, chọn tất cả, sao chép đầu ra của lệnh cuối, tìm, xoá màn hình, chia khung.
- Ctrl+0 đưa cỡ chữ về mặc định.
- Khi đóng tab cuối cùng, trang trống hiện các nút để mở shell mới.

### Bản native: Database và Elasticsearch
- Tìm trong cây database bằng Ctrl+P (Esc để xoá). Các nút chứa kết quả được mở ra.
- Chuột phải vào bảng để tạo script SELECT, INSERT hoặc CREATE trong tab truy vấn mới. Script không bao giờ tự chạy.
- Trong lưới kết quả, Ctrl+C sao chép dạng TSV, Ctrl+Shift+C sao chép kèm tên cột.
- Khi đang tải dữ liệu bảng, cấu trúc, DDL, truy vấn, EXPLAIN, sơ đồ ER và so sánh schema, thẻ chờ có nút **Huỷ**. Lệnh ghi đã gửi đi thì vẫn chờ cho xong.
- Xoá một kết nối đã lưu sẽ hỏi lại trước.
- Elasticsearch có trang tổng quan cụm: tình trạng, phân bổ shard, shard chưa được gán kèm lý do, và bấm vào để xem allocation explain (chỉ đọc). Lưới node hiện vai trò, heap, CPU và ổ đĩa.
- Console Elasticsearch có menu đoạn mẫu, thêm endpoint và lịch sử riêng cho từng kết nối. Request `_bulk` có lệnh xoá sẽ hỏi lại trước.
- Kết quả tìm kiếm chuyển giữa bảng và JSON, chọn cột hiển thị, và xuất trang hiện tại ra CSV hoặc JSON.

### Bản native: chỉnh giao diện
- Giao diện > **Tuỳ chỉnh giao diện…** có xem trước trực tiếp, tỉ lệ tương phản kèm nhãn AA/AAA và nút sửa nhanh.
- Danh sách giao diện đã lưu: sửa, nhân bản, đổi tên, xoá (có hỏi lại), nhập và xuất.
- `native-themes.json` được bảo vệ: file không đọc được sẽ được chép riêng thành bản `.bad-<thời điểm>` và không bị ghi đè cho tới khi bạn chọn ghi đè.

### Arke trong DevSuite
- Ở bản desktop, tab Arke gắn chính cửa sổ của Arke vào trong DevSuite. Arke không còn mở cửa sổ riêng.
- Mỗi người dùng chỉ có một cửa sổ Arke. Nếu cửa sổ đó đang mở sẵn, DevSuite gắn nó vào tab. **Pop out** trả nó về thành cửa sổ thường, giữ nguyên các tab. Đóng DevSuite cũng trả lại như vậy.
- Thanh phía trên Arke có **Open folder…**, **Re-dock**, **Pop out** và **Setup**. Setup là trang tải về và cài đặt.
- **Mở trong Arke** từ Code, Git và OneDrive mở thư mục thành tab mới trong Arke đang gắn.
- Arke tạm ẩn khi DevSuite đang mở menu hoặc hộp thoại.
- Phím tắt mới: Ctrl+0.

### Terminal: AI agent
- Bấm một lần là mở tab **Claude Code**, **Codex**, **Gemini CLI**, **Copilot CLI**, **Qwen Code** hoặc **OpenCode**. Tab mở tại thư mục của tab hiện tại; chuột phải vào nút để chọn thư mục khác.
- CLI chưa cài thì nút bị mờ. Bấm vào sẽ mở PowerShell có sẵn lệnh cài. Lệnh chỉ chạy khi bạn bấm Enter.
- Danh sách agent và lệnh của chúng cố định ở phía server: trang chỉ gửi id, không bao giờ gửi dòng lệnh.

### Lịch: Google Calendar, Tasks và Keep
- Ba ứng dụng Google mở ngay trong tab, bằng webview con của bản desktop.
- Chúng dùng chung profile WebView2 của DevSuite, nên chỉ cần đăng nhập Google một lần là được giữ lại.
- Có các nút **Reload**, **Home** và **Open in window**.
- Bản trình duyệt vẫn dùng chế độ xem lịch nhúng.

### Code
- **Tự lưu** có ba chế độ: *after delay* (mặc định, lưu sau 1 giây ngừng gõ), *on focus change* và *off*. Bấm **Auto Save** trên thanh trạng thái để đổi.
- Đã bỏ Notepad: Code làm thay việc đó. Lần đầu chạy phiên bản này, bản nháp trong Notepad được chuyển sang Code thành tab chưa lưu.

### Database (Strata)
- Nút **Reload** và mục **Auto** (tắt, 5 giây, 10 giây, 30 giây, 1 phút, 5 phút) ở tab bảng, tab truy vấn và Server monitor.
  - Lựa chọn được nhớ theo từng tab.
  - Tự tải lại tạm dừng khi còn thay đổi chưa lưu, khi đang mở hộp thoại, và khi tab hoặc cửa sổ bị ẩn.
  - Tab truy vấn chỉ chạy lại truy vấn chỉ đọc.
- **Duplicate table…** sao chép bảng, collection, index hoặc key, kèm hoặc không kèm dữ liệu.
- **Duplicate database…** sao chép cả database. Mỗi loại database dùng cách sao chép riêng:

  | Loại | Cách sao chép database |
  |---|---|
  | MySQL | `CREATE TABLE … LIKE` và `INSERT … SELECT` |
  | PostgreSQL | `CREATE DATABASE … TEMPLATE` |
  | SQLite | `VACUUM INTO`, ghi ra file mới cạnh file cũ |
  | MongoDB | Job chuyển dữ liệu chạy nền của DevSuite |

### API (Relay)
- Dán lệnh cURL vào ô URL là request được điền sẵn. Lệnh copy từ bash, cmd của Windows (xuống dòng bằng `^`) và PowerShell (`curl.exe`, xuống dòng bằng backtick) đều dùng được.
- Có ô **Auto save** cạnh nút Save. Khi tick ô này, request đã lưu được ghi sau 0,8 giây kể từ lần sửa cuối.
  - Request trong collection chia sẻ chỉ đọc thì không được lưu.
  - Thay đổi đang chờ được ghi khi đóng tab hoặc tải lại trang.

### Giao diện
- **Một nền cho mọi công cụ:** nền đã chọn giờ áp dụng cả cho Database và API (nút đổi theme riêng của chúng được ẩn khi chạy trong DevSuite), editor của Code và Mermaid, trình so sánh diff và mọi terminal. Đổi nền là mọi công cụ đổi cùng lúc.
- **Làm lại giao diện tab OneDrive:** danh sách dạng thẻ với cột cố định, nhãn trạng thái, nhóm nút trên thanh công cụ, ô tìm kiếm và đường dẫn bấm được.
- Nền mặc định giờ là trắng.
- Các nền mới: White, Paper, Mist, Mint, Rose, Dark, Midnight, Graphite, và **Auto** theo Windows. Chọn bằng nút mặt trăng.
- Nút mềm hơn, hơi trong suốt, nổi lên khi rê chuột, có phản hồi khi bấm và viền khi được focus. Các hiệu ứng này tắt khi Windows bật chế độ giảm chuyển động.
- Chữ thêm mới trong bản này là tiếng Anh.

### Sửa lỗi
- Con trỏ kéo giãn không còn bị kẹt sau khi kéo thanh chia khung.
- Đường dẫn tải Arke mặc định trong hướng dẫn bị lỗi ký tự, nay đã sửa thành `%LOCALAPPDATA%\DevSuite\tools\Arke`.

### Đã kiểm tra những gì
Các bước kiểm tra chạy trên bản debug và `devsuite.exe` bản release, điều khiển qua WebView2 DevTools và Playwright. Dữ liệu thử đã được xoá sau khi kiểm tra.

| Phần | Kiểm tra | Kết quả |
|---|---|---|
| Các tab | Mở lần lượt cả 10 tab trên bản release | Đạt |
| Arke | Gắn Arke đang chạy vào tab, mở thư mục từ tab khác (thành tab mới trong Arke), tự ẩn khi đổi tab, Pop out trả lại cửa sổ | Đạt |
| Terminal | Nút agent hiện đúng CLI đã cài và chưa cài; Claude Code chạy trong tab riêng | Đạt |
| Lịch | Trang đăng nhập Google hiện ngay trong tab | Đạt (bước đăng nhập để người dùng tự làm) |
| Code | Gõ vào file đang mở là file được lưu xuống ổ đĩa, không cần Ctrl+S | Đạt |
| Giao diện | Menu liệt kê đủ các nền, chọn là áp dụng ngay | Đạt |
| Strata | Auto 5 giây: dòng được thêm từ bên ngoài tự hiện trong bảng | Đạt |
| Strata | Nhân đôi bảng SQLite kèm dữ liệu (đúng cấu trúc, 3 dòng) và nhân đôi cả database SQLite (ra file mới) | Đạt |
| Relay | Dán cURL nhiều dòng là method và URL được điền đúng | Đạt |
| Relay | Bật tự lưu: request đã lưu sau khi sửa được ghi và vẫn còn sau khi tải lại | Đạt |
| Chưa kiểm tra | Nhân đôi trên MySQL, PostgreSQL, MongoDB, Elasticsearch, Redis | Sẽ làm thay đổi database thật |
