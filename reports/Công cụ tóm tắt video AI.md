# Neo lời kể tiếng Việt vào mốc giờ gốc

Phương án nên làm là một pipeline **"lời kể bám transcript, cảnh lấp theo giọng đọc"**. Transcript có mốc giờ là xương sống, theo thứ tự ưu tiên: phụ đề có sẵn, rồi ASR local bằng faster-whisper int8, cuối cùng là ASR cloud. LLM viết kịch bản tiếng Việt và **chỉ tham chiếu ID đoạn thoại/ID shot**, không tự viết timestamp. Sau đó app đo độ dài TTS thật và lấp cảnh gốc theo "đồng hồ TTS". Mỗi segment được render bằng FFmpeg/NVENC rồi nối lại. Đây đúng là con đường mà hai dự án mở gần nhất với yêu cầu đã đi: NarratoAI (MIT, ~12k★) và zenstory-ai/video-recap-skills (MIT). Các sản phẩm thương mại (Recapo, 剪映 "智能解说粗剪", AI解说大师) khác nhau chủ yếu ở khâu khó nhất là "原片匹配", tức khớp từng câu kể với đúng cảnh gốc. Với stack mặc định đề xuất (ASR local, Gemini Flash cho phân tích và kịch bản, VieNeu hoặc Gemini TTS), chi phí API vào khoảng **\$0.1–0.4 cho 1 video 60 phút** và **\$1–2 cho 10 video 60 phút**. GPU 4 GB đủ dùng vì chỉ ASR, và tùy chọn là xóa phụ đề, chiếm GPU, theo kiểu tuần tự. Về kỹ thuật, nên thêm module mới `crates/core/src/recap/` với mười "stage adapter" có thể thay bằng tool ngoài (CLI, worker Python, HTTP). Cần một bảng `recap_jobs` riêng vì bảng `jobs` hiện tại có `chapter_id NOT NULL` trỏ tới `chapters`. Renderer cũng phải viết mới, vì `TimelineClip` hiện chỉ biểu diễn ảnh panel, chưa biểu diễn đoạn video. Rủi ro lớn nhất không nằm ở kỹ thuật mà ở pháp lý: một bản recap kể trọn cốt truyện bằng footage của người khác là đúng dạng bị nhắm tới trong chính sách YouTube, trong cách giới luật Việt Nam diễn giải Điều 25 Luật SHTT, và trong các vụ "fast movie" ở Nhật (bồi thường ¥500 triệu). Vì vậy tính năng cần có rào chắn và tuyệt đối không có tính năng "lách Content ID".

## Thị trường đã hội tụ về một pipeline năm khâu, và chỗ khó là khớp cảnh

