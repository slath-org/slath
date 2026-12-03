-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Who may show images in brief items: everyone (the default), people
-- only (bots' briefs with images are refused), or nobody.

ALTER TABLE repositories
    ADD COLUMN claim_media text NOT NULL DEFAULT 'everyone'
        CHECK (claim_media IN ('everyone', 'people', 'off'));

UPDATE schema_info SET version = 178;
