-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- After how many days without activity a merge request is stalled: an
-- organization can say it for its repositories. A repository without a value
-- of its own follows it.

ALTER TABLE organizations
    ADD COLUMN stalled_after_days smallint NULL
        CHECK (stalled_after_days BETWEEN 1 AND 365);

-- Until now each repository had a value, 14 unless somebody changed it. A
-- stored 14 counts as none. The column is made anew, so that only the rows
-- with another value are written.
ALTER TABLE repositories RENAME COLUMN stalled_after_days TO old_stalled_after_days;
ALTER TABLE repositories
    ADD COLUMN stalled_after_days smallint NULL
        CHECK (stalled_after_days BETWEEN 1 AND 365);
UPDATE repositories SET stalled_after_days = old_stalled_after_days
    WHERE old_stalled_after_days <> 14;
ALTER TABLE repositories DROP COLUMN old_stalled_after_days;
ALTER TABLE repositories RENAME CONSTRAINT repositories_stalled_after_days_check1
    TO repositories_stalled_after_days_check;

UPDATE schema_info SET version = 251;
