// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Lanes of the merge queue: changes to different projects are tested and
//! land independently, and what lands differs from what was tested only in
//! projects that the change doesn't touch.

use serde_json::{Value, json};
use slath_tests::http::Resp;

use crate::ci_runs::settled;
use crate::merge_queue::Queue;

const PROJECTS: &str = "[web]\nroot = \"apps/web\"\n[api]\nroot = \"services/api\"\n\
    [docs]\nroot = \"docs\"\n";
pub(crate) const FILES: [(&str, &str); 4] = [
    (".slath/projects.toml", PROJECTS),
    ("apps/web/a", "a\n"),
    ("services/api/a", "a\n"),
    ("docs/a", "a\n"),
];

/// A queue of `main` with lanes, and three projects.
fn lanes(more: &Value) -> Queue {
    let q = Queue::start("", "ci", &FILES);
    let r = rule(&q, more);
    assert!(r.status < 300, "{}", r.body);
    q
}

fn rule(q: &Queue, more: &Value) -> Resp {
    let mut rule = json!({"pattern": "main", "required_status_contexts": ["ci"],
        "required_approvals": 0, "merge_queue_minutes": 60, "merge_queue_lanes": true});
    let more = more.as_object().unwrap().clone();
    rule.as_object_mut().unwrap().extend(more);
    q.w.api(&q.w.alice, "POST", "/protections", Some(rule))
}

/// Bob opens a merge request off `main` that writes these files.
fn open(q: &Queue, branch: &str, files: &[&str]) -> i64 {
    q.git.ok(&q.dir, &["switch", "-qC", branch, "main"]);
    let files: Vec<(&str, &str)> = files.iter().map(|file| (*file, branch)).collect();
    crate::ci_runs::commit(&q.git, &q.dir, &files);
    q.propose(branch)
}

/// Opens one, and adds it to the queue.
pub(crate) fn join(q: &Queue, branch: &str, files: &[&str]) -> i64 {
    let n = open(q, branch, files);
    q.add(n);
    n
}

/// The projects that an entry touches, and whom it waits for.
fn plan(q: &Queue, n: i64) -> (Value, Value) {
    let lanes = q.mr(n)["queue"]["lanes"].clone();
    let projects = match lanes["all"].as_bool() {
        Some(true) => json!("all"),
        _ => lanes["projects"].clone(),
    };
    (projects, lanes["behind"].clone())
}

/// The paths that differ between two commits of the server.
pub(crate) fn differs(q: &Queue, a: &str, b: &str) -> Vec<String> {
    q.git.ok(&q.dir, &["fetch", "-q", "origin", a, b]);
    let paths = q.git.ok(&q.dir, &["diff", "--name-only", a, b]);
    paths.lines().map(str::to_owned).collect()
}

/// What the ledger says that the queue has tested for a merge request.
pub(crate) fn tested(q: &Queue, n: i64) -> Value {
    let path = format!("/merge-requests/{n}/ledger");
    let ledger = q.w.api(&q.w.alice, "GET", &path, None).json();
    let entries = ledger.as_array().or_else(|| ledger["items"].as_array());
    let entries = entries.unwrap_or_else(|| panic!("{ledger}"));
    let entry = entries.iter().find(|e| e["kind"] == "queue_tested");
    entry.unwrap_or_else(|| panic!("{ledger}"))["detail"].clone()
}

