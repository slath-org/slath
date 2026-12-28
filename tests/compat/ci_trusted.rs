// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Jobs that only run on machines which take no code from outside. They say
//! so while they wait, and run once a person vouches for the commit.

use serde_json::{Value, json};
use slath_tests::http::{Resp, submit};
use slath_tests::server::{GitClient, PASSWORD};

use crate::ci_mr_runs::open_from_fork;
use crate::ci_reports::{end, report};
use crate::ci_runs::{commit, settled};
use crate::ci_tasks::{name, next, register};
use crate::work_orders::{World, token};

const CONFIG: &str = "[ci]\nenabled = true\n[limits]\nci_task_wait = \"1s\"\n";
const MR: &str = "/merge-requests/2";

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
    git: GitClient,
    tmp: tempfile::TempDir,
    of_dave: String,
    dave: String,
    container: String,
    host: String,
}

impl Outside {
    fn start() -> Self {
        Self::with(IMAGES)
    }

    fn with(workflow: &str) -> Self {
        let w = World::start_with(CONFIG);
        let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
        let (dave, of_dave) = open_from_fork(&w, &git, &tmp.path().join("work"), workflow);
        for (kind, body) in [
            ("secrets/KEY", json!({"value": "hunter22"})),
            ("variables/HOST", json!({"value": "registry.example.org"})),
        ] {
            let r = w.api(&w.alice, "PUT", &format!("/ci/{kind}"), Some(body));
            assert!(r.status < 300, "{}", r.body);
        }
        let container = register(&w, &json!({"name": "container", "labels": ["linux"]}));
        let host = json!({"name": "host", "labels": ["docker"], "mode": "host"});
        let host = register(&w, &host);
        w.s.db
            .execute("UPDATE runners SET accepts_external = true WHERE name = 'container'");
        Self {
            w,
            git,
            tmp,
            of_dave,
            dave,
            container,
            host,
        }
    }

    fn head(&self) -> String {
        let m = self.w.api(&self.w.alice, "GET", MR, None).json();
        m["head_oid"].as_str().unwrap().to_owned()
    }

    fn approve(&self) {
        let r = self.w.api(&self.w.bob, "POST", "/runs/1/approve", None);
        assert_eq!(r.status, 200, "{}", r.body);
        settled(&self.w.s);
    }

    fn review(&self, who: &str, verdict: &str) {
        let body = json!({"verdict": verdict, "body": "Read it."});
        let r = self
            .w
            .api(who, "POST", &format!("{MR}/reviews"), Some(body));
        assert!(r.status < 300, "{}", r.body);
    }

    fn run_trusted(&self, who: &str, head: &str) -> Resp {
        let body = json!({"expected_head_oid": head});
        let r = self
            .w
            .api(who, "POST", &format!("{MR}/run-trusted"), Some(body));
        settled(&self.w.s);
        r
    }

    /// The next job of a runner, which passes.
    fn work(&self, runner: &str) -> Value {
        let task = next(&self.w.s, runner);
        assert!(!task.is_null());
        report(&self.w.s, runner, &task, &end("success"));
        settled(&self.w.s);
        task
    }

    /// Each job that counts now, with its attempt.
    fn jobs(&self) -> String {
        settled(&self.w.s);
        self.w.s.db.query_one(
            "SELECT string_agg(concat_ws(' ', key, state, trust, run_attempt), ', ' ORDER BY key)
             FROM ci_jobs WHERE replaced_in IS NULL",
        )
    }

