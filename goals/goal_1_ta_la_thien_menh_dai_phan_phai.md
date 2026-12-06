# GOAL 1 — Làm lại toàn bộ: Ta Là Thiên Mệnh Đại Phản Phái / *I Am the Fated Villain* (`Ch 1–374`, VI + EN)

Làm lại toàn bộ dữ liệu bộ truyện **Ta Là Thiên Mệnh Đại Phản Phái** / **I Am the Fated Villain** (*我！天命大反派*) từ **Chương 1** đến **chương MANHUA mới nhất** (hiện tại là `Ch 374` trên Kuaikanmanhua / VortexScans) cho **CẢ HAI cơ sở dữ liệu**:
- **VI DB:** `C:\Users\detdev\Documents\ComicVideoStudio\library.db` (`series_id`: `76a62bf4-2fb6-5e1f-9516-1f42331393e1`, `slug`: `ta-la-thien-menh-dai-phan-phai`)
- **EN DB:** `C:\Users\detdev\Documents\ComicVideoStudio-EN\library.db` (`series_id`: `c4d048a6-2bc5-5b2b-b54c-882552a9b8dc`, `slug`: `i-am-the-fated-villain`)

---

## YÊU CẦU TỐI THƯỢNG — CHÍNH XÁC 500%, KHÔNG ĐƯỢC LỆCH 1MM NÀO

### BƯỚC 0 — Dọn sạch dữ liệu sai/rác cũ
1. Xóa sạch toàn bộ dữ liệu sai mốc cũ (`chapters`, `story_memories`, `characters`, `text_regions`, `script_segments`, `auto_runs`, `jobs`, `pages`, `panels`) của series này trên cả VI DB và EN DB (giữ nguyên `series.id`, `slug`, `name`, `project_settings_json`).

### BƯỚC 1 — Xây bảng đối chiếu Manhua ↔ Truyện chữ 100% có kiểm chứng (`alignment_map.json`)
- **TUYỆT ĐỐI KHÔNG ĐƯỢC** giả định `Manhua Ch N == Truyện chữ Ch N`! *(Thực tế Manhua `Ch 373–374` là arc Cố Trường Ca & Cố Thanh Y tiến vào Tiên Vực cùng linh điểu xanh — tương ứng khoảng Chương `600–700+` truyện chữ, KHÔNG PHẢI Chương `373` truyện chữ Thập Tam Đạo Tặc!)*
- Bắt buộc cào/kiểm tra tiêu đề, nội dung/tóm tắt và ảnh/OCR thực tế của các chương MANHUA tại các mốc neo dày đặc (**mỗi 10 chương một mốc neo** từ `Ch 1` đến `Ch 360`, và kiểm tra **TỪNG CHƯƠNG MỘT** cho 15 chương cuối `Ch 360–374` từ nguồn manhua thực tế như Kuaikanmanhua / VortexScans / ManhuaPlus / trang truyện tranh VN) để lập bảng `alignment_map.json` ánh xạ chính xác:
  - `Manhua Ch k -> Novel Ch [start..end] + các sự kiện bắt đầu/kết thúc chính xác của Manhua Ch k`.
- Tải đầy đủ toàn bộ nguyên tác truyện chữ tương ứng từ Chương 1 đến hết mốc của Manhua Ch 374 (không thiếu 1 chương truyện chữ nào).

### BƯỚC 2 — Xây Character Bible theo NÉT VẼ MANHUA THỰC TẾ (`character_bible.json`)
- Lập hồ sơ cho **TOÀN BỘ** nhân vật xuất hiện từ Manhua `Ch 1–374` (chính, phụ, khí vận chi tử, phản diện, linh thú, kiếm linh/cổng linh như Cố Trường Ca, Nguyệt Minh Không, Cố Tiên Nhi, Tô Thanh Ca, Diệp Trần, Lâm Thiên, Sở Hạo, Giang Thần, Diệp Lăng Thiên, Doanh Sương, Cố Thanh Y, Thanh Tiểu Y / linh điểu xanh, v.v.).
- **MỖI NHÂN VẬT BẮT BUỘC có:**
  1. `appearance` (**QUAN TRỌNG NHẤT**): Vì `crates/core/src/story_memory.rs:911` cắt `appearance` ở `140` ký tự đầu cho `tier2`, nên **120 ký tự ĐẦU TIÊN** phải mô tả **ĐÚNG NÉT VẼ MANHUA** (màu tóc, kiểu tóc, màu mắt, sừng/vết sẹo/phụ kiện/cánh, màu áo bào/giáp, vũ khí/hình thái linh thú) — tra từ Wiki Fandom manhua và đối chiếu trực tiếp trên ảnh manhua thật, CẤM bịa ngoại hình chung chung theo truyện chữ.
  2. `aliases` (tối đa `16`, xếp `6` cái hay xuất hiện nhất lên đầu để `mentions_character` tự đẩy lên `tier1`): BẮT BUỘC gồm đủ **Tên Hán Việt + Tên Tiếng Anh/Pinyin chuẩn + Chữ Hán + Danh hiệu/ngụy trang** (ví dụ: `["Cố Trường Ca", "Gu Changge", "顾长歌", "Ma Chủ", "Cố thiếu chủ", "Trường Ca"]`).
  3. `personality`, `speech_style`, `faction`, `gender`, `age`, và bảng `pronouns` (`self_pronoun`, `other_pronoun`) chi tiết giữa các cặp nhân vật.
