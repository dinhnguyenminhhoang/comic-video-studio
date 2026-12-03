-- Resumable YouTube upload state and history for chapter Short clips.
CREATE TABLE short_uploads (
    id TEXT PRIMARY KEY,
    short_key TEXT NOT NULL,
    chapter_id TEXT NOT NULL REFERENCES chapters(id) ON DELETE CASCADE,
    clip_id TEXT NOT NULL,
    session_uri TEXT,
    bytes_sent INTEGER NOT NULL DEFAULT 0,
    video_id TEXT,
    status TEXT NOT NULL DEFAULT 'pending',
    file_fingerprint TEXT NOT NULL DEFAULT '',
    request_hash TEXT NOT NULL DEFAULT '',
    total_bytes INTEGER NOT NULL DEFAULT 0,
    channel_id TEXT NOT NULL DEFAULT '',
    title TEXT NOT NULL DEFAULT '',
    privacy TEXT NOT NULL DEFAULT '',
    thumbnail_set INTEGER NOT NULL DEFAULT 0 CHECK (thumbnail_set IN (0, 1)),
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX idx_short_uploads_key ON short_uploads (short_key);
CREATE INDEX idx_short_uploads_chapter ON short_uploads (chapter_id);
