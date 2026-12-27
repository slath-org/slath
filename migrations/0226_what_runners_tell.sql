-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- What a runner tells about its machine each time it starts, and what
-- `slath-runner doctor` found there last. Both are only shown.
ALTER TABLE runners
    ADD COLUMN about jsonb NULL,
    ADD COLUMN checks jsonb NULL,
    ADD COLUMN checked_at timestamptz NULL;

UPDATE schema_info SET version = 226;
