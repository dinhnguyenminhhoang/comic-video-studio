# Bộ nhớ truyện

Sau khi dịch hoàn tất, app dùng model **Dịch** để đọc văn bản và các mô tả cảnh được giữ lại, rồi ghi một bộ nhớ vào SQLite cho chương đó. Cả **Kể chuyện** và **Lồng tiếng** dùng chung cách này. Không gửi ảnh ở lượt ghi nhớ; lượt gọi vẫn tính vào ngân sách AI ngày và chương. Chương có cùng đầu vào được dùng lại; bản sửa tay được giữ nguyên.

## Dùng trong app

1. Mở **Cốt truyện**, chọn bộ truyện và chương.
2. Bấm **Tạo bộ nhớ chương này** cho chương đã có bản dịch; **Tạo bù chương thiếu** xử lý theo số chương từ chỗ thiếu đầu tiên trở đi, cập nhật cả những bản phía sau bị ảnh hưởng. Chương chưa dịch xong được báo lỗi và bỏ qua.
3. Xem/sửa **Mạch truyện**, **Nhân vật**, **Quan hệ & Xưng hô**, **Thuật ngữ**, **Sự kiện & Tuyến còn dở**, rồi **Lưu bộ nhớ chương**. Mạch truyện tối đa 4000 ký tự, tóm tắt riêng chương tối đa 1800 ký tự.
4. **Hồ sơ & Gộp trùng** quản lý hồ sơ cố định/giọng đọc và gộp hai danh tính đã xác nhận. Giữ dữ liệu của hồ sơ đích; bổ sung các trường còn trống, bí danh và tham chiếu từ nguồn. Thoại, người nói, cặp xưng hô và dữ kiện có cấu trúc được chuyển theo. Audio cũ cần tạo lại. Tên cũ có thể vẫn xuất hiện trong văn bản đã viết, và được giữ làm bí danh.

Phe, trạng thái và quan hệ trong bộ nhớ thuộc **chương phát sinh**, không ghi đè hồ sơ cố định của cả truyện. Hồ sơ/từ điển nhập tay là chỉ dẫn chung do người dùng xác nhận. Một cặp xưng hô có hướng: `from` nói với `to`. Khi một quan hệ thay đổi, sửa dữ kiện trong chương thay đổi đó; xóa một mục chỉ xóa nguồn dữ kiện của chương ấy.

Tên nhân vật mới trong bộ nhớ được đăng ký vào danh sách hồ sơ để có thể gán giọng hoặc gộp trùng. Các bí danh, phe và trạng thái do AI trích xuất vẫn được giữ theo chương, không tự chuyển thành thông tin cố định dùng cho các chương trước.

### Cốt truyện chữ theo chương

Chọn chương trong **Cốt truyện**, nhập tối đa 4.000 ký tự vào **Cốt truyện chữ tương ứng chương** rồi bấm **Lưu tham khảo** trước khi chạy **Hiểu ảnh**. Dùng đoạn khớp sự kiện trong ảnh vì số chương truyện chữ có thể khác bản truyện tranh. Ghi rõ ai đang có mặt, ai nói với ai và dấu hiệu phân biệt những người cùng vai vế. Để trống và lưu để bỏ tham khảo.

Khi chạy AI, phần này được gửi cùng ngữ cảnh của riêng chương cho bước hiểu ảnh, dịch, ghi nhớ và viết lời kể. Ảnh và thoại được ưu tiên nếu hai bản khác nhau. Lưu thay đổi sẽ đánh dấu bộ nhớ từ chương này cần cập nhật. Để áp dụng cho video đã xử lý, chạy lại từ **Hiểu ảnh**. Chức năng tạo bù bộ nhớ chỉ đọc dữ liệu đã có.

### Kiểm tra danh tính

Các hồ sơ có ID khác nhau được giữ riêng. Trùng danh xưng như “Đại sư huynh” không đủ để hợp nhất nhân vật. Khi bị báo xung đột bí danh, đối chiếu khung tranh và bỏ biệt danh gây nhầm. Chỉ dùng **Gộp trùng** khi đã xác nhận hai hồ sơ là cùng một người. Trước bước tạo giọng và render, ứng dụng kiểm tra tình trạng bộ nhớ, bí danh trong chương và sự khớp nhau giữa người nói của đoạn lồng tiếng với câu thoại nguồn.

## Thứ tự và phạm vi

- Chỉ dùng bộ nhớ có số chương **nhỏ hơn** số chương hiện tại. Không dựa vào thời điểm nhập hoặc làm lại chương.
- Hỗ trợ số chương nguyên hoặc thập phân (`12.5`). `2.10` được hiểu là số thập phân `2.1`. Số chương đặc biệt như `Ngoại truyện` được giữ trong thư viện nhưng không tự đưa vào ngữ cảnh của chương khác. Có thể đổi số ở Thư viện nếu muốn đưa vào thứ tự truyện.
- Bước **Hiểu ảnh**, **Dịch**, **Kịch bản** nhận mạch truyện nén, ba tóm tắt liền trước đã có dữ liệu, cùng nhân vật/quan hệ/thuật ngữ liên quan đến chữ và cảnh hiện tại. Nếu chưa nhận diện được nhân vật, dùng một tập nhỏ nhân vật gần đây. Các danh sách và độ dài được giới hạn; JSON luôn được cắt theo mục hoàn chỉnh.
- Thông tin của chương hiện tại không được đưa vào lịch sử trước chương; mô tả cảnh/thoại hiện tại vẫn là tư liệu để xử lý chính chương đó.
- Chương chưa có bộ nhớ hoặc đang cần cập nhật được báo trong ngữ cảnh để AI không tự điền khoảng trống. Ba tóm tắt cũ vẫn dùng được làm dự phòng khi chưa tạo bộ nhớ mới.

