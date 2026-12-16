# Cài đặt dự án và hai chế độ audio

Tạo bộ truyện ở **Thư viện**, rồi mở **Cài đặt bộ truyện** từ thanh bên hoặc nút **Cài đặt & tự động lấy chương**.

## Thư viện: quản lý bộ truyện và chương

App mở ở **Thư viện**. Tại đây tạo, đổi tên, xóa bộ truyện; với từng chương thì xem tiến độ (ảnh, dịch, kịch bản, giọng đọc, video), làm tiếp bước còn thiếu, tạo toàn bộ video, xem video, mở thư mục, sửa số/tiêu đề hoặc xóa. Màn các bước và **Cài đặt bộ truyện** (trước là Cài đặt dự án) chọn bộ truyện, chương ở đầu trang.

- Mọi thao tác xóa đều hỏi xác nhận trong app. Xóa bộ truyện phải gõ đúng tên. Xóa là vĩnh viễn, gồm cả file.
- Không xóa hoặc đổi số được khi chương đang chạy, đang chờ trong hàng đợi tự động hoặc app đang tải chương mới.
- Đổi số chương sẽ đổi tên thư mục chương; bản dịch, giọng đọc, timeline và video được giữ. Đóng video đang phát trước khi đổi hoặc xóa.
- **Tiến trình tự động** xóa được từng lượt đã kết thúc hoặc dọn cả lịch sử; không đụng tới video. **Xóa theo dõi** ngừng tự động lấy chương, giữ các chương đã tải.

## Khi gọi AI hoặc giọng đọc bị lỗi

- Mất kết nối, quá thời gian, HTTP 429/5xx khi gọi AI được thử lại (tối đa 3 lần; mất kết nối thì chờ 10 giây giữa hai lần).
- Giọng local/Edge được thử tối đa 5 lần mỗi đoạn, giãn dần. **Tạo TTS cả chương** làm tiếp các đoạn sau khi một đoạn lỗi, dừng khi lỗi 3 đoạn liên tiếp, rồi báo đoạn nào còn thiếu.
- Bước 7 nhớ thời lượng đã dùng cho từng chương; **Tạo toàn bộ video** cũng dùng giá trị này, chương chưa viết kịch bản thì theo cài đặt bộ truyện.
- Bước 9 liệt kê trang thiếu lời kể, đoạn chưa có giọng, timeline đã cũ và các trang được bỏ có chủ ý kèm lý do.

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

## Bỏ phần mở đầu và xem ảnh lớn

AI Hiểu ảnh tự phân loại tất cả khung: bỏ banner nhóm dịch, quảng cáo, credit và trang chỉ có tiêu đề mà chưa có diễn biến truyện. Khung có diễn biến/thoại vẫn được giữ kể cả có watermark; khung không thoại vẫn có thể là nội dung truyện. Có thể chạy riêng bằng **Khung & Bố cục → AI bỏ phần mở đầu / quảng cáo**. Đây là một lượt phân tích các khung của chương, dùng model Vision đã cấu hình.

Phần bị bỏ được lưu như một lựa chọn, giữ nguyên trang ảnh và khung gốc. Danh sách phần đã bỏ có lý do và nút **Giữ lại** nếu AI nhận diện sai; lựa chọn giữ lại không bị AI ghi đè ở lần sau. Sau khi lọc, bản dịch/kịch bản/video chỉ dùng phần truyện được giữ. Nếu đã có kịch bản, phải xác nhận tạo lại kịch bản rồi tạo lại TTS để tránh đọc lại lời cũ. Khi có phần mở đầu bị loại, kịch bản vào thẳng diễn biến đầu tiên, bỏ lời mở đầu/hook.

Ở Nhập chương, bấm vào thumbnail để mở ảnh lớn. Có **Trước / Sau**, phím **← / →**, **Esc** để đóng và cuộn để đọc ảnh dài. Ở Khung & Bố cục, dùng **Xem ảnh lớn** để xem trang, hoặc nút mắt ở từng khung để xem lớn và chuyển giữa các khung.

Giọng riêng nhân vật dùng engine của dự án. Khi đổi engine, cập nhật tên giọng riêng tương ứng; giọng thuộc engine khác sẽ dùng mặc định cho đến khi được cập nhật.

