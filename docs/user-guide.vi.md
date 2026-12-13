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

Trong bản native, số theo thứ tự trên thanh bên, có thể đổi bằng cách kéo thả. Mặc định Ctrl+0 mở **Tiện ích**, còn Arke và Gõ Việt không có số.

Tab Notepad đã bỏ: Code làm thay việc của nó (xem mục 3). Bản nháp trong Notepad được chuyển sang Code thành tab chưa lưu ở lần đầu chạy phiên bản này.

**Giao diện:** DevSuite mặc định nền trắng. Bấm nút mặt trăng ở cuối thanh bên để chọn nền: White, Paper (ấm), Mist (xanh nhạt), Mint, Rose, Dark, Midnight (xanh đêm), Graphite (đen), hoặc **Auto** theo chế độ sáng/tối của Windows.

Mỗi công cụ giữ nguyên trạng thái khi bạn chuyển qua lại. File đang mở, phiên terminal, tab truy vấn và ghi chú review vẫn còn khi quay lại.

**Mở công cụ trong cửa sổ riêng (bản native):** chuột phải vào công cụ trên thanh bên rồi chọn **Mở trong cửa sổ riêng**, chọn *Cửa sổ riêng: mở …* trong command palette (Ctrl+K), hoặc bấm **Ctrl+Alt+P** cho công cụ đang mở. Mọi công cụ đều làm được trừ Lịch và Arke.

- Cửa sổ chính chuyển sang công cụ kế tiếp. Nếu chọn lại công cụ đã tách ở cửa sổ chính, bạn sẽ thấy nó đang ở đâu, kèm nút **Đến cửa sổ đó** và **Đưa về cửa sổ chính**.
- Thanh mỏng trên cùng của cửa sổ riêng có nút ghim (**Luôn ở trên cùng**) và nút đưa công cụ về. Bấm Ctrl+Alt+P trong cửa sổ đó, hoặc đóng nó, cũng đưa công cụ về.
- Công cụ đang ở cửa sổ riêng không thể là một nửa của chế độ chia đôi.
- Lần chạy sau, các cửa sổ riêng mở lại đúng vị trí và kích thước cũ.
- Ctrl+Alt+L khoá DevSuite từ cả cửa sổ riêng. Khi DevSuite đang khoá, các cửa sổ riêng bị ẩn và hiện lại sau khi mở khoá.

**Command palette, phím tắt và thông báo (bản native):**

- Trong command palette (Ctrl+K), gõ `>` ở đầu để chỉ tìm lệnh và cài đặt. **Ctrl+Shift+C** chép đường dẫn (hoặc tên) của mục đang chọn. Khi ô tìm trống, **Delete** (hoặc dấu × hiện khi rê chuột) bỏ một mục gần đây. Rê chuột lên dòng cuối để xem mọi phím của palette.
- **F1** liệt kê phím tắt của mọi công cụ. Gõ để lọc; Esc xoá ô lọc trước rồi mới đóng.
- Khung thông báo lọc theo loại (tất cả, lỗi, thành công, thông tin) và theo chữ, sao chép từng thông báo hoặc tất cả, và **Xoá hết** phải bấm hai lần. Thông báo của ngày trước có hiện ngày.

**Khi file cài đặt bị hỏng (bản native):** DevSuite không bao giờ ghi đè file cài đặt mà nó không đọc được. File hỏng được chép sang `<tên>.bad-<thời gian>` ngay cạnh nó và công cụ chạy với cài đặt mặc định; file đang bị khoá hoặc không đọc được thì được để yên trong lần chạy đó. Với file chính `native.json`, một băng đỏ phía trên các công cụ cho chọn **Đọc lại** (sau khi bạn sửa hoặc khôi phục file) hoặc **Ghi đè** (bản `.bad` vẫn được giữ).

---

## 1. Database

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

