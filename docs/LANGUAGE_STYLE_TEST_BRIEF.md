Repository: Rust + Tauri desktop app (current directory). Write and run tests for the "language style" feature (how the AI talks in Vietnamese). You own exactly ONE file: `crates/core/tests/language_style.rs` (new). Do NOT edit any product code, other tests, Cargo.toml or migrations. If a test exposes a product defect, keep the test honest (do not weaken it), leave it failing, and report the defect with file:line and the failing output.

Read first: `crates/core/src/language.rs`, `LanguageStyle` in `crates/core/src/models.rs`, `save_project` in `crates/core/src/project.rs`, `pronunciation_text` in `crates/core/src/tts.rs`, and `crates/core/tests/project_audio.rs` (fixture style: temp Workspace + SQLite; no paid APIs).

Rules: no network, no AI providers, no OS keyring, no FFmpeg or Python.

Acceptance criteria to prove:

1. Default style changes nothing: `is_active` is false; `instructions` is `None` and `system_prompt` returns the base text byte for byte for both tasks; `spoken_rules` returns exactly the user's rules; project settings JSON without "language" loads the default.
2. Each option alone (region, trend_slang, teencode, cheeky, profanity > 0, a phrase, an avoid word) makes the style active; a whitespace-only phrase or avoid text does not.
3. Instructions: each region and each profanity level 0–3 yields its own text; Translation says meaning must not change, Narration says `chapter_summary` stays neutral; with teencode on, swear abbreviations are offered only at profanity >= 2; with teencode off, the text asks for full words; custom phrases (with and without meaning) and the avoid list appear; the safety limits (no slurs, no sexual content, no real people, nothing vulgar aimed at children) are present for every active style.
4. Speech (`spoken_rules` fed into `pronunciation_text`): "ko đc vk" is expanded; "Ko" and "VL" are expanded; "Z", "NY", "DC", "50 kg" and words that merely contain an abbreviation (e.g. "kokoro") are unchanged; a user pronunciation rule wins over a built-in expansion; a character name or alias equal to an abbreviation is not replaced.
5. `save_project`: rejects profanity 4, more than 100 phrases, and over-long phrase, meaning or avoid text, changing nothing; persists a valid style. Switching the style between inactive and active clears existing segment audio; changing one active style into another, or saving unrelated settings (e.g. genre), keeps it.

Then run `cargo test --workspace --no-fail-fast` (cargo may be at `~/.cargo/bin`). Report: tests added, pass/fail counts for the whole workspace, and any product defects with details.
