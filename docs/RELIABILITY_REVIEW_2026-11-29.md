# Rà soát độ ổn định — 2026-11-29

Phạm vi: nhập ảnh, Hiểu ảnh/Dịch, Bộ nhớ truyện, kịch bản, TTS, timeline/render, khôi phục hàng đợi và giao diện khi đổi chương. Dữ liệu truyện thật được đọc để chẩn đoán, không bị xóa hoặc sửa bằng công cụ rà soát.

## Các lỗi được sửa

- Cache Hiểu ảnh/Dịch không còn phụ thuộc vào tên nhân vật mà chính lượt AI đó vừa phát hiện. Model, prompt, ảnh, hồ sơ/thuật ngữ do người dùng sửa và bộ nhớ chương trước vẫn là đầu vào cache. Chạy lại phần thiếu không gửi lại trang đã hoàn tất chỉ vì AI tự thêm tên.
- Phản hồi AI chỉ có một phần khung/câu hợp lệ được lưu phần tốt nhưng đánh dấu trang chưa hoàn tất. Cache thiếu không còn bị coi là thành công rồi lặp lại mãi khi chạy phần thiếu.
- Mỗi thư viện có khóa ở cấp hệ điều hành trước bước khôi phục jobs; hai bản cài/dev không được cùng mở hàng đợi trên một database. Trong một app, thao tác AI, TTS và render của cùng chương cũng được khóa để tránh chạy riêng cùng lúc với tự động.
- Hủy một chương dừng producer, không tiếp tục tạo các yêu cầu cho trang sau. Tác vụ đã hủy trước khi bắt đầu không thể bị chuyển lại thành chạy. Token được giải phóng khi future bị hủy; worker được kết thúc khi chủ sở hữu bị bỏ.
- Các tác vụ nhỏ đang dở khi đóng app được đánh dấu đã dừng. Khôi phục tự động thực hiện ở cấp chương. API thử lại cũ không còn tạo trạng thái chờ cho tác vụ không có bộ chạy.
- Cập nhật 30/11 theo yêu cầu sử dụng: bỏ mọi trần thời gian xử lý model đặt mặc định trong app, gồm 300 giây gộp, HTTP AI 240 giây, HTTP TTS 90 giây, Bộ nhớ truyện 90 giây và RPC worker 300 giây. Thời gian chờ cache giọng đọc cũng không làm tác vụ tự lỗi. Giữ timeout thiết lập kết nối mạng/khởi động worker và khả năng hủy. Provider/proxy vẫn có thể tự trả lỗi hoặc đóng kết nối.
- Bản nháp kịch bản AI chưa sửa tay/chưa có audio được tự xây lại khi lọc ảnh đổi. Đổi chế độ audio, hoặc thay bản có sửa tay/audio, vẫn cần xác nhận. Nút Chạy tiếp dùng cùng kiểm tra với Tạo toàn bộ video.
- Giao diện ghi rõ giai đoạn Bộ nhớ truyện sau khi đọc/dịch xong, có nút bỏ qua ghi nhớ, và tách các vùng trống khỏi số câu cần dịch. Kết quả đến chậm không được ghi đè màn hình chương khác. Bước kịch bản/render được tách trạng thái theo chương; trạng thái jobs phản hồi cũ không đè phản hồi mới.
- Runtime Python được tìm bằng đường dẫn tuyệt đối từ vị trí app/thư mục nguồn, không phụ thuộc thư mục chạy. Bản cài build tại máy có thể dùng venv đã có trong checkout. Máy khác hoặc khi di chuyển SDK cần cấu hình COMIC_WORKER_PYTHON.
- Các lần ghi cùng file dùng tên tạm riêng. Hai đoạn TTS có cùng khóa cache chỉ có một writer và một lần gọi dịch vụ, sau đó dùng chung audio đã hoàn tất.

## Bằng chứng kiểm tra

- `crates/core/tests/pipeline_recovery.rs`: hủy trước khi bắt đầu, khôi phục sau restart, không có job chờ giả, giữ nội dung sửa tay/audio, khóa chương/thư viện, thời gian chờ API không làm hết hạn xử lý, hủy worker và ghi file đồng thời.
- `crates/core/tests/ai_wait_policy.rs`: mô phỏng 900 giây xử lý trên cả OpenAI/Custom, Anthropic và Gemini; model cục bộ và tác vụ chờ chung cache giọng đọc không bị các mốc cũ ngắt giữa chừng. Chỉ bật đồng hồ giả cho bộ kiểm thử, không thay đổi giờ máy hoặc thêm giới hạn vào production.
- `crates/core/tests/workflow_audit.rs`: database mới đi đến MP4 thật; FFprobe xác nhận có audio/video và duration; không thiếu trang/audio theo coverage; không gọi lại AI khi chạy phần thiếu; thay hồ sơ thủ công có hiệu lực; hủy không gửi trang tiếp theo; TTS trùng chỉ gọi một lần.
- Các bài audit dùng HTTP AI/TTS giả lập trên loopback và keyring mock trong riêng process kiểm thử. Không gọi provider trả phí và không dùng Credential Manager thật cho các bài mới này. FFmpeg/FFprobe và worker thumbnail chạy thật ở các bài chấp nhận tương ứng.
- Worker Python có bộ kiểm thử riêng; chạy bằng venv đang có, không cài thêm gói hoặc đồng bộ lại môi trường.
- Kiểm thử giao diện dùng IPC giả lập để kiểm tra chuyển chương khi có phản hồi chậm, trạng thái tự động, bỏ qua/lỗi ghi nhớ và xác nhận chạy tiếp nội dung cần bảo vệ.

Kết quả cuối: `cargo test --workspace` có **302 bài qua, 0 lỗi, 5 bài mặc định bỏ qua**. Chạy riêng thêm 2 bài render, 1 bài thumbnail thực và 1 bài cao độ PCM/FFmpeg: cả 4 qua. Bài mô hình VieNeu thực còn được bỏ qua. Worker Python: **24 bài qua**. `cargo check --workspace` và build frontend qua; console của phiên kiểm thử giao diện không có lỗi. File log bộ Rust ở `target/review-final-core-20261129.log`.

## Dữ liệu và giới hạn nghiệm thu

Không cần xóa toàn bộ thư viện để áp dụng sửa lỗi. Cache AI dùng khóa mới nên cache từ phiên bản cũ có thể cần tạo lại một lần. Nếu muốn bắt đầu sạch, đóng tất cả bản app và đổi tên thư mục thư viện để giữ bản sao trước khi mở lại.

AI/TTS trong bài chạy toàn luồng là giả lập; chất lượng và độ sẵn sàng của provider thật chưa được nghiệm thu bằng lượt gọi trả phí. HTTP 429/524 từ proxy vẫn là lỗi dịch vụ bên ngoài. Mô hình VieNeu thực chưa được chạy trong đợt rà soát này.
