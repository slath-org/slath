-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Whether a version only moved the change's version in the previous
-- revision with changes onto another parent: the same patch, and exactly
-- the files that rebasing it gives. Approvals carry forward only then.
-- NULL until a background migration has looked at an older version, which
-- counts as changed until it has.
ALTER TABLE mr_change_versions ADD COLUMN only_rebased bool NULL;

UPDATE schema_info SET version = 193;
