-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- When the workflows with a schedule are due next. Read from the files on
-- the default branch whenever that moves or another branch takes its place.
CREATE TABLE workflow_schedules (
    repo_id uuid NOT NULL REFERENCES repositories (id) ON DELETE CASCADE,
    workflow_path text NOT NULL,
    -- As in the file, with single spaces.
    cron text NOT NULL,
    next_at timestamptz NOT NULL,
    PRIMARY KEY (repo_id, workflow_path, cron)
);
CREATE INDEX workflow_schedules_next ON workflow_schedules (next_at);

UPDATE schema_info SET version = 203;
