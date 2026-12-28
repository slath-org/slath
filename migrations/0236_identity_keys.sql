-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- The keys that sign the identities of CI jobs. Which one signs, and which
-- can go, follows only from when they were made.
CREATE TABLE ci_identity_keys (
    id uuid PRIMARY KEY,
    -- What anyone may see of it, as a JSON Web Key.
    public_key jsonb NOT NULL,
    -- The private key as PKCS#8.
    value_enc bytea NOT NULL,
    key_id text NOT NULL REFERENCES encryption_keys (key_id),
    created_at timestamptz NOT NULL DEFAULT now()
);

UPDATE schema_info SET version = 236;
