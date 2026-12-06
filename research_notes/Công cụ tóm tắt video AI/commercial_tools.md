# Commercial / SaaS tools that turn long videos into recap/summary videos (state as of Dec 2026)

> Method note: research done 2026-12-04 via web search (grounded summaries; the search tool returned redirect links, so citations below give the resolved domain / canonical page of the source as listed by the search tool — exact deep-link pages were NOT fetched individually). Pricing numbers mostly come from third-party aggregators summarised by search and should be re-checked on the vendor pricing page before integration. Items flagged ⚠️ are lower-confidence.

---

## Q1. Which products do "AI movie/story recap" with narration (script → TTS → matched footage)?

### Takeaway
A real niche of "film recap agents" exists (Recapo.ai, Viralcade, NarratoAI open-source, Chinese "AI解说大师"-type tools, CapCut/剪映 "AI文字成片/智能解说粗剪", Vietnamese NHQ Video Tools / DubLocal Studio). All share the same 5-stage pipeline — understand video → write commentary script → TTS → match original footage to narration → burn subtitles — which is exactly the pipeline the user's app already has for comics, minus the "video understanding + footage matching" step.

### Cited Findings
**Western SaaS recap tools**
- Recapo.ai ("Film Recap Agent"): analyses long videos (movies, documentaries), extracts plot points, writes commentary script, generates synced AI voiceover, assembles cut; also "long video to shorts" with smart framing + captions — [powerfulai.tools review of Recapo](https://powerfulai.tools) ; [recapo.ai](https://recapo.ai)
- Recapo imports by link from YouTube, TikTok, Bilibili, Douyin, Twitch, Google Drive, or local MP4/MOV/MKV; has a block/timeline workspace to edit script, trim, add B-roll; burned-in captions, subtitle translation, custom narration voice on higher tiers; integrates Kling/MiniMax video and Seedream/Nano Banana image models; auto-publish to YouTube — [gptzone.net](https://gptzone.net); [powerfulai.tools](https://powerfulai.tools)
- Recapo is also marketed in Vietnamese as able to batch-create review-phim videos from links (YouTube/TikTok/Bilibili) — [recapo.ai](https://recapo.ai) (via Vietnamese search)
- Recapo pricing ⚠️ (aggregators, inconsistent): Starter ~$19/mo (~2,500 credits, ~3 full films/mo, 720p), Basic ~$29/mo (~5,000 credits), Pro ~$39–59/mo (~15,000 credits, 1080p), Ultimate ~$89–129/mo (~40,000 credits, 4K); up to 30% off annually — [powerfulai.tools](https://powerfulai.tools); [toolin.ai](https://toolin.ai); [franklineh.com](https://franklineh.com)
- Viralcade "AI Movie Recap Script Writer & Maker": takes film script/subtitles, structures a narrative summary, generates voiceover, helps assemble video — [viralcade.com](https://viralcade.com)
- Recap-workflow description (draqee): 5 layers = script generation, AI voiceover, word-timed subtitles, footage assembly/highlight extraction aligned to story beats, 9:16/16:9 export — [draqee.com](https://draqee.com)
- FlexClip and Vidocu offer "paste link/upload → summarized video with narration and captions" — [flexclip.com](https://www.flexclip.com); [vidocu.ai](https://vidocu.ai)
- ChatCut Desktop: local transcription, SRT/TXT, local highlight extraction for heavy local files — [chatcut.io](https://chatcut.io)
- Anime/manhwa recap: ReelsMakerAI and MagicLight.AI turn multi-chapter manga/manhwa or anime arcs into hook-first recap scripts with AI voice + captions; VocalLab AI is used for narrator voice — [reelsmakerai.com](https://reelsmakerai.com); [magiclight.ai](https://magiclight.ai); [vocallab.ai](https://vocallab.ai)

**Open-source reference implementation (most relevant to copy)**
- NarratoAI (github.com/linyqh/NarratoAI): Python 3.12+, Streamlit WebUI; LLM via LiteLLM (OpenAI, DeepSeek, Claude, Gemini, Qwen…) analyses video and writes commentary; auto clip assembly matched to narration; TTS via Edge TTS, Azure, Tencent, Qwen TTS; subtitle generation + overlay; Docker images exist — [github.com/linyqh/NarratoAI](https://github.com/linyqh/NarratoAI)
- NarratoAI positions itself for repetitive film/short-drama recap workflows mapping story beats, script→voice→export — [narratoai.cn](https://narratoai.cn)
- Chinese write-ups describe NarratoAI-style tools using vision LLMs (DeepSeek, Gemini, Qwen-VL) to parse plot, relationships and highlights; open-source version cost = only LLM + TTS API calls ("几毛钱甚至几分钱一条") — [deepseek404.com](https://deepseek404.com); [smzdm.com](https://www.smzdm.com); [juejin.cn](https://juejin.cn) (Gemini API usage)

**Chinese commercial ("影视解说/一键成片")**
- 剪映 (Jianying/CapCut CN): "智能解说粗剪 / AI文字成片" — input or generate a commentary script, the app understands semantics and auto-matches clips from imported footage; dedicated 影视解说 voice styles (悬疑, 磁性男声…), speed/pause control, voice cloning; "成片助手" expands a movie title into a script and assembles video with subtitles/SFX — [jianying.com](https://www.jianying.com); [bilibili.com tutorial](https://www.bilibili.com); [sohu.com](https://www.sohu.com)
- Typical CN workflow: DeepSeek/ChatGPT/豆包 writes ~1500-char script → 剪映 TTS + auto subtitles → auto/semi-auto align original film clips → manual replacement of mismatched shots, transitions, filters, BGM — [bilibili.com](https://www.bilibili.com); [baidu.com](https://www.baidu.com); [sohu.com](https://www.sohu.com)
- "AI解说大师" (jieshuo.cn) and similar vertical tools: one-stop agent for film/short-drama 解说, auto script in styles (悬疑/搞笑/催泪/反转), hundreds–thousands of voices with emotion control, "原片匹配" (auto cut original clips to match each narration line, speed-adjust for sync), "爆款复刻" style transfer, multilingual for short-drama export; some add 去重 (anti-duplicate) transitions/filters — [jieshuo.cn](https://jieshuo.cn); [bilibili.com](https://www.bilibili.com); [cloud.tencent.com](https://cloud.tencent.com); [sohu.com](https://www.sohu.com)
- Pricing in CN market: open-source/self-hosted (pay only API); Taobao "影视解说神器包" bundles ¥十几–几十 one-off; SaaS = free trial + subscription/credits — [taobao.com](https://www.taobao.com); [smzdm.com](https://www.smzdm.com)
- Power users automate 剪映 with Python scripts / local "skills" + LLM for batch production — [douyin.com](https://www.douyin.com); [bilibili.com](https://www.bilibili.com)

**Vietnamese tools ("review phim AI")**
- NHQ Video Tools: popular in VN reup/review community; integrates ChatGPT/Claude/DeepSeek for translation, **character recognition to keep consistent Vietnamese pronouns (xưng hô)**, auto scene split, thousands of AI voices — [nhq.tools](https://nhq.tools)
- DubLocal Studio: extracts dialogue, AI-translates to Vietnamese, rewrites as narration, timestamped TTS, logo insertion, auto thumbnail — [dublocal.link](https://dublocal.link)
- Web tools: Addlivetag "AI Video Studio", DichTuDong.com — paste link → script, Vietnamese translation, TTS, word-level karaoke subtitles, vertical export; TTSForFree — SRT extraction → Gemini/GPT translation → timed dubbing — [addlivetag.com](https://addlivetag.com); [ttsforfree.com](https://ttsforfree.com); [ai-hay.vn](https://ai-hay.vn)
- Vietnamese TTS commonly used: FPT.AI Voicemaker (Bắc/Trung/Nam voices), CapCut TTS, ElevenLabs, Narakeet — [fpt.ai](https://fpt.ai)

### Inferences
- The differentiating hard part across all products is "原片匹配" (narration-line → source-shot alignment). Everyone else's narration/TTS/subtitle stack is commodity — the user already has it.
- NarratoAI is effectively an open-source version of the desired tab (Python, LLM+TTS+FFmpeg); its design is the closest blueprint and can be studied directly (check license before reusing code).
- Vietnamese tools emphasise pronoun consistency (xưng hô) via character recognition — a Vietnamese-specific quality issue worth building in (character glossary step).

### Gaps
- Mootion, Vidnoz, "ReelRecap", 一帧秒创, 闪剪 were not covered by search results in this pass — no verified data.
- No verified official pricing for Recapo/Viralcade/jieshuo.cn (aggregator numbers conflict).
- Whether any recap SaaS offers a public API: none found (Recapo, Viralcade, jieshuo show no API in results).

---

## Q2. Highlight/clip extraction tools (OpusClip, Vizard, etc.) — how do they choose segments?

### Takeaway
Clip tools are optimised for talking-head/podcast "shorts", not narrative recaps. OpusClip's ClipAnything is multimodal (visual frames, audio, faces, emotion peaks, natural-language prompt) and ranks clips with a 0–99 Virality Score (Hook, Flow, Value, Trend, Prompt relevance). They output many independent clips, not one coherent story.

### Cited Findings
- OpusClip ClipAnything analyses visual frames (objects, scenes, actions, on-screen text), audio sentiment/sound cues, facial expressions/body language, emotional peaks; accepts natural-language prompts ("clip all the goal celebrations") — [opus.pro](https://www.opus.pro/clipanything); [datastudios.org](https://www.datastudios.org)
- Virality Score 0–99 based on Hook, Flow, Value, Trend alignment, and Prompt relevance; results sorted by score — [opus.pro help](https://help.opus.pro)
- Older tools were transcript-only and failed on low-dialogue content (gaming, sports, vlogs) — [opus.pro](https://www.opus.pro/clipanything)
- Vizard: detects "viral moments", auto-reframes speaker to 9:16, captions in 30+ languages, brand templates, social scheduling — [vizard.ai](https://vizard.ai)
- Creators reportedly still review/tweak 60–80% of AI output — [datastudios.org](https://www.datastudios.org); [toolcrush.io](https://toolcrush.io)

### Inferences
- Virality-score clipping is the wrong objective for a recap: recap needs story coverage + chronological coherence, not isolated high-energy moments. Use LLM/VLM "story beat" selection instead, and borrow the Hook/Flow/Value rubric only for picking the opening hook shot.
- Prompted multimodal search ("find the scene where X betrays Y") is the useful idea to copy for narration→shot matching.

### Gaps
- Munch, Klap, Gling, Kapwing, VEED, Wisecut, Submagic segment-selection methods not verified in this pass.

---

## Q3. Text summarisation of videos as the "understanding" step

### Takeaway
NoteGPT/Eightify/Recapio are consumer extensions without a confirmed public developer API; for an app, calling Gemini directly (YouTube URL or File API, timestamped output) is the practical understanding step.

### Cited Findings
- NoteGPT: transcripts incl. AI transcription for videos without captions (up to 2 h), batch/playlist summarisation, file uploads up to 5 GB, TXT/SRT export, multi-LLM chat — [notegpt.io](https://notegpt.io); [Microsoft Edge add-on listing](https://microsoftedge.microsoft.com)
- Eightify: key-ideas TL;DR with timestamp jump links, comment analysis, 40+ languages; browser extension/iOS — [eightify.app](https://eightify.app)
- Recapio: channel digests, "AI brain" knowledge vault, chat with timestamp references — [recapio.com](https://recapio.com)
- These are primarily extensions/web apps, not standalone public developer APIs (per search summary) — [notegpt.io](https://notegpt.io); [recapio.com](https://recapio.com)
- Gemini API: public YouTube URLs can be passed directly as `file_data.file_uri` (must be public; typically 1 YouTube URL per request); Files API supports large files (2 GB free / up to 20 GB paid per search summary ⚠️) for 10 min–multi-hour videos; inline data only for small/short clips; can output timestamped event lists — [ai.google.dev video understanding docs](https://ai.google.dev/gemini-api/docs/video-understanding); [cloud.google.com Vertex docs](https://cloud.google.com/vertex-ai/generative-ai/docs/multimodal/video-understanding)

### Inferences
- For ~10 links × 30–60 min, per-video Gemini calls returning a JSON scene list with timestamps (scene description, characters, dialogue gist) then a second text-only LLM pass to merge into one storyline is the scalable pattern (avoids one 10-hour context).
- Transcript-only summarisers miss visual-only plot (anime fights, silent scenes) — multimodal is needed for scene matching.

### Gaps
- Exact current Gemini token/hour limits per model as of Dec 2026 not verified (check docs); Glasp not covered.

---

## Q4. Public APIs usable from a desktop app; pricing & limits

### Takeaway
Clip APIs (OpusClip, Vizard) bill ~1 credit = 1 source minute and are gated to paid plans; render APIs (Shotstack, Creatomate, JSON2Video) cost ~$0.05–0.84 per rendered minute; dubbing APIs (ElevenLabs, HeyGen) ~$0.33–2.20/min. None does "many videos → one narrated story recap" as a single API call — the user's local FFmpeg pipeline is cheaper and more flexible for rendering.

### Cited Findings
**OpusClip API**
- Endpoint `POST https://api.opus.pro/api/clip-projects`, Bearer token from dashboard — [opus.pro API docs](https://www.opus.pro/api)
- 1 credit = 1 minute of source video; billed on source length (60-min video = 60 credits) — [opus.pro](https://www.opus.pro/pricing); [activepieces.com](https://www.activepieces.com)
- API access: "limited" on Pro ($29/mo or $14.50/mo annual, 300 credits/mo); Business = custom — [opus.pro pricing](https://www.opus.pro/pricing); [enrichlabs.ai](https://enrichlabs.ai)
- Limits ⚠️ (third-party): ~30 req/min per key, ~4 concurrent projects (429 beyond), ~900 credits/mo API cap on standard tiers — [valmera.io](https://valmera.io)

**Vizard API**
- No separate API fee; included in Creator/Business plans; 1 credit = 1 source minute; Free 60 credits/mo (720p, watermark); Creator from ~$29/mo (~$14.50 annual); >10,000 min/mo → sales — [vizard.ai API](https://vizard.ai/api); [layer3labs.io](https://layer3labs.io); [usefastlane.ai](https://usefastlane.ai)
- Limits: up to 600 min per file, 10 GB (up to 30 GB on some tiers ⚠️), up to 4K; API projects appear in web dashboard — [docs.vizard.ai](https://docs.vizard.ai); [anygen.io](https://anygen.io)

**Render APIs**
- Shotstack: billed per rendered second, resolution-independent; PAYG ~$0.20–0.30/min; Starter $39/mo for 250 min (~$0.156/min) down to ~$0.05/min at volume — [shotstack.io pricing](https://shotstack.io/pricing); [orshot.com](https://orshot.com)
- Creatomate: 1 credit per 100M pixels (W×H×FPS×s/1e8); ~14 credits/min at 720p25, ~37 credits/min at 1080p30; ≈$0.20–0.84/min at 1080p — [creatomate.com](https://creatomate.com/pricing); [rendobar.com](https://rendobar.com)
- JSON2Video: 1 credit = 1 rendered second; free 600 credits (watermark, 60 s cap); Professional ~$49.95/mo for 200 min (~$0.25/min); prepaid ~$0.41/min — [json2video.com pricing](https://json2video.com/pricing); [rendobar.com](https://rendobar.com)

**Dubbing / translation APIs**
- ElevenLabs Dubbing API: billed per source minute per target language; ~\$0.33/min (watermark), ~\$0.50/min (no watermark / Studio), ~\$2.20/min (v2 higher fidelity) ⚠️; Vietnamese `vi` supported — [elevenlabs.io API pricing](https://elevenlabs.io/pricing/api); [dasha.ai](https://dasha.ai)
- HeyGen Video Translate API: separate PAYG wallet; ~$0.57/min audio-only, ~$0.81/min standard lip-sync, ~$1.50/min precision ⚠️ — [endless.app](https://endless.app); [leadde.ai](https://leadde.ai)

**Editing / text-to-video APIs**
- Descript API: available to all paying users at no extra cost (draws on plan AI credits/media minutes); create projects, import/export media, trigger "Underlord" AI edits; CLI `@descript/platform-cli`, Zapier, MCP server — [descript.com](https://www.descript.com); [github.com (descript)](https://github.com)
- Pictory API: public REST; script/URL/PPT/audio → branded captioned video; storyboard, templates, voiceover, music, job status; API key `pictai_...` or OAuth2; MCP connector — [pictory.ai API](https://pictory.ai/api); [make.com](https://www.make.com)
- InVideo AI: no static API keys; workspace-signed user tokens, CLI and remote MCP (`mcp.invideo.io`) — [invideo.io](https://invideo.io)

### Inferences
- Cost example (10 × 45 min = 450 source min): OpusClip/Vizard ≈ 450 credits ≈ more than Pro's 300/mo — clip APIs become expensive for multi-video recaps and still don't produce narration.
- Render APIs add cloud upload of hours of footage + per-minute fees; local FFmpeg rendering (already in the app) dominates on cost/latency for a desktop app.
- Best "buy" components: Gemini (understanding), ElevenLabs/FPT.AI (Vietnamese TTS, optional). Everything else = build locally.

### Gaps
- Official OpusClip API rate limits/caps not confirmed from opus.pro itself.
- Descript/Pictory/InVideo per-minute API costs not found.

---

## Q5. Feature patterns in top products (multi-video merge, duration control, voice, subtitles, aspect ratio, scene matching, hardsub removal, repetition)

### Takeaway
Multi-video → one recap is mostly done via LLM script merging + manual/semi-auto assembly; dedicated products support batch queues but rarely true multi-source single-story recap. Scene-to-narration matching ("原片匹配") and hardsub removal (OCR + LaMa inpainting, crop, or blur) are the key technical features to copy.

### Cited Findings
- Multi-video: Recapo supports queues/batch and multiple long-form sources (or splitting into series), limited by credits — [powerfulai.tools](https://powerfulai.tools); NoteGPT batch/playlist summarisation — [notegpt.io](https://notegpt.io)
- Common anime multi-episode recap workflow: LLM gets synopses/transcripts of eps 1–4 → "cohesive 10-minute recap, cut filler, end on cliffhanger" → ElevenLabs voice → cut footage into 2–3 s beats synced to narration → word-highlighted captions — [vocallab.ai](https://vocallab.ai); [reelsmakerai.com](https://reelsmakerai.com)
- Target duration: CN workflow controls length via script length (e.g., "控制在1500字左右") — [bilibili.com](https://www.bilibili.com)
- Scene matching: AI解说大师-type tools cut original clips per narration line and speed-adjust so "what is said is on screen" — [bilibili.com](https://www.bilibili.com); 剪映 "智能解说粗剪" semantic auto-matching — [jianying.com](https://www.jianying.com)
- Known matching failure: pure AI output often has "画面与文案对不上" (picture doesn't match text), requiring manual shot replacement — [baidu.com](https://www.baidu.com); [sohu.com](https://www.sohu.com)
- Voice: emotion presets (激动/平静/悲伤/悬疑), auto speed/pause by context — [bilibili.com](https://www.bilibili.com); 影视解说 voice presets in 剪映 — [jianying.com](https://www.jianying.com)
- Subtitles: word-timed / karaoke burned captions are standard — [draqee.com](https://draqee.com); [addlivetag.com](https://addlivetag.com)
- Aspect ratio: 9:16 and 16:9 export; Vizard auto-reframes active speaker to 9:16 — [draqee.com](https://draqee.com); [vizard.ai](https://vizard.ai)
- Hardsub removal options: CapCut AI remove (may be clip-length limited, artifacts on complex backgrounds), crop/zoom bottom 10–15%, mask/blur; AI inpainting tools (HitPaw Edimakor, Topview, Weydub, HeadSwap); open-source "Video Subtitle Remover" (OCR detection + LaMa inpainting, local Python) — [capcut.com](https://www.capcut.com); [topview.ai](https://www.topview.ai); [weydub.com](https://weydub.com); [newface.ai](https://newface.ai); open-source repo: [github.com/YaoFANGUK/video-subtitle-remover](https://github.com/YaoFANGUK/video-subtitle-remover)
- Anti-repetition / "去重": CN tools add transitions, filters, zoom, flips to pass originality review — [jieshuo.cn](https://jieshuo.cn); [taobao.com](https://www.taobao.com); VN advice: cut short clips, flip, transitions, own narration — [ai-hay.vn](https://ai-hay.vn)

### Inferences
- Copy: (1) per-video scene index with timestamps; (2) global storyline merge across videos with dedup of overlapping scenes (e.g., "previously on" recaps/openings repeated in each episode should be detected and skipped); (3) duration control = words-per-minute budget for Vietnamese TTS × target minutes; (4) per-sentence shot matching with speed/trim to TTS length; (5) optional hardsub removal (cheap: crop/blur box; quality: local OCR+LaMa — GPU heavy).
- Avoid the "picture doesn't match" complaint by having the LLM write narration *from* the scene index (each sentence carries scene IDs), rather than writing free text and matching afterwards.

### Gaps
- No product found that explicitly advertises "N links → one merged recap with target duration" as a single button with verified docs.
- No data on how products remove repeated OP/ED or "previously on" segments.

---

## Q6. Known weaknesses / complaints and platform risk

### Takeaway
Main complaints: clips out of context, too many mediocre outputs to review, virality scores feel random, picture/narration mismatch. The largest risk for recap output is YouTube's July 15, 2025 "Inauthentic Content" policy plus Reused Content and Content ID.

### Cited Findings
- Reddit (r/podcasting, r/NewTubers, r/opusclip…): OpusClip clips start mid-thought, drop setup, cut the explanation after a hook ("YOU SKIPPED THE EXPLANATION!") — [reddit.com](https://www.reddit.com/r/opusclip/)
- "30 clips to choose 2": reviewing dozens of mediocre clips takes nearly as long as manual cutting; "The editorial judgment doesn't go away, it just gets buried under a worse interface" — [reddit.com](https://www.reddit.com)
- Virality score optimises loud/high-energy fragments, misses quieter compelling moments — [reddit.com](https://www.reddit.com)
- Users treat clip tools as rough-draft generators and pre-plan clips with Claude/ChatGPT from transcripts — [reddit.com](https://www.reddit.com); [eesel.ai](https://www.eesel.ai)
- YouTube renamed "Repetitious content" to "Inauthentic content" in YPP on July 15, 2025, targeting mass-produced/templated content; AI tools not banned but robotic TTS + identical templates + plain plot summaries risk demonetisation; Reused Content requires significant original commentary/modification — [YouTube Help (YPP policies)](https://support.google.com/youtube/answer/1311392); [reddit.com](https://www.reddit.com/r/PartneredYoutube/); [miraflow.ai](https://miraflow.ai); [cliptude.com](https://cliptude.com)
- Recap tools explicitly say they do not guarantee immunity from Content ID/copyright strikes — [recapo.ai](https://recapo.ai)
- VN translation quality issue: AI mixes up Vietnamese pronouns across segments unless character recognition/prompting is used — [nhq.tools](https://nhq.tools)

### Inferences
- Do better by: (a) producing ONE coherent story with explicit setup→conflict→climax structure instead of many clips; (b) a review screen showing script + matched shots per sentence before render (cheap to fix mismatches); (c) a character glossary (names, xưng hô) shared across all 10 source videos; (d) varied templates/voices and an "add personal commentary" field to reduce inauthentic-content risk; (e) warn users about copyright.

### Gaps
- No verified quantitative review data (G2 ratings, etc.) for recap-specific tools; Product Hunt/G2 not reached in this pass.
- Vietnamese Facebook group sentiment not retrievable via search.
