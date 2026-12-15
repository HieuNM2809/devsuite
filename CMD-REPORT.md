# Báo cáo phiên cmd-pass10

Nhánh `cmd-pass10` đã gộp:
- `native-ui-tools` tới `3f1393f`, tức toàn bộ đợt 10;
- 10 agent phụ trách khung app, backend và tài liệu;
- 18 agent "xem lại lần hai" các file đợt 10, làm theo yêu cầu của phiên kia.

Mỗi agent làm trong worktree riêng. Mọi nhánh đều được gộp `--no-ff`, không có xung đột. Trước khi gộp, tôi kiểm tra `git diff --stat` của từng nhánh để chắc nó chỉ sửa file của mình.

**Kiểm tra cuối** trên HEAD đã gộp: `cargo check -p devsuite-native -p devsuite-server --offline --tests`, chạy sau khi `touch` mọi file nguồn và dùng `codegen-units=97` để có fingerprint riêng.
- Output có đủ `Checking devsuite-server` và `Checking devsuite-native`.
- Không có lỗi, không có cảnh báo.

**Chuỗi dịch:** chuỗi mới nằm trong `pending-i18n.txt`, gồm 26 dòng `("vi", "en"),` có ghi chú theo agent. Riêng 5 dòng cuối, mục `suitegit`, chỉ để tham khảo: đó là thông báo lỗi thô của server trong `crates/suite/src/linux.rs`, không đi qua `t()`.

## Lưu ý quan trọng về worktree
Worktree của agent được tạo từ `main` (`52ea866`, cuối đợt 8), không phải từ `cmd-pass10`. Hệ quả:
- 10 agent đầu không bị ảnh hưởng, vì các file của họ không đổi trong đợt 9 và 10.
- 18 agent xem lại đã được yêu cầu rebase lên `cmd-pass10` rồi xem lại trên code mới. Agent nào xung đột lớn thì reset và làm lại.
- Vài agent báo đã suýt tạo commit revert file của agent khác lúc squash, rồi tự sửa lại. Tôi đã kiểm tra diff của từng nhánh trước khi gộp.

## Lỗi đã sửa

### Khung app (`main.rs`, `kit.rs`, `theme.rs`, `shell.rs`, `toolbox.rs`, `secure.rs`)
- **main.rs**
  - Ctrl+1..9 bắt cả AltGr, nên gõ `@` trong ô nhập lại chuyển công cụ.
  - Ctrl+\ ở chế độ chia đôi xét nhầm pane bên trái.
  - Có thể ẩn hết mọi công cụ khỏi thanh bên.
  - Kéo một công cụ thả lại chỗ cũ vẫn ghi lại `native.json`.
- **kit.rs**
  - Tên dài trong `tree_row` và tiêu đề `section` tràn ra ngoài.
  - Toast rộng cố định 420 px nên tràn khỏi cửa sổ hẹp.
  - Hai phía của `status_bar` đè nhau.
  - Nút chọn của segmented control trượt lệch khi cuộn.
  - Tooltip của `icon_btn` mất trong vùng bị vô hiệu.
  - `skeleton` cố vẽ rộng vô hạn trong vùng cuộn ngang.
  - Không đổi API công khai.
- **theme.rs**
  - `parse_hex` chấp nhận `#+abcde`.
  - File theme có BOM không đọc được.
  - Theme tự tạo bị xếp sáng hay tối theo nền, nên lệnh tự sửa đổi chữ trắng thành chữ đen. Giờ màu chữ quyết định.
  - Màu chữ trên nền tuỳ chọn được chọn sai.
- **shell.rs**
  - `reg.exe` chạy trên luồng UI. Giờ màu nhấn được đọc qua `RegGetValueW`.
  - Menu chuột phải của thẻ thông báo không bao giờ mở được.
  - Bấm trong menu bật lên làm đóng luôn khung thông báo.
- **toolbox.rs**
  - Kết quả tìm không xếp theo độ khớp.
  - Gõ liền không dấu, như "mahoa", không tìm được.
  - Ô tìm bị kẹt ở trạng thái mở.
  - Id có thể trùng.
- **secure.rs**
  - Khoá màn hình bị từ chối tới khi khởi động lại, nếu lúc đầu Windows Hello vắng mặt.
  - **Mật khẩu trong connection string (`Password=`, `PWD=`, kể cả có nháy hoặc `{…}`) được đưa lên bản sao lưu OneDrive.**

### Backend (`crates/suite`)
- **fsapi.rs**
  - Đổi tên chỉ khác hoa thường bị từ chối.
  - Thay thế trong file làm hỏng file Windows-1252, UTF-8 có byte lỗi hoặc UTF-16 lỗi. Giờ file như vậy bị bỏ qua và ghi vào `errors`.
  - Tìm chuỗi rỗng khớp mọi dòng.
