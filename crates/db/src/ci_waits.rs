// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! How long CI jobs wait for a runner, and which can't get any.

use sqlx::PgExecutor;
use time::OffsetDateTime;

use crate::DbError;
use crate::runners::Scope;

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

/// Why jobs that wait can't get a runner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// None has all of their labels.
    NoLabels,
    /// Those that have them are switched off.
    Disabled,
    /// Those that have them get no code from outside.
    External,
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
             reach.has_enabled AS "has_enabled!", sum(waiting.jobs)::int8 AS "jobs!",
             min(waiting.since) AS "since!"
         FROM (
             SELECT j.repo_id, o.id AS org_id, j.labels, j.trust = 'external' AS is_external,
                 count(*) AS jobs, min(j.queued_at) AS since
             FROM ci_jobs j JOIN repositories r ON r.id = j.repo_id AND r.state = 'active'
             LEFT JOIN organizations o ON o.namespace_id = r.namespace_id
             WHERE j.state = 'queued' AND ($1::uuid IS NULL OR j.repo_id = $1)
               AND ($2::uuid IS NULL OR o.id = $2)
             GROUP BY j.repo_id, o.id, j.labels, j.trust
         ) waiting CROSS JOIN LATERAL (
             SELECT count(*) > 0 AS has_any,
                 count(*) FILTER (WHERE NOT is_disabled) > 0 AS has_enabled,
                 count(*) FILTER (WHERE NOT is_disabled AND (NOT waiting.is_external
                     OR (accepts_external AND mode = 'container'))) > 0 AS has_fitting
             FROM runners
             WHERE waiting.labels <@ labels AND (repo_id IS NULL OR repo_id = waiting.repo_id)
               AND (org_id IS NULL OR org_id = waiting.org_id)
         ) reach
         WHERE NOT reach.has_fitting
         GROUP BY waiting.labels, reach.has_any, reach.has_enabled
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
            (true, true) => Why::External,
        },
        jobs: row.jobs,
        since: row.since,
    });
    Ok(stuck.collect())
}
