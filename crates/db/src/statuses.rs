// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Commit statuses: reports by authenticated reporters on a commit.

use slath_core::ids::{RepoId, RunId, UserId};
use slath_core::origin::Origin;
use sqlx::PgExecutor;

use crate::DbError;

/// One reported status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub id: uuid::Uuid,
    pub commit_oid: String,
    pub context: String,
    /// `pending`, `success`, `failure`, `error`, `skipped`, or `neutral`.
    pub state: String,
    pub description: Option<String>,
    pub target_url: Option<String>,
    /// Whether Slath's own CI reported it, which has no account.
    pub is_ci: bool,
    /// What started the run that reported it.
    pub ci_event: Option<String>,
    /// The run that reported it, unless it has been removed.
    pub run: Option<StatusRun>,
    /// Whether a job was skipped although one it needs didn't succeed.
    pub after_failure: bool,
    /// How its job ended in earlier attempts of the run, the first one first.
    pub tries: Vec<String>,
    /// Whether the code of a CI job reported it, with the job's token.
    pub is_by_job: bool,
    /// The reporting user or bot.
    pub reporter_id: Option<UserId>,
    pub reporter: Option<String>,
    /// The reporter's origin, for the description and annotations.
    pub origin: Origin,
    pub created_at: time::OffsetDateTime,
    /// Its line annotations, in the order reported.
    pub annotations: Vec<Annotation>,
    /// The targets of a build tool that the commit affects, as reported.
    /// None if it says nothing about that.
    pub affected_targets: Option<Vec<String>>,
}

/// The run of Slath's own CI that reported a status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusRun {
    pub number: i32,
    /// As in [`crate::ci_runs::job_id`]; missing if it's about all of them.
    pub job: Option<String>,
}

impl Status {
    /// Whether it's a job that waits for someone to vouch for the code.
    #[must_use]
    pub fn needs_trust(&self) -> bool {
        self.is_ci && self.state == "pending" && self.description.as_deref() == Some(NEEDS_TRUST)
    }
}

impl StatusRun {
    /// Its page, below that of the repository.
    pub fn path(&self) -> String {
        match &self.job {
            Some(job) => format!("/runs/{}/jobs/{job}", self.number),
            None => format!("/runs/{}", self.number),
        }
    }
}

/// A line annotation (finding) of a status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Annotation {
    pub path: String,
    pub line_start: i32,
    pub line_end: i32,
    /// `notice`, `warning`, or `failure`.
    pub severity: String,
    pub category: String,
    pub message: String,
}

/// Who reports a status.
#[derive(Debug, Clone, Copy)]
pub enum Reporter {
    Account(UserId),
    /// The code of a CI job, with the job's token.
    Job(uuid::Uuid),
}

/// What a new status records.
#[derive(Debug)]
pub struct NewStatus<'a> {
    pub repo: RepoId,
    pub commit_oid: &'a str,
    pub context: &'a str,
    pub state: &'a str,
    pub description: Option<&'a str>,
    pub target_url: Option<&'a str>,
    pub reporter: Reporter,
    /// The reporter's origin, for the description and annotations.
    pub origin: Origin,
    pub annotations: &'a [Annotation],
    pub affected_targets: Option<&'a [String]>,
}

/// Records a status and its annotations.
pub async fn insert(
    conn: &mut sqlx::PgConnection,
    s: &NewStatus<'_>,
) -> Result<uuid::Uuid, DbError> {
    let id = uuid::Uuid::now_v7();
    let (kind, reporter) = match &s.reporter {
        Reporter::Account(user) => ("user", user.as_uuid()),
        Reporter::Job(job) => ("token", job),
    };
    sqlx::query!(
        "INSERT INTO commit_statuses (id, repo_id, commit_oid, context, state, description, target_url,
             creator_kind, creator_id, origin, affected_targets)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
        id,
        s.repo.as_uuid(),
        s.commit_oid,
        s.context,
        s.state,
        s.description,
        s.target_url,
        kind,
        reporter,
        s.origin.as_str(),
        s.affected_targets
    )
    .execute(&mut *conn)
    .await?;
    if !s.annotations.is_empty() {
        let a = s.annotations;
        let ordinal: Vec<i32> = (0..).take(a.len()).collect();
        let path: Vec<String> = a.iter().map(|x| x.path.clone()).collect();
        let start: Vec<i32> = a.iter().map(|x| x.line_start).collect();
        let end: Vec<i32> = a.iter().map(|x| x.line_end).collect();
        let severity: Vec<String> = a.iter().map(|x| x.severity.clone()).collect();
        let category: Vec<String> = a.iter().map(|x| x.category.clone()).collect();
        let message: Vec<String> = a.iter().map(|x| x.message.clone()).collect();
        sqlx::query!(
            "INSERT INTO status_annotations (status_id, ordinal, path, line_start, line_end, severity,
                 category, message)
             SELECT $1, * FROM UNNEST($2::int[], $3::text[], $4::int[], $5::int[], $6::text[],
                 $7::text[], $8::text[])",
            id,
            &ordinal,
            &path,
            &start,
            &end,
            &severity,
            &category,
            &message
        )
        .execute(&mut *conn)
        .await?;
    }
    Ok(id)
}