Kết nối dùng chung với ứng dụng Strata chạy riêng.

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
  | Ctrl+D | Nhân bản tab |
  | Ctrl+Tab / Ctrl+Shift+Tab, Ctrl+PageDown / Ctrl+PageUp | Tab kế / tab trước |
  | Ctrl+L | Đến ô URL |
  | F3 / Shift+F3 | Kết quả kế / trước khi tìm trong response |

- Chuột phải vào collection hoặc thư mục để **Xuất ra Postman v2.1…**. Request WebSocket và SSE không được xuất, và thông báo có nói rõ. Cài đặt OAuth 2.0 được giữ khi nhập collection Postman.
- Test và capture nhận JSONPath như `$..id`, `items[*].n`, `items[-1]` và `['a.b']`. Đường dẫn sai cú pháp thì kiểm tra báo thất bại.
- Ô tìm ở thanh bên khớp cả method (ví dụ `post`), ẩn thư mục không có kết quả, và hiện mọi thứ bên trong thư mục có tên khớp. Esc để xoá.
- Menu chuột phải của request có **Sao chép URL**. Trong **Lưu thành**, Enter để lưu.
- File lịch sử (`native-api-history.json`) che mật khẩu trong URL, tham số query bí mật, param và trường form, key JSON bí mật và phản hồi token OAuth. Lịch sử hiện trong ứng dụng không đổi.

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

- **Hỏi trước khi làm:** push (từ thanh công cụ, branch, tag hoặc tất cả tag), pull kiểu rebase, và checkout commit (detached), cherry-pick, revert từ đồ thị. Hộp thoại push cho biết đẩy lên đâu và bao nhiêu commit.
- Ô tìm lịch sử hiểu `author:tên` và `path:đoạn-đường-dẫn` (chỉ các commit sửa đường dẫn đó, trên mọi branch, không phân biệt hoa thường).
- Rê chuột lên branch để xem nó đi trước hoặc sau HEAD bao nhiêu commit.
- Repository không đọc được thì hiện lỗi kèm nút **Thử lại**, không tải mãi.
- Nút bàn phím trên thanh công cụ liệt kê phím tắt. Trừ Ctrl+F, các phím này không chạy khi bạn đang gõ trong ô nhập.

  | Phím | Tác dụng |
  |---|---|
  | Ctrl+F | Tìm commit (`author:`, `path:`) |
  | F5 | Làm mới |
  | ↑ ↓ PgUp PgDn Home End | Chọn commit trong đồ thị |
  | Ctrl+bấm | So sánh commit được bấm với commit đang chọn |
  | Ctrl+Shift+U | Thay đổi chưa commit |
  | Ctrl+Enter | Commit (khi đang gõ message) |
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

## 6. Lịch

Tab hiện **Google Calendar**, **Google Tasks** và **Google Keep** (ghi chú) ngay trong DevSuite. Chọn bằng các nút ở trên cùng.

- Lần đầu đăng nhập Google. Phiên đăng nhập được giữ lại, lần sau mở ra là đã đăng nhập.
- **Reload** tải lại trang, **Home** về trang đầu, **Open in window** mở trong cửa sổ riêng.
- Khi đang mở menu hoặc hộp thoại của DevSuite, trang tạm ẩn và hiện lại khi đóng.
- Ở chế độ trình duyệt (devsuite-web), tab hiện chế độ nhúng lịch của Google.

**Trong bản native:**

