// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Jobs without a server: their files stay in directories of this machine.
#![allow(clippy::unwrap_used)]

// Not everything in it is for these tests.
#[allow(dead_code)]
mod common;

use std::path::Path;
use std::sync::Arc;

use common::{Done, Job, printed, run, with};
use serde_json::{Value, json};
use slath_runner_lib::store::Local;

fn uses(action: &str, id: &str, with: &Value) -> Value {
    let with = with.as_object().unwrap().iter();
    let with: Vec<Value> = with
        .map(|(name, value)| json!({"name": name, "value": value}))
        .collect();
    let built_in = json!({"built_in": format!("actions/{action}")});
    json!({"id": id, "action": {"use": {"action": built_in, "with": with}}})
}

/// Runs jobs of one run, one after the other.
fn jobs(directory: &Path, run: &str, jobs: &[Value]) -> Vec<Done> {
    let store = Local::new(directory.join(run), directory.join("caches"));
    let store = Arc::new(store);
    let one = |steps: &Value| {
        let mut job = Job::new(steps);
        job.store = Some(store.clone());
        job.run()
    };
    jobs.iter().map(one).collect()
}

#[test]
fn conf_ci_21_artifacts_and_caches_work_without_a_server() {
    let directory = tempfile::tempdir().unwrap();
    let cache = json!({"path": "~/.deps", "key": "deps-1", "restore-keys": "deps-"});
    let hit = json!([{"name": "HIT", "value": "${{ steps.deps.outputs.cache-hit }}"}]);
    let build = json!([
        uses("cache", "deps", &cache),
        with(
            "echo \"hit: $HIT.\"; cat ~/.deps/a || true",
            json!({"env": hit})
        ),
        run(
            "mkdir -p ~/.deps out/sub; echo fetched > ~/.deps/a; echo one > out/1; echo two > out/sub/2"
        ),
        uses(
            "upload-artifact",
            "up",
            &json!({"name": "out", "path": "out"})
        ),
        uses(
            "upload-artifact",
            "again",
            &json!({"name": "one", "path": "out/1"})
        ),
    ]);
    let test = json!([
        uses("download-artifact", "down", &json!({"path": "in"})),
        run("cat in/out/1 in/out/sub/2 in/one/1"),
    ]);
    let done = jobs(directory.path(), "first", &[build.clone(), test.clone()]);
    for done in &done {
        assert!(
            done.outcomes.iter().all(|o| o.starts_with("Success")),
            "{:?}",
            done.log
        );
    }
    assert!(printed(&done[0]).contains(&"hit: ."), "{:?}", done[0].log);
    let lines = printed(&done[1]);
    assert!(lines.ends_with(&["one", "two", "one"]), "{lines:?}");
    let kept = directory.path().join("first");
    assert!(kept.join("out/out.zip").is_file());
    assert_eq!(
        std::fs::read_to_string(kept.join("one/1")).unwrap(),
        "one\n"
    );

    // The next run has the cache but not the artifacts.
    let done = jobs(directory.path(), "second", &[test, build]);
    assert_eq!(done[0].outcomes[1], "Failure 1", "{:?}", done[0].log);
    let lines = printed(&done[1]);
    assert!(
        lines.contains(&"hit: true.") && lines.contains(&"fetched"),
        "{lines:?}"
    );
}
