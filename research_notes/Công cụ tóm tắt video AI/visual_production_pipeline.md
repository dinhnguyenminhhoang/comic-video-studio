# Visual Production Pipeline for Long-Video Recaps (shot detection → clip matching → hardsub removal → Vietnamese TTS → sync/render)

Research date: 2026-12-04. Target: Windows desktop (Tauri 2 + Rust + React + Python 3.11 worker + FFmpeg/NVENC), 4 GB VRAM GPU, inputs of 1–10 source videos × 30–60 min, output 16:9 1080p + 9:16 shorts.
Method: primary READMEs/model cards/pricing pages were downloaded and read directly on 2026-12-04 (GitHub raw, Hugging Face, ai.google.dev, shotstack.io, elevenlabs.io). Items marked "(secondary)" come from search-engine summaries of aggregator pages and were not verified against the vendor page.

---

## 1. Shot detection (PySceneDetect, TransNetV2, AutoShot, FFmpeg scdet/select) and speed on a 1-hour video

### Takeaway
Use PySceneDetect (`AdaptiveDetector` or `ContentDetector`, with downscaling) on CPU as the default. It needs no model weights and is fast enough for 1-hour files. Add TransNetV2 (PyTorch port, input is only 48×27 px so VRAM use is tiny) as an optional "accurate" mode for footage with lots of dissolves or fast motion. AutoShot is more accurate on paper, but its weights and code are hard to get (Baidu links), so it isn't practical to ship.

