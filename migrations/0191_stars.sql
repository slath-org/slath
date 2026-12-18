-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Repositories people starred, to find them again: in the side menu's
-- switcher and on their start page. A star is private to the person; a
-- repository they can no longer read is left out where stars are listed.
CREATE TABLE stars (
    user_id uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    repo_id uuid NOT NULL REFERENCES repositories (id) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, repo_id)
);
CREATE INDEX stars_repo ON stars (repo_id);

UPDATE schema_info SET version = 191;
