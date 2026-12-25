-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Jobs with a concurrency group wait until it's their turn.
ALTER TABLE ci_jobs
    ADD COLUMN cancel_in_progress bool NOT NULL DEFAULT false,
    DROP CONSTRAINT ci_jobs_state_check,
    ADD CONSTRAINT ci_jobs_state_check CHECK (state IN (
        'waiting', 'queued', 'running', 'success', 'failure', 'cancelled', 'error'
    ));
CREATE INDEX ci_jobs_group ON ci_jobs (repo_id, concurrency_group)
    WHERE concurrency_group IS NOT NULL AND finished_at IS NULL;

-- Trusted and external runs have groups of their own, also if these have
-- the same name.
DROP INDEX workflow_runs_group;
CREATE UNIQUE INDEX workflow_runs_group
    ON workflow_runs (repo_id, trust, concurrency_group, state)
    WHERE concurrency_group IS NOT NULL AND finished_at IS NULL;

UPDATE schema_info SET version = 205;
