# GOAL 2 — Làm lại toàn bộ: Đồ Đệ Ta Đều Là Đại Phản Phái / *My Disciples Are All Big Villains* (`Ch 1–590`, VI + EN)

Kiểm tra và làm lại toàn diện bộ truyện **Đồ đệ ta đều là đại phản phái** / **My Disciples Are All Big Villains** (*我的徒弟都是大反派*) từ **Chương 1** đến **chương MANHUA mới nhất** (hiện tại là `Ch 590`) cho **CẢ HAI cơ sở dữ liệu**:
- **VI DB:** `C:\Users\detdev\Documents\ComicVideoStudio\library.db` (`series_id`: `9713867d-bfc7-4b84-a206-ea3913216cf6`, `slug`: `ta-u-l-i-ph-n-ph-i`)
- **EN DB:** `C:\Users\detdev\Documents\ComicVideoStudio-EN\library.db` (`series_id`: `bac7eae2-106b-5d10-a2cd-64072ab3e182`, `slug`: `my-disciples-are-all-big-villains`)

---

## YÊU CẦU TỐI THƯỢNG — CHÍNH XÁC 500%, KHÔNG ĐƯỢC LỆCH 1MM NÀO

### BƯỚC 0 — Dọn sạch dữ liệu rác phát sinh khi test video
1. Xóa sạch toàn bộ nhân vật rác tự sinh (ví dụ `Lão nhân tóc bạc đeo kính`, `Nam tử tóc xám dài, mắt đỏ, mặc hắc bào`, `Nam tử áo vàng, tóc nâu`, `Lục Châu` tiếng Việt trong EN DB...) và xóa sạch `pages`, `panels`, `text_regions`, `script_segments`, `auto_runs`, `jobs` của `Ch 589–590` trên cả VI và EN DB.

### BƯỚC 1 — Rà soát & khóa bảng đối chiếu Manhua ↔ Truyện chữ (`alignment_map.json`, `Ch 1–590`)
- Kiểm tra chéo mốc neo manhua thực tế (**mỗi 20 chương một mốc** từ `Ch 1` đến `Ch 570`, và kiểm tra **TỪNG CHƯƠNG MỘT** cho `Ch 571–590` từ nguồn manhua thật như AC.QQ / Mgeko / ManhuaPlus / trang truyện tranh VN) để xác nhận 100% từng chương `1..590` khớp đúng ranh giới manhua (không có chương nào bị dịch lệch, cắt đôi sai, hay lệch tên).
- Đặc biệt kiểm tra kỹ các chương bị tách phần (như `Ch 528`, `Ch 545`, `Ch 588–590`: Hành Cừ Kiếm Phái, Lục Hồng, Đỉnh Song Thạch, Ngu Thượng Nhung, Lưu Vân Bạch, Tư Vô Nhai, Giang Ái Kiếm, Hoàng Thời Tiết, Chu Hữu Tài, Lận Tín, Lục Châu).

### BƯỚC 2 — Xây lại Character Bible theo NÉT VẼ MANHUA THỰC TẾ (`character_bible.json`)
- Đây là nguyên nhân chính khiến video `Ch 589` gọi sai **Ngu Thượng Nhung** thành `"Nam tử tóc xám dài, mắt đỏ, mặc hắc bào"`, gọi **Lục Hồng** thành `"Sử Hồng"` và nhận nhầm sang **Vân Thiên La**!
- Với **TOÀN BỘ** nhân vật xuất hiện từ `Ch 1–590` (ưu tiên tuyệt đối Lục Châu/Cơ Thiên Đạo, Cửu đại đồ đệ: Vu Chính Hải, Ngu Thượng Nhung, Đoan Mộc Sinh, Minh Thế Nhân, Chiêu Nguyệt, Diệp Thiên Tâm, Tư Vô Nhai, Chư Hồng Cộng, Tiểu Diên Nhi; cùng Hải Loa, Phan Trọng, Chu Kỷ, Lãnh La, Hoa Vô Đạo, Lưu Vân Bạch, Lục Hồng, Chu Hữu Tài, Hoàng Thời Tiết, Giang Ái Kiếm, Lận Tín, Vân Thiên La...):
  1. `appearance`: Vì `crates/core/src/story_memory.rs:911` cắt `appearance` ở `140` ký tự đầu cho `tier2`, nên **120 ký tự ĐẦU TIÊN** phải mô tả **CHÍNH XÁC NÉT VẼ MANHUA** (ví dụ: Ngu Thượng Nhung: nam tử tóc xám dài, mắt đỏ, mặc hắc bào, đeo Trường Sinh Kiếm; Lục Châu: lão giả tóc bạc trắng / dạng trẻ hóa, trường bào đen-vàng uy nghiêm; Lưu Vân Bạch: nam tử tóc nâu mặc áo vàng...). Tra từ Wiki manhua và đối chiếu ảnh manhua thật, CẤM mô tả mơ hồ.
  2. `aliases` (tối đa `16`, ưu tiên `6` cái hay dùng nhất lên đầu để `mentions_character` tự đẩy lên `tier1`): BẮT BUỘC có đủ **Tên Hán Việt + Pinyin/Tiếng Anh chuẩn + Chữ Hán + Danh hiệu/thứ tự sư huynh đệ** (ví dụ `Lục Hồng`: `["Lục Hồng", "Lu Hong", "陆红", "Môn chủ Hành Cừ Kiếm Phái", "Sect Master Lu Hong"]` để KHÔNG BAO GIỜ dịch nhầm `LU HONG` thành `Sử Hồng`).
  3. Phân biệt rõ ngoại hình giữa các nhân vật dễ nhầm (ví dụ Lục Châu vs Vân Thiên La vs Tư Vô Nhai vs Lão nhân đeo kính).
  4. Điền đầy đủ `personality`, `speech_style`, `faction`, `gender`, `age`, và bảng `pronouns` (`self_pronoun`, `other_pronoun`) đúng tôn ti sư đồ Ma Thiên Các (Lục Châu xưng `vi sư` / `lão phu` / `bổn tọa`, đồ đệ xưng `đệ tử` / gọi `sư phụ` / `sư tôn`).