Engine **Edge TTS** và **VieNeu-TTS** được chọn riêng. Nam Minh/Hoài My thuộc Edge; VieNeu đọc kho preset từ bản SDK trong môi trường Python worker, kèm số giọng và phiên bản thực tế. Liệt kê giọng chỉ đọc manifest đã cài, không tải hoặc khởi tạo model. Nếu chưa cài VieNeu, giao diện báo rõ và không trộn hai giọng Edge vào danh sách VieNeu. Sau khi cài, dùng **Tải lại danh sách giọng**. Từng preset được chuyển vào bước `infer` và khóa cache riêng; mục VieNeu cũ vẫn được hỗ trợ như lựa chọn giọng mặc định.

Phần cài đặt local được khai báo bằng extra `vieneu` trong `worker/pyproject.toml`, khóa SDK ở `vieneu==3.8.5`. Để cài/khôi phục môi trường này dùng `uv sync --project worker --extra vieneu --inexact` (thêm `--extra dev` khi cần công cụ test). Khi chạy `uv sync` ở chế độ đồng bộ chính xác, nhớ chọn extra `vieneu` để giữ SDK. Model CPU/ONNX được lưu ở cache Hugging Face của người dùng, không đi qua OpenAI/Gemini. VieNeu áp dụng tốc độ/cao độ/âm lượng của app qua FFmpeg sau khi sinh giọng.

## Khả năng biểu cảm

- **Gemini:** nhận chỉ dẫn cảm xúc. Dòng Gemini 2.5 dùng chỉ dẫn trong prompt; dòng 3.8 dùng `speech_metadata.style`, giữ transcript riêng. FFmpeg áp dụng tốc độ, cao độ, âm lượng.
- **OpenAI / Custom tương thích OpenAI:** gửi `instructions` cho model hỗ trợ như `gpt-4o-mini-tts`. `tts-1`/`tts-1-hd` không nhận tham số này.
- **Edge:** điều chỉnh nhịp, cao độ và âm lượng theo một số nhãn cảm xúc thông dụng; mức biểu cảm hạn chế hơn engine nhận chỉ dẫn. Chọn đúng Nam Minh hoặc Hoài My; khi Edge lỗi, app báo lỗi và có thể thử lại đúng engine, không đổi sang VieNeu/SAPI hay WAV giả. Chọn VieNeu cần VieNeu được cài trong worker; lỗi VieNeu không đổi sang Edge.
- **Custom Proxy:** app gửi chỉ dẫn; khả năng chuyển tiếp và chất lượng âm thanh cần kiểm tra với proxy/model thực tế. Các kiểm thử tự động trong repo không chứng minh proxy thực sự chuyển tiếp chỉ dẫn hoặc đánh giá chất lượng nghe.

Cache audio bao gồm chữ sau phát âm, engine, model, giọng, tốc độ, cao độ, âm lượng, chỉ dẫn, cảm xúc, chế độ và người nói. Đường dẫn audio chứa hash để cache video phân biệt các cách đọc.

Cache local mới có chính sách `strict-v1` và xác nhận engine/giọng từ worker. Cache local cũ có thể đã chứa audio dự phòng nên không được dùng lại khi tạo TTS; cache OpenAI/Gemini vẫn giữ hợp đồng cũ. Mỗi file audio mới lưu rõ engine, giọng và cấu hình đã dùng, hiển thị cạnh trình nghe. Chọn giọng khác rồi bấm **Tạo TTS** để áp dụng; audio đã tạo vẫn hiển thị giọng riêng của nó. Lựa chọn đang chỉnh được giữ khi chuyển màn hình trong phiên app; **Lưu giọng cho bộ truyện** để giữ sau khi mở lại app.

Khi chỉnh cao độ sau chuẩn hóa loudness, app đưa âm thanh về 48 kHz ngay sau `loudnorm` rồi mới dùng `asetrate`: `loudnorm` có thể nâng nội bộ lên 192 kHz, nên bỏ bước này sẽ khiến audio chậm/trầm khoảng 4 lần. Cache VieNeu trước bản sửa và cache API có chỉnh cao độ trước bản sửa được tách phiên bản để tránh dùng lại audio sai. Bài test FFmpeg kiểm tra cả thời lượng lẫn tần số thật; bài test VieNeu offline dùng đoạn khoảng 50 tiếng có nhãn hồi hộp và kiểm tra giới hạn thời lượng.

## Ngôn ngữ và giọng điệu

