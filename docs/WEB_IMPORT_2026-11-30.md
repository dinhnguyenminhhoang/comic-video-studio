# Nhập ảnh ThunderScans / MangaReader — 2026-11-30

## Nguyên nhân

Trang `https://en-thunderscans.com/the-eternal-supreme-chapter-588/` trả HTTP 200 nhưng phần `readerarea` trong HTML không có thẻ ảnh truyện. Danh sách ảnh nằm trong JSON truyền cho `ts_reader.run(...)`. Bộ nhập cũ chỉ quét `<img>`, nên bỏ qua ảnh thật và có thể chỉ thấy ảnh giao diện/bìa xung quanh.

Tại thời điểm kiểm tra, cấu hình có `protected: false`, một nguồn `Server 1`, gồm tám ảnh WebP rộng 800 px. Ảnh đầu cao 11.819 px, ảnh cuối cao 7.652 px. Đây là các ảnh dài, không phải tám khung truyện.

## Thay đổi

- Đọc JSON literal của MangaReader trong các thẻ script nội tuyến; không thực thi JavaScript.
- Ưu tiên danh sách ảnh của reader thay vì trộn thêm bìa và ảnh giao diện.
- Chọn nguồn mặc định; giữ thứ tự, bỏ URL trùng và áp bộ lọc URL giống ảnh HTML thường.
- Không lấy URL từ cấu hình reader đánh dấu bị khóa; giữ cơ chế phát hiện CAPTCHA hiện có.
- Dùng URL sau chuyển hướng làm địa chỉ gốc và Referer cho ảnh tương đối.
- Giao diện nhập web báo số ảnh tải lỗi để người dùng biết cần chạy tiếp.

## Kiểm tra

- Test tái hiện lỗi cũ: chỉ nhận ảnh bìa thay vì hai ảnh truyện nằm trong script; test thất bại trước bản sửa.
- Sáu test parser kiểm tra HTML cũ, JSON MangaReader, nguồn mặc định, thứ tự, loại trùng, URL tương đối, bộ lọc, JSON không hợp lệ và reader trống/bị khóa.
- Test loopback nhập qua HTTP redirect, xác nhận Referer đúng, chỉ tải ảnh của nguồn đã chọn; nhập lại không thêm trang trùng.
- Test thực tế tải đủ tám ảnh WebP của URL chương 588 vào thư viện tạm, xác nhận kích thước, thứ tự và file đã lưu. Không ghi vào thư viện đang sử dụng.

```powershell
cargo test -p pipeline-core --lib web_import::tests
cargo test -p pipeline-core --test web_reader
cargo test -p pipeline-core --test web_reader live_thunderscans_588_imports_all_eight_long_images -- --ignored --nocapture
pnpm build
pnpm tauri build
```

Phạm vi hỗ trợ là cấu hình JSON MangaReader có sẵn trong HTML; không phải trình duyệt chạy mọi loại trang JavaScript. Bản sửa không tự xóa hoặc thay ảnh/kịch bản/audio đã nhập trước đó.