### BƯỚC 3 — Tổng hợp & kiểm định TUẦN TỰ TỪNG CHƯƠNG MỘT (`Ch 1 -> Ch 590`) cho bản VI
- Duyệt từng chương `1..590` theo thứ tự thời gian, cập nhật tiến trình tu vi (Nhất Diệp → Cửu Diệp → Phạn Hải / Thần Đình / Thái Hư...), trạng thái sống/chết/phản bội/quy thuận của từng đồ đệ và phe phái.
- **TUYỆT ĐỐI KHÔNG** rò rỉ dữ kiện tương lai vào các chương trước.
- Tuân thủ 100% struct Rust `MemoryDocument` (`crates/core/src/story_memory.rs::validate_document`):
  - `summary` (`<= 1800` ký tự, khớp `chapters.summary`), `rolling_summary` (`<= 4000` ký tự, cập nhật riêng từng chương).
  - `characters` (`<= 24`), `relationships` (`<= 32`), `glossary` (**BẮT BUỘC MẢNG** `[{"term","translation","kind"}]`, `<= 40`, bao gồm cả tên tông môn/nhân vật dạng Pinyin ↔ Hán Việt), `events` (`<= 12`), `open_threads` (`<= 20`). Mọi chuỗi con `<= 500` ký tự.
- Đồng bộ bảng `characters` (`description` có `Ngoại hình: ...` + `profile_json` đúng `CharacterProfile`) và `series.glossary_json`.

### BƯỚC 4 — Dịch & kiểm định chuẩn 100% bản EN (`My Disciples Are All Big Villains`, `Ch 1–590`)
- Dịch chuẩn 100% sang tiếng Anh từ bản VI đã kiểm định với bộ từ điển EN thống nhất (`Lu Zhou`, `Yu Zhenghai`, `Yu Shangrong`, `Duanmu Sheng`, `Ming Shiyin`, `Zhao Yue`, `Ye Tianxin`, `Si Wuya`, `Zhu Honggong`, `Little Yuan'er`, `Lu Hong`, `Liu Yunbai`, `Hengqu Sword Sect`, `Evil Sky Pavilion`...).
- `0` chữ Hán, `0` dấu tiếng Việt, `glossary` dạng mảng chuẩn, `stale = 0`.

### BƯỚC 5 — Kiểm định tự động & Đối chiếu sống với Manhua `Ch 589–590`
- Chạy script Python xác thực 100% `590/590` chương trên cả VI và EN DB (`0` lỗi schema `validate_document`, `0` thiếu chương, `0` stale, `0` nhân vật rác, `0` sai tên).
- Đối chiếu trực tiếp `Ch 589–590` với thoại/ảnh thực tế của Manhua `Ch 589–590` để xác nhận 100% nhận diện đúng Lục Hồng, Ngu Thượng Nhung, Lưu Vân Bạch, Tư Vô Nhai, Giang Ái Kiếm, Hoàng Thời Tiết, Chu Hữu Tài, Lận Tín, Lục Châu.
- **CHƯA tự ý render video** (chỉ báo cáo kết quả để duyệt; khi chạy video sau này: bản **VI** dùng `C:\workspace\personal\translate_end_to_end`, bản **EN** dùng `C:\workspace\personal\translate_end_to_end_en`).
