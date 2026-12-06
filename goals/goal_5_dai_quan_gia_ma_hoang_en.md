# GOAL 5 — Chuẩn hóa & Dọn sạch: Đại Quản Gia Làm Ma Hoàng / *Magic Emperor* (`Ch 0–943`, bản EN)

Kiểm tra, dọn sạch rác và chuẩn hóa toàn diện bộ truyện **Đại quản gia làm ma hoàng** / **Magic Emperor** (*魔皇大管家*) từ **Chương 0/1** đến **Chương 943** trên bản **EN** (và đối chiếu kiểm định với bản VI):
- **EN DB:** `C:\Users\detdev\Documents\ComicVideoStudio-EN\library.db` (`series_id`: `aaff40d8-7d51-44ed-99c3-9ba176829f59`, `slug`: `i-qu-n-gia-l-m-ma-ho-ng`)
- **VI DB** *(chỉ đọc làm gốc chuẩn, KHÔNG ghi đè ảnh mẫu 44/49 nhân vật đang chạy tốt)*: `C:\Users\detdev\Documents\ComicVideoStudio\library.db` (`series_id`: `07032f5b-b157-417e-b3d0-506c62649305`)

---

## YÊU CẦU TỐI THƯỢNG — CHÍNH XÁC 500%, KHÔNG ĐƯỢC LỆCH 1MM NÀO

### BƯỚC 0 — Dọn sạch rác tiếng Việt lọt vào EN DB
1. Xóa sạch toàn bộ nhân vật tiếng Việt/rác bị sinh nhầm trong EN DB (`Trác Phàm`, `Cổ Tam Thông`, `Thượng Quan Phi Vân`, `Thượng Quan Thanh Yên`, `Thượng Quan Phi Hùng`, `Bách Lý Kinh Vĩ`, `Lão nhân đầu trọc tóc bạc mặc áo xanh`, `Nam nhân tóc dài...`, `Thanh niên tóc nâu`...) và xóa `pages`, `panels`, `text_regions`, `script_segments`, `auto_runs`, `jobs` của `Ch 942–943` bên EN DB.

### BƯỚC 1 — Hợp nhất & Chuẩn hóa Character Bible EN (`character_bible.json`)
- Rà soát toàn bộ `242` nhân vật trong EN DB + `49` nhân vật cốt lõi từ VI DB: gộp trùng lặp (nếu có nhiều tên cho cùng 1 người), xóa mọi nhân vật rác mô tả chung, giữ tên tiếng Anh chuẩn manhua (`Zhuo Fan` / `Zhuo Yifan`, `Luo Yunchang`, `Luo Yunhai`, `Gu Santong`, `Xue Ningxiang`, `Chu Qingcheng`, `Yan Song`, `Dugu Zhantian`, `Baili Jingwei`, `Shangguan Feiyun`, `Shangguan Feixiong`, `Shangguan Qingyan`, `Danqing Sheng`, `Ouyang Lingtian`...).
- **MỖI nhân vật BẮT BUỘC có:**
  - `appearance`: `120` ký tự đầu mô tả **ĐÚNG NÉT VẼ MANHUA** (màu tóc, kiểu tóc, đồng tử đặc trưng như `Kongming Divine Pupil`, màu áo/giáp, ấn ký Kỳ Lân của Gu Santong...).
  - `aliases` (`<= 16`): tên tiếng Anh, biệt danh, chữ Hán (KHÔNG để rác tiếng Việt gây nhiễu).
  - `description` (có `Appearance: ...`) + `profile_json` đầy đủ theo đúng struct `CharacterProfile` (bản EN).

### BƯỚC 2 — Rà soát & Chuẩn hóa TUẦN TỰ TỪNG CHƯƠNG (`Ch 0 -> Ch 943`) trên EN DB
- Kiểm tra toàn bộ `944` chương (`0..943`) trên EN DB:
  - Điền đầy đủ `title` tiếng Anh cho mọi chương đang trống tiêu đề (`Ch 0–54`, `Ch 942–943`...).
  - Sửa toàn bộ `stale = 1` (`50` chương đầu) về `stale = 0`, sửa mọi `dup_rolling` (không để `rolling_summary` lặp y hệt nhau), sửa chương bị lọt chữ Việt ở đoạn `0–54`.
  - Đảm bảo 100% chương `0..943` tuân thủ `validate_document` (`summary <= 1800`, `rolling_summary <= 4000`, `characters <= 24`, `relationships <= 32`, `glossary` dạng **MẢNG** `[{"term","translation","kind"}] <= 40`, `events <= 12`, `open_threads <= 20`, mọi chuỗi con `<= 500` ký tự).
  - Khớp 100% mạch sự kiện từng chương giữa VI (`1..943`) và EN (`1..943`), đặc biệt kiểm tra đối chiếu sống `Ch 942–943` với bản manhua LagoonScans (`Shangguan Feiyun`, `Gu Santong`, `Shangguan Qingyan`, `Zhuo Fan`, `Shangguan Feixiong`).

### BƯỚC 3 — Kiểm định tự động & Báo cáo
- Chạy script Python xác thực 100% `944/944` chương EN DB (`0` lỗi schema, `0` stale, `0` chữ Hán, `0` dấu tiếng Việt, `0` trống tiêu đề, `0` nhân vật rác).
- **CHƯA tự ý render video.** Lưu ý khi chạy video bản EN sau này **BẮT BUỘC** dùng binary build từ repo `C:\workspace\personal\translate_end_to_end_en`, TUYỆT ĐỐI KHÔNG dùng binary của `C:\workspace\personal\translate_end_to_end`.
