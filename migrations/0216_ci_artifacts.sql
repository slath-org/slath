-- What CI jobs keep: files for people and for later jobs of the run. The
-- files are in <data_dir>/ci/artifacts, named by their SHA-256; two rows can
-- have the same one.
CREATE TABLE ci_artifacts (
    id uuid PRIMARY KEY,
    repo_id uuid NOT NULL REFERENCES repositories (id) ON DELETE CASCADE,
    run_id uuid NOT NULL REFERENCES workflow_runs (id) ON DELETE CASCADE,
    job_id uuid NOT NULL REFERENCES ci_jobs (id) ON DELETE CASCADE,
    name text NOT NULL CHECK (octet_length(name) BETWEEN 1 AND 255),
    -- The name of the file if it's just one, kept as it is. Otherwise it's a
    -- ZIP file.
    file text NULL CHECK (octet_length(file) BETWEEN 1 AND 255),
    sha256 text NOT NULL CHECK (sha256 ~ '^[0-9a-f]{64}$'),
    size_bytes bigint NOT NULL CHECK (size_bytes >= 0),
    -- A copy of an image without its metadata, to show it on pages.
    preview_sha256 text NULL CHECK (preview_sha256 ~ '^[0-9a-f]{64}$'),
    -- Its size, so that a page can keep room for it.
    preview_width int NULL CHECK (preview_width > 0),
    preview_height int NULL CHECK (preview_height > 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz NOT NULL,
    UNIQUE (run_id, name),
    CHECK (num_nulls(preview_sha256, preview_width, preview_height) IN (0, 3))
);
-- The oldest of a repository go first when there's no room.
CREATE INDEX ci_artifacts_repo ON ci_artifacts (repo_id, created_at);
CREATE INDEX ci_artifacts_job ON ci_artifacts (job_id);
CREATE INDEX ci_artifacts_expires ON ci_artifacts (expires_at);
CREATE INDEX ci_artifacts_file ON ci_artifacts (sha256);
CREATE INDEX ci_artifacts_preview ON ci_artifacts (preview_sha256) WHERE preview_sha256 IS NOT NULL;

UPDATE schema_info SET version = 216;