/// A status that Slath's own CI has just reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CiStatus {
    pub context: String,
    /// The job it's about, as in [`crate::ci_runs::job_id`].
    pub job: Option<String>,
    pub state: String,
    pub description: Option<String>,
    /// Whether it was skipped although a job it needs didn't succeed.
    pub after_failure: bool,
}

/// What a job says that waits for someone to vouch for the code.
pub const NEEDS_TRUST: &str = "Needs a trusted run";

/// Reports the jobs of a CI run whose state has changed since the last
/// time, with the reason if one couldn't run or was stopped. The caller
/// holds the run.
pub async fn report_ci(
    conn: &mut sqlx::PgConnection,
    run: RunId,
) -> Result<Vec<CiStatus>, DbError> {
    let changed = sqlx::query!(
        r#"UPDATE ci_jobs j SET reported = s.status
           FROM (SELECT id, CASE WHEN state = 'queued' AND trust = 'external'
                           AND ci_job_needs_trust(id) THEN 'needs_trust'
                       WHEN finished_at IS NULL THEN 'pending'
                       WHEN state IN ('success', 'failure') THEN state
                       ELSE 'error' END AS status
                 FROM ci_jobs WHERE run_id = $1 AND replaced_in IS NULL) s
           WHERE j.id = s.id AND j.reported IS DISTINCT FROM s.status
           RETURNING j.context, j.key, j.position, j.matrix IS NOT NULL AS "has_matrix!", j.state,
               s.status AS "status!", CASE WHEN s.status = 'success' AND EXISTS (
                   SELECT 1 FROM ci_jobs e WHERE e.run_id = j.run_id AND e.context = j.context
                     AND e.replaced_in IS NOT NULL AND e.state <> 'success')
               THEN j.run_attempt END AS passed_on,
               CASE WHEN j.finished_at IS NOT NULL AND s.status <> 'success'
               THEN left(regexp_replace(j.message, '[[:cntrl:]]+', ' ', 'g'), 1000) END AS why"#,
        run.as_uuid()
    )
    .fetch_all(&mut *conn)
    .await?;
    let statuses: Vec<CiStatus> = changed
        .into_iter()
        .map(|job| (job.status == "needs_trust", job))
        .map(|(needs_trust, job)| CiStatus {
            context: job.context,
            job: Some(crate::ci_runs::job_id(
                (&job.key, job.position),
                job.has_matrix,
            )),
            description: match job.passed_on {
                Some(attempt) => Some(format!("Passed on attempt {attempt}")),
                None if needs_trust => Some(NEEDS_TRUST.to_owned()),
                None => job
                    .why
                    .or_else(|| (job.state == "cancelled").then(|| "Cancelled".to_owned())),
            },
            state: if needs_trust {
                "pending".to_owned()
            } else {
                job.status
            },
            after_failure: false,
        })
        .collect();
    insert_ci(conn, run, &statuses).await?;
    Ok(statuses)
}

/// Writes statuses of a CI run on its commit, except for one that nobody has
/// since it's for a run without the change.
pub async fn insert_ci(
    conn: &mut sqlx::PgConnection,
    run: RunId,
    statuses: &[CiStatus],
) -> Result<(), DbError> {
    if statuses.is_empty() {
        return Ok(());
    }
    let ids: Vec<uuid::Uuid> = statuses.iter().map(|_| uuid::Uuid::now_v7()).collect();
    let contexts: Vec<String> = statuses.iter().map(|s| s.context.clone()).collect();
    let jobs: Vec<Option<String>> = statuses.iter().map(|s| s.job.clone()).collect();
    let states: Vec<String> = statuses.iter().map(|s| s.state.clone()).collect();
    let descriptions: Vec<Option<String>> =
        statuses.iter().map(|s| s.description.clone()).collect();
    let after_failure: Vec<bool> = statuses.iter().map(|s| s.after_failure).collect();
    // The time at which it's written, not at which the transaction began:
    // one that had to wait for the run would report the past, and an
    // earlier status would stay the latest.
    sqlx::query!(
        "INSERT INTO commit_statuses (id, repo_id, commit_oid, context, state, description,
             creator_kind, ci_event, ci_run, ci_job, origin, created_at, after_failure)
         SELECT s.id, r.repo_id, r.commit_oid, s.context, s.state, s.description, 'ci', r.event,
             r.number, s.job, 'bot', clock_timestamp(), s.after_failure
         FROM workflow_runs r,
             UNNEST($2::uuid[], $3::text[], $4::text[], $5::text[], $6::text[], $7::bool[])
                 AS s (id, context, state, description, job, after_failure)
         WHERE r.id = $1 AND r.without_change_of IS NULL",
        run.as_uuid(),
        &ids,
        &contexts,
        &states,
        &descriptions as &[Option<String>],
        &jobs as &[Option<String>],
        &after_failure
    )
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Reports `skipped` for the checks of a workflow that an event leaves out,
/// so there's no run, unless the event has reported them on this commit
/// before. Returns the new ones.
pub async fn insert_left_out(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    (commit, event): (&str, &str),
    contexts: &[String],
    why: &str,
) -> Result<Vec<String>, DbError> {
    let ids: Vec<uuid::Uuid> = contexts.iter().map(|_| uuid::Uuid::now_v7()).collect();
    let new = sqlx::query_scalar!(
        "INSERT INTO commit_statuses (id, repo_id, commit_oid, context, state, description,
             creator_kind, ci_event, origin)
         SELECT s.id, $1, $2, s.context, 'skipped', $6, 'ci', $3, 'bot'
         FROM UNNEST($4::uuid[], $5::text[]) AS s (id, context)
         WHERE NOT EXISTS (SELECT 1 FROM commit_statuses o
             WHERE o.repo_id = $1 AND o.commit_oid = $2 AND o.context = s.context
                 AND o.creator_kind = 'ci' AND o.ci_event = $3)
         RETURNING context",
        repo.as_uuid(),
        commit,
        event,
        &ids,
        contexts,
        why
    )
    .fetch_all(exec)
    .await?;
    Ok(new)
}

