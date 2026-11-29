-- Narration length last used for a chapter, so that resuming it does not silently change it.
ALTER TABLE chapters ADD COLUMN target_minutes REAL;
