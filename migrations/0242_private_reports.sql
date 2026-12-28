-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Private reports of security problems. They have tables of their own, so
-- that no query about issues, comments, or attachments can ever find one.
-- For the same reason they have no number: a gap would tell that there is one.
ALTER TABLE repositories ADD COLUMN private_reports boolean NOT NULL DEFAULT false;

CREATE TABLE reports (
    id uuid PRIMARY KEY,
    repo_id uuid NOT NULL REFERENCES repositories (id) ON DELETE CASCADE,
    reporter_id uuid NULL REFERENCES users (id) ON DELETE SET NULL,
    title text NOT NULL CHECK (length(title) BETWEEN 1 AND 256),
    body text NOT NULL,
    -- Who wrote the title and text.
    origin text NOT NULL,
    state text NOT NULL DEFAULT 'open' CHECK (state IN ('open', 'closed', 'published')),
    state_reason text NULL CHECK (state_reason IN ('fixed', 'not_a_problem', 'duplicate', 'withdrawn')),
    -- The issue it has become. Only then are both set.
    issue_id uuid NULL UNIQUE REFERENCES issues (id) ON DELETE SET NULL,
    edited_at timestamptz NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    -- Goes up with every change of its texts, comments, and files, so that
    -- nobody publishes something else than they have looked at.
    version integer NOT NULL DEFAULT 1,
    CHECK ((state = 'closed') = (state_reason IS NOT NULL)),
    CHECK (state = 'published' OR issue_id IS NULL)
);
CREATE INDEX reports_repo ON reports (repo_id, state, updated_at DESC, id);
CREATE INDEX reports_reporter ON reports (reporter_id, created_at);

-- People a maintainer has added.
CREATE TABLE report_people (
    report_id uuid NOT NULL REFERENCES reports (id) ON DELETE CASCADE,
    user_id uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    added_by uuid NULL REFERENCES users (id) ON DELETE SET NULL,
    added_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (report_id, user_id)
);
CREATE INDEX report_people_user ON report_people (user_id);

CREATE TABLE report_comments (
    id uuid PRIMARY KEY,
    report_id uuid NOT NULL REFERENCES reports (id) ON DELETE CASCADE,
    author_id uuid NULL REFERENCES users (id) ON DELETE SET NULL,
    body text NOT NULL,
    origin text NOT NULL,
    edited_at timestamptz NULL,
    deleted_at timestamptz NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX report_comments_report ON report_comments (report_id, created_at, id);

CREATE TABLE report_events (
    id uuid PRIMARY KEY,
    report_id uuid NOT NULL REFERENCES reports (id) ON DELETE CASCADE,
    actor_id uuid NULL REFERENCES users (id) ON DELETE SET NULL,
    kind text NOT NULL CHECK (kind IN ('closed', 'reopened', 'renamed', 'person_added', 'person_removed')),
    data jsonb NOT NULL DEFAULT '{}',
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX report_events_report ON report_events (report_id, created_at, id);

CREATE TABLE report_files (
    id uuid PRIMARY KEY,
    report_id uuid NOT NULL REFERENCES reports (id) ON DELETE CASCADE,
    uploader_id uuid NULL REFERENCES users (id) ON DELETE SET NULL,
    blob_sha256 text NOT NULL REFERENCES blobs (sha256),
    filename text NOT NULL CHECK (length(filename) BETWEEN 1 AND 255),
    content_type text NOT NULL,
    size_bytes bigint NOT NULL CHECK (size_bytes >= 0),
    animated boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX report_files_report ON report_files (report_id, created_at);
CREATE INDEX report_files_blob ON report_files (blob_sha256);

CREATE TRIGGER report_files_blob_ref AFTER INSERT OR UPDATE OF blob_sha256 OR DELETE ON report_files
    FOR EACH ROW EXECUTE FUNCTION slath_release_blob_ref();

CREATE OR REPLACE FUNCTION slath_blob_recount() RETURNS void
LANGUAGE sql AS $$
    WITH uses AS (
        SELECT blob_sha256 AS sha, count(*) AS n FROM attachments GROUP BY blob_sha256
        UNION ALL
        SELECT avatar_blob_sha256, count(*) FROM users WHERE avatar_blob_sha256 IS NOT NULL GROUP BY 1
        UNION ALL
        SELECT avatar_blob_sha256, count(*) FROM organizations WHERE avatar_blob_sha256 IS NOT NULL GROUP BY 1
        UNION ALL
        SELECT blob_sha256, count(*) FROM instance_logos GROUP BY 1
        UNION ALL
        SELECT payload_sha256, count(*) FROM context_records GROUP BY 1
        UNION ALL
        SELECT blob_sha256, count(*) FROM release_assets WHERE blob_sha256 IS NOT NULL GROUP BY 1
        UNION ALL
        SELECT blob_sha256, count(*) FROM report_files GROUP BY 1
    ), total AS (SELECT sha, sum(n)::int AS n FROM uses GROUP BY sha)
    UPDATE blobs b
       SET refcount = COALESCE(t.n, 0),
           unreferenced_since = CASE WHEN COALESCE(t.n, 0) = 0
                                     THEN COALESCE(b.unreferenced_since, now()) END
      FROM blobs b2 LEFT JOIN total t ON t.sha = b2.sha256
     WHERE b.sha256 = b2.sha256;
$$;

-- What becomes of a report in the issue it's published as.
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
        'queued', 'dequeued', 'reviewed_after_landing', 'reverted', 'ci_run_trusted', 'disclosed'));

ALTER TABLE notifications DROP CONSTRAINT notifications_subject_kind_check;
ALTER TABLE notifications ADD CONSTRAINT notifications_subject_kind_check
    CHECK (subject_kind IN ('issue', 'merge_request', 'report')) NOT VALID;

ALTER TABLE notifications DROP CONSTRAINT notifications_reason_check;
ALTER TABLE notifications ADD CONSTRAINT notifications_reason_check
    CHECK (reason IN ('author', 'assigned', 'mentioned', 'review_requested', 'review_reminder',
        'mr_ready', 'auto_merge_result', 'commented', 'watching', 'state_change', 'ci_failed',
        'security_report'))
    NOT VALID;

UPDATE schema_info SET version = 242;
