-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Whether a push ever brought workflow files, so that a repository can offer
-- its CI runs before the first one: some workflows are only started by hand.
ALTER TABLE repositories ADD COLUMN has_workflows boolean NOT NULL DEFAULT false;

UPDATE schema_info SET version = 215;
