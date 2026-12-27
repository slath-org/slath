-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Jobs that have to fail without the change of a merge request run a second
-- time on the code before it, with only the change's tests.
ALTER TABLE workflow_runs
    -- How many test files the merge request adds or changes, if the workflow
    -- asks for them.
    ADD COLUMN changed_tests int NULL CHECK (changed_tests >= 0),
    -- The run with the change. It may have been removed since.
    ADD COLUMN without_change_of uuid NULL;
CREATE INDEX workflow_runs_without_change ON workflow_runs (without_change_of)
    WHERE without_change_of IS NOT NULL;

UPDATE schema_info SET version = 233;
