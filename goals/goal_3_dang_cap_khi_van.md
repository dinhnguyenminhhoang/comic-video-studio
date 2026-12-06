# GOAL 3 — Làm lại toàn bộ: Đẳng Cấp Khí Vận, Ta Lặng Lẽ Tu Luyện Ngàn Năm / *Top Tier Providence* (`Ch 1–288`, VI + EN)

Kiểm tra và làm lại toàn diện bộ truyện **Đẳng cấp khí vận, ta lặng lẽ tu luyện ngàn năm** / **Top Tier Providence: Secretly Cultivate for a Thousand Years** (*顶级气运，悄悄修炼千年*) từ **Chương 1** đến **chương MANHUA mới nhất** (hiện tại là `Ch 288` trên AC.QQ `652765` / VortexScans) cho **CẢ HAI cơ sở dữ liệu**:
- **VI DB:** `C:\Users\detdev\Documents\ComicVideoStudio\library.db` (`series_id`: `d8bb0480-2a6a-5c1f-8582-95037018d87c`, `slug`: `dang-cap-khi-van-ta-lang-le-tu-luyen-ngan-nam`)
- **EN DB:** `C:\Users\detdev\Documents\ComicVideoStudio-EN\library.db` (`series_id`: `f963fb31-d6b7-52af-bc0c-970c2b2cce91`, `slug`: `top-tier-providence`)

---

## YÊU CẦU TỐI THƯỢNG — CHÍNH XÁC 500%, KHÔNG ĐƯỢC LỆCH 1MM NÀO

### BƯỚC 0 — Dọn sạch dữ liệu rác phát sinh khi test video
1. Xóa sạch toàn bộ nhân vật rác tự sinh (ví dụ `Hồ lô tinh đội nơ xanh`, `Hồ lô tinh tóc vàng`, `Nữ tử tóc nâu khoác áo choàng trắng`, `Thực thể hình người màu xanh lam`, `Hồ lô`, `Thiên Đế` tiếng Việt trong EN DB...) và xóa sạch `pages`, `panels`, `text_regions`, `script_segments`, `auto_runs`, `jobs` của `Ch 287–288` trên cả VI và EN DB.

### BƯỚC 1 — Rà soát & khóa bảng đối chiếu Manhua ↔ Truyện chữ (`alignment_map.json`, `Ch 1–288`)
- Đối chiếu các mốc neo manhua thực tế (**mỗi 15 chương một mốc** từ `Ch 1` đến `Ch 270`, và kiểm tra **TỪNG CHƯƠNG MỘT** cho `Ch 271–288` từ nguồn manhua thật AC.QQ / VortexScans / Mgeko) để xác nhận chính xác 100% từng chương `1..288` khớp ranh giới manhua (đặc biệt xác nhận `Ch 287–288`: Hình Hồng Tuyền tặng thiên thạch Bổ Thiên Thạch Oa Hoàng Cung, dây hồ lô cộng hưởng & Thất Hồ Lô Tinh / các hồ lô con, Thái Tố Thiên, Tiệt Giáo đại bại, Tình Quân hạ phàm, Thiên Đế, Bạch Y Phật).

### BƯỚC 2 — Xây lại Character Bible theo NÉT VẼ MANHUA THỰC TẾ (`character_bible.json`)
- Với **TOÀN BỘ** nhân vật từ `Ch 1–288` (Hàn Tuyệt, Hi Tuyền Tiên Tử, Hình Hồng Tuyền, Thường Nguyệt Nhi, Lý Khanh Tử, Chu Phàm, Mạc Phục Cừu, Dương Thiên Đông, Tuân Trường An, Tô Kỳ, Hắc Ngục Kê, Hỗn Độn Thiên Cẩu, Ngộ Đạo Kiếm, Thiên Đế, Bạch Y Phật, Thái Tố Thiên, Thiên Trạch Thái Tử, Thất Bảo Hồ Lô / các hồ lô tinh, Hàn Thác, Hàn Linh, Long Hạo, Kỳ Lệ, Phương Lương, Khương Dịch...):
  1. `appearance`: Vì `crates/core/src/story_memory.rs:911` cắt `appearance` ở `140` ký tự đầu cho `tier2`, nên **120 ký tự ĐẦU TIÊN** mô tả **CHÍNH XÁC NÉT VẼ MANHUA** (màu tóc, kiểu tóc, phụ kiện, màu đạo bào, hình dạng linh thú / hồ lô tinh / pháp tướng, biểu cảm đặc trưng) — tra từ Wiki manhua và đối chiếu ảnh manhua thật để vision KHÔNG BAO GIỜ đẻ ra `"Hồ lô tinh đội nơ xanh"` hay `"Nữ tử tóc nâu khoác áo choàng trắng"`.
  2. `aliases` (tối đa `16`, ưu tiên `6` cái hay gặp nhất lên đầu): BẮT BUỘC gồm đủ **Tên Hán Việt + Pinyin/Tiếng Anh chuẩn + Chữ Hán + Danh hiệu** (ví dụ `Hình Hồng Tuyền`: `["Hình Hồng Tuyền", "Xing Hongxuan", "Hongxuan", "邢红璇", "Hồng Tuyền", "Đạo lữ Hàn Tuyệt"]`).
  3. Ghi rõ tính cách cẩu đạo, khẩu khí hài hước/cẩn trọng của Hàn Tuyệt, và bảng xưng hô `pronouns` chuẩn giữa các cặp nhân vật (đạo lữ gọi `phu quân`/`nương tử`, đồ đệ gọi `sư phụ`, Hắc Ngục Kê gọi `lão đại`/`chủ nhân`, v.v.).

