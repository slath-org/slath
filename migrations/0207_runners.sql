-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Machines that run CI jobs. Each works for one repository, for all of an
-- organization, or, with neither, for the whole instance. That, its mode,
-- and whether it's ephemeral never change after it has registered.
CREATE TABLE runners (
    id uuid PRIMARY KEY,
    repo_id uuid NULL REFERENCES repositories (id) ON DELETE CASCADE,
    org_id uuid NULL REFERENCES organizations (id) ON DELETE CASCADE,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 100),
    labels text[] NOT NULL CHECK (cardinality(labels) BETWEEN 1 AND 50),
    mode text NOT NULL CHECK (mode IN ('container', 'host')),
    is_ephemeral bool NOT NULL,
    os text NOT NULL,
    arch text NOT NULL,
    version text NOT NULL,
    credential_hash bytea NOT NULL UNIQUE,
    -- Whether it gets jobs with code that nobody trusted has vouched for.
    -- Nothing keeps such code from the machine in host mode.
    accepts_external bool NOT NULL DEFAULT false CHECK (NOT accepts_external OR mode = 'container'),
    is_disabled bool NOT NULL DEFAULT false,
    created_by uuid NULL REFERENCES users (id) ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    last_seen_at timestamptz NULL,
    CHECK (repo_id IS NULL OR org_id IS NULL)
);
CREATE INDEX runners_repo ON runners (repo_id) WHERE repo_id IS NOT NULL;
CREATE INDEX runners_org ON runners (org_id) WHERE org_id IS NOT NULL;

-- One-time tokens with which a runner registers. Using one deletes it. It
-- works only as long as whoever made it could make another.
CREATE TABLE runner_registrations (
    token_hash bytea PRIMARY KEY,
    repo_id uuid NULL REFERENCES repositories (id) ON DELETE CASCADE,
    org_id uuid NULL REFERENCES organizations (id) ON DELETE CASCADE,
    created_by uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    expires_at timestamptz NOT NULL,
    CHECK (repo_id IS NULL OR org_id IS NULL)
);
CREATE INDEX runner_registrations_expiry ON runner_registrations (expires_at);

UPDATE schema_info SET version = 207;
