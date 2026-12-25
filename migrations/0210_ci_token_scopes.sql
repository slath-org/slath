-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- What the workflow lets the job's token do. External jobs get less.
ALTER TABLE ci_jobs ADD COLUMN token_scopes text[] NOT NULL DEFAULT '{}';

UPDATE schema_info SET version = 210;
