-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Review after landing: what landed with less than the full review, until a
-- person has looked at it.
CREATE TABLE mr_landings (
    id uuid PRIMARY KEY,
    repo_id uuid NOT NULL REFERENCES repositories (id) ON DELETE CASCADE,
    mr_id uuid NOT NULL REFERENCES merge_requests (id) ON DELETE CASCADE,
    -- Counts up in the merge request: a stack can land in parts.
    number int NOT NULL CHECK (number > 0),
    revision_seq int NOT NULL,
    target_branch text NOT NULL,
    -- What the target pointed to before and after.
    before_oid text NOT NULL,
    after_oid text NOT NULL,
    -- As the merge's ledger entry has them.
    tier text NULL,
    review text NOT NULL CHECK (review IN ('independent', 'accountable', 'none')),
    reasons text[] NOT NULL CHECK (cardinality(reasons) > 0
        AND reasons <@ ARRAY['tier', 'accountable', 'one_maintainer']),
    landed_by uuid NULL REFERENCES users (id) ON DELETE SET NULL,
    -- Who answered for it at that moment.
    accountable_id uuid NULL REFERENCES users (id) ON DELETE SET NULL,
    landed_at timestamptz NOT NULL DEFAULT now(),
    reviewed_at timestamptz NULL,
    -- Missing also once that account is gone.
    reviewed_by uuid NULL REFERENCES users (id) ON DELETE SET NULL,
    -- How many files landed, and how many of them the reviewer had viewed.
    files_total int NULL CHECK (files_total >= 0),
    files_viewed int NULL CHECK (files_viewed BETWEEN 0 AND files_total),
    reminded_at timestamptz NULL,
    UNIQUE (mr_id, number),
    CHECK (reviewed_at IS NOT NULL OR (reviewed_by IS NULL AND files_total IS NULL)),
    CHECK ((files_total IS NULL) = (files_viewed IS NULL))
);
CREATE INDEX mr_landings_repo ON mr_landings (repo_id, landed_at);
CREATE INDEX mr_landings_open ON mr_landings (repo_id, landed_at) WHERE reviewed_at IS NULL;
CREATE INDEX mr_landings_to_remind ON mr_landings (landed_at)
    WHERE reviewed_at IS NULL AND reminded_at IS NULL;
CREATE INDEX mr_landings_landed_by ON mr_landings (landed_by);
CREATE INDEX mr_landings_accountable ON mr_landings (accountable_id);
CREATE INDEX mr_landings_reviewed_by ON mr_landings (reviewed_by);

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
        'queued', 'dequeued', 'reviewed_after_landing'));

UPDATE schema_info SET version = 234;
