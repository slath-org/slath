-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- A work order limits how long CI works for it, like it limits revisions.
ALTER TABLE work_orders
    ADD COLUMN max_ci_minutes int NOT NULL DEFAULT 500 CHECK (max_ci_minutes >= 1),
    -- The time of jobs whose runs have been removed since.
    ADD COLUMN past_ci_seconds bigint NOT NULL DEFAULT 0;

-- The order whose bot started the newest attempt of a run, on a branch of
-- the order. Each job keeps the one of its own attempt.
ALTER TABLE workflow_runs ADD COLUMN work_order_id uuid NULL;
ALTER TABLE ci_jobs ADD COLUMN work_order_id uuid NULL;
CREATE INDEX ci_jobs_work_order ON ci_jobs (work_order_id) WHERE work_order_id IS NOT NULL;
-- Every few seconds somebody asks whether one of these has to stop.
CREATE INDEX ci_jobs_open_work_order ON ci_jobs (work_order_id)
    WHERE work_order_id IS NOT NULL AND finished_at IS NULL;

-- How long CI has worked for an order: only while runners had its jobs.
CREATE VIEW work_order_ci AS
    SELECT o.id, o.number, o.max_ci_minutes, o.past_ci_seconds + jobs.seconds AS seconds,
        o.past_ci_seconds + jobs.seconds >= o.max_ci_minutes::bigint * 60 AS is_used_up
    FROM work_orders o CROSS JOIN LATERAL (
        SELECT coalesce(ceil(extract(epoch FROM
            sum(coalesce(finished_at, now()) - started_at))), 0)::bigint AS seconds
        FROM ci_jobs WHERE work_order_id = o.id
    ) jobs;

UPDATE schema_info SET version = 231;
