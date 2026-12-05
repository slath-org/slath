-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- A review tier that needs no approvals is itself the opt-in to merging
-- without human review (people only, audited with the protection rule);
-- the separate repository switch goes.
ALTER TABLE repositories DROP COLUMN allow_tier_without_review;

UPDATE schema_info SET version = 181;
