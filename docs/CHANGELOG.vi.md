# Nhật ký thay đổi

[English](CHANGELOG.md)

## Chưa phát hành: đợt 15

Các thay đổi trong đợt 15 của bản native: thêm những tính năng hằng ngày còn thiếu, và các thay đổi có ghi hoặc xoá dữ liệu của bạn được người khác đọc lại. Số phiên bản chưa được nâng.

**Sau khi cập nhật:** các bản sao lưu tạo trước đợt này có thể chứa văn bản chưa lưu trong Code (ví dụ file `.env`) và bản nháp lời nhắn commit. Hãy xoá những bản không cần nữa.

### Bản native: khung ứng dụng và sao lưu
- **Mới:** thẻ chào lần đầu mở hỏi ngôn ngữ, giao diện và gõ tiếng Việt; chỉ sau khi bạn trả lời mới đụng tới bàn phím. Mỗi ngày một lần báo việc đến hạn hôm nay, gồm việc cần làm và ngày trong lịch (tắt được trong cài đặt). Thông báo mở đúng công cụ đã gửi nó.
- **Mới (sao lưu):** chọn được thư mục khác ngoài OneDrive. Khôi phục nói trước những gì sẽ mất khi đóng app; cả khôi phục lẫn hoàn tác khôi phục đều giữ khoá, vị trí cửa sổ và văn bản chưa lưu của máy này. **Sửa:** văn bản chưa lưu không còn bị đưa vào bản sao lưu.
- **Sửa:** khi chia đôi, file thả vào chỉ tới khung dưới con trỏ. Script và lượt chạy bộ sưu tập chạy tiếp khi khoá hoặc thu nhỏ. Đóng app hỏi cả JSON, ảnh và ô Database chưa lưu.

### Bản native: Code, Git và Terminal
- **Code, mới:** menu chuột phải trong editor, F3 / Shift+F3, F12 tới định nghĩa, `file:dòng` trong Ctrl+P, stage và bỏ stage từng file, **Lịch sử file** và **Blame** của một file, mở trong Git.
- **Git, mới:** đưa một file về bản ở một commit (luôn hỏi trước), chỉ stash các file đã chọn, các vị trí trước đây của HEAD (reflog), đồ thị chỉ của nhánh hiện tại.
- **Git, sửa (mất dữ liệu):** huỷ thay đổi không còn làm rỗng file thêm bằng `git add -N`. Khi có nhiều dòng `=======`, trình gộp tìm đúng dòng hoặc hỏi bạn. Khi rebase, "của ta" và "của họ" được gọi đúng tên.
- **Terminal, mới:** lưu lệnh thành đoạn mẫu; thanh tác vụ nháy khi lệnh dài chạy xong. **Sửa:** đường dẫn của file kéo vào được đặt trong nháy đúng kiểu của shell nhận nó, kể cả qua ssh.

### Bản native: Database, Elasticsearch và API
- **Database, mới:** SSH tunnel trong form kết nối, giới hạn số dòng, tìm và thay trong editor SQL, script nhân bản, đổi tên, làm rỗng hoặc xoá bảng (chỉ mở ra, không tự chạy), truy vấn đang chạy. **Sửa:** hàng rào lệnh ghi hiểu chú thích PostgreSQL kết thúc bằng ký tự CR lẻ; phần sửa trong lúc một lượt lưu lỗi giữa chừng được giữ.
- **Elasticsearch, mới:** trên cluster production mọi lệnh ghi đều hỏi trước. Gõ được khoảng thời gian từ / đến, xuất tới 10.000 kết quả, xem các document quanh document đang mở, tìm trong kết quả của console.
- **API, mới:** auth và biến dùng chung cho bộ sưu tập hoặc thư mục, chuyển và sắp thứ tự request, chi tiết từng lượt chạy, mô tả request. **Sửa:** phần gõ trong lúc đang lưu được giữ, Relay không trả lời thì dừng sau 60 giây, bí mật trong thân XML không vào lịch sử, nhập cURL hiểu `-T`.

### Bản native: Linux và OneDrive
- **Linux, mới:** reload, enable và disable dịch vụ; đọc Docker bằng sudo; lệnh mẫu ban đầu; lấy server từ `~/.ssh/config`. **Sửa:** kết thúc tiến trình có kiểm tra ngay trên server rằng PID vẫn là tiến trình đó; nhận ra lệnh nguy hiểm nằm trong `bash -c '…'`.
- **OneDrive, sửa (mất dữ liệu):** không còn dán được thư mục đè lên chính thư mục chứa nó, và **Thay thế** chỉ áp dụng cho các file đã nêu trong câu hỏi.

### Bản native: Tiện ích
- **JSON:** Ctrl+S ghi vào file đã mở, giữ bảng mã và kiểu xuống dòng, và hỏi khi chương trình khác đã sửa file. **Markdown, sửa (bảo mật):** "Sao chép HTML" không mang theo script.
- **Định dạng, sửa:** tham số trong SQL, template trong HTML, Less và YAML giữ nguyên nghĩa; nửa trang HTML không bị thêm thẻ đóng.
- **Bảng, mới:** sắp theo nhiều cột. **Sửa:** trong Bảng và Code, "Ghi đè" chỉ đồng ý với bản đang nằm trên đĩa lúc đó. **Xem log, mới:** mở `.gz`. **So sánh, mới:** các cặp gần đây. **Dữ liệu giả, mới:** SQL Server.
- **Ảnh, mới:** che hoặc làm mờ ô vuông một vùng. **Màu, mới:** các màu vừa chọn. **Biến môi trường, mới:** thêm, sửa hoặc xoá một biến người dùng, có xem lại và file dự phòng.
- **Việc cần làm, mới:** việc lặp lại và tìm việc. **Máy tính:** giải thích dấu phẩy thập phân và sửa giúp khi bấm. **Thời gian:** đọc cả cột ngày dán vào. **Hẹn giờ:** Space tạm dừng đếm ngược.
- **Regex và Ký tự, mới:** mở hoặc thả file văn bản. **Mã hoá:** dán văn bản rất lớn không còn làm đứng trang. **Mạng, mới:** sao chép lệnh ping.

## Chưa phát hành: đợt 14

Các thay đổi trong đợt 14 của bản native: mọi trang được làm nốt, rồi được người khác đọc lại và sửa những gì tìm thấy. Số phiên bản chưa được nâng.

**Sau khi cập nhật:** các bản sao lưu tạo trước đợt này có thể chứa lệnh đã chạy trên server Linux và mật khẩu trong địa chỉ JDBC. Hãy xoá chúng và đổi mật khẩu nào từng nằm trong đó. Server Linux nào từng đổi từ khoá sang mật khẩu mà để trống ô mật khẩu thì cần nhập lại mật khẩu.

### Bản native: khung ứng dụng, khoá và sao lưu
- **Mới:** đóng DevSuite sẽ hỏi một lần, liệt kê việc đang chạy (terminal, git, SQL, SSH, API, sao chép OneDrive) và phần chưa lưu trong So sánh và Bảng. Không bao giờ cản Windows tắt máy.
- **Sửa:** hẹn giờ kêu sau khi mở lại app, khi thu nhỏ và khi khoá (màn hình khoá không hiện tên). Công việc chạy tiếp khi cửa sổ thu nhỏ hoặc đang mở công cụ khác. Cửa sổ không còn bị đặt ở chỗ không có màn hình.
- **Sửa (sao lưu):** khôi phục giữ cài đặt khoá của máy này. Lịch sử lệnh chạy trên server và mật khẩu trong địa chỉ JDBC không được sao lưu nữa.

### Bản native: Code, Git và Terminal
- **Code, sửa:** **Thay tất cả** trong thư mục để nguyên tệp vừa bị chương trình khác sửa sau lúc tìm, và báo cho bạn biết (cả bản WebView). Thư mục không đọc được không còn hiện là "Thư mục trống". Lỗi tệp thường gặp của Windows hiện bằng tiếng Việt.
- **Code, mới:** **Commit** lấy đúng các file đã stage nếu có. **Sửa:** mỗi dòng giữ kiểu xuống dòng của nó; thay trong nhiều file luôn tìm lại trước; bỏ thay đổi, đổi tên và xoá phải đợi file lưu xong.
- **Git, sửa:** tiếp tục sau xung đột giữ các dòng bắt đầu bằng `#`; Huỷ thắng khi đang giữ Enter; "của ta", "của họ" và Bỏ qua đều hỏi trước; một nhánh hỏng không còn làm trống lịch sử. Trình gộp hỏi lại khi còn sót dòng `=======`.
- **Terminal, mới:** `Foo.cs(12,5)` và `"x.py", line 12` mở đúng dòng, link bị ngắt hàng mở đủ. **Sửa (bảo mật):** ký tự xuống dòng lạ trong văn bản dán hoặc tên file kéo vào không còn tự chạy lệnh.

### Bản native: Database, Elasticsearch và API
- **Database, sửa:** hàng rào production thấy cả lệnh bị chú thích lồng nhau che và `DROP/**/TABLE`, không chắc thì hỏi. Lần chạy để giao dịch chưa kết thúc bị từ chối. Đóng tab khi đang lưu, nhập hoặc xuất sẽ hỏi. Bộ định dạng giữ nguyên mọi toán tử.
- **Elasticsearch, sửa:** lịch sử và tìm kiếm đã lưu mà chưa đọc được thì không bị ghi đè; bí mật được cắt khỏi yêu cầu đã lưu ở nhiều dạng hơn; theo dõi trực tiếp chạy tiếp sau một lượt lỗi.
- **API, sửa:** lưu thất bại thì bộ sưu tập giữ như cũ và phần sửa vẫn ở trong tab. Bí mật đang che ("••••") không bao giờ được gửi đi. Nhập cURL hiểu tuỳ chọn viết dính và thân `@file`, đoạn mã mẫu có đủ file và biểu mẫu.

### Bản native: Linux và OneDrive
- **Linux, sửa:** nhận ra lệnh nguy hiểm đứng sau sudo, ssh, docker/kubectl exec, dòng nối và tuỳ chọn có ngoặc kép. Kết quả luôn ghi tên server. Mật khẩu của khoá không còn bị gửi như mật khẩu đăng nhập. Lệnh có việc chạy nền báo đúng kết quả.
- **OneDrive, mới:** kéo file từ Explorer vào để sao chép; Ctrl+C chép chính các file. **Sửa:** dán hay đổi tên không bao giờ thay một file mà chưa hỏi; giữ trên máy và giải phóng dung lượng không còn làm đứng cửa sổ.

### Bản native: Tiện ích và gõ tiếng Việt
- **So sánh, mới:** so sánh được hai thư mục. **Sửa:** file giữ bảng mã và kiểu xuống dòng, phần chưa lưu nằm trong các bước hoàn tác, bản vá dùng được với `git apply`.
- **Bảng, mới:** nhân đôi dòng, sao chép kèm tiêu đề. **Sửa:** tắt tiêu đề trả lại dòng đầu, dán không tràn sang cột bên, số dài và ngày sắp đúng, mã có số 0 đầu vẫn là chữ trong SQL.
- **Xem log, sửa:** nhận ra log đã bị thay, dòng trống hiện lại khi ổ mạng nối lại, xuất log không bao giờ ghi đè file nguồn.
- **Markdown:** bản xuất kèm ảnh và sơ đồ, không chạy script; lưu sẽ hỏi khi chương trình khác đã sửa file. **Mermaid, mới:** nhiều sơ đồ trong một file.
- **Ghi chú và đoạn mẫu, mới:** menu hạn, Tab trong danh sách. **Sửa:** Enter không còn xoá khi đang chọn Huỷ.
- **Sửa ở trang khác:** kết thúc tiến trình có kiểm tra đúng tiến trình đó; chữ đang gõ trong Lịch và Keep không mất khi rời trang; khoảng thời gian, byte hex, hồ sơ màu, phần trăm trong máy tính và tham số SQL cho kết quả đúng.
- **Gõ tiếng Việt, sửa:** Alt+Z đi tới ứng dụng đã loại trừ, từ gõ tắt có `#`, `;`, gạch chéo ngược hoặc khoảng trắng ở hai đầu không mất khi xuất và nhập.

