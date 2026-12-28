-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Releases: a tag with notes and files. Once it's published, its tag,
-- commit, and files stay as they are. It can be withdrawn, which removes the
-- files, but the tag never gets another release.
CREATE TABLE releases (
    id uuid PRIMARY KEY,
    repo_id uuid NOT NULL REFERENCES repositories (id) ON DELETE CASCADE,
    tag text NOT NULL CHECK (length(tag) BETWEEN 1 AND 255),
    -- What the tag points to: an object of its own if it's annotated.
    tag_oid text NOT NULL,
    commit_oid text NOT NULL,
    title text NOT NULL CHECK (length(title) BETWEEN 1 AND 255),
    notes text NOT NULL,
    -- Who wrote the title and notes.
    origin text NOT NULL,
    is_prerelease boolean NOT NULL,
    state text NOT NULL CHECK (state IN ('draft', 'published', 'withdrawn')),
    -- Counts changes of a draft, so nobody publishes what they haven't seen.
    version integer NOT NULL DEFAULT 1,
    -- Null if a CI job did it, or if the account is gone.
    author_id uuid NULL REFERENCES users (id) ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    published_at timestamptz NULL,
    published_by uuid NULL REFERENCES users (id) ON DELETE SET NULL,
    -- The number of the CI run whose job published it.
    published_run integer NULL,
    corrected_at timestamptz NULL,
    corrected_by uuid NULL REFERENCES users (id) ON DELETE SET NULL,
    withdrawn_at timestamptz NULL,
    withdrawn_by uuid NULL REFERENCES users (id) ON DELETE SET NULL,
    withdrawn_reason text NULL CHECK (length(withdrawn_reason) BETWEEN 1 AND 1000),
    UNIQUE (repo_id, tag),
    CHECK ((state = 'draft') = (published_at IS NULL)),
    CHECK ((state = 'withdrawn') = (withdrawn_at IS NOT NULL)),
    CHECK ((state = 'withdrawn') = (withdrawn_reason IS NOT NULL))
);
CREATE INDEX releases_newest ON releases
    (repo_id, (state = 'draft'), coalesce(published_at, created_at) DESC, id DESC);

CREATE TABLE release_assets (
    id uuid PRIMARY KEY,
    release_id uuid NOT NULL REFERENCES releases (id) ON DELETE CASCADE,
    name text NOT NULL CHECK (length(name) BETWEEN 1 AND 200),
    sha256 text NOT NULL CHECK (sha256 ~ '^[0-9a-f]{64}$'),
    size_bytes bigint NOT NULL CHECK (size_bytes > 0),
    -- Null once it's withdrawn.
    blob_sha256 text NULL REFERENCES blobs (sha256),
    created_at timestamptz NOT NULL DEFAULT now(),
    CHECK (blob_sha256 IS NULL OR blob_sha256 = sha256)
);
CREATE UNIQUE INDEX release_assets_name ON release_assets (release_id, lower(name));
CREATE INDEX release_assets_blob ON release_assets (blob_sha256);

CREATE FUNCTION slath_release_blob_ref() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP IN ('UPDATE', 'DELETE') AND OLD.blob_sha256 IS NOT NULL
       AND (TG_OP = 'DELETE' OR OLD.blob_sha256 IS DISTINCT FROM NEW.blob_sha256) THEN
        PERFORM slath_blob_ref(OLD.blob_sha256, -1);
    END IF;
    IF TG_OP IN ('UPDATE', 'INSERT') AND NEW.blob_sha256 IS NOT NULL
       AND (TG_OP = 'INSERT' OR OLD.blob_sha256 IS DISTINCT FROM NEW.blob_sha256) THEN
        PERFORM slath_blob_ref(NEW.blob_sha256, 1);
    END IF;
    RETURN NULL;
END;
$$;

CREATE TRIGGER release_assets_blob_ref AFTER INSERT OR UPDATE OF blob_sha256 OR DELETE ON release_assets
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
    ), total AS (SELECT sha, sum(n)::int AS n FROM uses GROUP BY sha)
    UPDATE blobs b
       SET refcount = COALESCE(t.n, 0),
           unreferenced_since = CASE WHEN COALESCE(t.n, 0) = 0
                                     THEN COALESCE(b.unreferenced_since, now()) END
      FROM blobs b2 LEFT JOIN total t ON t.sha = b2.sha256
     WHERE b.sha256 = b2.sha256;
$$;

UPDATE schema_info SET version = 241;