## Cập nhật dữ liệu cũ

Sửa bản dịch, đổi nội dung giữ/bỏ, làm lại Hiểu ảnh, đổi số chương, xóa trang/chương hoặc sửa/xóa/tạo lại bộ nhớ cũ sẽ đánh dấu các bản liên quan phía sau là **Cần cập nhật**. Các bản đó vẫn xem/sửa được, nhưng tạm không dùng làm ngữ cảnh AI. Bản sửa tay không bị tự thay: người dùng duyệt và lưu lại, hoặc xác nhận tạo lại bằng AI.

App từ chối ghi nếu dữ liệu đổi trong lúc AI chạy hoặc lúc một bản sửa cũ đang mở. Bấm **Tải lại**, kiểm tra và thử lại. Lỗi ghi nhớ không làm mất bản dịch hoặc kịch bản đã tạo; có thể chạy lại riêng từ Cốt truyện. Tác vụ AI ghi nhớ hiển thị trong Nhật ký tác vụ với bước `story_memory`.

Bước ghi nhớ chờ model trả kết quả, không có giới hạn cứng 90/240/300 giây cho thời gian xử lý. Bước Hiểu ảnh & Dịch hiển thị riêng trạng thái chờ/ghi nhớ và có nút **Bỏ qua ghi Bộ nhớ truyện**. Provider báo lỗi hoặc người dùng bỏ qua sẽ giữ bản dịch, báo trạng thái bộ nhớ chưa cập nhật và kết thúc bước Dịch. Giới hạn thiết lập kết nối mạng vẫn được giữ; không tự ngắt một request đã kết nối chỉ vì model xử lý lâu.

Một chương được khóa trong lúc chạy thao tác AI hoặc tạo video tự động để tránh bấm chạy riêng và hàng đợi cùng gọi AI cho một chương. Hàng đợi sẽ chờ nếu chương đang được xử lý thủ công. Các vùng chưa có cả chữ gốc lẫn bản dịch được tách khỏi danh sách câu dịch mặc định; có thể bật hiển thị để kiểm tra ảnh và nhập chữ nếu cần.

Mỗi thư viện chỉ cho một bản app khởi tạo và chạy hàng đợi tại một thời điểm. Bản cài và bản chạy thử dùng cùng thư viện cũng phải tuân theo khóa này, để tránh khôi phục nhầm các tác vụ thực ra còn chạy ở bản kia.

Cache Hiểu ảnh/Dịch phân biệt dữ liệu do AI vừa học với cấu hình do người dùng sửa. AI tự thêm tên nhân vật không làm chạy lại các trang đã xong; sửa hồ sơ/thuật ngữ/model là thay đổi đầu vào có chủ ý. Khóa cache mới thay thế khóa cũ, nên kết quả lưu bằng phiên bản cũ có thể cần xử lý lại một lần; không cần xóa thư viện.

Sau khi khởi động lại, các tác vụ nhỏ đang dở được đánh dấu đã dừng; hàng đợi tạo video khôi phục ở cấp chương và làm phần thiếu. Không để tác vụ nhỏ mang trạng thái chờ nhưng không có bộ chạy. Hủy chương dừng các yêu cầu tiếp theo, thay vì tiếp tục gửi rồi hủy từng trang.

Không tự gọi AI chỉ vì mở tab hoặc khởi động app. Nút tạo bù dùng bản dịch đang có, không chạy lại các bước đọc ảnh/dịch. Dữ liệu AI vẫn cần được duyệt, nhất là khi OCR/bản dịch thiếu hoặc thân phận nhân vật chưa rõ.

## Kiểm tra triển khai

- `crates/core/tests/story_memory.rs`: 14 ca với SQLite tạm và HTTP giả lập, gồm thứ tự chương, không đọc tương lai, giữ dữ kiện cũ, sửa/xóa/làm lại chương, giới hạn ngữ cảnh, giữ bản sửa tay, gộp tham chiếu/giọng/xưng hô, chọn cảnh theo quyết định thủ công, bộ nhớ cho cả hai chế độ và ngân sách/cache.
- Giao diện đã thử với dữ liệu giả lập: tạo bù theo thứ tự, sửa và lưu các nhóm dữ kiện, gộp trùng, xóa, chuyển chương khi có phản hồi chậm, bố cục 1000/1280px và console không có lỗi.
- Build frontend và `cargo check --workspace` đã qua. Bộ kiểm thử core đã chạy; các bài yêu cầu FFmpeg/VieNeu riêng vẫn theo cờ bỏ qua có sẵn.
- Chưa chạy AI trả phí hoặc tạo bù trên database truyện thật. Mở Cốt truyện và dùng nút tạo bù để cập nhật các chương cũ bằng cấu hình AI của bạn.