- Thanh trên cùng hiện ngày hôm nay kèm **ngày âm lịch** (tính ngay trên máy, theo múi giờ UTC+7). Bấm vào để xem cả tháng với ngày dương và ngày âm; bấm một ngày để mở ngày đó trong Google Calendar.
- Ở trang Calendar có nút đổi kiểu xem (ngày, tuần, tháng, lịch biểu) và nút **Sự kiện mới**.
- Nút bàn phím liệt kê phím tắt. Khi DevSuite giữ bàn phím (bấm vào trang Google sẽ lấy mất bàn phím): **R** hoặc **F5** tải lại, **D / W / M / A** xem theo ngày, tuần, tháng, lịch biểu, **T** về hôm nay, **N** hoặc **C** tạo sự kiện mới. Ctrl+= / Ctrl+− / Ctrl+0 thu phóng trang cả khi trang đang giữ bàn phím. Bấm vào trang để gõ vào đó; khi ấy các phím tắt riêng của Google hoạt động.
- Khi cửa sổ hẹp, các nút chỉ còn biểu tượng.
- **Lịch vạn niên:** dưới lưới của bảng âm lịch, ngày đang chọn (hoặc hôm nay) hiện ngày dương, ngày âm, Can Chi, *tiết khí*, sáu *giờ hoàng đạo* kèm giờ, và các ngày lễ; nút chép đưa tất cả vào clipboard. Danh sách **Sắp tới** đếm ngược tới bốn ngày lễ kế tiếp; bấm vào để xem ngày đó trên lưới. Lăn chuột hoặc vuốt touchpad lật từng tháng một, trong khoảng 1900–2100.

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
- Menu lệnh đã lưu / lịch sử có ô lọc. Dòng dưới kết quả cho biết lệnh chạy mất bao lâu và trên server nào.
- **F5** làm mới. **Ctrl+F** nhảy tới ô lọc của tab đang mở, hoặc ô tìm server.
- Chuột phải vào tiến trình để chép dòng lệnh hoặc PID của nó.
- Danh sách báo rõ khi không có gì khớp, và danh sách tải lỗi có nút thử lại.
- **Ctrl+1 … Ctrl+6** chuyển giữa các tab của server, và nút bàn phím trên thanh tiêu đề liệt kê mọi phím tắt. Esc xoá mọi ô lọc.
- Trong form server, **Ctrl+Enter** lưu và **Esc** huỷ; Ctrl+Enter cũng lưu trong ô sửa lệnh đã lưu. Cổng ngoài 1–65535 bị từ chối, và lỗi khi lưu hiện ngay trong form.
- Danh sách Docker có ô lọc theo tên, image hoặc ID (Ctrl+F), và mỗi container có nút chép ID.
- Nhiều thao tác đã xác nhận chạy cùng lúc được; mỗi dòng đang chạy ghi tên server. Xoá lệnh đã lưu hoặc xoá lịch sử phải bấm hai lần.
- User và host được kiểm tra trước khi mở cửa sổ SSH: chỉ nhận ký tự thường, nên server đã lưu không chèn được lệnh.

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
| Văn bản | Xử lý văn bản, ký tự Unicode, kiểm tra regex, so sánh văn bản, Markdown, Bảng CSV |
| Hệ thống | Giám sát hệ thống, xem file log, biến môi trường và PATH, mạng (IP/CIDR, DNS, kiểm tra cổng) |
| Thiết kế | Màu sắc, ảnh, mã QR |
| Ghi chép | Hẹn giờ và Pomodoro, tra cứu nhanh, ghi chú và việc cần làm, đoạn mã |

- **Tìm trang:** gõ vào ô **Tìm tiện ích…** ở đầu danh sách. Tên và mô tả khớp cả tiếng Việt lẫn tiếng Anh, gõ có dấu hay không dấu đều được. ↑ / ↓ chuyển giữa các kết quả, Enter mở kết quả đầu tiên, Esc xoá ô tìm.
- **Ctrl+PageUp / Ctrl+PageDown** chuyển sang trang trước / sau.
- **Thu gọn danh sách:** nút menu ở góc trên bên phải thu danh sách lại chỉ còn biểu tượng. Khi cửa sổ hẹp, danh sách cũng tự thu gọn.
- Mỗi trang giữ nguyên công việc khi DevSuite đang chạy, và lưu cài đặt riêng vào `native-tb-<tên>.json` trong thư mục dữ liệu (ví dụ ghi chú, đoạn mã, màu đã lưu hay hẹn giờ).
- Vài phím tắt trên các trang: F3 / Shift+F3 kết quả kế tiếp / trước (regex, xem log), F7 / Shift+F7 thay đổi kế tiếp / trước (so sánh văn bản), Ctrl+Enter tạo dữ liệu (dữ liệu mẫu, thời gian) hoặc sao chép (đoạn mã), Ctrl+N ghi chú hoặc đoạn mã mới, Space / L / R để chạy/dừng, ghi vòng và đặt lại đồng hồ bấm giờ.
- Hẹn giờ vẫn chạy khi bạn dùng công cụ khác, và hiện thông báo khi hết giờ.
- Nhiều trang có biểu tượng bàn phím, rê chuột lên để xem phím tắt của trang.

