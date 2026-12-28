-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Whether a job waits although runners have its labels, since all of them
-- are for trusted jobs only. An approval doesn't change that.
CREATE FUNCTION ci_job_needs_trust(job uuid) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT coalesce(bool_or(true), false)
        AND NOT coalesce(bool_or(r.accepts_external AND r.mode = 'container'), false)
    FROM ci_jobs j
    JOIN repositories p ON p.id = j.repo_id
    LEFT JOIN organizations o ON o.namespace_id = p.namespace_id
    JOIN runners r ON j.labels <@ r.labels AND NOT r.is_disabled
        AND (r.repo_id IS NULL OR r.repo_id = j.repo_id)
        AND (r.org_id IS NULL OR r.org_id = o.id)
    WHERE j.id = job AND j.state = 'queued' AND j.trust = 'external'
$$;

-- Its check says so, until that changes.
ALTER TABLE ci_jobs DROP CONSTRAINT ci_jobs_reported_check;
ALTER TABLE ci_jobs ADD CONSTRAINT ci_jobs_reported_check
    CHECK (reported IN ('pending', 'needs_trust', 'success', 'failure', 'error'));

UPDATE schema_info SET version = 239;