## Chưa phát hành: đợt 13

Các thay đổi trong đợt 13 của bản native: mọi công cụ và trang Tiện ích được rà lại về lỗi, mất dữ liệu, cửa sổ hẹp và các tính năng hằng ngày còn thiếu. Số phiên bản chưa được nâng.

### Bản native: khung ứng dụng
- **Mới:** cài đặt chia thành các tab, command palette có mục riêng cho từng tab. Ctrl+\ mở lại cặp chia đôi gần nhất (trừ khi đang ở Code), mức thu phóng Ctrl+= / Ctrl+- được giữ làm cỡ chữ. Palette ưu tiên từ trọn vẹn hơn các chữ cái rời, nên `cron`, `uuid` hay `git` ra đúng trang trước tiên.
- **Sửa:** bảng chọn màu nền và màu nhấn không còn tự đóng cùng với cài đặt. Khung cài đặt không còn bị cắt ở 400 px. Arke tạm ẩn khi palette, cài đặt hoặc hộp thoại nằm trên nó. Khi chia đôi, bấm vào hộp thoại đang nằm trên khung kia không còn làm công cụ của nó mất bàn phím.
- **Giao diện:** dấu chọn, nút tròn, đường viền và vòng focus rõ hơn; chế độ tương phản có tác dụng cả trong Database và API; nút chính phản hồi khi rê chuột và khi có focus; thông báo dài hiện lâu hơn. Trong tiếng Anh, số đếm một hiện là "1 file", không phải "1 files".

### Bản native: khoá và sao lưu
- **Mới:** hộp thoại khôi phục liệt kê chỗ khác nhau của từng phần, bỏ bớt được từng phần. Lần khôi phục gần nhất hoàn tác được trong 7 ngày. Bản sao lưu có thêm ngày đã lưu trong Lịch, đơn vị, hẹn giờ, môi trường của Database và tìm kiếm của Elasticsearch.
- **Sửa:** một phần bị hỏng không còn chặn việc khôi phục các phần còn lại; bản sao lưu hỏng được liệt kê thay vì biến mất và không được tính là bản của hôm nay; bản sao lưu rỗng bị từ chối, ổ đĩa đầy được báo rõ.

### Bản native: Tiện ích
- **Thay đổi:** danh sách hiện mỗi trang một dòng, mô tả nằm trong tooltip, nên gần như mọi trang đều vừa. Ô tìm hiểu cả từ liên quan như `password` hay `compare`, bằng tiếng Anh và tiếng Việt.

### Bản native: Database và Elasticsearch
- **Database, mới:** F4 hoặc menu của ô mở dòng mà khoá ngoại trỏ tới; dán được các ô chép từ bảng tính; đặt NULL hoặc chuỗi rỗng cho mọi ô đang chọn; Tab / Shift+Tab sửa ô kế tiếp / trước; SQL có màu trong trình soạn thảo, DDL và phần xem trước SQL.
- **Database, sửa (mất dữ liệu):** ô được mở ra mà không sửa thì giữ nguyên (trước đây NULL thành chuỗi rỗng, `12.50` thành `12.5`). Ctrl+S khi đang gõ lưu cả ô đó, ô bị cuộn khỏi tầm nhìn vẫn giữ chữ.
- **Database, sửa:** Cấu trúc hiện đủ cột khi cửa sổ hẹp; bảng đang mở được đánh dấu trong cây.
- **Elasticsearch, mới:** kéo hoặc bấm biểu đồ để phóng to khoảng thời gian; cột giờ địa phương; ô lọc trong phần chọn index và trong Quản lý; phần chọn index có data stream; tạo alias; **Ngừng chờ** một request chậm.
- **Elasticsearch, sửa:** document, template, index hoặc alias bị cluster từ chối được mở lại cùng nội dung đã gõ và lý do. Câu trả lời có shard lỗi hoặc document lỗi không còn được báo là thành công. Lỗi khi tải hiện nút thử lại thay vì tải mãi. Đóng hộp thoại đang sửa sẽ hỏi trước, force merge và rollover cũng vậy.

### Bản native: API
- **Mới:** các tab đang mở trở lại sau khi khởi động lại; biến lấy từ response được lưu; sửa hàng loạt dùng được cho môi trường.
- **Sửa:** biến lồng nhau luôn được thay đúng, `:id` không còn làm đổi `:idx`. Lệnh cURL chép từ trình duyệt được đọc đúng. Sửa hàng loạt giữ mô tả, dấu bí mật và file. Request gửi lại từ lịch sử lấy phần bí mật đã che từ request đã lưu, nếu không có thì dừng gửi và nói lý do. Khi dịch vụ Relay thiếu hoặc đã dừng, ứng dụng giải thích và chỉ cách xử lý.
- **Khung hẹp:** dưới 680 px, khung hiện danh sách hoặc nội dung, có nút chuyển trên header.
- **Thay đổi:** ứng dụng không còn kèm sẵn collection API nào.

### Bản native: Code và Git
- **Code, mới:** màu và chữ cái trạng thái git trong Explorer, dùng được phím mũi tên, Enter, F2 và Del; Ctrl+C / Ctrl+X khi không chọn gì lấy cả dòng; Ctrl+Shift+F tìm phần đang chọn.
- **Code, sửa:** khung dưới 520 px mở thanh bên đè lên trình soạn thảo (Ctrl+B) thay vì ép hẹp nó. Diff có số dòng trong phần xem git, vừa khung hẹp và không còn mất dòng bị xoá bắt đầu bằng `-- `. Thanh tìm không còn che các dòng đầu, chuyển tab giữ vị trí cuộn, mở nhanh không còn kẹt ở bước lập chỉ mục.
- **Git, mới:** ảnh được hiện trước và sau thay đổi; ô lọc nhánh, remote và tag ở thanh bên.
- **Git, sửa:** **Bỏ stage tất cả** giữ lượt merge đang dở, **Stage tất cả** hỏi trước khi có file xung đột. File tên `[x].t` không còn bị hiểu là mẫu khớp cả `x.t`. Đổi tên file hiện đúng là đổi tên. Các dòng đã chọn và lượt amend đang dở vẫn còn sau khi làm mới. Ô commit luôn trong tầm nhìn khi khung thấp.
- **Trình gộp:** từ bị thay đổi được đánh dấu trong dòng đã sửa, tải lại được file khi nó đã đổi trên đĩa. **Sửa (mất dữ liệu):** dấu mốc bản gốc thứ hai không còn làm rơi nội dung của bản gốc.
- **So sánh văn bản, mới:** thanh công cụ gọn hơn, Ctrl+F tìm cả trong dòng đang gập, Ctrl+Z / Ctrl+Y qua mọi thay đổi đã chép. **Sửa:** hai file chỉ khác kiểu xuống dòng không còn bị báo là giống hệt; khi lưu sẽ hỏi nếu file đã đổi trên đĩa, và giữ kiểu xuống dòng của file.

### Bản native: Terminal và Linux
- **Terminal, mới:** thanh cuộn có dấu cho lệnh lỗi và chỗ khớp; kéo được vạch chia đôi, Alt+mũi tên để chuyển khung; Shift+bấm nới vùng chọn; tab hiện lệnh đang chạy hoặc thư mục.
- **Terminal, sửa:** Alt+chữ cái từng bị gửi hai lần; Enter hoặc Esc dùng để đóng hộp thoại không còn lọt vào shell; Alt+C / Alt+R trong ô tìm không còn gõ chữ vào ô; cuộn chậm bằng bánh xe hoặc touchpad không còn bị bỏ qua.
- **Linux, mới:** cảnh báo ở trang tổng quan mở trang giải thích nó; mở shell trong container; đọc lại log bằng sudo; Terminal, Sửa và Xoá trong menu của server.
- **Linux, sửa:** đăng nhập thất bại không còn tự thử lại, vì có thể khiến máy bị fail2ban chặn. Form server hỏi trước khi bỏ thay đổi chưa lưu. Lệnh được chạy tối đa 10 phút, **Dừng chờ** để thôi đợi sớm hơn.

### Bản native: OneDrive, Mermaid, Lịch
- **OneDrive, sửa:** tên dài được cắt gọn trong hộp thoại, đổi tên vẫn giữ bộ lọc, F5 chờ hộp thoại đang mở đóng lại.
- **Mermaid, mới:** ngoặc, dấu nháy hoặc khối chưa đóng được báo lỗi kèm dòng và cột, bấm một lần để sửa. Sơ đồ tuần tự vẽ được message `-)` và `-x`; sơ đồ git nối đúng merge có tag và cherry-pick; Gantt đọc `dateFormat`, `excludes` và `axisFormat`.
- **Mermaid, sửa:** sơ đồ mới từ AI hỏi trước khi thay phần chưa lưu và không còn gắn với file đang mở. Khung dưới 560 px đặt trình soạn thảo phía trên sơ đồ.
- **Lịch, mới:** bấm vào một ngày để xem thông tin lịch âm, kèm ngày hoàng đạo hay hắc đạo; bấm lần nữa để mở trong Google Calendar. Ngày âm lịch đã lưu sửa được. Khung lịch âm chia hai cột khi đủ chỗ.
- **Lịch, sửa:** phần đổi ngày từng lệch một năm với tháng 1/1900 và cuối năm âm lịch 2100; không còn báo "đã lưu" khi lưu thất bại.

### Bản native: Gõ Việt
- **Mới:** danh sách từ luôn giữ nguyên như đã gõ, thêm các từ lập trình thường gặp bằng một lần bấm; `sđt`, `QĐ`, `HĐND`, `HĐLĐ` gõ được chữ đ (`HDD`, `TDD` giữ nguyên); Backspace sau dấu cách cho gõ tiếp từ trước đó.
- **Sửa:** các từ tiếng Anh như lists, tests, deeper, reference giữ nguyên, `tesst`, `sofft` cho ra test, soft. Dấu gõ muộn vẫn cho đúng từ (`dduwocwj`, `vietej`).