Mọi công cụ thực tế đều chạy cùng một chuỗi: hiểu video, viết kịch bản bình luận, TTS, khớp cảnh gốc với lời kể, rồi đốt phụ đề. Recapo.ai ("Film Recap Agent") nhập link YouTube/TikTok/Bilibili/Douyin, trích plot point, viết kịch bản, tạo voiceover đồng bộ và dựng bản cắt, kèm workspace dạng block để sửa ([powerfulai.tools](https://powerfulai.tools); [recapo.ai](https://recapo.ai)). Giá theo tổng hợp bên thứ ba dao động khoảng **\$19–129/tháng** theo credit, và các nguồn không thống nhất với nhau ([powerfulai.tools](https://powerfulai.tools)). Ở Trung Quốc, 剪映 có "智能解说粗剪/AI文字成片": người dùng nhập kịch bản, app tự khớp clip từ footage đã nhập ([jianying.com](https://www.jianying.com)). AI解说大师 thì cắt clip gốc theo từng câu kể và chỉnh tốc độ cho khớp ([jieshuo.cn](https://jieshuo.cn)). Lời phàn nàn phổ biến nhất về cả nhóm này là **"画面与文案对不上"**, tức hình không khớp lời, khiến người dùng phải thay shot bằng tay ([baidu.com](https://www.baidu.com); [sohu.com](https://www.sohu.com)). Các tool Việt Nam như NHQ Video Tools nhấn mạnh việc **nhận diện nhân vật để giữ xưng hô tiếng Việt nhất quán** ([nhq.tools](https://nhq.tools)). Đây là chất lượng riêng của tiếng Việt mà app đã có nền móng qua `story_memory.rs` và `ai/character_guard.rs`.

Nhóm clipper kiểu OpusClip giải bài toán khác. ClipAnything chấm điểm "Virality Score" 0–99 dựa trên Hook, Flow, Value, Trend ([opus.pro](https://www.opus.pro/clipanything)). Người dùng phàn nàn clip "bắt đầu giữa câu, bỏ phần dẫn dắt" ([reddit.com/r/opusclip](https://www.reddit.com/r/opusclip/)). API tính **1 credit = 1 phút nguồn** ([opus.pro pricing](https://www.opus.pro/pricing)), nên 10×60 phút đã vượt gói Pro 300 credit mà vẫn không có lời kể. Bài học: recap cần **độ phủ cốt truyện theo quan hệ nhân quả**, không phải các khoảnh khắc "viral" rời rạc. Rubric hook chỉ nên mượn để chọn cảnh mở đầu. Không recap SaaS nào có API công khai cho kiểu "N link → 1 video kể chuyện", và render API như Shotstack (\$0.20/phút PAYG, [shotstack.io](https://shotstack.io/pricing/)) đòi upload hàng GB nguồn. Kết luận: **tự dựng local, chỉ "mua" khâu hiểu nội dung và TTS**.

Về mã nguồn mở, NarratoAI là bản thiết kế gần nhất. Nó đã có đầu vào nhiều video, chuỗi prompt `plot_analysis → segment_planning → narration_copy → script_generation → script_matching → script_repair`, phân biệt đoạn giữ tiếng gốc (OST) với đoạn kể, tham số `narration_language`, và cắt bằng FFmpeg ([NarratoAI](https://github.com/linyqh/NarratoAI)). Prompt `segment_planning` quy định những luật đáng giữ nguyên: timestamp **cục bộ theo từng `video_id`** (không cộng dồn); không chồng lấn; bỏ intro/outro/quảng cáo; đoạn OST dài 3–10 s; **không bao giờ ≥3 đoạn OST liên tiếp**; **bắt buộc có đoạn kể làm cầu nối khi đổi video**; segment đầu phải là hook. Độ dài footage ước theo "số ký tự/5 = giây" ([segment_planning.py](https://github.com/linyqh/NarratoAI/blob/main/app/services/prompts/film_tv_narration/segment_planning.py)). `clip_video.py` cắt bằng `-ss … -i … -t`, kéo clip bằng thời lượng TTS cộng 1 s, và cố ý **không dùng CUDA decode trong filter chain** vì gây lỗi ([clip_video.py](https://github.com/linyqh/NarratoAI/blob/main/app/services/clip_video.py)). Điểm yếu: roadmap của chính NarratoAI vẫn ghi "tự khớp theo voiceover, kịch bản và footage" và "khớp mặt nhân vật" là **chưa làm** ([NarratoAI README](https://github.com/linyqh/NarratoAI)).

video-recap-skills bổ sung đúng phần NarratoAI còn thiếu: luật nghề dựng và một bộ lắp ráp "cơ học" cho recap dài **20–60 phút, nhiều tập**. Các luật gồm: hook xung đột trong 3 s đầu; lời kể theo đoạn 10–25 s; khối tiếng gốc 5–15 s; dưới lời kể ưu tiên cảnh phản ứng/hành động/cảnh trống và tránh mặt đang nói; **đo TTS thật trước, rồi rút gọn chữ hoặc kéo dài footage thay vì đổi tốc độ audio** ([README](https://github.com/zenstory-ai/video-recap-skills)). `plan.py` báo ERROR khi shot ngắn hơn 0.75× mệnh đề (tức cho phép làm chậm hình tới 0.75×). Nó cắt các khoảng lặng >1.2 s trong khối OST. QA lấy mẫu 40 mệnh đề × 3 khung, **đạt khi ≥36 khớp hình** ([long-form.md](https://github.com/zenstory-ai/video-recap-skills/blob/main/skills/video-recap/references/long-form.md)). Công cụ này tự nhận là "chỉ đo, lượng tử hóa, xếp và báo cái không vừa, không bao giờ tự viết lại" ([plan.py](https://github.com/zenstory-ai/video-recap-skills/blob/main/skills/video-recap/scripts/plan.py)). Đây là triết lý nên dùng cho module `recap/fit.rs`. Các mảnh phụ trợ khác: AutoClip (MIT) có hình dạng **Tauri + Python, local-first** y hệt app, và chỉ gửi transcript lên LLM, còn vision chỉ nhận khung lấy mẫu ([autoclip](https://github.com/zhouxiaoka/autoclip)). VideoLingo (Apache-2.0) có bộ giải hệ số tốc độ theo chunk bằng `atempo` ([_10_gen_audio.py](https://github.com/Huanshere/VideoLingo/blob/main/core/_10_gen_audio.py)). Tóm lại, **không dự án OSS nào nhắm thẳng vào "recap tiếng Việt từ nhiều link video châu Á"**. Khoảng trống này hiện chỉ có tool đóng như Review Film Studio ([README](https://github.com/ThanhTrunggDEV/Review-Film-Releases)).

### Giấy phép quyết định cái gì được chép, cái gì chỉ được đọc

App là MIT, nên ranh giới bản quyền mã nguồn phải rõ ngay từ đầu. Bảng dưới lấy license theo GitHub API ngày 2026-12-04.

| Dự án | License | Cách dùng an toàn |
|---|---|---|
| NarratoAI, video-recap-skills, AutoClip, MoneyPrinterTurbo, FunClip, AIEVv2, faster-whisper, MoviePy, TransNetV2, ClipsAI | MIT | **Được port** prompt, thuật toán, đoạn code (giữ ghi công) |
| VideoLingo, video-subtitle-extractor, video-subtitle-remover (VSR), SoniTranslate, Qwen3-VL, Qwen3-ASR | Apache-2.0 | **Được port/nhúng**, giữ NOTICE |
| WhisperX (BSD-2), PySceneDetect (BSD-3), PhoWhisper (BSD-3, cần xác minh) | BSD | **Được dùng** làm dependency |
| movie-narrator, MoneyPrinterV2, hotclip | AGPL-3.0 | **Chỉ tham khảo ý tưởng**, không chép code |
| pyvideotrans, VideoCaptioner, MoneyPrinterPlus, LosslessCut | GPL | **Chỉ tham khảo**, hoặc gọi như tiến trình riêng không sửa đổi sau khi rà soát pháp lý |
| AI-Movie-Shorts, LLMVS, wxh1996/VideoAgent | Không có license | Coi là "all rights reserved", chỉ lấy ý tưởng |
| Jina-CLIP-v2 | CC-BY-NC-4.0 | **Không dùng** trong bản thương mại ([model card](https://huggingface.co/jinaai/jina-clip-v2)) |
| viXTTS | Coqui Public Model License | **Không thương mại** ([model card](https://huggingface.co/capleaf/viXTTS)) |
| Remotion | Custom (miễn phí cho công ty ≤3 người) | Tránh, vì cần Node/Chromium ([LICENSE](https://github.com/remotion-dev/remotion/blob/main/LICENSE.md)) |

License trong bảng được lấy theo GitHub API của từng repo ngày 2026-12-04. Trước khi phát hành, cần kiểm tra lại cả license của các dependency kéo theo, ví dụ trọng số IndexTTS, OmniVoice, demucs.

## Bộ công cụ mặc định vừa 4 GB VRAM và tốn dưới một đô mỗi giờ nguồn

Nguyên tắc chọn tool có ba ý. **Transcript là "đồng hồ chuẩn"**, mọi output LLM tham chiếu ID segment chứ không bịa timestamp. **Thị giác chỉ dùng có chọn lọc** cho các quãng ít thoại. **GPU chỉ chạy một model mỗi lúc**, đi qua semaphore `ResourceLimits.gpu = 1` sẵn có trong `job.rs`. Các bảng sau so sánh từng khâu. Dòng **in đậm** là mặc định, các dòng còn lại là adapter thay thế.

### Tải nguồn và lấy transcript

yt-dlp vẫn là chuẩn, nhưng từ cuối 2025 nó **cần runtime JavaScript bên ngoài, mặc định là Deno ≥ 2.3**, để giải challenge của YouTube ([yt-dlp EJS wiki](https://github.com/yt-dlp/yt-dlp/wiki/EJS)). Nó cũng phải được cập nhật thường xuyên. Wiki ghi nhận ngưỡng khoảng **300 video/giờ** cho phiên khách ([Extractors wiki](https://github.com/yt-dlp/yt-dlp/wiki/Extractors)), dư cho 10 link. Bước rẻ nhất là `--skip-download --write-subs --write-auto-subs`. Nếu có phụ đề người làm, có thể bỏ hẳn ASR. Gemini nhận thẳng URL YouTube, nhưng chỉ video công khai, **1 URL/request** và **8 giờ/ngày ở free tier** ([Gemini video docs](https://ai.google.dev/gemini-api/docs/video-understanding)).

| Khâu | Lựa chọn | Local/Cloud | Chi phí | VRAM | License | Chất lượng / ghi chú |
|---|---|---|---|---|---|---|
| Nguồn | **File local (mặc định ưu tiên)** | Local | 0 | 0 | — | Không vướng ToS. Đường "sạch" cho nội dung tự sở hữu/có phép |
| Nguồn | **yt-dlp.exe + deno.exe (adapter CLI)** | Local | 0 | 0 | Unlicense / MIT | Hỗ trợ YouTube, Bilibili, TikTok… Cần cập nhật `-U` định kỳ |
| Nguồn | Gemini YouTube URL (không tải) | Cloud | theo token | 0 | ToS Google | Chỉ để *hiểu*, không cắt được hình |
| Transcript | **Phụ đề có sẵn (yt-dlp subs)** | Local | 0 | 0 | — | Auto-sub không có dấu câu, coi là "noisy" |
| Transcript | **faster-whisper large-v3-turbo int8 + Silero VAD** | Local | 0 | ~3 GB | MIT | large-v3 int8 ~3.0–3.3 GB VRAM. Turbo nhanh ~4–5× ([faster-whisper](https://github.com/SYSTRAN/faster-whisper)) |
| Transcript (vi) | PhoWhisper-medium/large (CT2) | Local | 0 | ~2–3 GB | BSD-3 | WER VIVOS 4.67% (large) ([PhoWhisper](https://github.com/VinAIResearch/PhoWhisper)) |
| Transcript (zh) | SenseVoice-Small / Paraformer (FunASR) | Local | 0 | thấp | License model riêng của FunASR | Nhanh hơn Whisper-Large ~15–17×, CER Mandarin tốt hơn ([SenseVoice](https://github.com/FunAudioLLM/SenseVoice)) |
| Transcript | Qwen3-ASR 0.6B/1.7B + ForcedAligner | Local | 0 | 1.7B bf16 ~3.4 GB (sát giới hạn) | Apache-2.0 | Một model cho vi/zh/ja/ko/en ([Qwen3-ASR](https://github.com/QwenLM/Qwen3-ASR)). Nên đem ra so sánh thực tế |
| Transcript | ElevenLabs Scribe v2 / AssemblyAI | Cloud | \$0.22/h / \$0.15/h | 0 | ToS | Scribe tự báo WER tiếng Việt ≤5% ([ElevenLabs](https://elevenlabs.io/pricing/api); [AssemblyAI](https://www.assemblyai.com/pricing)) |
| Transcript | Gemini audio-in (dịch + tóm tắt luôn) | Cloud | ~\$0.12/h input | 0 | ToS | 32 token/s audio ([Gemini audio](https://ai.google.dev/gemini-api/docs/audio)). Timestamp thô hơn Whisper |
| Transcript | FPT.AI STT | Cloud | 540–700 VND/phút | 0 | ToS | Đắt gấp 5–10× API toàn cầu ([FPT.AI](https://fpt.ai/pricing)) |
| Transcript (hardsub) | video-subtitle-extractor (OCR) | Local | 0 | GPU tùy chọn | Apache-2.0 | Tốt hơn ASR khi audio nhiều nhạc/SFX ([repo](https://github.com/YaoFANGUK/video-subtitle-extractor)) |

NVIDIA Parakeet/Canary loại ngay vì chỉ hỗ trợ **25 ngôn ngữ châu Âu**, không có vi/zh/ja/ko ([parakeet-tdt-0.6b-v3](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3)). Trên Windows, CTranslate2 cần DLL của **CUDA 12 + cuBLAS + cuDNN 9**. Hướng thực dụng là cài `nvidia-cublas-cu12 nvidia-cudnn-cu12==9.*` vào venv của worker, hoặc dùng adapter CLI `faster-whisper-xxl` của Purfview ([whisper-standalone-win](https://github.com/Purfview/whisper-standalone-win)). Chống hallucination cho file 30–60 phút gồm: `vad_filter=True`, `condition_on_previous_text=False`, temperature 0, và blocklist câu rác kiểu "Thanks for watching" ([faster-whisper README](https://github.com/SYSTRAN/faster-whisper)).

### Tách cảnh, hiểu hình, và khớp cảnh

PySceneDetect v0.7.3 (BSD-3) chạy trên CPU, không cần trọng số, và `AdaptiveDetector` xử lý camera chuyển động nhanh tốt hơn ([PySceneDetect](https://github.com/Breakthrough/PySceneDetect)). TransNetV2 có F1 ClipShots 77.9 / BBC 96.2. Input của nó chỉ **48×27 px**, nên VRAM rất nhỏ và có bản port PyTorch ([TransNetV2](https://github.com/soCzech/TransNetV2)). FFmpeg `scdet` là fallback không cần dependency, chạy thẳng từ Rust ([FFmpeg filters](https://ffmpeg.org/ffmpeg-filters.html#scdet)). Về hiểu hình: Gemini lấy mẫu 1 fps, khoảng **66 token/khung ở độ phân giải low** (~100 token/s tính cả audio), và chỉ tính tiền đoạn được cắt qua `videoMetadata.start_offset/end_offset` ([Gemini video docs](https://ai.google.dev/gemini-api/docs/video-understanding)). Nhờ đó app có thể chỉ gửi các quãng ít thoại. Qwen3-VL-2B Q4 local chỉ vừa 4 GB với clip ngắn và ít khung ([llama.cpp multimodal](https://github.com/ggml-org/llama.cpp/blob/master/docs/multimodal.md)). Về embedding: SigLIP 2 (Apache-2.0, đa ngôn ngữ) dùng được cho truy hồi text→ảnh ([SigLIP2](https://huggingface.co/google/siglip2-base-patch16-256)).

| Khâu | Lựa chọn | Local/Cloud | Chi phí | VRAM | License | Ghi chú |
|---|---|---|---|---|---|---|
| Tách cảnh | **PySceneDetect AdaptiveDetector, decode 320 px** | Local CPU | 0 | 0 | BSD-3 | Ước tính 3–8 phút/giờ video, cần đo |
| Tách cảnh | TransNetV2 (PyTorch) | Local GPU | 0 | rất nhỏ | MIT | Chế độ "chính xác" cho dissolve/hành động |
| Tách cảnh | FFmpeg `scdet` | Local | 0 | 0 | LGPL build | Fallback khi chưa cài worker extras |
| Hiểu hình | **Gemini Flash low-res, chỉ quãng ít thoại** | Cloud | ~\$0.05/giờ nguồn nếu ~15 phút cần nhìn | 0 | ToS | Caption + nhân vật + hành động theo shot |
| Hiểu hình | Gemini toàn bộ video low-res | Cloud | ~\$0.35/giờ | 0 | ToS | Cho anime/hành động ít thoại |
| Hiểu hình | Qwen3-VL-2B GGUF (llama.cpp) | Local | 0 | ~3–3.5 GB | Apache-2.0 | Chỉ keyframe. Tranh VRAM với ASR |
| Hiểu hình | TwelveLabs Pegasus | Cloud | trả phí | 0 | ToS | NarratoAI có backend này ([README](https://github.com/linyqh/NarratoAI)) |
| Khớp cảnh | **Tham chiếu ID + chấm điểm luật (Rust)** | Local | 0 | 0 | MIT (tự viết) | Không cần model |
| Khớp cảnh | SigLIP2-base embedding (tùy chọn) | Local | 0 | <1 GB fp16 | Apache-2.0 | Lấp chỗ trống, re-rank |
| Phụ đề cứng | **OCR dò dải phụ đề (RapidOCR có sẵn) + blur/crop-zoom bằng FFmpeg** | Local | 0 | 0 | Apache-2.0 | Phụ đề Việt đè lên đúng dải đó |
| Phụ đề cứng | VSR `sttn-auto` / `lama`, chỉ chạy trên clip đã chọn | Local GPU | 0 | ≤4 GB (cần đo) | Apache-2.0 | ([VSR](https://github.com/YaoFANGUK/video-subtitle-remover)) |
| Phụ đề cứng | ProPainter | Local GPU | 0 | 6–7 GB fp16 ở 640×480 | cần xác minh | **Không khả thi trên 4 GB** ([ProPainter](https://github.com/sczhou/ProPainter)) |

Worker đã có sẵn hai mảnh quan trọng cho khâu phụ đề cứng. `text_detect.py` có singleton RapidOCR, `inpaint.py` có LaMa ONNX (`big-lama.onnx`) với fallback OpenCV Telea. Như vậy dò dải phụ đề chỉ là thêm một method mới. Nhưng LaMa từng khung sẽ nhấp nháy theo thời gian, nên chế độ "xóa sạch" phải đi qua STTN của VSR (có tính liên khung). VSR đòi Python 3.12+, còn worker hiện ghim `>=3.11,<3.13`. Vì vậy VSR nên chạy như **adapter CLI trong môi trường riêng**, không trộn dependency.

### Viết kịch bản, giọng đọc, dựng và đăng

Một transcript 60 phút khoảng 15–40k token, vừa trong một lượt gọi của mọi model long-context. Với 10 tập (~200–400k token), **hierarchical merging** cho độ mạch lạc tốt nhất theo BooookScore ([arXiv 2310.00785](https://arxiv.org/abs/2310.00785)). Chain of Density cho thấy viết lại ở độ dài cố định thì bước 2–3 là điểm ngọt, đến bước 4–5 thì khó đọc ([arXiv 2309.04269](https://arxiv.org/abs/2309.04269)). Về giọng: VieNeu-TTS v3 Turbo có 48 kHz, 25 giọng preset, clone từ 3–8 s, cue cảm xúc `[cười]`/`[thở dài]`, và chạy CPU ONNX với RTF ≈ 0.35–0.6 ([VieNeu-TTS](https://github.com/pnnbao97/VieNeu-TTS)). App đã có extra `vieneu==3.8.5` trong `worker/pyproject.toml`. Gemini 3.8 Flash TTS giá **\$9/M token audio đến 31/12/2026** (≈ \$0.00225 cho 10 s), rồi **tăng gấp đôi từ 1/1/2027** ([Gemini pricing](https://ai.google.dev/gemini-api/docs/pricing)).

| Khâu | Lựa chọn | Local/Cloud | Chi phí | VRAM | License | Ghi chú |
|---|---|---|---|---|---|---|
| LLM kịch bản | **Gemini 3 Flash** (\$0.50/M in, \$3/M out) | Cloud | ~\$0.05/giờ nguồn | 0 | ToS | Provider sẵn có trong `ai/providers.rs` |
| LLM kịch bản | Claude/GPT tier cao (giả định \$3/\$15) | Cloud | ~\$0.24/giờ nguồn | 0 | ToS | Dùng cho bước `narration_copy` nếu muốn văn hay hơn |
| LLM kịch bản | Ollama/LM Studio qua OpenAI-compatible | Local | 0 | 4 GB chỉ chạy được model nhỏ | tùy model | Chất lượng tiếng Việt kém, chỉ để offline |
| TTS | **VieNeu v3 Turbo (CPU ONNX)** | Local | 0 | 0 | xác minh LICENSE repo | Không tranh GPU với NVENC |
| TTS | **Gemini 3.8 Flash TTS** | Cloud | ~\$0.135/10 phút (2026) | 0 | ToS | Biểu cảm tốt. Giá tăng năm 2027 |
| TTS | Edge TTS (Hoài My, Nam Minh) | Cloud không chính thức | 0 | 0 | endpoint không chính thức | movie-narrator cảnh báo chỉ nên dùng cá nhân/phi thương mại ([README](https://github.com/zcbacxc/movie-narrator)) |
| TTS | ElevenLabs v3 | Cloud | \$0.08/1k ký tự (~\$0.7–0.8/10 phút) | 0 | ToS | ([ElevenLabs](https://elevenlabs.io/pricing/api)) |
| TTS | FPT.AI | Cloud | gói trả trước, ~2.000 VND/10 phút | 0 | ToS | Giọng Bắc/Trung/Nam |
| TTS | F5-TTS Vietnamese (zalopay) | Local GPU | 0 | cần đo | CC-BY-4.0 | Clone giọng. Hay lỗi với tên riêng hiếm ([model card](https://huggingface.co/zalopay/vietnamese-tts)) |
| Render | **FFmpeg filtergraph, render từng segment bằng NVENC + concat `-c copy`** | Local | 0 | NVENC | LGPL build sẵn có | Resume và cache theo segment |
| Render | MoviePy v2 / editly / MLT | Local | 0 | — | MIT/MIT/LGPL | Chậm hơn hoặc thêm runtime. MLT XML dùng được để xuất dự án |
| Render | Shotstack | Cloud | \$0.20/phút | 0 | ToS | Phải upload clip, ưu tiên thấp |
| Xuất dự án | Draft CapCut/JianYing | Local | 0 | 0 | xác minh license pyJianYingDraft | NarratoAI và video-recap-skills đều có |
| Nhạc nền | Thư viện local gắn tag + `sidechaincompress` | Local | 0 | 0 | theo bài | Pixabay/Jamendo là adapter tùy chọn |
| Đăng | **`youtube/` sẵn có + bảng upload mới** | Cloud | 0 | 0 | — | Resumable, thumbnail, metadata |

Một điểm hiệu chuẩn quan trọng: `ai/batch.rs::narration_word_budget` đã tính tốc độ đọc thật. Hàm lấy trung vị số âm tiết/phút từ tối đa 60 đoạn audio đã lưu của cùng giọng và cùng backend, mặc định **260 âm tiết/phút** khi có dưới 5 mẫu. Nghiên cứu không tìm được chuẩn nào có nguồn đáng tin về tốc độ kể tiếng Việt, chỉ có các ước lượng 170–280 âm tiết/phút từ nguồn yếu. Recap nên **dùng lại hàm này** thay vì hằng số mới, và vẫn chạy vòng đo-sửa sau TTS.

## Kiến trúc adapter mười khâu gắn vào crates/core và worker hiện có

Toàn bộ tính năng nằm trong một module mới `crates/core/src/recap/`. Module này **dùng lại hạ tầng sẵn có** thay vì nhân bản: `LlmProvider`/`HttpLlmProvider`, `generate_validated_json_with_check` (tự sửa một lần khi JSON sai), `RecordingProvider` (ghi chi phí), `ResourceLimits` (semaphore GPU/FFmpeg/API dùng chung để recap không giành 4 GB VRAM với pipeline truyện tranh), `WorkerPool::call_pooled` (JSON-lines), `tts.rs`, các helper FFmpeg trong `render.rs`/`video_merge.rs`/`shorts.rs`, và `youtube/`. Sơ đồ dưới thể hiện luồng chính.

```mermaid
flowchart LR
  subgraph UI["React: src/components/recap"]
    V1["RecapSourcesPanel"] --> V2["RecapScriptEditor"] --> V3["RecapRenderPanel"] --> V4["RecapPublishPanel"]
  end
  UI -- "invoke recap_* (src-tauri/src/lib.rs)" --> ORCH
  subgraph CORE["crates/core/src/recap"]
    ORCH["orchestrator.rs: state machine + queue"] --> REG["registry.rs: adapter theo khâu + fallback"]
    ORCH --> STORE["db.rs + artifacts JSON"]
    REG --> S1["source: local / yt-dlp CLI"]
    REG --> S2["transcript: subs / worker ASR / cloud ASR"]
    REG --> S3["shots: worker PySceneDetect / ffmpeg scdet"]
    REG --> S4["vision: Gemini offsets / VLM local"]
    REG --> S5["script: prompt chain qua LlmProvider"]
    REG --> S6["matcher.rs + fit.rs"]
    REG --> S7["subcover: band OCR / VSR CLI"]
    REG --> S8["voice: tts.rs"]
    REG --> S9["render.rs: FFmpeg NVENC per segment"]
    REG --> S10["publish: youtube upload"]
  end
  subgraph WK["worker/src/comic_worker"]
    W1["asr.py"]
    W2["shots.py"]
    W3["subband.py"]
    W4["embed.py"]
  end
  S2 --> W1
  S3 --> W2
  S7 --> W3
  S6 --> W4
  subgraph EXT["Tool ngoài"]
    E1["yt-dlp.exe + deno.exe"]
    E2["VSR / faster-whisper-xxl"]
    E3["Gemini / ElevenLabs / AssemblyAI"]
  end
  S1 --> E1
  S7 --> E2
  S4 --> E3
```

### Hợp đồng adapter: kiểu dữ liệu chặt, runtime linh hoạt

Mỗi khâu có một trait riêng với input/output kiểu hóa. Không dùng một trait "chạy gì cũng được", vì khi đó validator mất tác dụng. Các trait dùng chung phần metadata để UI hiển thị khả năng, chi phí, VRAM, license, và tình trạng cài đặt. Runtime của adapter có bốn loại: `Builtin` (Rust/FFmpeg), `Worker { method }` (Python JSON-lines), `Cli { manifest }` (tiến trình ngoài qua mẫu tham số), và `Http` (API cloud). Kiểu `Cli` là cửa để cắm tool ngoài mà không phải sửa code.

```rust
// crates/core/src/recap/adapter.rs
pub enum Runtime { Builtin, Worker { method: &'static str }, Cli { manifest: PathBuf }, Http }

pub struct AdapterMeta {
    pub id: String,                // "ytdlp", "faster_whisper", "vsr_sttn", ...
    pub stage: RecapStage,         // Source | Transcript | Shots | Vision | Script | Match | SubCover | Voice | Render | Publish
    pub runtime: Runtime,
    pub locality: Locality,        // Local | Cloud
    pub resource: ResourceKind,    // job::ResourceKind: Gpu | Ffmpeg | Api | Cpu
    pub vram_mb: Option<u32>,
    pub license: String,
    pub languages: Vec<String>,
    pub version: String,           // vào input_hash để cache tự hết hạn khi đổi tool
}

#[async_trait]
pub trait TranscriptProvider: Send + Sync {
    fn meta(&self) -> &AdapterMeta;
    async fn health(&self, ctx: &AdapterCtx) -> AdapterHealth;           // đã cài? phiên bản? GPU?
    fn estimate(&self, src: &SourceMedia) -> Estimate;                    // giây, USD
    async fn transcribe(&self, ctx: &AdapterCtx, src: &SourceMedia,
                        opts: &TranscriptOptions, cancel: CancellationToken) -> Result<Transcript>;
}
// Tương tự: SourceProvider, ShotDetector, VisualDescriber, ScriptWriter, ClipMatcher,
// SubtitleCover, NarrationVoice (bọc tts.rs), Renderer, Publisher.
```

`registry.rs` đọc cấu hình người dùng (key `recap_adapters` trong bảng `settings`, dạng JSON `stage → [adapter_id, …]`) và chạy **chuỗi fallback**. Ví dụ với transcript: phụ đề có sẵn → faster-whisper → Scribe. Adapter đầu tiên vượt `health()` và trả output qua validator sẽ thắng. Manifest cho tool CLI đặt ở `<workspace>/tools/recap/<id>/adapter.toml`:

```toml
id = "vsr_sttn"
stage = "subtitle_cover"
runtime = "cli"
license = "Apache-2.0"
resource = "gpu"
vram_mb = 3500
command = "{tools}/vsr/VideoSubtitleRemover.exe"
args = ["-i", "{input}", "-o", "{output}",
        "--subtitle-area-coords", "{band.y1}", "{band.y2}", "{band.x1}", "{band.x2}",
        "--inpaint-mode", "sttn-auto"]
timeout_secs = 1800
[health]
args = ["--help"]
[io]
input = "video/mp4"
output = "video/mp4"
```

Hợp đồng giữa các khâu là **file JSON có version** trong thư mục dự án, còn DB chỉ lưu trạng thái, hash và chỉ mục. Bố cục thư mục: `<workspace>/recaps/<slug>/sources/<source_id>/{media.mp4, audio.m4a, subs.*.vtt, transcript.v1.json, shots.v1.json, keyframes/, captions.v1.json, band.v1.json}`, `analysis/{digest_<source_id>.json, plot.json, glossary.json}`, `script/{plan.json, narration.json, matched.json, timeline.v1.json}`, `audio/seg_###.wav`, `render/{seg_###.mp4, final_1080p.mp4, subs.srt, chapters.txt, qa.json}`, `publish.json`. Tên `final_1080p.mp4` trùng `youtube::VIDEO_FILE`, nên luồng upload có sẵn đọc được ngay. Transcript dùng ID ổn định (`S0001…`) và shot cũng vậy (`V2#K0153`). **LLM chỉ được nhắc tới ID**, còn mốc giờ do code tra ngược. Cách này loại bỏ hẳn lỗi "timestamp bịa" mà NarratoAI phải chống bằng luật trong prompt.

```mermaid
sequenceDiagram
  participant O as "orchestrator.rs"
  participant R as "registry.rs"
  participant DB as "recap_jobs"
  participant A as "Adapter (subs/ASR/cloud)"
  O->>DB: "tìm job succeeded (project, transcript, source_id, input_hash)"
  alt "đã có kết quả cùng hash"
    DB-->>O: "output_ref = transcript.v1.json"
  else "chưa có"
    O->>R: "resolve chain cho khâu transcript"
    loop "từng adapter trong chuỗi"
      R->>A: "health() rồi transcribe()"
      A-->>R: "Transcript hoặc lỗi"
      R->>R: "validate: phủ thời lượng, mật độ chữ, chống hallucination"
    end
    R-->>O: "Transcript hợp lệ đầu tiên"
    O->>DB: "ghi succeeded + output_ref + adapter_id"
  end
```

### Ánh xạ vào file cụ thể của repo

| Vị trí | Thay đổi |
|---|---|
| `crates/core/src/recap/mod.rs` (mới) | Khai báo module con. Thêm `pub mod recap;` vào `crates/core/src/lib.rs` |
| `recap/model.rs` | `RecapProject`, `RecapSource`, `RecapStage`, `RecapMode`, `Transcript`, `Shot`, `PlanSegment`, `Clause`, `ClipRef { source_id, start_ms, end_ms, speed, freeze_ms }`, `RecapTimeline` |
| `recap/db.rs` | CRUD cho các bảng mới. Mẫu `claim`/`next_actionable`/`recover_interrupted` sao từ `compilation.rs` |
| `recap/orchestrator.rs` | State machine dự án và nguồn, chạy song song có giới hạn, resume. Thêm vòng `run_recap_queue` cạnh `run_production_queue`/`run_compilation_queue` trong `automation.rs` |
| `recap/registry.rs`, `recap/adapter.rs`, `recap/adapters/{source,transcript,shots,vision,script,matcher,subcover,voice,render,publish}.rs` | Trait và các implementation mặc định |
| `recap/prompts.rs` + `resources/prompts/recap_*.v1.md` | Prompt chain. Đăng ký trong `ai/prompts.rs::load_prompt` (mẫu `include_str!` sẵn có) |
| `recap/matcher.rs`, `recap/fit.rs` | Chấm điểm và gán shot, khớp thời lượng (thuần Rust, test đơn vị dễ) |
| `recap/render.rs` | Renderer mới cho clip video. Dùng lại `render::video_codec_args`, `run_ffmpeg_with_progress`, `escape_ffmpeg_subtitle_path`, `prepare_prebaked_logo`, `tts::build_ffmpeg_master_filter`, `shorts::build_short_ass_content`/`escape_ass_text`, `video_merge::{merge_videos, merge_srt, time_markers}` |
| `recap/qa.rs`, `recap/policy.rs` | Kiểm tra tự động, rights attestation, credit, nhắc AI disclosure |
| `tts.rs` | Tách `ensure_cached_tts_wav` thành hàm `pub(crate) synthesize_text_wav(engine, text, cfg, out)` để không phụ thuộc `chapter_id` (hiện `synthesize_segment_tts` bắt buộc chapter/segment) |
| `thumbnails.rs` | Mở `generate_thumbnails_for_dir` thành `pub(crate)` cho thư mục render của recap |
| `youtube/mod.rs`, `youtube/upload.rs` | `load/save_recap_publish_document`, upload dùng bảng `recap_uploads` (mẫu `compilation_uploads`) |
| `ai/batch.rs` | `RecordingProvider` hiện ghi `job_id` trỏ tới `jobs`. Thêm biến thể chủ sở hữu chi phí `CostOwner::{Job, RecapJob}` |
| `job.rs` | Thêm `check_recap_budget(project_id)`. Dùng chung `ResourceLimits`. Cân nhắc nâng `ffmpeg` permits lên 2 khi render segment |
| `worker/src/comic_worker/protocol.py` | Thêm vào `METHODS`: `asr_transcribe`, `detect_shots`, `extract_keyframes`, `detect_subtitle_band`, `embed_images`, `embed_texts`, `separate_vocals` (tùy chọn) |
| `worker/src/comic_worker/{asr.py, shots.py, subband.py, embed.py}` (mới) | Import lười như các handler hiện tại. Phát `progress` cho tác vụ dài |
| `worker/pyproject.toml` | Extras mới: `asr = ["faster-whisper"]`, `asr-zh = ["funasr"]`, `scenes = ["scenedetect[opencv]"]`, `embed` (SigLIP2 ONNX) |
| `src-tauri/binaries/` | Không bundle yt-dlp (vì cần tự cập nhật). Quản lý trong `<workspace>/tools/` qua màn "Công cụ ngoài". Giữ FFmpeg LGPL như README đang ghi |
| `src-tauri/src/lib.rs` | Lệnh `recap_create_project`, `recap_add_sources`, `recap_attest_rights`, `recap_start`, `recap_cancel`, `recap_get_state`, `recap_update_segment`, `recap_swap_clip`, `recap_regenerate_segment`, `recap_render`, `recap_get_qa`, `recap_publish`, `recap_tools_status`, `recap_tools_update` |
| `src/App.tsx`, `src/store/useAppStore.ts`, `src/lib/tauriApi.ts` | Mục nav mới, `WorkspaceTab` thêm `"recap"`, state `activeRecapProjectId`, wrapper API |
| `src/components/recap/*` (mới) | Các màn hình mô tả ở phần giao diện |

### Mô hình dữ liệu SQLite

Bảng `jobs` không dùng lại được: `chapter_id TEXT NOT NULL REFERENCES chapters(id)`, và các API của `JobEngine` (`find_matching_succeeded`, `enqueue_job`, `check_api_budget`) đều xoay quanh `chapter_id` + `PipelineStep`. `api_calls.job_id` cũng là khóa ngoại tới `jobs`. Có hai cách. Cách thứ nhất là dựng lại `jobs` với `chapter_id` nullable, nhưng phải rebuild bảng trên dữ liệu thật. Cách thứ hai, **được khuyến nghị**, là một bảng `recap_jobs` song song với cùng ngữ nghĩa (`step`, `item_key`, `input_hash`, `output_ref`), cộng thêm một cột trên `api_calls`.

```sql
-- migrations/0018_recap.sql
CREATE TABLE recap_projects (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  slug TEXT NOT NULL UNIQUE,
  mode TEXT NOT NULL CHECK (mode IN ('single','continuous','anthology')),
  target_seconds INTEGER NOT NULL,
  aspect TEXT NOT NULL DEFAULT '16:9' CHECK (aspect IN ('16:9','9:16')),
  source_lang TEXT NOT NULL DEFAULT 'auto',
  settings_json TEXT NOT NULL DEFAULT '{}',   -- adapters, voice (TtsConfig), ost_ratio, persona, subcover, bgm, logo
  series_id TEXT REFERENCES series(id) ON DELETE SET NULL, -- tùy chọn: dùng chung nhân vật/story memory
  state TEXT NOT NULL DEFAULT 'draft',
  review_mode TEXT NOT NULL DEFAULT 'stop_for_review' CHECK (review_mode IN ('stop_for_review','auto')),
  error TEXT,
  video_path TEXT,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE TABLE recap_sources (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES recap_projects(id) ON DELETE CASCADE,
  ord INTEGER NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('url','file')),
  url TEXT, file_path TEXT, title TEXT, channel TEXT, license_hint TEXT,
  duration_ms INTEGER, width INTEGER, height INTEGER, fps REAL,
  detected_lang TEXT,
  rights_basis TEXT CHECK (rights_basis IN ('own','licensed','cc','public_domain','commentary_quote')),
  rights_attested_at TEXT,
  state TEXT NOT NULL DEFAULT 'queued',
  error TEXT,
  UNIQUE (project_id, ord)
);
CREATE TABLE recap_jobs (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES recap_projects(id) ON DELETE CASCADE,
  step TEXT NOT NULL,         -- download|transcript|shots|keyframes|vision|band|digest|plot|plan|copy|match|repair|tts|fit|render_seg|concat|qa|metadata|upload
  item_key TEXT NOT NULL,     -- source_id | segment_id | 'project'
  adapter_id TEXT NOT NULL DEFAULT '',
  status TEXT NOT NULL CHECK (status IN ('queued','running','succeeded','failed','cancelled','stale')),
  attempts INTEGER NOT NULL DEFAULT 0,
  input_hash TEXT NOT NULL DEFAULT '',
  output_ref TEXT, error TEXT, progress REAL,
  started_at TEXT, finished_at TEXT,
  created_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX idx_recap_jobs_lookup ON recap_jobs (project_id, step, item_key, status);
CREATE TABLE recap_shots (
  id TEXT PRIMARY KEY,                 -- "<source_id>#K0153"
  source_id TEXT NOT NULL REFERENCES recap_sources(id) ON DELETE CASCADE,
  start_ms INTEGER NOT NULL, end_ms INTEGER NOT NULL,
  keyframe_path TEXT, caption_vi TEXT,
  face_area REAL, motion REAL, sharpness REAL, text_ratio REAL, is_dark INTEGER NOT NULL DEFAULT 0,
  speech_ratio REAL                     -- tỉ lệ có thoại (từ VAD/transcript)
);
CREATE INDEX idx_recap_shots_src ON recap_shots (source_id, start_ms);
CREATE TABLE recap_characters (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES recap_projects(id) ON DELETE CASCADE,
  canonical_vi TEXT NOT NULL, source_name TEXT, aliases_json TEXT NOT NULL DEFAULT '[]',
  role TEXT, xung_ho_json TEXT NOT NULL DEFAULT '{}', edited INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE recap_segments (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES recap_projects(id) ON DELETE CASCADE,
  idx INTEGER NOT NULL,
  chapter_label TEXT,
  story_role TEXT, intent TEXT, ost INTEGER NOT NULL DEFAULT 0,
  source_id TEXT REFERENCES recap_sources(id),
  window_start_ms INTEGER, window_end_ms INTEGER,
  budget_syllables INTEGER,
  text TEXT NOT NULL DEFAULT '', ost_subtitle_vi TEXT,
  edited INTEGER NOT NULL DEFAULT 0,
  audio_file TEXT, duration_ms INTEGER, audio_config_json TEXT,
  fit_status TEXT, fit_report_json TEXT
);
CREATE TABLE recap_segment_clips (
  id TEXT PRIMARY KEY,
  segment_id TEXT NOT NULL REFERENCES recap_segments(id) ON DELETE CASCADE,
  ord INTEGER NOT NULL,
  shot_id TEXT REFERENCES recap_shots(id),
  start_ms INTEGER NOT NULL, end_ms INTEGER NOT NULL,
  speed REAL NOT NULL DEFAULT 1.0, freeze_ms INTEGER NOT NULL DEFAULT 0,
  locked INTEGER NOT NULL DEFAULT 0      -- người dùng đã chọn tay
);
CREATE TABLE recap_uploads (  -- sao cấu trúc compilation_uploads (0015)
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES recap_projects(id) ON DELETE CASCADE,
  session_uri TEXT, bytes_sent INTEGER NOT NULL DEFAULT 0, video_id TEXT,
  status TEXT NOT NULL DEFAULT 'pending', file_fingerprint TEXT NOT NULL DEFAULT '',
  request_hash TEXT NOT NULL DEFAULT '', total_bytes INTEGER NOT NULL DEFAULT 0,
  channel_id TEXT NOT NULL DEFAULT '', title TEXT NOT NULL DEFAULT '', privacy TEXT NOT NULL DEFAULT '',
  thumbnail_set INTEGER NOT NULL DEFAULT 0, updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);
ALTER TABLE api_calls ADD COLUMN recap_job_id TEXT REFERENCES recap_jobs(id) ON DELETE SET NULL;
```

```mermaid
erDiagram
  RECAP_PROJECTS ||--o{ RECAP_SOURCES : "gồm"
  RECAP_PROJECTS ||--o{ RECAP_JOBS : "chạy"
  RECAP_PROJECTS ||--o{ RECAP_CHARACTERS : "glossary"
  RECAP_PROJECTS ||--o{ RECAP_SEGMENTS : "kịch bản"
  RECAP_PROJECTS ||--o{ RECAP_UPLOADS : "đăng"
  RECAP_SOURCES ||--o{ RECAP_SHOTS : "tách cảnh"
  RECAP_SEGMENTS ||--o{ RECAP_SEGMENT_CLIPS : "cảnh minh họa"
  RECAP_SHOTS ||--o{ RECAP_SEGMENT_CLIPS : "được dùng"
  RECAP_JOBS ||--o{ API_CALLS : "chi phí"
  SERIES ||--o{ RECAP_PROJECTS : "tùy chọn"
```

### Máy trạng thái và cơ chế chạy tiếp

Có hai tầng trạng thái. Mỗi nguồn đi qua chuỗi tải → transcript → shots → keyframes/vision → dải phụ đề → digest, và các nguồn chạy song song có giới hạn: tải 2 luồng, GPU 1, API theo `api_concurrency`. Dự án chỉ sang phân tích liên-video khi **mọi nguồn đã `ready`**, giống cách `compilation.rs` chờ đủ chương rồi mới merge. Mỗi lần chạy, một khâu tính `input_hash = hash(adapter_id, adapter.version, options, hash các artifact đầu vào)`. Nếu `recap_jobs` đã có bản `succeeded` cùng hash thì bỏ qua, đúng theo `JobEngine::latest_succeeded_output`. Khi người dùng sửa một segment, chỉ segment đó và các khâu sau nó (`tts → fit → render_seg → concat → qa`) bị đánh dấu `stale`, như `mark_downstream_stale` đang làm. Khi app khởi động lại, `recover_interrupted` đưa các job `running` về `queued`.

```mermaid
stateDiagram-v2
  [*] --> Draft
  Draft --> Ingesting: "recap_start (đã xác nhận quyền)"
  state Ingesting {
    [*] --> Downloading
    Downloading --> Transcribing
    Transcribing --> ShotDetecting
    ShotDetecting --> Understanding
    Understanding --> SourceReady
  }
  Ingesting --> Analyzing: "mọi nguồn SourceReady"
  Analyzing --> Planning: "plot + glossary"
  Planning --> ScriptReview: "stop_for_review"
  Planning --> Voicing: "auto"
  ScriptReview --> Voicing: "duyệt"
  Voicing --> Fitting
  Fitting --> CutReview: "có cảnh báo khớp cảnh"
  Fitting --> Rendering: "không cảnh báo"
  CutReview --> Rendering
  Rendering --> QA
  QA --> Done: "đạt"
  QA --> CutReview: "trượt ngưỡng"
  Done --> Publishing
  Publishing --> Done
  Ingesting --> Paused: "vượt ngân sách"
  Planning --> Paused: "vượt ngân sách"
  Paused --> Ingesting: "chạy tiếp"
  Ingesting --> Failed
  Rendering --> Failed
  Failed --> Ingesting: "Chạy phần thiếu"
```

## Chuỗi prompt sáu bước và thuật toán khớp cảnh theo đồng hồ TTS

Chuỗi prompt chuyển thể từ NarratoAI, với ba thay đổi có chủ đích. Một là **tham chiếu bằng ID** thay cho timestamp. Hai là **map-reduce phân cấp** cho 10 nguồn, theo BooookScore. Ba là **glossary nhân vật và xưng hô chạy xuyên suốt**, theo NHQ và `character_guard.rs`. Mọi bước đều gọi qua `generate_validated_json_with_check`. Hàm `check` gói các validator có sẵn: `character_guard::validate_script_characters` (tên phải có trong glossary, không lộ ID thô), `ai/vietnamese::validate_vietnamese_text` (chặn tiếng Việt mất dấu/lỗi telex), và validator riêng của recap. Văn phong lấy từ `language::system_prompt(base, style, WritingTask)` để khớp phong cách nói (vùng miền, mức tục) mà người dùng đã cấu hình cho kênh.

| Bước | Prompt (`resources/prompts/`) | Input | Output (JSON) | Luật chính | Model |
|---|---|---|---|---|---|
| R0 Digest từng nguồn (map) | `recap_source_digest.v1.md` | Transcript nén `[S0123 12:31.2–12:35.0] (spk) text` + danh sách shot + caption quãng ít thoại + glossary hiện có | `scenes[] {id, seg_from, seg_to, shot_from, shot_to, location, characters[], summary_vi, importance 1–5, flags{recap,intro,outro,ad,preview}}`, `characters[] {canonical_vi, source_name, aliases, role, xung_ho}`, `open_threads[]` | Chỉ dùng ID có thật. Bỏ cảnh "previously on"/OP/quảng cáo. Không bịa tình tiết | Flash |
| R1 Phân tích cốt truyện (reduce phân cấp) | `recap_plot_analysis.v1.md` | Digest (cảnh importance ≥2) + glossary. Với 10 nguồn: nhóm 3–4 digest → arc → tổng | `logline`, `main_conflict`, `arcs[]`, `beats[] {beat_id, scene_refs[], role: hook/setup/escalation/twist/climax/resolution, importance, keep}`, `dropped_subplots[]`, `chapters[]` | Bám một xung đột chính, cắt tuyến phụ. Mỗi beat ghi rõ nguồn | Flash |
| R2 Lập segment | `recap_segment_planning.v1.md` | Beats + `target_seconds` + ngân sách âm tiết từng beat (code tính) + `ost_ratio` + mode | `segments[] {_id, source_id, scene_ref, shot_window[from,to], ost 0/1, story_role, intent, transition, budget_syllables}` | Luật NarratoAI: OST 3–10 s, không ≥3 OST liên tiếp, đổi nguồn phải có đoạn kể làm cầu nối, segment đầu là hook, không chồng lấn | Flash |
| R3 Viết lời kể | `recap_narration_copy.v1.md` | Segments + glossary + `LanguageStyle` + persona | `segments[] {_id, clauses[] {text, visual_hint}, ost_subtitle_vi?}` | Lệch ngân sách tối đa ±10%. Hook trong 3 s, không chào hỏi. Mini-cliffhanger mỗi 60–90 s. Đoạn bình luận/nhận định bắt buộc. Một ý hình mỗi mệnh đề. Xưng hô theo glossary | Flash, hoặc tier cao nếu muốn văn hay |
| R4 Khớp mệnh đề với cảnh | `recap_script_matching.v1.md` | Mỗi mệnh đề + danh sách ứng viên shot (code lọc sẵn trong cửa sổ ± biên, có caption) | `clauses[] {clause_id, shot_ids[], visual_query_en}` | Chọn trong ứng viên. Tránh mặt đang nói dưới lời kể. Ưu tiên cảnh phản ứng/hành động | Flash |
| R5 Sửa theo báo cáo | `recap_script_repair.v1.md` | Báo cáo validator: chồng lấn, vi phạm OST, tên lạ, lệch độ dài, mệnh đề không có cảnh | Chỉ các segment bị nêu | Không viết lại phần đạt. Tối đa 2 vòng | Flash |
| R6 Metadata | `recap_metadata.v1.md` (mở rộng `metadata.v1`) | Plot + chapters + nguồn | 3–5 tiêu đề, mô tả có credit nguồn, chương, chữ thumbnail ≤4 từ | Không clickbait sai sự thật | Flash |

Ngân sách độ dài tính bằng code chứ không giao cho LLM: `total_syllables = narration_word_budget(pool, tts_cfg, target_minutes × (1 − ost_ratio))`, sau đó chia theo `importance` bằng `ai/batch::proportional_words`. Sau khi TTS xong, nếu tổng thời lượng lệch quá ±5% mục tiêu, app gọi lại R3 **chỉ cho các segment lệch nhiều nhất** với chỉ thị nén hoặc nở. Nén làm tối đa 2–3 bước theo tinh thần Chain of Density, vì bước 4–5 làm câu khó đọc ([arXiv 2309.04269](https://arxiv.org/abs/2309.04269)). Hook và cấu trúc lấy từ hướng dẫn nghề: khoảng 0–5 s *in medias res*, không "Xin chào các bạn, hôm nay mình sẽ review…" ([recapo VN guide](https://vertexaisearch.cloud.google.com/grounding-api-redirect/AUZIYQF18mCOPuY9pqTGQrlCcGyvnkZgGOWPdVFWYl4IG6tTBgnMChD4J-IxhvlG0cMMsiPl7ci4d8RYGDFm4rzr-KKXbPWhSWWjwXftEIih-4XZT7U17-IkS0W-DLUmeMh6rk5ejzIsnTKb4ifVpIFy5vTc)), 4–6 chương có tên cho mỗi 10 phút, và đổi nhịp mỗi 60–90 s ([sumera.io](https://vertexaisearch.cloud.google.com/grounding-api-redirect/AUZIYQHh7oJzrTeQjWiGM90d1hDio3OfU7es1Yv33TGlSVYzR9wIsUOeUVCj3k6rmGMi-_mphD4qaipqH3s6-kiZ6GXLgFaUknV4Oy5hZJzTaMk4mESv85LcUs3OnfBcHtNHBffyLJ7UBoxPIARubXldjk2tcvtlchY5q2UNgBvw0khP)). Khi nén nhiều tập, cộng đồng 解说 Trung Quốc khuyên **bỏ tuyến phụ, bám xung đột chính, dừng ở cao trào** ([baidu.com](https://vertexaisearch.cloud.google.com/grounding-api-redirect/AUZIYQH2gMlLnXq02aTFafimjlrwAaGsT1xR4W0rJntNAgUm2T2hX4-scHhbvmadsBf9dxnHpIqCtncmmDe9zuONjic9s3xjHwqXgmyezAP9g8Urr-fJPAKa5-zHc24S4JGhCtNEGGqfDkGSpuvPTmIfatEvR1yLDAF_6_sC7e00YxE=)).

### Khớp cảnh: lọc ứng viên, chấm điểm, gán bằng quy hoạch động

Thuật toán trong `recap/matcher.rs` có bốn tầng. Tầng đầu là **ứng viên**. Với mỗi mệnh đề, các shot giao với `shot_window` của segment nhận điểm tham chiếu 1.0. Thêm top-k theo cosine giữa embedding `visual_query_en` và ảnh keyframe (SigLIP2, nếu bật). Thêm top-k theo độ tương đồng BM25 giữa mệnh đề và `caption_vi` hoặc thoại trong shot. Tầng hai là **chấm điểm**, theo đề xuất trong ghi chú nghiên cứu:

`score = w1·ref_overlap + w2·sim_vis + w3·sim_text + w4·face_score + w5·motion_score − w6·text_ratio − w7·reuse_penalty − w8·|lệch_trình_tự| − w9·talking_face_under_narration`

Tầng ba là **gán**: duyệt mệnh đề theo thứ tự, mỗi mệnh đề cần phủ đúng `D = thời lượng TTS mệnh đề + 0.2–0.4 s` bằng 1–N shot. Dùng DP/beam (beam 8) trên shot đã sắp theo thời gian, với các ràng buộc cứng: không dùng lại shot (hoặc cách nhau tối thiểu N phút); mỗi đoạn dài 1.2–6 s; không cắt ngang khi shot đang có thoại khớp môi nếu giữ tiếng gốc; trình tự thời gian trong cùng nguồn chỉ được đảo khi segment đánh dấu `transition = flashback`. Tầng bốn là **lấp thời lượng** (`recap/fit.rs`), theo quy tắc dưới đây. TTS luôn là đồng hồ chủ. Không kéo giãn giọng quá ±10%. Nếu cần, tổng hợp lại bằng tham số `speed` của engine (trường `TtsConfig.speed` có sẵn) thay vì dùng `atempo`.

| Tình huống (S = tổng độ dài shot đã chọn, D = độ dài cần phủ) | Xử lý | Nguồn luật |
|---|---|---|
| S ≥ D | Cắt shot cuối, ưu tiên cắt ở biên shot | video-recap-skills, NarratoAI |
| D/S ≤ 1.25 (mặc định, cấu hình tới 1.33 = 0.75×) | Làm chậm hình `setpts=PTS*k`, chỉ trên shot không thoại | [long-form.md](https://github.com/zenstory-ai/video-recap-skills/blob/main/skills/video-recap/references/long-form.md) |
| Còn hụt < 0.7 s | Đứng hình `tpad=stop_mode=clone` + `zoompan` nhẹ để che | visual pipeline notes |
| Còn hụt nhiều hơn | Thêm shot ứng viên kế tiếp. Nếu hết ứng viên, đánh dấu `fit_status = needs_review` | `plan.py` "báo, không tự viết lại" |
| Mệnh đề dài > 45 s hình liên tục ngoài cửa sổ | HINT cho người dùng | `plan.py` |
| Đoạn OST | Giữ 1.0×, bỏ khoảng lặng > 1.2 s, phụ đề Việt từ `ost_subtitle_vi` | long-form.md |

```text
for seg in segments:                       # theo thứ tự kịch bản
  for clause in seg.clauses:
    D = tts_ms(clause) + pad
    cands = candidates(clause, seg.window) # ref ∪ topk_vis ∪ topk_text, lọc used/dark/text_ratio
    best = beam_search(cands, D, beam=8,
             cost = -score + λ·overfill(D) + μ·speed_penalty)
    plan = fit(best, D)                    # trim | slow ≤1.25 | freeze <0.7s | need_more
    if plan.status == NEED_MORE: mark_review(clause, reason)
    commit(plan); used.update(plan.shots)
```

Các ngưỡng mặc định dựa trên các nguồn sau. Ducking: `sidechaincompress` với threshold 0.05–0.1, ratio 6–8, attack 20–50 ms, release 300–600 ms ([FFmpeg docs](https://ffmpeg.org/ffmpeg-filters.html#sidechaincompress)). BGM thấp hơn giọng 18–22 dB. Tiếng gốc dưới lời kể ở −12 đến −15 dB. Nếu BGM gốc to thì tách bằng demucs `--two-stems vocals` ([long-form.md](https://github.com/zenstory-ai/video-recap-skills/blob/main/skills/video-recap/references/long-form.md)).

### Render từng segment và kiểm định tự động

`recap/render.rs` chạy một lệnh FFmpeg cho mỗi segment. Input cắt bằng `-ss/-t` (input seeking), không dùng CUDA decode trong filter chain, như NarratoAI khuyến cáo. Chuỗi filter: `trim/setpts → scale=1920:1080:force_original_aspect_ratio=increase,crop → fps=30,format=yuv420p` → che dải phụ đề → `ass=seg.ass` → overlay logo đã prebake. Audio gồm narration, tiếng gốc đã duck và BGM. Encode dùng lại `video_codec_args`, hiện là `h264_nvenc -preset p4 -rc vbr -cq 18` với spatial/temporal AQ. Tất cả segment được khóa cùng fps, timebase, SAR và thông số audio để `video_merge::merge_videos` concat được bằng `-c copy`. BGM liền mạch được trộn trong một lượt audio cuối, giữ nguyên video bằng `-c:v copy`. Chương YouTube sinh bằng `video_merge::time_markers`. Với 9:16, chế độ mặc định là nền mờ letterbox như `shorts.rs` đang dựng. Crop theo mặt (MediaPipe/YuNet trên CPU) là tùy chọn. QA trong `recap/qa.rs` kiểm tra: lệch thời lượng so với mục tiêu (đạt khi ≤ ±5%), khung đen (`blackdetect`), tỉ lệ đứng hình, shot dùng lại, số OST liên tiếp, loudness, tràn phụ đề. Thêm kiểm tra khớp hình bằng cách lấy mẫu 40 mệnh đề × 3 khung rồi hỏi VLM "khung có khớp câu không". Ngưỡng đạt là ≥36/40, theo đúng chuẩn của video-recap-skills.

### Hai chế độ nhiều video phục vụ hai nhu cầu khác nhau

| | Liền mạch (`continuous`) | Tuyển tập (`anthology`) |
|---|---|---|
| Khi nào | 10 tập của cùng một truyện | Nhiều video không liên quan |
| Glossary | Cộng dồn qua các tập. Truyền vào prompt R0 của mọi tập để tên thống nhất | Riêng từng video |
| Khử trùng lặp | OP/ED bằng fingerprint (Chromaprint chỉ hiệu quả với intro lặp lại). "Previously on" bằng cụm kích hoạt "上集回顾"/"지난 이야기"/"Previously on", vị trí trước intro, và embedding beat cuối tập N với đầu tập N+1 (cos > ~0.85, LLM xác nhận) ([intro-skipper](https://github.com/intro-skipper/intro-skipper)) | Chỉ bỏ intro/outro/quảng cáo |
| Phân bổ thời lượng | Theo importance của beat toàn cục. Tập ít sự kiện có thể chỉ được vài chục giây | Chia đều hoặc theo độ dài nguồn, 1–2 phút mỗi video |
| Cấu trúc | Hook toàn truyện, rồi các arc, mỗi arc một chương. Đổi nguồn bắt buộc có câu kể làm cầu nối | Mỗi video có hook và kết riêng. Chương = video |
| Preset | "Chuẩn 8–12 phút" hoặc "Cày một mạch 20–60 phút" | "Tuyển tập N × 90 s" |

Thời lượng recap phổ biến là **8–15 phút** để qua ngưỡng mid-roll 8 phút ([recapo.ai](https://vertexaisearch.cloud.google.com/grounding-api-redirect/AUZIYQGd87UjAdmEtXYoH0ynyfyRO3K_IoTf4CZQlpJX9j1dvViM28rzCOs-zzawj2ASNbv1gq06_66c2DkP1-sE72YwIzWdNEnU7qc8lFkrNEdAaj3PU5SyTc40N847ybRc_0B0E75GNmf50Pwg3D2J0608PvomBA==)). Kênh Việt có thêm dạng "bản full" 1 giờ trở lên để nghe nền. Nhịp 解说 tiếng Trung là 250–300 chữ/phút ([woshipm.com](https://vertexaisearch.cloud.google.com/grounding-api-redirect/AUZIYQGCROUsc4uetUrGqrtZAmFlST2u1A3W7LAB5GMENoM4md6IuQLsCHERwWPZQAbGfmAGJkVeCBrkX7nkjAUnGKRZt10CoMQDnDOIfBvQTy6I5nynczzjxrM6ZtRGCq6zxA==)), khá sát mức 260 âm tiết/phút mặc định của app. Đây là thêm một lý do để giữ hàm hiệu chuẩn sẵn có.

## Giao diện, chi phí thực tế và các rào chắn không được bỏ

Tab mới nằm trong nhóm **"Quản lý"** của `src/App.tsx`, cạnh "Thư viện", với cấu hình `{ id: "recap", label: "Tóm tắt video", icon: Clapperboard, help: "Dán link hoặc chọn file video dài, AI kể lại thành một video tóm tắt tiếng Việt." }`. Lý do: tính năng này không gắn với bộ truyện/chương, nên không thuộc nhóm "Làm từng bước". `useAppStore.ts` thêm `"recap"` vào `WorkspaceTab` và thêm `activeRecapProjectId`. `RecapView.tsx` là trình hướng dẫn nhiều bước, có thanh trạng thái dự án, và vẫn quay lại được từng bước như thanh "previous/next" của STEPS hiện tại.

| Màn hình (`src/components/recap/`) | Nội dung | Trạng thái cần thiết kế |
|---|---|---|
| `RecapProjectList.tsx` | Danh sách dự án: tên, mode, số nguồn, trạng thái, video, nút tạo mới | Trống, đang chạy, lỗi, xong |
| `RecapSourcesPanel.tsx` | Ô dán nhiều link hoặc chọn file. Kéo thả thứ tự. Mỗi nguồn có tiêu đề, kênh, thời lượng, ngôn ngữ, license hint và **ô xác nhận quyền** (`own/licensed/cc/public_domain/commentary_quote`). Tiến độ từng khâu và từng nguồn | Chờ xác nhận quyền, đang tải (%), lỗi tải (có gợi ý cập nhật yt-dlp), ready |
| `RecapSettingsPanel.tsx` | Mode, thời lượng mục tiêu (preset + hiển thị số âm tiết), ngôn ngữ nguồn, giọng (dùng lại `TtsSettingsFields`), phong cách (`LanguageStyleFields`), tỉ lệ OST, persona người kể, chế độ phụ đề cứng, BGM, logo, 16:9/9:16, chọn adapter từng khâu kèm ước tính chi phí/thời gian | Cảnh báo khi adapter chưa cài (`health`) |
| `RecapAnalysisPanel.tsx` | Logline, các arc, beat (bật/tắt giữ), glossary nhân vật và xưng hô (mẫu `CharactersEditor`) | Cần duyệt (khi `stop_for_review`) |
| `RecapScriptEditor.tsx` | Mỗi segment: vai trò, lời kể (đếm âm tiết theo ngân sách), dải thumbnail cảnh đã gán, nút đổi cảnh (mở danh sách ứng viên đã chấm điểm), xem trước đúng khoảng giờ gốc, tạo lại segment, khóa cảnh | Cảnh báo `needs_review`, tên lạ, lệch ngân sách |
| `RecapRenderPanel.tsx` | Xem trước 540p, render 1080p, báo cáo QA (lệch thời lượng, khớp hình 36/40, tỉ lệ footage gốc, đoạn OST dài nhất) | Đang render (%), QA trượt (dẫn về đoạn lỗi) |
| `RecapPublishPanel.tsx` | Dùng lại logic `PublishView`: tiêu đề, mô tả **tự chèn credit nguồn**, chương, thumbnail (`ThumbnailPanel`), checklist AI disclosure, Short (`ShortsView`) | Thiếu credit thì chặn đăng |
| `RecapToolsPanel.tsx` (trong Cài đặt) | "Công cụ ngoài": yt-dlp, Deno, VSR, faster-whisper-xxl. Đường dẫn, phiên bản, nút cập nhật, license | Chưa cài, lỗi phiên bản |

### Chi phí và thời gian: tiền rẻ, thời gian máy mới là nút thắt

Bảng chi phí dùng đơn giá trong ghi chú nghiên cứu: Gemini 3 Flash \$0.50/M input, \$3/M output; audio 32 token/s; video low-res ~100 token/s; Gemini 3.8 Flash TTS \$0.00225 cho 10 s ([Gemini pricing](https://ai.google.dev/gemini-api/docs/pricing)). Giả định đầu ra là recap 10 phút cho 1 nguồn, 25–30 phút cho 10 nguồn liền mạch. Chưa tính token "thinking" của Gemini 3 Flash; phần này có thể làm chi phí output tăng 1.5–3×.

| Hạng mục | 1 × 60 phút → 10 phút | 10 × 60 phút → ~30 phút |
|---|---|---|
| ASR local (faster-whisper) | \$0 | \$0 |
| Hoặc ASR cloud (Scribe/AssemblyAI) | +\$0.15–0.22 | +\$1.5–2.2 |
| Digest R0 (≈30k in + 5k out mỗi giờ) | ≈ \$0.03 | ≈ \$0.3 |
| R1–R6 (plot, plan, copy, match, repair, metadata) | ≈ \$0.03–0.05 | ≈ \$0.15–0.3 |
| Vision có chọn lọc (≈15 phút ít thoại/giờ, low-res) | ≈ \$0.05 | ≈ \$0.5 |
| TTS VieNeu / Gemini 3.8 Flash TTS (2026) | \$0 / ≈ \$0.135 | \$0 / ≈ \$0.4 |
| **Tổng (mặc định ASR local)** | **≈ \$0.1–0.3** | **≈ \$1.0–1.6** |
| Tham chiếu: LLM tier cao cho toàn chuỗi | ≈ \$0.3–0.5 | ≈ \$3 |
| Tham chiếu: OpusClip API (chỉ cắt clip, không lời kể) | 60 credit | 600 credit (vượt gói Pro 300) |

Ngân sách mặc định trong `BudgetConfig` là \$5/ngày và \$1.5/chương. Như vậy dự án 10 nguồn chạy được trong một ngày, nhưng cần trường `recap_project_limit_usd` riêng (mặc định \$3) vì giới hạn chương không áp được cho recap. Bảng thời gian máy dưới đây là **ước lượng phải đo ở Giai đoạn 0**. Ghi chú nghiên cứu không có số đo nào trên GPU 4 GB (GTX 1650/RTX 3050).

| Khâu | 1 × 60 phút | 10 × 60 phút (có pipelining) | Cơ sở |
|---|---|---|---|
| Tải 720p + phụ đề | 2–5 phút | 15–40 phút, 2 luồng song song | phụ thuộc mạng (ước lượng) |
| ASR (GPU, tuần tự) | 3–10 phút với turbo; 0 nếu có phụ đề | 30–100 phút | RTF 0.05–0.15 trên GPU tầm trung; 4 GB chậm hơn |
| Tách cảnh + keyframe (CPU, song song với ASR) | 4–10 phút | phần lớn chồng lên ASR | ước lượng 3–8 phút/giờ |
| Digest + vision (API) | 1–3 phút | 5–15 phút (concurrency 3) | — |
| R1–R5 | 2–5 phút | 5–10 phút | — |
| TTS 10 / 30 phút giọng | VieNeu CPU 3.5–6 phút | 10–18 phút | RTF 0.35–0.6 |
| Fit + render NVENC + concat | 4–8 phút | 12–25 phút | ước lượng |
| **Tổng thời gian máy** | **≈ 20–45 phút** | **≈ 1.5–3.5 giờ** | chưa tính thời gian người duyệt |

Nguồn 720p chiếm khoảng vài trăm MB đến ~1 GB mỗi giờ (ước lượng). 10 nguồn cần ~5–10 GB trống, nên app phải kiểm tra dung lượng trước khi tải và có nút "Dọn nguồn" sau khi xuất xong.

### Rào chắn pháp lý: thiết kế để biến đổi, không để lẩn tránh

YouTube có ba cửa kiểm tra độc lập: chính sách kiếm tiền (reused content, cùng "inauthentic content" đổi tên từ 15/7/2025), bản quyền (Content ID và gậy DMCA), và gắn nhãn nội dung tổng hợp ([YPP policies](https://support.google.com/youtube/answer/1311392); [disclosure](https://support.google.com/youtube/answer/14328491); [Content ID](https://support.google.com/youtube/answer/2797370)). Chính sách reused content nêu đích danh *"compilations or clips edited together with little or no narrative (examples include movies…)"*. Content ID lấy dấu vân tay **riêng cho audio và hình**, và **không có ngưỡng số giây "an toàn" chính thức** ([recapo.ai](https://vertexaisearch.cloud.google.com/grounding-api-redirect/AUZIYQFAuUHHYxrp36osD5qvcvHexkp673MB6w1TJVXCpqRIHdiMbOmCpBLqKgeUmyMnfZzQab3iW-LYqSkNxkgZpvIMv-KFlFdlN4a3XQDqzYUNF5GKY4el_Gti9t-K5uJBAGcfOTYrc9dRihGHlAOL)). Tiền lệ mạnh nhất là vụ "fast movie" ở Nhật: ngày 17/11/2022, Tòa Tokyo buộc hai uploader bồi thường **¥500 triệu** cho 13 hãng phim vì các bản tóm tắt có lời kể dài 10–20 phút ([abs-cbn.com](https://vertexaisearch.cloud.google.com/grounding-api-redirect/AUZIYQHrrumqmTN0IbbaPA4fSMwLSAWn6G0CngNmgMrYIhhZtUg_5WnzsXHdiXs69jR1WpALlNmNjwy20lzMAYf48EtK3eKMz74QxZOEOY00ndEeCzagy43t4JhecrBhyIzw8PapYlHSV8EkO-BaW1v0MXYM4HUf4LsSzXxdj3xZUd9SxFRz9b-mnQ4K9kIqWolBDc6zk-Q-z1FdKNcrzRA=)). Ở Việt Nam, Điều 25(1)(đ) Luật SHTT cho phép "trích dẫn hợp lý… để bình luận, giới thiệu hoặc minh họa". Tuy vậy, giới luật cho rằng recap kể trọn cốt truyện bằng clip liên tục **không** thuộc trường hợp này ([luatvietnam.vn](https://vertexaisearch.cloud.google.com/grounding-api-redirect/AUZIYQEIW1CiY0ny75Wf9BrrhtQvx_TocYGoSmzXyiIxvwFCPZCNrg-R87vG0zSXrUSgYdHtWLEUxuRSsNKB3XuGVNlXPPq-sc0BeQpmv2Z7ovrJGQx1F7GRDNqaKjJFtP8_8hRChv3NYZaS4UWWmy6-Fm3nIQdB4VjiC_GRzLX1Ektxm-5Sewh7Cu0pGYaf4fG-VZAFFiiZYK5H-w==)), và nhà sản xuất Việt đang chủ động đánh gậy ([znews.vn](https://vertexaisearch.cloud.google.com/grounding-api-redirect/AUZIYQHLmjo8IhY3NFlExWbE-m2g8G45yC5J5JsMXsvP34_WUs3tj30sIYLphQAV17MNGcHF56t11p52vEcoLa-QdV4XQWLYBRTMh9XtgsjQbnFYfSvKRfl4ZSHCoj1KxojAHRI-sMBnFfwI4HsKfldtNl4pUqnTbmJeud-2ewHwKviHOWuDUq2xeAoWCmTC71U=)). Tải bằng yt-dlp vi phạm ToS YouTube, trừ khi YouTube cung cấp nút tải ([YouTube ToS](https://www.youtube.com/t/terms)). Luật AI Việt Nam (số 134/2025/QH15, hiệu lực 1/3/2026, cần xác minh) đặt nghĩa vụ gắn nhãn khi giọng AI mô phỏng người thật ([unilaw.vn](https://vertexaisearch.cloud.google.com/grounding-api-redirect/AUZIYQH4tVXcW409qJgqZvLgUYwaSDedMaDNVrRo0J5W4cuZEHte7fLEgmicbswUubUetvzvvHyLFI0G62hQ2zVcTQxpUCXDmqFiOyZ4wKaDeG2ILJbp5xDLW4Pp4jL__kG9GlyeEW4X9KSamCRiCKdISunMx40lIOaNqqk0qLARBLY9xakdR78Jq_1e8VzhUTg4XIXsqGdfGbM8KkxS)).

| App làm | App không làm |
|---|---|
| File local là đường chính. Tải từ link chỉ bật sau khi xác nhận quyền cho từng nguồn | Lật gương, đổi màu, pitch shift, tăng tốc "để né Content ID", cắt vụn có chủ đích để lẩn tránh |
| Lưu nhật ký nguồn (URL, tiêu đề, kênh, license) và tự chèn credit vào mô tả | Xóa logo/watermark của kênh hay nền tảng gốc |
| Bước bình luận/nhận định bắt buộc trong R3. Ô "ý kiến riêng" của người dùng. Ưu tiên nội dung "vì sao" thay vì chỉ "cái gì" | Quảng cáo "an toàn Content ID" hay "reup không bị gậy" |
| Hiển thị chỉ số tỉ lệ footage gốc và đoạn OST dài nhất **như thước đo mức biến đổi**, kèm cảnh báo | Biến đổi ngẫu nhiên nhằm làm video trông khác để qua mặt kiểm duyệt "inauthentic" |
| Bắt buộc bước duyệt hoặc sửa của người dùng trước khi đăng ở chế độ mặc định | Dùng cookie hay tài khoản đăng nhập mặc định. Đóng gói công cụ vượt DRM hoặc vượt chống bot |
| Checklist AI disclosure: toggle "altered content" của YouTube khi clone giọng người thật, nhãn theo luật VN khi áp dụng | Clone giọng người khác khi chưa có đồng ý |
| EULA điều khoản trách nhiệm người dùng. Hướng dẫn rủi ro trong app | Tự động đăng hàng loạt nhiều recap mỗi ngày |

Định vị ít rủi ro nhất là quảng bá tính năng cho việc tóm tắt video **do chính người dùng sở hữu hoặc có giấy phép**: kênh truyện audio của chính họ, livestream VOD, nội dung CC-BY. Recap nội dung bên thứ ba là trách nhiệm của người dùng, và app phải cảnh báo rõ.

## Lộ trình ba giai đoạn với tiêu chí nghiệm thu đo được

Lộ trình mở đầu bằng một tuần đo đạc, vì mọi con số thời gian ở trên đều là ước lượng. Sau đó là ba giai đoạn tăng dần, giai đoạn nào cũng ra được video dùng thật. Dữ liệu kiểm thử nên lấy từ các phim mở có giấy phép CC-BY (như các phim mở của Blender Foundation) cộng với video của chính người dùng, để toàn bộ quá trình phát triển và CI không đụng nội dung có bản quyền.

| Giai đoạn | Phạm vi | Sản phẩm bàn giao | Tiêu chí nghiệm thu |
|---|---|---|---|
| 0. Spike đo đạc (≈1 tuần) | Benchmark trên máy 4 GB: faster-whisper turbo/large-v3 int8, PhoWhisper, SenseVoice; PySceneDetect vs TransNetV2; VieNeu CPU; render NVENC từng segment; chạy thử chuỗi R0–R5 bằng script trên 3 video mẫu | `docs/RECAP_BENCHMARK.md`, prompt v0 | Có số RTF/VRAM thật. Chuỗi prompt cho ra plan hợp lệ trên 3/3 video. Chốt adapter mặc định |
| 1. MVP 1 video (≈3–4 tuần) | 1 link/file → tải (yt-dlp CLI) → subs-first/ASR worker → shots → R0–R5 → TTS → match/fit → render 16:9 → SRT. Migration 0018. Resume. UI Nguồn/Cài đặt/Kịch bản/Render cơ bản | Video 1080p + SRT + chương | Lệch thời lượng ≤ ±5% sau ≤2 vòng sửa. QA khớp hình ≥36/40. 0 timestamp ngoài phạm vi nguồn. 100% tên trong glossary. Kill app giữa chừng rồi mở lại thì chạy tiếp không trả tiền API lần hai. 1×60 phút ≤45 phút máy (sau Giai đoạn 0 chỉnh lại) |
| 2. Nhiều video (≈2–3 tuần) | 10 nguồn, hai mode, glossary cộng dồn, khử OP/recap, phân bổ ngân sách, chương theo arc/video, ngân sách dự án, chạy song song có giới hạn, `recap_uploads` + đăng | Recap 20–30 phút từ 10 tập | Không cảnh "previously on" nào lọt vào (kiểm trên bộ mẫu có gắn nhãn). Câu cầu nối 100% khi đổi nguồn. Xưng hô nhất quán (kiểm tự động theo glossary). Chi phí ≤ \$3/dự án ở cấu hình mặc định |
| 3. Nâng cao (≈3–4 tuần) | Vision có chọn lọc, SigLIP2 re-rank, chế độ che/xóa phụ đề (band OCR + VSR CLI), 9:16 và Short, xuất draft CapCut/MLT, manifest plugin CLI, QA bằng VLM, màn "Công cụ ngoài" | Bộ adapter đầy đủ | Thay adapter qua cấu hình mà không sửa code. Chế độ "clean" chạy được trên GPU 4 GB với clip đã chọn. Short 9:16 xuất trực tiếp |

Kế hoạch kiểm thử bám các tầng của kiến trúc. **Unit test Rust**: `fit.rs` (mọi nhánh trim/slow/freeze/need_more), `matcher.rs` (ràng buộc không dùng lại, trình tự, beam), ánh xạ ID→ms, đếm âm tiết, validator luật OST/cầu nối, tính `input_hash`. **Golden test**: fixture transcript/shots đầu vào và plan JSON đã duyệt, so khớp ổn định giữa các phiên bản prompt. **Integration test**: LLM giả cài trait `LlmProvider` (cùng cách `RecordingProvider` bọc provider) trả JSON ghi sẵn, chạy hết state machine kèm kịch bản kill/resume. **Pytest cho worker**: hợp đồng JSON-lines của `asr_transcribe`/`detect_shots`/`detect_subtitle_band` trên clip 30 s, theo pattern `protocol.py`. **E2E**: 3 video CC-BY (người thật, hoạt hình, ít thoại), xuất video và báo cáo QA. **Hiệu năng**: chạy lại `worker/benchmark.py`, mở rộng thêm ASR/shots. **Đánh giá chất lượng kịch bản**: LLM-judge kiểu BooookScore cho độ mạch lạc, độ phủ beat importance ≥4, và kiểm tra quan hệ nhân vật dựa trên transcript.

| Rủi ro | Mức | Giảm thiểu |
|---|---|---|
| Gậy bản quyền/hủy kiếm tiền của người dùng | Cao | Rào chắn ở trên, ưu tiên nguồn có quyền, bước bình luận, không có tính năng lách |
| yt-dlp hỏng khi YouTube đổi | Cao, định kỳ | Tool ngoài có nút cập nhật. File local luôn dùng được. Báo lỗi rõ thay vì vượt chống bot |
| VRAM 4 GB: ASR + VSR + VLM local tranh nhau | Trung bình | Semaphore GPU dùng chung, load/unload theo khâu, ưu tiên vision cloud |
| DLL CUDA của CTranslate2 trên Windows | Trung bình | Kiểm tra trong `health()`, gói DLL vào venv worker, fallback CPU hoặc cloud |
| Hình không khớp lời (lỗi phổ biến nhất của ngành) | Trung bình | Viết lời từ scene index có ID, ứng viên giới hạn theo cửa sổ, QA 36/40, màn đổi cảnh |
| LLM bịa tình tiết với nguồn ít thoại | Trung bình | Caption thị giác cho quãng ít thoại, luật "không bịa" trong R0, kiểm tra quan hệ nhân vật |
| Giá TTS Gemini tăng gấp đôi từ 2027; Edge TTS không chính thức | Thấp–TB | VieNeu local làm mặc định, adapter thay được |
| Dung lượng đĩa cho 10 nguồn | Thấp | Kiểm tra trước, tải 720p, dọn nguồn sau khi xuất |

Có năm câu hỏi người dùng cần trả lời, vì câu trả lời làm thay đổi adapter mặc định và độ khó của bài toán:

| Câu hỏi cho người dùng | Vì sao quan trọng | Mặc định nếu chưa trả lời |
|---|---|---|
| "Video chuyện" là loại nào: phim/drama người đóng, anime, hay video truyện audio (ảnh tĩnh/slideshow + người đọc)? | Với truyện audio ảnh tĩnh, khớp cảnh gần như vô nghĩa: transcript là tất cả, hình nên lấy từ thư viện ảnh hoặc pipeline truyện tranh sẵn có | Phim/drama người đóng |
| Ngôn ngữ nguồn chủ yếu (Trung, Hàn, Nhật, Anh, Việt)? Có phụ đề cứng không? | Quyết định router ASR (SenseVoice/PhoWhisper/Whisper), có cần OCR phụ đề, và có cần chế độ che dải phụ đề | Trung, có phụ đề cứng tiếng Trung |
| Thời lượng đầu ra mong muốn cho 1 nguồn và cho 10 nguồn? | Quyết định ngân sách âm tiết, preset và chương | 10 phút / 25 phút |
| Nguồn là của bạn/có phép, hay của bên thứ ba? Đăng ở đâu, có bật kiếm tiền không? | Quyết định mức rào chắn mặc định và việc bật tính năng tải từ link | Coi là bên thứ ba: bật đủ rào chắn |
| GPU chính xác và có chấp nhận gửi audio/khung hình lên cloud không? Ngân sách mỗi video? | Chọn ASR local hay cloud, vision cloud hay bỏ, tier LLM | GTX 1650/RTX 3050 4 GB, chấp nhận cloud, ≤ \$1/video |

## Kết luận

Tóm lại, thứ cần xây không phải một "AI tóm tắt video", mà là một **trình biên tập có ràng buộc**. LLM chỉ chọn trong những gì transcript và shot index thực sự có. TTS quyết định nhịp. Code Rust đảm nhận mọi phép đo và luật dựng. Cách tổ chức này biến lỗi lớn nhất của cả ngành (hình không khớp lời, timestamp bịa) thành lỗi validator có thể bắt được. Nó cũng khớp tự nhiên với điểm mạnh sẵn có của Comic Video Studio: resume theo `input_hash`, semaphore GPU cho máy 4 GB, giữ nhân vật và xưng hô qua `story_memory`/`character_guard`, và render NVENC. Với stack đề xuất, giá trị khác biệt nằm ở độ chính xác khớp cảnh và chất lượng lời kể tiếng Việt, không nằm ở chi phí: tiền API gần như không đáng kể, nút thắt là thời gian máy và công duyệt của người dùng.

Điều quan trọng không kém là quyết định sản phẩm. Kỹ thuật cho phép biến 10 giờ phim người khác thành 25 phút kể lại chỉ trong vài giờ máy, nhưng chính khả năng đó lại là dạng bị nhắm tới ở YouTube, ở luật Việt Nam và trong án lệ Nhật. Vì vậy, đo thành công của tab này nên bằng hai thứ: tỉ lệ video đạt QA mà không phải sửa tay, và tỉ lệ video có phần bình luận thật của người dùng. Số video xuất ra mỗi ngày không phải thước đo đúng. Giai đoạn 0 và câu trả lời cho năm câu hỏi ở trên sẽ chốt adapter mặc định. Từ đó trở đi, kiến trúc adapter cho phép thay từng khâu mà không phải viết lại phần còn lại.
