// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! CI runs and their jobs as the database keeps them.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use serde_json::{Value, json};
use slath_core::ids::RepoId;
use slath_db::ci_runs::{self, NewFileJob, NewJob, NewRun};
use sqlx::{PgPool, Row};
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
        actor_id: None,
        mr: None,
        trust: "external",
        contexts,
        state: "running",
        error: None,
    }
}

fn job(name: &str, context: &str) -> NewJob {
    NewJob {
        id: Uuid::now_v7(),
        name: name.to_owned(),
        context: context.to_owned(),
        labels: vec!["linux".to_owned(), "x86-64".to_owned()],
        payload: json!({"steps": [{"run": "make, \"all\" {}"}]}),
        matrix: None,
        strategy: json!({"job-total": 2}),
        continue_on_error: false,
        timeout_minutes: 60,
        concurrency_group: None,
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
        job("test (b)", "ci/CI/test b"),
        job("test (a)", "ci/CI/test a"),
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
    let jobs = [job("test (a)", "ci/CI/test"), job("test (b)", "ci/CI/test")];
    let refused = ci_runs::queue(&mut tx, id, "test", (true, None), &jobs).await;
    let error = format!("{:?}", refused.unwrap_err());
    assert!(error.contains("ci_jobs_run_id_context_key"), "{error}");
}
