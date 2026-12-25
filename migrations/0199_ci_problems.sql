-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- The name under which a job that couldn't be planned reported why. No
-- other job of the run may report under it.
ALTER TABLE workflow_jobs
    ADD COLUMN context text NULL CHECK (context ~ '^[A-Za-z0-9 ._/:-]{1,100}$');

UPDATE schema_info SET version = 199;
