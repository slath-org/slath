// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Batches of the merge queue: what waits is tested as one commit when
//! there's no room to test each alone, and smaller parts of it find the one
//! that fails.

use serde_json::{Value, json};
use slath_tests::http::Resp;

use crate::ci_runs::settled;
use crate::merge_queue::Queue;
use crate::queue_lanes::{FILES, differs, join, tested};

fn rule(q: &Queue, more: &Value) -> Resp {
    let mut rule = json!({"pattern": "main", "required_status_contexts": ["ci"],
        "required_approvals": 0, "merge_queue_minutes": 60, "merge_queue_batch": 8});
    let more = more.as_object().unwrap().clone();
    rule.as_object_mut().unwrap().extend(more);
    q.w.api(&q.w.alice, "POST", "/protections", Some(rule))
}

/// A queue of `main` that tests so many commits at once, each of up to
/// eight changes.
fn batches(candidates: usize) -> Queue {
    let limits = format!("[limits]\nmerge_queue_candidates = {candidates}\n");
    let q = Queue::start(&limits, "ci", &[]);
    let r = rule(&q, &json!({}));
    assert!(r.status < 300, "{}", r.body);
    q
}

/// The merge requests that are tested as one commit with this one.
fn batch(q: &Queue, n: i64) -> Value {
    q.mr(n)["queue"]["batch"].clone()
}

fn is_split(q: &Queue, n: i64) -> bool {
    q.mr(n)["queue"]["split"].as_bool().unwrap()
}

/// One that's tested on its own, and these behind it, once it has landed.
fn busy(q: &Queue, names: &[(&str, &str)]) -> Vec<i64> {
    let first = join(q, "first", &["first"]);
    let rest: Vec<i64> = names
        .iter()
        .map(|(name, file)| join(q, name, &[*file]))
        .collect();
    assert_eq!(batch(q, first), json!([]));
    q.check(&q.candidate(first), "success");
    assert_eq!(q.mr(first)["state"], "merged");
    rest
}

#[test]
fn conf_review_30_many_that_wait_land_as_the_one_commit_that_passed() {
    let q = batches(2);
    let [a, b] = ["a", "b"].map(|n| join(&q, n, &[n]));
    let rest = ["c", "d", "e"].map(|n| join(&q, n, &[n]));
    // While there's room, each has a commit of its own. Then they gather.
    assert_eq!((batch(&q, a), batch(&q, b)), (json!([]), json!([])));
    assert_ne!(q.candidate(a), q.candidate(b));
    assert!(rest.iter().all(|&n| q.candidate(n).is_empty()));
    let of_b = q.candidate(b);
    q.check(&q.candidate(a), "success");
    let together = q.candidate(rest[0]);
    assert_eq!(q.candidate(b), of_b);
    for n in rest {
        assert_eq!(
            (batch(&q, n), q.candidate(n)),
            (json!(rest), together.clone())
        );
    }
    assert_eq!(differs(&q, &of_b, &together), ["c", "d", "e"]);
    // Each has the ref that leads to it.
    for n in rest {
        let of = format!("refs/merge-requests/{n}/queued");
        assert_eq!(q.head_of(&of), together);
    }
    let mut alice = q.w.s.login("alice", slath_tests::server::PASSWORD);
    let page = alice.get("/alice/demo/merge-queue").body;
    let words = format!("Tested together with !{}", rest[2]);
    assert_eq!(page.matches(&words).count(), 2, "{page}");
    // Its own page doesn't show those behind it, but names them.
    let page = alice
        .get(&format!("/alice/demo/merge-requests/{}", rest[1]))
        .body;
    let words = [
        format!("Tested together with !{}", rest[1]),
        format!("tested together with !{} · ", rest[2]),
    ];
    assert!(words.iter().all(|words| page.contains(words)), "{page}");

    // One that comes now doesn't start their tests again.
    let late = join(&q, "late", &["late"]);
    assert_eq!(q.candidate(rest[0]), together);
    q.check(&of_b, "success");
    assert_ne!(q.candidate(late), "");

    q.check(&together, "success");
    assert_eq!(q.head_of("main"), together);
    let mut before = of_b;
    for n in rest {
        let m = q.mr(n);
        assert_eq!(m["state"], "merged");
        // It counts for each what it has added itself.
        let own = q.w.s.db.query_one(&format!(
            "SELECT merged_oid FROM merge_requests WHERE number = {n}"
        ));
        assert_eq!(
            q.parents(&own),
            [before, m["head_oid"].as_str().unwrap().to_owned()]
        );
        before = own;
        let tested = tested(&q, n);
        assert_eq!(tested["batch"], json!(rest));
        assert_eq!(tested["tested_oid"], json!(together));
        assert_eq!(tested["landed_oid"], json!(together));
    }
    assert_eq!(before, together);
    let page = alice
        .get(&format!("/alice/demo/merge-requests/{}", rest[1]))
        .body;
    let words = format!("tested together with !{} and !{}", rest[0], rest[2]);
    assert!(page.contains(&words), "{page}");
    // The branch never was at the commits in between.
    let moves = "SELECT count(*)::text FROM merge_queue_candidates WHERE outcome = 'landed'";
    assert_eq!(q.w.s.db.query_one(moves), "3");
}

