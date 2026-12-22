-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- The cached last changes of a folder have the subjects of commits, which
-- weren't limited in length. They're cut now, and computed again when
-- someone opens the folder.
TRUNCATE tree_last_changes;

UPDATE schema_info SET version = 194;
