-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- The folders a revision's whole diff changes (merge base to head, renames
-- by both paths), so lists can filter merge requests by project without
-- Git. NULL until known: revisions made before this are filled by the
-- background migration mr_revision_dirs.
ALTER TABLE mr_revisions ADD COLUMN dirs text[];

-- Whether a merge request's current revision changes a file below `root`
-- (lowercase, without a trailing slash), ignoring ASCII case as path
-- classes do: false while its folders aren't known.
CREATE FUNCTION slath_mr_touches(mr uuid, root text) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT coalesce((
        SELECT EXISTS (
            SELECT 1 FROM unnest(v.dirs) d
             WHERE lower(d) = root OR starts_with(lower(d), root || '/'))
          FROM mr_revisions v
         WHERE v.mr_id = mr ORDER BY v.seq DESC LIMIT 1), false)
$$;

UPDATE schema_info SET version = 182;
