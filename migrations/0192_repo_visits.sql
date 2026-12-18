-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- The repositories a person opened lately, for their start page and the
-- side menu's switcher: one row per repository, the newest few kept.
-- Private to the person; a repository they can no longer read is left
-- out where visits are listed.
CREATE TABLE repo_visits (
    user_id uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    repo_id uuid NOT NULL REFERENCES repositories (id) ON DELETE CASCADE,
    visited_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, repo_id)
);
CREATE INDEX repo_visits_repo ON repo_visits (repo_id);

UPDATE schema_info SET version = 192;
