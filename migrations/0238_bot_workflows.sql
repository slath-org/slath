-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Workflows whose jobs may act for a bot: with their identity they claim its
-- work orders, so nobody has to store one of the bot's tokens.
CREATE TABLE bot_workflows (
    id uuid PRIMARY KEY,
    bot_id uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    repo_id uuid NOT NULL REFERENCES repositories (id) ON DELETE CASCADE,
    path text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    last_used_at timestamptz NULL,
    UNIQUE (bot_id, repo_id, path)
);
CREATE INDEX bot_workflows_repo ON bot_workflows (repo_id);

-- The job that claimed the order. Its token ends with it.
ALTER TABLE task_tokens
    ADD COLUMN ci_job_id uuid NULL REFERENCES ci_jobs (id) ON DELETE CASCADE;
CREATE INDEX task_tokens_job ON task_tokens (ci_job_id) WHERE ci_job_id IS NOT NULL;

UPDATE schema_info SET version = 238;
