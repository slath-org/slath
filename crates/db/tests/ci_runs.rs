// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! CI runs and their jobs as the database keeps them.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use serde_json::{Value, json};
use slath_core::ids::{RepoId, UserId};
use slath_db::ci_attempts::{self, NewAttempt};
use slath_db::ci_runs::{self, GroupRun, NewFileJob, NewJob, NewRun};
use sqlx::{PgPool, Row};
use time::OffsetDateTime;
use uuid::Uuid;

async fn repository(pool: &PgPool) -> RepoId {
    let (namespace, repo) = (Uuid::now_v7(), RepoId::new());
    sqlx::query("INSERT INTO namespaces (id, name, kind) VALUES ($1, 'acme', 'org')")
        .bind(namespace)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO repositories (id, namespace_id, name, visibility, fork_network_id,
             description_origin)
         VALUES ($1, $2, 'app', 'private', $1, 'writer')",
    )
    .bind(repo.as_uuid())
    .bind(namespace)
    .execute(pool)
    .await
    .unwrap();
    repo
}

fn run<'a>(repo: RepoId, trigger: &'a str, path: &'a str, contexts: &'a Value) -> NewRun<'a> {
    NewRun {
        repo_id: repo,
        trigger_key: trigger,
        workflow_path: path,
        workflow_name: "CI",
        workflow_blob_oid: "1111111111111111111111111111111111111111",
        commit_oid: "2222222222222222222222222222222222222222",
        ref_name: b"refs/heads/main",
        event: "push",
        triggered_at: OffsetDateTime::UNIX_EPOCH,
        actor_id: None,
        mr: None,
        vouched_by: None,
        isolated_for: None,
        withheld_secrets: &[],
        approval: None,
        changed_tests: None,
        contexts,
        state: "running",
        error: None,
    }
}

fn job(position: i32, name: &str, context: &str) -> NewJob {
    NewJob {
        id: Uuid::now_v7(),
        position,
        name: name.to_owned(),
        context: context.to_owned(),
        labels: vec!["linux".to_owned(), "x86-64".to_owned()],
        payload: json!({"steps": [{"run": "make, \"all\" {}"}]}),
        step_names: vec!["Run make, \"all\" {}".to_owned()],
        matrix: None,
        strategy: json!({"job-total": 2}),
        continue_on_error: false,
        timeout_minutes: 60,
        concurrency_group: None,
        cancel_in_progress: false,
        token_scopes: vec!["repo:read".to_owned()],
        wants_identity: false,
        needs_containers: false,
    }
}

