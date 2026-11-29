ALTER TABLE chapters ADD COLUMN story_revision INTEGER NOT NULL DEFAULT 0;
ALTER TABLE chapters ADD COLUMN script_story_revision INTEGER NOT NULL DEFAULT 0;

-- Keep source images/panels and explicit user corrections when AI skips non-story visuals.
CREATE TABLE visual_decisions (
    visual_id TEXT PRIMARY KEY,
    chapter_id TEXT NOT NULL REFERENCES chapters(id) ON DELETE CASCADE,
    page_id TEXT NOT NULL REFERENCES pages(id) ON DELETE CASCADE,
    panel_id TEXT REFERENCES panels(id) ON DELETE CASCADE,
    excluded INTEGER NOT NULL CHECK (excluded IN (0, 1)),
    manual INTEGER NOT NULL DEFAULT 0 CHECK (manual IN (0, 1)),
    reason TEXT NOT NULL DEFAULT ''
);
CREATE INDEX idx_visual_decisions_chapter ON visual_decisions(chapter_id);