- **git.rs**
  - Stage hunk của file 8-bit (TCVN3, VNI, 1252) bị lỗi, và có thể ghi U+FFFD vào index. Giờ byte không phải UTF-8 đi qua dạng ký tự PUA U+F780–F7FF, nên khứ hồi chính xác. Hệ quả nhìn thấy: diff hiện các byte này thành glyph PUA thay vì �.
  - Output không có giới hạn. Giờ stdout tối đa 256 MiB, stderr 1 MiB.
  - `rebase -i` treo vì chờ trình soạn thảo. Giờ đặt `GIT_SEQUENCE_EDITOR=true`.
- **gitx.rs**
  - `limit + 1` có thể tràn số.
  - Blame không hiểu id SHA-256.
  - `/git/show` đọc cả file trước khi kiểm tra kích thước.
- **linux.rs**
  - `known_hosts.json` hỏng thì mọi khoá đều được tin, và file bị ghi đè.
  - `hosts.json` hỏng bị ghi đè.
  - Mật khẩu sudo có thể bị lệnh đang chạy đọc qua stdin.
  - Stdin không được đóng.
  - stderr không có giới hạn.
  - Một host chậm giữ khoá pool kết nối của mọi host.
  - DPAPI lỗi thì mật khẩu được lưu rỗng.
- **term.rs**
  - Shell bị kill không được chờ thu hồi.
  - `$SHELL` không được đặt trong nháy.
- **arke.rs / arke_dock.rs / onedrive.rs**
  - **`attrib /S` khi ghim thư mục OneDrive đổi nhầm các mục trùng tên.**
  - Hai lần cài Arke chạy song song.
  - Tải lỗi để lại `.part`.
  - Cập nhật lỗi làm mất `arke.exe` cũ.
  - Mutex bị poison làm panic.
  - `arke.json` chưa được ghi nguyên khối.

### Xem lại các file đợt 10
- **tb_table**
  - Mã số dài hơn 18 chữ số bị so sánh như số thực, nên lọc ra cả mã lân cận.
  - File quá lớn bị xoá khỏi danh sách gần đây.
- **mermaid**
  - Alt+↑/↓ làm lẫn CRLF và LF.
  - Sơ đồ mẫu có thể bị coi là phần sửa chưa lưu, và Ctrl+S sẽ ghi đè file thật.
- **tb_net**
  - `://` ở giữa URL bị hiểu là scheme.
  - Ô DNS và ô cổng xử lý `\` khác tab URL, nên `good.com\@evil.com` bị kiểm tra theo `evil.com`.
  - Cảnh báo chép lại nguyên văn bản dán vào, rất dài.
- **onedrive**
  - Tên dài che mất tên thư mục trong kết quả tìm.
  - Thời gian bằng 0 hiện thành năm 1970.
- **code**
  - Vùng "tìm trong vùng chọn" mang sang tab khác, không dịch theo khi gõ, và bỏ qua vùng chọn mới.
  - Link `HTTPS://` viết hoa không mở được.
  - **Link `\\server` làm Windows gửi thông tin đăng nhập.**
- **calendar:** không có lỗi thật. Thêm sắp xếp ngày âm lịch đã lưu và test.
- **tb_env / tb_sysmon**
  - Sắp xếp theo cột đang ẩn.
  - Lệnh cuộn PATH còn sót lại.
- **tb_notes / snippets / cheat**
  - Xuất ghi chú có tên thiết bị Windows (Con, Nul, Aux, COM1…) bị lỗi.
  - Cheat thử lưu lại mãi.
- **tb_time / tb_timer**
  - "Bây giờ" đọc sai đơn vị nên ra năm 1970.
  - Số vòng của bộ đếm không được đặt lại.
- **tb_logview**
  - Thiếu dòng ngữ cảnh khi dòng cuối đang ghi dở.
  - Mốc chỉ có giờ không sang ngày mới qua nửa đêm.
  - Ctrl+End không bật theo dõi khi màn hình trống.
  - Nhãn "N dòng mới" đếm cả dòng không khớp.
- **tb_unicode / tb_text**
  - Ký tự zalgo làm treo tab Length.
  - Đếm từ sai với chữ NFD.
- **api**
  - Tên header có dấu cách thừa bị coi là không hợp lệ.
  - Body bị cắt ở giới hạn 50 MB có thể kết thúc bằng ký tự UTF-8 hỏng.
- **database**
  - Đóng tab làm mất ô đang gõ dở mà không hỏi.
  - Sau khi đóng tab, màn hình chính nhảy sang tab đang ở cửa sổ riêng.
  - Copy `IN (…)` lấy cả dòng đã đánh dấu xoá.
- **tb_encode:** hash hex gõ sai một ký tự bị đọc nhầm là Base64.
- **tb_markdown / preview**
  - **Ảnh `file://server/…` làm lộ thông tin đăng nhập Windows.**
  - Mục lục sai khi tiêu đề có ký tự Markdown.
  - Scheme viết hoa không mở được.
