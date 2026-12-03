# Nhật ký thay đổi

Định dạng theo [Keep a Changelog](https://keepachangelog.com/vi/1.1.0/). Phiên bản trong mã nguồn dùng 3 số (`1.0.0`); tag phát hành đầu tiên là `v1.0.0.0`.

## [Chưa phát hành]

## [1.2.0] - 2026-12-03

### Thêm

- Mục **Bước 9b · Video Short**: cắt Video Short từ timeline theo cao trào bằng AI hoặc thuật toán nhịp kịch tính, mở đầu/kết thúc riêng khác video chính, xuất khung hình dọc `9:16` hoặc ngang `16:9`, cùng tùy chọn tự xuất Short ngay trong Bước 9 và quy trình tự động.
- Tab **Đăng Video Short lên YouTube** trong Bước 10 hỗ trợ đăng lẻ từng phần hoặc đăng hàng loạt kèm phụ đề `.srt`.
- Đồng bộ **Google Drive cho Video Short** và tự động tổ chức cây thư mục 3 tầng `video/<Bộ truyện>/Chương <số>/` và `shorts/<Bộ truyện>/Chương <số>/`.
- Chức năng **dọn dẹp file local an toàn** sau khi đã xác nhận đẩy lên Google Drive (theo chương tại Bước 9 / 9b hoặc quét dọn toàn bộ tại Cài đặt, tự động giữ lại file đã sửa sau upload, chương đang chạy hoặc video 1080p đang chờ ghép tổng hợp).

### Sửa

- Lọc bỏ câu giữ chỗ rác khi gộp tính cách/khẩu khí (`merge_trait_text`) và ưu tiên sắp xếp `visual_character_roster` theo các nhân vật hoạt động ở arc gần nhất trong `character_guard` để giữ nhất quán 100% tên, ngoại hình, tính cách và xưng hô ở các chương dài kỳ.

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

[Chưa phát hành]: https://github.com/dinhnguyenminhhoang/comic-video-studio-/compare/v1.2.0...HEAD
[1.2.0]: https://github.com/dinhnguyenminhhoang/comic-video-studio-/compare/v1.1.0...v1.2.0
[1.1.0]: https://github.com/dinhnguyenminhhoang/comic-video-studio-/compare/v1.0.0.0...v1.1.0
[1.0.0.0]: https://github.com/dinhnguyenminhhoang/comic-video-studio-/releases/tag/v1.0.0.0
