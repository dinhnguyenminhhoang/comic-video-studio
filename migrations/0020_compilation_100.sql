-- SQLite requires rebuilding the table to widen its CHECK constraint.
CREATE TABLE series_grouping_new (
    series_id TEXT PRIMARY KEY REFERENCES series(id) ON DELETE CASCADE,
    group_size INTEGER NOT NULL DEFAULT 1 CHECK (group_size BETWEEN 1 AND 100),
    range_start REAL,
    range_end REAL,
    merge_partial INTEGER NOT NULL DEFAULT 0 CHECK (merge_partial IN (0, 1))
);

INSERT INTO series_grouping_new (series_id, group_size, range_start, range_end, merge_partial)
SELECT series_id, group_size, range_start, range_end, merge_partial FROM series_grouping;
DROP TABLE series_grouping;
ALTER TABLE series_grouping_new RENAME TO series_grouping;
