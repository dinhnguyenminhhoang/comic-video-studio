CREATE TABLE drive_uploads (
    id TEXT PRIMARY KEY,
    chapter_id TEXT NOT NULL REFERENCES chapters(id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('video', 'short')),
    clip_id TEXT NOT NULL DEFAULT '',
    local_path TEXT NOT NULL,
    srt_local_path TEXT,
    file_size INTEGER NOT NULL DEFAULT 0,
    file_mtime INTEGER NOT NULL DEFAULT 0,
    drive_file_id TEXT NOT NULL,
    drive_folder_id TEXT NOT NULL DEFAULT '',
    web_view_link TEXT NOT NULL,
    srt_file_id TEXT,
    srt_web_view_link TEXT,
    remote_name TEXT NOT NULL DEFAULT '',
    local_deleted_at TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX idx_drive_uploads_chapter ON drive_uploads (chapter_id);
CREATE INDEX idx_drive_uploads_kind ON drive_uploads (kind, chapter_id);
