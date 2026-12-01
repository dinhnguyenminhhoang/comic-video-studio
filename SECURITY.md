# Bảo mật

## Phiên bản được hỗ trợ

Chỉ bản phát hành mới nhất và nhánh `main` được sửa lỗi bảo mật.

## Báo lỗ hổng

**Không mở issue công khai.** Vào tab **Security** của repo và chọn [**Report a vulnerability**](https://github.com/dinhnguyenminhhoang/comic-video-studio-/security/advisories/new) để gửi riêng cho người duy trì.

Nên kèm:

- Phiên bản ứng dụng và phiên bản Windows.
- Các bước tái hiện và ảnh hưởng.
- Bản vá đề xuất (nếu có).

Xóa API key, token và đường dẫn cá nhân khỏi log trước khi gửi. Dự án do tình nguyện duy trì nên không cam kết thời hạn phản hồi; lỗi sẽ được công bố sau khi có bản sửa.

## Phạm vi đáng chú ý

- Lưu và sử dụng API key, token Google Drive, YouTube.
- Tải và xử lý dữ liệu không tin cậy: trang web, file `.zip`/`.cbz`, ảnh.
- Gọi tiến trình ngoài: Python worker, FFmpeg.
- Quyền truy cập file của giao diện Tauri.

## Lưu ý cho người dùng

- Chỉ tải bộ cài từ [Releases](https://github.com/dinhnguyenminhhoang/comic-video-studio-/releases) của repo này.
- Bộ cài chưa được ký số nên Windows SmartScreen có thể cảnh báo.
- Nội dung gửi cho AI, TTS hoặc proxy tùy chỉnh đi tới dịch vụ bạn cấu hình; chỉ dùng proxy bạn tin cậy.