#[test]
fn conf_review_30_smaller_parts_find_the_one_that_fails() {
    let q = batches(1);
    let four = busy(&q, &[("a", "a"), ("b", "b"), ("c", "c"), ("d", "d")]);
    let [a, b, c, d] = four[..] else { panic!() };
    assert_eq!(batch(&q, a), json!(four));
    let all = q.candidate(a);
    q.check(&all, "failure");
    for n in [a, b, c, d] {
        assert_eq!(q.left(n), "", "!{n} has left");
        assert!(is_split(&q, n));
    }
    assert_eq!((batch(&q, a), batch(&q, c)), (json!([a, b]), json!([])));
    assert_ne!(q.candidate(a), all);
    q.check(&q.candidate(a), "success");
    assert_eq!(
        (&q.mr(a)["state"], &q.mr(b)["state"]),
        (&json!("merged"), &json!("merged"))
    );
    // The two others stay apart, though there's room for only one.
    assert_eq!((batch(&q, c), q.candidate(d)), (json!([]), String::new()));
    q.check(&q.candidate(c), "failure");
    assert_eq!(q.left(c), "checks");
    q.check(&q.candidate(d), "success");
    assert_eq!(q.mr(d)["state"], "merged");
    let mut alice = q.w.s.login("alice", slath_tests::server::PASSWORD);
    let page = alice.get(&format!("/alice/demo/merge-requests/{d}")).body;
    assert!(!page.contains("tested together with"), "{page}");
}

#[test]
fn conf_review_30_parts_are_tested_at_the_same_time() {
    let q = batches(3);
    let singles = ["x", "y", "z"].map(|n| join(&q, n, &[n]));
    let [a, b, c, d] = ["a", "b", "c", "d"].map(|n| join(&q, n, &[n]));
    q.check(&q.candidate(singles[0]), "success");
    assert_eq!(batch(&q, a), json!([a, b, c, d]));
    // The failure of one that isn't first yet doesn't count: what's ahead of
    // it may be the cause.
    q.check(&q.candidate(a), "failure");
    assert!(!is_split(&q, a));
    q.check(&q.candidate(singles[1]), "success");
    q.check(&q.candidate(singles[2]), "success");
    assert!(is_split(&q, a));
    let [ab, of_c, of_d] = [a, c, d].map(|n| q.candidate(n));
    assert_eq!(q.candidate(b), ab);
    assert_eq!(q.parents(&of_c)[0], ab);
    assert_eq!(q.parents(&of_d)[0], of_c);
    // Two of them pass. The last one passes only with the first two.
    q.check(&of_d, "success");
    q.check(&ab, "failure");
    let [of_a, of_b] = [a, b].map(|n| q.candidate(n));
    assert_ne!(of_a, of_b);
    q.check(&of_a, "failure");
    assert_eq!(q.left(a), "checks");
    for n in [b, c, d] {
        q.check(&q.candidate(n), "success");
        assert_eq!(q.mr(n)["state"], "merged");
    }
}

