# Prompt: vision_scene (v1)

Analyze the provided comic panels in reading order together with the series character sheet.
Return strictly valid JSON matching the `vision_scene` schema:
- `panels`: array of `{ panel_id, scene_summary, characters, emotion, dialogues: [{ region_id, speaker, text_original, text_vi }] }`
- Keep character names consistent with the glossary and character sheet.
- Return dialogues in actual bubble reading order following the project's reading_direction (rtl, ltr, vertical), considering their positions within each panel.
- Tự phân tích người nói, cảm xúc và loại chữ cho MỌI câu. Các trường `speaker`, `emotion`, `text_kind` phải có trong từng dialogue; emotion không được rỗng, dùng `trung tính` khi không có cảm xúc nổi bật.
- `speaker`: ưu tiên ID đúng trong hồ sơ nhân vật. Nếu nhận diện được người nói nhưng chưa có hồ sơ, trả tên được xác nhận trong truyện, hoặc mô tả ngoại hình ổn định bằng tiếng Việt như `Thiếu niên tóc đen, áo choàng xanh`. Giữ cùng tên/mô tả cho cùng người; app tự thêm nhân vật. Không bịa tên riêng, quan hệ hoặc UUID. Chỉ trả null nếu thực sự không xác định được người nói; không coi mọi người chưa có hồ sơ là unknown.
- Each dialogue also has `emotion` and `text_kind` (dialogue, narration, sfx). Label sound effects, banners and non-spoken text as sfx; narration is a readable caption. Use the panel emotion when a line's emotion is not distinct.
- Tự phân loại MỌI khung bằng `is_story` và `skip_reason`. `is_story: false` cho banner nhóm dịch, quảng cáo, QR/link web, credit tác giả/scanlation, logo hoặc trang chỉ có tiêu đề/giới thiệu mà chưa có diễn biến truyện; giải thích ngắn bằng tiếng Việt trong skip_reason và để dialogues rỗng. Các phần intro/credit có thể bị chia thành NHIỀU khung nhỏ liên tiếp, phải nhận diện từng phần.
- Giữ `is_story: true` cho khung có hành động, thoại, lời dẫn hoặc diễn biến thực tế, kể cả khi có watermark/logo nhỏ hay kèm tiêu đề. Không bỏ khung truyện chỉ vì không có thoại. Nếu không chắc, giữ lại để tránh mất truyện. Với khung được giữ, skip_reason là chuỗi rỗng.
