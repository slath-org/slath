-- What CI jobs keep for jobs of later runs. The files are in
-- <data_dir>/ci/caches, named by their SHA-256.
CREATE TABLE ci_caches (
    id uuid PRIMARY KEY,
    repo_id uuid NOT NULL REFERENCES repositories (id) ON DELETE CASCADE,
    -- Of the run that made it. They decide who can read it: what one branch
    -- leaves must not get into the runs of another.
    trust text NOT NULL CHECK (trust IN ('trusted', 'external')),
    ref bytea NOT NULL,
    key text NOT NULL CHECK (octet_length(key) BETWEEN 1 AND 512),
    -- A hash of what else has to be the same, such as the paths.
    version text NOT NULL CHECK (version ~ '^[0-9a-f]{64}$'),
    sha256 text NOT NULL CHECK (sha256 ~ '^[0-9a-f]{64}$'),
    size_bytes bigint NOT NULL CHECK (size_bytes >= 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    used_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (repo_id, trust, ref, version, key)
);
CREATE INDEX ci_caches_used ON ci_caches (used_at);
CREATE INDEX ci_caches_file ON ci_caches (sha256);

UPDATE schema_info SET version = 217;
