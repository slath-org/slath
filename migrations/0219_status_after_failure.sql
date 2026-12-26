-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Whether a job was skipped although one it needs didn't succeed. Then
-- nobody knows how the check would have gone, so it never passes.
ALTER TABLE commit_statuses ADD COLUMN after_failure boolean NOT NULL DEFAULT false;

UPDATE schema_info SET version = 219;