- **tb_qr / tb_image**
  - QR trên nền trong suốt không quét được.
  - Phím tắt vẫn chạy khi đang có hộp thoại hỏi.
  - Ô xem trước có chiều cao âm.
- **tb_diff:** Ctrl+Z sau khi đã hoàn tác bằng nút lại làm lại thay đổi.
- **gitmerge:** **khối `<<<<<<<` không đóng vẫn cho "Lưu & đánh dấu đã giải quyết".**
- **tb_regex:** không có lỗi.

## Bố cục (hẹp/rộng, sáng/tối)
- **Thanh bên**
  - Danh sách công cụ cuộn được khi cửa sổ thấp.
  - Thanh bên "Rộng" tạm thu thành Icon + chữ khi cửa sổ dưới 1000pt.
  - Header của pane chia đôi rút gọn chữ.
- **Theme:** link, chữ mờ, chữ gợi ý và màu cảnh báo/lỗi của egui đạt 4.5:1 ở mọi theme, kèm test cho mọi preset.
- **Khung thông báo, bảng F1, khoá màn hình, hộp thoại sao lưu:** vừa cửa sổ hẹp.
- **Công cụ:**
  - Bảng cổng của Sysmon.
  - Thanh tìm của Code.
  - Thanh công cụ response của API.
  - Header của Encode và Diff.
  - Thẻ thống kê của Text.
  - Menu múi giờ.
  - Banner lỗi của Mermaid.
  - Chữ màu của gitmerge ở theme sáng.

## Tính năng mới
- **Thanh bên:** Ctrl+bấm mở ở pane phải, Shift+bấm mở cửa sổ riêng.
- **Tiện ích:** xếp kết quả theo độ khớp, chip lọc theo nhóm, mục "Ghim" trên trang tổng quan.
- **Thông báo:** số đếm theo loại.
- **Sao lưu:** nút mở thư mục sao lưu.
- **kit:** thêm `elide_middle` và `elide_middle_with`, cùng `theme::readable_on`.
- **Database:** menu "Tab đã đóng gần đây" và nút mở lại tab.
- **Table:** "Ẩn các dòng có giá trị này".
- **Time:** một con số hiện theo cả 4 đơn vị.
- **QR:** quét được SVG và SVGZ.
- **Markdown:** copy link tới tiêu đề.
- **Net:** từ kết quả DNS mở thẳng tab CIDR.
- **gitmerge:** Alt+5 tự gộp xung đột đang chọn.
- **Code:** tô vùng tìm trong vùng chọn.
- **OneDrive:** tooltip hiện ngày giờ chính xác.
- **API:** console có nút copy từng phần.
- **Text:** chế độ so sánh lỏng coi NFC và NFD là một.
- **`/linux/exec`:** trả về `truncated` khi output bị cắt.
- **Tài liệu:** hướng dẫn sử dụng tiếng Việt và tiếng Anh, cùng hai CHANGELOG, có thêm đợt 9 và đợt 10.

## Chưa kiểm chứng / còn mở
- **Không chạy app**, nên chưa nhìn tận mắt bố cục và màu sắc ở bất kỳ theme nào.
- **Test mới chỉ được biên dịch** (`--tests`), chưa chạy, vì quy tắc ổ đĩa.
  - Một số agent đã chạy `cargo test` trước khi có quy tắc và đạt: `secure` (16 test), `shell`/`icons` (20), `fsapi` (15), `arke`/`onedrive` (7).
  - Số liệu test tương phản của theme được kiểm bằng bản tính lại bằng Python.
  - Cần chạy `cargo test -p devsuite-native -p devsuite-server` sau khi gộp.
- **Việc còn mở, chưa sửa:**
  - `mermaid.rs`: lúc mở app đọc cả file đang mở (tối đa 5 MB) trên luồng UI. Lỗi này có từ commit đợt 10 `7c158ca`/`7c70866`. File chỉ có trên OneDrive sẽ bị tải về khi khởi động.
  - `arke_dock::shutdown` có thể chờ tới khoảng 24 giây khi đóng app lúc đang dock Arke.
  - `palette.rs` bắt cả Ctrl+Shift+K, nên công cụ không dùng được phím này.
  - Viền ô nhập ở theme sáng chỉ khoảng 1.6:1, dưới mức 3:1. Muốn sửa phải làm đậm mọi viền trong app.
  - Runner của API không dừng được request đang chạy.
  - Bảng: id âm dài hơn 18 chữ số sắp sai chỗ.
  - Git client: git treo ở credential prompt vẫn không có timeout.
  - Nên thêm "Ctrl+bấm / Shift+bấm trên thanh bên" vào bảng phím tắt F1 (`shell.rs`).
  - `database.rs` `hl_row` chưa dùng cách rút gọn mới của `tree_row`.
- **Changelog:** đợt 7 và 8 vẫn chưa có trong CHANGELOG.
