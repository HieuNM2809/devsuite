# Hướng dẫn sử dụng DevSuite

[English](user-guide.en.md) · **Tiếng Việt**

DevSuite gộp các công cụ lập trình hằng ngày vào một cửa sổ, kèm trình quản lý file Arke. Chọn công cụ ở thanh bên trái hoặc bấm phím tắt.

Bộ cài đặt cài hai ứng dụng. **Bản WebView** (`devsuite.exe`), mở bằng các lối tắt *DevSuite*, có mười công cụ trong bảng dưới đây. **Bản native** (`devsuite-native.exe`), tên *DevSuite Native* trong menu Start, tự vẽ mọi công cụ và có thêm **Tiện ích** và **Gõ Việt**. Phần ghi *bản native* chỉ đúng với bản đó; chỗ nào phần này khác với đoạn phía trên thì trong bản native hãy theo phần này.

| Phím tắt | Công cụ | Phím tắt | Công cụ |
|---|---|---|---|
| Ctrl+1 | Database | Ctrl+6 | Lịch |
| Ctrl+2 | API | Ctrl+7 | Mermaid |
| Ctrl+3 | Code | Ctrl+8 | Linux |
| Ctrl+4 | Git | Ctrl+9 | OneDrive |
| Ctrl+5 | Terminal | Ctrl+0 | Arke |

Trong bản native, số theo thứ tự trên thanh bên, có thể đổi bằng cách kéo thả. Mặc định Ctrl+0 mở **Tiện ích**, còn Arke và Gõ Việt không có số. Ctrl+số không chạy khi có giữ Alt hay Shift, nên gõ `@` hoặc `{` bằng AltGr trong ô nhập không chuyển công cụ. Khi cửa sổ thấp, danh sách công cụ trên thanh bên cuộn được; khi cửa sổ hẹp, thanh bên kiểu rộng tạm hiện kiểu Icon + chữ.

Tab Notepad đã bỏ: Code làm thay việc của nó (xem mục 3). Bản nháp trong Notepad được chuyển sang Code thành tab chưa lưu ở lần đầu chạy phiên bản này.

**Giao diện:** DevSuite mặc định nền trắng. Bấm nút mặt trăng ở cuối thanh bên (bản native: Cài đặt › Giao diện) để chọn nền: White, Paper (ấm), Mist (xanh nhạt), Mint, Rose, Dark, Midnight (xanh đêm), Graphite (đen), hoặc **Auto** theo chế độ sáng/tối của Windows.

**Cài đặt (bản native):** nút bánh răng ở cuối thanh bên, hoặc **Ctrl+,**, mở và đóng cài đặt. Cài đặt có năm tab, command palette mở thẳng được từng tab:

- **Giao diện:** các thẻ giao diện, màu nền và màu nhấn tuỳ chỉnh, màu nhấn của Windows, sáng/tối theo Windows, và trình tuỳ chỉnh giao diện.
- **Hiển thị:** ngôn ngữ (tiếng Việt hoặc tiếng Anh), mật độ, cỡ chữ và tương phản cao. Thu phóng bằng Ctrl+= / Ctrl+- được giữ lại thành cỡ chữ.
- **Thanh bên:** kiểu thanh bên, thứ tự công cụ và công cụ nào được hiện.
- **Bảo mật** và **Sao lưu:** xem *Khoá và sao lưu* bên dưới.

Mỗi công cụ giữ nguyên trạng thái khi bạn chuyển qua lại. File đang mở, phiên terminal, tab truy vấn và ghi chú review vẫn còn khi quay lại.

**Mở công cụ trong cửa sổ riêng (bản native):** chuột phải vào công cụ trên thanh bên rồi chọn **Mở trong cửa sổ riêng**, chọn *Cửa sổ riêng: mở …* trong command palette (Ctrl+K), hoặc bấm **Ctrl+Alt+P** cho công cụ đang mở. Mọi công cụ đều làm được trừ Lịch và Arke.

- Trên thanh bên, **Shift+bấm** một công cụ mở nó trong cửa sổ riêng, còn **Ctrl+bấm** mở nó ở nửa phải của chế độ chia đôi.
- Cửa sổ chính chuyển sang công cụ kế tiếp. Nếu chọn lại công cụ đã tách ở cửa sổ chính, bạn sẽ thấy nó đang ở đâu, kèm nút **Đến cửa sổ đó** và **Đưa về cửa sổ chính**.
- Thanh mỏng trên cùng của cửa sổ riêng có nút ghim (**Luôn ở trên cùng**) và nút đưa công cụ về. Bấm Ctrl+Alt+P trong cửa sổ đó, hoặc đóng nó, cũng đưa công cụ về.
- Công cụ đang ở cửa sổ riêng không thể là một nửa của chế độ chia đôi.
- **Chia đôi:** **Ctrl+\** hiện hai công cụ cạnh nhau, bấm lần nữa để đóng, và lần sau mở lại đúng cặp cũ. Khi Code đang giữ bàn phím, phím này chia editor của Code.
- Lần chạy sau, các cửa sổ riêng mở lại đúng vị trí và kích thước cũ.
- Ctrl+Alt+L khoá DevSuite từ cả cửa sổ riêng. Khi DevSuite đang khoá, các cửa sổ riêng bị ẩn và hiện lại sau khi mở khoá.
- Nếu khoá bị từ chối vì Windows Hello chưa dùng được (ví dụ trong phiên Remote Desktop), DevSuite tự kiểm tra lại, tối đa mỗi phút một lần, nên khoá lại được mà không cần khởi động lại. Màn hình khoá cuộn được khi cửa sổ thấp.

**Command palette, phím tắt và thông báo (bản native):**

- Trong command palette (Ctrl+K), gõ `>` ở đầu để chỉ tìm lệnh và cài đặt. **Ctrl+Shift+C** chép đường dẫn (hoặc tên) của mục đang chọn. Khi ô tìm trống, **Delete** (hoặc dấu × hiện khi rê chuột) bỏ một mục gần đây. Rê chuột lên dòng cuối để xem mọi phím của palette.
- Palette còn là máy tính: gõ một phép tính (`2*(3+4)`, `0xff+1`, `= sqrt(2)`) thì kết quả hiện trên cùng, **Enter** hoặc **Ctrl+Shift+C** để chép. Mục bị cắt ngắn hiện đủ tiêu đề và mô tả khi rê chuột.
- Palette tìm được các trang Tiện ích theo tên và theo từ liên quan, tiếng Việt hoặc tiếng Anh (`password`, `compare`, `decode`). **Ctrl+Enter** chạy mục đang chọn và giữ palette mở.
- **F1** liệt kê phím tắt của mọi công cụ. Gõ để lọc; Esc xoá ô lọc trước rồi mới đóng. Nhóm phím của công cụ đang xem đứng ngay sau nhóm chung.
- Khung thông báo lọc theo loại (tất cả, lỗi, thành công, thông tin) và theo chữ, sao chép từng thông báo hoặc tất cả, và **Xoá hết** phải bấm hai lần. Thông báo của ngày trước có hiện ngày. Khi khung đủ rộng, các nút lọc Lỗi, Thành công và Thông tin hiện số thông báo của loại đó; chuột phải vào một thông báo để chép nội dung.

**Khoá và sao lưu (bản native):**

- **Ctrl+Alt+L** khoá DevSuite; mở khoá bằng Windows Hello (khuôn mặt, vân tay hoặc PIN). Trong Cài đặt › Bảo mật có thể bật khoá khi mở DevSuite và tự khoá sau 5, 15, 30 hoặc 60 phút không dùng.
- Cài đặt › Sao lưu chép cài đặt của các công cụ, máy Linux và kết nối database vào thư mục `DevSuite Backup` trong OneDrive của bạn, **không kèm mật khẩu**. **Sao lưu ngay** làm liền; có tuỳ chọn tự sao lưu khi đóng DevSuite, mỗi ngày một lần. Mỗi máy giữ 20 bản mới nhất.
- **Khôi phục bản sao lưu này…** liệt kê trước những gì khác với máy này. Bỏ chọn mục bạn không muốn đổi. Máy Linux và kết nối chỉ được thêm vào, không bị thay. Sau đó DevSuite khởi động lại.
- **Hoàn tác khôi phục…** đưa cài đặt trước đó trở lại trong vòng 7 ngày sau khi khôi phục, và có thể khôi phục lại bản vừa hoàn tác. Cài đặt bị thay được giữ trong `before-restore` ở thư mục dữ liệu.
- File hỏng hoặc quá lớn không được đưa vào bản sao lưu và được nêu tên. Bản sao lưu bị hỏng vẫn nằm trong danh sách, có đánh dấu, và vẫn khôi phục được các phần còn tốt.

**Khi file cài đặt bị hỏng (bản native):** DevSuite không bao giờ ghi đè file cài đặt mà nó không đọc được. File hỏng được chép sang `<tên>.bad-<thời gian>` ngay cạnh nó và công cụ chạy với cài đặt mặc định; file đang bị khoá hoặc không đọc được thì được để yên trong lần chạy đó. Với file chính `native.json`, một băng đỏ phía trên các công cụ cho chọn **Đọc lại** (sau khi bạn sửa hoặc khôi phục file) hoặc **Ghi đè** (bản `.bad` vẫn được giữ).

**Lần đầu mở (bản native):** một thẻ hỏi ngôn ngữ, giao diện và có dùng Gõ Việt không; DevSuite chỉ đụng tới bàn phím sau khi bạn trả lời. **Nhắc việc:** mỗi ngày một lần, thông báo nêu việc cần làm và ngày trong lịch đến hạn hôm nay (tắt trong Cài đặt). **Thư mục sao lưu:** Cài đặt › Sao lưu cho chọn thư mục khác thay cho OneDrive. Văn bản chưa lưu trong Code và bản nháp lời nhắn commit không nằm trong bản sao lưu.

---

## 1. Database

Công cụ Database là Strata DB Studio. Nó hỗ trợ MySQL/MariaDB, PostgreSQL, SQLite, MongoDB, Redis và Elasticsearch/OpenSearch.

1. Bấm **New connection**, chọn loại CSDL, nhập host, cổng, user và mật khẩu. Có thể kết nối qua SSH tunnel.
2. Bấm **Test**, rồi **Save**.
3. Bấm đúp vào kết nối để mở. Mở rộng database, bảng, collection hoặc index trên cây.
4. Mở **tab truy vấn** để chạy SQL, lệnh Mongo, lệnh Redis hoặc truy vấn DSL của Elasticsearch. Kết quả hiện trong bảng, có thể sửa, lọc và xuất.
5. **Tải lại và tự tải lại:** tab bảng và tab truy vấn có nút **Reload** (F5 trong tab bảng) và danh sách **Auto**: tắt, 5 giây, 10 giây, 30 giây, 1 phút hoặc 5 phút. Tự tải lại tạm dừng khi bạn đang sửa chưa lưu hoặc đang mở hộp thoại; trong tab truy vấn chỉ chạy lại truy vấn chỉ đọc (SELECT, SHOW, find, GET…). Lựa chọn được nhớ theo từng tab.
6. **Nhân đôi:** chuột phải vào bảng, chọn **Duplicate table…** (collection, index hoặc key với MongoDB, Elasticsearch, Redis), nhập tên mới rồi chọn **Structure and data** (cấu trúc và dữ liệu) hoặc **Structure only** (chỉ cấu trúc). Chuột phải vào database, chọn **Duplicate database…** để sao chép cả database MySQL, PostgreSQL, MongoDB hoặc SQLite. MySQL dùng `CREATE TABLE … LIKE`, PostgreSQL sao chép bằng `CREATE DATABASE … TEMPLATE` (không ai khác được kết nối vào database nguồn), SQLite ghi bản sao file ngay cạnh file gốc, MongoDB sao chép chạy nền.

**Elasticsearch:** nhập địa chỉ HTTP (ví dụ `http://localhost:9200`), kèm user và mật khẩu nếu có bật bảo mật. Các index hiện trên cây. Bạn xem document trong bảng hoặc chạy request kiểu `GET /index/_search` trong tab truy vấn.

**Trong bản native:**

