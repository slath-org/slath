-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- What became of what landed: whether it was undone, or changed again soon.
-- For comparison, what had the full review is kept too, without reasons.
ALTER TABLE mr_landings DROP CONSTRAINT mr_landings_reasons_check;
ALTER TABLE mr_landings ADD CONSTRAINT mr_landings_reasons_check
    CHECK (reasons <@ ARRAY['tier', 'accountable', 'one_maintainer']);
ALTER TABLE mr_landings
    -- The tier that a check proposed. It's only compared, never applied.
    ADD COLUMN proposed_tier text NULL,
    -- SHA-256 of the lines that undoing it would add and remove.
    ADD COLUMN undo_digest bytea NULL CHECK (octet_length(undo_digest) = 32),
    -- It or a later change was too large to compare, so without an outcome
    -- nobody knows whether it held.
    ADD COLUMN is_incomplete boolean NOT NULL DEFAULT false,
    ADD COLUMN outcome text NULL CHECK (outcome IN ('reverted', 'changed_again')),
    -- The commit on the target that did it, and its merge request, if any.
    ADD COLUMN outcome_oid text NULL,
    ADD COLUMN outcome_mr_id uuid NULL REFERENCES merge_requests (id) ON DELETE SET NULL,
    ADD COLUMN outcome_at timestamptz NULL,
    ADD CHECK ((outcome IS NULL) = (outcome_oid IS NULL)),
    ADD CHECK ((outcome IS NULL) = (outcome_at IS NULL)),
    ADD CHECK (outcome IS NOT NULL OR outcome_mr_id IS NULL);

DROP INDEX mr_landings_open;
CREATE INDEX mr_landings_open ON mr_landings (repo_id, landed_at)
    WHERE reviewed_at IS NULL AND cardinality(reasons) > 0
        AND outcome IS DISTINCT FROM 'reverted';
DROP INDEX mr_landings_to_remind;
CREATE INDEX mr_landings_to_remind ON mr_landings (landed_at)
    WHERE reviewed_at IS NULL AND reminded_at IS NULL AND cardinality(reasons) > 0
        AND outcome IS DISTINCT FROM 'reverted';
CREATE INDEX mr_landings_branch ON mr_landings (repo_id, target_branch, landed_at);
CREATE INDEX mr_landings_undo ON mr_landings (repo_id, target_branch, undo_digest)
    WHERE undo_digest IS NOT NULL;
CREATE INDEX mr_landings_outcome_mr ON mr_landings (outcome_mr_id)
    WHERE outcome_mr_id IS NOT NULL;

ALTER TABLE timeline_events DROP CONSTRAINT timeline_events_kind_check;
ALTER TABLE timeline_events ADD CONSTRAINT timeline_events_kind_check
    CHECK (kind IN ('closed', 'reopened', 'labeled', 'unlabeled', 'assigned', 'unassigned',
        'milestoned', 'demilestoned', 'renamed', 'referenced',
        'revision', 'ready', 'draft', 'source_deleted', 'source_restored', 'merged',
        'review_requested', 'review_request_removed', 'change_split', 'change_joined',
        'change_resolved', 'approvals_carried', 'approvals_stale', 'thread_resolved',
        'thread_reopened', 'source_published', 'maintainer_edits_allowed',
        'maintainer_edits_disallowed', 'branch_updated', 'auto_merge_set',
        'auto_merge_cancelled', 'attention_released', 'thread_addressed', 'changes_landed',
        'possibly_landed', 'rest_not_rebased', 'plan_submitted', 'plan_approved',
        'accountable_taken', 'accountable_offered', 'accountable_accepted',
        'accountable_declined', 'accountable_withdrawn', 'project_changed',
        'queued', 'dequeued', 'reviewed_after_landing', 'reverted'));

-- The status whose description names a tier, and who may report it.
ALTER TABLE branch_protections ADD COLUMN proposed_tier jsonb NULL;

UPDATE schema_info SET version = 235;
