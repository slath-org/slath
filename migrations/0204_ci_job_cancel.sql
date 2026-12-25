-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- When one job of a run was asked to stop, while the run goes on: another
-- combination of its matrix has failed. Its runner learns it with the next
-- report.
ALTER TABLE ci_jobs ADD COLUMN cancel_requested_at timestamptz NULL;

UPDATE schema_info SET version = 204;