- Tự tải lại, nhân đôi bảng hoặc database, và thiết lập SSH tunnel chỉ có trong bản WebView; tunnel đã đặt ở đó vẫn được giữ.
- **Ctrl+P** tìm trong cây. Kết quả được tô sáng và các nút chứa nó tự mở ra; Esc để xoá ô tìm.
- Chuột phải vào bảng để tạo script **SELECT**, **INSERT** hoặc **CREATE**. Script mở trong tab truy vấn mới và chỉ chạy khi bạn bấm chạy.
- Trong lưới kết quả, **Ctrl+C** sao chép các ô đang chọn dạng TSV, **Ctrl+Shift+C** sao chép kèm tên cột.
- Khi đang tải dữ liệu, cấu trúc, DDL hoặc truy vấn, thẻ chờ có nút **Huỷ**. Lệnh ghi đã gửi đi thì vẫn chờ cho xong.
- Kết nối Elasticsearch mở trang xem cụm. **Tổng quan** hiện tình trạng cụm, phân bổ shard và lưới node (vai trò, heap, CPU, ổ đĩa); bấm vào shard chưa được gán để xem lý do (chỉ đọc). Console có menu đoạn mẫu và lưu lịch sử riêng cho từng kết nối. Request `_bulk` có lệnh xoá sẽ hỏi lại trước. Kết quả tìm kiếm chuyển giữa bảng và JSON, chọn được cột, và xuất trang hiện tại ra CSV hoặc JSON.
- Cột trong lưới kết quả có độ rộng ban đầu vừa với nội dung. **Ctrl+D** (hoặc bấm tiêu đề **#**, hoặc menu của ô) mở **bảng chi tiết dòng**: dòng hiện tại dưới dạng form, có ô lọc trường, dòng trước / sau, chép một giá trị và chép cả dòng thành object JSON.
- Ô soạn truy vấn có menu đoạn mẫu chèn mẫu vào vị trí con trỏ (truy vấn xem dung lượng bảng theo đúng loại CSDL), và nút bàn phím liệt kê phím tắt:

  | Phím | Tác dụng |
  |---|---|
  | Ctrl+Enter | Chạy câu lệnh tại con trỏ hoặc đoạn đang chọn |
  | Ctrl+Shift+Enter | Chạy cả script |
  | Ctrl+E | Kế hoạch thực thi |
  | Ctrl+Shift+F | Định dạng SQL |
  | Tab / Enter | Nhận gợi ý bảng, cột, từ khoá |
  | Ctrl+F | Lọc dòng kết quả |
  | Ctrl+C / Ctrl+Shift+C | Chép ô đã chọn / kèm tên cột |
  | Shift+Enter | Xem giá trị của ô |
  | Ctrl+D | Bật / tắt bảng chi tiết dòng |
  | Ctrl+V | Trong bảng: dán ô vào vùng đang chọn |
  | F4 | Trong bảng: mở dòng mà khoá ngoại trỏ tới |
  | Ctrl+/ | Bật / tắt chú thích cho các dòng tại con trỏ hoặc đang chọn |

- Lịch sử truy vấn ghi thời gian chạy và số dòng của mỗi lần chạy, hoặc lỗi.
- Ở phần dữ liệu của bảng, chân trang chọn **số dòng mỗi trang** (100, 200, 500 hoặc 1000); bấm vào số trang để gõ trang muốn đến. Đổi trang hoặc làm mới không bao giờ bỏ mất ô đang sửa chưa lưu: hãy lưu hoặc bỏ chúng trước.
- **Kết nối production:** câu lệnh có ghi dữ liệu (kể cả `EXEC`, `COPY`, `SELECT … INTO` và `EXPLAIN ANALYZE`) sẽ hỏi trước. Nếu file đánh dấu kết nối production không đọc được, mọi kết nối đều hỏi trước khi ghi cho tới khi file được sửa.
- Xoá truy vấn đã lưu có hỏi lại ngay trên dòng đó.
- **Elasticsearch, thêm:**
  - Trang tìm kiếm có **bộ dựng truy vấn** (Ctrl+B): các dòng trường, toán tử, giá trị nối bằng AND hoặc OR. Truy vấn bool được hiện ra trước khi áp dụng; có thể chép nó hoặc mở trong Console (không tự chạy).
  - **Tìm kiếm đã lưu** theo từng kết nối. Xoá phải bấm hai lần.
  - **Tổng quan** và **Node** tự làm mới theo khoảng thời gian bạn chọn (chỉ gửi request đọc), có hiện lúc cập nhật cuối.
  - Cây mapping hiện kiểu của trường. Bấm vào trường để chép đường dẫn; chuột phải để chép đường dẫn hoặc kiểu, hay đưa trường vào bộ dựng truy vấn.
  - Khung document chép được request `GET` của document đó.
  - **Phím trong console:** **Ctrl+I** (hoặc nút **Định dạng**) định dạng body JSON của request tại con trỏ hoặc các request đang chọn, **Ctrl+/** chú thích các dòng đang chọn bằng `#`, **Ctrl+↑ / Ctrl+↓** nhảy tới request trước / sau, và nút **cURL** chép các request đang chọn thành lệnh `curl` (`$ES_URL` thay cho địa chỉ cụm). Biểu tượng bàn phím trên thanh công cụ console liệt kê các phím này.
  - Phần sửa trong console được lưu từ mọi view và khi đóng tab. Tự làm mới tạm dừng khi cửa sổ thu nhỏ.
  - Discover có chế độ **tự tìm lại**: tìm lại trang đầu theo chu kỳ, như theo dõi log (chỉ đọc; tạm dừng ở trang sau và khi đang mở một document).
  - Danh sách index có ô chọn mọi index đang hiện, tổng của các index đang hiện và đang chọn, và nút chép tên các index đã chọn. Tên index hoặc alias mới được kiểm tra theo quy tắc của Elasticsearch ngay khi gõ.
- Chuột phải vào kết nối để **Nhân bản kết nối…**: mở form mới với cùng thiết lập, trừ mật khẩu. Form tắt nút **Save** và **Test** kèm lý do khi cổng sai, thiếu host hoặc chưa có file SQLite. Xoá kết nối sẽ báo bao nhiêu tab đang mở của nó bị đóng theo.
- Ở phần dữ liệu của bảng, nút **SQL** mở câu SELECT của trang đang xem (lọc, sắp xếp, trang) trong tab truy vấn mới, chưa chạy; nút **Sao chép tên các cột** chép các cột đang hiện, cách nhau bằng dấu phẩy và đặt trong dấu trích dẫn của engine. Tải dữ liệu lỗi thì có nút thử lại. Mục *chép dòng thành JSON* trong menu ô có cả phần sửa chưa lưu.
- Bấm một dòng lịch sử hoặc truy vấn đã lưu sẽ đưa nó vào editor, hoặc mở tab mới khi editor đang có câu khác; **Ctrl+bấm** luôn mở tab mới. Menu tab có **Đóng các tab bên phải**.
- Không nhập được vào bảng khi bảng đang có thay đổi chưa lưu hoặc đang lưu. Nhập đọc được file UTF-16 và UTF-8 có BOM.
- **Sửa ô:** **Tab / Shift+Tab** lưu ô đang sửa rồi sang ô kế / ô trước. Mở một ô mà không sửa thì giá trị giữ nguyên, còn ô số bị xoá trống thành NULL. **Ctrl+S** lưu cả ô bạn đang gõ dở.
- **Ctrl+V** dán các ô chép từ bảng tính vào vùng đang chọn và thêm dòng khi cần; chưa ghi gì cho tới khi bạn lưu. Menu của ô đặt NULL hoặc **chuỗi rỗng** cho mọi ô đang chọn.
- **F4**, hoặc **Mở dòng trong bảng …** trong menu của ô, mở dòng mà khoá ngoại trỏ tới.
- SQL được tô màu trong editor, trong DDL và trong phần xem trước thay đổi. Bảng đang mở được đánh dấu trên cây.
- **Kế hoạch thực thi:** MySQL / MariaDB hiện chi phí; kế hoạch PostgreSQL đánh dấu chỗ ước lượng số dòng lệch xa thực tế và chỗ sắp xếp tràn ra đĩa. Phần tóm tắt nêu bước tốn nhất, và có nút mở hết / thu hết các bước.
- **Gợi ý** đưa bảng lên trước sau `FROM`, `JOIN`, `INTO` và `UPDATE`, còn ở chỗ khác thì đưa cột của các bảng trong câu lệnh lên trước.
- Đóng tab (Ctrl+W, ×, bấm chuột giữa, đóng các tab khác / bên phải) khi còn ô đang gõ dở cũng hỏi trước. Menu tab có **Tab đã đóng gần đây** (10 tab cuối, rê chuột để xem câu SQL); khi đã đóng hết tab, màn hình trống có nút **Mở lại tab vừa đóng**.
- Menu tiêu đề cột trong lưới có **Sao chép giá trị dạng IN (…)**: các giá trị khác nhau, không NULL, của các dòng đang hiện, ví dụ `(1, 2, 'a')`; dòng đã đánh dấu xoá không được tính.
- Với Redis và MongoDB trên kết nối production, mọi lệnh không chắc là chỉ đọc (`DEL`, `SET`, `deleteMany`, `insertOne`…) đều hỏi trước; `drop`, `dropDatabase`, và `deleteMany` / `remove` / `updateMany` với bộ lọc rỗng được báo là rủi ro. Ctrl+Enter chạy lệnh Redis hoặc MongoDB tại con trỏ. Trong MySQL, `--` chỉ là chú thích khi có dấu cách theo sau, nên `select 1--1; drop table t` không giấu được lệnh DROP.
- **Elasticsearch, thêm nữa:** trong Discover, nút document trước / sau và phím **↑ / ↓** đi qua các document khi đang mở một document. Danh sách index chép được dạng TSV để dán vào bảng tính. Thao tác hàng loạt trên nhiều index được gửi theo từng lô (thanh tiêu đề hiện lô đang chạy; lô lỗi thì dừng và báo số lô bị bỏ), thao tác mới khi một thao tác đang chạy sẽ xếp hàng chờ, và refresh / flush / xoá cache / force merge bỏ qua index đang đóng. Xoá lịch sử console phải bấm hai lần.
  - **Discover:** bấm hoặc kéo trên biểu đồ thời gian để chỉ xem một khoảng.
  - Khi cụm từ chối một document, template, index hoặc alias, hộp thoại mở lại với đúng nội dung bạn đã gõ kèm lý do. Đóng hộp thoại có phần chưa gửi sẽ hỏi trước.
  - Câu trả lời có shard hoặc document lỗi được báo là lỗi. Danh sách không tải được hiện lỗi kèm nút thử lại.
  - Request chạy lâu hiện số giây đã chờ và có nút **Dừng chờ**; cụm vẫn có thể chạy nốt request đó.
  - Trang quản lý có ô lọc và nút **Alias mới**. Force merge và rollover sẽ hỏi trước.

Kết nối dùng chung với ứng dụng Strata chạy riêng.

**Thêm trong bản native:** form kết nối có phần SSH tunnel. Chọn được số dòng tối đa một truy vấn trả về. Editor SQL có **Ctrl+F** và **Ctrl+H**. Menu của bảng mở script nhân bản, đổi tên, làm rỗng hoặc xoá bảng trong editor; DevSuite không tự chạy các script này. Với cluster Elasticsearch đánh dấu production, mọi lệnh ghi đều hỏi trước.

## 2. API

Công cụ API là Relay. Mở ra là đã đăng nhập sẵn, không có màn hình login. DevSuite tự giữ một tài khoản cục bộ riêng.

- Tạo **collection** và **request**. Mỗi request có method, URL, params, headers, body và auth.
- Dùng **environment** với biến `{{tên_biến}}`.
- Gửi request bằng **Ctrl+Enter**. Khung response hiện status, thời gian, dung lượng, headers và body đã định dạng.
- Lịch sử, import cURL/collection Postman và sinh code nằm ở các menu bên.
- **Dán lệnh cURL** thẳng vào ô URL: method, URL, headers và body được điền sẵn. Lệnh copy từ bash, cmd của Windows (xuống dòng bằng `^`) và PowerShell (`curl.exe`, xuống dòng bằng dấu backtick) đều dùng được.
- **Tự lưu:** khi tick ô **Auto save** cạnh nút **Save**, thay đổi của request đã lưu được ghi sau khoảng một giây ngừng gõ. Request mới phải lưu một lần trước. Request trong collection chia sẻ chỉ đọc thì không được lưu.

**Trong bản native:**

- Sinh code và **Copy as** có thêm **Rust (reqwest, async)**, gồm headers, basic auth, body, file và multipart.
- **Copy as → cURL (đã điền biến)** lấy giá trị từ environment đang dùng, collection và globals.
- Dưới ô URL hiện URL đã điền `{{biến}}` và biến `:path` khi nó khác với chữ bạn gõ. Bấm vào để chép.
- **Lịch sử** lọc theo kết quả (Tất cả, 2xx, 4xx, 5xx, Lỗi), menu của mỗi dòng có **Gửi lại**.
- Headers của response có ô lọc, chép một giá trị và chép tất cả.
- Nút bàn phím liệt kê phím tắt:

  | Phím | Tác dụng |
  |---|---|
  | Ctrl+Enter | Gửi request |
  | Ctrl+S | Lưu vào Relay |
  | Ctrl+T / Ctrl+W | Tab request mới / đóng tab |
  | Esc | Huỷ request đang gửi |
  | Ctrl+Shift+T | Mở lại tab vừa đóng, còn nguyên phần sửa |
  | Ctrl+D | Nhân bản tab |
  | Ctrl+Tab / Ctrl+Shift+Tab, Ctrl+PageDown / Ctrl+PageUp | Tab kế / tab trước |
  | Ctrl+L | Đến ô URL |
  | F3 / Shift+F3 | Kết quả kế / trước khi tìm trong response |

- Chuột phải vào collection hoặc thư mục để **Xuất ra Postman v2.1…**. Request WebSocket và SSE không được xuất, và thông báo có nói rõ. Cài đặt OAuth 2.0 được giữ khi nhập collection Postman.
- Test và capture nhận JSONPath như `$..id`, `items[*].n`, `items[-1]` và `['a.b']`. Đường dẫn sai cú pháp thì kiểm tra báo thất bại.
- Ô tìm ở thanh bên khớp cả method (ví dụ `post`), ẩn thư mục không có kết quả, và hiện mọi thứ bên trong thư mục có tên khớp. Esc để xoá.
- Menu chuột phải của request có **Sao chép URL**. Trong **Lưu thành**, Enter để lưu.
- File lịch sử (`native-api-history.json`) che mật khẩu trong URL, tham số query bí mật, param và trường form, key JSON bí mật và phản hồi token OAuth. Lịch sử hiện trong ứng dụng không đổi. Khi gửi lại một mục lịch sử, giá trị đã ẩn được lấy từ request đã lưu; không tìm được thì request không được gửi và ứng dụng cho biết cần nhập lại chỗ nào.
- **Biến sinh sẵn:** `{{$guid}}` và `{{$randomInt}}` ngẫu nhiên thật ở mỗi lần dùng. Thêm `{{$randomAlphaNumeric}}`, `{{$randomBoolean}}` và `{{$randomEmail}}` (tên miền example.com). `{{$tên}}` không có thật hiện màu đỏ.
- Khi một tên xuất hiện hai lần trong cùng phạm vi, dòng đang bật cuối cùng được dùng (đúng như cảnh báo trùng tên). Environment đang dùng được nhớ sau khi khởi động lại, và menu environment nhân bản hoặc xoá được environment.
- Menu tab có **Đóng các tab bên phải** và **Đóng các tab không có thay đổi**. Đóng tab thì request đang chạy của nó dừng theo.
- **Runner:** **Chạy lại request lỗi** chỉ gửi lại các request bị lỗi HTTP hoặc trượt test, và **Nghỉ** chờ số mili giây đã nhập giữa hai request (cho API giới hạn số request; Dừng vẫn dùng được trong lúc nghỉ).
- Trong cây JSON của response, chuột phải vào một giá trị để **thêm kiểm tra** (bằng giá trị này, hoặc đường dẫn có tồn tại; chấm ngay) hoặc **đặt biến từ giá trị này** sau mỗi response.
- **Nhập file `.http` / `.rest`** của VS Code REST Client hoặc JetBrains (biến, khối `###`, headers và body). Nhập OpenAPI theo `security` của từng operation.
- Lệnh cURL chỉ được đọc khi dán vào ô URL, nên vẫn gõ được `curl ` làm URL. Biến GraphQL không phải JSON hợp lệ sẽ bị đánh dấu.
- **Nhập thêm:** file xuất của Insomnia 10 trở lên (YAML `collection.insomnia.rest/5.0`: thư mục, request, auth, environment gốc, tham số đường dẫn; WebSocket và gRPC bị bỏ qua) và file xuất JSON của Hoppscotch (thư mục, params, headers, body, auth, biến). Khi xuất và nhập Postman, body file trong form-data và body nhị phân giữ được đường dẫn file. File `.http` nhận cả method viết thường.
- Bộ lọc JSONPath của response nhận lát cắt (`[1:3]`, `[-2:]`, `[::-1]`) và hợp (`['a','b']`, `[0,2]`).
- Trong console, mỗi phần của một mục (headers, body, lỗi) có nút chép; thông tin đăng nhập vẫn bị che khi đang ẩn. Tên header có dấu cách thừa được cắt gọn khi gửi. Thanh công cụ response xuống dòng khi cửa sổ hẹp.
- Các tab đang mở có lại sau khi khởi động lại. Mở một request khi runner đang chạy thì runner vẫn chạy tiếp; **Quay lại Runner** đưa bạn về đó.
- Khi khung hẹp, bạn xem hoặc danh sách, hoặc nội dung; một nút trên thanh tiêu đề chuyển qua lại.
- Sửa hàng loạt dùng được cho environment và giữ lại mô tả, dấu bí mật và file.
- Nếu dịch vụ Relay bị thiếu hoặc đã dừng, trang cho biết vì sao và cách xử lý. Request mới vẫn gửi được, nhưng chưa mở hay lưu được collection và environment.

**Thêm trong bản native:** bộ sưu tập và thư mục có cài đặt riêng: auth dùng chung cho các request bên trong, và biến của bộ sưu tập. Request và thư mục chuyển được sang thư mục khác hoặc lên, xuống. Bấm một dòng kết quả chạy để xem đã gửi và nhận gì. Request có phần mô tả.

## 3. Code

- **Mở thư mục** để hiện Explorer. Thư mục gần đây nằm ở màn hình chào. **Ctrl+O** mở một file, **Ctrl+N** tạo file mới.
- **Ctrl+P** mở nhanh file. **Ctrl+Shift+P** mở command palette. **Ctrl+Shift+F** tìm và thay trong cả thư mục.
- **Ctrl+S** lưu, **Ctrl+W** đóng tab, **Ctrl+B** ẩn/hiện thanh bên, **Ctrl+`** mở terminal tích hợp.
- **Source Control** cho phép stage, unstage, huỷ thay đổi và commit. Lề editor đánh dấu dòng thêm, sửa và xoá.
- **Xem trước Markdown** hiển thị an toàn và vẽ khối ```` ```mermaid ```` thành sơ đồ. File `.mmd` cũng xem trước dạng sơ đồ. Ảnh xem trực tiếp.
- Chuột phải vào file để dùng **Git: Lịch sử file / Blame**, mở bằng Git, Mermaid hoặc Arke, hay hiện trong Explorer.
- **Tự lưu:** mục **Auto Save** trên thanh trạng thái chuyển giữa *after delay* (lưu sau một giây ngừng gõ, mặc định), *on focus change* (lưu khi rời editor, cửa sổ hoặc tab Code) và *off*. File chưa có tên thì không tự lưu: hãy lưu một lần bằng Ctrl+S.
- **Trong bản native:** `Ctrl+\` tách editor thành hai nhóm (kéo tab sang nhóm kia, hoặc chuyển bằng Ctrl+Alt+phím mũi tên). **Ctrl+Shift+O** liệt kê các symbol trong file (hàm, kiểu, tiêu đề Markdown) để nhảy tới. **Thay tất cả** trong thư mục cho xem trước từng file, có ô tick, trước khi ghi. Nút **Mở thay đổi** so sánh file với HEAD theo hai bên, tính cả phần chưa lưu.
- **Breadcrumb (bản native):** đường dẫn phía trên editor bấm được. Bấm thư mục để hiện nó trong Explorer, bấm tên file để mở Đi tới symbol, bấm các symbol quanh con trỏ để nhảy tới. Khi hàng hẹp, các thư mục đầu được gộp thành "…".
- **Ctrl+Shift+T** mở lại tab vừa đóng, đúng vị trí con trỏ cũ (có cả trong menu tab và command palette). `Ctrl+Shift+\` nhảy tới dấu ngoặc tương ứng và quay lại. Menu tab có **Đóng các tab bên phải** và **Đóng các tab đã lưu**; command palette có **View: Đóng các editor đã lưu**.
- **Source Control (bản native):** chuột phải vào file đã thay đổi để **Huỷ thay đổi…** (có hỏi lại): file đã theo dõi về lại bản HEAD, file mới vào Thùng rác. File đổi tên và file xung đột thì để Git xử lý. Menu còn có **Copy đường dẫn tương đối**.
- **Xoá** trong Explorer (bản native) đưa vào Thùng rác và giữ nguyên các tab có phần chưa lưu.
- Khung tìm kiếm (bản native) xoá được kết quả và thu gọn hoặc mở hết các file. Chuột phải vào file để chép đường dẫn hoặc mở, hoặc vào một kết quả để chép dòng hay `đường-dẫn:dòng:cột`.
- Nếu commit hoặc lưu từ hộp thoại đóng tab bị lỗi, tab giữ nguyên phần sửa và không đóng.
- **Quay lại / Tới vị trí sau (bản native):** **Alt+← / Alt+→** đi lại theo các lần nhảy từ 10 dòng trở lên và các lần chuyển tab.
- **File: Hoàn nguyên file** trong command palette bỏ mọi thay đổi chưa lưu và đọc lại file trên đĩa. Việc này là một bước hoàn tác (Ctrl+Z lấy lại phần sửa); với file quá lớn để hoàn tác thì hỏi trước.
- **Ctrl+G** nhận `dòng:cột`. Command palette có sắp xếp dòng tăng / giảm dần, xoá dòng trùng lặp, và đổi kiểu chữ (CHỮ HOA, chữ thường, Viết Hoa Chữ Đầu), trên các dòng đang chọn hoặc cả file.
- File bị sửa trên đĩa được tải lại theo đúng kiểu xuống dòng và bảng mã của nó. Nút dừng của khung terminal hỏi trước khi đóng tab đang bận.
- **Tìm trong vùng chọn:** các dòng của vùng tìm được tô nền trong editor. Vùng dịch theo chữ gõ phía trước nó và co giãn khi sửa bên trong nó; chọn nhiều dòng mới rồi nhấn Ctrl+F sẽ chuyển vùng tìm sang đó, và vùng không bị mang sang tab khác. Khi thanh tìm hẹp, trạng thái chỉ còn `0 / 0` và dấu cảnh báo (rê chuột để xem đủ).
- Trong xem trước, liên kết HTTP(S) và `mailto:` mở trong trình duyệt dù viết hoa hay thường; liên kết tương đối không bao giờ đi theo ổ đĩa, thư mục gốc hay đường dẫn mạng `\\server`, nên không có thông tin đăng nhập Windows nào bị gửi đi.
- **Explorer (bản native):** file có màu và chữ cái cho biết trạng thái git. Phím mũi tên để di chuyển, **Enter** mở, **F2** đổi tên, **Delete** xoá.
- **Ctrl+C / Ctrl+X** khi không chọn gì sẽ lấy cả dòng. **Ctrl+Shift+F** tìm đoạn đang chọn.
- Khi khung hẹp, thanh bên tự gập lại; **Ctrl+B** hoặc nút trên thanh trạng thái mở nó đè lên editor, Esc để đóng. Khi đó diff hiện một cột.
- Nếu chương trình khác đã sửa file đang mở, khi lưu sẽ hỏi ghi đè hay dùng bản trên đĩa.

**Thêm trong bản native:** menu chuột phải trong editor; **F3 / Shift+F3** tới kết quả kế / trước; **F12** tới định nghĩa của tên tại con trỏ; **Ctrl+P** nhận `src/a.rs:12` hoặc `a.cs(12,5)`. **Lịch sử file** và **Blame** trong Explorer hoặc command palette mở file đó trong Git.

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

### So sánh thay đổi (trình so sánh hai bên)

Mọi diff trong công cụ Git đều mở trong trình so sánh hai bên, gồm Review, Local Changes, chi tiết commit và lịch sử file.

- **Bản cũ bên trái, bản mới bên phải**, tô màu cú pháp và đánh dấu thay đổi tới từng từ.
  - Tiêu đề phía trên mỗi bên cho biết đó là bản nào: merge base, commit, *Index (đã stage)* hay *Working tree*.
  - Dòng không có ở một bên được gạch chéo.
- **F7 / Shift+F7** (hoặc nút **▼ / ▲**) nhảy tới thay đổi sau hoặc trước. Bộ đếm hiện *Thay đổi 2/5*.
- **Hai bên / Một cột** đổi giữa so sánh song song và gộp một cột.
- **Bỏ qua khoảng trắng** ẩn thay đổi chỉ do thụt lề hay dấu cách cuối dòng.
- **Thu gọn đoạn không đổi** gập các đoạn không thay đổi.
- **Bên working tree sửa được trực tiếp.** Sửa dòng ngay trong diff, Ctrl+S để lưu. Khi mở file khác, phần sửa cũng tự được lưu.
- Trong Review, vấn đề được tô sáng trên dòng của nó, thông báo hiện ở cuối dòng, kèm chấm màu ở lề và vạch trên thanh cuộn. Nhận xét hiện thành khối ngay dưới dòng. Muốn thêm nhận xét, bấm vào số dòng hoặc chuột phải → *Thêm nhận xét review*.
- **So sánh / Diff git** trên đầu file chuyển sang diff gộp kiểu git cổ điển, dùng khi cần stage hoặc huỷ từng hunk. Lựa chọn được ghi nhớ.

### Phân tích code trước khi commit

Ô **Phân tích code** dưới ô commit message được bật sẵn. Khi bấm **Commit**, DevSuite chỉ kiểm tra **các dòng đã stage** bằng cùng bộ quy tắc của Review: secret, `debugger`, `console.log`, dấu xung đột, TODO mới… Nếu có vấn đề, một hộp thoại liệt kê file, dòng và đoạn code. Bạn có thể **Huỷ**, **Xem lại trong Review** (mở Review cho working tree), hoặc **Vẫn commit**.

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

### Trong bản native

- Review có các tab File, Vấn đề, Commit và phần báo cáo. Nhận xét theo dòng, trình so sánh hai bên, sửa ngay trong diff và ô *Phân tích code* chỉ có trong bản WebView; bản native hiện diff gộp một cột.
- **Hỏi trước khi làm:** push (từ thanh công cụ, branch, tag hoặc tất cả tag), pull kiểu rebase, và checkout commit (detached), cherry-pick, revert từ đồ thị. Hộp thoại push cho biết đẩy lên đâu và bao nhiêu commit.
- Ô tìm lịch sử hiểu `author:tên` và `path:đoạn-đường-dẫn` (chỉ các commit sửa đường dẫn đó, trên mọi branch, không phân biệt hoa thường).
- Rê chuột lên branch để xem nó đi trước hoặc sau HEAD bao nhiêu commit.
- Ô **Lọc branch, tag…** phía trên các danh sách ở thanh bên thu hẹp branch, remote và tag.
- Hình bị thay đổi được hiện **trước** và **sau** trong diff. Hình còn nằm trong Git LFS thì báo là chưa được tải về.
- **Stage tất cả** hỏi trước khi còn file xung đột, vì stage sẽ đánh dấu chúng là đã giải quyết. **Bỏ stage tất cả** giữ nguyên lần merge đang làm dở. Bấm đúp file xung đột để mở trình gộp.
- Repository không đọc được thì hiện lỗi kèm nút **Thử lại**, không tải mãi.
- Nút bàn phím trên thanh công cụ liệt kê phím tắt. Trừ Ctrl+F, các phím này không chạy khi bạn đang gõ trong ô nhập.

  | Phím | Tác dụng |
  |---|---|
  | Ctrl+F | Tìm commit (`author:`, `path:`) |
  | F5 | Làm mới |
  | ↑ ↓ PgUp PgDn Home End | Chọn commit trong đồ thị |
  | Ctrl+bấm | So sánh commit được bấm với commit đang chọn |
  | Ctrl+Shift+U | Thay đổi chưa commit |
  | Ctrl+Shift+H | Đến commit HEAD |
  | Ctrl+Enter | Commit (khi đang gõ message) |
  | Ctrl+Shift+Enter | Commit & Push (khi đang gõ message) |
  | Ctrl+Shift+F | Fetch |
  | Ctrl+Shift+L | Pull (chỉ fast-forward) |
  | Ctrl+Shift+P | Push (hỏi trước) |
  | Ctrl+Shift+S | Stash (hỏi trước) |
  | Ctrl+B | Branch mới tại HEAD |
  | Ctrl+Shift+T | Tag mới tại HEAD |
  | Esc | Đóng khung xem / xoá ô tìm |

- Khi cửa sổ DevSuite được chọn lại, view tự làm mới.
- Hộp thoại branch, tag, remote và đổi tên kiểm tra tên ngay khi gõ (theo quy tắc của git, tên đã có, không bắt đầu bằng `-`) và ghi lý do ngay dưới ô.
- Đóng tab repository sẽ hỏi trước khi lệnh đang chạy hoặc trình gộp có phần chưa lưu.
- **Trình gộp:** với xung đột hiện tại, **Alt+1** lấy ours, **Alt+2** theirs, **Alt+3** cả hai, **Alt+4** cả hai với theirs trước; **Ctrl+S** lưu. Mỗi bên của xung đột có nút chép, **Bỏ chọn hết** để chọn lại từ đầu, và nút bàn phím liệt kê phím tắt. Nếu file bị sửa ở nơi khác sau khi mở, lưu sẽ hỏi trước.
- **Tự gộp N xung đột** trong trình gộp gộp từng dòng các xung đột mà hai bên giống nhau, một bên không đổi so với bản gốc, hoặc hai bên sửa các dòng khác nhau; phần còn lại để bạn chọn. **Ctrl+Y** (hoặc Ctrl+Shift+Z) làm lại lựa chọn vừa hoàn tác, nên hoàn tác không bao giờ làm mất phần sửa tay. Mỗi xung đột hiện dòng bắt đầu của nó trong file.
- **Tuỳ chọn diff:** số dòng ngữ cảnh (3, 10, 30 hoặc **Cả file**), bỏ qua khoảng trắng (cho diff không dùng để stage), và **Sao chép diff** để chép diff của file dạng patch. Lựa chọn được ghi nhớ.
- **Clone** gợi ý tên thư mục cả từ đường dẫn trên máy và URL kiểu `user@host:path`, và bị tắt kèm lý do khi thiếu URL, thư mục đích không tồn tại hoặc đã có thư mục không trống trùng tên. **Merge** từ menu branch hoặc remote sẽ hỏi trước.
- **Commit & Push** (nút cạnh Commit, hoặc **Ctrl+Shift+Enter** khi đang gõ message) commit rồi push lên upstream; nếu branch chưa có upstream thì push lên remote và đặt upstream. Message được xoá ngay khi commit xong. Nút bị tắt kèm lý do khi đang amend (sửa commit đã push cần force push).
- **Mở commit trên web** (menu của commit trong đồ thị, hoặc nút **Web** trong chi tiết commit) mở trang commit trên GitHub, GitLab, Bitbucket, Azure DevOps hoặc Gitea.
- Nút **Đến commit HEAD** (**Ctrl+Shift+H**) chọn commit HEAD trong đồ thị và xoá bộ lọc nếu đang lọc.
- Bản nháp commit message được giữ theo từng repository qua các lần khởi động lại (cả khi đóng tab).
- Khi khung hẹp, đồ thị bỏ dần cột tác giả, rồi ngày, rồi SHA (rê chuột để xem) thay vì vẽ đè lên làn branch; thanh công cụ dưới 720 px bỏ nút Terminal và Code. Vị trí cuộn của đồ thị được giữ theo từng tab repository. Đường dẫn dài được cắt từ đầu để giữ tên file (rê chuột để xem đủ).
- Repository dùng SHA-256 được hỗ trợ: tìm, so sánh, đến HEAD, hoàn tác và amend nhận id 64 ký tự. **Chạy lại** trong Review giữ các file đã tick là đã xem và file đang mở. Lịch sử file hoặc blame tải lỗi thì hiện lỗi kèm nút **Thử lại**.
- **Trình gộp, thêm:** **Alt+5** tự gộp xung đột đang chọn (khi hai bên sửa các dòng khác nhau). Mỗi bên tô màu các dòng nó đã đổi. **F8** (hoặc nút trên tab Kết quả) chọn dòng dấu xung đột kế tiếp trong kết quả. Khối `<<<<<<<` không đóng được tính là chưa giải quyết, nên file không thể lưu và đánh dấu đã giải quyết khi còn dấu xung đột; trình gộp nói rõ lý do và có nút mở tab Kết quả. Ctrl+S khi còn xung đột cho biết vì sao chưa lưu. Các từ bị đổi được đánh dấu bên trong dòng đã sửa. Khi file đã đổi trên đĩa, bạn có thể mở lại nó; các lựa chọn đã làm sẽ bị bỏ.

**Thêm trong bản native:** trong chi tiết commit, chuột phải vào một file để **Khôi phục file về bản này…** hoặc về bản trước commit; nội dung hiện tại bị ghi đè nên luôn hỏi trước. Có thể chỉ stash các file đã chọn, xem các vị trí trước đây của HEAD (reflog), và chỉ hiện đồ thị của nhánh hiện tại.

## 5. Terminal

Terminal thật trên Windows ConPTY: **cmd**, **PowerShell**, **PowerShell 7**, **Git Bash** và **WSL**, tuỳ cái nào đã cài.

- **+** mở tab mới, **⌄** chọn profile.
- Ctrl+Shift+T mở tab mới, Ctrl+Shift+W đóng tab. Ctrl+= và Ctrl+− đổi cỡ chữ.
- Bôi đen để copy. Dán bằng Ctrl+V hoặc chuột phải.
- **Tab SSH** mở từ công cụ Linux cũng nằm ở đây.
- **Trong bản native:** nhấp đúp vào tab để đổi tên. Chuột phải trong terminal để sao chép, dán, chọn tất cả, **sao chép đầu ra của lệnh cuối**, tìm, xoá màn hình và chia khung. Ctrl+0 đưa cỡ chữ về mặc định. Khi đã đóng tab cuối cùng, trang trống có nút để mở shell mới.
- **Đoạn lệnh đã lưu (bản native):** **Ctrl+Shift+P** (hoặc nút đoạn lệnh) mở danh sách. Lọc theo tên hoặc lệnh, chọn bằng ↑ / ↓ rồi Enter hoặc bấm chuột. Lệnh được dán vào dấu nhắc của tab đang mở thành một dòng và **không tự chạy**: bạn xem lại rồi tự nhấn Enter. Thêm, sửa, xoá (xoá có hỏi lại) ngay trong danh sách. Khung terminal của Code dùng chung danh sách này.
- **Gửi phím tới cả hai khung:** khi đang chia khung, bật mục này (menu của khung hoặc ô tick) thì phím gõ ở một nửa cũng được gửi sang nửa kia. Khi đang bật có thanh màu hổ phách cảnh báo, kèm nút tắt.
- **Màu tab:** menu tab cho tab một vạch màu, hoặc bỏ màu.
- Tab có chương trình phát chuông (BEL) mà bạn chưa xem lại sẽ có dấu báo.
- **Lưu output ra file…** (menu tab hoặc menu khung) lưu toàn bộ scrollback và màn hình ra file văn bản, tên mặc định `terminal-<tên tab>-<ngày>-<giờ>.txt`.
- Nút thông tin trên thanh tab liệt kê phím: Ctrl+Shift+T tab mới, Ctrl+Shift+W đóng, **Ctrl+Tab / Ctrl+Shift+Tab** tab sau / trước, Ctrl+= / Ctrl+- / Ctrl+0 cỡ chữ, Ctrl+Shift+F tìm, Ctrl+Shift+P đoạn lệnh, Ctrl+Shift+↑ / ↓ nhảy giữa các lệnh, Alt+Shift+D chia màn hình, Ctrl+bấm để mở link.
- **Đóng tab đang bận** (lệnh còn chạy, hoặc phiên SSH hay AI đang mở) sẽ hỏi trước và liệt kê thứ sẽ bị dừng.
- **Mở lại tab vừa đóng**, trong menu tab hoặc trên trang trống sau khi đóng tab cuối, mở lại tab vừa đóng với đúng shell, thư mục, tên và màu. Menu tab còn có **Nhân bản tab**, **Chuyển sang trái** / **Chuyển sang phải**, **Đóng các tab khác** và **Đóng các tab bên phải**.
- Khi cuộn lên, một nhãn cho biết đang cách cuối bao nhiêu dòng. Bấm vào, hoặc nhấn **Ctrl+Shift+End**, để về cuối.
- **AI agent:** các nút bên phải thanh tab mở **Claude Code**, **Codex**, **Gemini CLI**, **Copilot CLI**, **Qwen Code** hoặc **OpenCode** trong tab mới, tại thư mục của tab hiện tại (chuột phải vào nút để chọn thư mục khác). Nút mờ là CLI đó chưa cài: bấm vào sẽ mở tab PowerShell có sẵn lệnh cài (ví dụ `npm install -g @anthropic-ai/claude-code`) để bạn xem rồi bấm Enter. **↻** kiểm tra lại sau khi cài.
- **Chuột trong chương trình toàn màn hình:** chương trình cần chuột (vim với `mouse=a`, htop, lazygit, fzf) nhận được bấm, kéo và lăn chuột. Giữ **Shift** để bôi đen chữ như thường.
- Khi shell kết thúc, mã thoát được hiện ra; nhấn **Enter** trong khung hoặc bấm nút để chạy lại. Tab chạy lại giữ nguyên tên và màu.
- **Ctrl+Shift+Home / Ctrl+Shift+End** cuộn lên đầu / xuống cuối. Khi có nhiều tab, tiêu đề được cắt ngắn cho vừa thanh tab, rê chuột để xem đủ. Menu tab có **Sao chép đường dẫn thư mục** và **Mở thư mục trong Explorer**.
- **Ctrl+Alt+1 … Ctrl+Alt+8** tới tab tương ứng, **Ctrl+Alt+9** tới tab cuối. **Ctrl+lăn chuột** trên một khung đổi cỡ chữ.
- **Số dòng cuộn lại (tab mới)** trong menu ⌄ chọn 1 000, 5 000, 10 000 hoặc 20 000 dòng scrollback cho các tab mở sau đó (tab đang mở giữ số cũ).
- Lệnh chạy lâu kết thúc khi Terminal đang ẩn thì báo ngay, không chờ bạn quay lại. Đồng hồ của lệnh đang chạy nhảy mỗi giây (mỗi 30 giây khi đã quá một giờ); thời lượng từ một giờ trở lên ghi dạng `2h 02m`.
- **Shift+Delete** gửi phím Delete như thường (trước đây nó thoát nano hoặc bắt đầu tổ hợp Ctrl+X của bash).
- **Chia khung:** kéo thanh chia để đổi kích thước hai khung; **Alt+mũi tên** sang khung kia.
- **Thanh cuộn** đánh dấu các lệnh lỗi và các chỗ khớp khi tìm. **Esc** đóng thanh tìm. **Shift+bấm** nối dài vùng chọn.
- **Shift+Enter** xuống dòng mà không chạy lệnh (các AI agent; PowerShell chỉ khi console của Windows hỗ trợ).
- Tab chưa đổi tên hiện lệnh đang chạy hoặc thư mục.
- Khi cửa sổ hẹp (ví dụ tab đã tách ra cửa sổ riêng): các nút tìm, xoá, đoạn lệnh, chia khung và bảng phím được gộp vào một menu "Thao tác khác", nút AI agent gộp thành một chip, và các hộp thoại vừa cửa sổ.

**Thêm trong bản native:** lưu một lệnh đã chạy thành đoạn mẫu. Khi lệnh dài chạy xong mà DevSuite không ở phía trước, nút trên thanh tác vụ nháy (tắt được).

## 6. Lịch

Tab hiện **Google Calendar**, **Google Tasks** và **Google Keep** (ghi chú) ngay trong DevSuite. Chọn bằng các nút ở trên cùng.

- Lần đầu đăng nhập Google. Phiên đăng nhập được giữ lại, lần sau mở ra là đã đăng nhập.
- **Reload** tải lại trang, **Home** về trang đầu, **Open in window** mở trong cửa sổ riêng.
- Khi đang mở menu hoặc hộp thoại của DevSuite, trang tạm ẩn và hiện lại khi đóng.
- Ở chế độ trình duyệt (devsuite-web), tab hiện chế độ nhúng lịch của Google.

**Trong bản native:**

- Thanh trên cùng hiện ngày hôm nay kèm **ngày âm lịch** (tính ngay trên máy, theo múi giờ UTC+7). Bấm vào (hoặc nhấn **L**) để xem cả tháng với ngày dương và ngày âm. Bấm một ngày để xem ngày đó; bấm lần nữa, hoặc nhấn **Enter**, để mở nó trong Google Calendar. Phím mũi tên chọn ngày, PgUp / PgDn đổi tháng (Shift: đổi năm), Home về hôm nay.
- Ở trang Calendar có nút đổi kiểu xem (ngày, tuần, tháng, lịch biểu) và nút **Sự kiện mới**.
- Nút bàn phím liệt kê phím tắt. Khi DevSuite giữ bàn phím (bấm vào trang Google sẽ lấy mất bàn phím): **R** hoặc **F5** tải lại, **D / W / M / A** xem theo ngày, tuần, tháng, lịch biểu, **T** về hôm nay, **N** hoặc **C** tạo sự kiện mới. Ctrl+= / Ctrl+− / Ctrl+0 thu phóng trang cả khi trang đang giữ bàn phím. Bấm vào trang để gõ vào đó; khi ấy các phím tắt riêng của Google hoạt động.
- Khi cửa sổ hẹp, các nút chỉ còn biểu tượng.
- **Lịch vạn niên:** dưới lưới của bảng âm lịch, ngày đang chọn (hoặc hôm nay) hiện ngày dương, ngày âm, Can Chi, *tiết khí*, sáu *giờ hoàng đạo* kèm giờ, là *ngày hoàng đạo* hay *ngày hắc đạo*, và các ngày lễ; nút chép đưa tất cả vào clipboard. Danh sách **Sắp tới** đếm ngược tới bốn ngày lễ kế tiếp; bấm vào để xem ngày đó trên lưới. Lăn chuột hoặc vuốt touchpad lật từng tháng một, trong khoảng 1900–2100.
- **Ngày âm lịch đã lưu** (ngày giỗ, sinh nhật âm lịch): nút chuông trong khung ngày mở bộ chuyển đổi ở đúng ngày âm đó; đặt tên (ví dụ *Giỗ ông nội*) để được nhắc hằng năm. Lưu tối đa 100 ngày; nút bút chì sửa tên hoặc ngày. Ngày đã lưu có chấm trên lưới tháng, hiện trong tooltip và khung ngày, và được đếm ngược trong **Sắp tới** cùng các ngày lễ. Xoá phải bấm hai lần. **Xuất ngày âm lịch** ghi các ngày này trong 10 năm tới ra file `.ics` để nhập vào Google Calendar (Cài đặt › Nhập và xuất).
- Khung ngày còn hiện tuần ISO và khoảng cách tới hôm nay (*Hôm qua*, *N ngày trước*, *Còn N ngày*). Lăn chuột chỉ lật tháng khi ở trên lưới; khi cửa sổ đủ rộng, ngày lễ, bộ chuyển đổi và ngày đã lưu nằm ở cột thứ hai, nếu không thì mọi thứ dưới lưới cuộn bên trong bảng. Tháng nhuận được đánh dấu trên lưới.
- Ngày âm lịch đã lưu được xếp theo tháng và ngày âm lịch. **Sao chép danh sách** các năm tới bắt đầu bằng dòng tiêu đề cho biết đó là ngày âm lịch nào.

## 7. Mermaid

Trình vẽ sơ đồ: viết mã Mermaid bên trái, sơ đồ cập nhật ngay bên phải khi gõ.

- **Mẫu ▾** có flowchart, sequence, class, state, ER, Gantt, pie, mindmap, Git graph, timeline và kiến trúc.
- **Mới / Mở… / Lưu / Lưu thành…** làm việc với file `.mmd`. Ctrl+S để lưu.
- Zoom bằng **− / +**, Ctrl+lăn chuột, **Vừa** hoặc **1:1**. Kéo thanh chia để đổi kích thước hai khung.
- **Copy SVG**, **Xuất SVG** và **Xuất PNG** (độ phân giải 2×, nền theo giao diện).
- Lỗi cú pháp hiện dưới sơ đồ, sơ đồ đúng gần nhất vẫn được giữ.
- Sơ đồ Mermaid cũng hiện trong xem trước Markdown của Code. File `.mmd` từ Code hoặc OneDrive mở thẳng vào đây.
- **Trong bản native:** **Ctrl+F** / **Ctrl+H** mở thanh tìm trên editor (tô sáng kết quả, phân biệt hoa thường, kết quả trước / sau, thay, thay tất cả). Menu **file gần đây** liệt kê các file `.mmd` đã mở hoặc lưu. Editor và sơ đồ đặt cạnh nhau hoặc trên dưới, mỗi kiểu có thanh chia riêng. Thanh báo lỗi hiện dòng và cột; bấm vào để nhảy tới. Menu mẫu có ô lọc. Khi không gõ trong ô chữ, **+ / −** thu phóng, **0** vừa khung và **1** về kích thước thật. Menu Chia sẻ có **Copy mã Mermaid**.
- **Trước khi mất phần đang làm (bản native):** Mới, Mở, File gần đây, chọn mẫu, và mở file từ Code hay OneDrive đều hỏi trước khi file đang mở có phần chưa lưu (lưu, bỏ hoặc huỷ). Lưu đè lên file đã bị đổi trên đĩa sẽ hỏi ghi đè hay tải lại. **Thay tất cả** giữ văn bản cũ trong Lịch sử, và xoá Lịch sử có hỏi lại.
- **Thêm trong bản native:** **Ctrl+G** tới một dòng hoặc `dòng:cột`. Thả file `.mmd`, `.mermaid`, `.md` hoặc `.txt` vào editor để mở. Dòng trạng thái hiện dòng, cột và phần đang chọn, và các hình của dòng có con trỏ được viền lại trong sơ đồ. Mỗi dòng Lịch sử hiện số dòng thêm / bớt so với văn bản hiện tại; phiên bản đã ghim phải bỏ ghim mới xoá được, và Lịch sử giữ tối đa 8 MB. Khi file đang mở bị đổi trên đĩa mà không có gì chưa lưu, nó tự tải lại (văn bản cũ vẫn nằm trong Lịch sử). Alt+↑ / ↓ và Shift+Alt+↑ / ↓ (chuyển và nhân đôi dòng) giữ đúng kiểu xuống dòng Windows của file. Lúc khởi động, sơ đồ mẫu không bao giờ bị tính là phần sửa chưa lưu, nên Ctrl+S không ghi nó đè lên file đang mở.
- **Báo lỗi rõ hơn (bản native):** dấu ngoặc, dấu nháy, `|nhãn|` hoặc khối chưa đóng được báo kèm dòng và cột, và một nút thêm giúp phần còn thiếu.
- Khi cửa sổ hẹp hơn, các nút ít dùng chuyển vào menu **Thêm**; khi khung rất hẹp, editor nằm phía trên sơ đồ.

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

**Trong bản native:**

- Chuột phải vào server để **ghim** lên đầu danh sách, hoặc chép `user@host` hay lệnh `ssh`.
- **Chạy lệnh** hỏi lại trước, hiện đúng câu lệnh, khi lệnh có thể xoá, dừng, kill hoặc khởi động lại thứ gì đó (ví dụ `rm`, `systemctl stop`, `docker rm`).
- Dịch vụ có start, stop, restart, status và log. Muốn reload, enable hoặc disable, hãy dùng **Chạy lệnh**.
- Menu lệnh đã lưu / lịch sử có ô lọc. Dòng dưới kết quả cho biết lệnh chạy mất bao lâu và trên server nào.
- **F5** làm mới. **Ctrl+F** nhảy tới ô lọc của tab đang mở, hoặc ô tìm server.
- Chuột phải vào tiến trình để chép dòng lệnh hoặc PID của nó.
- Danh sách báo rõ khi không có gì khớp, và danh sách tải lỗi có nút thử lại.
- **Ctrl+1 … Ctrl+6** chuyển giữa các tab của server, và nút bàn phím trên thanh tiêu đề liệt kê mọi phím tắt. Esc xoá mọi ô lọc.
- Trong form server, **Ctrl+Enter** lưu và **Esc** huỷ; Ctrl+Enter cũng lưu trong ô sửa lệnh đã lưu. Cổng ngoài 1–65535 bị từ chối, và lỗi khi lưu hiện ngay trong form.
- Danh sách Docker có ô lọc theo tên, image hoặc ID (Ctrl+F), và mỗi container có nút chép ID.
- Nhiều thao tác đã xác nhận chạy cùng lúc được; mỗi dòng đang chạy ghi tên server. Xoá lệnh đã lưu hoặc xoá lịch sử phải bấm hai lần.
- User và host được kiểm tra trước khi mở cửa sổ SSH: chỉ nhận ký tự thường, nên server đã lưu không chèn được lệnh.
- Trong form server, dán `user@host:port` hoặc cả lệnh `ssh -p 2222 user@host` vào ô host: địa chỉ được tách thành host, user và cổng.
- Server không trả lời sẽ được tự thử lại, mỗi lần lỗi chờ lâu hơn (trang tổng quan cho biết khi nào). Đăng nhập sai thì **không** tự thử lại, vì sai nhiều lần có thể khiến server chặn máy của bạn.
- Nút **↻** trên dòng dưới kết quả chạy lại lệnh đó (chỉ trên server đã chạy nó). Tab Tiến trình hiện tổng của các tiến trình đang hiện. Xoá server thì lịch sử lệnh đã lưu của nó cũng bị xoá.
- Tab **Nhật ký**: log journal và Docker giới hạn được theo thời gian (**Mọi lúc**, **15 phút qua**, **1 giờ qua**, **6 giờ qua**, **24 giờ qua**); file log vẫn đọc theo số dòng. Mã màu ANSI được bỏ khỏi log và output lệnh, và mọi chỗ khớp bộ lọc được tô sáng.
- Tab **Tiến trình** có nút chép bảng đang hiện dạng TSV (dán vào Excel). Bảng tiến trình và dịch vụ cao hết khung.
- Trong danh sách server, các server cùng nhóm luôn nằm chung dưới một tiêu đề (server không có nhóm ở trên cùng). Server đang chọn bị xoá ở nơi khác thì không còn bị đọc ngầm. Output đã lưu mang tên của đúng lệnh đã chạy.
- Khi khung hẹp, dưới 640 px năm nút thao tác của dịch vụ gộp thành một menu, và danh sách Docker ẩn cột trạng thái (rê chuột để xem).
- Kiểm tra lệnh rủi ro bắt cả lệnh đứng sau `do`, `then`, `if`… và lệnh ghi vào `/dev/vd*`, `xvd*`, `hd*`, `mmcblk*`.
- **Cảnh báo ở trang tổng quan** là nút bấm: chúng mở trang giải thích (dịch vụ lỗi, container đã dừng, tiến trình tốn tài nguyên). Cảnh báo đầy ổ đĩa điền sẵn lệnh tìm thư mục lớn nhất mà không chạy.
- **Dừng chờ** thôi chờ một lệnh chạy lâu; lệnh có thể vẫn chạy tiếp trên server. Mỗi lệnh được chờ tối đa 10 phút.
- **F8** tạm dừng hoặc tiếp tục log, **Ctrl+S** lưu log hoặc kết quả lệnh ra file. Log không có quyền đọc sẽ có nút **Thử lại với sudo**.
- Mỗi container đang chạy có nút mở shell bên trong nó (`docker exec`).
- Form server hỏi trước khi bỏ các thay đổi chưa lưu.

**Thêm trong bản native:** reload, enable và disable dịch vụ trong menu "…"; đọc Docker bằng sudo khi tài khoản không có quyền; điền form server từ `~/.ssh/config`. Trước khi dừng một tiến trình, server kiểm tra lại PID vẫn là tiến trình trong danh sách.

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

**Trong bản native:**

- **Lọc theo loại** trên thanh công cụ: thư mục, ảnh, tài liệu, media, file nén hoặc code.
- **Sắp xếp theo loại** (phần mở rộng), từ lưới hoặc cột biểu tượng của danh sách. Cách sắp xếp được nhớ.
- Mỗi dấu **›** trên đường dẫn thả xuống danh sách thư mục cùng cấp, để nhảy ngang.
- Khi chọn từ hai mục trở lên, **thanh lựa chọn** có: mở các file, chép đường dẫn (Ctrl+Shift+C), luôn giữ trên máy, giải phóng dung lượng, dung lượng thư mục, đưa vào Thùng rác (hỏi trước) và bỏ chọn.
- Khi không chọn gì, khung chi tiết tổng hợp thư mục theo trạng thái đồng bộ và hiện dung lượng trống của ổ đĩa.
- **Đổi tên** (F2) chọn sẵn phần tên không gồm phần mở rộng, cảnh báo ngay khi gõ tên không hợp lệ hoặc tên Windows dành riêng, và hỏi lại khi đổi phần mở rộng. Tên không đổi thì không làm gì.
- Menu chuột phải có thêm **Mở bằng…** (hộp thoại của Windows) và **Chép tên**.
- **Cắt và dán:** Esc khi không chọn gì sẽ huỷ lệnh cắt đang chờ. Chép bất kỳ văn bản nào khác cũng kết thúc lệnh cắt, nên Ctrl+V sau đó không vô tình di chuyển các mục đã cắt. Dán bị từ chối khi có hai mục trùng tên, hoặc khi thư mục sẽ rơi vào chính nó.
- **Đi tới đường dẫn** (**Ctrl+L**, hoặc menu thêm): dán đường dẫn đầy đủ hoặc gõ tên thư mục con. Với file, thư mục chứa nó được mở và file được chọn sẵn. Chỉ đi tới được chỗ nằm trong OneDrive.
- Menu loại còn lọc theo trạng thái đồng bộ: chỉ trên mạng, có trên máy này, luôn giữ.
- **Thuộc tính…** (**Alt+Enter**, hoặc menu của mục) mở hộp thoại Thuộc tính của Windows.
- **Thư mục mới** gợi ý tên chưa dùng (*Thư mục mới (2)*). Đổi tên giữ đúng thư mục đã ghim, file gần đây và lệnh cắt đang chờ. F5 trên thư mục đã bị xoá hoặc đổi tên ở nơi khác sẽ mở thư mục cha gần nhất.
- Cột ngày sửa (*3 ngày trước*, *Hôm qua 09:12*) hiện ngày giờ chính xác khi rê chuột; thời gian không rõ để trống thay vì hiện 01/01/1970. Trong kết quả tìm, tên dài không còn che thư mục chứa nó.
- **Luôn giữ trên máy này** và **Giải phóng dung lượng** cho một thư mục áp dụng cho chính thư mục đó và mọi thứ bên trong, không còn đổi nhầm các mục trùng tên ở chỗ khác.

## 10. Arke (trình quản lý file)

[Arke](https://github.com/Koimsurai/Arke) là trình quản lý file nhanh cho Windows, viết bằng Rust và vẽ bằng GPU. Đây là chương trình riêng (giấy phép AGPL-3.0); DevSuite tìm, tải và hiển thị Arke ngay trong tab Arke.

- **Arke gắn trong tab:** trong bản desktop, mở tab sẽ khởi chạy Arke và gắn cửa sổ của nó vào tab. Nếu Arke đang chạy sẵn, DevSuite gắn chính cửa sổ đó. Thanh phía trên có **Open folder…** (mở thư mục), **Re-dock** (gắn lại nếu cửa sổ lệch chỗ), **Pop out** (trả Arke về cửa sổ thường, giữ nguyên các tab) và **Setup** (trang tải về và cài đặt bên dưới; **Back to Arke** để quay lại). Khi đóng DevSuite, Arke được trả lại thành cửa sổ thường. Ở chế độ trình duyệt, Arke mở trong cửa sổ riêng.

- **Tìm Arke:** DevSuite tìm theo thứ tự: file exe bạn đã chọn, thư mục tải về của DevSuite, bản đã cài (Settings › Apps), Scoop, rồi `PATH`. Thẻ trạng thái hiện phiên bản, nơi tìm thấy và đường dẫn exe.
- **Tải về:** chọn thư mục (mặc định `%LOCALAPPDATA%\DevSuite\tools\Arke`) rồi bấm **Tải và cài Arke**. DevSuite tải bản portable `arke-<phiên bản>.exe` mới nhất (x64 hoặc ARM64) từ GitHub Releases và so với mã SHA-256 được công bố trước khi lưu thành `arke.exe`. Thiếu mã hoặc mã không khớp thì file bị bỏ. Cùng nút này dùng để cập nhật bản đã tải; bản cài đặt và bản Scoop tự cập nhật.
- **Chọn exe khác…** dùng một `arke.exe` có sẵn.
- **Mở nhanh** liệt kê các thư mục cá nhân, thư mục Code gần đây, repository Git gần đây và OneDrive. Bấm vào để mở trong Arke đang gắn trong tab.
- **Bản native** không có trang thiết lập: hãy tải Arke hoặc chọn file exe trong bản WebView, rồi mở lại bản native để nó tìm thấy.
- **Mở trong Arke** còn có trong menu chuột phải của Explorer trong Code, OneDrive, danh sách thay đổi của Git, và nút **Arke** trên thanh công cụ Git. Với một file, Arke mở thư mục chứa file đó.

Arke chạy một cửa sổ cho mỗi người dùng: thư mục mở từ DevSuite thành tab mới trong cửa sổ đó.

## 11. Tiện ích (bản native)

Các tiện ích nhỏ cho lập trình viên, mỗi tiện ích một trang, nằm trên thanh bên của bản native. Danh sách bên trái chia trang theo nhóm:

| Nhóm | Trang |
|---|---|
| Lập trình | JSON, máy tính lập trình, định dạng mã, dữ liệu mẫu, mã hoá và hash, đổi đơn vị, thời gian và tạo mã (timestamp, cron, UUID, mật khẩu) |
| Văn bản | Xử lý văn bản, ký tự Unicode, kiểm tra regex, so sánh văn bản, Markdown, Bảng CSV |
| Hệ thống | Giám sát hệ thống, xem file log, biến môi trường và PATH, mạng (IP/CIDR, DNS, kiểm tra cổng) |
| Thiết kế | Màu sắc, ảnh, mã QR |
| Ghi chép | Hẹn giờ và Pomodoro, tra cứu nhanh, ghi chú và việc cần làm, đoạn mã |

- **Tìm trang:** gõ vào ô **Tìm tiện ích…** ở đầu danh sách. Tên và mô tả khớp cả tiếng Việt lẫn tiếng Anh, gõ có dấu hay không dấu đều được. ↑ / ↓ chuyển giữa các kết quả, Enter mở kết quả đầu tiên, Esc xoá ô tìm. **Ctrl+Shift+F** đưa con trỏ vào ô tìm. Kết quả được xếp theo độ khớp, và gõ liền không dấu (ví dụ `mahoa`) vẫn tìm ra. Từ liên quan cũng tìm được (`password`, `compare`, `decode`). Kết quả tìm hiện mô tả của từng trang; trong danh sách đầy đủ, rê chuột lên trang để đọc.
- **Ghim trang:** rê chuột lên một trang rồi bấm ngôi sao, hoặc chuột phải chọn **Ghim lên đầu**; trang đã ghim nằm trên cùng danh sách. Khi chưa chọn trang nào, trang tổng quan có chip lọc theo nhóm và các trang đã ghim ở đầu.
- **Ctrl+PageUp / Ctrl+PageDown** chuyển sang trang trước / sau.
- **Thu gọn danh sách:** nút menu ở góc trên bên phải thu danh sách lại chỉ còn biểu tượng. Khi cửa sổ hẹp, danh sách cũng tự thu gọn.
- Mỗi trang giữ nguyên công việc khi DevSuite đang chạy, và lưu cài đặt riêng vào `native-tb-<tên>.json` trong thư mục dữ liệu (ví dụ ghi chú, đoạn mã, màu đã lưu hay hẹn giờ).
- Vài phím tắt trên các trang: F3 / Shift+F3 kết quả kế tiếp / trước (regex, xem log), F7 / Shift+F7 thay đổi kế tiếp / trước (so sánh văn bản), Ctrl+Enter tạo dữ liệu (dữ liệu mẫu, thời gian) hoặc sao chép (đoạn mã), Ctrl+N ghi chú hoặc đoạn mã mới, Space / L / R để chạy/dừng, ghi vòng và đặt lại đồng hồ bấm giờ.
- Hẹn giờ vẫn chạy khi bạn dùng công cụ khác, và hiện thông báo khi hết giờ.
- Nhiều trang có biểu tượng bàn phím, rê chuột lên để xem phím tắt của trang.

### Các trang làm được gì

- **Markdown:** editor tô màu Markdown, thanh định dạng (tiêu đề, đậm, nghiêng, gạch ngang, mã, liên kết, trích dẫn, danh sách, danh sách việc, bảng, đường kẻ), xem trước trực tiếp với cuộn đồng bộ và thanh chia kéo được (nhấp đúp để đặt lại), khung mục lục nhảy cả hai bên, đếm từ / ký tự / dòng và thời gian đọc. Mở và lưu `.md`, xuất HTML, sao chép HTML. Bản nháp được giữ giữa các lần chạy. Phím: Ctrl+O mở, Ctrl+S lưu, Ctrl+Shift+S lưu thành, Ctrl+Shift+C sao chép HTML, Ctrl+B / Ctrl+I đậm / nghiêng, Ctrl+E mã, Ctrl+K liên kết, Ctrl+Shift+X gạch ngang, Ctrl+Shift+8 danh sách, Ctrl+Shift+L danh sách việc. **Enter** nối tiếp dòng gạch đầu dòng, đánh số, việc cần làm hoặc trích dẫn (Enter trên mục trống thì kết thúc danh sách); **Tab / Shift+Tab** lùi vào / lùi ra mục danh sách; nút **H** chọn tiêu đề cấp 1–6 hoặc chữ thường. Bấm ô tick trong xem trước để tick trong mã nguồn. Dán URL lên chữ đang chọn sẽ tạo liên kết. Thả file `.md` vào để mở, hoặc thả ảnh để chèn liên kết tới ảnh. Liên kết tới file `.md` khác trong xem trước sẽ mở file đó. **Ctrl+Enter** đánh dấu xong / chưa xong ô việc của các dòng đang chọn (biến chúng thành việc trước nếu chưa phải), **Enter** sau ```` ``` ```` mở khối mã sẽ tự thêm ```` ``` ```` đóng khối, và **Alt+Shift+↑ / ↓** nhân đôi các dòng đang chọn. Gõ `*` `_` `` ` `` `~` `"` `(` hoặc `[` khi đang chọn chữ sẽ bọc chữ đó lại (gõ `*` hai lần: đậm). **Kiểm tra liên kết**, nằm trong menu **Công cụ** cùng cuộn đồng bộ và mục tiêu số từ, liệt kê liên kết tới tiêu đề không có và tới file, ảnh trên máy không tồn tại; bấm một dòng để chọn liên kết đó trong editor. Kiểu xuống dòng Windows được giữ. Khi file đang mở bị chương trình khác sửa, một thanh cho chọn **Giữ bản đang soạn** hoặc **Tải lại** (có hỏi trước), và lưu đè lên file như vậy cũng hỏi trước. Chuột phải vào một tiêu đề trong khung mục lục để chép liên kết `[tiêu đề](#neo)` tới nó. Ảnh `file://` trỏ tới máy khác (`file://server/…`) không được tải, để thông tin đăng nhập Windows không bị gửi đi; `file://C:/…` vẫn dùng được. Menu **Chèn** thêm ảnh từ máy, bảng, trích dẫn, khối ghi chú, khối mã và chú thích cuối trang. **Ảnh chụp màn hình dán vào** được lưu trong thư mục `images` cạnh tài liệu, nên hãy lưu tài liệu trước. Phần xem trước hiện khối ghi chú (`> [!NOTE]`, có tiêu đề hoặc gập được) và `==tô sáng==`, và báo khi thiếu ảnh. Menu **Xuất** có HTML, bản để in và lưu thành file khác.
- **JSON:** tab **So sánh** đối chiếu tài liệu với một tài liệu thứ hai theo đường dẫn (object theo key, mảng theo chỉ số, `1` bằng `1.0`), có ô lọc, chép báo cáo và hiện trong cây. **Sửa JSON** sửa chú thích, nháy đơn hoặc nháy cong, key không có nháy, thiếu hoặc thừa dấu phẩy, `True` / `None` / `NaN`, số kiểu `+1`, `.5`, `0x1F`, và ngoặc chưa đóng. Còn sinh struct Go và JSON Schema, chép đường dẫn dạng JavaScript hoặc Python. **Ctrl+F** tìm key và giá trị trong cây (Enter / Shift+Enter đi qua các kết quả, Esc xoá). Ctrl+O mở file, Ctrl+S lưu, và code đã sinh có nút **Lưu…**. Dòng rất dài và file lớn được đưa vào trình xem chỉ đọc để trang không bị đơ. **Gộp thành mảng** biến JSON Lines / NDJSON (hoặc nhiều tài liệu JSON nối nhau) thành một mảng, còn **Mảng → JSON Lines** làm ngược lại (cả hai nằm trong **Biến đổi** và hoàn tác được). Đường dẫn tại con trỏ được hiện ra; bấm vào để chép. Lát cắt JSONPath nhận bước nhảy (`[::2]`, `[::-1]`). Sửa JSON còn sửa ký tự thoát (`\x41`, `\` lẻ, ký tự điều khiển) và dấu ngăn chữ số (`1_000`). Dòng trong cây và trong kết quả truy vấn có **Hiện trong ô soạn thảo** để đặt con trỏ editor vào đúng nút đó. **Hoàn tác** và **Làm lại** đi qua tối đa 20 bước, và ô vừa xoá trống lấy lại được. **Mở chuỗi JSON lồng** (trong **Biến đổi**, hoàn tác được) thay các chuỗi chứa object hoặc mảng JSON bằng chính giá trị đó, ở mọi cấp. Phần sinh code xuất được YAML. Schema đệ quy kiểm tra được tài liệu sâu hơn 32 cấp. Khi khung hẹp, thanh chia giữa hai khung xếp chồng kéo được. Khi xuất CSV, **Bảng lấy từ** chọn mảng mà mỗi phần tử thành một dòng (mặc định là mảng object dài nhất). Ô truy vấn gợi ý ví dụ lấy từ tài liệu và khoá tiếp theo; **Tab** chọn khoá đầu tiên. Mở được file UTF-16.
- **Regex:** tab **Từng dòng** thử từng dòng (có chứa kết quả khớp, hoặc khớp cả dòng), lọc, và chép các dòng khớp hoặc không khớp. Menu chép cho code tìm tất cả bằng JavaScript, Python, Go, Java, C# và PHP. **Mẫu đã lưu** giữ cả cờ, mẫu thay thế, ca kiểm thử và văn bản thử (20 KB đầu); lưu trùng tên thì ghi đè. Một nút lấy kết quả Thay làm văn bản thử mới, có hoàn tác, và xoá văn bản thử cũng hoàn tác được. Chế độ Thay có kiểu xuất **Liệt kê**: mỗi kết quả một dòng, dựng theo chuỗi thay thế (để trống = cả kết quả). **Mẫu dùng gần đây** (nút lịch sử) giữ các mẫu hợp lệ bạn đã dùng, và một nút chèn đoạn đang bôi đen trong văn bản thử vào mẫu, các ký tự đặc biệt đã được thoát. **Hoàn tác nạp mẫu** trả lại những gì mẫu vừa nạp đã thay. Lần tìm kéo dài hiện thời gian và nút **Dừng tìm**. Khi không có kết quả, trang cho biết bật cờ nào thì sẽ có và có nút bật cờ đó. Bấm một dòng trong danh sách từng dòng để tới dòng đó trong văn bản.
- **Máy tính lập trình:** biến (`x = 5`, có danh sách, bấm để dùng), `gcd`, `lcm`, `exp`, `hypot`, danh sách hàm và hằng để chèn, và tab **IEEE-754** (f32 / f64, các bit tô màu theo trường và bấm được, giá trị thập phân chính xác, số liền kề, ULP). Xoá lịch sử hoặc biến có hỏi lại. Alt+1 … Alt+6 chuyển tab. Thêm hàm: `n!` đặt sau số, `fact`, `ncr`, `npr`, `cbrt`, `log2`, `trunc`, `sign`, `asin`, `acos`, `atan`, `atan2`, `deg`, `rad`, `popcnt`, và `rol` / `ror(x, n[, bits])`, kèm nút RoL / RoR trên lưới bit. Các đại lượng được cộng dồn: `1h 30min`, `1d 2h 3m 4.5s`, `5 MB 300 KB` (`m` sau giờ được hiểu là phút). Mỗi dòng lịch sử có nút chép khi rê chuột. Ngoặc lồng sâu quá 64 tầng sẽ báo lỗi. Bảng giá trị có dòng **Dạng ký tự**: các byte theo ASCII và ký tự Unicode có mã bằng giá trị đó. Nút **Sao chép cả lịch sử** chép mỗi dòng `biểu thức = kết quả`; khi có hơn 6 mục, lịch sử có ô lọc. Dòng đang gõ, `ans` và các ô của phần đổi đơn vị và phần trăm được giữ qua lần khởi động lại. Chép kết quả có đơn vị lấy giá trị đầy đủ (`1.536 KB`, không phải `1.54 KB` đang hiện). Khi cửa sổ hẹp, thanh tab cuộn ngang. **Phần trăm:** `200 + 10%` là 220 và `10% of 200` là 20. `round(x, n)` làm tròn tới n chữ số lẻ, `log(x, cơ số)` nhận cơ số, và dấu `=` ở cuối được chấp nhận. Tab dung lượng và thời gian đọc được đơn vị và phép cộng (`1.5 GB + 300 MB`, `1h 30m`).
- **Mã hoá & Hash:** kiểm tra chữ ký JWT HS256 / HS384 / HS512 bằng secret bạn nhập (chỉ giữ trong bộ nhớ), HMAC với MD5, SHA-1, SHA-256, SHA-384 hoặc SHA-512 kèm so sánh MAC, xem ảnh khi Base64 giải ra là ảnh, và tách URL thành các phần kèm bảng query. Ctrl+O mở file, Ctrl+Shift+C chép kết quả. Hash có thêm SHA-384, CRC-32 và dòng **SRI** (giá trị `integrity` cho thẻ `<script>`); ô so sánh nhận chuỗi `sha256-` / `sha384-` / `sha512-`. Thả file vào sẽ chuyển sang hash file. **Sao chép tất cả** chép mọi hash, mỗi dòng `THUẬT TOÁN: hex`; Ctrl+Shift+C chép SHA-256 hoặc hash đang khớp. Mã hoá Base64 xuất được URL `data:<kiểu MIME>;base64,…`. Hash văn bản và HMAC chọn kiểu xuống dòng (Giữ nguyên / LF / CRLF) để hash của văn bản khớp với hash của file. Các chế độ văn bản mở được file văn bản vào ô đầu vào (Ctrl+O, nút thư mục hoặc kéo thả; UTF-8 hoặc UTF-16 có BOM, tối đa 10 MB). Dữ liệu giải mã xem được dạng văn bản hoặc hex; **Chép hex** chép dữ liệu nhị phân, và kết quả lưu được ra file. Đọc được chữ UTF-16 (như `powershell -EncodedCommand`). Ô so sánh nhận header chữ ký webhook (`sha256=…`, `t=…,v1=…`) và cả một file `SHA256SUMS`. Khoá HMAC nhập được dạng Base64.
- **Thời gian & Tạo mã:** đồng hồ thế giới cho các thành phố bạn chọn (có giờ mùa hè, ở thời điểm hiện tại hoặc thời điểm đã gõ), nhập kiểu tương đối hoặc viết chữ (`3 days ago`, `hôm qua`, `+2h`, `14:30`, `1 May 2024`, thời gian trong log nginx), tuần ISO, số ngày làm việc trừ ngày lễ Việt Nam (gồm Tết âm lịch và Giỗ Tổ Hùng Vương) kèm danh sách ngày lễ, và 5 / 10 / 20 / 50 lần chạy cron kế tiếp. **Thêm thành phố…** mở ô tìm theo tên (có dấu hay không dấu) hoặc múi giờ (`+7`, `UTC+5:30`); Enter thêm kết quả đầu tiên. Đồng hồ thế giới có nút chép tất cả, và bấm một giờ trong bảng hẹn họp sẽ chép giờ đó cho mọi thành phố. Phần chuyển đổi có thêm ngày Excel, tick .NET và FILETIME của Windows. Còn đọc được `@1700000000`, thẻ Discord `<t:…:R>`, chuỗi `Date.toString()` của JavaScript và thời gian trong log có mili giây sau dấu phẩy, và hiện ngày kiểu HTTP (RFC 7231) cùng timestamp Discord. Một con số trơn được hiện theo cả giây, mili giây, micro giây và nano giây; bấm một dòng để đọc số theo đơn vị đó. **Bây giờ** và xoá ô chuyển đổi đưa đơn vị về mặc định. Khoảng thời gian nhận số thập phân (`1.5h`, `PT1.5S`). Dán được cả dòng crontab, phần lệnh được giữ lại. Số ngày làm việc có thể **Tính cả ngày cuối**. Đọc được thời gian nằm trong dấu nháy hoặc ngoặc, và `2:30 pm`.
- **Xử lý văn bản:** ngắt dòng ở N cột, lọc dòng trùng và đếm số lần trùng (tuỳ chọn không phân biệt hoa thường), giữ hoặc bỏ các dòng khớp từ tìm, và thống kê (số từ khác nhau, độ dài từ trung bình, dòng dài nhất, 10 từ dùng nhiều nhất). **Gộp khoảng trắng** biến các chuỗi dấu cách và tab thành một dấu cách. Thả file văn bản vào trang để nạp. Công cụ dòng giữ kiểu xuống dòng Windows. Tìm có chế độ **Trích chỗ khớp** cùng các mẫu có sẵn (email, URL, số, IPv4, SĐT, ngày). Xoá, chèn mẫu, đảo, thả file và đổi danh sách A/B đều hoàn tác được (bấm lần nữa để làm lại). Ctrl+Shift+S (dùng kết quả làm đầu vào) không còn thay đầu vào bằng kết quả trống hoặc lỗi. Đầu vào lớn được đếm ngoài luồng giao diện. Khi bật **Không phân biệt hoa/thường và khoảng trắng đầu/cuối**, lọc trùng, đếm trùng và so sánh danh sách coi chữ dựng sẵn (NFC) và chữ tổ hợp (NFD) là một; số từ khác nhau và các từ dùng nhiều nhất cũng đếm hai cách viết này một lần. Các chỗ khớp trích ra có thể chỉ liệt kê mỗi kết quả một lần. Trong chuỗi thay của regex dùng được `\n`, `\t` và `$1`. Mỗi công cụ có ví dụ riêng phù hợp với nó.
- **So sánh văn bản:** chép patch của riêng một thay đổi (chọn bằng F7), tải lại file từ đĩa (F5, hỏi lại nếu đã sửa). Phím: F7 / Shift+F7 hoặc Alt+↓ / Alt+↑ thay đổi kế / trước, Ctrl+F tìm trong hai văn bản, Ctrl+Shift+C chép patch, Ctrl+S lưu file đã sửa (nếu không có file nào được sửa thì lưu patch), Ctrl+Shift+V dán bộ nhớ tạm vào bên còn trống, Shift+lăn chuột để cuộn ngang. **Alt+← / Alt+→** (hoặc mũi tên trên thanh công cụ) chép thay đổi đang chọn sang bên trái hoặc phải, và file đã mở rồi sửa có thể lưu lại (đánh dấu •). Mở được file UTF-16. Xoá, dán và mở file giữ văn bản cũ thành một bước hoàn tác (nút hoàn tác / làm lại), và khi đang so sánh, **Ctrl+Z / Ctrl+Y** lùi và tiến qua mọi lần chép thay đổi. Bấm vào dòng thay đổi để chọn thay đổi đó; chuột phải để chép một dòng, chép thay đổi sang bên kia hoặc chép patch của nó. Menu **Tuỳ chọn** gồm những gì được bỏ qua, cách tô phần khác, thu gọn đoạn giống nhau và **Hiện dấu cách và tab**. Hai văn bản chỉ khác kiểu xuống dòng được báo rõ là như vậy. Lưu đè lên file đã bị chương trình khác sửa sẽ hỏi trước.
- **Ký tự Unicode:** một chữ số hex đơn tự tra chính nó (`a` là chữ a, không phải U+000A); danh sách byte là UTF-8 hợp lệ và danh sách đơn vị UTF-16 có cặp surrogate được giải ra ký tự. Chuột phải vào một ký tự trong bảng để xoá mọi lần xuất hiện của nó khỏi văn bản (hoàn tác được). **Sao chép tất cả** chép mọi cách viết của ký tự, mỗi dòng `tên<Tab>giá trị`; giá trị dài chỉ hiện phần đầu, nút chép vẫn lấy đủ. Tab độ dài liệt kê tối đa 12 code point cho mỗi ký tự nhìn thấy (phần còn lại ghi `+N`), nên một cụm ký tự zalgo rất lớn không còn làm đơ trang. Phần tra cứu giữ các ký tự dùng gần đây, và **Enter** mở kết quả đầu tiên khi tìm theo tên.
- **Ghi chú:** thẻ (chip trong editor và trong danh sách, gõ `#thẻ` trong ô tìm), xuất ghi chú ra `.md`. Phím: Ctrl+N ghi chú mới, Ctrl+F tìm, Ctrl+E chuyển Soạn / Xem, Ctrl+Shift+P ghim / bỏ ghim, Ctrl+Shift+S xuất. Đổi tên ghi chú sẽ sửa các liên kết `[[tên cũ]]` trong ghi chú khác. Từng mục trong thùng rác xoá vĩnh viễn được (có hỏi lại). Editor hiện số từ. **Ctrl+D** (hoặc menu) nhân bản ghi chú. Khi đang tìm, danh sách hiện dòng khớp của từng ghi chú. Khi soạn, **Enter** nối tiếp danh sách, danh sách việc và trích dẫn, **Ctrl+B / Ctrl+I** in đậm / in nghiêng phần đang chọn. Ghi chú mới tạo khi đang lọc theo thẻ sẽ mang thẻ đó. Ghi chú có tiêu đề trùng tên thiết bị của Windows (*Con*, *Nul*, *Aux*, *Prn*, *COM1*…) vẫn xuất được: tên file được thêm `_`. Thanh hoàn tác ở lại khi con trỏ còn trên nó. **↑ / ↓** chọn ghi chú trước / sau. Chế độ Xem hiện được bảng. Ghi chú bị xoá trống sẽ vào thùng rác cùng nội dung trước đó. Nếu không đọc được tệp ghi chú, trang cho thử lại hoặc **Bắt đầu sổ mới**; tệp cũ được chép ra một bản sao trước lần lưu đầu tiên.
- **Đoạn mã:** thư mục lồng nhau có chip lọc, chấm màu theo ngôn ngữ, và tab stop đánh số `${1:text}` được hỏi theo thứ tự trong form điền. Gắn sao đoạn mã yêu thích (Ctrl+Shift+S hoặc nút sao) và chỉ hiện chúng bằng chip **★ Yêu thích**. Mỗi dòng có menu chuột phải, và **Delete** xoá đoạn mã đang chọn (có hỏi lại). Form điền chuyển sang ô kế bằng **Enter**, và **Ctrl+Enter** để chép. Mỗi nhóm bộ lọc nằm trên một hàng; **+N** hiện phần còn lại.
- **Giám sát hệ thống:** thanh nhỏ cho từng nhân CPU, biểu đồ tốc độ mạng và ổ đĩa, cây tiến trình gập mở được. Cách sắp xếp, kiểu xem và tab được nhớ. Phím: Ctrl+F tìm tiến trình, ↑ / ↓ chọn dòng, ← / → thu gọn / mở nhánh, Delete dừng tiến trình đang chọn (có hỏi lại). Tab **Khởi động** chỉ đọc liệt kê các ứng dụng chạy cùng Windows (Run, RunOnce và thư mục Startup): Ctrl+F tìm, Ctrl+C chép lệnh, F5 tải lại. Bật hoặc tắt chúng trong Windows Settings. Danh sách **Theo ứng dụng** cộng dồn các tiến trình của cùng một chương trình (Chrome, VS Code, Node); bấm vào để lọc danh sách tiến trình theo tên đó. Cổng đang nghe mà trình duyệt mở được có nút mở nó (ví dụ `http://localhost:3000`). Rê chuột lên tên tiến trình để xem nó đã chạy bao lâu (hộp thoại dừng tiến trình cũng ghi điều này). Delete chỉ dừng tiến trình đang hiện trong danh sách. Khi cửa sổ hẹp, nút tạm dừng / chạy thay cho công tắc Auto. **F5** làm mới mọi tab.
- **Xem file log:** nhiều file thành các thẻ, dấu trang theo từng file (chấm ở lề và vạch trên thanh cuộn), quy tắc tô màu đã lưu (regex → màu), và xuất các dòng đang hiện ra file mới. Phím: Ctrl+O mở, Ctrl+W đóng thẻ, Ctrl+Tab / Ctrl+Shift+Tab chuyển thẻ, Ctrl+F lọc, F3 / Shift+F3 kết quả kế / trước, Ctrl+G tới dòng, Ctrl+F2 đánh dấu dòng, F2 / Shift+F2 dấu trang kế / trước, Ctrl+C chép chữ hoặc dòng đã chọn, Ctrl+A chọn hết, Enter mở / gập JSON, Ctrl+Home / Ctrl+End đầu / cuối, Ctrl+Shift+S xuất. **Khoảng thời gian** (**Từ thời điểm…** / **Đến…**; nhận ISO 8601, Apache, syslog hoặc giờ thường) chỉ giữ các dòng có thời điểm nằm trong khoảng đó, và **biểu đồ** cho thấy số dòng theo mức log theo thời gian: bấm một cột để lọc theo khoảng đó, Shift+bấm để nới rộng khoảng. Ô **Loại trừ…** ẩn các dòng khớp với nó (văn bản, hoặc regex khi bật `.*`; Esc để xoá). Chuột phải vào một dòng để lọc từ hoặc đến thời điểm của dòng đó, hoặc (khi đang lọc) **Xem dòng này trong toàn bộ file**. **Bộ lọc đã dùng** giữ 20 chuỗi lọc gần nhất kèm công tắc regex. Một nút mở thư mục chứa file. Thanh trạng thái hiện khoảng thời gian của vùng chọn nhiều dòng. Giờ không kèm ngày lấy ngày của mốc thời gian phía trước, và sang ngày hôm sau khi giờ đó sớm hơn mốc trước hơn nửa ngày (log chỉ ghi ngày một lần rồi chạy qua nửa đêm). Xoá mọi dấu trang phải bấm hai lần. Ở chế độ chỉ hiện dòng khớp, nhãn *N dòng mới* chỉ đếm các dòng khớp mới. Ctrl+End trên màn hình trống (file trống, chưa có dòng khớp) bật chế độ theo dõi. Dòng khớp cuối cùng đang được ghi dở cũng có các dòng ngữ cảnh phía trên nó. Kéo trong một dòng, hoặc bấm đúp một từ, để **chọn chữ**; menu của dòng cho chép, lọc theo, loại trừ hoặc tô màu phần đó. Dòng access log của nginx và Apache có mức log theo mã trạng thái (5xx là lỗi, 4xx là cảnh báo). Dòng JSON lấy thời gian từ trường thời gian của nó, kể cả Unix time. Chỉ xuất được khi đã đọc và lọc xong file, để không thiếu dòng.
- **Biến môi trường:** **trình sửa PATH của người dùng** làm trên bản nháp: đổi thứ tự (Alt+↑ / Alt+↓), thêm, bỏ (Delete), bỏ thư mục trùng và thư mục không tồn tại. Chưa ghi gì cho tới khi bạn xem lại thay đổi và xác nhận; giá trị cũ được sao lưu trước, và chỉ PATH của người dùng bị sửa. Chép biến dạng PowerShell, cmd hoặc bash, lọc PATH (Ctrl+F). **PATH hệ thống** được hiện ở chế độ chỉ đọc. **Xuất .env…** lưu biến của người dùng ra file `.env` (chỉ kèm giá trị bí mật khi bạn tick). **Nhập .env…** cho xem những gì sẽ được thêm hoặc đổi và chỉ ghi các dòng được tick, sau khi sao lưu đúng các dòng đó. Biến có thể đổi cách chương trình khởi chạy (`NODE_OPTIONS`, `LD_PRELOAD`, `GIT_SSH`…) mặc định không tick, kèm cảnh báo. Một nút lọc chỉ hiện các biến có giá trị trỏ tới thư mục hoặc file không còn tồn tại (ví dụ `JAVA_HOME` của bản JDK đã gỡ). Danh sách công cụ có **Sao chép báo cáo** (mỗi công cụ một dòng: phiên bản và đường dẫn) và nút cho từng công cụ để tìm mọi bản trong PATH ở thẻ **Tìm lệnh**. File `.env` do Windows PowerShell 5.1 lưu (UTF-16) nhập được, `PWD` / `OLDPWD` không bị che như giá trị bí mật, và chỉ giữ 10 bản sao lưu PATH mới nhất. Đóng bản nháp PATH đã sửa phải bấm hai lần. Chuột phải vào một biến để mở menu của nó, ví dụ chép `TÊN=giá trị`.
- **Màu sắc:** thang 50–950, thẻ xuất (thang màu, phối màu, màu đã lưu hoặc bảng màu đã lưu) dạng CSS, SCSS, Tailwind hoặc JSON, để chép hoặc lưu ra file, và **bảng màu có tên**. Xoá bảng màu hoặc xoá hết có hỏi lại. **Nhập từ văn bản…** tìm mọi giá trị hex, rgb, hsl, hsv và oklch trong CSS, SCSS, Tailwind hoặc JSON được dán vào, để lưu thành bảng màu hoặc màu đã lưu. Khi không gõ trong ô chữ: Ctrl+V dán màu, Ctrl+Shift+C chép mã hex, Ctrl+Shift+S lưu màu. Thẻ tương phản hiện chỉ số **APCA** (Lc) cạnh tỉ lệ WCAG. Mã màu có thêm Android (`#AARRGGBB`), Flutter / Compose (`Color(0x…)`) và SwiftUI, và dán được `0xAARRGGBB`. Dòng mã **GLSL** (`vec3` / `vec4`, các kênh từ 0 đến 1) cũng dán ngược vào được. Xoá một bảng màu, một màu đã lưu hoặc xoá hết màu đã lưu đều có nút **Hoàn tác**, và **Ctrl+Z** hoàn tác lần xoá gần nhất. **Nhập từ văn bản…** còn đọc `Color(0xAARRGGBB)`, `vec3()` / `vec4()` và `hsb()`. Nút bị tắt (hút màu ngoài Windows, giới hạn điểm màu, giới hạn bảng màu) cho biết lý do khi rê chuột. H, S, V và alpha gõ được bằng số. Bảng màu đổi tên được, và thêm hoặc bỏ màu được (tối đa 64 màu).
- **Ảnh:** tab **Thông tin** (máy ảnh, ống kính, ngày, phơi sáng, khẩu độ, ISO, tiêu cự, GPS, tác giả, bản quyền, ICC profile; chép tất cả), dung lượng dự kiến ở tab Xuất, và tab **Hàng loạt** đổi nhiều file (chọn hoặc kéo thả) sang PNG, JPEG, WebP, BMP, GIF hoặc ICO, có chất lượng và giới hạn cạnh dài nhất, có tiến độ và nút Dừng. Không bao giờ ghi đè file có sẵn (`tên-2.ext`). Làm lại bằng Ctrl+Y hoặc Ctrl+Shift+Z; Ctrl+Shift+C chép ảnh. Tab hàng loạt liệt kê mọi file bị lỗi. Kéo trên ảnh xem trước để chọn vùng cắt. Sau đó kéo bên trong vùng để dời, kéo cạnh hoặc góc để đổi cỡ; **Shift+kéo** vẽ vùng mới, **Enter** cắt và **Esc** bỏ vùng. Cũng có thể chọn **Tỉ lệ…** để lấy vùng lớn nhất theo tỉ lệ đó ở giữa ảnh. **R / Shift+R** xoay phải / trái. Khi lưu, phần mở rộng đúng được thêm vào và không bao giờ thay file khác mà không hỏi. Cài đặt xuất được giữ lại. Lưu hoặc chép khi chỉnh màu chưa áp dụng sẽ báo là chưa có trong ảnh. Khi đang có câu hỏi ghi đè, favicon hoặc thay ảnh, phím tắt (Ctrl+Z, R, Ctrl+S…) không chạy, nên ảnh sắp lưu không bị đổi sau lưng hộp thoại. Mở ảnh khác khi còn phần sửa chưa lưu có nút **Lưu rồi mở…**.
- **Mã QR:** **đọc** mã QR từ ảnh (Ctrl+O, kéo thả, hoặc dán bằng Ctrl+V), chế độ **hàng loạt** lưu mỗi dòng thành một mã vào thư mục dạng PNG hoặc SVG, **logo** ở giữa (PNG, clipboard hoặc SVG; mức sửa lỗi chuyển lên H), và nhãn cho biết mã đọc lại có đúng không. **Copy mã SVG** đưa mã SVG vào clipboard. Mật khẩu Wi-Fi và mã `otpauth://` không bao giờ được giữ trong lịch sử. Dòng hàng loạt có thể gồm hai cột (tên file, Tab, nội dung; dán từ Excel) để đặt tên cho từng file, và **Nhập từ file…** thêm các dòng của file `.txt`, `.csv` hoặc `.tsv`. Lưu PNG / SVG gợi ý tên theo nội dung (ví dụ `qr-example-com.png`), không bao giờ theo dữ liệu bí mật. Đọc mã QR nhận cả file SVG / SVGZ (như các SVG trang này lưu), và phần trong suốt của ảnh được coi là nền trắng, nên mã đen trên PNG trong suốt đọc được (cả ở **Tìm mã QR** của trang Ảnh). Trong chế độ hàng loạt có thể xem lần lượt từng mã, và file văn bản hoặc CSV thả vào được thêm vào danh sách. Liên kết đọc được có nút **Mở liên kết**.
- **Định dạng mã:** **Nhận dạng** (Ctrl+Shift+F) chọn chế độ theo nội dung đầu vào. Sau khi Ví dụ, Xoá, Đảo hoặc mở file thay mất đầu vào, **Hoàn tác** (Ctrl+Z khi không ở trong editor) lấy lại nó. Thả file vào trang để mở. **Tự nhận dạng khi dán** (bật sẵn) chọn chế độ khi bạn dán vào ô đầu vào trống. YAML → JSON đọc nhiều tài liệu `---` thành một mảng, và **Mảng → nhiều tài liệu (---)** ghi mảng gốc thành mỗi phần tử một tài liệu YAML. Tiêu đề ô kết quả hiện kích thước thay đổi. Nút bị tắt có giải thích khi rê chuột. **Alt+Z** (nút **Ngắt dòng**) bật / tắt ngắt dòng dài cho cả hai ô, được lưu cùng tuỳ chọn. Mở được file UTF-16 có BOM (ví dụ script của SSMS). SQL: chú thích `--` sau dấu phẩy, sau SELECT / SET / VALUES hoặc sau `(` của CREATE TABLE ở nguyên dòng của nó; mảng PostgreSQL (`a[1]`, `ARRAY['a', 'b']`, `a[1:2]`) không bị chèn dấu cách hay ngắt dòng. HTML chỉ ngắt dòng ở dấu cách có sẵn, không thêm chữ. Nút file và nút văn bản nằm ở đầu mỗi ô, và tuỳ chọn không đủ chỗ chuyển vào một menu. Thủ tục SQL (`BEGIN`, `IF`, `LOOP`, `CASE`) được thụt lề, còn `DELIMITER`, `GO` và dữ liệu `COPY` được giữ nguyên. YAML → JSON đọc được neo, tham chiếu và phép gộp `<<`.
- **Dữ liệu mẫu:** cột **Mẫu ký tự**: `#` chữ số, `@` chữ thường, `^` chữ hoa, `*` chữ hoặc số, `\` giữ nguyên ký tự kế tiếp (ví dụ `ORD-####-^^`). Ctrl+Z hoàn tác việc nạp mẫu, xoá cột hoặc xoá hết cột. Cột mới **Giới tính** và **Tên đăng nhập** khớp với người cùng dòng. Chuột phải vào một ô xem trước để chép ô đó hoặc cả dòng dạng TSV. Kiểu cột mới **Ghép từ cột**: `{tên_cột}` chèn giá trị cột đó của cùng dòng, `{#}` là số thứ tự dòng, `{{` và `}}` viết dấu ngoặc (ví dụ `{Họ} {Tên} <{Email}>`). Cột ngày giờ ghi được dạng Unix theo giây hoặc mili giây. Mốc "đến" dạng `HH:MM` tính trọn phút đó. Tên cột trùng được so không phân biệt hoa thường, cả với chữ có dấu (`Tên` và `TÊN`). **Từ CREATE TABLE, JSON, CSV…** tạo các cột từ định nghĩa bảng, object JSON hoặc dòng tiêu đề CSV được dán vào. Khi có cột sai, khung kết quả liệt kê chúng; bấm một cột để tới đó.
- **Đổi đơn vị:** Alt+↑ / Alt+↓ chuyển qua các loại. Ô đổi nhanh cộng dồn nhiều đại lượng cùng loại (`5 ft 11 in to cm`, `1 h 30 min in min`, `2 lb 3 oz`), và Esc xoá ô. Loại mới **Công suất**: mW, W, kW, MW, hp, PS/CV, BTU/h, kcal/h, ft·lbf/s (ô đổi nhanh: `150 CV to kW`). Ô đổi nhanh có nút đổi chiều, **Ctrl+Enter** ghim kết quả, và nút chép lấy số (giữ **Shift** để chép kèm đơn vị). Kết quả vượt quá giới hạn số thực báo lỗi, và nhiệt độ dưới độ không tuyệt đối có cảnh báo. Có cả EB / EiB, micrôgam, cara, chỉ vàng và lượng vàng.
- **Mạng:** đọc đúng các link không có host (`mailto:`, `tel:`, `file:`, `javascript:`), và thay hoặc xoá danh sách gộp hoàn tác được. Chuyển thẻ bằng **Alt+1 … Alt+7**. Thẻ IP / CIDR có **Chia theo số host (VLSM)**: nhập số host (ví dụ `50, 20, 10`) để được các mạng con vừa đủ, chép được dạng TSV, và một nút chép toàn bộ thẻ chi tiết dạng văn bản. Trong danh sách gộp, dòng bắt đầu bằng `!` loại trừ mạng đó (ví dụ `0.0.0.0/0` rồi `!10.0.0.0/8` cho danh sách AllowedIPs của VPN), và các mạng nằm trong mạng khác hoặc lặp lại được liệt kê. Thẻ URL cho biết tên máy thật khi dấu `\` che nó (`https://good.com\@evil.com`), và **Link sạch** chép link đã bỏ `utm_*`, `fbclid`, `gclid` và các tham số theo dõi tương tự. Kiểm tra cổng đếm số lỗi và chép mọi kết quả dạng TSV. Esc xoá ô tìm mã HTTP. Mỗi địa chỉ trong kết quả DNS có nút **Mở trong máy tính CIDR**. `://` nằm sau đường dẫn, query, `@` hoặc `\` (`a.com/?next=https://b`) không còn bị hiểu là scheme, và ô DNS / ô cổng đọc `\` như `/` giống thẻ URL, nên `good.com\@evil.com` được kiểm tra theo `good.com`. Với thời gian chờ ngắn, Windows hiện cổng đóng là hết giờ; chọn 3 s để phân biệt cổng đóng với cổng bị lọc. Thông tin của máy này chép được dạng văn bản.
- **Hẹn giờ:** trong Pomodoro, **S** bỏ qua phiên hiện tại, và tự chạy được đặt riêng cho giờ nghỉ và giờ làm. Đếm ngược và Pomodoro đang chạy cho biết lúc kết thúc (*Xong lúc HH:MM*), và danh sách đếm ngược có tạm dừng / tiếp tục tất cả. Đếm ngược và Pomodoro đang chạy được giữ qua lần khởi động lại; hẹn giờ đã hết khi ứng dụng đang đóng sẽ báo lại, hẹn giờ lặp đếm các lượt đã lỡ. `@14:30` hoặc `lúc 14h30` đếm ngược tới đúng giờ đó (cả trong mẫu có sẵn). Xoá đếm ngược đã chạy phải bấm hai lần. **Chạy lại**, **Tắt**, hoặc bật lặp lại cho một đếm ngược đã xong sẽ đếm lại số lượt từ đầu. Thêm một phút cho đếm ngược chỉ đổi lượt hiện tại. Đồng hồ bấm giờ hiện vòng trung bình, nhanh nhất và chậm nhất.
- **Tra cứu nhanh:** chuột phải vào mục để chép, gắn sao, hoặc chép mục có sẵn vào sheet của bạn để sửa. **F2** sửa và **Delete** xoá mục của bạn đang chọn. Mục của bạn xuất và nhập được dạng JSON. Danh sách **Gần đây** giữ các mục bạn đã chép. Nếu không đọc được file dữ liệu, một băng báo cho biết thay đổi chưa được lưu, kèm **Đọc lại** (mục thêm trong lúc đó vẫn giữ) hoặc **Ghi đè** (file cũ được chép ra chỗ khác trước). **Shift+Enter** (hoặc Shift+bấm) điền các chỗ `<…>` của mục rồi chép. Khi đang tìm, bấm một sheet để chỉ xem kết quả của nó.
- **Bảng CSV:** mở, sửa và lọc CSV / TSV, đổi sang JSON, SQL, Markdown hoặc HTML. **Ctrl+S** lưu lại vào file (giữ dấu phân cách, kiểu xuống dòng và BOM) và **Ctrl+Shift+S** lưu thành file khác. Chọn vùng bằng Shift+mũi tên, Shift+bấm, kéo chuột hoặc Ctrl+A; Ctrl+C / Ctrl+X chép hoặc cắt vùng đó dạng TSV, Delete xoá nội dung, và thanh trạng thái hiện tổng và trung bình. Ctrl+Y làm lại, **Ctrl+H** tìm và thay trong các dòng đang hiện, Ctrl+mũi tên nhảy tới mép bảng. **Ctrl+D** điền xuống (chép dòng đầu của vùng chọn, hoặc dòng phía trên, xuống các dòng dưới). File không phải UTF-8 được đọc theo Windows-1258 (tiếng Việt) hoặc Windows-1252; đổi ở mục **Bảng mã** trong tab Văn bản nguồn, và khi lưu sẽ ghi UTF-8 có BOM. Thống kê cột liệt kê các giá trị **Hay gặp nhất** (bấm để lọc). Menu tiêu đề cột chép các giá trị khác nhau đang hiện của cột thành danh sách SQL `IN (…)`. Rê chuột lên ô bị cắt ngắn để xem đủ nội dung. Ctrl+V vào bảng có tiêu đề nhưng chưa có dòng sẽ thêm các dòng. Menu của ô có **Ẩn các dòng có giá trị này** (thêm bộ lọc `!=` giá trị đó trên cột). Bộ lọc `=`, `!=`, `>`… so sánh chính xác các mã số dài hơn 18 chữ số (mã đơn hàng, số thẻ), nên không còn khớp cả các mã lân cận. File bị từ chối vì quá lớn vẫn ở lại danh sách gần đây. **Ctrl+G** tới dòng theo số. **Ctrl+Space / Shift+Space** chọn cả cột / cả dòng, kéo trên số dòng để chọn nhiều dòng, và **#** chọn tất cả. **Chèn**, **Xoá** và **Dọn dữ liệu** là các menu. Lưu đè lên file đã bị chương trình khác sửa sẽ hỏi trước.

**Thêm:** JSON nhớ file đã mở, **Ctrl+S** ghi vào file đó và **Ctrl+Shift+S** lưu thành file khác. Bảng sắp theo nhiều cột bằng **Shift+bấm** vào tiêu đề. Xem log mở được `.gz`. Ảnh che hoặc làm mờ ô vuông vùng đã chọn. Biến môi trường thêm, sửa hoặc xoá được một biến người dùng, có bước xem lại và file dự phòng. Việc cần làm có thể lặp lại theo ngày, ngày làm việc, tuần hoặc tháng.

## 12. Gõ Việt (bản native)

Bộ gõ tiếng Việt cho mọi ứng dụng trên máy, có trang riêng trên thanh bên.

- **Kiểu gõ:** Telex hoặc VNI. **Đặt dấu:** kiểu mới (*hoà, thuý*) hoặc kiểu cũ (*hòa, thúy*). **Kiểm tra chính tả** giữ nguyên các từ không thể là tiếng Việt, nên từ tiếng Anh không bị đổi.
- Chuyển Việt / Anh bằng **Ctrl+Shift** (nhấn rồi thả, không kèm phím khác) hoặc **Alt+Z**, hoặc bấm biểu tượng V / E ở khay hệ thống (chuột phải để mở menu). Gõ phím dấu hai lần để bỏ dấu vừa đặt (`ass` → `as`); `z` (Telex) hoặc `0` (VNI) xoá dấu thanh.
- Loại trừ ứng dụng, và nhớ bật/tắt riêng cho từng ứng dụng.
- **Từ tắt:** một từ, được thay khi gõ. **Ctrl+F** tìm từ tắt, Esc xoá ô tìm. Dòng có vấn đề (trống, có dấu cách, hoặc trùng dòng phía trên) được đánh dấu. **Xoá tất cả từ tắt** phải bấm hai lần. Tuỳ chọn **Theo chữ hoa khi gõ** (mặc định tắt) cho `Vn` ra *Việt Nam* và `VN` ra *VIỆT NAM*.
- **Từ luôn giữ nguyên:** từ tiếng Anh trùng cách gõ một âm tiếng Việt (`test` sẽ thành *tét*) được trả lại đúng phím đã gõ khi hết từ. Tự thêm từ của bạn, hoặc bấm **Thêm từ lập trình hay gặp**.
- Dấu có thể gõ muộn trong từ: `vietej` ra *việt* và `motoj` ra *một*. `sddt` ra *sđt* và `HDDND` ra *HĐND*. Sau khi gõ dấu cách, **Backspace** quay lại từ phía trước để gõ tiếp.
- **Mô phỏng bộ máy:** gõ phím và xem bộ gõ sẽ ra chữ gì với cài đặt hiện tại (gồm cả từ tắt khi đang bật), ví dụ `Vieejt` → *Việt*. Phím gõ trong ô này không bị hook đổi khi cửa sổ DevSuite đang được chọn.
- Thẻ tra cứu phím của Telex, VNI và VIQR. Ví dụ trực tiếp cho thấy tác dụng của tuỳ chọn đặt dấu và kiểm tra chính tả.
- **Chuyển đổi văn bản:** phím Telex hoặc VNI sang chữ có dấu, **Unicode → VIQR** (`Việt Nam` → `Vie^.t Nam`) và **VIQR → Unicode**. Hai nút chuyển giữa chữ có dấu tách rời và chữ dựng sẵn (**Tổ hợp → dựng sẵn** / **Dựng sẵn → tổ hợp**); **Hoàn tác** trả lại lần chuyển gần nhất. **Dấu kiểu mới** / **Dấu kiểu cũ** đặt lại dấu thanh trong văn bản theo kiểu mới hoặc kiểu cũ (*hòa* → *hoà* và ngược lại); từ không phải tiếng Việt giữ nguyên.
- Phím do chương trình khác gửi (trình quản lý mật khẩu, bàn phím từ xa hoặc bàn phím ảo) kết thúc từ đang gõ, nên bộ gõ không bao giờ xoá chữ mà nó không gõ. Chữ số dính vào từ và không bung từ tắt (`ko1` vẫn là `ko1`).
- **Từ tắt, thêm:** từ tắt có chữ là phím dấu vẫn được thay: `sw` vẫn bung dù màn hình hiện *sư*, và từ tắt viết là `đc` được tìm thấy khi bạn gõ `ddc`. Xuống dòng và tab trong nội dung được gửi thành phím Enter và Tab. `{date}`, `{time}`, `{year}` và `{weekday}` trong nội dung được điền ngày, giờ, năm, thứ lúc gõ. Dòng không bao giờ bung được (có dấu câu, hoặc chữ số khi gõ Telex) được đánh dấu.
- **Từ tắt, thêm nữa:** xoá một dòng hoặc xoá tất cả có nút **Hoàn tác** trong 20 giây, khi danh sách chưa bị đổi thêm. Bấm **Thêm từ tắt** cho một từ tắt đã có với nội dung khác sẽ hiện nội dung cũ và phải bấm lần nữa mới thay; nút này bị tắt khi chưa gõ từ tắt. Tìm từ tắt gõ không dấu vẫn ra từ có dấu (`viet` tìm thấy *Việt Nam*). Esc xoá ô tìm từ tắt và ô tìm ứng dụng.
- Thẻ trạng thái hiện ứng dụng vừa gõ gần nhất, kèm nút loại trừ (hoặc bỏ loại trừ) nó chỉ bằng một lần bấm; các tiến trình shell của Windows không được đưa ra.
- Khi trang hẹp, các thẻ xếp thành một cột và bảng phím chỉ hiện kiểu gõ đang dùng.
- Xoá lùi (Backspace) khi gõ chữ hoa, hoặc khi đặt dấu kiểu cũ, không còn làm từ đang gõ "đứng" lại (trước đây các phím gõ sau đó chỉ ra chữ trơn, không thành dấu). Chuyển Unicode ⇄ VIQR giữ đúng chữ `đ` giữa từ và từ có hai dấu thanh.
- Nếu có bộ gõ tiếng Việt khác đang chạy, trang sẽ báo kèm tên tiến trình của nó: hãy dừng một trong hai.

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

File cài đặt của bản native không đọc được sẽ được giữ ngay cạnh nó thành `<tên>.bad-<thời gian>` (xem *Khi file cài đặt bị hỏng* ở đầu trang).

## Nâng cấp và gỡ cài đặt

- Để nâng cấp, chạy bộ cài đặt mới đè lên bản cũ. Các lối tắt bạn đã chọn được giữ nguyên.
- Nếu DevSuite đang chạy, bộ cài đặt và bộ gỡ sẽ hỏi trước rồi đóng nó theo cách bình thường.
- Để gỡ, vào Settings › Apps của Windows. Bộ gỡ hỏi có xoá cả dữ liệu của bạn không: `%APPDATA%\DevSuite` và `%LOCALAPPDATA%\dev.devsuite.app`. Mặc định là **Không**. Gỡ ở chế độ im lặng thì giữ lại toàn bộ dữ liệu.

## Xử lý sự cố

| Vấn đề | Cách xử lý |
|---|---|
| Cửa sổ trắng | Cài Microsoft Edge WebView2 Runtime. |
| Git báo không tìm thấy git | Cài Git for Windows và đảm bảo lệnh `git` có trong `PATH`. |
| SSH báo "host key changed" | Server đã cài lại, hoặc có thứ gì đó đang chặn kết nối. Nếu tin tưởng thay đổi này, xoá mục của host đó trong `known_hosts.json`. |
| Tab Dịch vụ trống | Server không dùng systemd (ví dụ Alpine hoặc container). Hãy dùng **Chạy lệnh** hoặc **Nhật ký** với file log. |
| Trạng thái OneDrive không đổi | Ứng dụng OneDrive phải đang chạy và đã đăng nhập. "Giải phóng dung lượng" cho file đang mở ở ứng dụng khác sẽ chờ đến khi file được đóng. |
| Tải Arke bị lỗi | DevSuite cần truy cập được github.com. Lỗi "SHA-256 không khớp" nghĩa là file đã bị thay đổi trên đường tải; không có gì được cài. |
| Băng đỏ báo không đọc được file cài đặt (bản native) | `native.json` bị hỏng và đã được chép sang `native.json.bad-<thời gian>`. Sửa hoặc khôi phục file rồi bấm **Đọc lại**, hoặc bấm **Ghi đè** để giữ cài đặt hiện tại. |
| Chế độ trình duyệt | Chạy `devsuite-web.exe` rồi mở địa chỉ được in ra. Khi đó hộp thoại chọn file sẽ là ô nhập đường dẫn đơn giản. |
