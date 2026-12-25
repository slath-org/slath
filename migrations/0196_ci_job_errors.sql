-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Why a job of a workflow file couldn't become jobs for runners, for
-- example because its matrix can't be computed. It then counts as failed.
ALTER TABLE workflow_jobs
    ADD COLUMN error text NULL,
    ADD CHECK (error IS NULL OR outcome = 'failure');

UPDATE schema_info SET version = 196;
