Task: write and run integration tests for "AI Vision and translation together" in this Rust workspace. Repository root is the current directory.

You own exactly ONE file: crates/core/tests/vision_translate.rs (new). Do not edit any other file; product code is out of scope: report defects with file, line and reason. Never edit migrations/.

Code under test: ai::pipeline::run_vision_translate_chapter (and the unchanged behaviour of run_vision_scene_chapter and run_translate_chapter), the write transactions in db::apply_vision_dialogues, db::apply_ai_translations, story::save_visual_decisions and story_memory::invalidate_source.

Rules: reuse the mock provider style of crates/core/tests/ai_batching.rs; local mock servers only, temporary workspaces and databases (use a file database in WAL mode with 5 connections, as the app does, for concurrency cases), no real API keys, hosts or Credential Manager, no new dependencies, wrap everything that could hang in tokio::time::timeout.

Acceptance criteria:
1. A page's translation is requested only after that page's Vision results are saved, and before slower pages finish Vision. A page split into several Vision requests is translated only after all of them.
2. All pages end up analysed and translated; translation.json matches the database; downstream jobs are marked stale; the story memory update runs once.
3. With many pages and high api_concurrency on a file database there is no "database is locked" error, including pages that Vision excludes while others are being translated.
4. A page whose Vision request fails is not translated, other pages are, and the call returns an error; a translation failure on one page keeps the others and returns an error naming it. The call never hangs, also when Vision fails before any request.
5. Translation jobs made in a run are still `succeeded` afterwards even when a later page was excluded. Running MissingOnly again sends no new requests; a page re-analysed in that run is translated again; RunMode::All redoes everything.
6. Manual edits (text, translation, speaker, emotion) survive.
7. The separate Vision and translate calls behave as before.

Run: cargo test -p pipeline-core --test vision_translate, then cargo test -p pipeline-core --test ai_batching --test story_memory, and report each failure and whether it relates to this change.
Finally rustfmt your test file. Report coverage per criterion, what is not covered and why, exact results and defects.
