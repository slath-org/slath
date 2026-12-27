-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- What bots push can also start by itself where nothing can be lost: without
-- secrets, on a runner that's there for one job. So trusting them is no
-- longer a question of yes or no. No release has used the old column.
ALTER TABLE repositories ADD COLUMN bot_runs text NOT NULL DEFAULT 'never'
    CONSTRAINT repositories_trust_bot_runs_check
    CHECK (bot_runs IN ('never', 'isolated', 'always'));
UPDATE repositories SET bot_runs = 'always' WHERE trust_bot_runs;
ALTER TABLE repositories DROP COLUMN trust_bot_runs;
ALTER TABLE repositories RENAME COLUMN bot_runs TO trust_bot_runs;

-- Whose code an isolated run has: all of them must still have write access
-- when a job starts.
ALTER TABLE workflow_runs ADD COLUMN isolated_for uuid[] NULL
        CONSTRAINT workflow_runs_isolated_is_external
        CHECK (isolated_for IS NULL OR trust = 'external'),
    -- Why a person has to look at it first: it names secrets that it
    -- doesn't get. `*` is one whose name it computes.
    ADD COLUMN withheld_secrets text[] NOT NULL DEFAULT '{}';
ALTER TABLE ci_jobs ADD COLUMN is_isolated bool NOT NULL DEFAULT false;

UPDATE schema_info SET version = 230;