**Cài đặt dự án → Phong cách AI → Ngôn ngữ & giọng điệu** chỉnh cách AI nói trong bản dịch, kịch bản kể chuyện và nút viết lại đoạn: phương ngữ (Bắc, Trung, Nam, Tây), từ lóng/trend, giọng láo cá, teencode, mức chửi thề 0–3, danh sách từ trend tự thêm và từ cấm. Có ba nút chọn nhanh. Khi bật, phần này được ưu tiên hơn ô từ lóng và cách dùng từ.

- Lời dịch lồng tiếng chỉ đổi cách nói, giữ nghĩa và theo tính cách người nói. Tóm tắt chương và tiêu đề/mô tả YouTube không dùng từ tục.
- Luôn cấm miệt thị vùng miền, dân tộc, giới tính, tôn giáo, khuyết tật; tả tình dục; xúc phạm người thật.
- Chữ viết tắt quen thuộc (ko, đc, vk, vl…) được đổi sang chữ đầy đủ khi tạo giọng; phụ đề giữ nguyên. Từ điển phát âm và tên nhân vật được ưu tiên.
- Đổi cài đặt không tự sửa chương cũ. Chạy lại Dịch rồi Tạo kịch bản và giọng đọc; câu và đoạn sửa tay được giữ. Ở chế độ kể chuyện, **Tạo toàn bộ video** giữ kịch bản đã đủ, nên cần tạo lại kịch bản ở Bước 7. Bước Hiểu ảnh không phải chạy lại.
- Đây là chỉ dẫn cho model: model hoặc proxy có thể nói giảm từ nặng. YouTube có thể giới hạn video chửi thề. Phương ngữ chỉ đổi từ ngữ, không đổi chất giọng TTS.

## Tạo toàn bộ video và tự động lấy chương mới

**Cài đặt dự án → Tự động** lưu lựa chọn dựng video của bộ truyện: tách khung, xóa chữ, OCR local hay AI Vision, thời lượng mục tiêu, chuyển động khung, phụ đề, nhạc nền, logo và đẩy Google Drive. Giọng đọc, chế độ audio và phong cách lấy từ các mục còn lại. Phải nhấn **Lưu cài đặt dự án**; thay đổi chưa lưu không được dùng.

**Tạo toàn bộ video** (màn Nhập chương hoặc **Tự động hóa**) xếp chương vào hàng đợi và chạy các bước còn thiếu đến bản 1080p, không dừng ở các điểm duyệt. Các bộ truyện khác nhau chạy song song; trong mỗi bộ, chương được xử lý lần lượt theo thứ tự vào hàng đợi để giữ mạch truyện. Bộ đang chạy, lỗi hoặc chờ thao tác tay không chặn các bộ khác. Hàng đợi được lưu trong SQLite và tiếp tục sau khi mở lại app. Dừng vì lỗi thì dùng **Chạy tiếp**.

**Số request API song song** là giới hạn dùng chung cho tất cả bộ đang chạy. GPU vẫn xử lý một tác vụ mỗi lần; render và ghép video dùng chung một lượt FFmpeg. Kịch bản của mỗi chương vẫn viết tuần tự. Nhãn **Chờ đủ video chương** của tập gộp chỉ cho biết tập chưa đủ video để ghép; xem từng lượt bên dưới để biết chương nào thực sự đang chạy.

Phần đã có được giữ nguyên:

- Trang đã có khung, vùng chữ hoặc ảnh đã xóa chữ không bị làm lại. Khi chương đã chạy AI Hiểu ảnh hoặc đã có kịch bản thì không tách khung/OCR lại.
- Hiểu ảnh, Dịch và Kịch bản chỉ yêu cầu phần còn thiếu. Kịch bản kể chuyện đã đủ mọi khung được giữ.
- Nếu đổi chế độ audio, hoặc phần giữ/bỏ thay đổi trong khi đã có đoạn sửa tay/audio, app hỏi xác nhận trước khi thay. Bản nháp AI chưa sửa tay và chưa có audio được tự tạo lại sau khi Vision đổi phần giữ/bỏ. Nút **Chạy tiếp** trong Tiến trình tự động cũng kiểm tra và hỏi xác nhận cho nội dung cần bảo vệ; hàng đợi không tự xác nhận thay người dùng.
- Timeline còn khớp kịch bản và audio được giữ, kể cả chỉnh tay; cài đặt nhạc nền/logo/chuyển động mới chỉ áp dụng khi timeline được dựng lại.
- Giọng đọc luôn theo cài đặt đã lưu của bộ truyện (không dùng cấu hình tạm ở Bước 8).

