Task: write and run integration tests for "script and speech together" in this Rust workspace. Repository root is the current directory.

You own exactly ONE file: crates/core/tests/script_speech.rs (new). Do not edit any other file; product code is out of scope: report defects with file, line and reason. Never edit migrations/.

Code under test: flow::generate_script_with_speech (crates/core/src/flow.rs) and the write transaction in db::save_generated_script.

Rules: local mock AI server and fake speech backends or fake Python worker only (see crates/core/tests/ai_batching.rs, project_audio.rs, retry_and_coverage.rs), temporary workspaces, a file database in WAL mode with 5 connections for concurrency cases, no real API keys, hosts or Credential Manager, no new dependencies, wrap everything that could hang in tokio::time::timeout.

Acceptance criteria:
1. A segment of the first script part is spoken before the last script request is answered.
2. At the end every segment has audio made with the given TtsConfig, identical to what synthesize_segment_tts produces; script text and AI requests are identical to run_generate_script_confirmed.
3. Earlier segments are not spoken while the script is being written; after success those still silent are spoken; ones with audio are untouched. In RunMode::All and after a mode change, replaced segments leave no wrong audio.
4. A failing segment does not stop the script, is tried once more at the end, and leaves an error naming how many are silent; three failures in a row stop further attempts; an invalid TtsConfig fails before any AI request.
5. A script error is returned, the saved parts keep their audio, earlier segments are not spoken, and nothing hangs (also when the script fails before any request).
6. No "database is locked" with many segments and concurrent saves.
7. Dubbing mode ends with audio on every segment.

Run: cargo test -p pipeline-core --test script_speech, then cargo test -p pipeline-core --test ai_batching --test project_audio, and report each failure and whether it relates to this change.
Finally rustfmt your test file. Report coverage per criterion, what is not covered and why, exact results and defects.
