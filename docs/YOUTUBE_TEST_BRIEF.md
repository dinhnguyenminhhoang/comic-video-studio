Task: finish and run the integration tests of the YouTube publishing feature of this Rust workspace. Repository root is the current directory.

You own exactly ONE file: crates/core/tests/youtube.rs. Do not create or edit any other file. Product code is out of scope: if a test shows a defect, keep the test, leave it failing and describe the defect (file, line, why). Other people may be editing other parts of this repo (story memory); do not touch their files.

State: an earlier run timed out. The file already holds 24 tests aimed at criteria 1-7 below. It compiles (`cargo check -p pipeline-core --test youtube`, with unused-code warnings) but has NEVER been run. Review those tests, add the missing ones for criteria 8-10, then run everything. Keep the run short: do not rewrite what already proves its criterion.

Code under test: crates/core/src/youtube/{mod.rs,auth.rs,upload.rs}, migrations/0011_youtube_uploads.sql.

Rules:
- NEVER call publish_chapter, set_video_thumbnail, connect_youtube, save_youtube_client, disconnect_youtube or get_youtube_status: they read or write the user's real Windows Credential Manager. NEVER contact a real Google host. Point every URL in ApiConfig at a local mock server. No new dependencies.
- Use a small chunk_size, a 1 ms retry_delay and fake credentials. Remove temporary workspaces. Wrap anything that could hang in tokio::time::timeout.

Acceptance criteria:
1. fit_metadata: title has no < >, at most 100 chars (multi-byte safe); description at most 5000 BYTES cut on a char boundary; tags trimmed, leading # removed, commas removed, deduplicated, empty ones dropped, total tags_length at most 500. tags_length counts separators and +2 for a tag with a space.
2. Publish document: default is private, made_for_kids None, contains_synthetic_media true, title built from series name and chapter number; save/load round-trips through render/publish.json; saving rejects over-limit title/description/tags, angle brackets, a tag with a comma, a non-numeric category; a corrupted publish.json gives an error and is not overwritten.
3. Preconditions (no HTTP request): missing title, made_for_kids None, publish_at with non-private privacy, publish_at past or malformed, missing video, a running timeline_render job for the chapter.
4. Happy path: session start carries uploadType=resumable, part=snippet,status, notifySubscribers, X-Upload-Content-Length, bearer token, and JSON with title, categoryId, privacyStatus, selfDeclaredMadeForKids, containsSyntheticMedia, publishAt only when set; correct Content-Range and bytes; 308 continues from the server offset (also when less was stored than sent, and 308 without Range meaning 0); result links; uploads row completed with session_uri NULL; job succeeded; is_uploading false afterwards.
5. Retries: 500/503 and 429 with Retry-After 0 lead to a `bytes */total` query and resume without resending acknowledged bytes; repeated failures stop and leave a resumable row; 401 refreshes the token once and retries.
6. Resume: after a failed or cancelled upload, publishing again with the same file and metadata starts no new session, queries and continues, resumed == true. A query answering 200/201 records the video without resending (warning if metadata changed). Changed metadata with an incomplete session starts a new one. 404 on an 'uploading' session starts a new one.
7. Duplicates: same file again is refused before any session unless allow_duplicate. A finalizing session that is gone becomes 'unknown' and blocks unless allow_duplicate. Another channel never reuses a session; finalizing there requires allow_duplicate. Changed file content uploads normally. A second concurrent publish of a chapter is refused.
8. After upload: thumbnail POST to /thumbnails/set with videoId, uploadType=media, image/jpeg; a 403, a missing file or a file over 2 MB gives a warning while publish still succeeds; upload_thumbnail=false sends nothing; a returned privacyStatus differing from the requested one gives a warning; set_video_thumbnail_with works only for a video completed by that chapter.
9. Errors: 400 invalid_grant from the token endpoint fails with a message containing SESSION_EXPIRED_MESSAGE; quotaExceeded at session start fails the job with a quota message; error messages and jobs.error never contain the refresh token, access token or session URI.
10. youtube::auth::authorize: the consent URL has client_id, a 127.0.0.1 redirect_uri, response_type=code, both scopes, state, an S256 code_challenge matching the later code_verifier (check pkce_challenge with the RFC 7636 example), access_type=offline, prompt=consent; a wrong state or /favicon.ico gets 404 and the right redirect still succeeds; error=access_denied, a missing scope, a missing refresh_token or an empty channel list fail; cancelling returns promptly; success returns (refresh_token, channel).

Run: cargo test -p pipeline-core --test youtube
Then once: cargo test --workspace (name each failure and say whether it relates to YouTube publishing).
Finally: rustfmt --edition 2024 crates/core/tests/youtube.rs
Report: coverage per criterion, anything not covered and why, exact test results, defects found.
