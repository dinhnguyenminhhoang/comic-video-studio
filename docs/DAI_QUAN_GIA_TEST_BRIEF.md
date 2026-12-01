Task: write and run tests for how this Rust workspace prepares the story "Đại quản gia làm ma hoàng" for publishing: the default YouTube title and tags of a chapter, the publish.json round-trip with Vietnamese text, and the chapter thumbnail defaults. Repository root is the current directory. Keep it focused and finish well within 25 minutes: write the file early, then extend it.

You own exactly ONE file: crates/core/tests/dai_quan_gia_story.rs (new). Do not edit any other file; product code and migrations/ are out of scope: report defects with file, line and reason.

Code under test:
- crates/core/src/youtube/mod.rs: fit_metadata, default_document, load_publish_document, save_publish_document, PublishDocument (defaults: private, made_for_kids None, contains_synthetic_media true). default_document is private: test it through load_publish_document when publish.json does not exist.
- crates/core/src/thumbnails.rs: the loader that builds ThumbnailEditor (title falls back to the series name cut to 120 chars; badge falls back to "CHƯƠNG {chapter number}"; a saved generated set is kept only when every source_id still exists among the current panels).

Read those sources to confirm the exact signatures and field names. For fixtures (temporary SQLite database, temporary workspace, series and chapter rows) copy the pattern from crates/core/tests/thumbnails.rs and crates/core/tests/youtube.rs; do not reuse their tests.

Background: the series is "Đại quản gia làm ma hoàng". The thumbnail title of the same series is uppercase: "ĐẠI QUẢN GIA LÀ MA HOÀNG: TRÙNG SINH VÀ BÁO THÙ". Vietnamese letters are multi-byte in UTF-8, so every length check must count characters or bytes correctly and must never split a character. YouTube limits: title 100 characters without < or >, description 5000 bytes, tags at most 500 in tags_length (separators counted, +2 for a tag containing a space).

Rules: no network, no real YouTube host, no Windows Credential Manager (never call publish_chapter, set_video_thumbnail, connect_youtube, save_youtube_client, disconnect_youtube or get_youtube_status), no real AI API, no new dependencies. Use temporary workspaces and remove them. Wrap anything that could hang in tokio::time::timeout.

Acceptance criteria:
1. Default metadata: for chapter 12 of "Đại quản gia làm ma hoàng" with no publish.json, load_publish_document returns title "Đại quản gia làm ma hoàng - Chương 12", tags exactly ["Đại quản gia làm ma hoàng"], privacy private, made_for_kids None, contains_synthetic_media true.
2. Decimal chapter number 12.5 gives a title that contains "Chương 12.5" as the code formats it (check the formatting in default_document and assert what it does).
3. fit_metadata title: a title over 100 characters is cut to at most 100 characters without splitting a Vietnamese character; < and > are removed; the uppercase thumbnail title "ĐẠI QUẢN GIA LÀ MA HOÀNG: TRÙNG SINH VÀ BÁO THÙ" is kept unchanged (colon allowed).
4. fit_metadata description: a Vietnamese description longer than 5000 bytes is cut to at most 5000 bytes, is valid UTF-8, and is a prefix of the original.
5. fit_metadata tags: a leading # is removed ("#Đại quản gia làm ma hoàng" becomes "Đại quản gia làm ma hoàng"), commas are removed, empty tags are dropped, duplicates are removed, and tags_length counts separators and the +2 for a tag with a space. Total tags_length is at most 500.
6. Save/load round-trip: save_publish_document with the default metadata, then load_publish_document returns identical title, description and tags; the file is written to the chapter's render directory as publish.json. Saving a title containing "<" is rejected. Saving the uppercase thumbnail title is accepted.
7. Corrupt publish.json: load_publish_document returns an error that names the file, and the file bytes are unchanged afterwards.
8. Thumbnail editor defaults: with no saved set, title equals the series name; for a series name longer than 120 characters the title is exactly its first 120 characters; badge is "CHƯƠNG 12" for chapter 12. A saved badge "CHƯƠNG 1–10" (en dash) is returned unchanged.
9. Stale selection: a saved set whose source_ids all exist among the current panels is returned as generated with the same source_ids; a saved set that references a missing panel gives generated None.

Run: cargo test -p pipeline-core --test dai_quan_gia_story
Then once: cargo test -p pipeline-core --test thumbnails (name each failure and say whether it relates to this story or to the change).
Finally rustfmt --edition 2024 crates/core/tests/dai_quan_gia_story.rs

Report: coverage per criterion, anything not covered and why, exact test results, defects found (file, line, reason). If a test shows a product defect, keep the test failing and describe the defect; if a test itself looks wrong, say so instead of rewriting the criterion.