#[test]
fn conf_review_29_different_projects_land_independently() {
    let q = lanes(&json!({}));
    let a = join(&q, "a", &["apps/web/one"]);
    let b = join(&q, "b", &["services/api/one"]);
    let c = join(&q, "c", &["apps/web/two"]);
    let main = q.head_of("main");
    let candidates = [q.candidate(a), q.candidate(b), q.candidate(c)];
    assert_eq!(plan(&q, a), (json!(["web"]), json!([])));
    assert_eq!(plan(&q, b), (json!(["api"]), json!([])));
    assert_eq!(plan(&q, c), (json!(["web"]), json!([a])));
    assert_eq!(q.parents(&candidates[1])[0], main);
    assert_eq!(q.parents(&candidates[2])[0], candidates[0]);
    assert_eq!(q.mr(b)["queue"]["position"], 2);

    // The second one is first to pass. Nothing else has landed, so it's the
    // tested commit, and the tests of the others go on.
    q.check(&candidates[1], "success");
    assert_eq!(q.mr(b)["state"], "merged");
    assert_eq!(q.head_of("main"), candidates[1]);
    assert_eq!(
        [q.candidate(a), q.candidate(c)],
        [&*candidates[0], &*candidates[2]]
    );
    let of_b = tested(&q, b);
    assert_eq!(of_b["tested_oid"], of_b["landed_oid"]);
    assert_eq!(of_b["others"], json!([]));

    // The first goes on top of it, and only the other project differs.
    q.check(&candidates[0], "success");
    assert_eq!(q.mr(a)["state"], "merged");
    let landed = q.head_of("main");
    assert_ne!(landed, candidates[0]);
    let head = q.mr(a)["head_oid"].as_str().unwrap().to_owned();
    assert_eq!(q.parents(&landed), [candidates[1].clone(), head]);
    assert_eq!(differs(&q, &candidates[0], &landed), ["services/api/one"]);
    let of_a = tested(&q, a);
    assert_eq!(of_a["tested_oid"], json!(candidates[0]));
    assert_eq!(of_a["landed_oid"], json!(landed));
    assert_eq!(of_a["others"], json!([b]));
    let mut alice = q.w.s.login("alice", slath_tests::server::PASSWORD);
    let page = alice.get(&format!("/alice/demo/merge-requests/{a}")).body;
    let words = format!("before !{b} landed in other projects");
    assert!(page.contains(&words), "{page}");

    // Neither made the third start again.
    assert_eq!(q.candidate(c), candidates[2]);
    assert_eq!(plan(&q, c).1, json!([]));
    q.check(&candidates[2], "success");
    assert_eq!(q.mr(c)["state"], "merged");
    let main = q.head_of("main");
    assert_eq!(differs(&q, &candidates[2], &main), ["services/api/one"]);
    assert_eq!(tested(&q, c)["others"], json!([b]));
}

#[test]
fn conf_review_29_what_touches_the_same_is_tested_together() {
    let q = lanes(&json!({}));
    let web = join(&q, "web", &["apps/web/one"]);
    let api = join(&q, "api", &["services/api/one"]);
    let both = join(&q, "both", &["apps/web/two", "services/api/two"]);
    let docs = join(&q, "docs", &["docs/one"]);
    // A file outside every project, and the file that says what they are.
    let root = join(&q, "root", &["README"]);
    let last = join(&q, "last", &["docs/two"]);
    assert_eq!(plan(&q, both), (json!(["api", "web"]), json!([web, api])));
    assert_eq!(plan(&q, docs), (json!(["docs"]), json!([])));
    assert_eq!(plan(&q, root).0, "all");
    // Five are tested in one line at most, the limit without lanes.
    assert_eq!(
        plan(&q, last),
        (json!(["docs"]), json!([web, api, both, docs, root]))
    );
    assert_eq!(q.candidate(last), "");
    let has = |commit: &str| differs(&q, &q.head_of("main"), commit);
    let of_both = q.candidate(both);
    let expected = [
        "apps/web/one",
        "apps/web/two",
        "services/api/one",
        "services/api/two",
    ];
    assert_eq!(has(&of_both), expected);

    // The two that it holds land in the other order: that's what was tested.
    q.check(&q.candidate(api), "success");
    q.check(&q.candidate(web), "success");
    assert_eq!(q.candidate(both), of_both);
    q.check(&of_both, "success");
    assert_eq!(q.mr(both)["state"], "merged");
    let landed = q.head_of("main");
    assert!(differs(&q, &of_both, &landed).is_empty());
    assert_eq!(tested(&q, both)["others"], json!([]));

    // One that fails takes only those along that waited for it.
    let (of_docs, of_root) = (q.candidate(docs), q.candidate(root));
    q.check(&of_docs, "failure");
    assert_eq!(q.left(docs), "checks");
    assert_ne!(q.candidate(root), of_root);
    assert_eq!(plan(&q, last).1, json!([root]));
    q.check(&q.candidate(root), "success");
    q.check(&q.candidate(last), "success");
    assert_eq!(q.mr(last)["state"], "merged");
}

#[test]
fn conf_review_29_the_trees_decide_and_not_the_plan() {
    let q = lanes(&json!({}));
    let a = join(&q, "a", &["apps/web/one"]);
    let b = join(&q, "b", &["apps/web/two"]);
    // As if Slath had got the lanes of the second wrong.
    q.w.s.db.execute(&format!(
        "UPDATE merge_queue_entries SET folders = '{{docs}}'
         WHERE mr_id = (SELECT id FROM merge_requests WHERE number = {b})"
    ));
    // It waits for nobody then, so it's tested without the first.
    let c = join(&q, "c", &["services/api/one"]);
    let alone = q.candidate(b);
    assert_eq!(differs(&q, &q.head_of("main"), &alone), ["apps/web/two"]);
    q.check(&q.candidate(a), "success");
    q.check(&q.candidate(c), "success");
    assert_eq!(q.mr(a)["state"], "merged");
    let main = q.head_of("main");
    // It passed, but nobody has tested it with the first.
    q.check(&alone, "success");
    assert_eq!(q.head_of("main"), main);
    assert_eq!(q.mr(b)["state"], "open");
    let again = q.candidate(b);
    assert_ne!(again, alone);
    assert_eq!(q.parents(&again)[0], main);
    q.check(&again, "success");
    assert_eq!(q.head_of("main"), again);
}

