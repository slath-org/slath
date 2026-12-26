// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Which earlier runs say how long a job takes.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use slath_core::ids::RepoId;
use slath_db::ci_runs::{self, RunFilter};
use slath_db::ci_times::earlier;
use sqlx::PgPool;
use uuid::Uuid;

async fn repository(pool: &PgPool, name: &str) -> RepoId {
    let repo = RepoId::new();
    sqlx::query(
        "WITH space AS (
             INSERT INTO namespaces (id, name, kind) VALUES ($1, $2, 'org') RETURNING id)
         INSERT INTO repositories (id, namespace_id, name, visibility, fork_network_id,
             description_origin)
         SELECT $3, id, 'app', 'private', id, 'writer' FROM space",
    )
    .bind(Uuid::now_v7())
    .bind(name)
    .bind(repo.as_uuid())
    .execute(pool)
    .await
    .unwrap();
    repo
}

/// A run whose jobs each waited 5 seconds: their key, the values of their
/// matrix, how many seconds they took, and how they ended.
async fn run(
    pool: &PgPool,
    repo: RepoId,
    (number, path, branch): (i32, &str, &str),
    jobs: &[(&str, Option<&str>, i32, &str)],
) {
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO workflow_runs (id, repo_id, number, trigger_key, workflow_path,
             workflow_name, workflow_blob_oid, commit_oid, ref, event, trust, contexts, state,
             started_at, finished_at)
         VALUES ($1, $2, $3, 'push:' || $3, $4, 'CI', repeat('1', 40), repeat('2', 40),
             convert_to('refs/heads/' || $5, 'UTF8'), 'push', 'trusted', '{}', 'success',
             now(), now())",
    )
    .bind(id)
    .bind(repo.as_uuid())
    .bind(number)
    .bind(path)
    .bind(branch)
    .execute(pool)
    .await
    .unwrap();
    for (position, (key, matrix, took, state)) in (0..).zip(jobs) {
        sqlx::query(
            "INSERT INTO workflow_jobs (run_id, key, position, needs) VALUES ($1, $2, $3, '{}')
             ON CONFLICT DO NOTHING",
        )
        .bind(id)
        .bind(key)
        .bind(position)
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO ci_jobs (id, run_id, key, repo_id, trust, position, name, context,
                 labels, payload, matrix, strategy, continue_on_error, timeout_minutes, state,
                 queued_at, started_at, finished_at)
             VALUES (gen_random_uuid(), $1, $2, $3, 'trusted', $4, $2 || $4, 'CI / ' || $2 || $4,
                 '{linux}', '{}', $5::jsonb, '{}', false, 60, $7, now() - interval '5 seconds',
                 now(), now() + make_interval(secs => $6))",
        )
        .bind(id)
        .bind(key)
        .bind(repo.as_uuid())
        .bind(position)
        .bind(matrix)
        .bind(took)
        .bind(state)
        .execute(pool)
        .await
        .unwrap();
    }
}

/// What the run with this number sees: key, matrix, and the times in order.
async fn seen(pool: &PgPool, repo: RepoId, number: i32, is_whole: bool) -> Vec<(String, i64)> {
    let filter = RunFilter {
        number: Some(number),
        ..RunFilter::default()
    };
    let runs = ci_runs::list(pool, repo, filter, (0, 1)).await.unwrap();
    let mut all: Vec<_> = earlier(pool, repo, &runs[0])
        .await
        .unwrap()
        .into_iter()
        .filter(|job| job.is_whole == is_whole)
        .map(|job| {
            assert_eq!(job.waited, 5);
            (
                format!("{}{}", job.key, job.matrix.unwrap_or_default()),
                job.took,
            )
        })
        .collect();
    all.sort();
    all
}

#[sqlx::test(migrations = "../../migrations")]
async fn conf_ci_23_only_successful_jobs_of_the_same_workflow_count(pool: PgPool) {
    let (repo, other) = (
        repository(&pool, "acme").await,
        repository(&pool, "other").await,
    );
    run(
        &pool,
        repo,
        (1, "a.yml", "main"),
        &[("build", None, 60, "success")],
    )
    .await;
    run(
        &pool,
        repo,
        (2, "b.yml", "main"),
        &[("build", None, 1, "success")],
    )
    .await;
    run(
        &pool,
        repo,
        (3, "a.yml", "main"),
        &[("build", None, 2, "failure")],
    )
    .await;
    let jobs = [
        ("build", None, 70, "success"),
        ("lint", None, 3, "cancelled"),
    ];
    run(&pool, repo, (4, "a.yml", "topic"), &jobs).await;
    run(&pool, repo, (5, "a.yml", "main"), &[]).await;
    // One that came later doesn't change what this one is told.
    run(
        &pool,
        repo,
        (6, "a.yml", "main"),
        &[("build", None, 9, "success")],
    )
    .await;
    run(
        &pool,
        other,
        (1, "a.yml", "main"),
        &[("build", None, 8, "success")],
    )
    .await;
    let expected = [("build".to_owned(), 60), ("build".to_owned(), 70)];
    assert_eq!(seen(&pool, repo, 5, false).await, expected);
    assert_eq!(seen(&pool, repo, 5, true).await, expected);
}

