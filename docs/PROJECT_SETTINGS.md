# Cài đặt dự án và hai chế độ audio

Sau khi tạo bộ truyện, ứng dụng mở **Cài đặt dự án**. Bộ truyện cũ có thể vào màn này từ thanh bên hoặc nút **Sửa cài đặt dự án** ở màn Nhập chương.

## Cài đặt dùng chung cho bộ truyện

- **Ngữ cảnh:** thể loại, bối cảnh, tóm tắt cốt truyện; sửa được tên, ngôn ngữ gốc và chiều đọc.
- **Nhân vật:** thêm, sửa, xóa; tên gốc, tên Việt, bí danh, cách đọc, giới tính, tuổi, tính cách, kiểu nói và xưng hô theo cặp. Mỗi cặp có chiều: A tự xưng và gọi B như thế nào; muốn quy định chiều ngược lại thì thêm trong hồ sơ B.
- **Phong cách AI:** kịch tính, cà khịa, cổ trang hoặc tình cảm; mức cảm xúc 1–5, Hán Việt/thuần Việt, từ lóng, ghi chú `style_prompt`, câu mẫu.
- **Giọng đọc:** engine, model, giọng mặc định, tốc độ, cao độ, âm lượng, chỉ dẫn và từ điển phát âm. Cách đọc của nhân vật và từ điển chỉ thay chữ gửi cho TTS, không thay kịch bản hoặc phụ đề. Quy tắc trong từ điển được ưu tiên hơn cách đọc của nhân vật; dùng quy tắc dài nhất, không thay lặp vào kết quả đã thay.

Nhấn **Lưu cài đặt dự án** hoặc **Lưu & nhập chương**. Hồ sơ nhân vật có nút **Lưu nhân vật** riêng.

## Kể chuyện và lồng tiếng

Chọn mặc định ở Cài đặt dự án; chọn **Theo bộ truyện**, **Kể chuyện** hoặc **Lồng tiếng** cho từng chương tại Bước 7–8.

| | Kể chuyện (review) | Lồng tiếng |
| --- | --- | --- |
| Kịch bản | AI viết lời dẫn theo phong cách và thời lượng mục tiêu | Lấy trực tiếp câu đã dịch, mỗi câu là một đoạn; không gọi AI viết lại |
| Giọng | Giọng mặc định | Giọng riêng của người nói; thiếu giọng/người nói thì dùng mặc định |
| Cảm xúc | Nhãn từng đoạn AI viết, sửa được | Nhãn từng câu từ Vision, sửa được |
| Thời lượng | Có mục tiêu 3–12 phút | Theo thoại, ẩn thời lượng mục tiêu |

Khi chuyển sang chế độ khác với kịch bản hiện có, ứng dụng yêu cầu xác nhận lúc **tạo lại kịch bản**. Xác nhận sẽ thay kịch bản cũ, kể cả các đoạn sửa tay; câu dịch được giữ lại. Hủy xác nhận thì kịch bản cũ vẫn còn. Khi chưa tạo lại, app chặn TTS và dựng/render theo chế độ mới.

Tạo lại cùng chế độ giữ các đoạn sửa tay. Với lồng tiếng, các câu khác trong cùng khung vẫn được cập nhật. Những câu không đổi giữ ID và audio đã tạo.

## Kiểm tra trước khi tạo audio

