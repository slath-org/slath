-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Checks that don't run: `skipped` didn't have to, and `neutral` ran and
-- has no verdict. A rule can accept that a check it requires is skipped.
ALTER TABLE commit_statuses DROP CONSTRAINT commit_statuses_state_check;
ALTER TABLE commit_statuses ADD CONSTRAINT commit_statuses_state_check
    CHECK (state IN ('pending', 'success', 'failure', 'error', 'skipped', 'neutral')) NOT VALID;

ALTER TABLE branch_protections ADD COLUMN status_skipped_ok text[] NOT NULL DEFAULT '{}';

UPDATE schema_info SET version = 218;