### Các trang làm được gì

- **Markdown** (trang mới): editor tô màu Markdown, thanh định dạng (tiêu đề, đậm, nghiêng, gạch ngang, mã, liên kết, trích dẫn, danh sách, danh sách việc, bảng, đường kẻ), xem trước trực tiếp với cuộn đồng bộ và thanh chia kéo được (nhấp đúp để đặt lại), khung mục lục nhảy cả hai bên, đếm từ / ký tự / dòng và thời gian đọc. Mở và lưu `.md`, xuất HTML, sao chép HTML. Bản nháp được giữ giữa các lần chạy. Phím: Ctrl+O mở, Ctrl+S lưu, Ctrl+Shift+S lưu thành, Ctrl+Shift+C sao chép HTML, Ctrl+B / Ctrl+I đậm / nghiêng, Ctrl+E mã, Ctrl+K liên kết, Ctrl+Shift+X gạch ngang, Ctrl+Shift+8 danh sách, Ctrl+Shift+L danh sách việc. **Enter** nối tiếp dòng gạch đầu dòng, đánh số, việc cần làm hoặc trích dẫn (Enter trên mục trống thì kết thúc danh sách); **Tab / Shift+Tab** lùi vào / lùi ra mục danh sách; nút **H** chọn tiêu đề cấp 1–6 hoặc chữ thường. Bấm ô tick trong xem trước để tick trong mã nguồn. Dán URL lên chữ đang chọn sẽ tạo liên kết. Thả file `.md` vào để mở, hoặc thả ảnh để chèn liên kết tới ảnh. Liên kết tới file `.md` khác trong xem trước sẽ mở file đó.
- **JSON:** tab **So sánh** đối chiếu tài liệu với một tài liệu thứ hai theo đường dẫn (object theo key, mảng theo chỉ số, `1` bằng `1.0`), có ô lọc, chép báo cáo và hiện trong cây. **Sửa JSON** sửa chú thích, nháy đơn hoặc nháy cong, key không có nháy, thiếu hoặc thừa dấu phẩy, `True` / `None` / `NaN`, số kiểu `+1`, `.5`, `0x1F`, và ngoặc chưa đóng. Còn sinh struct Go và JSON Schema, chép đường dẫn dạng JavaScript hoặc Python. **Ctrl+F** tìm key và giá trị trong cây (Enter / Shift+Enter đi qua các kết quả, Esc xoá). Ctrl+O mở file, Ctrl+S lưu, và code đã sinh có nút **Lưu…**. Dòng rất dài và file lớn được đưa vào trình xem chỉ đọc để trang không bị đơ.
- **Regex:** tab **Từng dòng** thử từng dòng (có chứa kết quả khớp, hoặc khớp cả dòng), lọc, và chép các dòng khớp hoặc không khớp. Menu chép cho code tìm tất cả bằng JavaScript, Python, Go, Java, C# và PHP. **Mẫu đã lưu** giữ cả cờ và mẫu thay thế. Một nút lấy kết quả Thay làm văn bản thử mới, có hoàn tác, và xoá văn bản thử cũng hoàn tác được.
- **Máy tính lập trình:** biến (`x = 5`, có danh sách, bấm để dùng), `gcd`, `lcm`, `exp`, `hypot`, danh sách hàm và hằng để chèn, và tab **IEEE-754** (f32 / f64, các bit tô màu theo trường và bấm được, giá trị thập phân chính xác, số liền kề, ULP). Xoá lịch sử hoặc biến có hỏi lại. Alt+1 … Alt+6 chuyển tab. Thêm hàm: `n!` đặt sau số, `fact`, `ncr`, `npr`, `cbrt`, `log2`, `trunc`, `sign`, `asin`, `acos`, `atan`, `atan2`, `deg`, `rad`, `popcnt`, và `rol` / `ror(x, n[, bits])`, kèm nút RoL / RoR trên lưới bit.
- **Mã hoá & Hash:** kiểm tra chữ ký JWT HS256 / HS384 / HS512 bằng secret bạn nhập (chỉ giữ trong bộ nhớ), HMAC với MD5, SHA-1, SHA-256, SHA-384 hoặc SHA-512 kèm so sánh MAC, xem ảnh khi Base64 giải ra là ảnh, và tách URL thành các phần kèm bảng query. Ctrl+O mở file, Ctrl+Shift+C chép kết quả. Hash có thêm SHA-384, CRC-32 và dòng **SRI** (giá trị `integrity` cho thẻ `<script>`); ô so sánh nhận chuỗi `sha256-` / `sha384-` / `sha512-`. Thả file vào sẽ chuyển sang hash file.
- **Thời gian & Tạo mã:** đồng hồ thế giới cho các thành phố bạn chọn (có giờ mùa hè, ở thời điểm hiện tại hoặc thời điểm đã gõ), nhập kiểu tương đối hoặc viết chữ (`3 days ago`, `hôm qua`, `+2h`, `14:30`, `1 May 2024`, thời gian trong log nginx), tuần ISO, số ngày làm việc trừ ngày lễ Việt Nam (gồm Tết âm lịch và Giỗ Tổ Hùng Vương) kèm danh sách ngày lễ, và 5 / 10 / 20 / 50 lần chạy cron kế tiếp. **Thêm thành phố…** mở ô tìm theo tên (có dấu hay không dấu) hoặc múi giờ (`+7`, `UTC+5:30`); Enter thêm kết quả đầu tiên. Đồng hồ thế giới có nút chép tất cả, và bấm một giờ trong bảng hẹn họp sẽ chép giờ đó cho mọi thành phố. Phần chuyển đổi có thêm ngày Excel, tick .NET và FILETIME của Windows.
- **Xử lý văn bản:** ngắt dòng ở N cột, lọc dòng trùng và đếm số lần trùng (tuỳ chọn không phân biệt hoa thường), giữ hoặc bỏ các dòng khớp từ tìm, và thống kê (số từ khác nhau, độ dài từ trung bình, dòng dài nhất, 10 từ dùng nhiều nhất). **Gộp khoảng trắng** biến các chuỗi dấu cách và tab thành một dấu cách. Thả file văn bản vào trang để nạp. Công cụ dòng giữ kiểu xuống dòng Windows.
- **So sánh văn bản:** chép patch của riêng một thay đổi (chọn bằng F7), tải lại file từ đĩa (F5, hỏi lại nếu đã sửa). Phím: F7 / Shift+F7 hoặc Alt+↓ / Alt+↑ thay đổi kế / trước, Ctrl+Shift+C chép patch, Ctrl+S lưu patch, Shift+lăn chuột để cuộn ngang. **Alt+← / Alt+→** (hoặc mũi tên trên thanh công cụ) chép thay đổi đang chọn sang bên trái hoặc phải, và file đã mở rồi sửa có thể lưu lại (đánh dấu •). Mở được file UTF-16.
- **Ghi chú:** thẻ (chip trong editor và trong danh sách, gõ `#thẻ` trong ô tìm), xuất ghi chú ra `.md`. Phím: Ctrl+N ghi chú mới, Ctrl+F tìm, Ctrl+E chuyển Soạn / Xem, Ctrl+Shift+P ghim / bỏ ghim, Ctrl+Shift+S xuất. Đổi tên ghi chú sẽ sửa các liên kết `[[tên cũ]]` trong ghi chú khác. Từng mục trong thùng rác xoá vĩnh viễn được (có hỏi lại). Editor hiện số từ.
- **Đoạn mã:** thư mục lồng nhau có chip lọc, chấm màu theo ngôn ngữ, và tab stop đánh số `${1:text}` được hỏi theo thứ tự trong form điền. Gắn sao đoạn mã yêu thích (Ctrl+Shift+S hoặc nút sao) và chỉ hiện chúng bằng chip **★ Yêu thích**.
- **Giám sát hệ thống:** thanh nhỏ cho từng nhân CPU, biểu đồ tốc độ mạng và ổ đĩa, cây tiến trình gập mở được. Cách sắp xếp, kiểu xem và tab được nhớ. Phím: Ctrl+F tìm tiến trình, ↑ / ↓ chọn dòng, ← / → thu gọn / mở nhánh, Delete dừng tiến trình đang chọn (có hỏi lại). Tab **Khởi động** chỉ đọc liệt kê các ứng dụng chạy cùng Windows (Run, RunOnce và thư mục Startup): Ctrl+F tìm, Ctrl+C chép lệnh, F5 tải lại. Bật hoặc tắt chúng trong Windows Settings.
- **Xem file log:** nhiều file thành các thẻ, dấu trang theo từng file (chấm ở lề và vạch trên thanh cuộn), quy tắc tô màu đã lưu (regex → màu), và xuất các dòng đang hiện ra file mới. Phím: Ctrl+O mở, Ctrl+W đóng thẻ, Ctrl+Tab / Ctrl+Shift+Tab chuyển thẻ, Ctrl+F lọc, F3 / Shift+F3 kết quả kế / trước, Ctrl+G tới dòng, Ctrl+F2 đánh dấu dòng, F2 / Shift+F2 dấu trang kế / trước, Ctrl+C chép dòng đã chọn, Ctrl+A chọn hết, Enter mở / gập JSON, Ctrl+Home / Ctrl+End đầu / cuối, Ctrl+Shift+S xuất. **Khoảng thời gian** (**Từ thời điểm…** / **Đến…**; nhận ISO 8601, Apache, syslog hoặc giờ thường) chỉ giữ các dòng có thời điểm nằm trong khoảng đó, và **biểu đồ** cho thấy số dòng theo mức log theo thời gian: bấm một cột để lọc theo khoảng đó, Shift+bấm để nới rộng khoảng.
- **Biến môi trường:** **trình sửa PATH của người dùng** làm trên bản nháp: đổi thứ tự (Alt+↑ / Alt+↓), thêm, bỏ (Delete), bỏ thư mục trùng và thư mục không tồn tại. Chưa ghi gì cho tới khi bạn xem lại thay đổi và xác nhận; giá trị cũ được sao lưu trước, và chỉ PATH của người dùng bị sửa. Chép biến dạng PowerShell, cmd hoặc bash, lọc PATH (Ctrl+F). **PATH hệ thống** được hiện ở chế độ chỉ đọc. **Xuất .env…** lưu biến của người dùng ra file `.env` (chỉ kèm giá trị bí mật khi bạn tick). **Nhập .env…** cho xem những gì sẽ được thêm hoặc đổi và chỉ ghi các dòng được tick, sau khi sao lưu đúng các dòng đó. Biến có thể đổi cách chương trình khởi chạy (`NODE_OPTIONS`, `LD_PRELOAD`, `GIT_SSH`…) mặc định không tick, kèm cảnh báo.
- **Màu sắc:** thang 50–950, thẻ xuất (thang màu, phối màu, màu đã lưu hoặc bảng màu đã lưu) dạng CSS, SCSS, Tailwind hoặc JSON, để chép hoặc lưu ra file, và **bảng màu có tên**. Xoá bảng màu hoặc xoá hết có hỏi lại. **Nhập từ văn bản…** tìm mọi giá trị hex, rgb, hsl, hsv và oklch trong CSS, SCSS, Tailwind hoặc JSON được dán vào, để lưu thành bảng màu hoặc màu đã lưu. Khi không gõ trong ô chữ: Ctrl+V dán màu, Ctrl+Shift+C chép mã hex, Ctrl+Shift+S lưu màu.
- **Ảnh:** tab **Thông tin** (máy ảnh, ống kính, ngày, phơi sáng, khẩu độ, ISO, tiêu cự, GPS, tác giả, bản quyền, ICC profile; chép tất cả), dung lượng dự kiến ở tab Xuất, và tab **Hàng loạt** đổi nhiều file (chọn hoặc kéo thả) sang PNG, JPEG, WebP, BMP, GIF hoặc ICO, có chất lượng và giới hạn cạnh dài nhất, có tiến độ và nút Dừng. Không bao giờ ghi đè file có sẵn (`tên-2.ext`). Làm lại bằng Ctrl+Y hoặc Ctrl+Shift+Z; Ctrl+Shift+C chép ảnh. Tab hàng loạt liệt kê mọi file bị lỗi.
- **Mã QR:** **đọc** mã QR từ ảnh (Ctrl+O, kéo thả, hoặc dán bằng Ctrl+V), chế độ **hàng loạt** lưu mỗi dòng thành một mã vào thư mục dạng PNG hoặc SVG, **logo** ở giữa (PNG, clipboard hoặc SVG; mức sửa lỗi chuyển lên H), và nhãn cho biết mã đọc lại có đúng không. **Copy mã SVG** đưa mã SVG vào clipboard. Mật khẩu Wi-Fi và mã `otpauth://` không bao giờ được giữ trong lịch sử.
- **Định dạng mã:** **Nhận dạng** (Ctrl+Shift+F) chọn chế độ theo nội dung đầu vào. Sau khi Ví dụ, Xoá, Đảo hoặc mở file thay mất đầu vào, **Hoàn tác** (Ctrl+Z khi không ở trong editor) lấy lại nó. Thả file vào trang để mở.
- **Dữ liệu mẫu:** cột **Mẫu ký tự**: `#` chữ số, `@` chữ thường, `^` chữ hoa, `*` chữ hoặc số, `\` giữ nguyên ký tự kế tiếp (ví dụ `ORD-####-^^`). Ctrl+Z hoàn tác việc nạp mẫu, xoá cột hoặc xoá hết cột.
- **Đổi đơn vị:** Alt+↑ / Alt+↓ chuyển qua các loại.
- **Mạng:** đọc đúng các link không có host (`mailto:`, `tel:`, `file:`, `javascript:`), và thay hoặc xoá danh sách gộp hoàn tác được.
- **Hẹn giờ:** trong Pomodoro, **S** bỏ qua phiên hiện tại, và tự chạy được đặt riêng cho giờ nghỉ và giờ làm. Đếm ngược và Pomodoro đang chạy cho biết lúc kết thúc (*Xong lúc HH:MM*), và danh sách đếm ngược có tạm dừng / tiếp tục tất cả.
- **Tra cứu nhanh:** chuột phải vào mục để chép, gắn sao, hoặc chép mục có sẵn vào sheet của bạn để sửa. **F2** sửa và **Delete** xoá mục của bạn đang chọn. Mục của bạn xuất và nhập được dạng JSON.
- **Bảng CSV:** mở, sửa và lọc CSV / TSV, đổi sang JSON, SQL, Markdown hoặc HTML. **Ctrl+S** lưu lại vào file (giữ dấu phân cách, kiểu xuống dòng và BOM) và **Ctrl+Shift+S** lưu thành file khác. Chọn vùng bằng Shift+mũi tên, Shift+bấm, kéo chuột hoặc Ctrl+A; Ctrl+C / Ctrl+X chép hoặc cắt vùng đó dạng TSV, Delete xoá nội dung, và thanh trạng thái hiện tổng và trung bình. Ctrl+Y làm lại, **Ctrl+H** tìm và thay trong các dòng đang hiện, Ctrl+mũi tên nhảy tới mép bảng.

