-- Separate GUI app vs CLI/Chat agent jobs and runs so concurrent usage and logs never collide.
ALTER TABLE jobs ADD COLUMN runner TEXT NOT NULL DEFAULT 'app' CHECK (runner IN ('app', 'agent'));
ALTER TABLE auto_runs ADD COLUMN runner TEXT NOT NULL DEFAULT 'app' CHECK (runner IN ('app', 'agent'));

CREATE INDEX IF NOT EXISTS idx_jobs_runner_created ON jobs (runner, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_auto_runs_runner ON auto_runs (runner, status);

UPDATE auto_runs
SET runner = 'agent'
WHERE EXISTS (SELECT 1 FROM settings s WHERE s.key = 'agent_run:' || auto_runs.id)
   OR COALESCE(error, '') LIKE '%Agent handoff pending:%';

UPDATE jobs
SET runner = 'agent'
WHERE COALESCE(error, '') LIKE '%Agent handoff pending:%';