### Cited Findings
- PySceneDetect's latest release is **v0.7.3 (Nov 8, 2026)**. Install with `pip install scenedetect`. The Python API is `detect("video.mp4", ContentDetector())`. "`AdaptiveDetector`" is a two-pass variant that "handles fast camera movement better", and `ThresholdDetector` handles fade-in/out. Video splitting uses ffmpeg/mkvmerge (`split_video_ffmpeg`). — [PySceneDetect README](https://github.com/Breakthrough/PySceneDetect)
- PySceneDetect supports OpenCV and PyAV backends and a downscale option (`--downscale`, auto by default). Downscaling is the main speed lever for 1080p because detectors run NumPy math per pixel. OpenCV is usually the fastest. PyAV handles VFR and broken timestamps better but needs threading enabled. — (secondary) [scenedetect.com docs](https://www.scenedetect.com/docs/) via search summary
- TransNetV2 F1 scores, re-evaluated by its authors: **ClipShots 77.9, BBC Planet Earth 96.2, RAI 93.9**. That beats TransNet v1 (73.5/92.9/94.3), Hassanien et al. (75.9/92.6/93.9) and the ResNet baseline (76.1/89.3/92.8). — [TransNetV2 README](https://github.com/soCzech/TransNetV2)
- TransNetV2 ships a TensorFlow inference package and a **PyTorch inference port** that "should produce identical results" (weights are converted from TF with `convert_weights.py`). Model input is `batch × frames × 27 × 48 × 3` uint8, i.e., frames are downscaled to **48×27** before inference. — [TransNetV2 inference-pytorch README](https://github.com/soCzech/TransNetV2/tree/master/inference-pytorch); paper [arXiv:2008.04838](https://arxiv.org/abs/2008.04838)
- AutoShot (CVPR-W 2023) beats TransNetV2 by **4.2% F1** on its SHOT short-video dataset (853 videos, 11,606 shot annotations), and by **1.1% / 0.9% / 1.2%** on ClipShots / BBC / RAI. The model and dataset are distributed via Baidu Pan and Google Drive, and the repo is mostly an evaluation script. — [AutoShot README](https://github.com/wentaozhu/AutoShot)
- On CPU, TransNetV2's 3D convolutions are much slower than PySceneDetect's heuristic detectors. With an NVIDIA GPU it runs faster than real time. PySceneDetect handles hard cuts well but struggles with slow, low-contrast dissolves. — (secondary) search summary citing [scenedetect.com](https://www.scenedetect.com) and the [TransNetV2 paper](https://arxiv.org/abs/2008.04838); no hard fps numbers found
- FFmpeg has a built-in `scdet` video filter (scene-change detection that writes `lavfi.scd.score`/`lavfi.scd.time` metadata) and the `select` filter's `scene` variable (e.g., `select='gt(scene,0.4)',showinfo`) for zero-dependency cut detection. — [FFmpeg filters documentation](https://ffmpeg.org/ffmpeg-filters.html#scdet) (TOC confirmed `scdet` is in the current docs, section 11.227)

### Inferences
- **Recommended implementation:** decode once at low resolution with FFmpeg (`-hwaccel cuda` or plain CPU, `-vf scale=48:27` for TransNetV2, or ~320 px wide for PySceneDetect) and pipe raw frames to Python. This keeps the bottleneck at decoding. For a 1-hour 1080p H.264 file at 25–30 fps (~90–108k frames), NVDEC/CPU decoding at several hundred fps gives roughly 3–8 minutes per hour of video. This is an estimate, not a benchmark; measure on the target machine.
- TransNetV2's 48×27 input means VRAM use is far below 4 GB, so it can coexist with other models. Its main costs are decoding and the PyTorch dependency. Export to ONNX is feasible because it's a plain 3D-CNN, but no official ONNX was found.
- Post-process shots: merge shots under ~0.5 s (flashes), split shots over ~8–10 s into sub-shots (so long static takes give several usable clips), and store `shot_id, video_id, start, end, keyframe paths` in SQLite.
- `scdet` is a good "fast pre-pass" or fallback when Python isn't available. It's run from Rust through FFmpeg directly, e.g., `ffmpeg -i in.mp4 -vf "scale=320:-2,scdet=threshold=10" -f null -` and then parse the logs.

### Gaps
- I found no independent, recent fps benchmark of PySceneDetect v0.7.x vs TransNetV2 on a 1-hour 1080p file. Measure locally.
- No official ONNX release of TransNetV2 was found.

---

## 2. Matching narration paragraphs to source clips (timestamps, embeddings, VLM captions, reuse avoidance, faces/action, burned-in text, how NarratoAI does it)

### Takeaway
The most reliable approach is to **anchor on timestamps**: the LLM writes the recap from a time-coded transcript and/or per-shot captions, and outputs `source_refs` (video_id + time range) for each paragraph. Embedding retrieval with a multilingual image-text model (SigLIP2 or Jina-CLIP-v2) then re-ranks or fills gaps. Final assignment is a constrained optimization (chronology, no reuse, duration fit, quality scores). NarratoAI uses exactly this LLM-emits-timestamps pattern.

### Cited Findings
- **NarratoAI** (linyqh/NarratoAI): an "all-in-one AI-powered tool for film commentary and automated video editing" (script writing, editing, voice-over, subtitles). Latest news: v0.8.4 (2026-07-02); v0.7.8 (2026-04-03) "refactored the documentary frame-analysis pipeline… improved extraction, caching, vision batching, and narration generation". It supports Qwen2-VL for video understanding, TwelveLabs Pegasus as an optional backend ("analyzes footage natively to drive highlight selection"), short-drama commentary and Jianying (CapCut) draft export. Its roadmap still lists **"Support automatic matching based on voiceover, script, and video materials"** and **"Character face matching"** as *not done*. Built on MoneyPrinterTurbo; Python 3.12+; "GPU is not required". — [NarratoAI README-en](https://github.com/linyqh/NarratoAI)
- NarratoAI's `app/services/clip_video.py` parses a per-segment `timestamp` string in the form `'HH:MM:SS,sss-HH:MM:SS,sss'` that comes from the LLM-generated script. It cuts with `ffmpeg -ss start -i input -t duration`, and has a `calculate_end_time(start, duration, extra_seconds=1.0)` helper that extends a clip to the narration's TTS duration plus 1 s. For encoding, it uses `h264_nvenc` **without CUDA hardware decoding**. A code comment says that for clip-cutting "CUDA hardware decoding causes filter-chain errors", so they use pure NVENC encoding for compatibility. — [NarratoAI clip_video.py](https://github.com/linyqh/NarratoAI/blob/main/app/services/clip_video.py)
- **SigLIP 2** (Google, Apache-2.0): extends SigLIP with captioning, self-distillation and masked prediction for "improved semantic understanding, localization, and dense features". Usable for zero-shot classification and image-text retrieval via `transformers` (`google/siglip2-base-patch16-256` etc.). — [SigLIP2 model card](https://huggingface.co/google/siglip2-base-patch16-256); paper [arXiv:2502.14786](https://arxiv.org/abs/2502.14786)
- SigLIP 2 is trained on multilingual data with the Gemma tokenizer, and the NaFlex variant keeps native aspect ratio. — (secondary) search summary citing the HF docs and paper
- **Jina-CLIP-v2**: 0.9B params (Jina-XLM-RoBERTa text encoder + EVA02-L14 vision encoder). Multilingual (the language list includes `vi`). Matryoshka embeddings can be truncated from 1024 down to 64 dims. ONNX weights are available. **License CC-BY-NC-4.0** (non-commercial). — [jina-clip-v2 model card](https://huggingface.co/jinaai/jina-clip-v2)
- ClipsAI finds clips from a **WhisperX transcript** (word-level timestamps), i.e., transcript-driven rather than vision-driven. It's designed for "audio-centric, narrative-based videos such as podcasts, interviews". — [ClipsAI README](https://github.com/ClipsAI/clipsai)

### Inferences (algorithm we can implement)
1. **Index phase (per source video):** shots from §1 → for each shot pick 1–3 keyframes (middle, or the sharpest by Laplacian variance) → compute:
   - `emb_img`: SigLIP2 base/so400m image embedding (fp16; base fits easily in 4 GB). Use Jina-CLIP-v2 only for non-commercial builds because of the CC-BY-NC license.
   - `caption_vi`: an optional short VLM caption. Run Florence-2 (~0.23B/0.77B) or Moondream locally on 4 GB, or batch keyframe grids to Gemini or Qwen-VL through the API (cheaper and better). Cache captions.
   - `transcript_span`: ASR words that overlap the shot (already produced by the "understanding" half of the pipeline).
   - quality features: `face_count/face_area` (MediaPipe/YuNet/YOLO-face), `motion` (mean frame difference or optical-flow magnitude), `sharpness`, `text_ratio` (OCR box area ÷ frame area outside the known subtitle band, from §4), `is_dark/black` (FFmpeg `blackdetect`).
2. **Script phase:** give the LLM the time-coded transcript plus shot captions (compressed: `[V2 00:12:31–00:12:40] caption | dialogue`). Require JSON per paragraph: `{text, source_refs:[{video, start, end}], keep_original_audio?: bool, mood}` (NarratoAI-style `timestamp` field).
3. **Candidate generation per paragraph:** shots that overlap `source_refs` (score 1.0), plus the top-k by cosine(`emb_text(paragraph or LLM "visual query")`, `emb_img`), plus text similarity between the paragraph and `caption_vi`/transcript (BM25 or multilingual text embeddings). Translating the query to English before CLIP-style retrieval often helps with English-centric models. This is an inference; SigLIP2 is multilingual.
4. **Scoring:** `score = w1·ref_overlap + w2·sim_vis + w3·sim_text + w4·face_score + w5·motion_score − w6·text_ratio − w7·reuse_penalty − w8·|chronology deviation|`.
5. **Assignment:** walk paragraphs in order and fill each paragraph's TTS duration with 1–N shots (greedy with a beam, or a DP over shots sorted by time). Hard constraints: no shot used twice (or a minimum gap of N minutes between reuses), minimum segment length ~1.2–1.5 s, maximum ~6 s per shot. Hungarian assignment (`scipy.optimize.linear_sum_assignment`) works if each paragraph is pre-split into fixed-length "slots".
6. **Burned-in text avoidance:** reject shots with `text_ratio` above a threshold outside the subtitle band (credits, signs, title cards) unless the paragraph is about them.

### Gaps
- No public benchmark was found comparing SigLIP2 vs Jina-CLIP-v2 vs InternVideo/LanguageBind for **Vietnamese** text → movie-shot retrieval. InternVideo2/LanguageBind are video-native but heavy and English-centric. I didn't verify their VRAM use on 4 GB.
- I didn't fetch Florence-2/Moondream/Qwen2.5-VL VRAM numbers in this session. Treat the "fits in 4 GB" claim for Florence-2-base/Moondream as an expectation to verify.

---

## 3. Duration fitting, J/L cuts, ducking, keeping original audio

### Takeaway
Make TTS the master clock. For each paragraph, fill exactly `tts_duration (+ pad)` with shots. Trim long shots, chain several shots for long narration, and use `setpts` speed changes within 0.8–1.25×, a freeze frame (`tpad=stop_mode=clone`) or a Ken Burns zoom (`zoompan`) only to close small gaps. Mix audio with FFmpeg: original audio under the narration, ducked with `sidechaincompress`, and full-volume "OST" segments where the script marks key dialogue.

### Cited Findings
- NarratoAI extends each clip to the TTS duration plus `extra_seconds=1.0` and cuts with `-ss/-t`. — [NarratoAI clip_video.py](https://github.com/linyqh/NarratoAI/blob/main/app/services/clip_video.py)
- `sidechaincompress` is documented in FFmpeg (section 8.105). The doc example pattern is `[main][sidechain]sidechaincompress[compr];[compr][mix]amerge` (split the voice with `asplit`, use one copy as the sidechain, mix the other). — [FFmpeg filters: sidechaincompress](https://ffmpeg.org/ffmpeg-filters.html#sidechaincompress)
- A typical ducking graph: `[1:a]asplit=2[sc][mix];[0:a][sc]sidechaincompress=threshold=0.1:ratio=5:attack=20:release=300[duck];[duck][mix]amix=inputs=2:duration=first`. — (secondary) [SuperUser answer via search summary](https://superuser.com/questions/1121334/ffmpeg-sidechaincompress-on-two-audio-files)
- FFmpeg also has `speechnorm` and `volume` filters (useful for leveling TTS and source dialogue). — [FFmpeg filters TOC](https://ffmpeg.org/ffmpeg-filters.html)

### Inferences (implementable rules)
- **Fill algorithm per paragraph** (D = TTS duration + 0.2–0.4 s breathing pad):
  - The sum of chosen shot lengths S ≥ D → trim the last shot (prefer cutting at the shot's start/end, not mid-action).
  - D/S ≤ 1.25 → slow down: `setpts=PTS*k`, k ≤ 1.25 (≥ 0.8× apparent speed). Ramp only on shots without lip-sync dialogue.
  - The gap is still under 0.7 s → `tpad=stop_mode=clone:stop_duration=x` (freeze the last frame), optionally with a slow `zoompan` push-in (Ken Burns) to hide the freeze.
  - Otherwise → add another candidate shot (step 5 in §2).
- **Speed-up limits:** speeding video to fit is fine up to ~1.25×. Never time-stretch the TTS beyond ±10%. Re-synthesize with the TTS engine's own rate parameter instead (Edge `--rate`, F5 `speed`, VieNeu presets).
- **J/L cuts:** start the next paragraph's video 0.3–0.5 s before its narration (J-cut) or let the source audio tail run under the next shot (L-cut). This is implemented as offsets in the audio timeline, not the video timeline. Crossfade original-audio stems with `acrossfade=d=0.15`.
- **Audio stems:** (a) narration (TTS, concatenated, loudness-normalized to ~−16 LUFS with `loudnorm`), (b) source ambience/dialogue from the chosen clips, (c) BGM. Duck (b) and (c) with `sidechaincompress` keyed by (a). For segments flagged `keep_original_audio`, mute narration, raise (b) to 0 dB, and show the original subtitle or our translated subtitle.
- Lip-sync safety: keep dialogue shots at 1.0× when the original audio is kept.

### Gaps
- No authoritative source was found that defines "best" speed-ramp limits. The 0.8–1.25× range comes from the brief and is common editorial practice, not a cited standard.

---

## 4. Hardcoded-subtitle removal/cover (VSR, ProPainter, STTN, LaMa, E2FGVI, FFmpeg delogo/boxblur/crop; OCR band detection)

### Takeaway
On a 4 GB GPU, full AI inpainting of every chosen clip is feasible only with **STTN or LaMa on the subtitle band**. ProPainter needs ~6–10+ GB even at 640×480. Because the app burns its own Vietnamese ASS subtitles in the same bottom band anyway, the cheapest robust default is **OCR-detect the band → cover it** (blurred/gradient band, slight crop-zoom, or `delogo`) and put our subtitles over it. Offer VSR STTN/LaMa as an optional "clean" mode run only on the selected clips, not on the full 60-minute sources.

### Cited Findings
- **video-subtitle-remover (VSR, YaoFANGUK)**: Apache-2.0, Python 3.12+. Windows packages for CPU, DirectML, CUDA 11.8 / 12.6 / 12.8 (Paddle 3.0.0 + Torch 2.7.0). CLI options: `-i`, `-o`, `--subtitle-area-coords YMIN YMAX XMIN XMAX` (repeatable), `--inpaint-mode {sttn-auto, sttn-det, lama, propainter, opencv}` (default `sttn-auto`). — [VSR README_en](https://github.com/YaoFANGUK/video-subtitle-remover)
- VSR's algorithm notes: **STTN** is "good for live-action videos and fast in speed, capable of skipping subtitle detection". **LAMA** is "best for images and effective for animated videos, moderate speed, unable to skip subtitle detection". **ProPainter** "consumes a significant amount of VRAM, slower in speed, works better for videos with very intense movement". Speed tip: `MODE=STTN`, `STTN_SKIP_DETECTION=True`. Tunables: `STTN_NEIGHBOR_STRIDE=10`, `STTN_REFERENCE_LENGTH=10`, `STTN_MAX_LOAD_NUM=30` (higher values mean more memory and better quality), `LAMA_SUPER_FAST`. VSR uses PaddleOCR (PP-OCRv4) for subtitle detection. — [VSR README_en](https://github.com/YaoFANGUK/video-subtitle-remover)
- **ProPainter** estimated GPU memory (fp32 / fp16), sub-video of 50 frames → 80 frames: **1280×720: 28G/19G → OOM/25G; 720×480: 11G/7G → 13G/8G; 640×480: 10G/6G → 12G/7G; 320×240: 3G/2G → 4G/3G**. Memory-saving flags: `--neighbor_length`, `--ref_stride`, `--resize_ratio`, `--width/--height`, `--fp16`, `--subvideo_length` (default 80). — [ProPainter README](https://github.com/sczhou/ProPainter)

### Inferences
- **Band detection (cheap, CPU-only):** sample 1 frame every 1–2 s over the bottom ~35% (and top ~15%) of the frame. Run **RapidOCR (ONNX, PaddleOCR models)** detection only (no recognition needed). Build a 2-D heatmap of text boxes, and take the band where boxes recur in more than X% of samples, with horizontally centered and consistent y. Store per video `{y1, y2, x1, x2, coverage}`. This is the same idea as VSR's auto-detect but done once per source.
- **Cover strategies (FFmpeg-only, NVENC-fast, zero VRAM):**
  1. *Blur band*: `[0:v]split[a][b];[b]crop=W:h:0:y,boxblur=20:2[bl];[a][bl]overlay=0:y`, then draw our ASS subtitle with a semi-opaque box on top.
  2. *Crop-zoom*: crop out the band and scale back up (e.g., `crop=iw:ih*0.86:0:0,scale=1920:1080`), which loses ~14% vertically. Also good for 9:16, where the crop happens anyway.
  3. *`delogo=x:y:w:h`*: interpolates surrounding pixels. It works for thin lines, but smears on large bands.
- **AI clean mode:** run VSR (`sttn-auto` with `--subtitle-area-coords` from our OCR band) **only on selected clips**, typically 5–15 min of total material instead of 60–600 min. STTN or LaMa on 4 GB is likely to be fine. ProPainter on a band crop of e.g. 1920×200 (≈384k px, comparable to 640×480≈307k px) would still need ~6–7 GB fp16 by the table above, so it's **not viable on 4 GB** without heavy downscaling.
- E2FGVI is ProPainter's predecessor (same authors' line of work). It's also memory-heavy, and I couldn't fetch figures this session.

### Gaps
- No measured STTN/LaMa fps or VRAM numbers on a 4 GB GPU were found in the VSR README. Benchmark locally.
- E2FGVI VRAM/speed numbers weren't retrieved.

---

## 5. Vietnamese TTS options (quality, price, cloning, emotion, speed)

### Takeaway
Best local default in late 2026: **VieNeu-TTS v3 Turbo** (open source, 48 kHz, 25 preset voices, 3–8 s cloning, inline emotion cues, ONNX CPU RTF ≈ 0.5 or CUDA RTF ≈ 0.02). Keep **Edge TTS** as the free zero-setup fallback. For premium cloud voices, the most cost-effective choices are **Gemini 3.8 Flash/Flash-Lite TTS** (≈ \$0.009–0.0135/min of audio until 2026-12-31, doubling on 2027-01-01). ElevenLabs is roughly 5–10× more expensive per minute. FPT.AI is the strongest local vendor, with prepaid character packs.

### Cited Findings
- **VieNeu-TTS (pnnbao97)**: "10,000+ hours of bilingual training, instant voice cloning", streaming with first audio in ~115 ms, **RTF ≈ 0.01–0.02 batched on RTX 3060**, "~2× real-time on a plain CPU". v3 Turbo: **48 kHz**, **25 built-in preset voices**, experimental emotion/non-verbal cues `[cười]`, `[thở dài]`, `[hắng giọng]`, batch up to 32, **cloning from a 3–8 s clip** with auto denoise, OpenAI-compatible `POST /v1/audio/speech`, LoRA fine-tuning (10–30 min of clean audio for one voice). The SDK `pip install vieneu` is torch-free on CPU (ONNX Runtime). CPU fp32 RTF ≈ 0.5–0.62 and int8 ≈ 0.35–0.37 (needs AVX-VNNI) on a 12th-gen Core i5. GPU is ~25× faster. v3 Nano (preview) reaches RTF 0.11–0.22 on CPU at 24 kHz with lower quality. Benchmarks are from Sep 2026 on an RTX 3060 12 GB, Windows 11. **VieNeu-TTS v4 is proprietary** (API only at api.vieneu.io, OpenAI-compatible). On Windows, the docs say to install CUDA torch 2.8.0 cu128 first. — [VieNeu-TTS README](https://github.com/pnnbao97/VieNeu-TTS); [HF v3-Turbo](https://huggingface.co/pnnbao-ump/VieNeu-TTS-v3-Turbo)
- **F5-TTS Vietnamese (zalopay/vietnamese-tts)**: F5-TTS (Diffusion Transformer + ConvNeXt V2), trained on **200+ hours** of public Vietnamese voice and YouTube audio. **CC-BY-4.0**. Inference uses ref audio + ref text, with `nfe_step=32` and a `speed` parameter. Listed limitations: "may struggle with uncommon words or names… duplicated voice may occur". — [zalopay/vietnamese-tts](https://huggingface.co/zalopay/vietnamese-tts). Other community checkpoints: `hynt/F5-TTS-Vietnamese-ViVoice`, `danhtran2mind/Vi-F5-TTS`. — (secondary) search summary
- **viXTTS (capleaf/viXTTS)**: fine-tuned from XTTS-v2.0.3 with a tokenizer extended to Vietnamese and trained on viVoice. 6-second voice cloning. Known limitations: "subpar performance for input sentences under 10 words in Vietnamese (inconsistent output and odd trailing sounds)" and incompatibility with the original Coqui TTS library. **License: Coqui Public Model License** (non-commercial). — [capleaf/viXTTS](https://huggingface.co/capleaf/viXTTS)
- **Edge TTS (rany2/edge-tts)**: uses "Microsoft Edge's online text-to-speech service". CLI/Python with `--write-subtitles` (SRT word/sentence timing), plus `--rate`, `--volume`, `--pitch`. "Custom SSML isn't supported". — [edge-tts README](https://github.com/rany2/edge-tts)
- **Gemini TTS pricing** (ai.google.dev, read 2026-12-04). Audio tokens = **25 tokens per second**.
  - `gemini-3.8-flash-tts` ("studio-grade voice fidelity, expressive acting, long-form stability"): input \$0.50/M text tokens, output **\$9.00/M audio tokens through Dec 31, 2026** ("\$0.00225 per 10 s audio"), **\$18.00/M from Jan 1, 2027**. Batch is half price.
  - `gemini-3.8-flash-lite-tts`: output \$6.00/M (\$0.0015 per 10 s), rising to \$12.00/M from 2027-01-01.
  - `gemini-2.5-flash-preview-tts`: output \$10.00/M. A free tier exists.
  - Source: [Gemini API pricing](https://ai.google.dev/gemini-api/docs/pricing)
- **ElevenLabs API**: "\$0.08 per 1,000 characters on Eleven v4, v3, and Multilingual v2, and \$0.04 on Eleven v4 Turbo, v3 Conversational, and Flash and Turbo models". Max request size is 10,000 characters for v4/Multilingual v2, 5,000 for v3, and 40,000 for Flash/Turbo v2.5. — [ElevenLabs API pricing](https://elevenlabs.io/pricing/api)
- **OpenAI gpt-4o-mini-tts**: \$0.60/M input text tokens and \$12/M audio output tokens, ≈ \$0.015 per minute. — (secondary) [costgoat](https://costgoat.com) / [therouter.ai](https://therouter.ai) via search summary. The OpenAI pricing page is JS-rendered and I couldn't verify it.
- **FPT.AI TTS**: free 100,000 characters/month. Prepaid packs that don't expire: 500k VND → +1.5M chars; 1M VND → +4M; 2M VND → +10M; 5M VND → +27M. Supports Northern, Central and Southern voices. — (secondary) [fpt.ai](https://fpt.ai/tts) via search summary
- **Viettel AI**: credit system (1 credit = 1 VND) bundled into platform plans of ~240k–4.46M VND/month. — (secondary) [viettelai.vn](https://viettelai.vn) via search summary. **Zalo AI**: developer TTS API at zalo.ai; no public price table was found. — (secondary)

### Inferences
- **Cost per 10-min recap (~600 s of narration):** Gemini 3.8 Flash TTS ≈ 600/10 × \$0.00225 = **\$0.135** (2026 price; \$0.27 from 2027). Flash-Lite ≈ \$0.09. gpt-4o-mini-tts ≈ \$0.15. ElevenLabs v3 at an assumed ~900–1,000 Vietnamese characters/min ≈ 9–10k chars ≈ **\$0.72–0.80** (\$0.36–0.40 on Flash). FPT.AI on the 2M VND pack ≈ 200 VND/1k chars ≈ ~2,000 VND (~\$0.08). VieNeu/Edge cost \$0.
- **4 GB VRAM:** VieNeu's CPU ONNX path (RTF 0.35–0.6) means 10 minutes of audio renders in about 3.5–6 minutes with zero VRAM. That's good for avoiding GPU contention with NVENC and inpainting. Use the GPU path only if VRAM is free. The VieNeu README doesn't state the GPU VRAM needed.
- **Licensing for a commercial app:** VieNeu v3 (check the repo license file; not verified this session), F5-zalopay CC-BY-4.0 (attribution required, commercial OK), viXTTS CPML (**non-commercial**), Edge TTS (unofficial endpoint, no SLA, ToS risk).
- **Word timings for karaoke ASS:** Edge TTS gives word boundaries natively. For the others, run forced alignment (WhisperX/CTC aligner on Vietnamese) on the generated wav. TTS per paragraph also gives exact paragraph durations for §3.

### Gaps
- No primary page was fetched for FPT.AI, Viettel AI, Zalo AI or OpenAI pricing. The figures above are secondary and should be verified before publishing.
- VieNeu-TTS v3 repo license and v4 API pricing weren't retrieved.
- I found no independent MOS comparison of the Vietnamese TTS engines.

---

## 6. Rendering approaches (FFmpeg filter_complex vs MoviePy v2 vs Remotion vs editly vs MLT; segment render + concat; NVENC; ASS karaoke; auto-reframe 9:16)

### Takeaway
Stay with **FFmpeg driven from the Python worker or Rust**, rendering **per paragraph/segment with identical encode parameters and then joining them with the concat demuxer `-c copy`**. This parallelizes, caches and resumes well, and NVENC makes each segment fast. Do audio mixing and burned ASS subtitles in a final pass, or in each segment if subtitles are per-segment. Remotion is licensed for free use only by individuals and companies with ≤3 employees, and it adds a Node/Chromium runtime, so it's a poor fit for a bundled Tauri desktop app. For 9:16, reuse face-centered cropping (the ClipsAI approach: scene detection + face detection → per-segment crop windows).

### Cited Findings
- The concat demuxer (`-f concat -safe 0 -i list.txt -c copy`) joins files without re-encoding, but all segments **must share codec, resolution, frame rate and timebase**. Otherwise use the `concat` filter with re-encoding. — (secondary) [FFmpeg concat wiki](https://trac.ffmpeg.org/wiki/Concatenate) via search summary
- NVENC presets run `p1` (fastest) to `p7` (best quality), with `p4` as the default. Constant-quality style: `-c:v h264_nvenc -preset p5..p7 -rc vbr -cq 19..23 -b:v 0`. — (secondary) [NVIDIA Video Codec SDK preset guide](https://docs.nvidia.com/video-technologies/video-codec-sdk/12.0/ffmpeg-with-nvidia-gpu/index.html) via search summary
- NarratoAI encodes clips with `h264_nvenc` but avoids CUDA hardware decode for trimming/filter chains because of filter-chain errors. — [NarratoAI clip_video.py](https://github.com/linyqh/NarratoAI/blob/main/app/services/clip_video.py)
- **Remotion license (2026)**: free for individuals, for-profit organizations with **up to 3 employees**, non-profits and evaluation. A company license is required otherwise. It's not allowed to "copy or modify Remotion code for the purpose of selling… your own derivative". The license changes slightly in Remotion 5.0. — [Remotion LICENSE.md](https://github.com/remotion-dev/remotion/blob/main/LICENSE.md)
- **ClipsAI resize** (`clipsai.resize.resize`): defaults to 9:16, combining **speaker diarization (Pyannote, requires a HF token), scene detection and face detection**. Parameters include `min_segment_duration=1.5`, `samples_per_segment=13`, `face_detect_width=960`, `min_scene_duration=0.25`, `scene_merge_threshold=0.25`. It returns `Crops` (per-segment crop windows). MIT license. — [ClipsAI resize.py](https://github.com/ClipsAI/clipsai/blob/main/clipsai/resize/resize.py); [ClipsAI README](https://github.com/ClipsAI/clipsai)
- FFmpeg has `ass`/`subtitles` filters (libass) for burning ASS, including karaoke `\k` tags. — [FFmpeg filters: ass](https://ffmpeg.org/ffmpeg-filters.html#ass)

### Inferences
- **Segment render recipe:** for each paragraph i, run one FFmpeg call with the inputs (clips with `-ss/-t` input seeking) → `trim/setpts/scale=1920:1080:force_original_aspect_ratio=increase,crop=1920:1080,fps=30,format=yuv420p` → subtitle-band cover → `ass=para_i.ass` → audio graph (narration + ducked source + BGM slice) → `-c:v h264_nvenc -preset p5 -rc vbr -cq 21 -g 60 -bf 2 -c:a aac -ar 48000 -ac 2`. Lock fps, timebase (`-video_track_timescale 30000`), SAR=1 and audio params so `-c copy` concat is seamless. Put BGM in a final audio-only remux pass if a continuous track across segments is needed: concat the video with `-c:v copy` and re-encode only the audio.
- Consumer NVIDIA cards historically limited concurrent NVENC sessions (raised in recent drivers). Run 2–3 segment renders in parallel and back off on encoder-session errors.
- **MoviePy v2:** a pure Python per-frame pipeline, much slower than an FFmpeg filtergraph for long renders. Only worth it for prototyping. **editly** (Node) and **MLT/melt** are viable but add runtimes. MLT's XML could double as a project-export format (Shotcut/Kdenlive) for manual editing, similar to NarratoAI's Jianying draft export.
- **9:16 reframe without Pyannote:** per shot, sample 3–5 frames → MediaPipe/YuNet face detection (CPU) → choose the crop center as the largest-face centroid (or the saliency/center fallback) → smooth with an EMA → `crop=ih*9/16:ih:x:0` with a per-shot constant x (simplest), or `sendcmd` for panning. Alternatively, use a blurred-background letterbox: `split → scale+boxblur background, overlay the fitted 16:9 foreground`.
- **ASS karaoke:** generate `{\k<centiseconds>}` per word from TTS word boundaries (Edge) or forced alignment, with styles matching the existing comic pipeline.

### Gaps
- I found no recent benchmark comparing MoviePy v2 vs FFmpeg render speed, and didn't fetch editly/MLT docs this session.
- The NVENC concurrent-session limits on current GeForce drivers weren't verified.

---

## 7. Cloud render APIs (Shotstack, Creatomate, JSON2Video) as optional integrations

### Takeaway
They're optional and only worth it as a "render in the cloud" button. Shotstack is the cheapest and simplest to price (per output minute, resolution-independent per its page). Creatomate prices by pixels × fps, so 1080p costs much more per minute. Local NVENC rendering is free and already capable, so these are low priority.

### Cited Findings
- **Shotstack** (read 2026-12-04): Pay-as-you-go **50 minutes for \$10** (\$0.20/min); Starter **250 min/month \$39**; Pro **750 min \$99**; Scale **2,000 min \$199**; Volume **10,000 min \$499**; "Start free with 10 credits"; above 10,000 min, contact sales. — [Shotstack pricing](https://shotstack.io/pricing/)
- **JSON2Video**: 1 credit = 1 second at any resolution. About \$0.41/min on prepaid packs, \$0.25/min on Professional (\$49.95 for 200 min/mo), \$0.20/min on Startup. — (secondary) [json2video.com](https://json2video.com/pricing/) / rendobar via search summary
- **Creatomate**: credits = `width × height × fps × seconds ÷ 100,000,000`, about 37–38 credits per minute of 1080p30. On the Essential plan (\$54 for 2,000 credits) that's ≈ \$1.01/min. — (secondary) [creatomate.com](https://creatomate.com/pricing) via search summary

### Inferences
- A 10-min 1080p recap would cost roughly \$1–2 on Shotstack versus \$0 locally. Cloud APIs also need the source clips uploaded (GBs), which is a poor fit for 30–60-min sources. Only pre-cut clips should be uploaded.

### Gaps
- I didn't fetch the JSON2Video or Creatomate vendor pages directly.

---

## 8. Music: royalty-free BGM sources/APIs, auto-ducking, beat sync

### Takeaway
Ship a small curated local BGM library (tagged by mood) and optionally integrate the Pixabay or Jamendo APIs. Duck with `sidechaincompress` keyed by narration. Beat-sync is optional: detect beats with librosa/madmom and snap cut points within ±150 ms when this doesn't break the narration fit.

### Cited Findings
- Pixabay Music is under the Pixabay Content License (commercial use, no attribution). Occasional Content ID false claims are possible, and Pixabay provides license certificates for disputes. — (secondary) search summary citing [pixabay.com/service/license-summary](https://pixabay.com/service/license-summary/)
- Jamendo offers a REST API (v3.0). Free-catalog CC tracks often carry NC clauses, and commercial sync licensing is a separate paid product (Jamendo Licensing). — (secondary) [Jamendo developer API](https://developer.jamendo.com/v3.0) via search summary
- Free Music Archive tracks use per-track CC licenses (CC0/BY/BY-SA/BY-NC/ND), and NC/ND tracks aren't safe for monetized or edited use. — (secondary) search summary
- ElevenLabs Music generation costs **\$0.15 per minute**, with a "5 minute duration limit" and "commercial use licensing". — [ElevenLabs API pricing](https://elevenlabs.io/pricing/api)
- FFmpeg ducking via `sidechaincompress` (see §3). — [FFmpeg docs](https://ffmpeg.org/ffmpeg-filters.html#sidechaincompress)

### Inferences
- **Auto-ducking parameters to start with:** `threshold=0.05–0.1, ratio=6–8, attack=20–50 ms, release=300–600 ms`, BGM base level −18 to −22 dB relative to narration, and original-audio bed −12 to −15 dB under narration.
- **Beat sync:** compute the beat grid of the BGM (librosa `beat_track`). When choosing shot boundaries inside a paragraph (§3 fill), prefer boundaries within ±150 ms of a beat. Start each BGM track on the first paragraph, and crossfade (`acrossfade=d=2`) at mood changes the LLM emits per paragraph.
- Store license metadata (source, URL, license, attribution text) per track and auto-append attribution to the YouTube description when required.

### Gaps
- The Pixabay API's audio/music endpoint availability and Jamendo commercial terms weren't verified on vendor pages this session.
- No reference beat-sync implementation for narration-driven edits was found.
