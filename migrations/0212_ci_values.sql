-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- What CI jobs get from a repository or its organization: secrets, which
-- nothing but a job can read again, and variables.
CREATE TABLE ci_secrets (
    -- A new value has a new ID, which its encryption is bound to.
    id uuid PRIMARY KEY,
    repo_id uuid NULL REFERENCES repositories (id) ON DELETE CASCADE,
    org_id uuid NULL REFERENCES organizations (id) ON DELETE CASCADE,
    name text NOT NULL,
    value_enc bytea NOT NULL,
    key_id text NOT NULL REFERENCES encryption_keys (key_id),
    updated_at timestamptz NOT NULL DEFAULT now(),
    CHECK (num_nonnulls(repo_id, org_id) = 1),
    UNIQUE NULLS NOT DISTINCT (repo_id, org_id, name)
);
CREATE INDEX ci_secrets_org ON ci_secrets (org_id) WHERE org_id IS NOT NULL;

CREATE TABLE ci_variables (
    id uuid PRIMARY KEY,
    repo_id uuid NULL REFERENCES repositories (id) ON DELETE CASCADE,
    org_id uuid NULL REFERENCES organizations (id) ON DELETE CASCADE,
    name text NOT NULL,
    value text NOT NULL,
    -- Whether runs with code that nobody has vouched for get it too.
    expose_to_external boolean NOT NULL DEFAULT false,
    updated_at timestamptz NOT NULL DEFAULT now(),
    CHECK (num_nonnulls(repo_id, org_id) = 1),
    UNIQUE NULLS NOT DISTINCT (repo_id, org_id, name)
);
CREATE INDEX ci_variables_org ON ci_variables (org_id) WHERE org_id IS NOT NULL;

UPDATE schema_info SET version = 212;
