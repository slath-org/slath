-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- The event of the CI run that reported a status. A push and a merge
-- request can start the same workflow on the same commit; the result of one
-- doesn't replace that of the other.
ALTER TABLE commit_statuses ADD COLUMN ci_event text NULL;

UPDATE schema_info SET version = 201;
