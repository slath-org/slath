-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Which runner has a job. Each time a runner gets it, that's a new task
-- with an ID and a token of its own, so that whoever had it before can
-- change nothing anymore.
ALTER TABLE ci_jobs
    ADD COLUMN attempt int NOT NULL DEFAULT 0,
    ADD COLUMN task_id uuid NULL UNIQUE,
    ADD COLUMN runner_id uuid NULL REFERENCES runners (id) ON DELETE SET NULL,
    ADD COLUMN token_hash bytea NULL UNIQUE,
    ADD COLUMN last_report_at timestamptz NULL;
-- In the order in which runners get the jobs of a repository.
DROP INDEX ci_jobs_queued;
CREATE INDEX ci_jobs_queued ON ci_jobs (repo_id, queued_at, position, id)
    WHERE state = 'queued';
CREATE INDEX ci_jobs_runner ON ci_jobs (runner_id) WHERE runner_id IS NOT NULL;

UPDATE schema_info SET version = 208;
