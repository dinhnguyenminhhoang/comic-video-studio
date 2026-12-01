# Tối ưu flow tạo video — 2026-11-30

## Dữ liệu trước thay đổi

Đối chiếu lịch sử chương 557: khoảng 97,7 phút từ tác vụ nhập đầu tiên đến MP4 cuối cùng. Khoảng này gồm thời gian dừng, lỗi render cũ và thao tác chạy lại; không phải một lượt tự động liên tục.

| Công đoạn | Thời gian quan sát | Ghi chú |
| --- | ---: | --- |
| Tách khung | 1 phút 42 giây | 142 ảnh |
| Vision và dịch | Khoảng 30 phút | Hai bước đã chạy chồng ở màn hình thủ công; 74 job Vision lỗi HTTP 429 |
| Kịch bản | 22 phút 45 giây | 136 lượt AI tuần tự |
| TTS | 34 phút 46 giây | Chạy chồng với kịch bản; mỗi đoạn tạo lại Python và model |
| Render thành công | 8 phút 54 giây | CPU/libx264, dùng lại 9 đoạn cũ; đoạn cuối mất 171 giây |

Log có 105 kết quả Vision thành công lặp cùng input hash. Chưa thể quy toàn bộ số này cho cache vì thao tác yêu cầu làm lại toàn bộ cũng chủ động gọi AI lại.

## Flow mới

```mermaid
flowchart LR
  A[Chuẩn bị ảnh] --> B[Vision theo lô nhỏ]
  B -->|Lô đã lưu| C[Dịch ngay khi ảnh khác còn được phân tích]
  C --> D[Kịch bản theo lô và đúng ngân sách thời lượng]
  D -->|Đoạn mới đã lưu| E[TTS giữ model trong bộ nhớ]
  E --> F[Render từng khung với phụ đề và logo]
  F --> G[Ghép bằng stream copy và trộn nhạc nếu có]
```

Flow tự động dùng chung `run_vision_translate_chapter` và `generate_script_with_speech` với màn hình thủ công. Vision/Dịch chạy chồng, tiếp theo Kịch bản/TTS chạy chồng; không mặc định bắt cả bốn bước chạy đồng thời khi dữ liệu chưa sẵn sàng.

### Worker TTS

- Mỗi JobEngine giữ một pool Python cho giọng đọc; các đoạn dùng lại cùng process và model VieNeu.
- Giữ nguyên model v3 Turbo, backend ONNX/CPU và giọng đã chọn. Không tự chuyển sang model hoặc precision có chất lượng khác.
- Khi RPC bị hủy, process đang xử lý bị loại khỏi pool và bị dừng; lần sau tạo process mới. Không nhận nhầm phản hồi cũ cho đoạn tiếp theo.
- Kiểm tra ID phản hồi, khởi động lại worker đã thoát và tiếp tục giữ khóa cache theo nội dung/giọng/cấu hình.

### AI và cache

- Gộp tối đa bốn trang nhỏ liền nhau, vẫn giới hạn sáu ảnh cho Vision, 30 dòng cho dịch và 12 khung cho kịch bản. Trang lớn vẫn chia nhỏ.
- Kiểm tra cache từng trang cũ trước khi gộp, giữ checkpoint tương thích với dữ liệu trước nâng cấp.
- Các lô kịch bản vẫn nối tiếp nhau để giữ mạch kể. Phần chưa dịch/đọc đủ vẫn báo thiếu và giữ phần hợp lệ đã lưu.
- Khóa cùng đầu vào trong một JobEngine để hai lệnh đồng thời không gửi trùng yêu cầu trả phí. Lệnh làm lại toàn bộ vẫn có hiệu lực.
- Dùng lại HTTP client và connection pool.
- Hàng đợi theo kết nối provider dùng chung giữa các bước và chương: nhận `Retry-After` dạng số/ngày HTTP và cooldown trong thông báo proxy, hạ concurrency khi gặp 429, tăng lại dần sau các lượt thành công. Hủy khi đang chờ vẫn hoạt động. Không thêm trần thời gian suy luận model.

### Thời lượng

Bỏ mức tối thiểu 30 từ cho từng trang. Ngân sách từ chia tỷ lệ cho cả chương; một đoạn có thể kể chung nhiều khung liền nhau. Ước lượng tốc độ từ các mẫu audio đã có của đúng giọng/backend, chuẩn hóa tốc độ đọc; nếu chưa đủ mẫu dùng mức 260 tiếng/phút trước điều chỉnh speed.

Ngân sách được lưu trong `ai/narration_budget.json` theo thời lượng, cấu hình TTS và lựa chọn nội dung. Chạy tiếp giữ ngân sách đó, tránh model vừa đọc xong vài đoạn làm thay đổi hash của các lô đã hoàn tất. Flow có giọng đọc dùng đúng cấu hình TTS của lượt chạy, kể cả cấu hình chưa lưu cho bộ truyện.

Thời lượng là mục tiêu gần đúng do tốc độ thực tế và nhịp nghỉ thay đổi. Không tự viết lại hoặc cắt audio/kịch bản đã làm xong để ép video cũ về thời lượng mới.

### Render

