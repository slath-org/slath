-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later

-- Lanes of the merge queue: changes to different projects are tested and
-- land independently.
ALTER TABLE branch_protections
    ADD COLUMN merge_queue_lanes boolean NOT NULL DEFAULT false,
    -- The check whose reported targets make changes wait for each other,
    -- too: {"context", "reporters"}.
    ADD COLUMN merge_queue_targets jsonb NULL;

ALTER TABLE merge_queue_entries
    -- The directories with a changed file, '' for the root; none if they
    -- couldn't be found out.
    ADD COLUMN folders text[] NULL,
    -- With lanes, what the queue has made of it, for those who look:
    -- {"all", "projects", "targets", "behind"}, the last one by `place`.
    ADD COLUMN plan jsonb NULL;

ALTER TABLE merge_queue_candidates
    -- The branch's head when it was built, and the candidates that it
    -- includes besides its own changes.
    ADD COLUMN target_oid text NULL,
    ADD COLUMN ahead uuid[] NOT NULL DEFAULT '{}',
    -- The commit that landed, and the branch's head right before. With
    -- lanes it can differ from what was tested by other projects.
    ADD COLUMN landed_oid text NULL,
    ADD COLUMN onto_oid text NULL,
    ADD CHECK ((landed_oid IS NULL) = (onto_oid IS NULL)),
    ADD CHECK (landed_oid IS NULL OR outcome = 'landed');
CREATE INDEX merge_queue_candidates_landed
    ON merge_queue_candidates (repo_id, target_branch, ended_at DESC)
    WHERE landed_oid IS NOT NULL;

-- What the queue has tested, and what landed.
ALTER TABLE mr_ledger DROP CONSTRAINT mr_ledger_kind_check;
ALTER TABLE mr_ledger ADD CONSTRAINT mr_ledger_kind_check
    CHECK (kind IN ('binding', 'approval_carried', 'approval_stale',
        'status_stale', 'target_moved', 'signature_removed', 'one_maintainer_policy',
        'accountable', 'review', 'queue_tested'));

UPDATE schema_info SET version = 249;