#[test]
fn conf_review_29_a_push_starts_all_again() {
    let q = lanes(&json!({}));
    let a = join(&q, "a", &["apps/web/one"]);
    let b = join(&q, "b", &["services/api/one"]);
    let old = [q.candidate(a), q.candidate(b)];
    q.git.ok(&q.dir, &["switch", "-qC", "main", "origin/main"]);
    crate::ci_runs::commit(&q.git, &q.dir, &[("docs/pushed", "x")]);
    q.push(&q.w.alice, "main");
    settled(&q.w.s);
    let main = q.head_of("main");
    for (n, old) in [a, b].into_iter().zip(old) {
        let new = q.candidate(n);
        assert_ne!(new, old);
        assert_eq!(q.parents(&new)[0], main);
    }
    // Without lanes everything waits in one line, and lands as tested.
    let r = rule(&q, &json!({"merge_queue_lanes": false}));
    assert!(r.status < 300, "{}", r.body);
    settled(&q.w.s);
    assert_eq!(q.mr(b)["queue"]["lanes"], Value::Null);
    assert_eq!(q.parents(&q.candidate(b))[0], q.candidate(a));
    let of_b = q.candidate(b);
    q.check(&of_b, "success");
    assert_eq!(q.mr(b)["state"], "open");
    q.check(&q.candidate(a), "success");
    assert_eq!(q.head_of("main"), of_b);
}

#[test]
fn conf_review_29_reported_targets_only_make_changes_wait() {
    let targets =
        json!({"merge_queue_targets": {"context": "build/affected", "reporters": ["ci-bot"]}});
    let q = lanes(&json!({}));
    let bot = crate::one_maintainer::ci_bot(&q.w.s, &q.w.alice, "alice", "ci-bot");
    let r = rule(&q, &targets);
    assert!(r.status < 300, "{}", r.body);
    let stored = q.w.api(&q.w.alice, "GET", "/protections", None).json();
    assert_eq!(
        stored[0]["merge_queue_targets"], targets["merge_queue_targets"],
        "{stored}"
    );
    let report = |who: &str, n: i64, targets: &[&str]| {
        let path = format!("/statuses/{}", q.mr(n)["head_oid"].as_str().unwrap());
        let body = json!({"context": "build/affected", "state": "success",
            "affected_targets": targets});
        let r = q.w.api(who, "POST", &path, Some(body));
        assert_eq!(r.status, 201, "{}", r.body);
        settled(&q.w.s);
    };
    let a = join(&q, "a", &["apps/web/one"]);
    let b = join(&q, "b", &["services/api/one"]);
    let c = join(&q, "c", &["services/api/two"]);
    // Nobody has said what they affect.
    assert_eq!(plan(&q, b), (json!("all"), json!([a])));
    report(&bot, a, &["//web:app"]);
    report(&bot, b, &["//api:server"]);
    report(&bot, c, &["//api:client", "//web:app"]);
    assert_eq!(plan(&q, b), (json!(["api"]), json!([])));
    // One project makes them wait whatever the targets are, and so does a
    // target whatever the projects are.
    assert_eq!(plan(&q, c), (json!(["api"]), json!([a, b])));
    assert_eq!(q.mr(c)["queue"]["lanes"]["targets"], 2);

    for (more, field, code) in [
        (
            json!({"merge_queue_minutes": null}),
            "merge_queue_lanes",
            "needs_queue",
        ),
        (
            json!({"merge_queue_lanes": false}),
            "merge_queue_targets",
            "needs_lanes",
        ),
        (
            json!({"merge_queue_targets": {"context": "build/affected", "reporters": ["nobody-x"]}}),
            "merge_queue_targets",
            "unknown",
        ),
    ] {
        let mut wrong = targets.clone();
        wrong
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        let r = rule(&q, &wrong);
        assert_eq!(r.status, 422, "{}", r.body);
        let error = &r.json()["errors"][0];
        assert_eq!(
            (&error["field"], &error["code"]),
            (&json!(field), &json!(code))
        );
    }
}
