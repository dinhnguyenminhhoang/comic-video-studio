-- Scheduled new-chapter checks per series and the end-to-end production queue.
CREATE TABLE series_triggers (
    series_id TEXT PRIMARY KEY REFERENCES series(id) ON DELETE CASCADE,
    enabled INTEGER NOT NULL DEFAULT 0 CHECK (enabled IN (0, 1)),
    mode TEXT NOT NULL DEFAULT 'list' CHECK (mode IN ('list', 'template')),
    source_url TEXT NOT NULL,
    link_filter TEXT NOT NULL DEFAULT '',
    image_filter TEXT NOT NULL DEFAULT '',
    min_dimension INTEGER NOT NULL DEFAULT 250,
    min_pages INTEGER NOT NULL DEFAULT 3,
    interval_minutes INTEGER NOT NULL DEFAULT 60,
    max_per_check INTEGER NOT NULL DEFAULT 3,
    auto_produce INTEGER NOT NULL DEFAULT 1 CHECK (auto_produce IN (0, 1)),
    last_chapter REAL,
    -- Set while a chapter is downloading, so an interrupted download is redone from scratch.
    pending_chapter TEXT,
    last_checked_at INTEGER,
    next_check_at INTEGER,
    last_result TEXT NOT NULL DEFAULT '',
    last_error TEXT
);

CREATE TABLE auto_runs (
    id TEXT PRIMARY KEY,
    chapter_id TEXT NOT NULL REFERENCES chapters(id) ON DELETE CASCADE,
    source TEXT NOT NULL CHECK (source IN ('quick', 'trigger')),
    status TEXT NOT NULL DEFAULT 'queued' CHECK (status IN ('queued', 'running', 'succeeded', 'failed', 'cancelled')),
    step TEXT NOT NULL DEFAULT '',
    detail TEXT NOT NULL DEFAULT '',
    confirm_overwrite INTEGER NOT NULL DEFAULT 0 CHECK (confirm_overwrite IN (0, 1)),
    error TEXT,
    warnings_json TEXT NOT NULL DEFAULT '[]',
    video_path TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    started_at TEXT,
    finished_at TEXT
);
-- A chapter is produced by at most one run at a time.
CREATE UNIQUE INDEX idx_auto_runs_active ON auto_runs(chapter_id) WHERE status IN ('queued', 'running');
