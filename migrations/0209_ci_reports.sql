-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- How much of a job's log the server has: the number of rows, and the size
-- of the file with them. What's in the file after that was never confirmed
-- and is written again.
ALTER TABLE ci_jobs
    ADD COLUMN log_rows bigint NOT NULL DEFAULT 0,
    ADD COLUMN log_size bigint NOT NULL DEFAULT 0,
    -- Why it ended as it did, if no step says it.
    ADD COLUMN message text NULL CHECK (char_length(message) <= 1000);

UPDATE schema_info SET version = 209;