**Tự động lấy chương mới** lưu riêng từng bộ truyện và chỉ chạy khi ứng dụng đang mở. Có hai cách tìm:

- **Trang danh sách chương:** đọc link trong HTML. Mặc định chỉ nhận link cùng tên miền và chứa tên bộ truyện lấy từ link trang; nếu không khớp, nhập **Lọc link chương**.
- **Mẫu link theo số:** thử lần lượt `{n}` = số kế tiếp, dừng khi trang trả 404, bị chuyển hướng hoặc chưa đủ số trang tối thiểu. Cần **Chỉ lấy chương sau số** (hoặc bộ truyện đã có chương).

Khi bỏ trống **Chỉ lấy chương sau số**, app lấy các chương sau chương lớn nhất đã có (có thể tải dần rất nhiều chương nếu bạn mới có vài chương đầu; hãy nhập số để giới hạn). Nếu chưa có chương nào, cách đọc danh sách chỉ ghi nhận chương mới nhất ở lần đầu, không tải toàn bộ truyện. Chương tải thiếu ảnh bị xóa và thử lại lần sau; các chương sau chờ chương đó để giữ đúng thứ tự. Chương đã có sẵn trong app không bị tải lại. App không vượt chống bot/CAPTCHA và không đọc được trang dựng nội dung bằng JavaScript.

Bật **Tải xong thì tạo video luôn** sẽ phát sinh chi phí API mà không hỏi lại; giới hạn ngân sách ở Cài đặt vẫn áp dụng cho các bước AI viết/đọc ảnh.

## Thumbnail YouTube

Ở **Xuất video → Thumbnail YouTube**, nhập chữ trên ảnh và dòng phụ (mặc định là số chương thật), rồi bấm **Tạo 3 thumbnail**. App dùng các khung/trang truyện được giữ lại, ưu tiên ảnh đã xóa chữ nếu có; không gọi dịch vụ sinh ảnh AI. Có thể để app chọn ảnh theo độ rõ/màu sắc hoặc chọn tối đa 3 khung theo thứ tự, với khung 1 làm ảnh chính. Với trang webtoon dài, app tự tìm vùng ảnh phù hợp để ghép.

Ba bố cục gồm ba khung chéo, nhân vật nổi bật và hai phía đối đầu. Chữ tiếng Việt được tự xuống dòng/thu cỡ chữ, có viền đen, chừa vùng dưới cho giao diện YouTube. Xuất JPG 3840×2160, tỉ lệ 16:9, mục tiêu dưới 2 MB mỗi ảnh. Các phương án nằm trong `render/thumbnails/<lượt tạo>/`; ảnh đã chọn được sao chép thành `render/thumbnail.jpg`, lựa chọn lưu trong `render/thumbnails/manifest.json`. Nhấn ảnh để xem lớn hoặc **Mở thư mục ảnh** để lấy file.

Render 1080p tự tạo thumbnail nếu chưa có bộ hợp lệ; các lượt sau giữ ảnh chính đã chọn. Lỗi tạo thumbnail được báo riêng, không biến video đã render thành thất bại. Có thể tạo lại ảnh mà không render lại video.