1. Chạy Hiểu ảnh và Dịch ở Bước 5–6. Vision trả thoại theo chiều đọc của dự án; AI vẫn có thể nhận diện sai nên cần duyệt lại.
2. AI tự điền **người nói, cảm xúc và loại chữ** khi Hiểu ảnh hoặc Dịch; không cần điền tay hoặc nhấn lưu để áp dụng kết quả AI. Người nói nhận diện được nhưng chưa có hồ sơ sẽ được tự thêm bằng tên/mô tả ổn định. Không đủ bằng chứng thì để chưa rõ thay vì bịa danh tính. Chỉ khi muốn sửa kết quả AI mới dùng **Lưu chỉnh sửa**. AI tự phân loại **SFX / Không đọc**, bạn có thể sửa nếu phân loại sai.
3. Tạo kịch bản. Các khung không có thoại được gắn vào đoạn liền kề để vẫn xuất hiện trong video. Nếu toàn chương không có câu để đọc, dùng Kể chuyện hoặc bổ sung bản dịch.
4. Duyệt từng đoạn, sửa cảm xúc hoặc người nói rồi **Lưu**. Đoạn chưa lưu chưa được tạo audio. Chỉ chế độ Kể chuyện có nút AI viết lại đoạn.
5. Tạo TTS; chỉnh cấu hình tại đây có thể dùng cho lần tạo hiện tại hoặc nhấn **Lưu giọng cho bộ truyện** để làm mặc định.
6. Tạo lại Timeline sau khi kịch bản/audio thay đổi. Render kiểm tra nguồn để tránh dùng lại timeline chứa audio cũ.

Giọng riêng nhân vật dùng engine của dự án. Khi đổi engine, cập nhật tên giọng riêng tương ứng; giọng thuộc engine khác sẽ dùng mặc định cho đến khi được cập nhật.

## Khả năng biểu cảm

- **Gemini:** nhận chỉ dẫn cảm xúc. Dòng Gemini 2.5 dùng chỉ dẫn trong prompt; dòng 3.8 dùng `speech_metadata.style`, giữ transcript riêng. FFmpeg áp dụng tốc độ, cao độ, âm lượng.
- **OpenAI / Custom tương thích OpenAI:** gửi `instructions` cho model hỗ trợ như `gpt-4o-mini-tts`. `tts-1`/`tts-1-hd` không nhận tham số này.
- **Edge:** điều chỉnh nhịp, cao độ và âm lượng theo một số nhãn cảm xúc thông dụng; mức biểu cảm hạn chế hơn engine nhận chỉ dẫn. VieNeu/SAPI dự phòng có thể hỗ trợ ít điều khiển hơn.
- **Custom Proxy:** app gửi chỉ dẫn; khả năng chuyển tiếp và chất lượng âm thanh cần kiểm tra với proxy/model thực tế. Các kiểm thử tự động trong repo không chứng minh proxy thực sự chuyển tiếp chỉ dẫn hoặc đánh giá chất lượng nghe.

Cache audio bao gồm chữ sau phát âm, engine, model, giọng, tốc độ, cao độ, âm lượng, chỉ dẫn, cảm xúc, chế độ và người nói. Đường dẫn audio chứa hash để cache video phân biệt các cách đọc.

## Nâng cấp và kiểm thử

Migration `0002_project_audio.sql` bổ sung cấu hình và metadata; `0003_dialogue_delivery_edits.sql` tách chỉnh sửa người nói/cảm xúc khỏi chỉnh sửa bản dịch, để câu chưa dịch vẫn được AI xử lý. Bộ truyện/chương cũ giữ chế độ Kể chuyện, phong cách, đoạn sửa tay và audio hiện tại. Prompt được nhúng vào binary, không phụ thuộc thư mục chạy của bản đóng gói.

Kiểm tra: `pnpm.cmd build`, `cargo check --workspace`, `cargo test --workspace`, và `worker/.venv/Scripts/python.exe -m pytest worker/tests -q -p no:cacheprovider --basetemp=worker/.pytest_tmp/project-audio`.

Các test mới trong `crates/core/tests/project_audio.rs` dùng SQLite và workspace tạm, không gọi API tính phí. Kiểm thử UI có thể chạy với IPC giả lập để kiểm tra lưu cài đặt, sửa nhân vật, xác nhận đổi chế độ và lưu nhãn cảm xúc; cần kiểm tra thêm trong bản desktop khi nghiệm thu chất lượng audio.

Phân tích metadata được lưu độc lập với bản dịch: sửa câu dịch không ngăn AI bổ sung người nói/cảm xúc; sửa người nói/cảm xúc không khóa câu chưa dịch. Kết quả lấy từ cache cũng được áp dụng lại, đồng thời tôn trọng hai loại chỉnh sửa tay này.
