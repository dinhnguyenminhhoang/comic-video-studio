Repository: Rust + Tauri desktop app (current directory). Write and run tests for the library management feature (overview, rename, delete). You own exactly ONE file: `crates/core/tests/library.rs` (new). Do NOT edit any product code, other tests, Cargo.toml or migrations. If a test exposes a product defect, keep the test honest (do not weaken it), leave it failing, and report the defect with file:line and the failing output.

Read first: `crates/core/src/library.rs`, the `Automation` methods `delete_series`, `delete_chapter`, `update_chapter` and `check_series` in `crates/core/src/automation.rs`, `delete_trigger` in `crates/core/src/trigger.rs`, `migrations/`, and `crates/core/tests/project_audio.rs` (fixture style: temp Workspace + SQLite).

Rules: no network, AI providers, OS keyring, FFmpeg or Python. Use only temporary workspaces; never the user's real workspace.

Acceptance criteria to prove (check database rows AND files on disk):

1. `series_overview`: per chapter counts of spoken lines (non-empty source text, not sfx) and translated ones, script segments and segments with audio, and video paths only when `final_1080p.mp4` / `preview_540p.mp4` exist; chapters of other series are excluded.
2. `delete_chapter`: removes the chapter with its pages, panels, text, script, jobs and runs, and its folder; keeps other chapters, the series, characters and API cost rows; keeps a folder that another chapter also uses; refuses (changing nothing) when the chapter has a queued or running auto run, or a running job.
3. `delete_series`: removes the series, chapters, characters, trigger and the series folder; other series and their files stay; refuses (changing nothing) when any of its chapters is busy; unknown id errors.
4. `update_chapter`: title-only change moves nothing and works while busy; a new number moves the chapter folder and updates `pages.file`, `script_segments.audio_file`, `auto_runs.video_path` and the paths in `render/timeline.json` so that every referenced file exists and `timeline::validate_timeline_sources` still accepts the timeline; rejects empty number, a number without ASCII letters or digits, a number or folder name already used by another chapter, an existing target folder, a folder shared with another chapter, and a number change while busy; every rejection leaves database and files unchanged.
5. `delete_chapter_video`: deletes only the requested quality, keeps script/audio/timeline, clears the matching `auto_runs.video_path` only; errors when the file is missing or the chapter is busy.
6. `delete_finished_runs`: with an id deletes that finished run and errors for queued, running or unknown ids; without an id deletes all succeeded, failed and cancelled runs and keeps queued and running ones; chapters and files stay.
7. `delete_trigger` removes only that series' trigger and keeps its chapters.

Then run `cargo test --workspace --no-fail-fast` (cargo may be at `~/.cargo/bin`). Report: tests added, pass/fail counts for the whole workspace, and any product defects with details.
