-- Reordering, adding or replacing images also changes the source of a chapter summary.
CREATE TRIGGER memory_page_insert AFTER INSERT ON pages BEGIN
    UPDATE story_memories SET stale = 1 WHERE stale = 0 AND chapter_id IN (
        SELECT c.id FROM chapters c JOIN chapters source ON source.id = NEW.chapter_id
        WHERE c.series_id = source.series_id AND CAST(c.number AS REAL) >= CAST(source.number AS REAL));
    UPDATE series SET story_memory_revision = story_memory_revision + 1
    WHERE id = (SELECT series_id FROM chapters WHERE id = NEW.chapter_id);
END;
CREATE TRIGGER memory_page_update AFTER UPDATE OF idx, file, hash ON pages
WHEN OLD.idx IS NOT NEW.idx OR OLD.file IS NOT NEW.file OR OLD.hash IS NOT NEW.hash BEGIN
    UPDATE story_memories SET stale = 1 WHERE stale = 0 AND chapter_id IN (
        SELECT c.id FROM chapters c JOIN chapters source ON source.id = NEW.chapter_id
        WHERE c.series_id = source.series_id AND CAST(c.number AS REAL) >= CAST(source.number AS REAL));
    UPDATE series SET story_memory_revision = story_memory_revision + 1
    WHERE id = (SELECT series_id FROM chapters WHERE id = NEW.chapter_id);
END;
CREATE TRIGGER memory_panel_insert AFTER INSERT ON panels BEGIN
    UPDATE story_memories SET stale = 1 WHERE stale = 0 AND chapter_id IN (
        SELECT c.id FROM chapters c JOIN pages p ON p.id = NEW.page_id JOIN chapters source ON source.id = p.chapter_id
        WHERE c.series_id = source.series_id AND CAST(c.number AS REAL) >= CAST(source.number AS REAL));
    UPDATE series SET story_memory_revision = story_memory_revision + 1
    WHERE id = (SELECT c.series_id FROM chapters c JOIN pages p ON p.chapter_id = c.id WHERE p.id = NEW.page_id);
END;
CREATE TRIGGER memory_panel_update AFTER UPDATE OF idx, bbox_json ON panels
WHEN OLD.idx IS NOT NEW.idx OR OLD.bbox_json IS NOT NEW.bbox_json BEGIN
    UPDATE story_memories SET stale = 1 WHERE stale = 0 AND chapter_id IN (
        SELECT c.id FROM chapters c JOIN pages p ON p.id = NEW.page_id JOIN chapters source ON source.id = p.chapter_id
        WHERE c.series_id = source.series_id AND CAST(c.number AS REAL) >= CAST(source.number AS REAL));
    UPDATE series SET story_memory_revision = story_memory_revision + 1
    WHERE id = (SELECT c.series_id FROM chapters c JOIN pages p ON p.chapter_id = c.id WHERE p.id = NEW.page_id);
END;
CREATE TRIGGER memory_panel_delete BEFORE DELETE ON panels BEGIN
    UPDATE story_memories SET stale = 1 WHERE stale = 0 AND chapter_id IN (
        SELECT c.id FROM chapters c JOIN pages p ON p.id = OLD.page_id JOIN chapters source ON source.id = p.chapter_id
        WHERE c.series_id = source.series_id AND CAST(c.number AS REAL) >= CAST(source.number AS REAL));
    UPDATE series SET story_memory_revision = story_memory_revision + 1
    WHERE id = (SELECT c.series_id FROM chapters c JOIN pages p ON p.chapter_id = c.id WHERE p.id = OLD.page_id);
END;
-- Concurrent profile/setting edits invalidate the generation's revision guard. Audio-only
-- changes do not discard an approved memory, and generated facts never modify these fields.
CREATE TRIGGER memory_character_update AFTER UPDATE OF name, aliases_json, description, profile_json ON characters
WHEN OLD.name IS NOT NEW.name OR OLD.aliases_json IS NOT NEW.aliases_json OR OLD.description IS NOT NEW.description OR OLD.profile_json IS NOT NEW.profile_json BEGIN
    UPDATE series SET story_memory_revision = story_memory_revision + 1 WHERE id = NEW.series_id;
END;
CREATE TRIGGER memory_character_insert AFTER INSERT ON characters BEGIN
    UPDATE series SET story_memory_revision = story_memory_revision + 1 WHERE id = NEW.series_id;
END;
CREATE TRIGGER memory_character_delete BEFORE DELETE ON characters BEGIN
    UPDATE series SET story_memory_revision = story_memory_revision + 1 WHERE id = OLD.series_id;
END;
CREATE TRIGGER memory_series_context AFTER UPDATE OF glossary_json, project_settings_json ON series
WHEN OLD.glossary_json IS NOT NEW.glossary_json OR OLD.project_settings_json IS NOT NEW.project_settings_json BEGIN
    UPDATE series SET story_memory_revision = story_memory_revision + 1 WHERE id = NEW.id;
END;
