# Open-source projects for long-video → recap/commentary videos (and auto-narrated video generators)

> Observation date: **2026-12-04**. Stars / last push / license / language were taken from the GitHub REST API (`api.github.com/repos/<owner>/<repo>`) on that date unless noted; READMEs were fetched from `raw.githubusercontent.com`; NarratoAI, video-recap-skills and VideoLingo were shallow-cloned and source was inspected directly. The unauthenticated GitHub API rate limit (60/h) ran out before VideoLLaMA3, InternVideo, VideoTree, CuongKenn/Tools-Video, auto-shorts were queried — those have no verified metadata.
> Context for the reader: target app = Windows Tauri 2 + Rust + React + Python 3.11 worker (JSON-lines) + SQLite + FFmpeg, 4 GB VRAM, MIT license, Vietnamese output, input = 1 or ~10 links of 30–60 min story videos → one VN recap video.

### Master catalog (metadata as observed 2026-12-04)

| Repo | Stars | Last push | License | Lang | Category |
|---|---|---|---|---|---|
| [linyqh/NarratoAI](https://github.com/linyqh/NarratoAI) | 12,019 | 2026-10-24 | MIT | Python | Film/drama commentary (closest match) |
| [zenstory-ai/video-recap-skills](https://github.com/zenstory-ai/video-recap-skills) | 672 | 2026-11-27 | MIT | Python | Agent skills for recap / long-form recap |
| [zcbacxc/movie-narrator](https://github.com/zcbacxc/movie-narrator) | 1,158 | 2026-09-16 | AGPL-3.0 | Python | Movie recap pipeline (16 steps) |
| [keithhb33/AI-Movie-Shorts](https://github.com/keithhb33/AI-Movie-Shorts) | 74 | 2025-12-15 | none declared | C | Movie → recap via SRT + OpenAI |
| [HKUDS/VideoAgent](https://github.com/HKUDS/VideoAgent) | 2,209 | 2026-11-27 | MIT | Python | Agentic understanding/editing/remaking (EMNLP 2026) |
| [HKUDS/VideoRAG](https://github.com/HKUDS/VideoRAG) | 3,538 | 2026-03-18 | NOASSERTION | Python | Long-video RAG (KDD 2026), "Vimo" desktop |
| [HKUDS/ViMax](https://github.com/HKUDS/ViMax) | 13,111 | 2026-11-27 | MIT | Python | Agentic video *generation* (not recap) |
| [openfilm/openfilm](https://github.com/openfilm/openfilm) | 10,291 | 2026-12-04 | MIT | TypeScript | AI video agent + editors |
| [harry0703/MoneyPrinterTurbo](https://github.com/harry0703/MoneyPrinterTurbo) | 147,535 | 2026-12-03 | MIT | Python | Topic → narrated short (stock footage) |
| [FujiwaraChoki/MoneyPrinterV2](https://github.com/FujiwaraChoki/MoneyPrinterV2) | 32,664 | 2026-09-15 | AGPL-3.0 | Python | Shorts automation |
| [ddean2009/MoneyPrinterPlus](https://github.com/ddean2009/MoneyPrinterPlus) | 7,416 | 2025-03-07 | GPL-3.0 | Python | Batch shorts/mixing |
| [RayVentura/ShortGPT](https://github.com/RayVentura/ShortGPT) | 8,242 | 2025-02-10 | MIT | Python | Shorts automation (stale) |
| [gyoridavid/short-video-maker](https://github.com/gyoridavid/short-video-maker) | 1,535 | 2026-12-01 | MIT | TypeScript | MCP/REST shorts — **archived** |
| [zhouxiaoka/autoclip](https://github.com/zhouxiaoka/autoclip) | 21,947 | 2026-12-04 | MIT | Python (+Tauri) | OpusClip-style clipper + MCP |
| [Anil-matcha/AI-Youtube-Shorts-Generator](https://github.com/Anil-matcha/AI-Youtube-Shorts-Generator) (redirect from SamurAIGPT/…) | 6,707 | 2026-11-30 | MIT | Python | Long → 9:16 highlight clips |
| [modelscope/FunClip](https://github.com/modelscope/FunClip) | 6,670 | 2026-12-03 | MIT | Python | ASR-driven + LLM clipping (Chinese-first) |
| [ClipsAI/clipsai](https://github.com/ClipsAI/clipsai) | 759 | 2024-01-17 | MIT | Python | Clip library (stale) |
| [linzzzzzz/openclip](https://github.com/linzzzzzz/openclip) | 587 | 2026-08-24 | MIT | Python | Highlight extraction |
| [artbyjazi/autoclip](https://github.com/artbyjazi/autoclip) | 631 | 2026-08-01 | MIT | Python | Local-first clipper (Whisper+Ollama) |
| [xixihhhh/hotclip](https://github.com/xixihhhh/hotclip) | 546 | 2026-11-30 | AGPL-3.0 | TypeScript | Livestream/long-video slicer |
| [NaufalRizqullah/opensource-clipping](https://github.com/NaufalRizqullah/opensource-clipping) | 600 | 2026-12-03 | MIT | Python | Clipper w/ AI voice-over, B-roll |
| [Huanshere/VideoLingo](https://github.com/Huanshere/VideoLingo) | 19,486 | 2026-11-13 | Apache-2.0 | Python | Subtitle/translate/dub |
| [krillinai/OpenCreator](https://github.com/krillinai/OpenCreator) (formerly KrillinAI) | 14,683 | 2026-12-02 | Apache-2.0 | TypeScript | Translate/dub → now creator workspace |
| [jianchang512/pyvideotrans](https://github.com/jianchang512/pyvideotrans) | 19,960 | 2026-12-04 | GPL-3.0 | Python | Translate/dub |
| [R3gm/SoniTranslate](https://github.com/R3gm/SoniTranslate) | 1,436 | 2026-08-29 | Apache-2.0 | Python | Dubbing |
| [Kedreamix/Linly-Dubbing](https://github.com/Kedreamix/Linly-Dubbing) | 3,391 | 2025-03-05 | Apache-2.0 | Jupyter | Dubbing (stale) |
| [WEIFENG2333/VideoCaptioner](https://github.com/WEIFENG2333/VideoCaptioner) | 16,707 | 2026-09-12 | GPL-3.0 | Python | LLM subtitle pipeline |
| [YaoFANGUK/video-subtitle-extractor](https://github.com/YaoFANGUK/video-subtitle-extractor) | 9,783 | 2026-12-04 | Apache-2.0 | Python | Hard-sub OCR → SRT |
| [SYSTRAN/faster-whisper](https://github.com/SYSTRAN/faster-whisper) | 27,228 | 2026-11-25 | MIT | Python | ASR |
| [m-bain/whisperX](https://github.com/m-bain/whisperX) | 26,478 | 2026-11-21 | BSD-2 | Python | ASR + word timestamps + diarization |
| [WyattBlue/auto-editor](https://github.com/WyattBlue/auto-editor) | 6,289 | 2026-12-04 | Unlicense | Nim | Silence/motion-based auto cut |
| [mifi/lossless-cut](https://github.com/mifi/lossless-cut) | 46,696 | 2026-11-25 | GPL-2.0 | TypeScript | Lossless cutting GUI |
| [mifi/editly](https://github.com/mifi/editly) | 5,669 | 2025-05-12 | MIT | TypeScript | Declarative video editing |
| [remotion-dev/remotion](https://github.com/remotion-dev/remotion) | 77,581 | 2026-12-04 | NOASSERTION (custom) | TypeScript | React → video |
| [Zulko/moviepy](https://github.com/Zulko/moviepy) | 15,260 | 2026-08-26 | MIT | Python | Python editing |
| [mltframework/mlt](https://github.com/mltframework/mlt) | 1,890 | 2026-12-02 | LGPL-2.1 | C | Multimedia framework |
| [kkroening/ffmpeg-python](https://github.com/kkroening/ffmpeg-python) | 11,026 | 2024-08-04 | Apache-2.0 | Python | FFmpeg bindings (stale) |
| [Breakthrough/PySceneDetect](https://github.com/Breakthrough/PySceneDetect) | 5,753 | 2026-12-02 | BSD-3 | Python | Scene/shot detection |
| [soCzech/TransNetV2](https://github.com/soCzech/TransNetV2) | 1,085 | 2023-12-04 | MIT | Python | Neural shot boundary detection (stale) |
| [QwenLM/Qwen3-VL](https://github.com/QwenLM/Qwen3-VL) (Qwen2.5-VL URL redirects here) | 20,301 | 2026-01-30 | Apache-2.0 | Jupyter | VLM incl. video |
| [LLaVA-VL/LLaVA-NeXT](https://github.com/LLaVA-VL/LLaVA-NeXT) | 4,737 | 2026-06-15 | Apache-2.0 | Python | LLaVA-Video etc. |
| [DAMO-NLP-SG/Video-LLaMA](https://github.com/DAMO-NLP-SG/Video-LLaMA) | 3,139 | 2024-06-04 | BSD-3 | Python | Research VLM (stale) |
| [wxh1996/VideoAgent](https://github.com/wxh1996/VideoAgent) | 156 | 2025-04-16 | none | Python | Long-video QA agent (research) |
| [mlee47/LLMVS](https://github.com/mlee47/LLMVS) | 24 | 2025-10-07 | none | Python | CVPR 2025 LLM video summarization |
| [notivn/AIEVv2](https://github.com/notivn/AIEVv2) | n/a (rate-limited) | n/a | MIT (LICENSE file) | Node+Python | VN AI editor (Claude+Remotion+VieNeu) |
| [ThanhTrunggDEV/Review-Film-Releases](https://github.com/ThanhTrunggDEV/Review-Film-Releases) | n/a | n/a | closed source (installer only) | — | VN "review phim" desktop app |
| [CuongKenn/Tools-Video](https://github.com/CuongKenn/Tools-Video) | n/a | n/a | MIT badge in README | Python | VN toolbox w/ "Auto Review" |

---

## Q1. End-to-end long-video → recap/commentary projects (closest to the new feature)

### Takeaway
NarratoAI (MIT, 12k★, active) is the most complete and directly relevant open-source reference: it already handles **multi-video input, subtitle-grounded segment planning, OST (original-sound) vs narration segments, narration-language parameter, and FFmpeg rendering**. zenstory-ai/video-recap-skills (MIT) contains the best-documented *craft rules* and a mechanical long-form (20–60 min, multi-episode) recap compiler; movie-narrator is architecturally clean but AGPL (do not copy code into an MIT app).

### Cited Findings
**NarratoAI (linyqh/NarratoAI)**
- Self-description: automated film commentary tool, LLM writes script, auto-edits video, dubbing and subtitles; local open-source version + hosted cloud version (narratoai.cn). — [README](https://github.com/linyqh/NarratoAI)
- Stack/run: Streamlit web UI (`uv run streamlit run webui.py`), Python 3.12+, `uv sync`; Windows integrated package; min 4-core CPU, 8 GB RAM, **GPU not required**. — [README](https://github.com/linyqh/NarratoAI)
- Release history: v0.3.9 (2024-12) Qwen2-VL video understanding + short-drama mixing; v0.6.0 (2025-05) short-drama commentary; v0.7.1 voice cloning; v0.7.5 IndexTTS-1.5; v0.7.7 (2026-03) **removed LiteLLM dependency for security, unified on OpenAI-compatible requests**; v0.7.8 refactored documentary frame-by-frame analysis (frame extraction, caching, vision concurrency); v0.7.9 Fun-ASR one-click subtitle transcription; v0.8.x (2026-06/07) major update, Doubao TTS, Sonilo AI music, IndexTTS-2/OmniVoice. — [README](https://github.com/linyqh/NarratoAI)
- Optional TwelveLabs Pegasus backend for native whole-video understanding (`vision_llm_provider = "twelvelabs"`); JianYing (CapCut CN) draft export done; "protagonist face matching" and "auto-match narration to footage" still unchecked on roadmap. — [README](https://github.com/linyqh/NarratoAI)
- Code layout (inspected in clone): `app/services/prompts/{film_tv_narration, short_drama_narration, short_drama_editing, documentary}/` with prompt stages `plot_analysis → segment_planning → narration_copy → script_generation → script_matching → script_repair`; services `clip_video.py`, `generate_video.py`, `audio_merger.py`, `audio_normalizer.py`, `fun_asr_subtitle.py`, `jianying_draft_builder.py`, `documentary/frame_analysis_service.py`, `llm/openai_compatible_provider.py`, `llm/twelvelabs_provider.py`. — [repo tree](https://github.com/linyqh/NarratoAI/tree/main/app/services)
- **Narration→clip mapping** (from `segment_planning.py` prompt): LLM receives plot analysis + *original subtitles with video number and local timestamps*; outputs JSON `segments[] {_id, video_id, video_name, timestamp "HH:MM:SS,mmm-HH:MM:SS,mmm", OST 0/1, story_role, intent, transition}`. Rules: timestamps must be local to each `video_id` (never cumulative across videos); no overlap within a video; skip intros/outros/ads/previews; OST=1 clips 3–10 s; never ≥3 consecutive OST=1; **an OST=0 bridge segment is required when switching video_id**; first segment must be an OST=0 hook; narration footage length estimated as "characters / 5 = seconds". — [segment_planning.py](https://github.com/linyqh/NarratoAI/blob/main/app/services/prompts/film_tv_narration/segment_planning.py)
- `script_matching.py` takes the user-reviewed narration copy and matches each sentence to subtitle timestamps, with parameters `narration_language` and `original_sound_ratio`. — [script_matching.py](https://github.com/linyqh/NarratoAI/blob/main/app/services/prompts/film_tv_narration/script_matching.py)
- `plot_analysis.py`: "in multi-video scenarios each segment must state which video file it comes from". — [plot_analysis.py](https://github.com/linyqh/NarratoAI/blob/main/app/services/prompts/film_tv_narration/plot_analysis.py)
- `clip_video.py` cuts with FFmpeg fast-seek (`-ss start -i input -t duration`), resolves clip→source by `video_id`/`video_name`, detects HW acceleration with encoder fallback. — [clip_video.py](https://github.com/linyqh/NarratoAI/blob/main/app/services/clip_video.py)
- NarratoAI states it was refactored from MoneyPrinter / MoneyPrinterTurbo. — [README](https://github.com/linyqh/NarratoAI)

**zenstory-ai/video-recap-skills**
- Agent skill pack (Claude Code, Antigravity, Codex CLI, OpenCode, OpenClaw): multimodal agent looks at timestamped frame contact sheets + transcript, writes edit plan; local scripts cut, measure TTS, mix, QA, export JianYing/CapCut drafts. Core path needs **only Python 3.10+ stdlib + ffmpeg/ffprobe, no pip deps, no mandatory API key**. — [README](https://github.com/zenstory-ai/video-recap-skills)
- Six atomic CLIs (`probe.py, frames.py, transcribe.py, tts.py, render.py, check.py`) + `packaging.py` (Remotion/PNG overlays), `export_jianying.py`, `dashboard.py`, `library.py`, `plan.py`; everything revolves around one `timeline.json` (v3 contract); renders at −14 LUFS. — [README](https://github.com/zenstory-ai/video-recap-skills)
- Craft rules: hook conflict in first 3 s; narration in 10–25 s paragraphs, keep original-sound blocks 5–15 s (2–4 switches per minute for short pieces); under narration prefer reaction/action/empty shots, avoid on-screen speaking faces; mute source under narration; **measure real TTS duration first and shorten text or extend footage rather than speed-changing audio**; cut points at sentence-end pauses. — [README](https://github.com/zenstory-ai/video-recap-skills)
- Long-form doc: targets **multi-episode 20–60 min "watch in one go" recaps**; per narration item: `source`, `text`, `window` (time range in source where the event happens), `shots` (one source interval per comma-clause). `plan.py build` measures each clause's TTS duration and lays out shots/subtitles; ERROR if shot < 0.75× clause duration (allows slowing footage to 0.75×); original-sound blocks have >1.2 s pauses trimmed; HINTs for reordering, duplicates, shots >45 s outside window. QA: sample 40 clauses × 3 frames, pass if ≥36 visually match. Suggests demucs `--two-stems vocals` to remove source BGM; BGM ~18 dB below voice. — [long-form.md](https://github.com/zenstory-ai/video-recap-skills/blob/main/skills/video-recap/references/long-form.md)
- `plan.py` is "mechanical only: the agent writes every narration sentence, picks one source shot per clause … this tool measures, quantises and lays them out, and reports (never rewrites) what does not fit". — [plan.py](https://github.com/zenstory-ai/video-recap-skills/blob/main/skills/video-recap/scripts/plan.py)
- Also ships an "AI video analysis without invented plot" guide and a recap script-writing guide. — [README docs table](https://github.com/zenstory-ai/video-recap-skills)

**zcbacxc/movie-narrator** (AGPL-3.0)
- 16-step pipeline: `resolve_video → prepare_assets → research_plot → generate_script → export_script_md → generate_voice → align_audio → detect_scenes → match_clips → mix_bgm → translate_subtitles → generate_subtitle → run_qa_gate → render_video → validate_deliverable → export_clips`; "soft steps" degrade gracefully when optional deps missing. — [README](https://github.com/zcbacxc/movie-narrator)
- Features: `--duration` target (e.g. 60), Edge-TTS default, PySceneDetect scene detection, WhisperX/faster-whisper/FunASR alignment, VLM scene captioning via cloud API, TMDB fact verification, "horse race" N-candidate generation with auto-pick, reference-video style imitation, black-frame/slideshow QA, `matches.json` scene-to-segment matching, default LLM = local Ollama `qwen2.5:7b`. — [README](https://github.com/zcbacxc/movie-narrator)
- README warns Edge-TTS is "reverse-engineered, unofficial … personal / non-commercial free testing only". — [README](https://github.com/zcbacxc/movie-narrator)

**keithhb33/AI-Movie-Shorts**
- Movie .mp4 → auto-download SRT → OpenAI generates clip plan (timestamps + narration per clip) → ElevenLabs voice per clip → FFmpeg cut, **time-stretch video to match narration length**, concat, optional BGM; outputs 16:9 + center-cropped 9:16. C + raylib UI. — [README](https://github.com/keithhb33/AI-Movie-Shorts)

**HKUDS/VideoAgent**
- "All-in-One Agentic Framework for Video Understanding and Editing, and Remaking" (EMNLP 2026), MIT, 2.2k★. — [GitHub API/repo](https://github.com/HKUDS/VideoAgent)
- Secondary write-ups describe intent parsing + 30+ tool agents (audio separation, Whisper transcription, writer agents, CosyVoice2/fish-speech TTS) for movie summaries, meme remakes, cross-talk adaptation. — [search summary of OpenReview/arXiv pages](https://github.com/HKUDS/VideoAgent) (README itself could not be fetched; treat details as unverified)

**Vietnamese-market tools**
- ThanhTrunggDEV "Review Film Studio": Windows desktop app producing 3–15 min review videos from one source video; rule "each scene ≤14 s, ≥8 s apart" (to reduce Content ID risk), AI script, OmniVoice narration, multi-language subs, FFmpeg; ~9 GB of models (face/STT/OmniVoice) downloaded on first run; optional CUDA build; v0.1.9 added word-level sub alignment and output-duration gate. **Source is private; only installers published; license-locked**. — [README](https://github.com/ThanhTrunggDEV/Review-Film-Releases)
- CuongKenn/Tools-Video: "Auto Review" for Bilibili/film-review style: PySceneDetect + CV "highlight finder", Whisper STT, Edge-TTS Vietnamese voices (Hoài My, Nam Minh), auto subs; MIT badge. — [README](https://github.com/CuongKenn/Tools-Video)

### Inferences
- The NarratoAI JSON segment schema (`video_id` + local timestamp + `OST` + `story_role`) is almost exactly what a 10-link multi-video recap needs; porting the *prompt chain design* (plot analysis → segment planning → copy → matching → repair) to Vietnamese is low-risk license-wise (MIT) and is the fastest route.
- Two narration↔footage alignment philosophies exist: (a) **footage fits voice** (measure TTS, choose/extend clips, allow ≤0.75× slow-down — video-recap-skills, NarratoAI), and (b) **stretch video to voice** (AI-Movie-Shorts). (a) yields better quality; (b) is simpler.
- Subtitles/transcripts are the backbone for timestamp grounding in all mature tools; VLM frame analysis is used as an add-on (NarratoAI documentary mode, movie-narrator VLM captions, video-recap-skills contact sheets), consistent with a 4 GB-VRAM target that relies on cloud LLM/VLM.

### Gaps
- Could not verify NarratoAI's exact TTS-duration ↔ clip-length reconciliation code (only prompts and `clip_video.py` inspected); `generate_video.py` mixing logic not read in full.
- HKUDS/VideoAgent README fetch failed; its pipeline details come only from secondary summaries.
- No quality benchmark comparing these recap tools exists; quality claims are self-reported.

---

## Q2. Short-video generators and long-video clippers (partial pipelines)

### Takeaway
These solve adjacent problems (topic→stock-footage short, or long video→highlight clips). They're useful mostly for **components** (ASR + LLM highlight scoring, subtitle styling, reframing, MCP/agent wrappers), not for story recap logic. AutoClip (zhouxiaoka) is notable because it is **Tauri + Python, MIT, local-first** — architecturally the same shape as the user's app.

### Cited Findings
- MoneyPrinterTurbo: topic/keyword → script, stock footage (Pexels/Pixabay/Coverr or local), Edge TTS (free) + many TTS (Azure, Gemini, ElevenLabs, Kokoro, Fish, VoxCPM cloning), subtitles from TTS timestamps or local Whisper, adjustable clip duration/speed/transitions; GPU optional. — [README](https://github.com/harry0703/MoneyPrinterTurbo)
- MoneyPrinterV2 is AGPL-3.0; MoneyPrinterPlus GPL-3.0 (supports chatTTS, faster-whisper, GPT-SoVITS, Azure/Ali/Tencent TTS, batch mixing and auto-publishing to Douyin/Kuaishou/etc.). — [MPV2](https://github.com/FujiwaraChoki/MoneyPrinterV2), [MPPlus](https://github.com/ddean2009/MoneyPrinterPlus)
- short-video-maker is archived (MCP + REST API shorts maker). ShortGPT last push 2025-02. ClipsAI last push 2024-01. — [short-video-maker](https://github.com/gyoridavid/short-video-maker), [ShortGPT](https://github.com/RayVentura/ShortGPT), [clipsai](https://github.com/ClipsAI/clipsai)
- AutoClip (zhouxiaoka): open-source OpusClip alternative for podcasts/interviews/courses/gaming streams; smart reframing, captions, covers, titles; built-in MCP (`uvx autoclip-mcp`); local LLM via Ollama/LM Studio + Whisper/SenseVoice or BYO key; vision-capable model for low-dialogue content; repo has `src-tauri/` (Tauri desktop); measured 2 h 52 m Chinese video → 10 clips in 29.5 min with local Whisper, est. LLM cost ¥0.20 (qwen-plus). Cloud analysis sends only transcript text; vision models only receive sampled frames. — [README](https://github.com/zhouxiaoka/autoclip)
- AI-Youtube-Shorts-Generator: Whisper transcription + LLM highlight detection + auto vertical crop, MIT. — [repo](https://github.com/Anil-matcha/AI-Youtube-Shorts-Generator)
- FunClip: FunASR Paraformer-Large ASR with integrated timestamps, SeACo hotwords, CAM++ speaker ID, LLM-assisted clipping, returns full + segment SRT; v2.2.0 (2026-08) adds MOSS-Transcribe-Diarize long-form path; README notes Whisper-with-timestamps "requires massive GPU memory". Chinese-first. — [README](https://github.com/modelscope/FunClip)
- openclip: highlight extraction for long videos, custom OpenAI-compatible provider, Paraformer Chinese ASR, `--user-intent` natural-language targeting. — [README](https://github.com/linzzzzzz/openclip)
- opensource-clipping: Whisper, Gemini/NVIDIA NIM/vLLM/LiteLLM, MediaPipe face tracking, Pyannote, karaoke subtitles, AI voice-overs, B-roll, auto-upload YouTube/FB. — [repo](https://github.com/NaufalRizqullah/opensource-clipping)
- hotclip: AGPL-3.0 TypeScript/Electron-style local app, livestream danmaku-heat highlight detection. — [repo](https://github.com/xixihhhh/hotclip)

### Inferences
- AutoClip's "send transcript text to LLM, sample frames only for vision" privacy/cost model matches the 4 GB VRAM constraint and is worth mirroring.
- The clipper projects' "LLM scores transcript windows → top-k clips" logic can be reused for the *highlight selection* half of a recap, but recap needs causal story ordering (NarratoAI's rules) rather than isolated viral moments.

### Gaps
- Did not inspect AutoClip's Python sidecar protocol (whether it's JSON-lines/HTTP) — would be a valuable comparison for the user's worker design.
- No verified "AutoShorts" (alamshafil/auto-shorts) or "Vidcap" metadata (API rate-limited / not found).

---

## Q3. Dubbing/translation pipelines (ASR → LLM → TTS → sync)

### Takeaway
VideoLingo (Apache-2.0) and pyvideotrans (GPL-3.0) provide the most mature ASR→LLM→TTS→timing logic. VideoLingo's chunk-level speed-factor solver and pyvideotrans' four sync strategies are directly relevant to fitting Vietnamese narration into clip windows. Only Apache/MIT code should be ported into the MIT app.

### Cited Findings
- VideoLingo: ASR default now **Qwen3-ASR + ForcedAligner locally** (ElevenLabs or MAI-Transcribe-2 optional; WhisperX manual install), any OpenAI-compatible LLM returning structured JSON, dubbing via GPT-SoVITS, OpenAI, Edge TTS, etc.; Streamlit UI + HTTP API; Windows `OneKeyStart.bat` installs uv, Python 3.12, FFmpeg. — [README](https://github.com/Huanshere/VideoLingo)
- VideoLingo input languages listed: English, Russian, French, German, Italian, Spanish, Japanese, Chinese (Vietnamese not listed); dubbing languages depend on TTS. — [README](https://github.com/Huanshere/VideoLingo)
- VideoLingo `core/_10_gen_audio.py`: `adjust_audio_speed()` via FFmpeg `atempo`, trims abnormal output to expected duration; `process_chunk(chunk_df, accept, min_speed, max_speed)` computes a per-chunk speed factor so summed TTS durations (+gaps) fit the subtitle window. — [_10_gen_audio.py](https://github.com/Huanshere/VideoLingo/blob/main/core/_10_gen_audio.py)
- Secondary description of VideoLingo: demucs vocal separation, WhisperX word-level timestamps, NLP/LLM segmentation, terminology extraction, translate→reflect→adapt 3-step translation, Netflix-style single-line subs. — [videolingo.io summary](https://videolingo.io) (search-derived; partially predates current ASR default)
- pyvideotrans sync strategies: speed up audio (default), slow down video, combined audio+video when ratio exceeds ~1.2×, or no speed change with silence removal. — [pyvideotrans.com docs](https://pyvideotrans.com) (search-derived summary)
- KrillinAI has been renamed **OpenCreator** and repositioned as an "open-source AI workspace for creators, powered by Codex" (downloader, translation, create videos/images/audio with agents), TypeScript, Apache-2.0. — [GitHub API description](https://github.com/krillinai/OpenCreator)
- SoniTranslate (Apache-2.0, last push 2026-08) and Linly-Dubbing (Apache-2.0, last push 2025-03) exist; pipelines not re-verified. — [SoniTranslate](https://github.com/R3gm/SoniTranslate), [Linly-Dubbing](https://github.com/Kedreamix/Linly-Dubbing)
- VideoCaptioner (GPL-3.0, 16.7k★): LLM-based subtitle generation, sentence splitting, correction, translation. — [repo](https://github.com/WEIFENG2333/VideoCaptioner)
- video-subtitle-extractor (Apache-2.0): local deep-learning hard-subtitle detection + OCR → SRT without third-party API. — [repo](https://github.com/YaoFANGUK/video-subtitle-extractor)

### Inferences
- For Asian story videos with burned-in Chinese subtitles, OCR via video-subtitle-extractor may beat ASR (music/SFX-heavy audio); it's Apache-2.0 and Python, so usable as a sidecar.
- The VideoLingo speed-solver is a good pattern for a *fallback* when the "footage fits voice" approach can't find long-enough shots; cap atempo around 1.1–1.2× to keep Vietnamese TTS natural (pyvideotrans' 1.2× threshold is a reference point).

### Gaps
- Could not verify current SoniTranslate/Linly-Dubbing internals or Vietnamese support.
- pyvideotrans details come from its docs site via search summary, not code.

---

## Q4. Editing/render helpers

### Takeaway
For a Python worker on Windows, plain FFmpeg subprocess (as NarratoAI and video-recap-skills do) is the dominant pattern; MoviePy v2 (MIT) is fine for overlays; PySceneDetect (BSD-3) is the standard shot detector; Remotion has a non-OSI custom license and requires Node/Chrome.

### Cited Findings
- video-recap-skills core path uses only ffmpeg/ffprobe + stdlib; Remotion optional for animated overlays, with PNG static fallback when Node absent. — [README](https://github.com/zenstory-ai/video-recap-skills)
- NarratoAI depends on FFmpeg for clipping/merging with HW encoder detection and fallback. — [clip_video.py](https://github.com/linyqh/NarratoAI/blob/main/app/services/clip_video.py)
- Remotion license field reported as NOASSERTION (custom license). — [GitHub API](https://github.com/remotion-dev/remotion)
- AIEVv2 (VN) uses Claude + HyperFrames + Remotion via headless Chrome, faster-whisper word timestamps with Vietnamese diacritic fixes, VieNeu-TTS offline Vietnamese with regional accents and voice cloning, SQLite, render queue; exports Premiere/DaVinci XML; MIT. — [README](https://github.com/notivn/AIEVv2)
- auto-editor (Unlicense, Nim now) – silence/motion-based cutting; LosslessCut GPL-2.0; editly MIT (last push 2025-05); MLT LGPL-2.1; ffmpeg-python last push 2024-08. — [auto-editor](https://github.com/WyattBlue/auto-editor), [lossless-cut](https://github.com/mifi/lossless-cut), [editly](https://github.com/mifi/editly), [mlt](https://github.com/mltframework/mlt), [ffmpeg-python](https://github.com/kkroening/ffmpeg-python)
- PySceneDetect: Python + OpenCV scene cut/transition detection, BSD-3, active (2026-12-02); used by movie-narrator and CuongKenn/Tools-Video. — [PySceneDetect](https://github.com/Breakthrough/PySceneDetect), [movie-narrator](https://github.com/zcbacxc/movie-narrator)
- TransNetV2 neural shot-boundary detector, MIT, last push 2023-12. — [TransNetV2](https://github.com/soCzech/TransNetV2)
- Both NarratoAI and video-recap-skills export JianYing/CapCut drafts; video-recap-skills credits pyJianYingDraft, capcut-mate, duo-video for the draft protocol. — [video-recap-skills README](https://github.com/zenstory-ai/video-recap-skills)

### Inferences
- ffmpeg-python is effectively unmaintained; build filtergraphs as strings (NarratoAI style) instead.
- A CapCut-draft export would let Vietnamese creators fine-tune output — a cheap differentiator given existing MIT/OSS references.

### Gaps
- Remotion's exact current license terms were not re-read (prior knowledge: free for individuals/small companies, paid company license otherwise — verify before use).
- TransNetV2 framework/VRAM requirements not re-verified (prior knowledge: TensorFlow-based, small model).

---

## Q5. Video understanding / long-video summarization research code

### Takeaway
Research repos are mostly not production-ready for a 4 GB Windows target; the practical path is cloud VLM (Gemini/Qwen-VL API/TwelveLabs) on sampled frames + local ASR. Qwen3-VL-2B/4B quantized could fit ~4 GB only with tight frame budgets.

### Cited Findings
- Qwen2.5-VL repo URL now redirects to QwenLM/Qwen3-VL (Apache-2.0, 20.3k★, last push 2026-01-30). — [GitHub API](https://github.com/QwenLM/Qwen3-VL)
- Third-party estimates: Qwen3-VL-2B ≈2 GB at Q4_K_M, 4–6 GB recommended with KV cache; 4B ≈3–4 GB at Q4, 6–8+ GB recommended for video; long videos must be frame-sampled (e.g. 1 fps or 32–64 frames) with timestamp markers to avoid OOM. — [local-llm.net via search](https://local-llm.net) (secondary, unverified numbers)
- VideoRAG (KDD 2026): graph-driven knowledge indexing, claims videos up to hundreds of hours, LongerVideos benchmark 134+ h; "single GPU (RTX 3090)"; Vimo desktop app. License NOASSERTION. — [README](https://github.com/HKUDS/VideoRAG)
- LLMVS (CVPR 2025): M-LLM captions frames → LLM scores local importance → global attention refinement; 24★, no license. — [repo](https://github.com/mlee47/LLMVS)
- VideoTree (CVPR): query-adaptive tree of clustered keyframes (EVA-CLIP), coarse-to-fine LLM traversal. — [Ziyang412/VideoTree](https://github.com/Ziyang412/VideoTree) (metadata not verified)
- Video-LLaMA last push 2024-06 (BSD-3); LLaVA-NeXT (LLaVA-Video) Apache-2.0, last push 2026-06; wxh1996/VideoAgent (long-video QA agent) 156★, no license, last push 2025-04. — [Video-LLaMA](https://github.com/DAMO-NLP-SG/Video-LLaMA), [LLaVA-NeXT](https://github.com/LLaVA-VL/LLaVA-NeXT), [VideoAgent](https://github.com/wxh1996/VideoAgent)
- NarratoAI added Qwen2-VL video understanding (2024-12) and optional TwelveLabs Pegasus "native whole-video understanding to pick highlights and generate narration". — [README](https://github.com/linyqh/NarratoAI)

### Inferences
- Hierarchical summarization (shots → scene captions → episode summary → cross-episode plot) as in VideoTree/LLMVS maps well onto 10×(30–60 min) input: do it in text with a cloud LLM, keep the VLM step to sparse keyframes per shot.
- Repos without a license (LLMVS, wxh1996/VideoAgent, AI-Movie-Shorts) must be treated as "all rights reserved" — ideas only.

### Gaps
- No verified VRAM measurements for Qwen3-VL on 4 GB GPUs with video input; VideoLLaMA3 / InternVideo metadata not retrieved (rate limit).

---

## Q6. Reusability in a Windows Python worker, license compatibility (MIT app), GPU needs

### Takeaway
Safe to port/embed (permissive): NarratoAI (MIT), video-recap-skills (MIT), AutoClip (MIT), MoneyPrinterTurbo (MIT), FunClip (MIT), openclip/artbyjazi autoclip (MIT), VideoLingo/SoniTranslate/OpenCreator/video-subtitle-extractor (Apache-2.0), faster-whisper (MIT), WhisperX (BSD-2), PySceneDetect (BSD-3), MoviePy (MIT), AIEVv2 (MIT). Avoid copying: movie-narrator, MoneyPrinterV2, hotclip (AGPL-3.0); pyvideotrans, VideoCaptioner, MoneyPrinterPlus (GPL-3.0); LosslessCut (GPL-2.0) — reference only, or run as separate unmodified processes after legal review.

### Cited Findings
- Licenses as reported by GitHub API (see master table). — [GitHub API per repo](https://github.com)
- NarratoAI: GPU not required (cloud LLM/VLM + TTS). — [README](https://github.com/linyqh/NarratoAI)
- video-recap-skills: no third-party Python deps; cloud ASR/TTS only if configured (`ASR_API_URL`, `FISH_API_KEY`, `OPENAI_API_KEY`, `INDEX_TTS_ENDPOINT`). — [README](https://github.com/zenstory-ai/video-recap-skills)
- movie-narrator ML extra (WhisperX, faster-whisper, FunASR) requires PyTorch and Python <3.14. — [README](https://github.com/zcbacxc/movie-narrator)
- FunClip: Whisper with timestamps "requires massive GPU memory", hence Paraformer timestamp prediction. — [README](https://github.com/modelscope/FunClip)
- Review Film Studio (VN): GPU optional; ~9 GB models; CPU fallback. — [README](https://github.com/ThanhTrunggDEV/Review-Film-Releases)
- VideoRAG reports RTX 3090 single-GPU capability (24 GB class). — [README](https://github.com/HKUDS/VideoRAG)

### Inferences
- Python 3.11 compatibility: NarratoAI now targets 3.12+, VideoLingo 3.12; porting modules (prompts, FFmpeg command builders) to 3.11 is trivial, but importing them as packages may hit version pins.
- With 4 GB VRAM: faster-whisper small/medium int8 or cloud ASR; no local VLM beyond tiny quantized models; LLM/VLM via API (Gemini already used by the app).

### Gaps
- Did not audit transitive dependency licenses (e.g., IndexTTS, OmniVoice, demucs weights).

---

## Q7. Vietnamese support, multi-video input, target-duration control

### Takeaway
Multi-video input with per-video local timestamps is explicitly supported by **NarratoAI** and **video-recap-skills** (multi-episode long-form). Target duration: movie-narrator (`--duration`), Review Film Studio (3–15 min + duration gate), video-recap-skills (brief-driven). Vietnamese: no major Chinese project lists Vietnamese explicitly, but NarratoAI has a `narration_language` parameter and LLM/TTS are pluggable; VN-native references are AIEVv2 (VieNeu-TTS, VN karaoke subs), CuongKenn/Tools-Video (Edge VN voices), Review Film Studio (closed).

### Cited Findings
- NarratoAI prompts tagged "多视频" (multi-video), use `video_id`/`video_name` with local timestamps, require OST=0 bridge on video switch, accept `narration_language`. — [segment_planning.py](https://github.com/linyqh/NarratoAI/blob/main/app/services/prompts/film_tv_narration/segment_planning.py)
- video-recap-skills quick-start example: "use ep1.mp4 and ep2.mp4 to make a 3-minute plot recap around one storyline"; long-form mode for 20–60 min multi-episode recaps. — [README](https://github.com/zenstory-ai/video-recap-skills), [long-form.md](https://github.com/zenstory-ai/video-recap-skills/blob/main/skills/video-recap/references/long-form.md)
- movie-narrator `mn create --movie … --duration 60`; multi-language subtitles via LLM translation. — [README](https://github.com/zcbacxc/movie-narrator)
- Review Film Studio: 3–15 min output from one source video; v0.1.9 output-duration gate and duration QC. — [README](https://github.com/ThanhTrunggDEV/Review-Film-Releases)
- AIEVv2: VieNeu-TTS offline Vietnamese w/ regional accents & cloning; faster-whisper Vietnamese karaoke subs with diacritic fixes; Vietnamese README. — [README](https://github.com/notivn/AIEVv2)
- CuongKenn/Tools-Video: Edge TTS Vietnamese voices Hoài My / Nam Minh. — [README](https://github.com/CuongKenn/Tools-Video)
- VideoLingo input-language list excludes Vietnamese. — [README](https://github.com/Huanshere/VideoLingo)
- MoneyPrinterTurbo supports many TTS incl. Edge TTS (which has vi-VN voices per CuongKenn README) and Gemini. — [MPT README](https://github.com/harry0703/MoneyPrinterTurbo)

### Inferences
- Recommended architecture to adopt: links → yt-dlp → per-video ASR/OCR transcript (+ shot detection) → per-video plot analysis → cross-video storyline outline (target duration → word budget ≈ minutes × VN speaking rate) → NarratoAI-style segment JSON with `video_id` + local timestamps + OST flag → VN narration (existing TTS stack) → measure TTS → shot fitting per clause (video-recap-skills `plan.py` approach, ≤0.75× slow-down fallback, VideoLingo-style mild atempo) → FFmpeg render → QA sampling.
- Duration control is mostly an LLM-prompt word budget + post-TTS measurement loop; none of the projects provide a rigorous solver.

### Gaps
- No open-source project found that natively targets **Vietnamese recap of Chinese/Asian story videos from multiple links**; this combination appears unserved in OSS (closed-source VN tools exist).
- Did not verify NarratoAI output quality in Vietnamese.