### Bản native: các trang Tiện ích
- **JSON:** chọn mảng làm các dòng CSV; gợi ý khi gõ truy vấn (Tab); hoàn tác tới 20 bước; mở được file UTF-16. Sửa: So sánh và Schema không còn tràn qua mép phải.
- **Bảng CSV:** tới dòng (Ctrl+G), chọn cột hoặc dòng (Ctrl+Space / Shift+Space), các menu Chèn, Xoá và Dọn dữ liệu có nhãn. **Sửa (mất dữ liệu):** khi lưu sẽ hỏi nếu chương trình khác đã đổi file. Đọc lại văn bản với dấu phân cách khác vẫn giữ file và bảng mã của nó.
- **Định dạng mã:** thanh công cụ hai hàng và khung kết quả lớn hơn. Thủ tục SQL, `CASE`, `DELIMITER` và dữ liệu `COPY` được trình bày mà không mất gì. Sửa: kết quả HTML, XML và CSS giữ đúng ý nghĩa; YAML sang JSON đọc được anchor, alias và gộp `<<`.
- **Dữ liệu mẫu:** đoán cột từ CREATE TABLE, JSON hoặc dòng tiêu đề CSV; các cột sai được liệt kê, bấm để tới từng cột.
- **Xem file log:** chọn được chữ trong một dòng; mức log lấy từ mã HTTP của dòng nginx / Apache; đọc thời gian Unix trong dòng JSON. Sửa: không cho xuất khi file còn đang đọc hoặc lọc, vì file mới từng bị thiếu dòng; F3 bắt đầu từ các dòng đang hiện.
- **Regex:** các mẫu thường dùng ngay ở màn hình đầu; dừng được lượt tìm lâu; khi không khớp, trang cho biết cờ nào sẽ giúp; hoàn tác được việc nạp mẫu. Sửa: `$` khớp trước dấu xuống dòng kiểu Windows, `\n`, `\t` dùng được trong chuỗi thay thế.
- **Thời gian:** khoảng thời gian có phần thập phân (`1.5h`, `PT1.5S`), cả dòng crontab, thời gian trong dấu nháy; ngày làm việc có thể tính cả ngày cuối; cập nhật ngày lễ 2026 và 2027, Vancouver giữ giờ mùa hè từ tháng 3/2026.
- **Hẹn giờ và Tra cứu nhanh:** vòng trung bình, nhanh nhất và chậm nhất; Shift+Enter điền các chỗ `<trống>` của một mục tra cứu trước khi chép; thêm 35 mục và sửa các mục sai. Sửa: đổi thời lượng Pomodoro không còn làm kết thúc lượt đang chạy; lưu thất bại được báo và thử lại.
- **Màu sắc, Ảnh, Mã QR:** kéo cạnh để đổi và dời vùng cắt; **Lưu rồi mở** trước khi thay ảnh còn chỉnh sửa chưa lưu; đổi tên và sửa được bảng màu; xem lần lượt các mã của một loạt; mở liên kết đã quét.
- **Mã hoá & Hash:** xem byte đã giải mã dạng chữ hoặc hex; đối chiếu chữ ký webhook và cả file SHA256SUMS; khoá HMAC có thể là Base64; đọc được văn bản UTF-16. Sửa: dữ liệu gzip nhiều phần được đọc đủ.
- **Xử lý văn bản và Ký tự Unicode:** mỗi công cụ văn bản có mẫu riêng; liệt kê mỗi kết quả khớp một lần; ký tự dùng gần đây. Sửa: câu không còn bị ngắt ở dấu chấm trong `example.com` hay `3.5`; hoàn tác ở trang Unicode giữ văn bản hiện tại.
- **Máy tính lập trình và Đổi đơn vị:** `200 + 10%` là 220, `round(x, n)`, `log(1000, 10)`; thêm đơn vị như EB, carat, chỉ và lượng. Sửa: hệ số inHg từng sai; phím mũi tên xuống không còn xoá dòng đang gõ.
- **Markdown:** nút trên thanh công cụ có tên; các menu Chèn, Xuất và Công cụ; ảnh chụp màn hình dán vào được lưu trong `images/` cạnh tài liệu; callout kiểu Obsidian và `==tô sáng==`. **Sửa (mất dữ liệu):** Mới và Mở không còn làm mất chữ gõ khi câu hỏi lưu đang mở. **Sửa (bảo mật):** đường dẫn ảnh không còn trỏ được tới thư mục chia sẻ qua mạng.
- **Ghi chú và Đoạn mã:** bảng trong phần xem ghi chú; Ctrl+Enter chép đoạn mã đã điền. **Sửa (mất dữ liệu):** thay đổi được lưu ít nhất mỗi 3 giây khi đang gõ, lưu thất bại được thử lại; ghi chú bị xoá hết chữ vào thùng rác kèm nội dung cũ; file ghi chú không đọc được hiện trang lỗi thay vì danh sách trống; tên việc, hạn và thẻ đang gõ được giữ khi chuyển mục.
- **Biến môi trường, Giám sát hệ thống, Mạng:** menu chuột phải trên biến; chép "Máy này" dạng chữ; F5 làm mới mọi tab của Giám sát hệ thống. Sửa: đóng bản nháp PATH đã sửa phải bấm hai lần; phần kiểm tra cổng nói rõ rằng chờ ngắn có thể khiến cổng đóng hiện là hết thời gian chờ.

### Đã kiểm tra những gì
Ứng dụng đã được build với tất cả các thay đổi này, và logic mới có unit test. Chưa phải mọi thay đổi giao diện trong mục này đều đã được xem trên ứng dụng đang chạy.

## Chưa phát hành: đợt 12

Các thay đổi trong đợt 12 của bản native, phần lớn về bố cục và độ dễ đọc khi cửa sổ rộng và hẹp. Số phiên bản chưa được nâng.

### Bản native: khung ứng dụng
- **Mới:** command palette tìm được các trang Tiện ích. Cài đặt mở cạnh thanh bên và bằng Ctrl+,. Ô tìm có nút xoá chữ.
- **Sửa:** thanh bên thấp cuộn theo từng công cụ trọn vẹn, có mũi tên và số công cụ đang ẩn; hai khung chia đôi giữ 320 px khi cửa sổ đủ chỗ. Không còn dải màu nền dưới header, nút bị tắt đọc được, chữ monospace ngang hàng với chữ bên cạnh, và ký hiệu mà font monospace thiếu vẫn hiện. Bảng phím tắt dùng hết chiều cao cửa sổ, trình sửa giao diện vừa cửa sổ nhỏ.
- **Thông báo, khoá và sao lưu:** thông báo dài được cắt còn 6 dòng kèm "hiện hết", chép thông báo không còn tạo thêm thông báo mới. Ở màn hình khoá, Enter trên nút khác không còn gọi Windows Hello. Danh sách sao lưu giữ chiều cao trong Cài đặt.

### Bản native: Tiện ích
- **Sửa:** nút danh sách dùng được khi cửa sổ hẹp; danh sách cuộn tới trang đang mở; các thẻ cách đều nhau.

### Bản native: Database và Elasticsearch
- **Database, mới:** danh sách database cạnh ô Database, chép DDL hoặc mở trong truy vấn, nút chọn file SQLite, nút **+** trên thanh tab.
- **Database, sửa:** chỉ sửa được dòng khi trang hiện đủ các cột khoá chính. Form kết nối không bị thay khi còn nội dung đang gõ. Thanh công cụ xuống dòng thay vì kéo rộng trang, trang chào vừa 900x600.
- **Elasticsearch, mới:** kết quả console và JSON có màu; các giá trị thường gặp của một trường, kèm nút lọc lấy hoặc loại.
- **Elasticsearch, sửa (mất dữ liệu):** sửa hoặc xoá document dùng đúng index đã tìm thấy nó, không dùng ô index đã sửa sau đó. **Sửa:** mọi cột và thao tác vừa cửa sổ, index đang đóng hiện "—" thay vì 0, F5 giữ trường thời gian và cách sắp xếp.

### Bản native: API
- **Mới:** Ctrl+Shift+T mở lại các tab vừa đóng cùng phần đang sửa.
- **Sửa:** rê chuột lên dòng của bảng khoá / giá trị không còn làm ứng dụng dừng đột ngột. Ngắt dòng chạy đúng trong Pretty và Raw. Lưu được request đã bị xoá ở nơi khác. Mọi khung request và response vừa cửa sổ hẹp.

### Bản native: Code và Git
- **Code, mới:** thả file và thư mục vào cửa sổ để mở.
- **Code, sửa (mất dữ liệu):** lưu, tự lưu và commit dừng lại khi chương trình khác đã đổi file, và hỏi ghi đè hay dùng file trên đĩa; bản nháp chưa lưu được giữ khi không đọc được file. **Sửa:** hàng tìm kiếm không còn kéo thanh bên rộng ra che trình soạn thảo, số dòng ngang hàng với mã, thanh tìm và trang bắt đầu vừa khung hẹp.
- **Git, mới:** tô phần thay đổi trong dòng đã sửa; nút chọn thư mục khi mở và clone; nút stage / unstage trên từng dòng file.
- **Git, sửa:** ô commit luôn trong tầm nhìn; các khung không còn đè nhau; blame hiện đủ dòng.
- **Trình gộp và So sánh văn bản, sửa:** khối hai bên giữ thụt đầu dòng đầu tiên, đoạn không đổi mở bằng một lần bấm, So sánh văn bản không còn tràn khỏi cửa sổ.

### Bản native: Terminal và Linux
- **Terminal, mới:** nút đóng trên thông báo shell đã kết thúc, và tuỳ chọn đóng tab khi shell thoát bình thường.
- **Terminal, sửa:** shell đã kết thúc nay được nhận ra trên Windows, nên mã thoát, Enter để chạy lại và đồng hồ của lệnh hoạt động. Ký tự kẻ khung, khối và Powerline lấp đầy ô, không còn khe hở; chữ Trung, Nhật, Hàn và chữ đậm hiện được; chữ giữ độ tương phản tối thiểu 3:1 với nền ô.
- **Linux, mới:** nút ngắt dòng cho log và output của lệnh; nút chọn file khoá.
- **Linux, sửa:** trạng thái dịch vụ không còn làm mất output của lệnh đang chạy. Thẻ và chip tổng quan vừa khung, dịch vụ và Docker dùng nút biểu tượng, tên ổ đĩa thẳng hàng.

### Bản native: OneDrive, Mermaid, Lịch
- **OneDrive, sửa:** ô lọc và các nút trên thanh công cụ xuống dòng trọn vẹn khi khung hẹp.
- **Mermaid, mới:** chuột phải vào sơ đồ để xoay flowchart ngang hoặc dọc.
- **Mermaid, sửa:** đường nối chạm hình ngay ngắn và mang nhãn của nó; ký hiệu chân chim của ER hướng đúng vào hộp; khoảng cách và màu của các loại sơ đồ khác được chỉnh lại.
- **Lịch, mới:** bấm tiêu đề tháng để tới tháng bất kỳ; nút ngày có dấu chấm khi ngày âm lịch đã lưu sẽ tới trong 3 ngày.
- **Lịch, sửa:** phần dưới lưới âm lịch dùng hết chiều cao cửa sổ, ngày đã lưu mở ở năm tới gần nhất.

### Bản native: Gõ Việt
- **Mới:** gõ được `đc`, `đt`, `đk`, `ĐHQG` và các tên như Đắk Lắk, Krông có đủ dấu; từ tắt chứa được nhiều dòng.
- **Sửa:** chip trạng thái không còn vỡ thành từng chữ, danh sách từ tắt giữ chiều cao, Hoàn tác của phần chuyển mã không còn làm mất phần đã sửa, cài đặt không đọc được sẽ được chép riêng trước lần lưu đầu tiên.

