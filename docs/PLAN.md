# Plan triển khai: App truyện tranh → video YouTube (Tauri 2 + Rust)

> Nguồn gốc: Claude Artifact (`Nov 28, 2026`). Lưu vào repo để làm tài liệu tham chiếu xuyên suốt các giai đoạn triển khai.

## 1. Mục tiêu và phạm vi
Bản 1.0 nhận một chương truyện tranh (ảnh), cho ra video thuyết minh tiếng Việt hoàn chỉnh, xem trước ngay trong app rồi đăng lên YouTube. App chạy trên Windows, tối ưu cho RTX 3050 4 GB. AI (hiểu ảnh, dịch, viết kịch bản, TTS) gọi qua API key người dùng nhập; OCR, xóa chữ và dựng video chạy tại máy.

Nguyên tắc xuyên suốt: mỗi bước lưu kết quả ra đĩa, người dùng sửa được trước khi sang bước sau, và chạy lại một bước không làm mất phần đã sửa ở các bước trước.

## 2. Quy trình end-to-end (10 bước & 3 điểm duyệt)
1. **Nhập chương** (`pages/`): Thư mục ảnh, `.zip`, `.cbz` → PNG chuẩn hóa, sắp thứ tự tự nhiên, hash từng file.
2. **Tách khung** (`panels.json`): Bbox + thứ tự đọc; cắt webtoon dài theo khoảng trắng.
3. **Phát hiện bong bóng + OCR** (`text_regions.json`): Vùng chữ, nội dung, độ tin cậy, khung chứa nó. *(Lưu ý: có thể bỏ OCR local ở MVP nếu để AI Vision đọc đa ngôn ngữ trực tiếp).*
4. **Xóa chữ / inpaint** (`clean/`): Trang sạch giữ nguyên ảnh gốc — **Điểm duyệt 1**.
5. **Hiểu nội dung (AI vision)** (`scenes.json`): Mô tả cảnh, nhân vật, ai nói câu nào, cảm xúc (JSON schema).
6. **Dịch thoại** (`translation.json`): Theo từng bong bóng + bảng thuật ngữ.
7. **Viết kịch bản thuyết minh** (`script.json` + tóm tắt chương): Danh sách đoạn gắn danh sách khung — **Điểm duyệt 2**.
8. **TTS** (`audio/`): WAV từng đoạn chuẩn hóa `loudnorm`, cache theo `hash(chữ + giọng + tham số)`.
9. **Dựng timeline + render** (`timeline.json`, `render/`): Preview 540p, Final 1080p MP4 + SRT — **Điểm duyệt 3**.
10. **Metadata + upload YouTube** (`publish.json`): AI gợi ý tiêu đề/mô tả/tag, upload resumable (chunk 8 MiB), khai báo `containsSyntheticMedia`.

## 3. Kiến trúc hệ thống
- **Lõi Rust (`crates/core`, `crates/cli`, `src-tauri`)**: Điều phối toàn bộ tác vụ (`tokio`, `sqlx` SQLite WAL, `reqwest`, `serde`, `keyring`, `tracing`). UI không giữ API key và không gọi API AI trực tiếp.
- **Giao diện (`src/`)**: React + TypeScript + Vite, Zustand, Tailwind CSS, dnd-kit, Konva, wavesurfer.js. Hiển thị ảnh qua Tauri asset protocol.
- **Sidecar**: Worker ảnh Python 3.11 (JSON Lines qua stdin/stdout, ONNX Runtime, đóng PyInstaller `onedir`), Worker TTS local, FFmpeg/ffprobe — gom trong cùng Windows Job Object.

## 4. Lộ trình triển khai (GĐ 0 → GĐ 6, ~11–13 tuần)
- **GĐ 0 · Xương sống (1 tuần):** Tauri 2 + React/TS/Vite, worker Python (`ping`, `ocr_page`), 1 lời gọi AI với key trong Credential Manager, TTS 1 câu, FFmpeg ra 10s MP4, test `.exe` trên máy Windows sạch.
- **GĐ 1 · Nền tảng (2 tuần):** SQLite + migration, workspace, job engine (resume/hủy/semaphore), Settings + lưu key, nhập chương, `pipeline-cli`, benchmark model OCR & inpaint.
- **GĐ 2 · Xử lý ảnh (2–3 tuần):** Tách khung, phát hiện chữ/OCR, inpaint theo tile, UI sửa khung/OCR/mask.
- **GĐ 3 · Tầng AI (2 tuần):** `LlmProvider` cho OpenAI/Anthropic/Gemini, structured output, hồ sơ nhân vật, thuật ngữ, kịch bản, chi phí.
- **GĐ 4 · Âm thanh & Video (2 tuần):** TTS API + local (`VieNeu-TTS` v3 Turbo), cache, timeline, render từng đoạn + nối `concat -c copy`, NVENC/libx264, SRT + burn-in.
- **GĐ 5 · YouTube (1 tuần):** OAuth Desktop loopback + PKCE, xử lý `invalid_grant`, upload resumable, thumbnail, metadata.
- **GĐ 6 · Đóng gói & ổn định (1–2 tuần):** Bộ cài NSIS, tải model kiểm SHA-256, `tauri-plugin-updater`, CI Windows, test sập nguồn → v1.0.
