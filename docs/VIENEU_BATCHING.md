# VieNeu dùng chung model

Các slot TTS trong một ứng dụng dùng chung một tiến trình Python cho VieNeu. Tiến trình giữ model giữa các lần gọi và nhận các yêu cầu theo lô. Chức năng nghe thử giọng cũng dùng tiến trình này.

Ứng dụng đợi tối đa 40 ms để gom các yêu cầu đang chờ. Mỗi lô chứa tối đa bốn yêu cầu, đồng thời tuân theo giới hạn slot đã chọn. Worker chia lời kể thành chunk, nhóm theo giọng, gọi \`infer_batch\` và ghép lại theo đúng mã đoạn, thứ tự chunk và đường dẫn audio. Các giọng khác nhau được xử lý thành nhóm riêng.

Tăng số slot không còn tạo thêm bản model VieNeu trong ứng dụng. Edge TTS tiếp tục dùng các worker độc lập. Nếu mở cả bản Việt và bản Anh, mỗi ứng dụng vẫn có tiến trình và model riêng.

Khi thiếu VRAM, worker thử giảm kích thước lô trong cùng model. Chunk đã đạt kiểm tra chất lượng được giữ lại, chỉ chunk lỗi được thử lại. Nếu lỗi CUDA vẫn còn ở lô một chunk, ứng dụng khởi động lại worker trước yêu cầu tiếp theo. Một lô không được chờ worker quá năm phút.

Hủy một yêu cầu không dừng các yêu cầu khác đang dùng model chung. Nếu toàn bộ yêu cầu của lô bị hủy, tiến trình được dừng để giải phóng GPU. Các phần audio đã hoàn tất được giữ theo cơ chế cache hiện có.

## Kiểm tra

Các kiểm thử worker nằm trong \`worker/tests/test_tts_batch.py\`. Kiểm thử Rust cho hàng đợi, mã kết quả và vòng đời tiến trình nằm trong \`crates/core/src/worker/vieneu_batch.rs\`.

Thay đổi source cần được đưa vào bản ứng dụng chạy thực tế để có hiệu lực. Việc thay đổi số slot trong bản cài cũ không tự đổi kiến trúc worker.
