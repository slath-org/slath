-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- The state that a CI job last reported as a commit status, so that each
-- change is reported once, however often the server looks at the run.
ALTER TABLE ci_jobs
    ADD COLUMN reported text NULL
        CHECK (reported IN ('pending', 'success', 'failure', 'error'));

UPDATE schema_info SET version = 198;
