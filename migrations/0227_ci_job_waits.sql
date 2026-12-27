-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- How long the jobs of the last day waited for a runner, and what a runner
-- has worked on last.
CREATE INDEX ci_jobs_started ON ci_jobs (started_at) INCLUDE (repo_id, queued_at)
    WHERE started_at IS NOT NULL;
DROP INDEX ci_jobs_runner;
CREATE INDEX ci_jobs_runner ON ci_jobs (runner_id, started_at DESC) WHERE runner_id IS NOT NULL;

UPDATE schema_info SET version = 227;