- Thử mở encoder thật theo thứ tự NVENC, Intel Quick Sync, libx264. Máy kiểm tra có NVENC không tương thích driver, còn `h264_qsv` hoạt động; không thay driver hệ thống.
- Phụ đề được cắt theo thời gian tương đối của từng clip; cue cắt ngang ranh giới vẫn được chia đúng. Logo được áp sau hiệu ứng chuyển động.
- Video được mã hóa một lần, dùng chung encoder cho các khung tĩnh hoặc riêng từng clip chuyển động. Ghép clip/đoạn và video cuối bằng stream copy; bước trộn nhạc chỉ mã hóa audio.
- Với tối đa tám khung tĩnh trong một đoạn, dùng chung một tiến trình FFmpeg để ghép ảnh, gắn phụ đề/logo và mux audio. Các đoạn chuyển động hoặc nhiều đầu vào hơn vẫn dùng nhánh từng clip để giữ mức dùng bộ nhớ có giới hạn.
- Cache phần video bao gồm nội dung phụ đề, hash ảnh logo, vị trí/độ mờ và encoder. Thay phụ đề hoặc logo không dùng nhầm phần video cũ.
- Giữ bản sửa một job bao trọn các clip, ghép và mux audio của một đoạn; lỗi nhiều khung không bị báo nhầm `cancelled`.

## Kiểm chứng

- Bộ hồi quy core kiểm tra AI, bộ nhớ truyện, cache, phục hồi, hàng đợi, audio, xuất bản và luồng tạo video bằng HTTP/audio giả lập trên loopback.
- Test mới kiểm tra giảm số request, giữ thứ tự và checkpoint cũ, phân bổ ngân sách, tốc độ giọng đọc, truyền `Retry-After` trên bốn transport, cooldown dùng chung, hủy và dùng lại worker.
- FFmpeg thật: 540p/1080p, nhiều clip, lỗi mux/concat, cache khi chạy tiếp, logo và SRT trên static/zoom/scroll. So hash packet video giữa part và MP4 cuối để xác nhận không mã hóa lại.
- Benchmark chương thật dùng bản sao SQLite và timeline riêng dưới `.playwright-mcp/speed-audit/`; ảnh/audio nguồn chỉ được đọc. Không gửi nội dung chương cho API AI trong benchmark này.

Lệnh hồi quy:

```powershell
cargo test -p pipeline-core --lib --tests
cargo test -p pipeline-core --test render_jobs -- --ignored --test-threads=1
pnpm build
pnpm tauri build
```

Các phép đo render/TTS riêng không xác nhận thời gian toàn bộ flow với proxy thật. Tổng thời gian còn phụ thuộc hạn mức provider, tốc độ phản hồi, số trang, nội dung và thời lượng video.

## Kết quả đo bản cuối

Máy kiểm tra: Intel Core i5-12450H, khoảng 24 GB RAM, RTX 3050 Laptop 4 GB và Intel UHD. Lượt render mới dùng `h264_qsv`.

| Phép đo | Kết quả |
| --- | --- |
| Chương thật, 136 đoạn / 166 khung, 1080p, phụ đề và logo | 368,193 giây — khoảng 6 phút 08 giây |
| Phần video dùng lại từ cache trong phép đo | 0; dựng mới đủ 136 đoạn |
| So với lượt render trước 8 phút 54 giây | Giảm khoảng 31%; lượt cũ còn dùng lại 9 đoạn |
| File cuối | H.264 1920×1080, AAC stereo 48 kHz, khoảng 15 phút 23 giây, 64,4 MB |
| RPC VieNeu thật, ba lượt trong cùng worker | 8,319 giây; 5,351 giây; 6,458 giây |
| Audio thô của ba lượt TTS | Khoảng 7,9–8,2 giây, đúng giọng Ngọc Huyền |

Phép đo sử dụng audio/kịch bản đã có để tách riêng chi phí render, không phải lượt tạo mới từ ảnh với AI thật. Lượt đo có chạy đồng thời với build release, nên đây là số quan sát trên máy, không phải benchmark phòng thí nghiệm.

Bộ hồi quy ban đầu: 320 test đạt. Sau các chỉnh sửa cuối, 8 kiểm tra tốc độ/phục hồi, 8 kiểm tra flow và 5 kiểm tra FFmpeg đều đạt; bản release chạy thêm toàn bộ 10 kiểm tra tốc độ gồm hai phép đo thật đều đạt. Build giao diện và installer NSIS thành công.

Để tạo bản sao benchmark mới:

```powershell
python scripts/prepare_render_benchmark.py --chapter <chapter-uuid>
$bench = Get-Content .playwright-mcp/speed-audit/latest-snapshot.json -Raw | ConvertFrom-Json
$env:COMIC_BENCH_WORKSPACE = $bench.workspace
$env:COMIC_BENCH_CHAPTER = $bench.chapter_id
cargo test -p pipeline-core --release --test speed_pipeline live_saved_chapter_render_benchmark -- --ignored --nocapture
```

Chi tiết số đo tại `.playwright-mcp/speed-audit/final-measurements.json`; nguồn dữ liệu gốc không bị ghi đè. Bản EXE đang cài đã được sao lưu trước khi thay bằng bản build mới và kiểm tra SHA-256 khớp nhau.
