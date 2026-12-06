# GOAL 4 — Làm lại toàn bộ: Vạn Cổ Chí Tôn / *The Ultimate of All Ages* (`Ch 1–588`, VI + EN)

Kiểm tra và làm lại toàn diện bộ truyện **vạn cổ chí tôn** / **The Ultimate of All Ages** (*万古至尊 / 这一世我要当至尊*) từ **Chương 1** đến **chương MANHUA mới nhất** (hiện tại là `Ch 588`) cho **CẢ HAI cơ sở dữ liệu**:
- **VI DB:** `C:\Users\detdev\Documents\ComicVideoStudio\library.db` (`series_id`: `b51eed3c-7f35-4b08-a729-120c41d9a020`, `slug`: `v-n-c-ch-t-n`)
- **EN DB:** `C:\Users\detdev\Documents\ComicVideoStudio-EN\library.db` (`series_id`: `ab02d3a4-b993-48a5-8e85-02d8c2862c55`, `slug`: `the-ultimate-of-all-ages`)

---

## YÊU CẦU TỐI THƯỢNG — CHÍNH XÁC 500%, KHÔNG ĐƯỢC LỆCH 1MM NÀO

### BƯỚC 0 — Dọn sạch dữ liệu rác phát sinh khi test video & Bảo toàn dữ liệu tốt cũ
1. Xóa sạch các nhân vật rác tự sinh (ví dụ `Người đàn ông râu đỏ mặc quân phục uy nghiêm`, `Nam nhân tóc vàng...`, `Người đàn ông tóc đen pha trắng đeo kính tròn` bên EN DB...) và xóa `text_regions`, `script_segments`, `auto_runs`, `jobs` lỗi của `Ch 587–588` trên cả VI & EN DB.
2. **GIỮ NGUYÊN** `ref_panel_ids_json` (62 nhân vật đã có ảnh mẫu khuôn mặt trên VI DB) và `pages` ảnh của các chương đã import trước đó (`1–570`), **KHÔNG** làm mất ảnh mẫu đã có!

### BƯỚC 1 — Rà soát & khóa bảng đối chiếu Manhua ↔ Truyện chữ (`alignment_map.json`, `Ch 1–588`)
- Rà soát toàn bộ `Ch 1–557` hiện có trong DB để phát hiện mọi chương bị lệch/thiếu ý/sai tên, VÀ đặc biệt khóa **CHÍNH XÁC TỪNG CHƯƠNG MỘT** đoạn `Ch 558–588` dựa trên ảnh/nội dung **MANHUA THỰC TẾ** (từ MangaKatana / ManhuaPlus / TheUltimateOfAllAges / trang truyện tranh VN — lưu ý `Ch 588` thực tế có cảnh Lý Vân Tiêu tinh luyện lôi đình thuộc tính thủy theo bí pháp Lục Giản Bác VÀ cảnh Lạc Vân Thường thấy ngọn núi bảo vật rồi đuổi theo con thỏ bay!).
- Không được đoán tỷ lệ manhua-novel; mỗi chương `558–588` phải khớp 100% sự kiện đầu-cuối của chính chương manhua đó.

