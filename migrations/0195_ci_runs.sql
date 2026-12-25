-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- CI runs. A run is one workflow file at one commit, started by an event.
-- Each job of the file has a row in workflow_jobs from the start. Once the
-- jobs it needs have finished, it becomes one job for a runner, or one for
-- each combination of its matrix: the rows of ci_jobs.
ALTER TABLE repositories ADD COLUMN next_run_number int NOT NULL DEFAULT 1;

CREATE TABLE workflow_runs (
    id uuid PRIMARY KEY,
    repo_id uuid NOT NULL REFERENCES repositories (id) ON DELETE CASCADE,
    number int NOT NULL CHECK (number > 0),
    -- What started it and which file, so that a trigger that's tried again
    -- doesn't start the same run twice.
    trigger_key text NOT NULL,
    workflow_path text NOT NULL,
    -- As the names of statuses have it; it stays if the file is renamed.
    workflow_name text NOT NULL CHECK (workflow_name ~ '^[A-Za-z0-9 ._/:-]{1,40}$'),
    workflow_blob_oid text NOT NULL CHECK (workflow_blob_oid ~ '^[0-9a-f]{40}$'),
    commit_oid text NOT NULL CHECK (commit_oid ~ '^[0-9a-f]{40}$'),
    -- Full name of the branch or tag.
    ref bytea NOT NULL,
    event text NOT NULL
        CHECK (event IN ('push', 'pull_request', 'workflow_dispatch', 'schedule')),
    actor_id uuid NULL REFERENCES users (id) ON DELETE SET NULL,
    mr_id uuid NULL REFERENCES merge_requests (id) ON DELETE CASCADE,
    revision int NULL,
    -- Whose code it runs; decides about secrets and runners.
    trust text NOT NULL CHECK (trust IN ('trusted', 'external')),
    approved_by uuid NULL REFERENCES users (id) ON DELETE SET NULL,
    approved_at timestamptz NULL,
    -- What expressions can read, as it was at the start. Never secrets.
    contexts jsonb NOT NULL,
    concurrency_group text NULL,
    state text NOT NULL CHECK (state IN (
        'awaiting_approval', 'waiting', 'running', 'success', 'failure', 'cancelled', 'error'
    )),
    -- Why it couldn't run, for the state 'error'.
    error text NULL,
    cancel_requested_at timestamptz NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    started_at timestamptz NULL,
    finished_at timestamptz NULL,
    UNIQUE (repo_id, number),
    UNIQUE (repo_id, trigger_key, workflow_path),
    CHECK ((mr_id IS NULL) = (revision IS NULL)),
    CHECK ((finished_at IS NOT NULL) = (state IN ('success', 'failure', 'cancelled', 'error')))
);
CREATE INDEX workflow_runs_commit ON workflow_runs (repo_id, commit_oid);
CREATE INDEX workflow_runs_mr ON workflow_runs (mr_id) WHERE mr_id IS NOT NULL;
CREATE INDEX workflow_runs_open ON workflow_runs (repo_id, created_at) WHERE finished_at IS NULL;
CREATE INDEX workflow_runs_finished ON workflow_runs (finished_at) WHERE finished_at IS NOT NULL;

CREATE TABLE workflow_jobs (
    run_id uuid NOT NULL REFERENCES workflow_runs (id) ON DELETE CASCADE,
    -- The job's ID in the file, and its place there.
    key text NOT NULL,
    position int NOT NULL,
    needs text[] NOT NULL,
    -- Of all its combinations together; missing until the last has
    -- finished.
    outcome text NULL CHECK (outcome IN ('success', 'failure', 'cancelled', 'skipped')),
    outputs jsonb NOT NULL DEFAULT '{}',
    fail_fast bool NOT NULL DEFAULT true,
    max_parallel int NULL CHECK (max_parallel > 0),
    PRIMARY KEY (run_id, key)
);

CREATE TABLE ci_jobs (
    id uuid PRIMARY KEY,
    run_id uuid NOT NULL,
    key text NOT NULL,
    -- That of the run, to share out runners without reading the runs.
    repo_id uuid NOT NULL REFERENCES repositories (id) ON DELETE CASCADE,
    trust text NOT NULL CHECK (trust IN ('trusted', 'external')),
    -- Its place among the combinations of the matrix.
    position int NOT NULL,
    name text NOT NULL,
    -- The name of its status.
    context text NOT NULL CHECK (context ~ '^[A-Za-z0-9 ._/:-]{1,100}$'),
    labels text[] NOT NULL CHECK (cardinality(labels) > 0),
    -- What its runner gets, without the token and secrets.
    payload jsonb NOT NULL,
    matrix jsonb NULL,
    strategy jsonb NOT NULL,
    continue_on_error bool NOT NULL,
    timeout_minutes int NOT NULL CHECK (timeout_minutes > 0),
    concurrency_group text NULL,
    state text NOT NULL DEFAULT 'queued' CHECK (state IN (
        'queued', 'running', 'success', 'failure', 'cancelled', 'error'
    )),
    steps jsonb NOT NULL DEFAULT '[]',
    outputs jsonb NOT NULL DEFAULT '{}',
    queued_at timestamptz NOT NULL DEFAULT now(),
    started_at timestamptz NULL,
    finished_at timestamptz NULL,
    FOREIGN KEY (run_id, key) REFERENCES workflow_jobs (run_id, key) ON DELETE CASCADE,
    UNIQUE (run_id, key, position),
    UNIQUE (run_id, name),
    UNIQUE (run_id, context),
    CHECK ((finished_at IS NOT NULL) = (state IN ('success', 'failure', 'cancelled', 'error')))
);
-- The queue, and what counts against the limit of a repository.
CREATE INDEX ci_jobs_queued ON ci_jobs (repo_id, queued_at) WHERE state = 'queued';
CREATE INDEX ci_jobs_running ON ci_jobs (repo_id) WHERE state = 'running';

UPDATE schema_info SET version = 195;
