-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- When what started a run happened, for example the push. Runs aren't
-- always created in that order, but in a concurrency group a newer push
-- takes the place of an older one, never the other way round.
ALTER TABLE workflow_runs
    ADD COLUMN triggered_at timestamptz NOT NULL DEFAULT now(),
    ADD CHECK (char_length(concurrency_group) BETWEEN 1 AND 400);

-- Runs get their group when they arrive in it, so a run with a group that
-- hasn't finished either runs or waits. There's one of each at most.
CREATE UNIQUE INDEX workflow_runs_group
    ON workflow_runs (repo_id, concurrency_group, state)
    WHERE concurrency_group IS NOT NULL AND finished_at IS NULL;

UPDATE schema_info SET version = 197;