### Bản native: các trang Tiện ích
- **JSON:** thả file JSON hoặc CSV vào trang để mở. Sửa: nút thanh công cụ không còn xếp thành cột, các thao tác luôn trong tầm nhìn khi khung thấp.
- **Bảng CSV:** chuyển cột sang trái hoặc phải từ menu tiêu đề, hoàn tác được. Sửa: mở hoặc đóng khi còn ô đang sửa sẽ hỏi trước; file bị khoá hoặc ngoại tuyến vẫn ở lại danh sách gần đây.
- **Định dạng mã:** tới thay đổi trước / sau (F7 / Shift+F7). Sửa: trong SQL hai dấu trừ không bao giờ dính thành chú thích; Hoàn tác sau khi đổi chỗ hoặc mở file trả lại cả chế độ; file xuống dòng kiểu Windows được lưu đúng kiểu đó.
- **Dữ liệu mẫu:** bấm tiêu đề trong bảng xem trước để tới cột đó. Sửa: mẫu lồng nhau có giới hạn độ dài, lượt chạy đã chết không bị chạy lại mãi, tiêu đề bảng xem trước đứng yên.
- **Xem file log:** thanh cuộn ngang, dấu chỗ khớp trên thanh cuộn và nút xoá bộ lọc. Sửa: mã màu bị bỏ nên nhận ra mức log trong log console; dòng cao hơn khung cuộn được tới cuối; đổi bộ lọc vẫn giữ vị trí.
- **Regex:** hoàn tác khi xoá mẫu đã lưu, vị trí khớp k / n, và thông báo khi bản chép chỉ có các kết quả đầu. Sửa: kết quả Thay thế và Tách là một tab khi cửa sổ hẹp, nơi ba khung từng vẽ đè lên nhau.
- **Thời gian:** đọc UUID v1 / v6 / v7, ULID và ObjectId thành thời gian; cron nhận thứ trong tuần theo tên; gợi ý giờ họp gần nhất khi không có giờ chung. Sửa: các dòng cuối của danh sách sinh ra không còn bị cắt.
- **Hẹn giờ và Tra cứu nhanh:** đồng hồ bấm giờ và các vòng được giữ qua lần khởi động lại, đặt lại khi đã có vòng phải bấm hai lần. Sửa: chip Pomodoro đang chạy không còn bị danh sách âm thanh che.
- **Màu sắc, Ảnh, Mã QR:** tìm chất lượng JPEG cao nhất dưới một giới hạn dung lượng. Sửa: câu hỏi ghi đè được bỏ khi mở ảnh khác; mở SVG lỗi vẫn giữ mã nguồn đã gõ; cửa sổ hẹp hiện phần nhập QR trước.
- **Mã hoá & Hash:** gợi ý Giải mã khi đầu vào đã mã hoá và trình đọc JWT khi là token. Sửa: tuỳ chọn xuống dòng cùng với nhãn của nó.
- **Xử lý văn bản và Ký tự Unicode:** mở file văn bản và lưu kết quả; ký tự không font nào vẽ được hiện mã của nó. Sửa: chip Unicode không còn xuống dòng từng chữ một.
- **Máy tính lập trình và Đổi đơn vị:** sửa: dấu phẩy không thể là dấu nhóm hàng nghìn (`0,125`) được đọc là dấu thập phân thay vì bị bỏ; dải chọn loại đơn vị không còn chạy ra sau phần nội dung.
- **Markdown:** menu mục lục khi cửa sổ hẹp; hai khung cuộn cùng nhau theo tiêu đề. Sửa: Ctrl+Z sau khi mở file không còn đưa tài liệu trước vào file đó.
- **Ghi chú và Đoạn mã:** ghi chú hiện tiến độ danh sách việc. **Sửa (mất dữ liệu):** Ctrl+Z không còn đưa chữ của mục khác vào mục đang mở.
- **Biến môi trường, Giám sát hệ thống, Mạng:** chép các biến đang hiện thành một đối tượng JSON. Sửa: thẻ và nút không còn tràn qua mép phải; Esc xoá ô tìm biến và ô tìm khởi động.

### Đã kiểm tra những gì
Mọi thay đổi đều được biên dịch thử, và logic mới có unit test. Chưa phải mọi thay đổi giao diện trong mục này đều đã được thử trên ứng dụng đang chạy; các trang Giám sát hệ thống, Mạng, Biến môi trường và OneDrive được sửa bằng cách đọc mã.

## Chưa phát hành: đợt 11 và phần còn lại của đợt 10

Các thay đổi của đợt 11, cùng các thay đổi của đợt 10 chưa có ở mục kế tiếp. Số phiên bản chưa được nâng.

### Bản native: khung ứng dụng
- **Mới:** trên thanh bên, Ctrl+bấm mở công cụ ở nửa phải của chế độ chia đôi, Shift+bấm mở nó trong cửa sổ riêng. Nút lọc của khung thông báo hiện số thông báo theo loại. Danh sách sao lưu có nút mở thư mục sao lưu trong Explorer.
- **Sửa:** Ctrl+số không còn chạy khi có AltGr (gõ `@` trong ô nhập từng chuyển công cụ). Thanh bên cuộn được khi cửa sổ thấp và tạm hiện kiểu Icon + chữ khi cửa sổ hẹp. Menu chuột phải của thông báo mở được. Khoá bị từ chối vì thiếu Windows Hello (ví dụ sau Remote Desktop) được kiểm tra lại, tối đa mỗi phút một lần, nên không cần khởi động lại; màn hình khoá cuộn được khi cửa sổ thấp. Liên kết, chữ mờ, cảnh báo và lỗi đạt độ tương phản 4.5:1 trên mọi nền; giao diện tự tạo được xếp sáng / tối theo màu chữ; file giao diện có BOM đọc được. Tên dài trong cây và tiêu đề mục được cắt bằng "…", thông báo vừa cửa sổ hẹp.
- **Sửa (bảo mật):** bản sao lưu OneDrive bỏ cả mật khẩu trong connection string (`Password=`, `Pwd=`, kể cả giá trị trong nháy hoặc `{…}`), không chỉ mật khẩu trong URL.

### Bản native: Tiện ích
- **Mới:** kết quả tìm xếp theo độ khớp, gõ liền không dấu (`mahoa`) vẫn tìm ra; Ctrl+Shift+F tới ô tìm. Ghim trang bằng ngôi sao hoặc chuột phải; trang tổng quan có chip lọc theo nhóm và các trang đã ghim.

### Bản native: Database và Elasticsearch
- **Database, mới:** menu **Tab đã đóng gần đây** và nút **Mở lại tab vừa đóng**; **Sao chép giá trị dạng IN (…)** trong menu tiêu đề cột. Với Redis và MongoDB, lệnh ghi trên kết nối production hỏi trước, và Ctrl+Enter chạy lệnh tại con trỏ.
- **Database, sửa (mất dữ liệu):** đóng tab khi còn ô đang gõ dở nay hỏi trước thay vì bỏ mất nó.
- **Database, sửa:** trong MySQL `--` cần dấu cách phía sau mới là chú thích, nên `select 1--1; drop table t` không giấu được DROP; `E'…'` chỉ thoát `\` trên PostgreSQL; BULK INSERT, SHUTDOWN, RESTORE, INSTALL được tính là lệnh ghi. Chép `IN (…)` bỏ dòng đã đánh dấu xoá. Sau khi đóng tab, màn hình chính không nhảy sang tab đang ở cửa sổ riêng. Kế hoạch thực thi và thẻ chào vừa khung hẹp.
- **Elasticsearch, mới:** đi qua document trong Discover bằng nút trước / sau hoặc ↑ / ↓; chép danh sách index dạng TSV.
- **Elasticsearch, sửa:** thao tác hàng loạt trên nhiều index được gửi theo lô vừa giới hạn dòng request, thao tác mới xếp hàng chờ thay vì làm rơi request đang chạy, và index đang đóng được bỏ qua; xoá lịch sử console phải bấm hai lần. Header, Discover, Console và Manage xuống dòng khi cửa sổ hẹp; hộp thoại vừa cửa sổ; tên file xuất bỏ mọi ký tự Windows không nhận.

### Bản native: API
- **Mới:** nhập file xuất của Insomnia 10+ (YAML v5) và Hoppscotch. Bộ lọc JSONPath nhận lát cắt và hợp (`[1:3]`, `[::-1]`, `['a','b']`, `[0,2]`). Console có nút chép từng phần.
- **Sửa:** body file của form-data và body nhị phân không còn mất đường dẫn khi xuất / nhập Postman. YAML: dấu nháy trong `don't` không còn che chú thích hay kéo danh sách tới cuối file. Tên header có dấu cách thừa được cắt gọn thay vì bị từ chối; body bị cắt ở 50 MB không còn kết thúc giữa một ký tự. Trang HTML không có `</head>` vẫn xem trước được. Lịch sử được che bí mật ngoài luồng giao diện. Thanh công cụ response xuống dòng khi cửa sổ hẹp.

### Bản native: Code và Git
- **Code, mới:** vùng **tìm trong vùng chọn** được tô nền và dịch theo khi sửa.
- **Code, sửa:** vùng tìm không còn mang sang tab khác; chọn vùng mới rồi Ctrl+F chuyển vùng tìm sang đó. **Sửa (bảo mật):** liên kết trong xem trước không bao giờ đi theo đường dẫn `\\server`, nên không gửi thông tin đăng nhập Windows; liên kết `HTTPS://` viết hoa mở được.
- **Git, mới:** **Commit & Push** (Ctrl+Shift+Enter), **Mở commit trên web** (GitHub, GitLab, Bitbucket, Azure DevOps, Gitea), **Đến commit HEAD** (Ctrl+Shift+H), bản nháp commit message được giữ theo repository qua lần khởi động lại, hỗ trợ repository SHA-256.
- **Git, sửa:** đồ thị hẹp bỏ dần cột thay vì vẽ đè; vị trí cuộn đồ thị giữ theo tab; câu hỏi đóng tab không còn nhảy sang repository khác; **Chạy lại** trong Review giữ dấu đã xem; lịch sử file / blame lỗi có nút thử lại; phím tắt không chạy khi đang mở hộp thoại; đường dẫn dài cắt từ đầu để giữ tên file.
- **Trình gộp, mới:** Alt+5 tự gộp xung đột đang chọn, F8 tới dấu xung đột kế tiếp trong kết quả, mỗi bên tô các dòng nó đã đổi.
- **Trình gộp, sửa (mất dữ liệu):** khối `<<<<<<<` không đóng được tính là chưa giải quyết, nên file không còn lưu và đánh dấu đã giải quyết khi còn dấu xung đột. Màu chữ hai bên dễ đọc trên nền sáng; bố cục hẹp xuống dòng.
- **Git (backend), sửa:** stage hunk của file không phải UTF-8 (TCVN3, VNI, Windows-1252) giữ đúng từng byte; output của git có giới hạn; `rebase -i` không còn treo chờ trình soạn thảo.

### Bản native: Terminal và Linux
- **Terminal, mới:** Ctrl+Alt+1…8 tới tab, Ctrl+Alt+9 tab cuối; Ctrl+lăn chuột đổi cỡ chữ; **Số dòng cuộn lại (tab mới)** trong menu ⌄; đồng hồ của lệnh đang chạy nhảy theo giây.
- **Terminal, sửa:** Shift+Delete gửi Delete thay vì Ctrl+X; lệnh dài kết thúc khi Terminal đang ẩn được báo ngay; tiêu đề shell kết thúc bằng `/` không còn cho tên tab trống. Cửa sổ hẹp: các nút gộp vào menu **Thao tác khác**, nút AI gộp thành một chip, hộp thoại vừa cửa sổ.
- **Linux, mới:** giới hạn log journal / Docker theo thời gian (15 phút, 1 giờ, 6 giờ, 24 giờ qua); chép bảng tiến trình dạng TSV.
- **Linux, sửa:** server cùng nhóm luôn nằm chung; server bị xoá ở nơi khác không còn bị đọc ngầm; output đã lưu mang tên đúng lệnh; bảng cao hết khung; mã màu ANSI bị bỏ khỏi log và output; chỗ khớp bộ lọc được tô; kiểm tra lệnh rủi ro bắt thêm lệnh sau `do` / `then` / `if` và ghi vào `/dev/vd*`, `xvd*`, `hd*`, `mmcblk*`. **Sửa (bảo mật, backend):** `known_hosts.json` hỏng không còn khiến mọi khoá được tin; mật khẩu sudo không bao giờ tới được lệnh đang chạy qua stdin; mật khẩu không bị lưu rỗng khi DPAPI lỗi.

### Bản native: OneDrive, Mermaid, Lịch
- **OneDrive, mới:** rê chuột lên cột ngày sửa để xem ngày giờ chính xác.
- **OneDrive, sửa (mất dữ liệu):** **Luôn giữ trên máy này** / **Giải phóng dung lượng** cho thư mục từng đổi nhầm các mục trùng tên ở chỗ khác; nay chỉ áp dụng cho thư mục đó và mọi thứ bên trong. **Sửa:** tên dài trong kết quả tìm không còn che thư mục chứa nó; thời gian không rõ để trống thay vì 01/01/1970. Cài Arke ghi nguyên khối và giữ bản cũ khi cập nhật lỗi.
- **Mermaid, sửa (mất dữ liệu):** lúc khởi động, sơ đồ mẫu không bao giờ bị tính là phần sửa, nên Ctrl+S không ghi nó đè lên file. **Sửa:** chuyển / nhân đôi dòng giữ kiểu xuống dòng CRLF; băng báo lỗi vừa khung hẹp.
- **Lịch, sửa:** ngày âm lịch đã lưu xếp theo tháng và ngày âm lịch; danh sách các năm tới được chép kèm tiêu đề.