### BƯỚC 2 — Hoàn thiện Character Bible chuẩn NÉT VẼ MANHUA (`character_bible.json`)
- Hiện tại `vạn cổ chí tôn` có tới `94/170` nhân vật bị trống `profile_json` và thiếu `appearance` chuẩn trong `story_memories`.
- Rà lại 100% danh sách nhân vật từ `Ch 1–588` (Lý Vân Tiêu/Cổ Phi Dương, Lạc Vân Thường, Khúc Hồng Nhan, Mộng Vô Ưu, Đinh Linh Nhi, Dương Địch, Phi Nghê, Tiêu Thanh Vương, Cố Thanh Thanh, Ninh Khả Nguyệt, Khương Sở Nhiên, Khương Nhược Băng, La Thanh Vân, Nhuận Tường, Nhan Long/Nhuận Long, Liêu Dương Băng, Cẩn Huyên, Bắc Minh Lai Phong, Lục Giản Bác, Thiết Lệ, Ung Thiên Vận, Mục Hoằng...):
  1. `appearance`: Vì `crates/core/src/story_memory.rs:911` cắt `appearance` ở `140` ký tự đầu cho `tier2`, nên **120 ký tự ĐẦU TIÊN** mô tả **CHÍNH XÁC NÉT VẼ MANHUA** (ví dụ: Lý Vân Tiêu: thiếu niên tóc tím sẫm dựng nhẹ, mắt sắc sảo, mặc thanh sam/chiến bào; Lạc Vân Thường: thiếu nữ tóc đỏ dài, mắt xanh lá, đeo kính...). Tránh tuyệt đối lỗi validator nhầm `"Nam nhân tóc tím"` không khớp với Lý Vân Tiêu!
  2. `aliases` (`<= 16`, `6` cái quan trọng nhất lên đầu): đủ **Hán Việt + Tiếng Anh/Pinyin** (`Li Yunxiao`, `Gu Feiyang`, `Luo Yunshang`, `Ning Keyue`, `Run Xiang`, `Yan Long`...) + Chữ Hán + Danh hiệu.
  3. Điền đầy đủ 100% `profile_json` theo đúng struct `CharacterProfile` (`0` nhân vật bị rỗng `profile_json`) và `description` (có `Ngoại hình: ...`).
  4. Thống nhất 100% tên nhân vật xuyên suốt 588 chương (ví dụ thống nhất Nhan Long / Nhuận Long qua `aliases`, không lúc gọi tên này lúc gọi tên khác).

### BƯỚC 3 — Kiểm định & chuẩn hóa TUẦN TỰ TỪNG CHƯƠNG (`Ch 1 -> Ch 588`) trên VI DB
- Rà soát và hoàn thiện từng chương `1..588`, đảm bảo:
  - Mạch tu vi, cấp bậc Thuật Luyện Sư, bảo vật (Giới Thần Bia, Ngũ Hành Đỉnh, Thanh Liên Địa Hỏa, Phượng Hoàng Chân Hỏa, Nguyệt Đồng, 24 Đông Hải Minh Nguyệt Châu...), phe phái, sống/chết cập nhật liền mạch từng chương, `0` rò rỉ tương lai.
  - Tuân thủ 100% struct Rust `MemoryDocument` (`crates/core/src/story_memory.rs::validate_document`):
    - `summary` (`<= 1800` ký tự, khớp `chapters.summary`), `rolling_summary` (`<= 4000` ký tự, riêng biệt từng chương).
    - `characters` (`<= 24`, có `appearance` manhua chuẩn), `relationships` (`<= 32`), `glossary` (**BẮT BUỘC MẢNG** `[{"term","translation","kind"}]`, `<= 40`), `events` (`<= 12`), `open_threads` (`<= 20`). Mọi chuỗi con `<= 500` ký tự.
  - Đầy đủ tiêu đề chương (`0` chương trống `title`), `stale = 0` trên toàn bộ `588/588` chương.

### BƯỚC 4 — Đồng bộ & kiểm định chuẩn 100% bản EN (`The Ultimate of All Ages`, `Ch 1–588`)
- Cập nhật lại toàn bộ bản EN `1–588`, `characters` (`profile_json` + `description` + `aliases`) và `glossary_json` khớp 1:1 với bản VI đã chuẩn hóa.
- `0` chữ Hán, `0` dấu tiếng Việt, `glossary` dạng mảng chuẩn, `stale = 0`.

### BƯỚC 5 — Kiểm định tự động & Đối chiếu sống với Manhua `Ch 587–588`
- Chạy script Python xác thực 100% `588/588` chương trên cả VI & EN DB (`0` lỗi `validate_document`, `0` rỗng `profile_json`, `0` thiếu chương, `0` stale, `0` nhân vật rác).
- Đối chiếu trực tiếp `Ch 587–588` với ảnh/thoại Manhua `Ch 587–588` để chứng minh khớp 100%.
- **CHƯA tự ý render video** (chỉ báo cáo để duyệt; khi chạy video sau này: bản **VI** dùng `C:\workspace\personal\translate_end_to_end`, bản **EN** dùng `C:\workspace\personal\translate_end_to_end_en`).
