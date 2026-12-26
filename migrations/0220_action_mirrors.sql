-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Mirrors of repositories with actions. Only these are written to again
-- after their import: in any other, people may have gone on working.
ALTER TABLE repo_imports ADD COLUMN is_mirror boolean NOT NULL DEFAULT false;

UPDATE schema_info SET version = 220;
