-- Facts are chapter-scoped. Never overwrite the global character/voice sheet with AI guesses.
ALTER TABLE series ADD COLUMN story_memory_revision INTEGER NOT NULL DEFAULT 0;
CREATE TABLE story_memories (
    chapter_id TEXT PRIMARY KEY REFERENCES chapters(id) ON DELETE CASCADE,
    document_json TEXT NOT NULL,
    input_hash TEXT NOT NULL DEFAULT '',
    edited INTEGER NOT NULL DEFAULT 0 CHECK (edited IN (0, 1)),
    stale INTEGER NOT NULL DEFAULT 0 CHECK (stale IN (0, 1)),
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE TABLE character_redirects (
    source_id TEXT PRIMARY KEY,
    target_id TEXT NOT NULL REFERENCES characters(id) ON DELETE CASCADE
);

CREATE TRIGGER memory_insert_epoch AFTER INSERT ON story_memories BEGIN
    UPDATE series SET story_memory_revision = story_memory_revision + 1
    WHERE id = (SELECT series_id FROM chapters WHERE id = NEW.chapter_id);
END;
CREATE TRIGGER memory_update_epoch AFTER UPDATE ON story_memories BEGIN
    UPDATE series SET story_memory_revision = story_memory_revision + 1
    WHERE id = (SELECT series_id FROM chapters WHERE id = NEW.chapter_id);
END;
CREATE TRIGGER memory_delete_epoch AFTER DELETE ON story_memories BEGIN
    UPDATE series SET story_memory_revision = story_memory_revision + 1
    WHERE id = (SELECT series_id FROM chapters WHERE id = OLD.chapter_id);
END;

-- CAST is used only for conservative invalidation. Retrieval validates finite numeric
-- chapter numbers in Rust and fails closed for nonnumeric numbers.
CREATE TRIGGER memory_text_update AFTER UPDATE OF src_text, translation, speaker_id, text_kind ON text_regions
WHEN OLD.src_text IS NOT NEW.src_text OR OLD.translation IS NOT NEW.translation
  OR OLD.speaker_id IS NOT NEW.speaker_id OR OLD.text_kind IS NOT NEW.text_kind BEGIN
    UPDATE story_memories SET stale = 1 WHERE stale = 0 AND chapter_id IN (
        SELECT c.id FROM chapters c JOIN pages p ON p.id = NEW.page_id
        JOIN chapters source ON source.id = p.chapter_id
        WHERE c.series_id = source.series_id AND CAST(c.number AS REAL) >= CAST(source.number AS REAL));
    UPDATE series SET story_memory_revision = story_memory_revision + 1
    WHERE id = (SELECT c.series_id FROM chapters c JOIN pages p ON p.chapter_id = c.id WHERE p.id = NEW.page_id);
END;
CREATE TRIGGER memory_text_insert AFTER INSERT ON text_regions BEGIN
    UPDATE story_memories SET stale = 1 WHERE stale = 0 AND chapter_id IN (
        SELECT c.id FROM chapters c JOIN pages p ON p.id = NEW.page_id
        JOIN chapters source ON source.id = p.chapter_id
        WHERE c.series_id = source.series_id AND CAST(c.number AS REAL) >= CAST(source.number AS REAL));
    UPDATE series SET story_memory_revision = story_memory_revision + 1
    WHERE id = (SELECT c.series_id FROM chapters c JOIN pages p ON p.chapter_id = c.id WHERE p.id = NEW.page_id);
END;
CREATE TRIGGER memory_text_delete BEFORE DELETE ON text_regions BEGIN
    UPDATE story_memories SET stale = 1 WHERE stale = 0 AND chapter_id IN (
        SELECT c.id FROM chapters c JOIN pages p ON p.id = OLD.page_id
        JOIN chapters source ON source.id = p.chapter_id
        WHERE c.series_id = source.series_id AND CAST(c.number AS REAL) >= CAST(source.number AS REAL));
    UPDATE series SET story_memory_revision = story_memory_revision + 1
    WHERE id = (SELECT c.series_id FROM chapters c JOIN pages p ON p.chapter_id = c.id WHERE p.id = OLD.page_id);
END;
CREATE TRIGGER memory_selection_update AFTER UPDATE OF story_revision ON chapters
WHEN OLD.story_revision != NEW.story_revision BEGIN
    UPDATE story_memories SET stale = 1 WHERE stale = 0 AND chapter_id IN (
        SELECT id FROM chapters WHERE series_id = NEW.series_id AND CAST(number AS REAL) >= CAST(NEW.number AS REAL));
    UPDATE series SET story_memory_revision = story_memory_revision + 1 WHERE id = NEW.series_id;
END;
CREATE TRIGGER memory_chapter_renumber AFTER UPDATE OF number ON chapters WHEN OLD.number != NEW.number BEGIN
    UPDATE story_memories SET stale = 1 WHERE stale = 0 AND chapter_id IN (SELECT id FROM chapters WHERE series_id = NEW.series_id);
    UPDATE series SET story_memory_revision = story_memory_revision + 1 WHERE id = NEW.series_id;
END;
CREATE TRIGGER memory_chapter_delete BEFORE DELETE ON chapters BEGIN
    UPDATE story_memories SET stale = 1 WHERE stale = 0 AND chapter_id IN (
        SELECT id FROM chapters WHERE series_id = OLD.series_id AND CAST(number AS REAL) >= CAST(OLD.number AS REAL));
    UPDATE series SET story_memory_revision = story_memory_revision + 1 WHERE id = OLD.series_id;
END;
CREATE TRIGGER memory_page_delete BEFORE DELETE ON pages BEGIN
    UPDATE story_memories SET stale = 1 WHERE stale = 0 AND chapter_id IN (
        SELECT c.id FROM chapters c JOIN chapters source ON source.id = OLD.chapter_id
        WHERE c.series_id = source.series_id AND CAST(c.number AS REAL) >= CAST(source.number AS REAL));
    UPDATE series SET story_memory_revision = story_memory_revision + 1
    WHERE id = (SELECT series_id FROM chapters WHERE id = OLD.chapter_id);
END;
