-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Who asked a CI run to stop; missing if a newer run did.
ALTER TABLE workflow_runs
    ADD COLUMN cancel_requested_by uuid NULL REFERENCES users (id) ON DELETE SET NULL;

UPDATE schema_info SET version = 200;
