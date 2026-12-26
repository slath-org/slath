-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
-- A run can run again as a new attempt. A job that runs again gets a new
-- row, and the old one says which attempt replaced it; one that passed keeps
-- its row, which counts for later attempts too. So the newest attempt is all
-- rows that nothing has replaced.
ALTER TABLE workflow_runs
    -- The newest attempt; who started it, when, and with which jobs. The
    -- first one was started by what triggered the run.
    ADD COLUMN attempt int NOT NULL DEFAULT 1 CHECK (attempt > 0),
    ADD COLUMN attempt_by uuid NULL REFERENCES users (id) ON DELETE SET NULL,
    ADD COLUMN attempt_at timestamptz NULL,
    ADD COLUMN attempt_jobs text NULL CHECK (attempt_jobs IN ('all', 'failed'));

-- The attempts before the newest one.
CREATE TABLE workflow_run_attempts (
    run_id uuid NOT NULL REFERENCES workflow_runs (id) ON DELETE CASCADE,
    attempt int NOT NULL CHECK (attempt > 0),
    started_by uuid NULL REFERENCES users (id) ON DELETE SET NULL,
    jobs text NULL CHECK (jobs IN ('all', 'failed')),
    trust text NOT NULL CHECK (trust IN ('trusted', 'external')),
    state text NOT NULL CHECK (state IN ('success', 'failure', 'cancelled', 'error')),
    created_at timestamptz NOT NULL,
    started_at timestamptz NULL,
    finished_at timestamptz NOT NULL,
    PRIMARY KEY (run_id, attempt)
);

ALTER TABLE ci_jobs DROP CONSTRAINT ci_jobs_run_id_key_fkey;

ALTER TABLE workflow_jobs
    ADD COLUMN run_attempt int NOT NULL DEFAULT 1 CHECK (run_attempt > 0),
    ADD COLUMN replaced_in int NULL CHECK (replaced_in > run_attempt),
    DROP CONSTRAINT workflow_jobs_pkey,
    ADD PRIMARY KEY (run_id, key, run_attempt);
CREATE UNIQUE INDEX workflow_jobs_newest ON workflow_jobs (run_id, key) WHERE replaced_in IS NULL;

ALTER TABLE ci_jobs
    ADD COLUMN run_attempt int NOT NULL DEFAULT 1 CHECK (run_attempt > 0),
    ADD COLUMN replaced_in int NULL CHECK (replaced_in > run_attempt),
    ADD CONSTRAINT ci_jobs_file_job_fkey FOREIGN KEY (run_id, key, run_attempt)
        REFERENCES workflow_jobs (run_id, key, run_attempt) ON DELETE CASCADE,
    DROP CONSTRAINT ci_jobs_run_id_key_position_key,
    DROP CONSTRAINT ci_jobs_run_id_name_key,
    DROP CONSTRAINT ci_jobs_run_id_context_key,
    ADD UNIQUE (run_id, key, position, run_attempt);
CREATE UNIQUE INDEX ci_jobs_newest_name ON ci_jobs (run_id, name) WHERE replaced_in IS NULL;
CREATE UNIQUE INDEX ci_jobs_newest_context ON ci_jobs (run_id, context) WHERE replaced_in IS NULL;
-- For the checks of a commit: whether one of them took several attempts.
CREATE INDEX ci_jobs_replaced ON ci_jobs (run_id, context) WHERE replaced_in IS NOT NULL;

-- Of its job, so that a name is free again once its job is replaced.
ALTER TABLE ci_artifacts
    ADD COLUMN replaced_in int NULL,
    DROP CONSTRAINT ci_artifacts_run_id_name_key;
CREATE UNIQUE INDEX ci_artifacts_newest ON ci_artifacts (run_id, name) WHERE replaced_in IS NULL;

UPDATE schema_info SET version = 225;