/// How many statuses a commit has for a context.
pub async fn count(
    exec: impl PgExecutor<'_>,
    repo: RepoId,
    oid: &str,
    context: &str,
) -> Result<i64, DbError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM commit_statuses WHERE repo_id = $1 AND commit_oid = $2 AND context = $3"#,
        repo.as_uuid(),
        oid,
        context
    )
    .fetch_one(exec)
    .await?)
}

/// Every status of a commit, newest first.
pub async fn for_commit(
    exec: impl PgExecutor<'_> + Copy,
    repo: RepoId,
    oid: &str,
) -> Result<Vec<Status>, DbError> {
    let rows = sqlx::query!(
        r#"SELECT s.id, s.commit_oid, s.context, s.state, s.description, s.target_url,
                  s.creator_kind = 'ci' AS "is_ci!", s.ci_event, r.number AS "run?", s.ci_job,
                  s.after_failure,
                  s.creator_kind = 'token' AS "is_by_job!",
                  CASE WHEN s.creator_kind = 'user' THEN s.creator_id END AS reporter_id,
                  n.name::text AS reporter, s.origin, s.created_at, t.states AS "tries?",
                  s.affected_targets
           FROM commit_statuses s
           LEFT JOIN users u
               ON u.id = s.creator_id AND s.creator_kind = 'user' AND u.state <> 'deleted'
           LEFT JOIN namespaces n ON n.id = u.namespace_id
           LEFT JOIN workflow_runs r ON r.repo_id = s.repo_id AND r.number = s.ci_run
           LEFT JOIN LATERAL (
               SELECT array_agg(j.state ORDER BY j.run_attempt) AS states FROM ci_jobs j
               WHERE j.run_id = r.id AND j.context = s.context AND j.replaced_in IS NOT NULL
           ) t ON true
           WHERE s.repo_id = $1 AND s.commit_oid = $2
           ORDER BY s.created_at DESC, s.id DESC"#,
        repo.as_uuid(),
        oid
    )
    .fetch_all(exec)
    .await?;
    let mut notes = sqlx::query!(
        r#"SELECT a.status_id, a.path, a.line_start, a.line_end, a.severity, a.category, a.message
           FROM status_annotations a JOIN commit_statuses s ON s.id = a.status_id
           WHERE s.repo_id = $1 AND s.commit_oid = $2
           ORDER BY a.status_id, a.ordinal"#,
        repo.as_uuid(),
        oid
    )
    .fetch_all(exec)
    .await?;
    let mut annotations = std::collections::HashMap::<uuid::Uuid, Vec<Annotation>>::new();
    for n in notes.drain(..) {
        annotations
            .entry(n.status_id)
            .or_default()
            .push(Annotation {
                path: n.path,
                line_start: n.line_start,
                line_end: n.line_end,
                severity: n.severity,
                category: n.category,
                message: n.message,
            });
    }
    Ok(rows
        .into_iter()
        .map(|r| Status {
            annotations: annotations.remove(&r.id).unwrap_or_default(),
            affected_targets: r.affected_targets,
            id: r.id,
            commit_oid: r.commit_oid,
            context: r.context,
            state: r.state,
            description: r.description,
            target_url: r.target_url,
            is_ci: r.is_ci,
            ci_event: r.ci_event,
            run: r.run.map(|number| StatusRun {
                number,
                job: r.ci_job,
            }),
            after_failure: r.after_failure,
            tries: r.tries.unwrap_or_default(),
            is_by_job: r.is_by_job,
            reporter_id: r.reporter_id.map(UserId::from_uuid),
            reporter: r.reporter,
            origin: crate::origin(&r.origin),
            created_at: r.created_at,
        })
        .collect())
}
