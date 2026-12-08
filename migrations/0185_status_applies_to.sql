-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- What each required status context applies to: context -> {projects,
-- classes, paths}. A context without an entry is always required.
ALTER TABLE branch_protections
    ADD COLUMN status_applies_to jsonb NOT NULL DEFAULT '{}';

UPDATE schema_info SET version = 185;
