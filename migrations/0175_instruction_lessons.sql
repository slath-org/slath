-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Review lessons: merge requests that a person opened from a review
-- thread to change an agent instruction file. The merge request itself is
-- ordinary; this only remembers which thread it came from, so the
-- thread can point at it and the file's history at the thread.

CREATE TABLE instruction_lessons (
    mr_id uuid PRIMARY KEY REFERENCES merge_requests (id) ON DELETE CASCADE,
    repo_id uuid NOT NULL REFERENCES repositories (id) ON DELETE CASCADE,
    thread_id uuid NOT NULL REFERENCES mr_threads (id) ON DELETE CASCADE,
    path text NOT NULL CHECK (length(path) BETWEEN 1 AND 4096),
    -- The commit Slath wrote.
    commit_oid text NOT NULL CHECK (commit_oid ~ '^[0-9a-f]{40}$'),
    created_by uuid NULL REFERENCES users (id) ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX instruction_lessons_thread ON instruction_lessons (thread_id);
CREATE INDEX instruction_lessons_repo ON instruction_lessons (repo_id);
CREATE INDEX instruction_lessons_created_by ON instruction_lessons (created_by) WHERE created_by IS NOT NULL;

UPDATE schema_info SET version = 175;
