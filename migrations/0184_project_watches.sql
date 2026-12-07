-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- People watching a project of a repository, by its name: they hear of
-- merge requests touching it and issues naming it. Kept by name, so a
-- watch outlives the project and notifies of nothing while it's gone.
CREATE TABLE project_watches (
    user_id uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    repo_id uuid NOT NULL REFERENCES repositories (id) ON DELETE CASCADE,
    project text NOT NULL CHECK (char_length(project) BETWEEN 1 AND 40),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, repo_id, project)
);
CREATE INDEX project_watches_project ON project_watches (repo_id, project);

UPDATE schema_info SET version = 184;
