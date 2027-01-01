// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! How long CI jobs wait for a runner, which can't get any, and what each
//! runner has worked on.

use slath_core::ids::{RepoId, RunnerId};
use sqlx::PgExecutor;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::DbError;
use crate::runners::Scope;
use crate::search::Viewer;

/// How long some jobs waited, in seconds.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Waits {
    pub jobs: i64,
    pub typical: f64,
    pub longest: f64,
}

/// The waits of the jobs that have started in the last 24 hours: all
/// together, and by how many hours ago that was, without the hours in which
/// none did.
pub async fn waits(
    exec: impl PgExecutor<'_>,
    scope: Scope,
) -> Result<(Waits, Vec<(i32, Waits)>), DbError> {
    let (repo, org) = scope.ids();
    let rows = sqlx::query!(
        r#"SELECT hours_ago, count(*) AS "jobs!",
             percentile_disc(0.5) WITHIN GROUP (ORDER BY waited) AS typical,
             max(waited) AS longest
         FROM (
             SELECT floor(extract(epoch FROM now() - started_at) / 3600)::int4 AS hours_ago,
                 greatest(extract(epoch FROM started_at - queued_at), 0)::float8 AS waited
             FROM ci_jobs
             WHERE started_at > now() - interval '24 hours' AND started_at <= now()
               AND ($1::uuid IS NULL OR repo_id = $1)
               AND ($2::uuid IS NULL OR repo_id IN (
                   SELECT r.id FROM repositories r
                   JOIN organizations o ON o.namespace_id = r.namespace_id WHERE o.id = $2))
         ) started
         GROUP BY GROUPING SETS ((), (hours_ago)) ORDER BY hours_ago NULLS FIRST"#,
        repo,
        org
    )
    .fetch_all(exec)
    .await?;
    let mut all = Waits::default();
    let mut hours = Vec::new();
    for row in rows {
        let waits = Waits {
            jobs: row.jobs,
            typical: row.typical.unwrap_or_default(),
            longest: row.longest.unwrap_or_default(),
        };
        match row.hours_ago {
            None => all = waits,
            Some(ago) => hours.push((ago, waits)),
        }
    }
    Ok((all, hours))
}

/// The jobs of all repositories that haven't ended.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Unfinished {
    pub queued: i64,
    pub running: i64,
    /// For how many seconds the first in the queue has waited.
    pub longest_wait: i64,
}

pub async fn unfinished(exec: impl PgExecutor<'_>) -> Result<Unfinished, DbError> {
    let row = sqlx::query!(
        r#"SELECT (SELECT count(*) FROM ci_jobs WHERE state = 'queued') AS "queued!",
             (SELECT count(*) FROM ci_jobs WHERE state = 'running') AS "running!",
             (SELECT coalesce(extract(epoch FROM now() - min(queued_at)), 0)::int8
                FROM ci_jobs WHERE state = 'queued') AS "longest_wait!""#
    )
    .fetch_one(exec)
    .await?;
    Ok(Unfinished {
        queued: row.queued,
        running: row.running,
        longest_wait: row.longest_wait.max(0),
    })
}

/// Why jobs that wait can't get a runner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// None has all of their labels.
    NoLabels,
    /// Those that have them are switched off.
    Disabled,
    /// Those that have them get no code from outside.
    External,
    /// It's bots' code that only gets a runner for one job, and none of
    /// those that have them is one that gets code from outside.
    Isolated,
    /// They name an image or services, and those that have their labels work
    /// without containers.
    NoContainers,
}

/// Jobs that ask for the same labels and that no runner may take.
#[derive(Debug, Clone)]
pub struct Stuck {
    pub labels: Vec<String>,
    pub why: Why,
    pub jobs: i64,
    pub since: OffsetDateTime,
}

