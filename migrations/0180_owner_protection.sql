-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Owners per area: a protection rule can require the owners of every
-- area a merge request touches, and name a team whose members may
-- approve for any owner.
ALTER TABLE branch_protections
    ADD COLUMN require_owners boolean NOT NULL DEFAULT false,
    ADD COLUMN owners_override uuid REFERENCES teams (id) ON DELETE SET NULL;

UPDATE schema_info SET version = 180;