### BƯỚC 3 — Tổng hợp & kiểm định TUẦN TỰ TỪNG CHƯƠNG MỘT (`Ch 1 -> Ch 288`) cho bản VI
- Cập nhật chính xác dòng thời gian tu luyện (số năm bế quan, cảnh giới từng giai đoạn: Luyện Khí → ... → Đại Thừa → Độ Kiếp → Tán Tiên → Địa Tiên → Thiên Tiên → Chân Tiên → Kim Tiên → Thái Ất → Đại La → Chuẩn Thánh...), kết quả Mô Phỏng Thử Luyện, thư hệ thống, trạng thái từng đệ tử & phe phái (Ngọc Thanh Thánh Tông, Ẩn Môn, Thiên Đình, Phật Môn, Tiệt Giáo, Yêu Đình...).
- Sửa dứt điểm lỗi lặp `rolling_summary` từng xuất hiện ở các chương `126–130`, `172–175` — **MỖI CHƯƠNG `1..288`** phải có `rolling_summary` lũy tiến riêng biệt, không trùng lặp, không rò rỉ tương lai.
- Tuân thủ 100% struct Rust `MemoryDocument` (`crates/core/src/story_memory.rs::validate_document`):
  - `summary` (`<= 1800` ký tự, khớp `chapters.summary`), `rolling_summary` (`<= 4000` ký tự).
  - `characters` (`<= 24`), `relationships` (`<= 32`), `glossary` (**BẮT BUỘC MẢNG** `[{"term","translation","kind"}]`, `<= 40`), `events` (`<= 12`), `open_threads` (`<= 20`). Mọi chuỗi con `<= 500` ký tự.
- Cập nhật đầy đủ bảng `characters` (`description` có `Ngoại hình: ...` + `profile_json` đúng `CharacterProfile`) và `series.glossary_json`.

### BƯỚC 4 — Dịch & kiểm định chuẩn 100% bản EN (`Top Tier Providence`, `Ch 1–288`)
- Dịch chuẩn 100% sang tiếng Anh từ bản VI đã kiểm định với bộ từ điển EN thống nhất (`Han Jue`, `Xi Xuan Fairy`, `Xing Hongxuan`, `Chang Yue'er`, `Black Hell Chicken`, `Heavenly Emperor`, `White-Robed Buddha`, `Hidden Sect`, `Jade Pure Sect`...).
- `0` chữ Hán, `0` dấu tiếng Việt, `glossary` dạng mảng chuẩn, `stale = 0`.

### BƯỚC 5 — Kiểm định tự động & Đối chiếu sống với Manhua `Ch 287–288`
- Chạy script Python xác thực 100% `288/288` chương trên cả VI và EN DB theo đủ rule `validate_document` (`0` thiếu chương, `0` lặp `rolling_summary`, `0` stale, `0` nhân vật rác).
- Đối chiếu trực tiếp `Ch 287–288` với ảnh/thoại thực tế của Manhua `Ch 287–288` để chứng minh khớp 100% mọi nhân vật và tình tiết.
- **CHƯA tự ý render video** (chỉ báo cáo để duyệt; khi chạy video sau này: bản **VI** dùng `C:\workspace\personal\translate_end_to_end`, bản **EN** dùng `C:\workspace\personal\translate_end_to_end_en`).
