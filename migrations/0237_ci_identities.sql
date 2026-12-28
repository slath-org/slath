-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Jobs that can prove to other services what they are.
ALTER TABLE ci_jobs
    -- Whether its workflow asks for that.
    ADD COLUMN wants_identity boolean NOT NULL DEFAULT false,
    -- Of the token that its steps ask with, while it runs.
    ADD COLUMN identity_token_hash bytea NULL UNIQUE;

-- The identities they got, so that whoever finds one in the log of a service
-- can tell which job it was. The signed token itself isn't kept.
CREATE TABLE ci_identities (
    -- The claim `jti`.
    id uuid PRIMARY KEY,
    job_id uuid NOT NULL REFERENCES ci_jobs (id) ON DELETE CASCADE,
    audience text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ci_identities_job ON ci_identities (job_id);

UPDATE schema_info SET version = 237;
