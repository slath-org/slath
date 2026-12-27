-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- A job that shows whether a runner works, without a repository and without
-- a workflow file. Each runner has only its last one.
CREATE TABLE runner_tests (
    runner_id uuid PRIMARY KEY REFERENCES runners (id) ON DELETE CASCADE,
    state text NOT NULL DEFAULT 'queued'
        CHECK (state IN ('queued', 'running', 'success', 'failure', 'cancelled', 'error')),
    created_at timestamptz NOT NULL DEFAULT now(),
    task_id uuid NULL UNIQUE,
    started_at timestamptz NULL,
    last_report_at timestamptz NULL,
    finished_at timestamptz NULL,
    message text NULL,
    steps jsonb NOT NULL DEFAULT '[]',
    log_rows bigint NOT NULL DEFAULT 0,
    log text NOT NULL DEFAULT ''
);

UPDATE schema_info SET version = 228;