## 12. Gõ Việt (bản native)

Bộ gõ tiếng Việt cho mọi ứng dụng trên máy, có trang riêng trên thanh bên.

- **Kiểu gõ:** Telex hoặc VNI. **Đặt dấu:** kiểu mới (*hoà, thuý*) hoặc kiểu cũ (*hòa, thúy*). **Kiểm tra chính tả** giữ nguyên các từ không thể là tiếng Việt, nên từ tiếng Anh không bị đổi.
- Chuyển Việt / Anh bằng **Ctrl+Shift** (nhấn rồi thả, không kèm phím khác) hoặc **Alt+Z**, hoặc bấm biểu tượng V / E ở khay hệ thống (chuột phải để mở menu). Gõ phím dấu hai lần để bỏ dấu vừa đặt (`ass` → `as`); `z` (Telex) hoặc `0` (VNI) xoá dấu thanh.
- Loại trừ ứng dụng, và nhớ bật/tắt riêng cho từng ứng dụng.
- **Từ tắt:** một từ, được thay khi gõ. **Ctrl+F** tìm từ tắt, Esc xoá ô tìm. Dòng có vấn đề (trống, có dấu cách, hoặc trùng dòng phía trên) được đánh dấu. **Xoá tất cả từ tắt** phải bấm hai lần. Tuỳ chọn **Theo chữ hoa khi gõ** (mặc định tắt) cho `Vn` ra *Việt Nam* và `VN` ra *VIỆT NAM*.
- **Mô phỏng bộ máy:** gõ phím và xem bộ gõ sẽ ra chữ gì với cài đặt hiện tại (không gồm gõ tắt), ví dụ `Vieejt` → *Việt*. Phím gõ trong ô này không bị hook đổi khi cửa sổ DevSuite đang được chọn.
- Thẻ tra cứu phím của Telex, VNI và VIQR. Ví dụ trực tiếp cho thấy tác dụng của tuỳ chọn đặt dấu và kiểm tra chính tả.
- **Chuyển đổi văn bản:** phím Telex hoặc VNI sang chữ có dấu, **Unicode → VIQR** (`Việt Nam` → `Vie^.t Nam`) và **VIQR → Unicode**. Hai nút chuyển giữa chữ có dấu tách rời và chữ dựng sẵn (**Tổ hợp → dựng sẵn** / **Dựng sẵn → tổ hợp**); **Hoàn tác** trả lại lần chuyển gần nhất.
- Phím do chương trình khác gửi (trình quản lý mật khẩu, bàn phím từ xa hoặc bàn phím ảo) kết thúc từ đang gõ, nên bộ gõ không bao giờ xoá chữ mà nó không gõ. Chữ số dính vào từ và không bung từ tắt (`ko1` vẫn là `ko1`).
- Nếu có bộ gõ tiếng Việt khác đang chạy, trang sẽ báo: hãy dừng một trong hai.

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
| Băng đỏ báo không đọc được file cài đặt (bản native) | `native.json` bị hỏng và đã được chép sang `native.json.bad-<thời gian>`. Sửa hoặc khôi phục file rồi bấm **Đọc lại**, hoặc bấm **Ghi đè** để giữ cài đặt hiện tại. |
| Chế độ trình duyệt | Chạy `devsuite-web.exe` rồi mở địa chỉ được in ra. Khi đó hộp thoại chọn file sẽ là ô nhập đường dẫn đơn giản. |