- **CẤM tuyệt đối** tạo nhân vật rác kiểu `"Nam tử tóc đen..."`, `"Chim xanh..."`, `"Người đàn ông da xanh..."`.

### BƯỚC 3 — Tổng hợp TUẦN TỰ TỪNG CHƯƠNG MỘT (`Ch 1 -> Ch 2 -> ... -> Ch 374`) cho bản VI
- Không làm gộp ẩu, không bỏ sót chi tiết. Duy trì trạng thái liên tục (tu vi, phe phái, sống/chết, thân phận ngụy trang, quan hệ, tuyến truyện mở) cập nhật sau từng chương:
  - **TUYỆT ĐỐI KHÔNG** tiết lộ sự kiện tương lai (`Ch k` chỉ được biết dữ kiện từ `Ch 1..=k`).
  - `rolling_summary` phải cập nhật mạch lũy tiến riêng cho **TỪNG CHƯƠNG** (không copy lặp giống hệt giữa các chương liên tiếp).
- Tuân thủ 100% ràng buộc Rust trong `crates/core/src/story_memory.rs::validate_document`:
  - `summary`: `200–1800` ký tự (khớp 100% với `chapters.summary`)
  - `rolling_summary`: `300–4000` ký tự
  - `characters`: mảng `<= 24` mục (`name`, `aliases <= 16`, `faction`, `status`, `personality`, `speech_style`, `appearance`), mỗi chuỗi `<= 500` ký tự
  - `relationships`: mảng `<= 32` mục (`from`, `to`, `relation`, `self_pronoun`, `other_pronoun`), mỗi chuỗi `<= 500` ký tự
  - `glossary`: **BẮT BUỘC LÀ MẢNG** `[{"term": "...", "translation": "...", "kind": "..."}]` (`<= 40` mục), **KHÔNG BAO GIỜ LÀ OBJECT/MAP**
  - `events`: mảng chuỗi `<= 12` mục, mỗi chuỗi `<= 500` ký tự
  - `open_threads`: mảng chuỗi `<= 20` mục, mỗi chuỗi `<= 500` ký tự
- Bảng `characters` phải điền đầy đủ cả `description` (bắt đầu bằng vai trò + `Ngoại hình: ...`) lẫn `profile_json` đúng struct `CharacterProfile` (`vietnamese_name`, `pronunciation`, `gender`, `age`, `personality`, `speech_style`, `pronouns`, `voice: null`).

### BƯỚC 4 — Dịch chuẩn 100% sang bản EN (`I Am the Fated Villain`, `Ch 1–374`)
- Dịch từng chương `1..374`, toàn bộ nhân vật và từ điển từ bản VI đã kiểm định bằng bộ từ điển tên EN thống nhất (`Gu Changge`, `Yue Mingkong`, `Gu Xian'er`, `Su Qingge`, `Gu Qingyi`, `Immortal Domain`, ...).
- Đảm bảo `0` chữ Hán, `0` dấu tiếng Việt lọt sang bản EN, `glossary` giữ đúng dạng mảng `[{"term", "translation", "kind"}]`, tỷ lệ độ dài EN/VI hợp lý từng chương, `stale = 0`.

### BƯỚC 5 — Kiểm định tự động cấp độ Rust & Đối chiếu sống với Manhua `Ch 373–374`
- Viết script Python kiểm tra **TỪNG CHƯƠNG `1..374`** trên cả VI DB và EN DB theo đúng mọi assert của `validate_document` (`0` chương thiếu, `0` stale, `0` dict glossary, `0` chuỗi > 500 ký tự, `0` lặp `summary`/`rolling_summary`, `0` chữ Hán/Việt lọt, `0` nhân vật rác, `0` rò rỉ tương lai).
- Đối chiếu trực tiếp `story_memories` của `Ch 372, 373, 374` với ảnh/thoại thực tế của Manhua `Ch 373–374` để chứng minh khớp 100% từng nhân vật và bối cảnh (Cố Trường Ca, Cố Thanh Y, linh điểu, Tiên Vực).
- **CHƯA tự ý render video** (chỉ báo cáo kết quả kiểm định chi tiết để duyệt; lưu ý khi chạy video sau này: bản **VI** dùng repo `C:\workspace\personal\translate_end_to_end`, bản **EN** dùng repo `C:\workspace\personal\translate_end_to_end_en`).
