-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Tag rules: who may create tags matching a pattern, and who may move or
-- delete them ('nobody' makes them immutable). Members of the listed
-- teams may also do what the roles allow to anyone with push permission.
CREATE TABLE tag_rules (
    id uuid PRIMARY KEY,
    repo_id uuid NOT NULL REFERENCES repositories (id) ON DELETE CASCADE,
    pattern text NOT NULL CHECK (length(pattern) BETWEEN 1 AND 255),
    create_role text NOT NULL DEFAULT 'write'
        CHECK (create_role IN ('write', 'maintain', 'admin', 'nobody')),
    change_role text NOT NULL DEFAULT 'maintain'
        CHECK (change_role IN ('maintain', 'admin', 'nobody')),
    teams uuid[] NOT NULL DEFAULT '{}',
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (repo_id, pattern)
);

UPDATE schema_info SET version = 190;
