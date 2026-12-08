-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Repository maintenance for large repositories: the last run's
-- measurement of the object store, and when the last full repack ran.
ALTER TABLE repositories
    ADD COLUMN health jsonb,
    ADD COLUMN deep_repacked_at timestamptz;

UPDATE schema_info SET version = 186;