### Bản native: Gõ Việt
- **Mới:** hoàn tác khi xoá từ tắt (20 giây); bấm **Thêm** cho từ tắt đã có với nội dung khác phải bấm lần nữa mới thay; tìm từ tắt không dấu; thẻ trạng thái loại trừ ứng dụng vừa gõ bằng một lần bấm; bố cục một cột khi trang hẹp; tên tiến trình của bộ gõ khác được hiện ra.
- **Sửa:** Backspace khi gõ chữ hoa hoặc khi đặt dấu kiểu cũ không còn làm từ đang gõ đứng lại. Unicode → VIQR → Unicode giữ `đ` giữa từ và dấu thanh thứ hai. Esc xoá ô tìm từ tắt và ô tìm ứng dụng. Cài đặt được ghi trễ 400 ms ngoài luồng giao diện, nên bảng từ tắt không còn giật khi gõ; mở trang không cài hook bàn phím khi tuỳ chọn chạy cùng DevSuite đang tắt.

### Bản native: các trang Tiện ích
- **JSON:** **Hiện trong ô soạn thảo** từ cây và kết quả truy vấn, **Làm lại**, xuất YAML trong phần sinh code, **Mở chuỗi JSON lồng**. Sửa: schema đệ quy kiểm tra được tài liệu sâu hơn 32 cấp; `minimum` / `maximum` so sánh chính xác; worker chết không bị chạy lại mỗi khung hình; Sửa JSON đổi dấu cách không ngắt, `\v`, `\f` thành dấu cách; thanh chia kéo được khi hẹp.
- **Máy tính lập trình:** dòng **Dạng ký tự**, chép cả lịch sử, ô lọc lịch sử, dòng đang gõ và `ans` được giữ qua lần khởi động lại. Sửa: chép kết quả có đơn vị lấy giá trị đầy đủ; nút trong lịch sử không còn nhấp nháy; thanh tab cuộn khi hẹp; bảng giá trị không còn bị ép thành cột hẹp.
- **Đổi đơn vị:** loại **Công suất**, nút đổi chiều trong ô đổi nhanh, Shift khi chép để kèm đơn vị. Sửa: Ctrl+Enter ghim được; kết quả tràn số báo lỗi thay vì "—"; dòng ghim vừa bố cục hẹp; ô đổi nhanh giữ đủ độ chính xác.
- **Định dạng mã:** Alt+Z ngắt dòng, mở file UTF-16. Sửa: chú thích `--` cuối dòng của SQL giữ chỗ; mảng PostgreSQL; `CREATE FUNCTION f()` không bị tách; HTML ngắt dòng không đổi chữ; CSS rút gọn bỏ khai báo rỗng; số dòng và ký tự không còn đếm lại mỗi khung hình.
- **Dữ liệu mẫu:** cột **Ghép từ cột**, ngày giờ dạng Unix (giây / mili giây). Sửa: tên cột trùng so không phân biệt hoa thường cả với chữ có dấu; mốc "đến" `HH:MM` tính trọn phút; thẻ cột hẹp không còn cắt nút.
- **Màu sắc:** hoàn tác khi xoá bảng màu, màu đã lưu hoặc xoá hết (nút **Hoàn tác** và Ctrl+Z); dòng GLSL; nhập từ văn bản đọc `Color(0x…)`, `vec3()` / `vec4()`, `hsb()`. Sửa: lưu cả thay đổi ngay trước khi rời trang hoặc đóng ứng dụng; quét văn bản dán vào không còn chậm theo bình phương; nút bị tắt có lý do.
- **Mã QR và Ảnh:** quét được ảnh SVG / SVGZ và PNG trong suốt. Sửa: phím tắt của trang Ảnh không chạy khi đang có câu hỏi ghi đè / thay ảnh.
- **Markdown:** chuột phải vào tiêu đề trong mục lục để chép liên kết. **Sửa (bảo mật):** ảnh `file://server/…` không được tải, nên không gửi thông tin đăng nhập Windows. Sửa: mục lục thoát ký tự Markdown trong tiêu đề; liên kết `HTTPS://` viết hoa mở được.
- **Bảng CSV:** **Ẩn các dòng có giá trị này**. Sửa: bộ lọc so sánh chính xác mã số dài hơn 18 chữ số; file quá lớn vẫn ở lại danh sách gần đây.
- **Xem file log:** sửa: dòng khớp cuối đang ghi dở có dòng ngữ cảnh; nhãn *N dòng mới* đếm dòng khớp; Ctrl+End trên màn hình trống bật theo dõi; giờ không kèm ngày qua nửa đêm sang ngày mới.
- **Mạng:** nút mở địa chỉ DNS trong máy tính CIDR. Sửa: `://` trong query không còn bị hiểu là scheme; ô DNS và ô cổng đọc `\` như `/`; nhãn dài trong thông báo bị cắt.
- **Thời gian và Hẹn giờ:** một con số hiện theo cả bốn đơn vị (s / ms / µs / ns), bấm để chọn. Sửa: **Bây giờ** đọc sai đơn vị thành năm 1970; menu múi giờ giữ một dòng; số lượt của đếm ngược được đặt lại khi chạy lại.
- **Xử lý văn bản và Ký tự Unicode:** sửa: so sánh lỏng và đếm từ coi NFC và NFD là một; từ NFD không mất dấu cuối; thẻ thống kê vừa thẻ hẹp; cụm zalgo lớn không còn làm đơ tab độ dài.
- **Mã hoá & Hash:** sửa: hash hex gõ sai một ký tự không còn bị đọc như Base64; số ký tự trên tiêu đề ô được cắt trước các nút.
- **So sánh văn bản:** sửa: Ctrl+Z sau khi đã hoàn tác bằng nút không còn làm lại lần chép thay đổi.
- **Ghi chú, Đoạn mã, Tra cứu nhanh:** sửa: ghi chú tên *Con*, *Nul*… xuất được; thanh hoàn tác ở lại khi con trỏ trên nó; Tra cứu nhanh không còn thử lưu lại mãi khi việc lưu bị chặn.
- **Biến môi trường và Giám sát hệ thống:** thời gian đã chạy trong hộp thoại dừng tiến trình. Sửa: sắp xếp theo cột đang ẩn trong view cổng đang nghe chuyển sang sắp theo cổng; bảng cổng và trạng thái thanh công cụ vừa khung hẹp.
- **Tô màu cú pháp và palette:** sửa: Svelte / Vue / HTML nhiều `{` chưa đóng và dòng JS dài nhiều `/[` không còn chậm; dòng `#!` đầu file Rust (cargo script) là chú thích; đường dẫn Windows trong mô tả được tô khớp; nhóm bị cắt ở 50 mục ghi rõ số (`50 / 230`).

### Đã kiểm tra những gì
Mọi thay đổi đều được biên dịch thử trên nhánh của nó, và logic mới có unit test. Chưa phải mọi thay đổi giao diện trong mục này đều đã được thử trên ứng dụng đang chạy.

## Chưa phát hành: đợt 9 và đợt 10

Các thay đổi trong đợt 9 và đợt 10 của bản native. Số phiên bản chưa được nâng.

### Bản native: command palette
- **Mới:** gõ một phép tính (`2*(3+4)`, `0xff+1`, `= sqrt(2)`) thì kết quả hiện trên cùng; Enter hoặc Ctrl+Shift+C để chép. Mục bị cắt ngắn hiện đủ tiêu đề và mô tả khi rê chuột.
- **Sửa:** tô màu cú pháp dòng dài (Swift `#`, chuỗi `-` và `url(` trong CSS, YAML `>`, thẻ nginx) không còn quét lại cả dòng ở mỗi byte, vốn mất vài giây tới vài phút với 200 KB; không còn panic khi cắt giữa ký tự nhiều byte trong ký tự thoát của `.gitignore` và chỉ thị Vue chưa đóng.

### Bản native: Terminal
- **Mới:** chương trình cần chuột (vim `mouse=a`, htop, lazygit, fzf) nhận được bấm, kéo và lăn chuột; Shift vẫn để bôi đen. Shell đã kết thúc hiện mã thoát, Enter hoặc nút để chạy lại. Ctrl+Shift+Home / End cuộn lên đầu / xuống cuối. Menu tab: **Sao chép đường dẫn thư mục**, **Mở thư mục trong Explorer**.
- **Sửa:** chạy lại tab giữ nguyên tên và màu; phím tắt của tab chờ khi đang mở hộp thoại; khi có nhiều tab, tiêu đề được cắt cho vừa thanh tab (tooltip hiện đủ).

### Bản native: Code
- **Mới:** **Quay lại / Tới vị trí sau** (Alt+← / Alt+→) theo các lần nhảy từ 10 dòng trở lên và các lần chuyển tab. **File: Hoàn nguyên file** (một bước hoàn tác; hỏi trước khi file quá lớn để hoàn tác). Sắp xếp dòng tăng / giảm dần, xoá dòng trùng lặp, CHỮ HOA / chữ thường / Viết Hoa Chữ Đầu. Ctrl+G nhận `dòng:cột`.
- **Sửa:** tải lại file bị đổi trên đĩa theo đúng kiểu xuống dòng và bảng mã, bỏ các con trỏ phụ cũ và làm mới vạch thay đổi. Nút dừng của khung terminal hỏi trước khi đóng tab đang bận. Không còn panic khi tìm mờ gặp `İ`; tên file mới được kiểm tra; Mở nhanh `@` dùng lại symbol đã lưu; thanh tìm không còn giành phím Esc của hộp thoại; xem trước Markdown / SVG được căn giữa; hộp thoại vừa cửa sổ hẹp.

### Bản native: Git
- **Mới:** tuỳ chọn diff: số dòng ngữ cảnh (3 / 10 / 30 / cả file), bỏ qua khoảng trắng cho diff chỉ đọc, **Sao chép diff** dạng patch; được ghi nhớ. Trình gộp: **Tự gộp** từng dòng các xung đột đơn giản, làm lại (**Ctrl+Y**) để hoàn tác không làm mất phần sửa tay, và dòng bắt đầu của từng xung đột.
- **Sửa:** khung diff chỉ vẽ các dòng đang thấy và cuộn ngang được với dòng dài; danh sách file chỉ vẽ phần đang thấy, nên diff lớn vẫn mượt. Bấm một vấn đề trong Review sẽ cuộn tới dòng của nó. Clone lấy tên thư mục từ đường dẫn trên máy và URL `user@host:path`, và bị tắt kèm lý do; Merge từ menu branch hoặc remote hỏi trước; Push mọi tag bị tắt khi chưa có remote.

### Bản native: Database và Elasticsearch
- **Database, mới:** **Nhân bản kết nối…**, nút **SQL** (mở trang đang xem thành câu SELECT trong tab mới), **Sao chép tên các cột** (đã đặt trong dấu trích dẫn), đóng các tab bên phải, nút thử lại khi tải dữ liệu lỗi. Lịch sử và truy vấn đã lưu mở trong tab mới thay vì đè lên câu khác trong editor (Ctrl+bấm: luôn mở tab mới). Kế hoạch thực thi: chi phí của MySQL / MariaDB, ghi chú của PostgreSQL cho ước lượng số dòng lệch xa và sắp xếp tràn ra đĩa, bước tốn nhất trong phần tóm tắt, mở hết / thu hết. Gợi ý đưa bảng lên trước sau FROM / JOIN / INTO / UPDATE, và cột của chính câu lệnh lên trước ở chỗ khác.
- **Database, sửa (mất dữ liệu):** từ chối nhập vào bảng đang có thay đổi chưa lưu hoặc đang lưu (trước đây làm mất phần sửa); không sửa được ô trong lúc trang kế đang tải (trước đây phần sửa rơi vào dòng của trang mới); `BIGINT UNSIGNED` lớn hơn i64 và số quá 15 chữ số được gửi đúng như đã gõ thay vì bị làm tròn.
- **Database, sửa:** bộ lọc LIKE thoát `%`, `_` và `!` (và `[` trên SQL Server), chuỗi của MySQL nhân đôi dấu `\`. Nút trên cây đang mở mà chưa tải gì sẽ tải thay vì hiện khung chờ mãi. Kết quả so sánh schema gắn với đúng cặp đã so sánh. Lỗi khi xoá hoặc lưu kết nối được báo. Nhập đọc được file UTF-16 và UTF-8 có BOM, ô CSV vượt quá dòng tiêu đề được thêm cột. Trong MySQL `$a$` là tên, trong PostgreSQL `$$it's$$` không bị coi là nháy chưa đóng, và câu EXPLAIN thường không bị thêm EXPLAIN lần nữa. Thanh công cụ, dòng lọc và form kết nối vừa cửa sổ hẹp.
- **Elasticsearch, mới:** Discover tự tìm lại (tìm lại trang 1 theo chu kỳ; tạm dừng ở trang sau hoặc khi đang mở document). Danh sách index: chọn mọi index đang hiện, tổng của các index đang hiện và đang chọn, chép tên các index đã chọn.
- **Elasticsearch, sửa:** tên index và alias được kiểm tra theo quy tắc của Elasticsearch (tên có `/` hoặc `?` từng gửi nhầm sang request khác); danh sách index của Discover có dấu cách được cắt gọn; index đã xoá bị bỏ khỏi vùng chọn; mảng JSON quá 500 phần tử cho biết còn ẩn bao nhiêu; thời gian epoch-ms dạng số thực hiện thành ngày.

### Bản native: API
- **Mới:** nhập file `.http` / `.rest` (VS Code REST Client, JetBrains). Biến sinh sẵn mới `$randomAlphaNumeric`, `$randomBoolean`, `$randomEmail`. Menu tab: đóng các tab bên phải, đóng các tab không có thay đổi. Menu environment: nhân bản, xoá. Runner: **Chạy lại request lỗi** và **Nghỉ** giữa hai request. Chuột phải vào giá trị trong cây JSON để thêm kiểm tra hoặc đặt biến từ giá trị đó.
- **Sửa:** `{{$guid}}` từng bị lặp và `{{$randomInt}}` luôn là bội của 100; nay đều ngẫu nhiên thật, và `{{$tên}}` không có thật hiện màu đỏ. Environment đang chọn được lưu. Trong cùng phạm vi, dòng đang bật cuối cùng của một tên được dùng, đúng như cảnh báo trùng tên. Xoá thư mục không còn để lại tab trỏ vào hư không hay đóng tab chưa lưu. Đóng tab thì request của nó dừng theo. `$..id` trong kiểm tra là đường dẫn đệ quy. Chỉ đọc cURL khi dán vào ô URL, và tuỳ chọn có giá trị không còn bị lấy làm URL. Biến GraphQL không phải JSON bị đánh dấu. Nhập OpenAPI theo `security` của từng operation. Trang lỗi HTML của proxy hiện mã trạng thái. Tên file xuất tránh tên thiết bị của Windows.

### Bản native: Linux, OneDrive, Mermaid, Lịch
- **Linux, mới:** dán `user@host:port` hoặc cả lệnh `ssh` vào ô host; server mất kết nối được tự thử lại, chờ lâu dần; chạy lại lệnh vừa chạy; tổng của các tiến trình đang hiện.
- **Linux, sửa:** server mới không còn hiện trang tổng quan của server trước; lần đọc bị rớt không còn để lại chấm hổ phách; xoá server thì lịch sử lệnh của nó cũng bị xoá.
- **OneDrive, mới:** **Đi tới đường dẫn** (Ctrl+L), **Thuộc tính…** (Alt+Enter), lọc theo trạng thái đồng bộ trong menu loại, tên thư mục mới chưa dùng (*Thư mục mới (2)*).
- **OneDrive, sửa:** đổi tên giữ đúng thư mục đã ghim, file gần đây, lịch sử, lệnh cắt và kết quả tìm; F5 trên thư mục đã mất ở nơi khác mở thư mục cha gần nhất; luồng tìm, dán và báo cáo không còn quay mãi; thanh công cụ, danh sách và hộp thoại vừa tab hẹp.
- **Mermaid, mới:** Ctrl+G tới dòng hoặc dòng:cột; thả file để mở; dòng / cột trên dòng trạng thái; hình của dòng có con trỏ được viền trong sơ đồ; dòng Lịch sử hiện số dòng +/−; file đang mở tự tải lại khi bị đổi trên đĩa mà không có gì chưa lưu.
- **Mermaid, sửa:** Lịch sử giới hạn 8 MB; các lần vẽ không còn chồng lên nhau; không xoá được phiên bản đã ghim; thu phóng không còn xoá băng báo lỗi hay lưu văn bản lỗi thành phiên bản; văn bản khôi phục lúc mở được tính là chưa lưu khi khác với file.
- **Lịch, mới:** lưu ngày âm lịch hằng năm (ngày giỗ, sinh nhật âm lịch; tối đa 100), có dấu trên lưới, hiện trong tooltip và khung ngày, đếm ngược trong **Sắp tới**, và xuất 10 năm tới ra file `.ics` cho Google Calendar. Khung ngày hiện tuần ISO và khoảng cách tới hôm nay.
- **Lịch, sửa:** lăn chuột chỉ lật tháng khi ở trên lưới; mọi thứ dưới lưới cuộn bên trong bảng thay vì tràn ra ngoài màn hình.

### Bản native: Gõ Việt
- **Mới:** `{date}`, `{time}`, `{year}`, `{weekday}` trong từ tắt; Enter và Tab trong từ tắt được gửi thành phím; bộ chuyển đổi đặt lại dấu thanh theo kiểu mới hoặc kiểu cũ.
- **Sửa:** từ tắt có chữ là phím dấu đã bung được (`sw` hiện thành *sư*); dòng không bao giờ bung được thì được đánh dấu.

### Bản native: các trang Tiện ích
- **JSON:** JSON Lines ⇄ mảng, đường dẫn tại con trỏ (bấm để chép), lát cắt JSONPath có bước nhảy; Sửa JSON sửa ký tự thoát và `1_000`. Sửa: kiểm tra `uniqueItems` chạy trong thời gian tuyến tính, và phần gõ trong lúc một thao tác đang chạy được giữ.
- **Regex:** mẫu dùng gần đây, chèn đoạn đang chọn trong văn bản thử thành chuỗi đã thoát, kiểu xuất **Liệt kê** trong chế độ Thay. Sửa: panic ở tab Giải thích sau khi rút ngắn mẫu; rời ô nhập mẫu không còn biên dịch mẫu rất lớn trên luồng giao diện.
- **So sánh văn bản:** hoàn tác cho xoá, dán và mở file; bấm dòng thay đổi để chọn, chuột phải để chép; chip **·→** hiện khoảng trắng. Sửa (mất dữ liệu): chép thay đổi sang một bên giữ nội dung cũ ở đó thành bước hoàn tác (Ctrl+Z).
- **Máy tính lập trình:** đại lượng ghép (`1h 30min`, `5 MB 300 KB`), nút chép trong lịch sử. Sửa: ngoặc lồng sâu quá 64 tầng từng làm tràn stack và đóng ứng dụng.
- **Đổi đơn vị:** đổi nhanh đại lượng ghép (`5 ft 11 in to cm`). Sửa: Esc xoá ô đổi nhanh.
- **Định dạng mã:** YAML nhiều tài liệu, tự nhận dạng khi dán, kích thước thay đổi trên tiêu đề kết quả, lý do trên nút bị tắt. Sửa: luồng không nhận được việc không còn quay mãi.
- **Mã hoá & Hash:** xuất URL `data:`, chọn kiểu xuống dòng cho hash văn bản và HMAC, mở file văn bản vào ô đầu vào, **Sao chép tất cả** các hash. Sửa: Base58 nhanh hơn khoảng 20 lần (64 KB không còn làm đơ trang), thực thể HTML quá lớn giải thành U+FFFD, phần URL và dòng hash ngắt dòng hết bề rộng.
- **Thời gian:** đọc `@1700000000`, thẻ Discord, ngày JavaScript và mili giây sau dấu phẩy; hiện ngày kiểu HTTP và timestamp Discord. Sửa: cộng năm ở thành phố có giờ mùa hè sát giờ cuối cùng biểu diễn được không còn panic.
- **Hẹn giờ:** đếm ngược và Pomodoro được giữ qua lần khởi động lại; đếm ngược tới một giờ cụ thể (`@14:30`, `lúc 14h30`); xoá đếm ngược đã chạy phải bấm hai lần. Sửa: bố cục bị tràn ra mép phải.
- **Xử lý văn bản:** trích chỗ khớp với các mẫu có sẵn; hoàn tác cho xoá, chèn mẫu, đảo, thả file và đổi danh sách. Sửa: đếm đầu vào lớn chạy ngoài luồng giao diện; khoảng cột như `1-9999` dừng ở cột cuối; Ctrl+Shift+S không còn thay đầu vào bằng kết quả trống hoặc lỗi; sắp xếp nhanh hơn.
- **Ký tự Unicode:** xoá mọi lần xuất hiện của một ký tự (hoàn tác được), sao chép mọi cách viết. Sửa: một chữ số hex đơn tự tra chính nó; danh sách byte UTF-8 và cặp surrogate UTF-16 được giải đúng.
- **Markdown:** kiểm tra liên kết, bọc chữ đang chọn khi gõ cặp ký tự, Ctrl+Enter đánh dấu việc, Enter tự đóng khối mã, Alt+Shift+↑ / ↓ nhân đôi dòng. Sửa (mất dữ liệu): giữ kiểu xuống dòng Windows, nhận ra file bị sửa trên đĩa và hỏi trước khi lưu đè. Sửa: thanh tìm, thanh công cụ và thanh trạng thái vừa khung hẹp; liên kết xem trước tới file `.md` tương đối trong tài liệu chưa lưu không còn mở file trong thư mục của ứng dụng.
- **Bảng CSV:** bảng mã cũ (Windows-1258 / 1252), Ctrl+D điền xuống, giá trị hay gặp nhất trong thống kê cột, chép cột thành danh sách SQL `IN`, rê chuột xem đủ ô bị cắt. Sửa (mất dữ liệu): tên cột đã đổi được giữ khi lưu; ô đang sửa bị ẩn được kết thúc; từ chối xoá cột duy nhất. Sửa: dán vào bảng chưa có dòng; tổng quá lớn hiện dạng số mũ.
- **Ghi chú:** nhân bản (Ctrl+D), dòng khớp trong kết quả tìm, Enter nối tiếp danh sách và Ctrl+B / Ctrl+I khi soạn. Sửa (mất dữ liệu): **Xoá vĩnh viễn** nhắm đúng mục trong thùng rác kể cả sau khi hoàn tác; lần ghi nền bị lỗi được ghi lại khi đóng.
- **Đoạn mã:** menu chuột phải, Delete có hỏi lại. Sửa (mất dữ liệu): **Bắt đầu thư viện mới** không còn ghi đè file không đọc được khi không tạo được bản sao của nó.
- **Tra cứu nhanh:** danh sách **Gần đây** các mục đã chép. Sửa (mất dữ liệu): file dữ liệu không đọc được không bao giờ bị ghi đè (băng báo với Đọc lại / Ghi đè); Ctrl+N, F2 và Sửa không còn thay mất form đang có chữ chưa lưu.
- **Xem file log:** ô loại trừ, mở thư mục, lọc từ / đến thời điểm của một dòng, xem kết quả trong toàn bộ file, lịch sử bộ lọc, khoảng thời gian của vùng chọn. Sửa: giờ không kèm ngày lấy ngày của mốc phía trước; đầu file đang bị khoá thì chờ thay vì lập chỉ mục lại với bảng mã sai; thẻ chạy nền tạm nghỉ cho tới khi được chọn; xoá mọi dấu trang phải bấm hai lần; dòng rất dài được ghi dần khi xuất.
- **Biến môi trường:** biến trỏ tới đường dẫn không tồn tại, báo cáo công cụ, nút tìm trong PATH cho từng công cụ. Sửa (mất dữ liệu): dấu nháy chưa đóng trong `.env` không còn nuốt phần còn lại của file; xuất `.env` ghi nguyên khối. Sửa: nhập `.env` UTF-16, `PWD` / `OLDPWD` không bị che, chỉ giữ 10 bản sao lưu PATH mới nhất, mỗi thẻ giữ vị trí cuộn riêng.
- **Giám sát hệ thống:** gộp tiến trình theo ứng dụng, mở cổng đang nghe trong trình duyệt, thời gian đã chạy khi rê chuột. Sửa: Delete chỉ dừng tiến trình đang hiện; thanh công cụ và danh sách top không còn bị cắt.
- **Mạng:** chia mạng VLSM, kiểm tra mạng chồng nhau trong danh sách gộp, loại trừ bằng `!`, link sạch không có tham số theo dõi, chép kết quả kiểm tra cổng dạng TSV, chép thẻ CIDR. Phím chuyển thẻ đổi từ Ctrl+1–7 sang **Alt+1–7**. Sửa: dấu `\` trước phần query được đọc như `/` giống trình duyệt, nên `https://good.com\@evil.com` hiện đúng tên máy thật; nhận địa chỉ IPv6 có zone; tên miền quốc tế được gửi tới bộ phân giải dạng `xn--`; tra DNS đã huỷ không còn để lại kết quả cũ; Esc xoá ô tìm mã HTTP.
- **Màu sắc:** độ tương phản APCA, mã màu Android / Flutter-Compose / SwiftUI, đọc được `0xAARRGGBB`. Sửa: xem trước dải màu không còn sắp xếp các điểm dừng ở mỗi điểm ảnh.
- **Dữ liệu mẫu:** cột Giới tính và Tên đăng nhập khớp với người cùng dòng, chép ô hoặc dòng. Sửa: `native-tb-fake.json` hỏng được giữ nguyên, không bị ghi đè; dãy số bước 0 không còn làm khoá chính.
- **Ảnh:** kéo để cắt và cắt theo tỉ lệ, R / Shift+R để xoay. Sửa: khi lưu, phần mở rộng đúng được thêm và không bao giờ âm thầm thay file khác; cài đặt xuất được lưu; data URI của SVGZ chứa văn bản SVG; lưu khi chỉnh màu chưa áp dụng sẽ báo rõ.
- **Mã QR:** dòng hàng loạt hai cột đặt tên file, nhập dòng hàng loạt từ `.txt` / `.csv` / `.tsv`, tên lưu theo nội dung. Sửa: nút chọn mẫu và ảnh xem trước rộng vừa cửa sổ thấp và hẹp.

### Đã kiểm tra những gì
Mọi thay đổi đều được biên dịch thử trên nhánh của nó, và logic mới có unit test. Chưa phải mọi thay đổi giao diện trong mục này đều đã được thử trên ứng dụng đang chạy.

## Chưa phát hành: đợt 6 và các bản sửa sau kiểm tra

Các thay đổi sau bản build ghi ở mục kế tiếp. Số phiên bản chưa được nâng.

### Bản native: mọi công cụ
- **File cài đặt không bao giờ bị xoá trắng.** Nếu `native.json` không đọc được hoặc hỏng, nó được chép sang `native.json.bad-<thời gian>`, không có gì ghi đè lên nó, và một băng đỏ cho chọn **Đọc lại** hoặc **Ghi đè**. Quy tắc này nay áp dụng cho cài đặt của Git, Code, OneDrive, Mermaid, Lịch, Tiện ích và từng trang của nó, dấu môi trường production và truy vấn đã lưu của Database, và kết nối Elasticsearch. File hỏng được để riêng thành `.bad-<thời gian>`; file đang bị khoá hoặc không đọc được thì lần chạy đó không ghi vào.
- **Mọi lần lưu đều nguyên khối:** ghi vào file tạm có tên riêng, đẩy xuống đĩa, rồi đổi tên. Mất điện hay đầy đĩa thì vẫn còn file cũ hoặc file mới, không bao giờ còn nửa file. Nếu phần mềm diệt virus hoặc OneDrive đang giữ file, việc đổi tên được thử lại một lúc.
- **Sao lưu:** biến có vẻ là bí mật trong profile Terminal không được đưa vào bản sao lưu OneDrive (khi khôi phục sẽ lấy từ máy này); file lớn hơn 64 MB được bỏ qua để bản sao lưu luôn khôi phục được; khởi động lại sau khi khôi phục chờ ứng dụng đóng hẳn.
- **Ít tốn CPU khi rảnh:** vòng quay chờ, khung chờ, thông báo và màn hình khoá không còn vẽ lại cửa sổ liên tục, và phần lớn việc tự làm mới tạm dừng khi cửa sổ thu nhỏ.
- **Màu trạng thái dễ đọc:** chữ xanh, hổ phách và đỏ giữ độ tương phản 4.5:1 trong mọi giao diện. Nút cao 30 px, và các xác nhận xoá dùng chung một kiểu nút đỏ.
- **Lệnh gọi backend không còn treo:** lỗi bất ngờ trong lệnh chạy nền thành thông báo lỗi thay vì "đang tải" mãi, lệnh gọi có giới hạn thời gian, và thông báo lỗi che mật khẩu và token.
- Chính tả trên giao diện thống nhất: *Xoá*, *Huỷ*, *Sao chép*, *Làm mới*.

### Bản native: command palette, bảng phím tắt và thông báo
- **Palette:** gõ `>` ở đầu để chỉ tìm lệnh và cài đặt. Ctrl+Shift+C chép đường dẫn (hoặc tên) của mục đang chọn. Bỏ một mục gần đây bằng Delete hoặc dấu ×. Rê chuột lên dòng cuối để xem mọi phím của palette.
- **Bảng F1:** thêm nhóm cho palette, Linux và Elasticsearch, thêm phím cho API và Lịch. Esc xoá ô lọc trước rồi mới đóng.
- **Thông báo:** lọc theo loại (tất cả, lỗi, thành công, thông tin) và theo chữ, sao chép tất cả, sao chép từng cái. **Xoá hết** phải bấm hai lần. Thông báo của ngày trước hiện cả ngày.

### Bản native: Terminal
- **Mới:** đóng tab đang chạy lệnh, hoặc phiên SSH hay AI đang mở, sẽ hỏi trước. **Mở lại tab vừa đóng** (menu tab, hoặc nút trên trang trống). Menu tab: nhân bản, chuyển sang trái / phải, đóng các tab khác, đóng các tab bên phải. Ctrl+Tab / Ctrl+Shift+Tab chuyển tab. Khi cuộn lên, một nhãn cho biết đang cách cuối bao nhiêu dòng; bấm vào hoặc nhấn Ctrl+Shift+End để về cuối.
- **Sửa (bảo mật):** văn bản dán vào không còn kết thúc bracketed paste sớm để chạy phần còn lại như phím gõ. Đích SSH được kiểm tra (không bắt đầu bằng `-`, không có dấu cách). Các shell có sẵn chạy từ đường dẫn hệ thống đầy đủ, và thư mục tương đối trong `PATH` bị bỏ qua. Tên file kéo thả có dấu nháy được đặt trong nháy an toàn cho PowerShell. Tab mới và agent mở tại thư mục do hook shell của DevSuite báo, nên output của chương trình không chọn được thư mục đó.
- **Sửa:** `native-terminal.json` bị hỏng không còn bị thay bằng cài đặt mặc định.

### Bản native: Code
- **Mới:** **Huỷ thay đổi…** từng file trong Source Control (file đã theo dõi về lại HEAD; file mới vào Thùng rác). Khung tìm kiếm xoá được kết quả, thu gọn / mở hết, và chép đường dẫn, `đường-dẫn:dòng:cột` và dòng. **Copy đường dẫn tương đối** trong menu Source Control. Nút commit hiện *Đang commit…*.
- **Sửa (mất dữ liệu):** commit lỗi hoặc lưu lỗi từ hộp thoại đóng tab không còn làm mất phần sửa. **Xoá** trong Explorer đưa vào Thùng rác, chạy nền, và giữ tab chưa lưu. Khi lưu, thuộc tính và quyền của file được giữ.
- **Sửa:** lần tìm cũ chạy chậm không còn đè kết quả mới; `git status` lỗi thì hiện lỗi thay vì "Đang tải…"; đổi tên chỉ khác hoa thường đã được, tên không hợp lệ có giải thích; hẹn giờ tự lưu không còn giữ cửa sổ bận.

### Bản native: Git
- **Mới:** tự làm mới khi cửa sổ được chọn lại. Trình gộp: **Alt+1 … Alt+4** chọn ours / theirs / cả hai / cả hai (theirs trước), **Ctrl+S** lưu, nút chép ở mỗi bên, **Bỏ chọn hết**, và thẻ phím tắt.
- **Sửa (bảo mật):** đường dẫn submodule không an toàn (tuyệt đối, UNC, `..`) bị bỏ qua. Tên branch, tag, đổi tên và remote được kiểm tra theo quy tắc của git, tên bắt đầu bằng `-` bị từ chối, và clone đặt `--` trước URL.
- **Sửa (mất dữ liệu):** viết lại lịch sử kiểm tra lại repository ngay trước khi chạy, và **Huỷ, quay về <branch>…** giữ phần sửa chưa stage. Trình gộp ghi cả file hoặc không ghi gì, hỏi lại nếu file bị sửa ở nơi khác, giữ phần base của khối xung đột chưa đóng và giữ kiểu xuống dòng của file. **Thêm vào .gitignore** giữ bảng mã và kiểu xuống dòng của file.
- **Sửa:** đóng tab sẽ hỏi khi lệnh đang chạy hoặc trình gộp có phần chưa lưu; đóng tab bên trái không còn chuyển sang repository khác; F5 không còn chồng nhiều lần làm mới.

### Bản native: Database và Elasticsearch
- **Database, mới:** số dòng mỗi trang (100 / 200 / 500 / 1000), gõ số trang để nhảy tới, **Ctrl+/** bật tắt chú thích trong ô soạn truy vấn.
- **Database, sửa:** đổi trang hoặc làm mới không còn bỏ mất ô đang sửa chưa lưu. Giá trị lọc như `nan` hay `-007` được đặt trong nháy. Xoá truy vấn đã lưu có hỏi lại. Nội dung ô soạn truy vấn được ghi xuống đĩa khi thoát.
- **Database, sửa (an toàn):** thêm nhiều câu lệnh được tính là lệnh ghi cho chốt chặn production (EXEC, DO, COPY, LOAD, `SELECT … INTO`, `EXPLAIN ANALYZE`, VACUUM…). Nếu file dấu production bị hỏng, mọi kết nối đều hỏi trước khi ghi. `DEVSUITE_NATIVE_DB_ENV` không bao giờ hạ nhãn một kết nối production.
- **Elasticsearch, mới:** trong console, **Ctrl+I** định dạng body, **Ctrl+/** chú thích dòng, **Ctrl+↑ / Ctrl+↓** nhảy giữa các request, **cURL** chép các request đang chọn thành lệnh `curl`, và nút bàn phím liệt kê phím của console.
- **Elasticsearch, sửa:** phần sửa console từ view khác, hoặc ngay trước khi đóng, đều được lưu. Kết quả lớn không còn dựng lại mỗi khung hình. File kết nối không đọc được thì không bao giờ bị ghi đè. Tự làm mới tạm dừng khi thu nhỏ.

### Bản native: API
- **Mới:** xuất collection hoặc thư mục ra Postman v2.1 (chuột phải). Auth OAuth 2.0 được giữ khi nhập. Test và capture nhận JSONPath đầy đủ (`$..id`, `items[*].n`, `items[-1]`). Ô tìm thanh bên khớp cả method, ẩn thư mục không có kết quả, Esc để xoá. **Sao chép URL** trong menu request. Enter để lưu trong Lưu thành.
- **Mới:** giao diện API nay bằng tiếng Việt, màu method và status dễ đọc trong mọi giao diện.
- **Sửa (bảo mật):** `native-api-history.json` che mật khẩu trong URL, tham số query bí mật, param, trường form, key JSON bí mật và phản hồi token OAuth.
- **Sửa:** hai lần lưu cùng lúc không còn đè nhau; response mới không còn hiện body cũ; nhập `CURL` và `curl.exe` được, lệnh sai không để lại tab trống; kiểm tra `200` với `200.0` nhất quán; đường dẫn JSON sai thì báo lỗi. Luồng WebSocket / SSE trực tiếp ngừng vẽ lại cửa sổ khi trang đang ẩn.

### Bản native: Linux, OneDrive, Mermaid, Lịch
- **Linux, mới:** Ctrl+1 … Ctrl+6 chuyển tab, nút bàn phím liệt kê phím tắt, Ctrl+Enter / Esc trong form server, ô lọc Docker (Ctrl+F) và nút chép ID cho mỗi container.
- **Linux, sửa:** user và host được kiểm tra trước khi mở cửa sổ SSH (không chèn được lệnh hay tuỳ chọn). Nhiều thao tác đã xác nhận chạy cùng lúc được. Cổng ngoài 1–65535 bị từ chối. Xoá lệnh đã lưu hoặc xoá lịch sử phải bấm hai lần. Esc xoá mọi ô lọc.
- **OneDrive, mới:** Esc huỷ lệnh cắt đang chờ.
- **OneDrive, sửa (mất dữ liệu):** chép văn bản khác sẽ kết thúc lệnh cắt, nên Ctrl+V sau đó không còn di chuyển file đã cắt. Hai nguồn trùng tên bị từ chối. File `*.devsuite-part` có sẵn không bao giờ bị ghi đè. Không còn dán được thư mục vào chính nó qua tên ngắn, junction hay `.\`.
- **Mermaid, mới:** + / − thu phóng, 0 vừa khung, 1 kích thước thật (khi không gõ trong ô chữ). **Copy mã Mermaid** trong menu Chia sẻ.
- **Mermaid, sửa (mất dữ liệu):** Mới, Mở, File gần đây, Mẫu và mở từ Code hay OneDrive đều hỏi trước khi bỏ phần chưa lưu; lưu đè file đã đổi trên đĩa sẽ hỏi; Xoá lịch sử hỏi lại; Thay tất cả giữ văn bản cũ trong Lịch sử. Trình vẽ chết không còn để "Đang vẽ…" mãi, và màu sai không còn làm nó lỗi.
- **Lịch, mới:** bảng âm lịch thành lịch vạn niên: ngày đang chọn có *tiết khí*, *giờ hoàng đạo* và ngày lễ, kèm nút chép, cùng danh sách **Sắp tới** đếm ngược tới các ngày lễ kế tiếp.
- **Lịch, sửa:** vuốt touchpad chỉ lật một tháng mỗi lần; chỉ đi trong khoảng 1900–2100; bấm một ngày sẽ mở trình duyệt khi khung nhúng bị lỗi.

### Bản native: Gõ Việt
- **Mới:** phần chuyển đổi có **Tổ hợp → dựng sẵn** và **Dựng sẵn → tổ hợp** (NFD ⇄ NFC), **Hoàn tác** một bước và nút Xoá.
- **Sửa:** phím do chương trình khác gõ (trình quản lý mật khẩu, bàn phím từ xa hoặc bàn phím ảo) kết thúc từ đang gõ, nên hook không bao giờ xoá chữ nó không gõ. Chữ số không còn bung từ tắt (`ko1` vẫn là `ko1`). `Ww` giữ chữ hoa (`Wwindows` → `Windows`). Văn bản có dấu tách rời được chuyển đổi đúng.

### Bản native: tô màu cú pháp trong Code
- Thêm vai trò màu: ký tự thoát trong chuỗi, regex, selector và giá trị CSS, dòng tiền xử lý C / C++ / C#, biến và nhãn Batch.
- Khoảng 70 đuôi và tên file nữa được gán cho bộ tô màu gần nhất (Zig, Elixir, Julia, Perl, shader, ERB, Jinja, Sass…).
- Sửa: chú thích ngay sau số, here-string của Bash, `url(//…)` trong CSS, dấu tách chữ số của C++, `.5` và `-1px`.

### Bản native: các trang Tiện ích
- **JSON:** tìm trong cây (Ctrl+F, Enter / Shift+Enter, Esc), Ctrl+O / Ctrl+S, **Lưu…** cho code đã sinh. Sửa treo khi dòng quá dài, CSV lớn và khi chép dữ liệu lớn; lưu nguyên khối và không chạy trên luồng giao diện; trình xem lớn không còn giành phần dán của ô khác.
- **Regex:** dùng kết quả Thay làm văn bản thử mới (có hoàn tác). Mỗi lúc chỉ chạy một lần tìm; Xoá hoàn tác được.
- **Máy tính lập trình:** `n!`, `fact`, `ncr`, `npr`, `cbrt`, `log2`, `trunc`, `sign`, `asin` / `acos` / `atan` / `atan2`, `deg`, `rad`, `popcnt`, `rol` / `ror` và nút RoL / RoR. Sửa `-0` trong tab IEEE-754.
- **Mã hoá & Hash:** SHA-384, CRC-32 và dòng SRI (`sha384-…`); ô so sánh nhận chuỗi SRI. Thả file vào sẽ chuyển sang hash file.
- **Định dạng mã:** **Nhận dạng** (Ctrl+Shift+F) chọn chế độ theo nội dung, **Hoàn tác** (Ctrl+Z) lấy lại đầu vào sau Ví dụ, Xoá, Đảo hoặc Mở, kéo thả file vào.
- **Dữ liệu mẫu:** cột **Mẫu ký tự** (`#` chữ số, `@` chữ thường, `^` chữ hoa, `*` chữ hoặc số, ví dụ `ORD-####-^^`) và Ctrl+Z sau khi xoá cột hay nạp mẫu. Giá trị như `007` giữ số 0.
- **Đổi đơn vị:** Alt+↑ / Alt+↓ chuyển loại; cảnh báo khi dưới độ không tuyệt đối.
- **Thời gian:** ô tìm thành phố (theo tên hoặc múi giờ như `+7`), thêm 30 thành phố, chép đồng hồ thế giới, bấm một giờ trong bảng hẹn họp để chép giờ đó cho mọi thành phố, thêm dòng ngày Excel / tick .NET / FILETIME. Năm quá xa không còn làm trang lỗi.
- **Xử lý văn bản:** công cụ dòng **Gộp khoảng trắng** và thả file văn bản vào để nạp. Kiểu xuống dòng Windows được giữ.
- **Unicode:** tooltip phím tắt; phần sửa khi văn bản lớn đang được phân tích không còn bị mất.
- **Mạng:** đọc đúng link `mailto:`, `tel:`, `javascript:` và `file:`; danh sách gộp có hoàn tác.
- **So sánh văn bản:** chép một thay đổi sang trái hoặc phải (Alt+← / Alt+→) và lưu lại file đã sửa. Mở được file UTF-16.
- **Markdown:** Enter nối tiếp danh sách, trích dẫn và việc cần làm; Tab / Shift+Tab lùi vào / ra mục danh sách; nút **H** chọn cấp tiêu đề; bấm được ô tick trong xem trước; dán URL lên chữ đang chọn tạo liên kết; thả file `.md` để mở hoặc ảnh để chèn liên kết; liên kết tới file `.md` trong xem trước mở file đó. Sửa vòng tải lại ảnh, và bản nháp được giữ an toàn khi thoát và khi file của nó bị hỏng.
- **Bảng CSV:** lưu lại vào file (Ctrl+S, Ctrl+Shift+S lưu thành; giữ dấu phân cách, kiểu xuống dòng và BOM), chọn vùng (Shift+mũi tên, kéo chuột, Ctrl+A) để chép, cắt, xoá và xem tổng / trung bình, làm lại (Ctrl+Y), tìm và thay (Ctrl+H), Ctrl+mũi tên tới mép bảng. Sửa: ô trống khi dán làm lệch dòng, và xuất file làm mất dấu "chưa lưu".
- **Ghi chú:** đổi tên ghi chú sẽ sửa các liên kết `[[...]]` tới nó; xoá vĩnh viễn từng mục trong thùng rác; đếm từ. Lưu lỗi được thử lại và ghi khi đóng.
- **Đoạn mã:** yêu thích (chip lọc ★, Ctrl+Shift+S). Thư viện không đọc được sẽ hiện **Thử lại** / **Bắt đầu thư viện mới** và không bao giờ bị ghi đè.
- **Hẹn giờ:** Pomodoro bấm **S** để bỏ qua phiên, tự chạy riêng cho giờ nghỉ và giờ làm, *Xong lúc HH:MM* cho hẹn giờ đang chạy, tạm dừng / tiếp tục tất cả đếm ngược.
- **Tra cứu nhanh:** chuột phải vào mục để chép, gắn sao hoặc chép mục có sẵn vào sheet của bạn; F2 sửa và Delete xoá mục của bạn; nhập và xuất mục của bạn dạng JSON.
- **Giám sát hệ thống:** tab **Khởi động** chỉ đọc (Run, RunOnce và thư mục Startup; Ctrl+F, Ctrl+C, F5).
- **Xem file log:** khoảng thời gian (**Từ thời điểm…** / **Đến…**) và biểu đồ số dòng theo mức log; bấm một cột để lọc theo khoảng đó.
- **Biến môi trường:** PATH hệ thống (chỉ đọc), **Xuất .env…** và **Nhập .env…** có xem lại khác biệt. Biến có thể đổi cách chương trình khởi chạy (`NODE_OPTIONS`, `LD_PRELOAD`, `GIT_SSH`…) mặc định không tick, có cảnh báo. Bản sao lưu chỉ gồm các dòng sắp ghi.
- **Màu sắc:** **Nhập từ văn bản…** tìm mọi mã màu trong CSS, SCSS, Tailwind hoặc JSON được dán vào. Ctrl+V dán màu, Ctrl+Shift+C chép mã hex, Ctrl+Shift+S lưu màu.
- **Ảnh:** làm lại (Ctrl+Y / Ctrl+Shift+Z), Ctrl+Shift+C chép ảnh, tab hàng loạt liệt kê file lỗi. Bộ nhớ hoàn tác có giới hạn, lưu nguyên khối, SVG rất lớn được thu nhỏ khi mở.
- **Mã QR:** **Copy mã SVG**. Mật khẩu Wi-Fi và mã một lần (`otpauth://`) không bao giờ được giữ trong lịch sử.

### Đã kiểm tra những gì
Mọi thay đổi đều đã được biên dịch thử trên nhánh này, và phần logic mới có unit test. Chưa thay đổi giao diện nào trong mục này được thử trên ứng dụng đang chạy.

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
