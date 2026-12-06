# Understanding half of a long-video recap pipeline: download → ASR → diarization → LLM summarization/script (as of Dec 2026)

> Sourcing note (researcher, 2026-12-04): Findings come from web-search grounding results gathered on 2026-12-04. The search tool returned redirect links, so the URLs below are the **canonical pages those results pointed to** (official docs, GitHub repos, arXiv papers) or the named secondary site. Prices change often. Re-check every price on the official pricing page before you hard-code it. Items that come only from aggregator or blog sites are marked "(secondary)".

## Download: yt-dlp, alternatives, getting transcripts without downloading, Gemini YouTube URL input

### Takeaway
yt-dlp is still the standard downloader. Since late 2025 it needs an external JavaScript runtime (Deno ≥ 2.3 by default) to solve YouTube challenges. It also needs cookies or a PO-token provider when YouTube flags the IP, and it must be updated often. For a desktop app on a home IP, bundle yt-dlp.exe and deno.exe, offer a "cookies from browser" option, and self-update with `-U`. Fetching only the transcript (youtube-transcript-api, or yt-dlp `--skip-download --write-subs`) is the cheapest first step. A Gemini YouTube URL input is limited to public videos, one video per request, and 8 h/day on the free tier.

### Cited Findings
- yt-dlp has deprecated its built-in Python JS interpreter for YouTube signature/`n` challenges. It now relies on EJS (`yt-dlp-ejs` challenge-solver scripts) plus an external runtime. **Deno ≥ 2.3.0 is the default and recommended runtime** because it runs sandboxed. Node.js, QuickJS and Bun are supported but are ignored unless enabled explicitly (`--js-runtimes node --remote-components ejs:github`). If no runtime is found, the error is "No supported JavaScript runtime could be found". — [yt-dlp EJS wiki](https://github.com/yt-dlp/yt-dlp/wiki/EJS); (secondary) [dev.to guide](https://dev.to)
- A PO token ("Proof of Origin") is needed for some clients/IPs, especially datacenter/VPS IPs. Without it, format URLs return 403. The usual fix is a PO-token provider plugin such as `bgutil-ytdlp-pot-provider`. — [yt-dlp PO Token Guide](https://github.com/yt-dlp/yt-dlp/wiki/PO-Token-Guide); [bgutil-ytdlp-pot-provider](https://github.com/Brainicism/bgutil-ytdlp-pot-provider)
- Cookies: `--cookies-from-browser chrome|firefox|edge` or `--cookies cookies.txt` (Netscape format). Gotcha: forcing `player_client=ios` silently drops cookies. Use web/mweb clients with cookies. Use a throwaway Google account, because automated mass downloading can get the account locked. — (secondary) [dev.to](https://dev.to), [tunelio.dev](https://tunelio.dev); [yt-dlp FAQ/wiki](https://github.com/yt-dlp/yt-dlp/wiki/FAQ)
- Rate limits reported in the yt-dlp wiki: guest sessions ≈ 300 videos/hour (~1,000 requests/h); logged-in ≈ 2,000 videos/hour (~4,000 requests/h). Mitigation: `--sleep-interval 5 --max-sleep-interval 10` (also `--sleep-requests`). — [yt-dlp Extractors wiki (YouTube section)](https://github.com/yt-dlp/yt-dlp/wiki/Extractors)
- Recommended checklist: `yt-dlp -U` to stay current, Deno on PATH, cookies, throttling, plus a PO-token provider when 403s persist. — [yt-dlp EJS wiki](https://github.com/yt-dlp/yt-dlp/wiki/EJS)
- youtube-transcript-api: supports `list(video_id)`, `find_transcript([...])`, `.translate('en')` and `.fetch()`, with a `ProxyConfig`/`WebshareProxyConfig` built in. Cloud/datacenter IPs regularly hit `RequestBlocked`/`IpBlocked`. Translation requests are blocked more aggressively. Cache results per video_id. — [youtube-transcript-api GitHub](https://github.com/jdepoix/youtube-transcript-api)
- Gemini API YouTube input: public videos only (no private or unlisted), **1 YouTube URL per request**, free tier capped at **8 hours of YouTube video per day**. Paid tier has no daily duration cap but is bounded by the context window. — [Gemini video understanding docs](https://ai.google.dev/gemini-api/docs/video-understanding); (secondary) apidog.io
- Gemini `videoMetadata` supports `start_offset`/`end_offset` (strings like `"1250s"`; only the clipped interval is billed) and a custom `fps` (default 1 fps, range up to 24). This works for YouTube URLs too. — [Gemini video understanding docs](https://ai.google.dev/gemini-api/docs/video-understanding)
- Legal: YouTube's ToS prohibit downloading unless YouTube shows a download button/link or you have written permission. Breaking the ToS is a contract issue (account termination), separate from copyright. yt-dlp itself is a dual-use tool. Fair use/fair dealing for commentary/recap is judged on the output, and Content ID can still flag re-uploads. — [YouTube Terms of Service](https://www.youtube.com/static?template=terms); (secondary) [tubearchiver.com](https://tubearchiver.com), [Law StackExchange](https://law.stackexchange.com)

### Inferences
- Desktop app on a residential IP: bundle `yt-dlp.exe` and `deno.exe` (or require Deno) in the app folder. Run `yt-dlp -U` (or download the latest GitHub release) on startup or weekly, because YouTube changes break old builds within weeks.
- Subtitle-first flow: `yt-dlp --skip-download --write-subs --write-auto-subs --sub-langs "vi,zh-Hans,zh-Hant,ko,ja,en" --sub-format "vtt/srt/best" -o ...`. If good human subtitles exist, skip ASR completely. Auto-subs are rough ASR without punctuation, so the LLM should treat them as noisy.
- Download audio only for ASR (`-f bestaudio -x --audio-format m4a` or opus). Download video only if visual analysis or editing is needed. That makes 10×60-min jobs much lighter.
- The app should show a ToS/copyright disclaimer and leave responsibility with the user. Recap channels depend on transformative commentary.

### Gaps
- Could not confirm the exact current yt-dlp release number or the date Deno became mandatory (believed to be ~Nov 2025). Check the GitHub releases page.
- No reliable data on Bilibili/Douyin/Youku-specific throttling for Chinese sources. yt-dlp supports these extractors, but cookie and geo issues weren't researched.

## Local ASR on a 4 GB GPU: accuracy, speed, VRAM, Windows pain points, licenses

### Takeaway
On 4 GB VRAM, **faster-whisper (CTranslate2) with large-v3-turbo or large-v3 in int8** is the safest general-purpose choice: ~3 GB VRAM for large-v3 int8, all five source languages, built-in Silero VAD. Language-specific upgrades: **PhoWhisper** for Vietnamese (VIVOS WER 4.67%), and **SenseVoice-Small / Paraformer** (FunASR) for Chinese (much faster, and lower CER than Whisper on Mandarin). **Qwen3-ASR (0.6B/1.7B, Apache-2.0)** is a strong new candidate covering vi/zh/ja/ko/en. NVIDIA Parakeet/Canary v2/v3 support only 25 European languages, so they don't fit this use case.

### Cited Findings
- faster-whisper large-v3 **int8** uses ~3.0–3.3 GB peak VRAM, versus ~10 GB for PyTorch FP16. Measured on an RTX 2080 Ti: ~2,953 MB with int8 and beam 5. RTF is ~0.05–0.15 on modern GPUs. It is ~4–6× faster than OpenAI's reference implementation, with negligible WER loss from int8. — [faster-whisper GitHub benchmarks](https://github.com/SYSTRAN/faster-whisper); (secondary) spheron.network, gigagpu.com
- large-v3-turbo prunes the decoder from 32 layers to 4. It is ~4–5× faster than large-v3, needs ~3.5 GB in FP16 (~6 GB for large-v3), and does **not** support the translate task. Reported FLEURS Vietnamese WER: ~6.4% (large-v3) vs ~7.6% (turbo), about +1.2 pp. Some languages (e.g., Cantonese) degrade more. — [openai/whisper-large-v3-turbo model card](https://huggingface.co/openai/whisper-large-v3-turbo); Vietnamese numbers are (secondary, Reddit, unverified)
- **PhoWhisper** (VinAI, ICLR 2024 Tiny Papers) fine-tunes Whisper on 844 h of Vietnamese speech covering regional accents. WER (%) on CMV-Vi / VIVOS / VLSP2020-T1 / VLSP2020-T2: tiny 19.05/10.41/20.74/49.85; base 16.19/8.46/19.70/43.01; small 11.08/6.33/15.93/32.96; medium 8.27/4.97/14.12/26.85; **large 8.14/4.67/13.75/26.68**. — [PhoWhisper GitHub](https://github.com/VinAIResearch/PhoWhisper); [arXiv 2406.02555](https://arxiv.org/abs/2406.02555)
- **SenseVoice-Small** (~234M parameters, non-autoregressive) is ~5–7× faster than Whisper-Small and ~15–17× faster than Whisper-Large. It covers Mandarin, Cantonese, English, Japanese and Korean, and also outputs emotion and audio-event tags (laughter, music, applause). FunASR models (SenseVoice, Paraformer-large) beat Whisper-large-v3 on Chinese CER. Paraformer is Mandarin-focused and comes with VAD, punctuation and timestamps in FunASR. — [SenseVoice GitHub](https://github.com/FunAudioLLM/SenseVoice); [FunAudioLLM paper arXiv 2407.04051](https://arxiv.org/abs/2407.04051); [FunASR GitHub](https://github.com/modelscope/FunASR)
- **Qwen3-ASR**: open-source 1.7B and 0.6B models under **Apache 2.0**, plus **Qwen3-ForcedAligner-0.6B** for timestamps. Supports 52 languages and dialects: 30 languages including **Vietnamese, Chinese, Japanese, Korean, English**, plus 22 Chinese dialects. The 1.7B is claimed to be near commercial-API quality and better than Whisper-large-v3 on English and Chinese. The 0.6B targets throughput. — [Qwen3-ASR GitHub](https://github.com/QwenLM/Qwen3-ASR); [HF model card](https://huggingface.co/Qwen/Qwen3-ASR-1.7B)
- NVIDIA **Parakeet-TDT-0.6B-v3** and **Canary-1B-v2** support the same **25 European languages** (bg, hr, cs, da, nl, en, et, fi, fr, de, el, hu, it, lv, lt, mt, pl, pt, ro, ru, sk, sl, es, sv, uk). No Vietnamese, Chinese, Japanese or Korean. — [nvidia/parakeet-tdt-0.6b-v3](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3); [nvidia/canary-1b-v2](https://huggingface.co/nvidia/canary-1b-v2)
- **WhisperX**: word-level timestamps via wav2vec2 forced alignment, plus pyannote diarization. Use `pyannote.audio ≥ 4.0` for the `speaker-diarization-community-1` pipeline, which is gated on HF and needs a token and acceptance of its terms. On low VRAM, use `--compute_type int8` and reduce `--batch_size` from 16 to 4 or 2. `--min_speakers/--max_speakers` help. Windows pitfalls: plain `pip install whisperx` can pull CPU-only torch, so install the CUDA torch wheel first; torch ≥ 2.6 `weights_only` pickle errors; HF symlink warnings (`HF_HUB_DISABLE_SYMLINKS_WARNING=1`). — [WhisperX GitHub](https://github.com/m-bain/whisperX); [pyannote/speaker-diarization-community-1](https://huggingface.co/pyannote/speaker-diarization-community-1)
- faster-whisper on Windows: CTranslate2 needs **CUDA 12 + cuBLAS + cuDNN 9** DLLs (common errors: `cublas64_12.dll not found`, `cudnn_ops64_9.dll`). Fixes: `pip install nvidia-cublas-cu12 nvidia-cudnn-cu12==9.*` and copy the DLLs next to ctranslate2 if they aren't found, or use Purfview's prebuilt DLL pack and `whisper-standalone-win` (faster-whisper-xxl exe). — [faster-whisper README](https://github.com/SYSTRAN/faster-whisper); [Purfview/whisper-standalone-win](https://github.com/Purfview/whisper-standalone-win)

### Inferences
- Recommended local default: faster-whisper `large-v3-turbo` int8_float16 (or `large-v3` int8 when accuracy matters) with `vad_filter=True`. Language routing: vi → PhoWhisper-medium/large (convert to CTranslate2 with `ct2-transformers-converter`; there are community CT2 conversions); zh/yue → SenseVoice-Small; ja/ko/en → Whisper turbo. Qwen3-ASR-0.6B/1.7B is worth a bake-off as a single model for all five languages (1.7B in bf16 is ~3.4 GB of weights, so 4 GB is tight and likely needs int8 or 0.6B). This is an estimate, not measured.
- On 4 GB, run ASR → unload → diarization → unload sequentially. Never keep Whisper and pyannote resident together.
- Speed estimate: at RTF 0.05–0.15 on a mid-range GPU, a 60-min file takes ~3–9 min with large-v3 int8 and roughly 1–3 min with turbo. A 4 GB laptop GPU (GTX 1650 / RTX 3050 class) will be at the slower end or worse. This should be measured.
- Diarization is often unnecessary for single-narrator story/audiobook videos. Make it optional, and use it for drama/anime with dialogue.

### Gaps
- No independent RTF/VRAM numbers for 4 GB cards specifically (GTX 1650, RTX 3050 Laptop). Benchmark in-app.
- No verified WER for Qwen3-ASR on Vietnamese (only claims plus community leaderboards), and no verified Japanese/Korean comparisons.
- Licenses not verified in this session (believed, check): Whisper and faster-whisper MIT; WhisperX BSD-2-Clause; pyannote community-1 CC-BY-4.0 (gated); PhoWhisper BSD-3-Clause; SenseVoice/FunASR model weights under a custom FunASR model license; Parakeet/Canary CC-BY-4.0.
- Distil-whisper: not researched. The distil-large-v3 models are English-only, so they're irrelevant for vi/zh/ja/ko (believed, verify).
- Vietnamese forced-alignment model used by WhisperX for `vi` was not verified.

## Cloud ASR: price per hour, Vietnamese support, timestamps, file limits

### Takeaway
Cloud ASR is cheap: about \$0.15–0.40 per audio hour for global APIs (AssemblyAI, gpt-4o-mini-transcribe, ElevenLabs Scribe, Deepgram, gpt-4o-transcribe), ~\$0.96/h for Google Chirp 3 at standard tier, and ~\$1.3–1.7/h for FPT.AI. **Feeding audio straight to Gemini** (32 tokens/s) costs ~\$0.12/h of input on Flash-class models, and the same call can also translate and summarize. OpenAI's 25 MB per-request limit forces chunking.

### Cited Findings
- OpenAI: **gpt-4o-transcribe ≈ \$0.006/min (\$0.36/h)**, **gpt-4o-mini-transcribe ≈ \$0.003/min (\$0.18/h)**. `gpt-4o-transcribe-diarize` returns speaker-labelled segments. Upload limit **25 MB per request** (mp3, mp4, mpeg, mpga, m4a, wav, webm). Larger files must be compressed or split. — [OpenAI speech-to-text guide](https://platform.openai.com/docs/guides/speech-to-text); [OpenAI pricing](https://openai.com/api/pricing/); (secondary) costgoat.com, cekura.ai
- Gemini audio understanding: **32 tokens per second** (1,920 tokens/min, 115,200 tokens/h). — [Gemini audio docs](https://ai.google.dev/gemini-api/docs/audio)
- Gemini pricing per 1M tokens. **Gemini 2.5 Flash**: text/image/video \$0.30, **audio \$1.00**, output \$2.50, cached audio \$0.10. **Gemini 3 Flash**: text/image/video \$0.50, **audio \$1.00**, output (incl. thinking) \$3.00, cache reads \$0.05 (text) / \$0.10 (audio). Live API audio is \$3.00/M. — [Gemini API pricing](https://ai.google.dev/gemini-api/docs/pricing); (secondary) aipricing.guru
- Deepgram Nova-3 pre-recorded: ~\$0.0043/min monolingual and ~\$0.0052/min multilingual on pay-as-you-go (≈ \$0.26–0.31/h). Streaming ~\$0.0077/min. Vietnamese is supported through the multilingual model. — [Deepgram pricing](https://deepgram.com/pricing); (secondary) sume.com, aimlapi.com
- AssemblyAI: Universal-2 **\$0.15/h**, higher-tier async models ~\$0.21/h, streaming \$0.30–0.45/h. Universal supports 99 languages including Vietnamese. — [AssemblyAI pricing](https://www.assemblyai.com/pricing)
- ElevenLabs Scribe v2: batch **\$0.22/h**, realtime \$0.39/h, keyterm prompting ~+\$0.05/h. 90+ languages. ElevenLabs puts Vietnamese in its "Excellent (≤5% WER)" tier. A FLEURS Vietnamese WER of ~3–3.5% is claimed. A Scribe v3 successor reportedly keeps the same pricing. — [ElevenLabs API pricing](https://elevenlabs.io/pricing/api); [ElevenLabs Speech-to-Text docs](https://elevenlabs.io/docs/capabilities/speech-to-text); price figures partly (secondary) developersdigest.tech. Vendor-reported WER, not independently verified.
- Google Cloud STT V2 / **Chirp 3**: \$0.016/min for 0–500k min/month (~\$0.96/h), with volume tiers down to \$0.004/min. **Dynamic Batch \$0.003/min**. vi-VN supported. Diarization only via `BatchRecognize`, with no extra surcharge. — [Google Cloud Speech-to-Text pricing](https://cloud.google.com/speech-to-text/pricing)
- FPT.AI STT packages: 60 min/year free trial; 2,000 min = 1,400,000 VND (~700 VND/min); 5,000 min = 3,100,000 VND (~620 VND/min); 10,000 min = 5,400,000 VND (~540 VND/min). Viettel AI and Zalo AI publish no self-serve per-minute prices; enterprise quotes on request. — [FPT.AI pricing](https://fpt.ai/pricing); [Viettel AI](https://viettelai.vn); [Zalo AI](https://zalo.ai)

### Inferences
- FPT.AI at 540–700 VND/min is about 32–42k VND/h (≈ US\$1.3–1.7/h at ~25k VND/USD). That's 5–10× more than global APIs that now handle Vietnamese well. Local Vietnamese vendors are mainly worth it for dialect-heavy content.
- For a translate-to-Vietnamese recap, "Gemini audio → timestamped transcript plus Vietnamese translation in one call" is attractive. 60 min ≈ 115k audio tokens ≈ \$0.115 input on 2.5 Flash or 3 Flash. Output of ~20–30k tokens ≈ \$0.05–0.09. The risk is that timestamp precision from LLM ASR is coarser than Whisper or forced alignment.
- When using OpenAI, chunk on VAD silences into pieces under 25 MB (e.g., 16 kHz mono opus/mp3 at 32–64 kbps keeps 60 min to ~15–30 MB, so 2 chunks), then offset the timestamps.

### Gaps
- Could not verify OpenAI's maximum audio duration per request for gpt-4o-transcribe (separate from the 25 MB limit), or whether gpt-4o-transcribe returns word/segment timestamps. whisper-1 supports `timestamp_granularities`. Believed: gpt-4o-transcribe has more limited timestamp support. Verify.
- No independent Vietnamese/Chinese WER comparison across cloud vendors from a neutral benchmark. Vendor claims only.
- Deepgram Vietnamese accuracy and whether Vietnamese is on Nova-3 vs Nova-2: unclear.
- Gemini 2.5 Flash-Lite / 3 Flash-Lite audio prices not captured.

## VAD, chunking, and hallucination mitigation for long audio

### Takeaway
For 30–60 min files, use Silero VAD gating (`vad_filter=True` in faster-whisper), `condition_on_previous_text=False`, temperature 0 or a limited fallback, a no-speech threshold, and a regex blocklist for stock hallucinations ("Thanks for watching", "Subtitles by…"). Music-heavy story videos (BGM under narration) are the main risk. Consider vocal separation (e.g., Demucs/UVR) before ASR when BGM is loud. That last point is an inference.

### Cited Findings
- Whisper's decoder is autoregressive. On silence or noise windows it emits high-prior training artifacts ("Thank you for watching", "Subtitles by…"). With `condition_on_previous_text=True` (the default), a glitch feeds into the next window and causes repetition loops. — (secondary) teqners.com, typilot.com; [openai/whisper discussions](https://github.com/openai/whisper/discussions)
- Fix stack: Silero VAD pre-filtering (`vad_filter=True`, e.g., `min_silence_duration_ms=500`) plus `condition_on_previous_text=False`. Optional extras: tune `no_speech_threshold` (default 0.6), avoid high fallback temperatures, add a post-filter blocklist. whisper.cpp equivalents: `--vad` and `-mc 0`. — [faster-whisper README (VAD filter)](https://github.com/SYSTRAN/faster-whisper); [Silero VAD](https://github.com/snakers4/silero-vad); (secondary) localaimaster.com
- WhisperX batched inference already uses VAD-cut segments (~30 s) and transcribes them in parallel. This is the basis of its speedup and reduces long-form drift. — [WhisperX GitHub / paper arXiv 2303.00747](https://arxiv.org/abs/2303.00747)

### Inferences
- Chunking: VAD segments merged into ≤30 s windows for Whisper. For cloud LLM ASR (Gemini), use 10–20 min chunks with ~5–10 s overlap and dedupe on overlap text, to limit drift and output-length truncation.
- Hallucination detectors worth implementing: a segment with compression ratio > 2.4 (Whisper's own heuristic), the same n-gram repeated ≥ 3 times, or text inside a VAD-silent region gets dropped or re-decoded.
- Keep segment-level `[start, end]` from ASR as the "ground-truth clock". All LLM outputs should reference segment IDs rather than invent timestamps.

### Gaps
- No quantitative study found of hallucination rates on Vietnamese or Chinese narration over BGM.
- Did not research Demucs/UVR or MDX vocal separation cost on 4 GB.

## LLM summarization methods for long transcripts and multi-episode story merging

### Takeaway
A single 60-min transcript (~15–40k tokens) fits easily in any modern long-context model. **Per-episode single-pass "beat extraction" with segment-ID timestamps** is therefore simplest and most faithful. Across ~10 episodes (~200–400k tokens), use **hierarchical merging** (episode beat sheets → arc summaries → final script), which has the best coherence in BooookScore, together with a **running character/entity registry** (an incremental-updating idea). Control length with a syllable budget (~180–220 Vietnamese syllables/min of TTS) plus a measure-and-revise loop. Chain-of-Density-style iterative rewriting helps pack information into a fixed length.

### Cited Findings
- **BooookScore** (Chang, Lo, Goyal, Iyyer; ICLR 2024) compares two workflows for book-length (>100k-token) summarization. **Hierarchical merging** (summarize chunks, recursively merge) gives more coherent summaries. **Incremental updating** (a running summary updated per chunk) keeps more detail but has more coherence errors. Error taxonomy covers omissions, abrupt transitions, irrelevant details, repetition, contradictions, unclear references/pronouns, chronology problems and hallucination-type errors. BooookScore = % of summary sentences with no coherence error, computed by an LLM judge that agrees well with humans. GPT-4 and Claude 2 scored highest; Mixtral was near GPT-3.5. — [arXiv 2310.00785](https://arxiv.org/abs/2310.00785); [GitHub lilakk/BooookScore](https://github.com/lilakk/BooookScore)
- **Chain of Density** (Adams, Fabbri, Ladhak, Lehman, Elhadad; 2023) iteratively rewrites a summary at **fixed length**, adding 1–3 missing salient entities per step. Humans preferred summaries denser than vanilla GPT-4 output but not the densest. The best spot is around steps 2–3; steps 4–5 become hard to read. — [arXiv 2309.04269](https://arxiv.org/abs/2309.04269); [ACL Anthology (NewSum 2023)](https://aclanthology.org/2023.newsum-1.7/)
- **NarrativeFactScore**: an "agent-as-a-judge" framework for long-narrative (>100k tokens) summarization. It builds a Character Knowledge Graph to check factual consistency of character relations and states. — [ACL Anthology (2025)](https://aclanthology.org) (search-reported; exact paper URL not resolved)
- **STAGE** benchmark: full-screenplay reasoning over hundreds of scenes in English and Chinese screenplays. **CML-Bench** scores screenplay generation on Dialogue Coherence, Character Consistency and Plot Reasonableness. Recent work moves from naive sliding windows to local-to-global aggregation and character-graph-backed agents to limit "character drift". — arXiv (search-reported; exact IDs not resolved)
- Detecting "previously on" recaps: recap audio differs per episode, so exact audio fingerprinting (Chromaprint) fails for recaps. It works for the recurring intro/OP. Practical systems combine trigger phrases in subtitles/ASR ("Previously on…", "上集回顾", "지난 이야기"), OCR and black-frame transitions. They also use the intro fingerprint to bound the search window, since recaps come before the intro. — [Jellyfin intro-skipper](https://github.com/intro-skipper/intro-skipper); (secondary) emby.media forum, kodi.tv forum
- Vietnamese speaking rate: natural speech ~5–5.25 syllables/s (~300 syllables/min). Audiobook and narration pace is ~170–220 "words" (syllables) per minute. About 200 syllables/min is a reasonable TTS budget default. EN→VI translation expands syllable count by ~20–30%. — (secondary, low-authority) orateapp.co, Reddit cross-linguistic info-rate discussion (citing Pellegrino et al. 2011), vnvoice.net

### Inferences
- **Suggested algorithm (per episode):**
  1. Build the ASR segments `[id, t0, t1, speaker, text]`.
  2. One LLM pass returns structured JSON: `scenes[] {id_range, t0, t1, location, characters[], summary, importance 1–5, is_recap/intro/outro/ad flag}`, plus a `characters[] {canonical_name, aliases (source script + romanization + Vietnamese Hán-Việt form), role}` glossary.
  3. Drop scenes flagged as recap, OP or sponsor.
- **Cross-episode (10 videos):** pass the cumulative character glossary into every episode prompt so names are canonical. This is incremental updating applied to entities only. Then merge hierarchically: (episode beat sheets) → arc-level outline → final narration script. Each beat keeps `source_episode, t0, t1`, so the editing stage can cut matching clips.
- **Dedup across episodes:** embed beats (any multilingual embedding model), mark near-duplicates (cos > ~0.85) between the end of episode N and the start of N+1 as recap. The LLM confirms.
- **Length control:** target_syllables = target_minutes × WPM_vi (e.g., 10 min × 190 ≈ 1,900 syllables). Allocate a budget per beat in proportion to importance. LLMs miss word counts, so count syllables in code (split on whitespace for Vietnamese), then ask the LLM to compress or expand specific beats. Repeat until within ±5%. Calibrate WPM against the actual Vietnamese TTS voice by synthesizing a sample and measuring seconds per syllable.
- **Evaluation:**
  - BooookScore-style coherence judge.
  - QA/fact checks against the transcript (NarrativeFactScore-like character-relation checks).
  - Coverage of importance ≥4 beats.
  - Name consistency (every name in the script exists in the glossary).
  - Duration error of the final TTS versus target.

### Gaps
- No peer-reviewed numbers for Vietnamese token counts per hour of speech across tokenizers. My 15–40k tokens/h estimate is an inference.
- Did not find a recent paper benchmarking single-pass long-context vs map-reduce specifically on 1M-context models for narrative video transcripts (e.g., lost-in-the-middle effects at 300k tokens). Needs testing.
- No authoritative Vietnamese TTS WPM study. The figures above come from low-authority sources.

## Multimodal understanding: Gemini video, GPT frames, local Qwen-VL on 4 GB

### Takeaway
Gemini is the only practical option for whole-hour video understanding. It samples at 1 fps by default, uses ~300 tokens/s at default resolution or ~100 tokens/s at low, and handles ~1 h (default) or ~3 h (low) per request in a 1M context. That costs roughly \$0.25–0.60 per hour of video on Flash-class pricing. Local VLMs on 4 GB (Qwen3-VL-2B GGUF) only suit short clips or keyframe captioning. Use visuals selectively, for low-dialogue scenes (anime action, silent montage).

### Cited Findings
- Gemini video tokens (1 fps): **low media resolution ≈ 66 tokens per frame**, so ~100 tokens/s total with 32 tokens/s audio. **Default/high ≈ 258 tokens per frame**, so ~300 tokens/s total. An "agentic" processing mode has variable token use. — [Gemini video understanding docs](https://ai.google.dev/gemini-api/docs/video-understanding); [Gemini media resolution docs](https://ai.google.dev/gemini-api/docs/media-resolution)
- Gemini models with a 1M-token context handle **~1 h of video at default resolution or ~3 h at low**. 2M-context models double that. File API uploads up to **2 GB** per file. Inline payloads should stay under ~100 MB. — [Gemini video understanding docs](https://ai.google.dev/gemini-api/docs/video-understanding); [Files API docs](https://ai.google.dev/gemini-api/docs/files)
- Custom `fps` (up to 24) and clipping via `start_offset/end_offset` let you spend more tokens only on key intervals. — [Gemini video understanding docs](https://ai.google.dev/gemini-api/docs/video-understanding)
- Local Qwen-VL on 4 GB: a 2B model at Q4_K_M (~1.3–1.6 GB) plus the mmproj (~0.5–1 GB) fits in ~3–3.5 GB. A 4B at Q4_K_M plus mmproj is ~3.8–4.2 GB and spills to CPU. Video frames inflate the KV cache, so on 4 GB use short clips (5–15 s), few frames, low resolution and `-c 4096`. Runs via llama.cpp `llama-mtmd-cli`/`llama-server` with `--mmproj`. — (secondary) [Qwen3-VL GGUF on HF](https://huggingface.co/Qwen), [llama.cpp multimodal docs](https://github.com/ggml-org/llama.cpp/blob/master/docs/multimodal.md), localllm.in

### Inferences
- Hybrid approach: ASR transcript as the backbone. Find low-dialogue gaps from VAD (e.g., >20 s without speech). Send only those intervals to Gemini at low resolution / 1 fps using `videoMetadata` offsets, or caption FFmpeg scene-change keyframes (`select='gt(scene,0.3)'`) locally with Qwen3-VL-2B. Merge the visual captions into the scene JSON.
- GPT-4o/4.1/5-class models accept image frames, not native video. You extract frames yourself, and cost scales with frames × image tokens. That makes them uneconomical for full hours compared with Gemini's ~66 tokens per frame at low resolution.
- 60 min at default resolution ≈ 3,600 × 258 ≈ 929k frame tokens plus 115k audio ≈ 1.04M, over the 1M context. So whole-hour Gemini video needs low resolution or a split into 2 requests.

### Gaps
- Did not verify current OpenAI image-token pricing per frame (GPT-4.1/GPT-5 vision) or any native video input on OpenAI models in late 2026.
- No measured benchmark of Qwen3-VL-2B/4B video QA quality or speed on a 4 GB GPU.
- Qwen2.5-VL-3B feasibility not separately checked.

## Cost estimates: 1×60 min and 10×60 min under several stacks

### Takeaway
Every stack is cheap at this scale: well under \$1 for one hour and under ~\$10 for ten hours, except frontier-LLM-heavy or Chirp/FPT stacks. The main cost driver is the choice of LLM tier for script writing, not ASR.

### Cited Findings
- Unit prices used: Gemini audio 32 tok/s; Gemini 3 Flash \$0.50/M text·video, \$1.00/M audio, \$3.00/M output; 2.5 Flash \$0.30/\$1.00/\$2.50 — [Gemini pricing](https://ai.google.dev/gemini-api/docs/pricing), [Gemini audio](https://ai.google.dev/gemini-api/docs/audio). gpt-4o-mini-transcribe \$0.18/h, gpt-4o-transcribe \$0.36/h — [OpenAI pricing](https://openai.com/api/pricing/). AssemblyAI \$0.15/h — [AssemblyAI pricing](https://www.assemblyai.com/pricing). ElevenLabs Scribe v2 \$0.22/h — [ElevenLabs pricing](https://elevenlabs.io/pricing/api). Deepgram ~\$0.26–0.31/h — [Deepgram pricing](https://deepgram.com/pricing). Chirp 3 \$0.96/h standard, \$0.18/h dynamic batch — [GCP STT pricing](https://cloud.google.com/speech-to-text/pricing). FPT.AI 540–700 VND/min — [FPT.AI pricing](https://fpt.ai/pricing). Gemini video ~100 tok/s low, ~300 tok/s default — [Gemini video docs](https://ai.google.dev/gemini-api/docs/video-understanding).

### Inferences
Assumptions (estimates, not measured):
- 60-min transcript with timestamps ≈ 30k input tokens per episode once prompt overhead is included.
- Per-episode beat-sheet output ≈ 5k tokens.
- Final script for a 10–15 min Vietnamese recap ≈ 2–3k syllables ≈ 5k tokens.
- 10-episode merge pass ≈ 60k input + 10k output.
- "Frontier tier" means a model at about \$3/M input and \$15/M output (Claude Sonnet / GPT-class). That price is an assumption to verify against current price lists.

| Stack | ASR cost 1×60 min | LLM cost 1×60 min | Total 1×60 | Total 10×60 (incl. merge) |
|---|---|---|---|---|
| A. Local faster-whisper/PhoWhisper/SenseVoice + Gemini 3 Flash script | \$0 (electricity) | 30k×\$0.5/M + 10k×\$3/M ≈ \$0.045 | ≈ \$0.05 | ≈ \$0.45 + merge (60k×0.5 + 10k×3)/1M ≈ \$0.06 → **≈ \$0.5** |
| B. Local ASR + frontier-tier LLM (\$3/\$15) | \$0 | 30k×3/M + 10k×15/M ≈ \$0.24 | ≈ \$0.24 | ≈ \$2.4 + merge ≈ \$0.33 → **≈ \$2.7** |
| C. gpt-4o-mini-transcribe + Gemini 3 Flash | \$0.18 | ≈ \$0.045 | ≈ \$0.23 | **≈ \$2.3** |
| D. ElevenLabs Scribe v2 / AssemblyAI + Gemini 3 Flash | \$0.15–0.22 | ≈ \$0.045 | ≈ \$0.20–0.27 | **≈ \$2.0–2.7** |
| E. Gemini audio-in (transcribe+translate+beats in one call, 3 Flash) | 115k×\$1/M ≈ \$0.115 in + ~25k×\$3/M ≈ \$0.075 out | (+ script pass ≈ \$0.03) | ≈ \$0.22 | **≈ \$2.3** |
| F. Gemini full video, low res (audio+frames), 3 Flash | 237.6k frame tok×\$0.5/M ≈ \$0.12 + 115k audio×\$1/M ≈ \$0.115 + out ≈ \$0.08 | (+ script ≈ \$0.03) | ≈ \$0.35 | **≈ \$3.5** |
| G. Gemini full video, default res (split into 2 requests) | 929k×\$0.5/M ≈ \$0.46 + \$0.115 + out | | ≈ \$0.65 | **≈ \$6.5** |
| H. Google Chirp 3 (standard) + Flash | \$0.96 | \$0.045 | ≈ \$1.0 | **≈ \$10** |
| I. FPT.AI + Flash | ≈ 32–42k VND (≈ \$1.3–1.7) | \$0.045 | ≈ \$1.4–1.7 | **≈ \$14–17** |

- Free-tier note: Gemini YouTube URL input allows 8 h/day free, so 10×60 min may exceed one day's free quota. The paid tier removes the daily cap ([Gemini video docs](https://ai.google.dev/gemini-api/docs/video-understanding)).
- Context caching (Gemini cache reads \$0.05/M text, \$0.10/M audio) cuts costs when you run several prompts over the same episode, e.g., beat extraction, then character glossary, then QA checks.
- Recommendation: default to Stack A (local ASR, free and private) with an optional "cloud ASR" toggle (C/D) for weak GPUs. Use Stack F only for low-dialogue intervals, not whole episodes.

### Gaps
- Real token counts per hour for Vietnamese, Chinese, Japanese and Korean transcripts need measuring (tokenizer-dependent).
- Anthropic/OpenAI current flagship prices weren't fetched in this session. The frontier-tier \$3/\$15 assumption must be verified.
- Gemini thinking-token overhead on output (billed as output on 3 Flash) can increase LLM costs 1.5–3× depending on the thinking budget. Not quantified.
