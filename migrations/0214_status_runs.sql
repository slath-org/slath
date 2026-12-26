-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Which run of Slath's own CI reported a status, and which of its jobs, as
-- in the addresses of their pages. The status stays when the run is removed.
ALTER TABLE commit_statuses ADD COLUMN ci_run integer, ADD COLUMN ci_job text;

UPDATE schema_info SET version = 214;
