-- Resumable YouTube upload state and history for merged chapter compilations.
CREATE TABLE compilation_uploads (
    id TEXT PRIMARY KEY,
    compilation_id TEXT NOT NULL REFERENCES compilations(id) ON DELETE CASCADE,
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
CREATE INDEX idx_compilation_uploads_compilation ON compilation_uploads (compilation_id);