Mỗi video dùng một ảnh chính; 3 phương án là để lựa chọn hoặc thử A/B, không phải số ảnh bắt buộc. Theo [hướng dẫn thumbnail của YouTube](https://support.google.com/youtube/answer/72431?hl=vi), video ngang được khuyến nghị 3840×2160, JPG/PNG và 16:9. Mức dưới 2 MB là mục tiêu xuất bảo thủ của app, không phải giới hạn desktop/API hiện hành. [YouTube cho phép thử tối đa 3 phương án](https://support.google.com/youtube/answer/13861714?hl=vi) khi kênh/video đủ điều kiện. App chỉ kiểm tra thông số file; người dùng cần xem lại nội dung ảnh/chữ theo chính sách YouTube. Chưa có upload trực tiếp lên YouTube.

## Nâng cấp và kiểm thử

Migration `0002_project_audio.sql` bổ sung cấu hình và metadata; `0007_chapter_target_minutes.sql` lưu thời lượng kịch bản của chương. `0006_automation.sql` thêm cài đặt theo dõi chương mới và hàng đợi tạo video. `0003_dialogue_delivery_edits.sql` tách chỉnh sửa người nói/cảm xúc khỏi chỉnh sửa bản dịch, để câu chưa dịch vẫn được AI xử lý. Bộ truyện/chương cũ giữ chế độ Kể chuyện, phong cách, đoạn sửa tay và audio hiện tại. Prompt được nhúng vào binary, không phụ thuộc thư mục chạy của bản đóng gói.

Kiểm tra: `pnpm.cmd build`, `cargo check --workspace`, `cargo test --workspace`, và `worker/.venv/Scripts/python.exe -m pytest worker/tests -q -p no:cacheprovider --basetemp=worker/.pytest_tmp/project-audio`.

Các test mới trong `crates/core/tests/project_audio.rs` dùng SQLite và workspace tạm, không gọi API tính phí. Kiểm thử UI có thể chạy với IPC giả lập để kiểm tra lưu cài đặt, sửa nhân vật, xác nhận đổi chế độ và lưu nhãn cảm xúc; cần kiểm tra thêm trong bản desktop khi nghiệm thu chất lượng audio.

Phân tích metadata được lưu độc lập với bản dịch: sửa câu dịch không ngăn AI bổ sung người nói/cảm xúc; sửa người nói/cảm xúc không khóa câu chưa dịch. Kết quả lấy từ cache cũng được áp dụng lại, đồng thời tôn trọng hai loại chỉnh sửa tay này.

## Đăng YouTube

### Kết nối kênh (làm một lần)

1. Trong Google Cloud Console, tạo hoặc chọn dự án và bật **YouTube Data API v3**.
2. Cấu hình màn hình đồng ý OAuth. Ở chế độ *Testing*, thêm tài khoản của bạn vào *Test users*; Google làm phiên đăng nhập hết hạn sau 7 ngày, khi đó cần kết nối lại.
3. Tạo **OAuth Client ID** loại **Desktop app**.
4. Trong app: **Cài đặt AI & API → Kênh YouTube**, dán Client ID và Client Secret, bấm **Lưu OAuth Client**, rồi **Kết nối kênh**.

Đăng nhập dùng trình duyệt mặc định, chuyển hướng về `127.0.0.1` kèm PKCE. App xin hai quyền: tải video (`youtube.upload`) và đọc thông tin kênh (`youtube.readonly`). Client ID, Client Secret và refresh token nằm trong Windows Credential Manager. Khi Google từ chối phiên đăng nhập (`invalid_grant`), app xóa phiên và yêu cầu kết nối lại. **Ngắt kết nối** chỉ xóa phiên trên máy, vì thu hồi token ở Google sẽ hủy cả quyền khác của cùng dự án (ví dụ Google Drive); muốn thu hồi, vào `myaccount.google.com/permissions`.

### Đăng video (Bước 10)

- Chỉ đăng `render/final_1080p.mp4`. Thông tin video lưu ở `render/publish.json`, mặc định ở chế độ **Riêng tư**.
- Giới hạn: tiêu đề 100 ký tự, mô tả 5000 byte, tổng thẻ 500 ký tự (thẻ có dấu cách tính thêm 2); không dùng `<` `>`.
- Phải tự chọn video có dành cho trẻ em hay không. Mục khai báo nội dung AI (`containsSyntheticMedia`) bật sẵn.
- Hẹn giờ công khai chỉ dùng với chế độ Riêng tư.
- Thumbnail đang chọn ở Bước 9 được đặt sau khi tải xong. Lỗi thumbnail (thường do kênh chưa xác minh số điện thoại) không làm hỏng lượt đăng; có thể đặt lại trong **Lịch sử đăng**.

### Gián đoạn và chống đăng trùng

- Video được tải theo phần 8 MiB; lỗi mạng hoặc máy chủ được thử lại tự động. Sau khi dừng, tắt app hoặc mất mạng, bấm **Đăng** lại để tiếp tục phần còn dở. Đổi thông tin video trước khi tiếp tục thì app mở phiên mới.
- File đã đăng (nhận diện bằng nội dung) bị chặn đăng lại, trừ khi bật **Đăng thêm bản mới**. Render lại tạo file khác nên được đăng bình thường.
- Nếu đã gửi hết file mà không nhận được xác nhận và phiên không còn, trạng thái là *Không rõ*: kiểm tra YouTube Studio trước khi đăng thêm.

### Giới hạn của YouTube

Mỗi dự án API có hạn mức riêng (xem *Quotas* trong Cloud Console). Dự án chưa được Google kiểm duyệt có thể bị khóa video ở chế độ riêng tư; khi chế độ thực tế khác chế độ yêu cầu, app hiện cảnh báo.

## Gộp chương

Mỗi chương vẫn được dựng thành `final_1080p.mp4` riêng như bình thường, sau đó các video được nối lại. Chương đã có video không bị dựng lại.

### Tự động từ link (theo bước nhảy)

Trong **Cài đặt bộ truyện → Tự động**, nhập link, đặt **Số chương mỗi video** từ 2 đến 100, tùy chọn **Từ chương** / **Đến chương**, bật **kiểm tra định kỳ**, bấm **Lưu & kiểm tra ngay**.

- App tải đủ một nhóm, xếp hàng dựng từng chương, ghép video, rồi tải nhóm tiếp theo. Hết chương thì chờ chương mới theo chu kỳ kiểm tra.
- Nhóm tính theo **số lượng chương** theo thứ tự (chương lẻ như 5.5 cũng tính là một chương).
- Nhóm cuối chưa đủ thì chờ, trừ khi bật tùy chọn dựng video ngắn hơn hoặc đã chạm **Đến chương**.
- Bật gộp chương hoặc đổi **Từ chương** sẽ làm lại từ chương đó; chương đã có video được dùng lại.
- Nhóm bị lỗi được tự chạy lại tối đa 3 lần, mỗi chu kỳ một lần. Hết ngân sách ngày thì thử lại ở các chu kỳ sau mà không tính vào 3 lần. Chương do bạn hủy không tự chạy lại.
- **Hủy** một tập tự động nghĩa là bỏ qua nhóm đó. Muốn dừng hẳn, tắt kiểm tra định kỳ.

### Gộp tay

Trong **Tiến trình tự động → Gộp chương thành một video**, chọn bộ truyện, **Từ chương**, **Đến chương** và tùy chọn **Bước nhảy**. Ứng dụng chỉ gộp chương đã tải và tự tạo video còn thiếu. Một video gộp tối đa 100 chương. Nếu chọn hơn 100 chương, hãy chọn bước nhảy để chia thành nhiều video.

### Kết quả

Trong `series/<bộ>/compilations/<từ>-<đến>-<mã>/`: video `.mp4`, phụ đề `.srt` đã dời mốc thời gian, và `chapters.txt` (mốc `00:00 Chương 1` để dán vào mô tả YouTube). Nếu mọi chương cùng định dạng, video được nối không mã hóa lại; nếu khác (ví dụ đổi bộ mã hóa), toàn bộ được mã hóa lại và lâu hơn. Sửa một chương: render lại chương đó rồi bấm **Ghép lại**.

Thời lượng video gộp bằng tổng các chương; giảm **số phút kể chuyện mỗi chương** nếu video quá dài.

## Hiểu ảnh và Dịch cùng lúc

Ở **Bước 5–6**, nhóm nút **Hiểu ảnh + Dịch cùng lúc**: trang nào hiểu ảnh xong thì được dịch ngay, trong lúc các trang khác vẫn đang hiểu ảnh. Số lượt gọi cùng lúc theo **Số request API song song**.

- Trang được dịch khi AI chưa đọc hết chương, nên người nói và xưng hô ở các trang đầu có thể kém nhất quán hơn chạy Bước 5 rồi Bước 6.
- Trang hiểu ảnh lỗi thì chưa được dịch. Bấm lại **Chạy phần thiếu**.
- **Chạy phần thiếu** không dịch lại trang đã dịch thành công và không có gì đổi.
- Chạy tự động vẫn làm hết Bước 5 rồi mới sang Bước 6.

## Kịch bản và Giọng cùng lúc

Ở **Bước 7–8**, nhóm nút **Kịch bản + Giọng cùng lúc**: phần kịch bản nào viết xong thì được tạo giọng ngay, trong lúc AI viết phần tiếp theo. Dùng giọng đang chọn trên màn hình.

- Kịch bản và giọng được tạo bằng đúng chức năng của hai bước riêng, nên chất lượng không đổi theo thiết kế.
- Kịch bản vẫn viết lần lượt; giọng tạo từng đoạn một.
- Viết xong toàn bộ, mọi đoạn còn thiếu giọng (kể cả đoạn cũ) được tạo nốt. Đoạn lỗi được thử thêm một lần; còn thiếu thì app báo lỗi.
- Giọng được tạo trước khi bạn duyệt lời. Sửa đoạn nào thì tạo lại giọng đoạn đó.
- Nút kịch bản cũ, **Tạo TTS cả chương** và chạy tự động không đổi.
