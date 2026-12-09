# Nhật ký thay đổi

[English](CHANGELOG.md)

## Chưa phát hành (sau 0.2.0)

Đã build thành `dist\DevSuite-0.2.0-setup.exe`. Số phiên bản chưa được nâng.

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