    fn run(&self) -> String {
        self.w
            .s
            .db
            .query_one("SELECT concat_ws(' ', state, trust, attempt) FROM workflow_runs")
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

#[test]
fn conf_ci_17_only_writers_run_only_the_reviewed_head_as_trusted() {
    let o = Outside::start();
    o.approve();
    let head = o.head();
    let code = |r: Resp| {
        (
            r.status,
            r.json()["code"].as_str().unwrap_or("-").to_owned(),
        )
    };
    let conflict = |code: &str| (409, code.to_owned());
    // Nobody has read it, or only people whose word doesn't count.
    assert_eq!(
        code(o.run_trusted(&o.w.bob, &head)),
        conflict("not_reviewed")
    );
    o.review(&o.w.carol, "comment");
    o.review(&o.w.bob, "request_changes");
    assert_eq!(
        code(o.run_trusted(&o.w.alice, &head)),
        conflict("not_reviewed")
    );
    o.review(&o.w.bob, "comment");
    // Neither the author, nor who only reads, nor a bot that may write.
    let reads = token(&o.w.s, "bob", &["repo:read"]);
    for who in [&o.dave, &o.w.carol, &o.w.agent, &reads] {
        assert_eq!(o.run_trusted(who, &head).status, 403);
    }
    let other = "0".repeat(40);
    assert_eq!(
        code(o.run_trusted(&o.w.bob, &other)),
        conflict("head_moved")
    );
    assert_eq!(o.run(), "running external 1");
    let r = o.run_trusted(&o.w.bob, &head);
    assert_eq!((r.status, &r.json()["runs"]), (200, &json!([1])));
    assert_eq!(o.run(), "running trusted 2");
    let audited =
        "SELECT string_agg(data::text, ' ') FROM audit_events WHERE action = 'ci.run_trusted'";
    assert!(o.w.s.db.query_one(audited).contains(&head));
    let told = "SELECT count(*)::text FROM timeline_events WHERE kind = 'ci_run_trusted'";
    assert_eq!(o.w.s.db.query_one(told), "1");

    // Dave pushes again: that's another commit, and nobody has read it.
    let dir = o.tmp.path().join("work");
    commit(&o.git, &dir, &[("more", "x")]);
    o.git.ok(&dir, &["push", "-q", &o.of_dave, "topic"]);
    settled(&o.w.s);
    let newest =
        "SELECT concat_ws(' ', state, trust) FROM workflow_runs ORDER BY number DESC LIMIT 1";
    assert_eq!(o.w.s.db.query_one(newest), "awaiting_approval external");
    assert_eq!(code(o.run_trusted(&o.w.bob, &head)), conflict("head_moved"));
    assert_eq!(
        code(o.run_trusted(&o.w.bob, &o.head())),
        conflict("not_reviewed")
    );
}

#[test]
fn conf_ci_17_what_has_passed_is_not_repeated() {
    let o = Outside::start();
    o.approve();
    o.work(&o.container);
    let before = "image queued external 1, test success external 1";
    assert_eq!(o.jobs(), before);
    o.review(&o.w.bob, "approve");
    assert_eq!(o.run_trusted(&o.w.bob, &o.head()).status, 200);
    assert_eq!(o.jobs(), "image queued trusted 2, test success external 1");
    assert_eq!(o.check("image"), "pending");
    // It has what code from outside doesn't get.
    let task = o.work(&o.host);
    assert_eq!(
        task["contexts"]["vars"],
        json!({"HOST": "registry.example.org"})
    );
    assert!(task["secrets"].to_string().contains("hunter22"));
    // What always runs waited for that.
    assert_eq!(name(&o.work(&o.container)), "done");
    assert_eq!(o.run(), "success trusted 2");
    let run = o.w.api(&o.w.alice, "GET", "/runs/1", None).json();
    let of = |i: usize| run["attempts"][i]["trust"].clone();
    assert_eq!([of(0), of(1)], ["external", "trusted"]);
    // A run of the same commit that comes later is trusted, too.
    for state in ["closed", "open"] {
        crate::ci_mr_runs::update(&o.w, &o.w.alice, json!({"state": state}));
        settled(&o.w.s);
    }
    let newest = "SELECT trust FROM workflow_runs ORDER BY number DESC LIMIT 1";
    assert_eq!(o.w.s.db.query_one(newest), "trusted");
}

#[test]
fn conf_ci_17_a_job_that_runs_ends_first() {
    let o = Outside::start();
    o.approve();
    let task = next(&o.w.s, &o.container);
    o.review(&o.w.bob, "approve");
    assert_eq!(o.run_trusted(&o.w.bob, &o.head()).status, 200);
    // Nobody is told that it failed, since it's about to run.
    assert_eq!(
        o.jobs(),
        "image cancelled external 1, test running external 1"
    );
    assert_eq!(o.check("image"), "pending: Needs a trusted run");
    assert!(next(&o.w.s, &o.host).is_null());
    report(&o.w.s, &o.container, &task, &end("failure"));
    let both = "image queued trusted 2, test queued trusted 2";
    assert_eq!(o.jobs(), both);
    assert_eq!(o.run(), "running trusted 2");
}

#[test]
fn conf_ci_17_a_run_that_waits_for_approval_becomes_trusted() {
    let o = Outside::start();
    assert_eq!(o.run(), "awaiting_approval external 1");
    o.review(&o.w.alice, "approve");
    assert_eq!(o.run_trusted(&o.w.alice, &o.head()).status, 200);
    assert_eq!(o.run(), "running trusted 1");
    let task = o.work(&o.host);
    assert_eq!(
        task["contexts"]["vars"],
        json!({"HOST": "registry.example.org"})
    );
}

#[test]
fn conf_ci_17_the_word_of_who_has_left_does_not_count() {
    let o = Outside::start();
    o.approve();
    o.review(&o.w.alice, "approve");
    assert_eq!(o.run_trusted(&o.w.bob, &o.head()).status, 200);
    let role = Some(json!({"role": "read"}));
    let r = o.w.api(&o.w.alice, "PUT", "/collaborators/bob", role);
    assert!(r.status < 300, "{}", r.body);
    // The last job runs always, so it's refused once the others are.
    for runner in [&o.host, &o.container] {
        assert!(next(&o.w.s, runner).is_null());
        settled(&o.w.s);
    }
    let ended = "done error trusted 2, image error trusted 2, test error trusted 2";
    assert_eq!(o.jobs(), ended);
    // Alice's word does.
    assert_eq!(o.run_trusted(&o.w.alice, &o.head()).status, 200);
    let again = Some(json!({"jobs": "failed"}));
    let r = o.w.api(&o.w.alice, "POST", "/runs/1/rerun", again);
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(o.jobs().contains("image queued trusted 3"), "{}", o.jobs());
}

#[test]
fn conf_ci_17_the_page_of_a_run_offers_it_with_what_it_hands_over() {
    let o = Outside::start();
    o.approve();
    let page = "/alice/demo/runs/1";
    let trust = format!("{page}/trust");
    let login = |who: &str| o.w.s.login(who, PASSWORD);
    let (mut bob, mut carol) = (login("bob"), login("carol"));
    let body = carol.get(page).body;
    assert!(body.contains("Someone with write access can run revision 1 as trusted."));
    let body = bob.get(page).body;
    assert!(body.contains("Review revision 1 first."), "{body}");
    assert!(body.contains("href=\"/alice/demo/merge-requests/2/changes\""));
    assert!(!body.contains(&trust));
    let checks = bob.get("/alice/demo/merge-requests/2").body;
    assert!(checks.contains("Needs a trusted run"), "{checks}");

    o.review(&o.w.bob, "comment");
    let body = bob.get(page).body;
    assert!(body.contains("the secret <code>KEY</code>"), "{body}");
    assert!(!carol.get(page).body.contains(&trust));
    let head = o.head();
    let form = [("merge_request", "2"), ("head", head.as_str())];
    // Nor does a request from another site.
    assert_eq!(bob.post_form(&trust, &form).status, 403);
    assert_eq!(submit(&mut carol, page, &trust, &form).status, 403);
    assert_eq!(o.run(), "running external 1");
    let r = submit(&mut bob, page, &trust, &form);
    assert_eq!((r.status, r.header("location")), (303, Some(page)));
    settled(&o.w.s);
    assert_eq!(o.run(), "running trusted 2");
    assert!(!bob.get(page).body.contains("for trusted code"));
    let told = bob.get("/alice/demo/merge-requests/2").body;
    assert!(told.contains("let CI run revision 1 as trusted"), "{told}");
}

#[test]
fn conf_ci_17_the_queue_and_a_writers_push_run_it_as_trusted() {
    let on = "on: [pull_request, merge_group, push]";
    let o = Outside::with(&IMAGES.replace("on: pull_request", on));
    let rule = json!({"pattern": "main", "required_status_contexts": ["ci/Check/test"],
        "required_approvals": 0, "merge_queue_minutes": 60});
    let r = o.w.api(&o.w.alice, "POST", "/protections", Some(rule));
    assert!(r.status < 300, "{}", r.body);
    o.approve();
    o.work(&o.container);
    assert!(next(&o.w.s, &o.host).is_null());
    // It changes a workflow, which needs a maintainer.
    o.review(&o.w.alice, "approve");
    let body = json!({"strategy": "merge-commit", "expected_head_oid": o.head()});
    let r =
        o.w.api(&o.w.bob, "POST", &format!("{MR}/queue"), Some(body));
    assert_eq!(r.status, 200, "{}", r.body);
    settled(&o.w.s);
    let trusted = |event: &str| {
        let task = next(&o.w.s, &o.host);
        assert_eq!((name(&task), &task["trust"]), ("image", &json!("trusted")));
        assert!(task["secrets"].to_string().contains("hunter22"));
        let of = format!("SELECT trust FROM workflow_runs WHERE event = '{event}'");
        assert_eq!(o.w.s.db.query_one(&of), "trusted");
        report(&o.w.s, &o.host, &task, &end("success"));
        settled(&o.w.s);
    };
    trusted("merge_group");

    // Bob takes the commit as it is into the repository.
    let bobs = crate::fork_merge_requests::http_url(&o.w.s, &o.w.bob, "alice/demo");
    let dir = o.tmp.path().join("work");
    o.git.ok(&dir, &["push", "-q", &bobs, "topic:images"]);
    settled(&o.w.s);
    trusted("push");
}