#[sqlx::test(migrations = "../../migrations")]
async fn conf_ci_23_the_last_ten_count_those_of_the_same_branch_first(pool: PgPool) {
    let repo = repository(&pool, "acme").await;
    for number in 1..=20 {
        // The oldest four are of the same branch.
        let branch = if number <= 4 { "main" } else { "topic" };
        let job = [("build", None, number, "success")];
        run(&pool, repo, (number, "a.yml", branch), &job).await;
    }
    run(&pool, repo, (21, "a.yml", "main"), &[]).await;
    let times = seen(&pool, repo, 21, false).await.into_iter();
    let times: Vec<i64> = times.map(|(_, took)| took).collect();
    assert_eq!(times, [1, 2, 3, 4, 15, 16, 17, 18, 19, 20]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn conf_ci_23_each_combination_of_a_matrix_has_its_own_times(pool: PgPool) {
    let repo = repository(&pool, "acme").await;
    let slow = r#"{"os": "old", "db": 17}"#;
    let jobs = [
        ("test", Some(slow), 90, "success"),
        ("test", Some(r#"{"os": "new", "db": 18}"#), 20, "success"),
    ];
    run(&pool, repo, (1, "a.yml", "main"), &jobs).await;
    // The same values in another order and at another place, and one that
    // failed: what's left of the matrix isn't the whole.
    let jobs = [
        ("test", Some(r#"{"os": "new", "db": 18}"#), 1, "failure"),
        ("test", Some(r#"{"db": 17, "os": "old"}"#), 80, "success"),
    ];
    run(&pool, repo, (2, "a.yml", "main"), &jobs).await;
    run(&pool, repo, (3, "a.yml", "main"), &[]).await;
    let old = r#"test{"db": 17, "os": "old"}"#.to_owned();
    let new = r#"test{"db": 18, "os": "new"}"#.to_owned();
    let expected = [(old.clone(), 80), (old, 90), (new, 20)];
    assert_eq!(seen(&pool, repo, 3, false).await, expected);
    assert_eq!(seen(&pool, repo, 3, true).await, [("test".to_owned(), 90)]);
}

/// A job that ran twice in a run counts twice, and not as one that took from
/// its first start to its last end.
#[sqlx::test(migrations = "../../migrations")]
async fn conf_ci_24_each_attempt_of_a_job_counts_once(pool: PgPool) {
    let repo = repository(&pool, "acme").await;
    let job = [("build", None, 60, "success")];
    run(&pool, repo, (1, "a.yml", "main"), &job).await;
    for again in [
        "UPDATE workflow_runs SET attempt = 2",
        "UPDATE workflow_jobs SET replaced_in = 2",
        "UPDATE ci_jobs SET replaced_in = 2",
        "INSERT INTO workflow_jobs (run_id, key, position, needs, run_attempt)
         SELECT run_id, key, position, needs, 2 FROM workflow_jobs",
        "INSERT INTO ci_jobs (id, run_id, key, repo_id, trust, position, name, context, labels,
             payload, strategy, continue_on_error, timeout_minutes, state, run_attempt,
             queued_at, started_at, finished_at)
         SELECT gen_random_uuid(), run_id, key, repo_id, trust, position, name, context, labels,
             payload, strategy, continue_on_error, timeout_minutes, state, 2,
             queued_at + interval '1 day', started_at + interval '1 day',
             finished_at + interval '1 day 10 seconds' FROM ci_jobs",
    ] {
        sqlx::query(again).execute(&pool).await.unwrap();
    }
    run(&pool, repo, (2, "a.yml", "main"), &[]).await;
    let expected = [("build".to_owned(), 60), ("build".to_owned(), 70)];
    assert_eq!(seen(&pool, repo, 2, false).await, expected);
    assert_eq!(seen(&pool, repo, 2, true).await, expected);
}
