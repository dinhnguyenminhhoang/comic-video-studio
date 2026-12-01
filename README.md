# Comic Video Studio

[![CI](https://github.com/dinhnguyenminhhoang/comic-video-studio-/actions/workflows/ci.yml/badge.svg)](https://github.com/dinhnguyenminhhoang/comic-video-studio-/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/dinhnguyenminhhoang/comic-video-studio-)](https://github.com/dinhnguyenminhhoang/comic-video-studio-/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

Ứng dụng desktop cho Windows biến chương truyện tranh thành video tiếng Việt: tách khung, đọc và dịch thoại bằng AI, viết lời kể hoặc lồng tiếng, tạo giọng đọc và render MP4 (540p hoặc 1080p).

Công nghệ: Tauri 2, Rust, React + TypeScript, Python worker, SQLite, FFmpeg.

## Tính năng

- **Thư viện:** tạo, đổi tên, xóa bộ truyện và chương; xem tiến độ và video.
- **Nhập chương:** từ link web, `.zip`/`.cbz` hoặc thư mục ảnh.
- **Xử lý ảnh:** tách khung, phát hiện chữ, xóa chữ.
- **AI:** hiểu ảnh, dịch, nhận diện người nói và cảm xúc, bỏ trang quảng cáo/credit.
- **Bộ nhớ truyện:** tự tóm tắt và nén mạch truyện từ bản dịch cho cả hai chế độ; tab **Cốt truyện** sửa dữ kiện theo chương, tạo bù và gộp nhân vật trùng. AI chỉ lấy bộ nhớ trước số chương đang làm.
- **Hai chế độ audio:** kể chuyện (review) và lồng tiếng (mỗi nhân vật một giọng).
- **Ngôn ngữ & giọng điệu:** phương ngữ, từ trend, teencode, mức chửi thề, từ cấm.
- **Giọng đọc:** Edge TTS, VieNeu-TTS, OpenAI, Gemini hoặc API tương thích.
- **Tự động hóa:** một nút tạo video; theo dõi bộ truyện và tải chương mới theo lịch.
- **Gộp chương:** ghép nhiều chương thành một video theo khoảng A–B, hoặc tự đi từ link bộ truyện theo bước nhảy tới chương mới nhất.
- **Xuất bản:** phụ đề SRT, nhạc nền, logo, đẩy Google Drive.
- **Đăng YouTube:** kết nối kênh bằng OAuth, soạn hoặc để AI gợi ý tiêu đề/mô tả/thẻ, tải lên theo phần và tiếp tục được khi gián đoạn, đặt thumbnail, hẹn giờ công khai.
- **Thumbnail YouTube:** tự ghép ảnh truyện thành 3 bố cục 16:9, chữ tiếng Việt, JPG 3840×2160 dưới 2 MB; chọn ảnh chính trong màn hình Xuất video.

## Yêu cầu

| Thành phần | Ghi chú |
| --- | --- |
| Windows | Tối ưu cho GPU 4 GB VRAM |
| Node.js, pnpm | Giao diện |
| Rust stable (MSVC) | Kèm Visual Studio Build Tools, mục *Desktop development with C++* |
| uv, Python 3.11 | Worker xử lý ảnh và giọng đọc |
| FFmpeg, ffprobe | Có trong `PATH` hoặc đặt ở `src-tauri/binaries/` (xem README trong thư mục đó) |
| API key AI | Cho hiểu ảnh, dịch, viết kịch bản |

## Cài đặt

Bộ cài Windows có ở [Releases](https://github.com/dinhnguyenminhhoang/comic-video-studio-/releases/latest). Bộ cài không kèm Python worker và FFmpeg; xem hướng dẫn trong ghi chú phát hành.

Chạy từ mã nguồn:

```powershell
git clone https://github.com/dinhnguyenminhhoang/comic-video-studio-.git
cd comic-video-studio-
pnpm install
uv sync --project worker --extra dev --python 3.11

# Tùy chọn: giọng VieNeu chạy trên máy
uv sync --project worker --extra vieneu --inexact

pnpm tauri dev
```

Nếu chạy lại `uv sync` ở chế độ đồng bộ chính xác, nhớ kèm `--extra vieneu` để không mất SDK.

## Cấu hình lần đầu

1. Mở **Cài đặt AI & API**.
2. Nhập API key (OpenAI, Anthropic, Gemini hoặc Custom). Bấm **Thêm Custom Proxy** để tạo Custom 1, 2, 3…; mỗi cấu hình có tên, Base URL và key riêng. Key được lưu trong Windows Credential Manager.
3. Chọn provider/proxy và model cho từng tác vụ: hiểu ảnh, dịch, kịch bản, metadata. Mục **Giọng đọc TTS** chọn proxy khi tạo giọng qua Custom Proxy. Bấm **Lưu cấu hình**; cấu hình Custom cũ được giữ lại thành Custom 1.
4. Đặt giới hạn chi phí theo ngày và theo chương (không tính chi phí giọng đọc).
5. Tùy chọn: cấu hình Google Drive.
6. Tùy chọn: kết nối kênh YouTube (xem [hướng dẫn](docs/PROJECT_SETTINGS.md#đăng-youtube)).

## Quy trình sử dụng

### Nhanh

1. **Thư viện → Bộ truyện mới**.
2. **Cài đặt bộ truyện:** nhân vật, phong cách, giọng đọc, tab **Tự động**, rồi lưu.
3. Nhập chương.
4. Bấm **Tạo toàn bộ video** (xuất 1080p, không dừng để duyệt).

### Từng bước

| Bước | Màn hình | Việc cần làm |
| --- | --- | --- |
| 1 | Nhập chương | Tải ảnh, kiểm tra thứ tự trang |
| 2 | Tách khung | Tách cả chương, sửa khung sai |
| 3–4 | Xóa chữ | Từng trang: phát hiện chữ, sửa mask, xóa |
| 5–6 | Hiểu ảnh & Dịch | Chạy hai bước, sửa bản dịch |
| 7–8 | Kịch bản & Giọng | Tạo kịch bản, duyệt, tạo giọng đọc |
| 9 | Xuất video | Đồng bộ timeline, xem trước 540p, render 1080p |
| 10 | Đăng YouTube | Kiểm tra thông tin video, chọn chế độ hiển thị, đăng |

Làm bước 2 và 3 **trước** bước 5. Phát hiện chữ lại sau khi dịch sẽ xóa bản dịch chưa sửa tay.

### Tự động lấy chương mới

Cấu hình tại **Cài đặt bộ truyện → Tự động**, theo trang danh sách chương hoặc mẫu link `{n}`.

### Gộp chương

Đặt **Số chương mỗi video** trong tab Tự động để làm lần lượt từng nhóm, hoặc gộp tay ở **Tiến trình tự động**. Chi tiết: [Gộp chương](docs/PROJECT_SETTINGS.md#gộp-chương).

## Cấu trúc dự án

```text
.
├── crates/
│   ├── core/          # pipeline-core: DB, job engine, AI, TTS, render, tự động hóa
│   └── cli/           # pipeline-cli chạy không giao diện
├── src-tauri/         # Ứng dụng Tauri
├── src/               # React + TypeScript + Tailwind + Zustand
├── worker/            # Python worker (JSON Lines qua stdin/stdout)
├── migrations/        # Migration SQLite
├── resources/prompts/ # Prompt AI, nhúng vào binary
├── third_party/       # Model/công cụ ngoài (không commit)
└── docs/              # Tài liệu
```

## Dữ liệu

| Nội dung | Vị trí |
| --- | --- |
| Workspace | `Documents/ComicVideoStudio/` |
| Database | `library.db` |
| File của chương | `series/<bộ>/chapters/<số>/` (`pages`, `clean`, `masks`, `ai`, `audio`, `render`) |
| Model | `%LOCALAPPDATA%/ComicVideoStudio/models` |

Đặt biến `COMIC_WORKER_PYTHON` nếu muốn dùng Python worker ở đường dẫn khác.

## Phát triển

```powershell
pnpm dev            # Chỉ giao diện
pnpm build          # Type-check và build giao diện
pnpm rust:check     # cargo check --workspace
pnpm rust:test      # cargo test --workspace
pnpm worker:test    # Test Python worker
```

### CLI

```powershell
cargo run -p pipeline-cli -- init-workspace
cargo run -p pipeline-cli -- doctor
cargo run -p pipeline-cli -- --help
```

## Xử lý sự cố

| Hiện tượng | Cách xử lý |
| --- | --- |
| Không thấy FFmpeg | Thêm vào `PATH` hoặc `src-tauri/binaries/` |
| Không thấy Python worker | Chạy lại `uv sync` |
| Lỗi kết nối AI, HTTP 5xx | Kiểm tra mạng/proxy, bấm nút **phần thiếu** |
| Edge báo *No audio was received* | Chạy lại, hoặc chuyển sang VieNeu |
| Video thiếu trang | Xem cảnh báo ở bước 9 |
| Vượt ngân sách | Tăng giới hạn trong Cài đặt AI & API |

## Giới hạn hiện tại

- Tự động hóa chỉ chạy khi ứng dụng đang mở.
- Không vượt CAPTCHA/chống bot. Đọc được ảnh HTML và danh sách ảnh MangaReader nhúng trong `ts_reader.run(...)`; các trang cần chạy JavaScript khác chưa được hỗ trợ.
- Đăng YouTube phải bấm tay ở bước 10; tạo video tự động không tự đăng. Chưa tải phụ đề SRT lên YouTube.
- Video gộp chưa đăng được ở Bước 10, chưa tự tạo thumbnail và chưa tự đẩy Google Drive.
- Bộ nhớ tự động cần số chương dạng số (ví dụ `12`, `12.5`); chương đặc biệt có tên không được dùng làm ngữ cảnh chương khác. AI dùng model Dịch; kết quả cần được kiểm tra khi thiếu dữ liệu hoặc có suy luận sai.
- Xóa chữ thủ công phải làm từng trang.

## Bản quyền nội dung

Chỉ sử dụng nội dung bạn có quyền khai thác. Truyện và video đăng lại có thể bị khiếu nại bản quyền.

## Đóng góp

Xem [hướng dẫn đóng góp](CONTRIBUTING.md), [quy tắc ứng xử](CODE_OF_CONDUCT.md) và [chính sách bảo mật](SECURITY.md). Thay đổi giữa các phiên bản ghi ở [CHANGELOG](CHANGELOG.md).

## Giấy phép

Mã nguồn phát hành theo [giấy phép MIT](LICENSE).

Giấy phép này không bao gồm thành phần bên thứ ba. Thư viện, FFmpeg, model (LaMa, VieNeu-TTS…) và dịch vụ AI/TTS giữ giấy phép và điều khoản riêng; ví dụ `edge-tts` dùng LGPL-3.0 và một số công cụ trong [third_party](third_party/README.md) dùng GPL-3.0. Hãy kiểm tra trước khi phân phối lại.

## Tài liệu

- [Tối ưu tốc độ, đo thực tế và các kiểm tra](docs/PERFORMANCE_2026-11-30.md)
- [Kế hoạch và kiến trúc](docs/PLAN.md)
- [Cài đặt dự án và hành vi chi tiết](docs/PROJECT_SETTINGS.md)
- [Bộ nhớ truyện và cách tạo bù](docs/STORY_MEMORY.md)
