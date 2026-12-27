-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later

-- The merge queue: changes land one after the other, each tested as the
-- commit that the branch then points to.
ALTER TABLE branch_protections
    -- How long an entry may wait for its checks; none: there's no queue.
    ADD COLUMN merge_queue_minutes integer NULL
        CHECK (merge_queue_minutes BETWEEN 5 AND 1440);

-- Who waits, in the order of `place`.
CREATE TABLE merge_queue_entries (
    mr_id uuid PRIMARY KEY REFERENCES merge_requests (id) ON DELETE CASCADE,
    repo_id uuid NOT NULL REFERENCES repositories (id) ON DELETE CASCADE,
    target_branch text NOT NULL,
    place bigint GENERATED ALWAYS AS IDENTITY,
    -- It lands as this person, if they still may.
    added_by uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    added_at timestamptz NOT NULL DEFAULT now(),
    -- The commit that they saw.
    head_oid text NOT NULL,
    strategy text NOT NULL
        CHECK (strategy IN ('fast-forward', 'rebase', 'merge-commit', 'squash')),
    commit_message text NULL,
    delete_source boolean NULL,
    -- Only the stack's changes up to this one.
    upto_change text NULL,
    -- Why it can't be tested yet, such as a conflict with an entry ahead,
    -- and the commit that it couldn't be built on. It isn't tried again on
    -- the same one.
    waits_for text NULL,
    refused_on text NULL,
    CHECK ((waits_for IS NULL) = (refused_on IS NULL))
);
CREATE INDEX merge_queue_entries_order ON merge_queue_entries (repo_id, target_branch, place);
CREATE INDEX merge_queue_entries_added_by ON merge_queue_entries (added_by);
-- Lists say which merge requests are on their way already.
CREATE TRIGGER merge_queue_entries_readiness AFTER INSERT OR DELETE ON merge_queue_entries
    FOR EACH ROW EXECUTE FUNCTION slath_readiness_by_mr('mr_id');

-- What was tested. These stay after an entry has landed or left.
CREATE TABLE merge_queue_candidates (
    id uuid PRIMARY KEY,
    repo_id uuid NOT NULL REFERENCES repositories (id) ON DELETE CASCADE,
    target_branch text NOT NULL,
    -- The merge requests whose changes it adds to `base_oid`, first to last.
    mr_ids uuid[] NOT NULL CHECK (cardinality(mr_ids) > 0),
    head_oids text[] NOT NULL CHECK (cardinality(head_oids) = cardinality(mr_ids)),
    -- The entries that it was built for. One that was taken out and added
    -- again, maybe to land in another way, is a new entry.
    places bigint[] NOT NULL CHECK (cardinality(places) = cardinality(mr_ids)),
    base_oid text NOT NULL,
    commit_oid text NOT NULL,
    -- What else landing needs: the rest of a stack, and the signed commits
    -- that a rebase wrote anew.
    built jsonb NOT NULL DEFAULT '{}',
    created_at timestamptz NOT NULL DEFAULT now(),
    outcome text NULL CHECK (outcome IN ('landed', 'failed', 'dropped')),
    reason text NULL,
    ended_at timestamptz NULL,
    CHECK ((outcome IS NULL) = (ended_at IS NULL))
);
CREATE UNIQUE INDEX merge_queue_candidates_open
    ON merge_queue_candidates (repo_id, target_branch, base_oid, places)
    WHERE ended_at IS NULL;
CREATE INDEX merge_queue_candidates_commit ON merge_queue_candidates (repo_id, commit_oid);
CREATE INDEX merge_queue_candidates_mrs ON merge_queue_candidates USING gin (mr_ids);

-- Workflows can react to it.
ALTER TABLE workflow_runs DROP CONSTRAINT workflow_runs_event_check;
ALTER TABLE workflow_runs ADD CONSTRAINT workflow_runs_event_check
    CHECK (event IN ('push', 'pull_request', 'merge_group', 'workflow_dispatch', 'schedule'));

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
        'queued', 'dequeued'));

UPDATE schema_info SET version = 232;
