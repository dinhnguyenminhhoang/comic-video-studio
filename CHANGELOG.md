# Nhật ký thay đổi

Định dạng theo [Keep a Changelog](https://keepachangelog.com/vi/1.1.0/). Phiên bản trong mã nguồn dùng 3 số (`1.0.0`); tag phát hành đầu tiên là `v1.0.0.0`.

## [Chưa phát hành]

## [1.1.0] - 2026-12-03

### Thêm

- Giấy phép MIT, hướng dẫn đóng góp, quy tắc ứng xử, chính sách bảo mật.
- Mẫu issue và pull request, kiểm tra tự động bằng GitHub Actions, cập nhật thư viện bằng Dependabot.
- Tùy chọn độ phân giải xuất video 4K UHD (mặc định), 2K QHD và Full HD 1080p.
- Trường ngoại hình (`appearance`) cho nhân vật trong bộ nhớ truyện và nút duyệt nhanh các chương đang `stale`.
- Tùy chọn **Tạo mới từ đầu** (`fresh_rebuild`) khi sản xuất video chương để dựng lại toàn bộ dữ liệu thay vì tái sử dụng dữ liệu cũ.
- Hỗ trợ tạo **banner / thumbnail tập gộp** (gom khung từ các chương trong tập, tự điền nhãn `CHƯƠNG X–Y`), AI gợi ý metadata tập gộp và **đăng video tập gộp lên YouTube** ở Bước 9, Bước 10 và mục Tiến trình tự động.

### Sửa

- Giữ nhất quán tên nhân vật giữa các bước Hiểu ảnh, Dịch và Kịch bản; khớp tên gọi tắt tiếng Việt, giải mã ID `ai-*` trong `scenes`, và ưu tiên hồ sơ nhân vật có tên thật thay vì mô tả ngoại hình chung chung.
- Cải thiện chất lượng xuất video, timeline, TTS cục bộ và dọn dẹp thư mục tạm.
- Nâng cấp trình nhập truyện từ web (`web_import` & `ImportView`): trích xuất ảnh đa định dạng (HTML/JS/JSON/base64/srcset), tự động nhận số chương từ URL, tải ảnh bền bỉ có chuỗi `Referer` và tải tiếp (HTTP Range).
- Cải thiện chất lượng âm thanh & ghép video: ghép master WAV cả chương với micro-fade mượt, chuẩn hóa âm lượng TTS (`tts.rs`, `tts_local.py`) và tinh chỉnh ghép video VFR/concat.

## [1.0.0.0] - 2026-12-01

Bản phát hành đầu tiên.

### Thêm

- Thư viện bộ truyện và chương; nhập từ link web, `.zip`/`.cbz` hoặc thư mục ảnh.
- Tách khung, phát hiện và xóa chữ.
- AI hiểu ảnh, dịch, nhận diện người nói và cảm xúc; bộ nhớ truyện theo chương.
- Chế độ kể chuyện và lồng tiếng; giọng Edge TTS, VieNeu-TTS, OpenAI, Gemini hoặc API tương thích.
- Intro/outro, phụ đề SRT, nhạc nền, logo; xuất MP4 540p/1080p.
- Gộp chương và tự động theo dõi chương mới.
- Đăng YouTube, tạo thumbnail, đẩy Google Drive.

[Chưa phát hành]: https://github.com/dinhnguyenminhhoang/comic-video-studio-/compare/v1.1.0...HEAD
[1.1.0]: https://github.com/dinhnguyenminhhoang/comic-video-studio-/compare/v1.0.0.0...v1.1.0
[1.0.0.0]: https://github.com/dinhnguyenminhhoang/comic-video-studio-/releases/tag/v1.0.0.0
