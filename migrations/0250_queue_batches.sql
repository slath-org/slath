-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later

-- Batches of the merge queue: when it's busy, several changes are tested as
-- one commit.
ALTER TABLE branch_protections
    -- How many at once; none tests each on its own.
    ADD COLUMN merge_queue_batch integer NULL
        CHECK (merge_queue_batch BETWEEN 2 AND 20);

ALTER TABLE merge_queue_entries
    -- After a batch has failed, those with the same number are tested
    -- together, and with no others. It's the `place` of the first of them.
    ADD COLUMN part bigint NULL;

UPDATE schema_info SET version = 250;
