-- State needed to resume a YouTube upload and to avoid publishing the same file twice.
-- status: uploading | finalizing | completed | expired | abandoned | unknown
ALTER TABLE uploads ADD COLUMN file_fingerprint TEXT NOT NULL DEFAULT '';
ALTER TABLE uploads ADD COLUMN request_hash TEXT NOT NULL DEFAULT '';
ALTER TABLE uploads ADD COLUMN total_bytes INTEGER NOT NULL DEFAULT 0;
ALTER TABLE uploads ADD COLUMN channel_id TEXT NOT NULL DEFAULT '';
ALTER TABLE uploads ADD COLUMN title TEXT NOT NULL DEFAULT '';
-- Privacy YouTube actually applied, which can differ from the requested one.
ALTER TABLE uploads ADD COLUMN privacy TEXT NOT NULL DEFAULT '';
ALTER TABLE uploads ADD COLUMN thumbnail_set INTEGER NOT NULL DEFAULT 0 CHECK (thumbnail_set IN (0, 1));
CREATE INDEX idx_uploads_chapter ON uploads (chapter_id);
