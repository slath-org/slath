-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
-- On whose word a CI run is trusted; NULL for an external one. What they
-- may do is looked at again before a runner gets one of its jobs.
ALTER TABLE workflow_runs ADD COLUMN vouched_by uuid[] NULL;

UPDATE schema_info SET version = 223;
