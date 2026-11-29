-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Work order events can carry what they recorded beyond a target: which
-- agent instruction files (path and blob) a task token was given.

ALTER TABLE work_order_events
    ADD COLUMN detail jsonb NULL CHECK (detail IS NULL OR jsonb_typeof(detail) = 'object');

UPDATE schema_info SET version = 169;
