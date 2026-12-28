-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Commits of merge requests that a person lets CI run as if they had pushed
-- them: with secrets, and on runners that take no code from outside.
CREATE TABLE ci_vouches (
    mr_id uuid NOT NULL REFERENCES merge_requests (id) ON DELETE CASCADE,
    commit_oid text NOT NULL,
    revision integer NOT NULL,
    user_id uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (mr_id, commit_oid)
);
CREATE INDEX ci_vouches_user ON ci_vouches (user_id);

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
        'queued', 'dequeued', 'reviewed_after_landing', 'reverted', 'ci_run_trusted'));

UPDATE schema_info SET version = 240;
