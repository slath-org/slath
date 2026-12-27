// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The attempts of a CI run. Running again doesn't copy anything: the jobs
//! that run again get new rows, and the old ones say by which attempt they
//! were replaced.

use serde_json::Value;
use slath_core::ids::{RunId, UserId};
use sqlx::PgExecutor;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::DbError;

/// In place of an attempt's number: whichever is the newest.
pub const NEWEST: i32 = i32::MAX;

/// What a run that has ended starts again with.
#[derive(Debug)]
pub struct NewAttempt<'a> {
    pub by: UserId,
    /// `all` or `failed`.
    pub jobs: &'a str,
    /// The jobs of the file that run again.
    pub keys: &'a [String],
    /// Those of them of which only the combinations of the matrix that
    /// didn't pass run again.
    pub keeping: &'a [String],
    pub contexts: &'a Value,
    /// On whose word it's trusted, or `None` if it's external.
    pub vouched_by: Option<&'a [UserId]>,
    /// Whose code it is, if it only gets runners for one job.
    pub isolated_for: Option<&'a [UserId]>,
    /// `waiting` or `awaiting_approval`.
    pub state: &'a str,
}

/// Starts the next attempt of a run, and returns its number. The caller
/// holds the run, which has ended. It keeps its approval, since that is for
/// the commit, and leaves its group, which it has to enter again.
pub async fn begin(
    tx: &mut sqlx::PgConnection,
    id: RunId,
    new: &NewAttempt<'_>,
) -> Result<i32, DbError> {
    let run = id.as_uuid();
    sqlx::query!(
        "INSERT INTO workflow_run_attempts
             (run_id, attempt, started_by, jobs, trust, state, created_at, started_at, finished_at)
         SELECT id, attempt, attempt_by, attempt_jobs, trust, state, COALESCE(attempt_at, created_at),
             started_at, finished_at
         FROM workflow_runs WHERE id = $1",
        run
    )
    .execute(&mut *tx)
    .await?;
    let trust = if new.vouched_by.is_some() {
        "trusted"
    } else {
        "external"
    };
    let ids = |people: &[UserId]| people.iter().map(|id| *id.as_uuid()).collect();
    let vouched_by: Option<Vec<Uuid>> = new.vouched_by.map(ids);
    let isolated_for: Option<Vec<Uuid>> = new.isolated_for.map(ids);
    let attempt = sqlx::query_scalar!(
        "UPDATE workflow_runs SET attempt = attempt + 1, attempt_by = $2, attempt_at = now(),
             attempt_jobs = $3, contexts = $4, trust = $5, vouched_by = $6, state = $7,
             error = NULL, concurrency_group = NULL, cancel_requested_at = NULL,
             cancel_requested_by = NULL, started_at = NULL, finished_at = NULL,
             isolated_for = $8, withheld_secrets = '{}', work_order_id = NULL
         WHERE id = $1 RETURNING attempt",
        run,
        new.by.as_uuid(),
        new.jobs,
        new.contexts,
        trust,
        vouched_by.as_deref() as Option<&[Uuid]>,
        new.state,
        isolated_for.as_deref() as Option<&[Uuid]>
    )
    .fetch_one(&mut *tx)
    .await?;
    crate::ci_runs::note_order(&mut *tx, id, new.by).await?;
    sqlx::query!(
        "UPDATE ci_artifacts a SET replaced_in = $3 FROM ci_jobs j
         WHERE a.run_id = $1 AND a.replaced_in IS NULL AND j.id = a.job_id AND j.key = ANY($2)
             AND NOT (j.key = ANY($4) AND j.matrix IS NOT NULL AND j.state = 'success')",
        run,
        new.keys,
        attempt,
        new.keeping
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE ci_jobs SET replaced_in = $3
         WHERE run_id = $1 AND replaced_in IS NULL AND key = ANY($2)
             AND NOT (key = ANY($4) AND matrix IS NOT NULL AND state = 'success')",
        run,
        new.keys,
        attempt,
        new.keeping
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE workflow_jobs SET replaced_in = $3
         WHERE run_id = $1 AND replaced_in IS NULL AND key = ANY($2)",
        run,
        new.keys,
        attempt
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO workflow_jobs (run_id, key, position, needs, run_attempt)
         SELECT run_id, key, position, needs, $2 FROM workflow_jobs
         WHERE run_id = $1 AND replaced_in = $2",
        run,
        attempt
    )
    .execute(&mut *tx)
    .await?;
    Ok(attempt)
}

/// Takes back what counted of a job of the file from earlier attempts,
/// except for these positions of its matrix.
pub async fn replace(
    tx: &mut sqlx::PgConnection,
    run: RunId,
    key: &str,
    except: &[i32],
) -> Result<(), DbError> {
    sqlx::query!(
        "UPDATE ci_artifacts a SET replaced_in = r.attempt
         FROM ci_jobs j JOIN workflow_runs r ON r.id = j.run_id
         WHERE a.run_id = $1 AND a.replaced_in IS NULL AND j.id = a.job_id AND j.key = $2
             AND j.replaced_in IS NULL AND j.position <> ALL($3)",
        run.as_uuid(),
        key,
        except
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE ci_jobs j SET replaced_in = r.attempt FROM workflow_runs r
         WHERE j.run_id = $1 AND r.id = j.run_id AND j.key = $2
             AND j.replaced_in IS NULL AND j.position <> ALL($3)",
        run.as_uuid(),
        key,
        except
    )
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// An attempt of a run, as its page and the API tell it.
#[derive(Debug, Clone)]
pub struct AttemptInfo {
    pub attempt: i32,
    /// Missing for the first one, and if the account was deleted.
    pub started_by: Option<String>,
    /// `all` or `failed`; missing for the first one.
    pub jobs: Option<String>,
    pub trust: String,
    pub state: String,
    pub created_at: OffsetDateTime,
    pub started_at: Option<OffsetDateTime>,
    pub finished_at: Option<OffsetDateTime>,
}

/// All attempts of a run, the first one first.
pub async fn list(exec: impl PgExecutor<'_>, run: RunId) -> Result<Vec<AttemptInfo>, DbError> {
    Ok(sqlx::query_as!(
        AttemptInfo,
        r#"SELECT a.attempt AS "attempt!", n.name::text AS started_by, a.jobs, a.trust AS "trust!",
             a.state AS "state!", a.created_at AS "created_at!", a.started_at, a.finished_at
         FROM (
             SELECT attempt, started_by, jobs, trust, state, created_at, started_at, finished_at
             FROM workflow_run_attempts WHERE run_id = $1
             UNION ALL
             SELECT attempt, attempt_by, attempt_jobs, trust, state,
                 COALESCE(attempt_at, created_at), started_at, finished_at
             FROM workflow_runs WHERE id = $1
         ) a
         LEFT JOIN users u ON u.id = a.started_by AND u.state <> 'deleted'
         LEFT JOIN namespaces n ON n.id = u.namespace_id
         ORDER BY a.attempt"#,
        run.as_uuid()
    )
    .fetch_all(exec)
    .await?)
}
