Task: write and run tests for how this Rust workspace reads AI answers. Repository root is the current directory. Keep it focused and finish well within 25 minutes: write the file early, then extend it.

You own exactly ONE file: crates/core/tests/ai_answers.rs (new). Do not edit any other file; product code and resources/prompts are out of scope: report defects with file, line and reason. Never edit migrations/.

Code under test: crates/core/src/ai/shape.rs (fit_to_schema, instructions, correction, describe_problem), crates/core/src/ai/providers.rs (generate_validated_json, parse_json_lenient), and their use by ai::batch::generate_split and ai::pipeline (run_vision_scene_chapter, run_translate_chapter, run_generate_script_confirmed).

Background: a weak model behind a proxy that drops the JSON schema answered translation requests with a bare array. Serde reported "invalid type: map, expected a sequence". That text was sent back to the model, which then turned every object into an array.

Rules: fake LlmProvider or local mock HTTP servers only (see crates/core/tests/ai_batching.rs and retry_and_coverage.rs), temporary workspaces, no real API keys, hosts or Credential Manager, no new dependencies, wrap anything that could hang in tokio::time::timeout.

Acceptance criteria:
1. With the translation schema, these first answers are accepted in ONE request with every line intact: the correct shape; a bare array of 1 and of 3 entries; the answer inside an array; an object keyed by region_id, with and without the outer key; a single entry; an extra wrapper ({"items":[...]}, {"result":{"translations":[...]}}). The same works for `panels` with a vision schema. Enum values differing only in case or surrounding spaces are normalized.
2. These are still rejected: a list of IDs, an array of arrays, an ID-to-text object, an empty list, a bare `segments` array for the script schema (it would lose chapter_summary). No content is ever invented or dropped.
3. After a rejected first answer exactly one more request is sent. It contains the previous answer and the exact shape, and never serde wording such as "expected a sequence". A good second answer is used; a bad one gives an InvalidOutput error containing "JSON validation failed twice" and the start of the answer. A truncated answer is not retried unchanged.
4. The system prompt of every request with a schema ends with the shape, including the outer key, every field and the allowed enum values; a request without a schema is unchanged.
5. parse_json_lenient: prose before an array or an object, code fences and <think> blocks; text in square brackets before an object does not break the object.
6. Vision: missing or null characters, emotion or skip_reason on a story panel does not reject the page; a missing is_story does; an excluded panel without skip_reason is asked again.
7. Translate: an empty translation of a dialogue line is not accepted and does not erase an existing translation; an empty one for sfx, or for a line the user edited, is allowed.
8. An invalid answer whose text contains words such as "timeout" or "HTTP 500" is reported as a permanent failure and the job is not retried as a network error.

Run: cargo test -p pipeline-core --test ai_answers
Then: cargo test -p pipeline-core --lib --test ai_batching --test retry_and_coverage --test project_audio --test language_style --test story_memory --test custom_providers
Name each failure and say whether it is caused by this change, with the reason.
Finally rustfmt your test file. Report coverage per criterion, what is not covered and why, exact results and defects.
