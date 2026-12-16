CREATE TABLE chapter_novel_plots (
    chapter_id TEXT PRIMARY KEY REFERENCES chapters(id) ON DELETE CASCADE,
    plot TEXT NOT NULL CHECK(length(plot) BETWEEN 1 AND 4000)
);
