-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- The accountable person of a merge request: by default its author, the
-- person who delegated its work order, or its bot's owning user, computed
-- on every read. A person who takes responsibility, or accepts a handover,
-- is stored here and replaces that default. A pending handover names the
-- person it waits for.

ALTER TABLE merge_requests
    ADD COLUMN accountable_id uuid NULL REFERENCES users (id) ON DELETE SET NULL,
    ADD COLUMN accountable_how text NULL,
    ADD COLUMN accountable_offer_id uuid NULL REFERENCES users (id) ON DELETE SET NULL;
-- Every existing row has none, so the check needs no scan (NOT VALID).
-- `accountable_how` says only how `accountable_id` got there; it means
-- nothing once a deleted account cleared that.
ALTER TABLE merge_requests
    ADD CONSTRAINT merge_requests_accountable_how
        CHECK (accountable_how IN ('taken', 'accepted')) NOT VALID;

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
        'accountable_declined', 'accountable_withdrawn'));

ALTER TABLE mr_ledger DROP CONSTRAINT mr_ledger_kind_check;
ALTER TABLE mr_ledger ADD CONSTRAINT mr_ledger_kind_check
    CHECK (kind IN ('binding', 'approval_carried', 'approval_stale',
        'status_stale', 'target_moved', 'signature_removed', 'one_maintainer_policy',
        'accountable'));

UPDATE schema_info SET version = 170;
