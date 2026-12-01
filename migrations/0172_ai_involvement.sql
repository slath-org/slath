-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- AI involvement, kept as what Slath saw apart from what anyone claims.
-- A bot's commit records the work order whose task token pushed it, or
-- that Slath wrote it for the bot (suggestions, branch updates). Commits
-- recorded before this have neither; nothing is guessed for them.
-- Each revision records how many of its commits a bot brought and how
-- many carry trailers that say an agent took part, for list filters;
-- NULL for revisions made before this, which match no such filter.

ALTER TABLE bot_commits
    ADD COLUMN order_id uuid NULL REFERENCES work_orders (id) ON DELETE SET NULL,
    ADD COLUMN written_by_slath boolean NOT NULL DEFAULT false;
CREATE INDEX bot_commits_order ON bot_commits (order_id) WHERE order_id IS NOT NULL;

ALTER TABLE mr_revisions
    ADD COLUMN observed_commits int NULL CHECK (observed_commits >= 0),
    ADD COLUMN claimed_commits int NULL CHECK (claimed_commits >= 0);

UPDATE schema_info SET version = 172;
