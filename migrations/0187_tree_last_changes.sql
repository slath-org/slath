-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Derived data for tree views: the commit that last changed each entry of
-- a directory at a commit (git last-modified). Only that computation
-- writes it; reconciling drops it, and it's computed again when needed.
CREATE TABLE tree_last_changes (
    repo_id uuid NOT NULL REFERENCES repositories (id) ON DELETE CASCADE,
    commit_oid text NOT NULL,
    dir bytea NOT NULL,
    entries jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (repo_id, commit_oid, dir)
);
CREATE INDEX tree_last_changes_age ON tree_last_changes (repo_id, created_at);

UPDATE schema_info SET version = 187;
