Repository: Rust + Tauri desktop app (current directory). Write and run tests for a new feature. You own exactly ONE file: `crates/core/tests/automation.rs` (new). Do NOT edit any product code, other tests, Cargo.toml or migrations. If a test exposes a product defect, keep the test honest (do not weaken it), leave it failing, and report the defect with file:line and the failing output.

Read first: `crates/core/src/trigger.rs`, `crates/core/src/automation.rs`, `migrations/0006_automation.sql`, `crates/core/src/web_import.rs`, and `crates/core/tests/project_audio.rs` (fixture style: temp Workspace + SQLite; no paid APIs).

Rules: no external network. For HTTP, start a tiny server on 127.0.0.1 with `tokio::net::TcpListener` inside the test (no new dependencies). Page images must be >= 1024 bytes, at least `min_dimension` on both sides and distinct from each other (use noisy pixel data). Never reach AI providers, the OS keyring, FFmpeg, Python or Google Drive: only exercise automation failures that happen before those (chapter with no pages; chapter with pages but default settings with empty model names).

Acceptance criteria to prove:

A. `extract_chapter_links`: ignores links to other series / other hosts without a link filter; honours the link filter; ignores links inside HTML comments and `<script>`; reads "Chương 12" also when written with numeric HTML entities; URL `chuong-12-5` => 12.5; `/chap-12/123456` => 12; `?episode_no=7` => 7; `/series-slug/9` => 9; CJK forms like 第3话 and 4화; a series URL ending in a numeric id or `.html` still matches chapter links without that suffix; result is sorted ascending and de-duplicated by number (first link wins). `format_chapter_number(12.0)` = "12", `(12.5)` = "12.5".

B. `save_trigger`: round-trips all fields; rejects a non-http URL, a template without `{n}`, interval < 5, max_per_check 0 or 11, negative last_chapter, unknown series. An enabled trigger is returned by `due_series` right away; a disabled one is not; after `check_series` an enabled one is no longer due.

C. `check_series`, list mode:
1. no local chapters and no last_chapter: records the latest number as last_chapter, imports nothing;
2. a later check imports only newer chapters in ascending order, at most max_per_check, advancing last_chapter; with auto_produce=true each gets exactly one queued run with source "trigger", with false none;
3. a chapter that already exists with pages is not re-downloaded and gets no run;
4. an image answering HTTP 500 => that chapter is removed completely (DB row and page files), last_chapter does not advance past the previous one, later chapters are not imported, the error is recorded in last_error and in the result (`check_series` returns Ok); when the server recovers the next check imports it with all pages in order;
5. fewer than min_pages behaves like a failure;
6. a 404 image does not block the import;
7. an interrupted download (set `series_triggers.pending_chapter` by SQL for a partially imported chapter whose only jobs are 'import') is discarded and downloaded again.

D. `check_series`, template mode: downloads consecutive chapters and stops without error at 404, at a redirect to another path, and at a page with fewer than min_pages images; with no last_chapter and no local chapters it reports an error.

E. Queue: `enqueue_run` twice for one chapter yields one run; the confirm flag applies to a queued run; an unknown chapter errors; `Automation::cancel_run` cancels a queued run and returns false for an unknown id; `recover_interrupted_runs` puts a 'running' run back to 'queued'; `Automation::run_next` returns false on an empty queue; for a chapter with no pages, and for a chapter with pages but no AI model configured, the run ends 'failed' with a non-empty error, no jobs are created, and the following queued run is still processed by the next `run_next`; `list_runs` returns newest first with chapter number and series name.

F. Settings: project settings JSON without "automation" loads default `AutomationSettings`; `save_project` rejects target_minutes 0, bgm_volume 2, logo_opacity 0 and persists valid automation settings.

Then run `cargo test --workspace` (cargo may be at `~/.cargo/bin`). Report: tests added, pass/fail counts for the whole workspace, and any product defects with details.
