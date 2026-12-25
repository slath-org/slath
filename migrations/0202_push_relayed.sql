-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- For updates that Slath makes in someone's name (transport 'internal'):
-- whether the code stays that of whoever pushed the branch before, as after
-- "Update branch", or the person stands behind it, as when merging. CI
-- trusts code by who stands behind it. Missing for pushes, and for updates
-- from before this was recorded, which count as relayed.
ALTER TABLE push_events ADD COLUMN relayed boolean NULL;

UPDATE schema_info SET version = 202;
