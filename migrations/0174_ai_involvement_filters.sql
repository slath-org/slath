-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Whether a merge request has observed or claimed AI involvement, for the
-- list filters: true, false, or NULL when it isn't known (its current
-- revision was made before revisions counted their commits), which no
-- filter matches. Context records count only for viewers who see all of
-- a repository's records (`with_context`).

CREATE FUNCTION slath_mr_ai_observed(mr uuid, with_context boolean) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT CASE
        WHEN with_context AND EXISTS (
            SELECT 1 FROM context_records c WHERE c.mr_id = mr AND c.deleted_at IS NULL)
        THEN true
        ELSE (SELECT v.observed_commits > 0 FROM mr_revisions v
              WHERE v.mr_id = mr ORDER BY v.seq DESC LIMIT 1)
    END
$$;

CREATE FUNCTION slath_mr_ai_claimed(mr uuid) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT CASE
        WHEN EXISTS (
            SELECT 1 FROM mr_ai_disclosures d WHERE d.mr_id = mr
              AND 'none' <> ANY (ARRAY[d.code, d.tests, d.docs, d.review]))
        THEN true
        ELSE (SELECT v.claimed_commits > 0 FROM mr_revisions v
              WHERE v.mr_id = mr ORDER BY v.seq DESC LIMIT 1)
    END
$$;

UPDATE schema_info SET version = 174;
