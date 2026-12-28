-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- What a repository does with merge requests from people who have no role
-- in it: take them like any other, let a member look first, or take none.

ALTER TABLE repositories
    ADD COLUMN outside_merge_requests text NOT NULL DEFAULT 'open'
        CHECK (outside_merge_requests IN ('open', 'triage', 'members')),
    -- How many one person from outside can have open at once.
    ADD COLUMN outside_open_max smallint NULL CHECK (outside_open_max BETWEEN 1 AND 100);

ALTER TABLE merge_requests DROP CONSTRAINT merge_requests_attention_check;
ALTER TABLE merge_requests ADD CONSTRAINT merge_requests_attention_check
    CHECK (attention IN ('triage', 'iterating', 'waiting_for_checks', 'ready')) NOT VALID;

-- Why a member closed it, if they said so.
ALTER TABLE merge_requests ADD COLUMN close_reason text NULL
    CHECK (close_reason IN ('policy', 'not_planned', 'duplicate', 'spam'));

CREATE INDEX merge_requests_triage_idx ON merge_requests (repo_id)
    WHERE attention = 'triage' AND state = 'open';

-- People from outside whose merge requests nobody has to look at first, in
-- one repository or in all of a namespace. It gives them no role.
CREATE TABLE trusted_contributors (
    id           uuid        PRIMARY KEY,
    repo_id      uuid        NULL REFERENCES repositories (id) ON DELETE CASCADE,
    namespace_id uuid        NULL REFERENCES namespaces (id) ON DELETE CASCADE,
    user_id      uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    trusted_by   uuid        NULL REFERENCES users (id) ON DELETE SET NULL,
    created_at   timestamptz NOT NULL DEFAULT now(),
    CHECK (num_nonnulls(repo_id, namespace_id) = 1)
);
CREATE UNIQUE INDEX trusted_contributors_repo_key
    ON trusted_contributors (repo_id, user_id) WHERE repo_id IS NOT NULL;
CREATE UNIQUE INDEX trusted_contributors_namespace_key
    ON trusted_contributors (namespace_id, user_id) WHERE namespace_id IS NOT NULL;
CREATE INDEX trusted_contributors_user_idx ON trusted_contributors (user_id);
CREATE INDEX trusted_contributors_trusted_by_idx ON trusted_contributors (trusted_by);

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
        'queued', 'dequeued', 'reviewed_after_landing', 'reverted', 'ci_run_trusted', 'disclosed',
        'accepted'));

UPDATE schema_info SET version = 247;
