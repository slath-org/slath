-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- The CI job that pushed with its token. It has no account, and what it
-- pushes starts no workflows, since they could start each other forever.
ALTER TABLE push_events ADD COLUMN ci_job_id uuid NULL;

UPDATE schema_info SET version = 211;
