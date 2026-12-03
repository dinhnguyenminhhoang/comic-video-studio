ALTER TABLE auto_runs ADD COLUMN fresh_rebuild INTEGER NOT NULL DEFAULT 0 CHECK (fresh_rebuild IN (0, 1));