/// Jobs of a scope that wait although no runner could take them, the oldest
/// first, at most 10 kinds. Those of the organization and the instance count,
/// too, and one that's only away for a while.
pub async fn stuck(exec: impl PgExecutor<'_>, scope: Scope) -> Result<Vec<Stuck>, DbError> {
    let (repo, org) = scope.ids();
    let rows = sqlx::query!(
        r#"SELECT waiting.labels AS "labels!", reach.has_any AS "has_any!",
             reach.has_enabled AS "has_enabled!", waiting.is_isolated, waiting.is_external AS "is_external!",
             sum(waiting.jobs)::int8 AS "jobs!",
             min(waiting.since) AS "since!"
         FROM (
             SELECT j.repo_id, o.id AS org_id, j.labels, j.trust = 'external' AS is_external,
                 j.is_isolated, j.needs_containers, count(*) AS jobs, min(j.queued_at) AS since
             FROM ci_jobs j JOIN repositories r ON r.id = j.repo_id AND r.state = 'active'
             LEFT JOIN organizations o ON o.namespace_id = r.namespace_id
             WHERE j.state = 'queued' AND ($1::uuid IS NULL OR j.repo_id = $1)
               AND ($2::uuid IS NULL OR o.id = $2)
             GROUP BY j.repo_id, o.id, j.labels, j.trust, j.is_isolated, j.needs_containers
         ) waiting CROSS JOIN LATERAL (
             SELECT count(*) > 0 AS has_any,
                 count(*) FILTER (WHERE gets_jobs) > 0 AS has_enabled,
                 count(*) FILTER (WHERE gets_jobs
                     AND (mode = 'container' OR NOT waiting.needs_containers)
                     AND (NOT waiting.is_external
                     OR (accepts_external AND mode = 'container' AND NOT is_next_to_server
                         AND (is_ephemeral OR NOT waiting.is_isolated)))) > 0 AS has_fitting
             FROM runners CROSS JOIN LATERAL (
                 SELECT NOT is_disabled AND (mode = 'container' OR NOT is_next_to_server) AS gets_jobs
             ) state
             WHERE waiting.labels <@ labels AND (repo_id IS NULL OR repo_id = waiting.repo_id)
               AND (org_id IS NULL OR org_id = waiting.org_id)
         ) reach
         WHERE NOT reach.has_fitting
         GROUP BY waiting.labels, reach.has_any, reach.has_enabled, waiting.is_isolated,
             waiting.is_external
         ORDER BY min(waiting.since), waiting.labels LIMIT 10"#,
        repo,
        org
    )
    .fetch_all(exec)
    .await?;
    let stuck = rows.into_iter().map(|row| Stuck {
        labels: row.labels,
        why: match (row.has_any, row.has_enabled) {
            (false, _) => Why::NoLabels,
            (true, false) => Why::Disabled,
            (true, true) if row.is_isolated => Why::Isolated,
            (true, true) if row.is_external => Why::External,
            (true, true) => Why::NoContainers,
        },
        jobs: row.jobs,
        since: row.since,
    });
    Ok(stuck.collect())
}

/// A job that a runner has worked on.
#[derive(Debug, Clone)]
pub struct RunnerJob {
    pub id: Uuid,
    pub state: String,
    pub started_at: OffsetDateTime,
    pub finished_at: Option<OffsetDateTime>,
    /// Missing if the viewer can't read its repository.
    pub known: Option<KnownJob>,
}

#[derive(Debug, Clone)]
pub struct KnownJob {
    pub name: String,
    pub repo_id: RepoId,
    pub namespace: String,
    pub repo: String,
    pub run: i32,
    pub commit_oid: String,
}

/// What a runner has worked on in the last 24 hours, the newest first.
pub async fn of_runner(
    exec: impl PgExecutor<'_>,
    runner: RunnerId,
    viewer: &Viewer,
    limit: i64,
) -> Result<Vec<RunnerJob>, DbError> {
    let (user, is_site_admin, only) = viewer.parts();
    let rows = sqlx::query!(
        r#"WITH latest AS MATERIALIZED (
             SELECT id, run_id, repo_id, name, state, started_at, finished_at FROM ci_jobs
             WHERE runner_id = $1 AND started_at > now() - interval '24 hours'
             ORDER BY started_at DESC LIMIT $5
         ), known AS MATERIALIZED (
             SELECT p.id, p.name::text AS repo, n.name::text AS namespace
             FROM repositories p JOIN namespaces n ON n.id = p.namespace_id
             WHERE p.id IN (SELECT repo_id FROM latest) AND p.state <> 'deleting'
               AND ($3 OR (p.state <> 'locked' AND (p.visibility = 'public'
                 OR ((slath_can_read(p.id, $2::uuid)
                      OR (p.visibility = 'internal' AND $2::uuid IS NOT NULL))
                     AND ($4::uuid[] IS NULL OR p.id = ANY($4))))))
         )
         SELECT j.id, j.state, j.started_at AS "started_at!", j.finished_at, j.name, j.repo_id,
             r.number, r.commit_oid, k.repo AS "repo?", k.namespace AS "namespace?"
         FROM latest j JOIN workflow_runs r ON r.id = j.run_id
         LEFT JOIN known k ON k.id = j.repo_id
         ORDER BY j.started_at DESC"#,
        runner.as_uuid(),
        user,
        is_site_admin,
        only.as_deref(),
        limit
    )
    .fetch_all(exec)
    .await?;
    let jobs = rows.into_iter().map(|row| RunnerJob {
        id: row.id,
        state: row.state,
        started_at: row.started_at,
        finished_at: row.finished_at,
        known: row
            .namespace
            .zip(row.repo)
            .map(|(namespace, repo)| KnownJob {
                name: row.name,
                repo_id: RepoId::from_uuid(row.repo_id),
                namespace,
                repo,
                run: row.number,
                commit_oid: row.commit_oid,
            }),
    });
    Ok(jobs.collect())
}