#[test]
fn conf_review_30_who_leaves_or_conflicts_is_no_part_of_a_batch() {
    let q = batches(1);
    let all = busy(&q, &[("a", "same"), ("b", "b"), ("c", "same"), ("d", "d")]);
    let [a, b, c, d] = all[..] else { panic!() };
    // The third conflicts with the first, so the batch ends before it.
    assert_eq!(batch(&q, a), json!([a, b]));
    let two = q.candidate(a);
    // One is taken out while they're tested.
    assert_eq!(q.ask(&q.w.alice, "DELETE", b).status, 204);
    settled(&q.w.s);
    assert_eq!(batch(&q, a), json!([]));
    assert_ne!(q.candidate(a), two);
    q.check(&two, "success");
    assert_eq!(q.mr(a)["state"], "open");
    q.check(&q.candidate(a), "success");
    assert_eq!(q.mr(a)["state"], "merged");
    assert_eq!(q.left(c), "conflicts");
    // One is pushed to.
    let e = join(&q, "e", &["e"]);
    q.git.ok(&q.dir, &["switch", "-qC", "d", "main"]);
    crate::ci_runs::commit(&q.git, &q.dir, &[("d", "again")]);
    let url = crate::fork_merge_requests::http_url(&q.w.s, &q.w.bob, "alice/demo");
    q.git.ok(&q.dir, &["push", "-qf", &url, "HEAD:d"]);
    settled(&q.w.s);
    assert_eq!(q.left(d), "push");
    q.check(&q.candidate(e), "success");
    assert_eq!(q.mr(e)["state"], "merged");
    assert_eq!(q.mr(b)["state"], "open");
}

#[test]
fn conf_review_30_a_batch_stays_in_its_lane() {
    let limits = "[limits]\nmerge_queue_lane_candidates = 3\n";
    let q = Queue::start(limits, "ci", &FILES);
    let r = rule(&q, &json!({"merge_queue_lanes": true}));
    assert!(r.status < 300, "{}", r.body);
    let web = join(&q, "web", &["apps/web/one"]);
    let api = join(&q, "api", &["services/api/one"]);
    let docs = join(&q, "docs", &["docs/one"]);
    let two = join(&q, "two", &["apps/web/two"]);
    let other = join(&q, "other", &["services/api/two"]);
    let three = join(&q, "three", &["apps/web/three"]);
    q.check(&q.candidate(docs), "success");
    // There's room for one commit: it holds both of the first line.
    let together = q.candidate(two);
    assert_eq!(batch(&q, three), json!([two, three]));
    assert_eq!(q.candidate(other), "");
    let since = ["apps/web/three", "apps/web/two", "docs/one"];
    assert_eq!(differs(&q, &q.candidate(web), &together), since);
    q.check(&q.candidate(web), "success");
    q.check(&q.candidate(api), "success");
    // The other line has landed one since, which isn't part of what was
    // tested for them.
    assert_eq!(q.candidate(two), together);
    q.check(&together, "success");
    let main = q.head_of("main");
    assert_ne!(main, together);
    assert_eq!(differs(&q, &together, &main), ["services/api/one"]);
    for n in [two, three] {
        assert_eq!(q.mr(n)["state"], "merged");
        let tested = tested(&q, n);
        assert_eq!(tested["batch"], json!([two, three]));
        assert_eq!(tested["others"], json!([api]));
        assert_eq!(tested["tested_oid"], json!(together));
        assert_eq!(tested["landed_oid"], json!(main));
    }
}

#[test]
fn conf_review_30_a_batch_needs_a_queue_and_a_sensible_size() {
    let q = batches(1);
    let stored = q.w.api(&q.w.alice, "GET", "/protections", None).json();
    assert_eq!(stored[0]["merge_queue_batch"], 8, "{stored}");
    for (more, code) in [
        (json!({"merge_queue_batch": 1}), "invalid"),
        (json!({"merge_queue_batch": 21}), "invalid"),
        (json!({"merge_queue_minutes": null}), "needs_queue"),
    ] {
        let r = rule(&q, &more);
        assert_eq!(r.status, 422, "{}", r.body);
        let error = &r.json()["errors"][0];
        assert_eq!(
            (&error["field"], &error["code"]),
            (&json!("merge_queue_batch"), &json!(code))
        );
    }
}
