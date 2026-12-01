# Đóng góp cho Comic Video Studio

Cảm ơn bạn đã quan tâm. Báo lỗi, đề xuất tính năng, sửa tài liệu và pull request đều được hoan nghênh. Tiếng Việt hoặc tiếng Anh đều được.

Khi tham gia, hãy tuân theo [Quy tắc ứng xử](CODE_OF_CONDUCT.md). Lỗ hổng bảo mật báo theo [SECURITY.md](SECURITY.md), không mở issue công khai.

## Trước khi bắt đầu

- Tìm trong [Issues](https://github.com/dinhnguyenminhhoang/comic-video-studio-/issues) xem việc đó đã được báo chưa.
- Với thay đổi lớn (tính năng mới, đổi kiến trúc, đổi schema), hãy mở issue để thống nhất hướng làm trước.

## Cài môi trường

Cần Windows và các thành phần trong mục [Yêu cầu](README.md#yêu-cầu) của README.

```powershell
git clone https://github.com/dinhnguyenminhhoang/comic-video-studio-.git
cd comic-video-studio-
pnpm install
uv sync --project worker --extra dev --python 3.11
pnpm tauri dev
```

## Kiểm tra trước khi gửi pull request

```powershell
pnpm build          # Type-check và build giao diện (chạy trước các lệnh Rust)
pnpm rust:check
pnpm rust:test
pnpm worker:test
```

- Một số test cần `ffmpeg` và `ffprobe` trong `PATH`.
- Test đánh dấu `#[ignore]` cần model, FFmpeg hoặc mạng; chỉ chạy khi thay đổi liên quan đến chúng.
- Sửa lỗi hoặc thêm hành vi mới thì thêm test tương ứng.

## Quy ước

- **Migration:** không sửa file đã có trong `migrations/` vì ứng dụng kiểm tra checksum trên database của người dùng. Hãy thêm file mới.
- **Xuống dòng:** dùng LF (đã đặt trong `.gitattributes`). Đổi sang CRLF làm sai checksum migration.
- **Prompt:** nằm trong `resources/prompts/` và được nhúng vào binary. Thay đổi lớn thì tạo phiên bản mới (`translate.v2.md` → `translate.v3.md`) rồi cập nhật `crates/core/src/ai/prompts.rs`.
- **Test:** không gọi API trả phí, không dùng key thật, không đụng workspace thật của người dùng. Dùng thư mục tạm và server giả trên `127.0.0.1`.
- **Mã nguồn:** theo kiểu của file đang sửa. Dự án chưa áp dụng `cargo fmt` toàn bộ, nên đừng định dạng lại những phần không liên quan.
- **Kiến trúc:** logic nghiệp vụ ở `crates/core`; `src-tauri` và `crates/cli` chỉ nối vào đó.

## Không đưa vào repo

- API key, token, file `.env`, database, log.
- Ảnh truyện, âm thanh, video hoặc nội dung có bản quyền, kể cả làm dữ liệu test.
- Model, binary FFmpeg, mã nguồn clone vào `third_party/`.
- Mã sao chép từ dự án GPL (xem [third_party/README.md](third_party/README.md)).

## Pull request

1. Fork và tạo nhánh từ `main`.
2. Viết commit theo [Conventional Commits](https://www.conventionalcommits.org/) (`feat:`, `fix:`, `docs:`, `test:`, `chore:`).
3. Giữ mỗi pull request cho một việc; mô tả thay đổi và cách đã kiểm tra.
4. Cập nhật tài liệu và mục **Chưa phát hành** trong [CHANGELOG.md](CHANGELOG.md) nếu người dùng thấy được thay đổi.

Đóng góp của bạn được phát hành theo [giấy phép MIT](LICENSE) của dự án.
