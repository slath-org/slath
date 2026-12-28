-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later

-- What a build tool says a commit affects, in its own names. NULL: the
-- status says nothing about it; empty: nothing is affected.
ALTER TABLE commit_statuses ADD COLUMN affected_targets text[];

UPDATE schema_info SET version = 248;