/// A trigger that failed halfway is tried again as a whole.
#[sqlx::test(migrations = "../../migrations")]
async fn a_trigger_starts_each_workflow_once(pool: PgPool) {
    let repo = repository(&pool).await;
    let none = json!({});
    let mut numbers = Vec::new();
    for (trigger, path) in [
        ("push:1", "a.yml"),
        ("push:1", "b.yml"),
        ("push:1", "a.yml"),
        ("push:2", "a.yml"),
    ] {
        let mut tx = pool.begin().await.unwrap();
        let new = ci_runs::insert(&mut tx, &run(repo, trigger, path, &none), &[]).await;
        tx.commit().await.unwrap();
        numbers.push(new.unwrap().map(|(_, number)| number));
    }
    assert_eq!(numbers, [Some(1), Some(2), None, Some(3)]);

    // Also if both are at it at the same time.
    let start = async || {
        let mut tx = pool.begin().await.unwrap();
        let new = ci_runs::insert(&mut tx, &run(repo, "push:3", "a.yml", &none), &[]).await;
        tx.commit().await.unwrap();
        new.unwrap().is_some()
    };
    let (a, b, c) = tokio::join!(start(), start(), start());
    assert_eq!([a, b, c].iter().filter(|new| **new).count(), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn jobs_keep_their_order_and_what_their_runner_gets(pool: PgPool) {
    let repo = repository(&pool).await;
    let contexts = json!({"github": {"event_name": "push"}});
    let needs = ["lint".to_owned(), "a, b".to_owned()];
    let file = [
        NewFileJob {
            key: "test",
            needs: &needs,
        },
        NewFileJob {
            key: "lint",
            needs: &[],
        },
    ];
    let mut tx = pool.begin().await.unwrap();
    let new = run(repo, "push:1", "a.yml", &contexts);
    let (id, _) = ci_runs::insert(&mut tx, &new, &file)
        .await
        .unwrap()
        .unwrap();
    let locked = ci_runs::lock(&mut tx, id).await.unwrap().unwrap();
    assert_eq!((locked.contexts, locked.repo_id), (contexts.clone(), repo));

    let mut jobs = [
        job(0, "test (b)", "ci/CI/test b"),
        job(1, "test (a)", "ci/CI/test a"),
    ];
    jobs[1].matrix = Some(json!({"os": "a"}));
    ci_runs::queue(&mut tx, id, "test", (false, Some(1)), &jobs)
        .await
        .unwrap();
    let rows = sqlx::query("SELECT * FROM ci_jobs WHERE run_id = $1 ORDER BY position")
        .bind(id.as_uuid())
        .fetch_all(&mut *tx)
        .await
        .unwrap();
    assert_eq!(rows.len(), 2);
    for (row, job) in rows.iter().zip(&jobs) {
        assert_eq!(row.get::<Uuid, _>("id"), job.id);
        assert_eq!(row.get::<String, _>("name"), job.name);
        assert_eq!(row.get::<Vec<String>, _>("labels"), job.labels);
        assert_eq!(row.get::<Value, _>("payload"), job.payload);
        assert_eq!(row.get::<Option<Value>, _>("matrix"), job.matrix);
        assert_eq!(row.get::<Uuid, _>("repo_id"), *repo.as_uuid());
        // Whose code it runs is that of the run.
        assert_eq!(row.get::<String, _>("trust"), "external");
        assert_eq!(row.get::<String, _>("state"), "queued");
    }

    let outputs = json!({"version": "1"});
    let finish = async |tx: &mut sqlx::PgConnection, outcome| {
        ci_runs::finish_file_job(tx, id, "lint", outcome, &outputs, None)
            .await
            .unwrap()
    };
    assert!(finish(&mut tx, "success").await);
    assert!(!finish(&mut tx, "failure").await);
    let found = ci_runs::file_jobs(&mut *tx, id).await.unwrap();
    let found: Vec<_> = found
        .iter()
        .map(|j| (j.key.as_str(), j.outcome.as_deref(), &j.outputs))
        .collect();
    let empty = json!({});
    assert_eq!(
        found,
        [("test", None, &empty), ("lint", Some("success"), &outputs)]
    );
    let stored: Vec<String> =
        sqlx::query_scalar("SELECT needs FROM workflow_jobs WHERE run_id = $1 AND key = 'test'")
            .bind(id.as_uuid())
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    assert_eq!(stored, needs);
}

/// A job that passes must not hide the failure of another.
#[sqlx::test(migrations = "../../migrations")]
async fn two_jobs_of_a_run_never_share_a_status(pool: PgPool) {
    let repo = repository(&pool).await;
    let none = json!({});
    let mut tx = pool.begin().await.unwrap();
    let file = [NewFileJob {
        key: "test",
        needs: &[],
    }];
    let new = run(repo, "push:1", "a.yml", &none);
    let (id, _) = ci_runs::insert(&mut tx, &new, &file)
        .await
        .unwrap()
        .unwrap();
    let jobs = [
        job(0, "test (a)", "ci/CI/test"),
        job(1, "test (b)", "ci/CI/test"),
    ];
    let refused = ci_runs::queue(&mut tx, id, "test", (true, None), &jobs).await;
    let error = format!("{:?}", refused.unwrap_err());
    assert!(error.contains("ci_jobs_newest_context"), "{error}");
}

/// Deployments must never overlap, whatever the code does.
#[sqlx::test(migrations = "../../migrations")]
async fn conf_ci_01_one_run_of_a_group_runs_and_one_waits(pool: PgPool) {
    let repo = repository(&pool).await;
    let none = json!({});
    let mut runs = Vec::new();
    // The third push was the first, but its run is created last.
    for (trigger, minute) in [("push:1", 1), ("push:2", 2), ("push:3", 0)] {
        let mut tx = pool.begin().await.unwrap();
        let new = NewRun {
            state: "waiting",
            triggered_at: OffsetDateTime::UNIX_EPOCH + time::Duration::minutes(minute),
            ..run(repo, trigger, "a.yml", &none)
        };
        let (id, _) = ci_runs::insert(&mut tx, &new, &[]).await.unwrap().unwrap();
        tx.commit().await.unwrap();
        runs.push(id);
    }
    let [first, second, late] = runs[..] else {
        panic!("three runs");
    };
    ci_runs::join_group(&pool, first, "deploy").await.unwrap();
    assert!(ci_runs::start(&pool, first).await.unwrap());
    assert!(!ci_runs::start(&pool, first).await.unwrap());
    ci_runs::join_group(&pool, second, "deploy").await.unwrap();

    let others = ci_runs::others_in_group(&pool, late, "deploy").await;
    let mut others = others.unwrap();
    others.sort_by_key(|other| other.state.clone());
    let of = |id, state: &str| GroupRun {
        id,
        state: state.to_owned(),
        is_newer: true,
    };
    assert_eq!(others, [of(first, "running"), of(second, "waiting")]);
    let others = ci_runs::others_in_group(&pool, second, "deploy").await;
    assert!(!others.unwrap()[0].is_newer);
    let elsewhere = ci_runs::others_in_group(&pool, second, "test").await;
    assert_eq!(elsewhere.unwrap(), []);

    let refused = |done: Result<(), String>| {
        let error = done.unwrap_err();
        assert!(error.contains("workflow_runs_group"), "{error}");
    };
    let second_waits = ci_runs::join_group(&pool, late, "deploy").await;
    refused(second_waits.map_err(|e| format!("{e:?}")));
    let second_runs = ci_runs::start(&pool, second).await.map(|_| ());
    refused(second_runs.map_err(|e| format!("{e:?}")));

    // Once the first has ended, the next can run.
    let mut tx = pool.begin().await.unwrap();
    assert!(
        ci_runs::finish(&mut tx, first, "success", None)
            .await
            .unwrap()
    );
    assert!(
        !ci_runs::finish(&mut tx, first, "failure", None)
            .await
            .unwrap()
    );
    tx.commit().await.unwrap();
    let next = ci_runs::waiting_in_group(&pool, (repo, "external"), "deploy").await;
    assert_eq!(next.unwrap(), Some(second));
    assert!(ci_runs::start(&pool, second).await.unwrap());
    ci_runs::join_group(&pool, late, "deploy").await.unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_run_that_should_stop_hands_out_no_more_jobs(pool: PgPool) {
    let repo = repository(&pool).await;
    let none = json!({});
    let mut tx = pool.begin().await.unwrap();
    let file = [NewFileJob {
        key: "test",
        needs: &[],
    }];
    let new = run(repo, "push:1", "a.yml", &none);
    let (id, _) = ci_runs::insert(&mut tx, &new, &file)
        .await
        .unwrap()
        .unwrap();
    let jobs = [job(0, "test (a)", "ci/CI/a"), job(1, "test (b)", "ci/CI/b")];
    ci_runs::queue(&mut tx, id, "test", (true, None), &jobs)
        .await
        .unwrap();
    sqlx::query("UPDATE ci_jobs SET state = 'running' WHERE position = 0")
        .execute(&mut *tx)
        .await
        .unwrap();
    assert!(ci_runs::request_cancel(&mut tx, id, None).await.unwrap());
    assert!(!ci_runs::request_cancel(&mut tx, id, None).await.unwrap());
    let states: Vec<String> = sqlx::query_scalar("SELECT state FROM ci_jobs ORDER BY position")
        .fetch_all(&mut *tx)
        .await
        .unwrap();
    assert_eq!(states, ["running", "cancelled"]);
    let run = ci_runs::lock(&mut tx, id).await.unwrap().unwrap();
    assert!(run.cancel_requested_at.is_some());
    assert_eq!(run.state, "running");
}

#[sqlx::test(migrations = "../../migrations")]
async fn runs_that_nothing_takes_further_are_found(pool: PgPool) {
    let repo = repository(&pool).await;
    let none = json!({});
    let mut runs = Vec::new();
    for (trigger, state) in [
        ("holds", "running"),
        ("waits", "waiting"),
        ("idle", "running"),
        ("approval", "awaiting_approval"),
    ] {
        let mut tx = pool.begin().await.unwrap();
        let new = NewRun {
            state,
            ..run(repo, trigger, "a.yml", &none)
        };
        let jobs = [NewFileJob {
            key: "build",
            needs: &[],
        }];
        let (id, _) = ci_runs::insert(&mut tx, &new, &jobs)
            .await
            .unwrap()
            .unwrap();
        tx.commit().await.unwrap();
        runs.push(id);
    }
    let [holds, waits, idle, _] = runs[..] else {
        panic!("four runs");
    };
    ci_runs::join_group(&pool, holds, "deploy").await.unwrap();
    ci_runs::join_group(&pool, waits, "deploy").await.unwrap();
    let mut tx = pool.begin().await.unwrap();
    ci_runs::queue(
        &mut tx,
        holds,
        "build",
        (true, None),
        &[job(0, "build", "ci/a")],
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let later = OffsetDateTime::now_utc() + time::Duration::hours(1);
    let stuck = async |before| ci_runs::stuck(&pool, before, 10).await.unwrap();
    assert_eq!(stuck(later).await, [idle]);
    assert_eq!(stuck(OffsetDateTime::UNIX_EPOCH).await, []);
    // Its last job has ended, but nobody has looked.
    sqlx::query("UPDATE ci_jobs SET state = 'success', finished_at = now()")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(stuck(later).await, [holds, idle]);
    let mut tx = pool.begin().await.unwrap();
    ci_runs::finish(&mut tx, holds, "success", None)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(stuck(later).await, [waits, idle]);
}

/// A run is kept from the end of its newest attempt, or from when that began
/// to wait for a person, however old the run itself is.
#[sqlx::test(migrations = "../../migrations")]
async fn conf_ci_24_a_run_is_kept_from_its_newest_attempt(pool: PgPool) {
    let repo = repository(&pool).await;
    let (none, person) = (json!({}), UserId::new());
    sqlx::query(
        "WITH n AS (INSERT INTO namespaces (id, name, kind)
                    VALUES (gen_random_uuid(), 'alice', 'user') RETURNING id)
         INSERT INTO users (id, namespace_id, kind) SELECT $1, id, 'human' FROM n",
    )
    .bind(person.as_uuid())
    .execute(&pool)
    .await
    .unwrap();
    let mut tx = pool.begin().await.unwrap();
    for trigger in ["ended", "again", "waits"] {
        let new = run(repo, trigger, "a.yml", &none);
        let (id, _) = ci_runs::insert(&mut tx, &new, &[]).await.unwrap().unwrap();
        sqlx::query(
            "UPDATE workflow_runs SET state = 'failure', created_at = now() - interval '9 days',
                 started_at = now() - interval '9 days', finished_at = now() - interval '9 days'
             WHERE id = $1",
        )
        .bind(id.as_uuid())
        .execute(&mut *tx)
        .await
        .unwrap();
        if trigger == "ended" {
            continue;
        }
        let attempt = NewAttempt {
            by: person,
            jobs: "all",
            keys: &[],
            keeping: &[],
            contexts: &none,
            vouched_by: None,
            isolated_for: None,
            state: "awaiting_approval",
        };
        ci_attempts::begin(&mut tx, id, &attempt).await.unwrap();
    }
    tx.commit().await.unwrap();
    sqlx::query(
        "UPDATE workflow_runs SET state = 'failure', finished_at = now() WHERE trigger_key = 'again'",
    )
    .execute(&pool)
    .await
    .unwrap();
    let left = async |days| {
        ci_runs::purge(&pool, days, 100).await.unwrap();
        sqlx::query_scalar::<_, String>("SELECT trigger_key FROM workflow_runs ORDER BY number")
            .fetch_all(&pool)
            .await
            .unwrap()
    };
    assert_eq!(left(10).await, ["ended", "again", "waits"]);
    assert_eq!(left(8).await, ["again", "waits"]);
    sqlx::query("UPDATE workflow_runs SET attempt_at = now() - interval '9 days'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(left(8).await, ["again"]);
}
