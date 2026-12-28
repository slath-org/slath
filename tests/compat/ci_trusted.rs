// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Jobs that only run on machines which take no code from outside. They say
//! so while they wait.

use serde_json::{Value, json};
use slath_tests::server::GitClient;

use crate::ci_mr_runs::open_from_fork;
use crate::ci_runs::settled;
use crate::ci_tasks::{name, next, register};
use crate::work_orders::World;

const CONFIG: &str = "[ci]\nenabled = true\n[limits]\nci_task_wait = \"1s\"\n";

const IMAGES: &str = "\
name: Check
on: pull_request
jobs:
  test: {runs-on: linux, steps: [{run: make test}]}
  image:
    runs-on: docker
    steps: [{run: 'make image', env: {HOST: '${{ vars.HOST }}', KEY: '${{ secrets.KEY }}'}}]
  done: {runs-on: linux, needs: [test, image], if: always(), steps: [{run: echo done}]}
";

/// Dave's merge request, a runner for everyone's code, and a machine for
/// trusted jobs only.
struct Outside {
    w: World,
    host: String,
}

impl Outside {
    fn start() -> Self {
        let w = World::start_with(CONFIG);
        let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
        open_from_fork(&w, &git, &tmp.path().join("work"), IMAGES);
        register(&w, &json!({"name": "container", "labels": ["linux"]}));
        let host = json!({"name": "host", "labels": ["docker"], "mode": "host"});
        let host = register(&w, &host);
        w.s.db
            .execute("UPDATE runners SET accepts_external = true WHERE name = 'container'");
        Self { w, host }
    }

    fn approve(&self) {
        let r = self.w.api(&self.w.bob, "POST", "/runs/1/approve", None);
        assert_eq!(r.status, 200, "{}", r.body);
        settled(&self.w.s);
    }

    /// The newest state and words of a check.
    fn check(&self, job: &str) -> String {
        self.w.s.db.query_one(&format!(
            "SELECT concat_ws(': ', state, description) FROM commit_statuses
             WHERE context = 'ci/Check/{job}' ORDER BY id DESC LIMIT 1"
        ))
    }
}

#[test]
fn conf_ci_17_a_job_waits_and_says_that_it_needs_a_trusted_run() {
    let o = Outside::start();
    o.approve();
    // The machine never gets it, even if someone has switched that on.
    o.w.s.db.execute(
        "ALTER TABLE runners DROP CONSTRAINT runners_check;
         UPDATE runners SET accepts_external = true",
    );
    assert!(next(&o.w.s, &o.host).is_null());
    assert_eq!(o.check("image"), "pending: Needs a trusted run");
    assert_eq!(o.check("test"), "pending");
    let run = o.w.api(&o.w.alice, "GET", "/runs/1", None).json();
    let tasks = |of: &Value| of["tasks"][0]["waits_for"].clone();
    let waits: Vec<Value> = run["jobs"].as_array().unwrap().iter().map(tasks).collect();
    assert_eq!(waits, [Value::Null, json!("trusted_run"), Value::Null]);
    // A runner that takes code from outside changes that.
    let other = register(&o.w, &json!({"name": "other", "labels": ["docker"]}));
    o.w.s
        .db
        .execute("UPDATE runners SET accepts_external = true WHERE name = 'other'");
    let run = o.w.api(&o.w.alice, "GET", "/runs/1", None).json();
    assert_eq!(run["jobs"][1]["tasks"][0]["waits_for"], Value::Null);
    assert_eq!(name(&next(&o.w.s, &other)), "image");
    settled(&o.w.s);
    assert_eq!(o.check("image"), "pending");
}
