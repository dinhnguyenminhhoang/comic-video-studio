-- Videos made of several chapters, made by hand or by a series' new-chapter check.
CREATE TABLE series_grouping (
    series_id TEXT PRIMARY KEY REFERENCES series(id) ON DELETE CASCADE,
    -- Chapters per video; 1 keeps one video per chapter.
    group_size INTEGER NOT NULL DEFAULT 1 CHECK (group_size BETWEEN 1 AND 50),
    range_start REAL,
    range_end REAL,
    merge_partial INTEGER NOT NULL DEFAULT 0 CHECK (merge_partial IN (0, 1))
);

CREATE TABLE compilations (
    id TEXT PRIMARY KEY,
    series_id TEXT NOT NULL REFERENCES series(id) ON DELETE CASCADE,
    source TEXT NOT NULL CHECK (source IN ('quick', 'trigger')),
    chapter_ids_json TEXT NOT NULL,
    from_number TEXT NOT NULL,
    to_number TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'waiting' CHECK (status IN ('waiting', 'merging', 'succeeded', 'blocked', 'cancelled')),
    -- Automatic retries used since the last success or manual retry.
    retries INTEGER NOT NULL DEFAULT 0,
    retryable INTEGER NOT NULL DEFAULT 1 CHECK (retryable IN (0, 1)),
    error TEXT,
    video_path TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    finished_at TEXT
);
CREATE INDEX idx_compilations_series ON compilations (series_id, status);
