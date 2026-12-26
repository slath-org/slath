// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What CI jobs keep for jobs of later runs.

use std::collections::BTreeSet;
use std::time::{Duration, SystemTime};

use serde_json::{Value, json};
use slath_tests::http::{Resp, create_repo, create_token, csrf_token, form_encode, submit};
use slath_tests::server::{GitClient, PASSWORD, slath_bin};

use crate::ci_artifacts::hash;
use crate::ci_mr_runs::open;
use crate::ci_reports::{end, report};
use crate::ci_runs::{commit, settled};
use crate::ci_tasks::{next, push, register};
use crate::fork_merge_requests::eventually;
use crate::work_orders::World;

const CONFIG: &str = "[ci]\nenabled = true\nmax_cache_bytes_per_repo = 5000\n\
    [limits]\nci_task_wait = \"1s\"\nci_cache_bytes = 4000\nci_caches_per_repo = 6\n";

const ONE: &str = "on: push\njobs: {a: {runs-on: linux, steps: [{run: a}]}}\n";

/// A job that a runner works on.
struct Work {
    w: World,
    dir: tempfile::TempDir,
    runner: String,
    task: Value,
}

impl Work {
    fn start() -> Self {
        let w = World::start_with(CONFIG);
        let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
        let runner = register(&w, &json!({}));
        push(&w, &git, &tmp.path().join("work"), ONE);
        let task = next(&w.s, &runner);
        Self {
            w,
            dir: tmp,
            runner,
            task,
        }
    }

    fn call(&self, method: &str, rest: &str, body: Option<(&str, Vec<u8>)>) -> Resp {
        let id = self.task["id"].as_str().unwrap();
        let path = format!("/api/runner/v1/tasks/{id}/caches{rest}");
        let credential = format!("Bearer {}", self.runner);
        let headers = [
            ("slath-runner-protocol", "1"),
            ("authorization", &*credential),
        ];
        self.w.s.client().request(method, &path, &headers, body)
    }

    fn save(&self, key: &str, content: &[u8], more: &[(&str, &str)]) -> Resp {
        let (version, hash) = (hash(b"v"), hash(content));
        let mut fields = vec![("key", key), ("version", &*version), ("sha256", &*hash)];
        // What's given counts.
        fields.retain(|(name, _)| !more.iter().any(|(other, _)| name == other));
        fields.extend(more);
        let query = format!("?{}", form_encode(&fields));
        let body = ("application/octet-stream", content.to_vec());
        self.call("POST", &query, Some(body))
    }

    /// Whether it was kept.
    fn is_saved(&self, key: &str, content: &[u8]) -> bool {
        let r = self.save(key, content, &[]);
        assert_eq!(r.status, 200, "{}", r.body);
        r.json()["is_new"].as_bool().unwrap()
    }

    fn find(&self, key: &str, restore_keys: &[&str], version: &str) -> Resp {
        let body =
            json!({"key": key, "restore_keys": restore_keys, "version": hash(version.as_bytes())});
        let body = ("application/json", body.to_string().into_bytes());
        self.call("POST", "/find", Some(body))
    }

    /// The key of what's found.
    fn found(&self, key: &str, restore_keys: &[&str]) -> Option<String> {
        let r = self.find(key, restore_keys, "v");
        assert_eq!(r.status, 200, "{}", r.body);
        r.json()["cache"]["key"].as_str().map(str::to_owned)
    }

    fn sql(&self, text: &str) {
        self.w.s.db.execute(text);
    }
}

fn why(r: &Resp) -> String {
    assert_eq!(r.status, 422, "{}", r.body);
    let error = &r.json()["errors"][0];
    format!("{} {}", error["field"], error["code"]).replace('"', "")
}

/// The files that are stored.
fn files(w: &World) -> BTreeSet<String> {
    let all = w.s.data_dir().join("ci/caches");
    let parts = std::fs::read_dir(all).unwrap().map(Result::unwrap);
    let parts = parts.filter(|part| part.file_name() != "tmp");
    let files = parts.flat_map(|part| std::fs::read_dir(part.path()).unwrap());
    let names = files.map(|file| file.unwrap().file_name().into_string().unwrap());
    names.collect()
}

#[test]
fn conf_ci_10_caches_are_found_by_name() {
    let work = Work::start();
    let find = |key: &str| work.found(key, &[]);
    let found = |key: &str, more: &[&str]| work.found(key, more);
    assert_eq!(found("deps-1", &["deps-"]), None);
    assert!(work.is_saved("deps-1", b"one"));
    // It never changes.
    assert!(!work.is_saved("deps-1", b"another"));
    assert!(work.is_saved("deps-2", b"two"));
    assert!(work.is_saved("tools", b"three"));

    assert_eq!(find("deps-1").as_deref(), Some("deps-1"));
    assert_eq!(find("deps-3"), None);
    assert_eq!(find("deps").as_deref(), Some("deps-2"), "the newest");
    let some = found("x", &["y", "tool", "deps-"]);
    assert_eq!(some.as_deref(), Some("tools"), "the first that fits");
    // They have no meaning but their characters.
    assert_eq!(found("%", &["deps_", "DEPS"]), None);
    let other = work.find("deps-1", &["deps-"], "other");
    assert_eq!(other.json(), json!({"cache": null}));

    let cache = work.find("deps-1", &[], "v").json()["cache"].clone();
    assert_eq!(
        (&cache["size"], &cache["sha256"]),
        (&json!(3), &json!(hash(b"one")))
    );
    let id = cache["id"].as_str().unwrap();
    assert_eq!(work.call("GET", &format!("/{id}"), None).bytes, b"one");
    assert_eq!(
        files(&work.w),
        [&b"one"[..], b"two", b"three"].map(hash).into()
    );

    assert_eq!(why(&work.save("a,b", b"x", &[])), "key invalid");
    assert_eq!(
        why(&work.save("a", b"x", &[("version", "1")])),
        "version invalid"
    );
    assert_eq!(
        why(&work.save("a", b"x", &[("sha256", &hash(b"y"))])),
        "sha256 mismatch"
    );
    assert_eq!(why(&work.save("a", &[0; 4001], &[])), "size too_large");
    assert_eq!(
        why(&work.find("a", &["a"; 11], "v")),
        "restore_keys too_many"
    );
    assert_eq!(why(&work.find("a", &["a\nb"], "v")), "key invalid");

    // Only the runner that has the job can do this, and only while it does.
    let other = register(&work.w, &json!({}));
    let mut stranger = Work {
        runner: other,
        ..work
    };
    assert_eq!(stranger.find("deps-1", &[], "v").status, 404);
    assert_eq!(stranger.save("a", b"x", &[]).status, 404);
    assert_eq!(stranger.call("GET", &format!("/{id}"), None).status, 404);
    stranger.runner = work.runner;
    report(
        &stranger.w.s,
        &stranger.runner,
        &stranger.task,
        &end("success"),
    );
    settled(&stranger.w.s);
    assert_eq!(stranger.find("deps-1", &[], "v").status, 404);
    assert_eq!(stranger.save("a", b"x", &[]).status, 404);
}

/// Runs of different kinds each save an entry, and then try to read all of
/// them.
#[test]
fn conf_ci_09_cache_entries_stay_where_they_were_made() {
    let work = Work::start();
    let w = &work.w;
    let mut alice = w.s.login("alice", PASSWORD);
    let made = create_repo(&mut alice, "alice", "other", "private");
    assert_eq!(made.status, 303);
    let (git, dir) = (GitClient::new(), work.dir.path().join("work"));
    git.ok(&dir, &["push", "-q", "origin", "HEAD:topic"]);
    for (name, target) in [("a", "topic"), ("b", "main"), ("c", "topic")] {
        commit(&git, &dir, &[(name, name)]);
        let to = format!("HEAD:{name}");
        git.ok(&dir, &["push", "-q", "origin", &to]);
        let body = json!({"title": name, "source_branch": name, "target_branch": target});
        open(w, &w.alice, body);
    }
    settled(&w.s);
    // Its trust, its ref, and whose merge request it is.
    let kinds = [
        ("main", "trusted", "refs/heads/main", 0),
        ("topic", "trusted", "refs/heads/topic", 0),
        ("mr-to-topic", "trusted", "refs/merge-requests/2/head", 2),
        ("fork-to-main", "external", "refs/merge-requests/3/head", 3),
        ("fork-to-topic", "external", "refs/merge-requests/4/head", 4),
        // Such as a deploy key that pushes to the default branch.
        ("unknown-on-main", "external", "refs/heads/main", 0),
    ];
    let be = |(_, trust, name, mr): (&str, &str, &str, i32)| {
        work.sql(&format!(
            "UPDATE ci_jobs SET trust = '{trust}' WHERE task_id IS NOT NULL;
             UPDATE workflow_runs SET trust = '{trust}', ref = '{name}',
                 mr_id = (SELECT id FROM merge_requests WHERE number = {mr}),
                 revision = CASE WHEN {mr} > 0 THEN 1 END
             WHERE id = (SELECT run_id FROM ci_jobs WHERE task_id IS NOT NULL)"
        ));
    };
    for kind in kinds {
        be(kind);
        // The same key everywhere, and one that nobody else has.
        assert!(work.is_saved("same", kind.0.as_bytes()));
    }
    let ids = "SELECT string_agg(id::text, ' ' ORDER BY created_at) FROM ci_caches";
    let ids = w.s.db.query_one(ids);
    let readable = || -> Vec<&str> {
        let mut names = Vec::new();
        for ((name, ..), id) in kinds.iter().zip(ids.split(' ')) {
            let r = work.call("GET", &format!("/{id}"), None);
            assert!([200, 404].contains(&r.status), "{}", r.status);
            if r.status == 200 {
                names.push(*name);
            }
        }
        names
    };
    let expected: [&[&str]; 6] = [
        &["main"],
        &["main", "topic"],
        &["main", "topic", "mr-to-topic"],
        &["main", "fork-to-main"],
        &["main", "topic", "fork-to-topic"],
        &["main", "unknown-on-main"],
    ];
    for (kind, expected) in kinds.into_iter().zip(expected) {
        be(kind);
        assert_eq!(readable(), expected, "{}", kind.0);
        // Its own comes first.
        let found = work.find("same", &[], "v").json()["cache"]["sha256"].clone();
        assert_eq!(found, hash(kind.0.as_bytes()), "{}", kind.0);
    }

    // Then the target's, then the default branch's. The whole name counts
    // more than whose it is.
    be(kinds[2]);
    for expected in ["mr-to-topic", "topic", "main"] {
        let found = work.find("sa", &[], "v").json()["cache"]["sha256"].clone();
        assert_eq!(found, hash(expected.as_bytes()), "{expected}");
        let gone = hash(expected.as_bytes());
        work.sql(&format!("DELETE FROM ci_caches WHERE sha256 = '{gone}'"));
    }
    assert_eq!(work.found("sa", &["same"]), None);
    assert!(work.is_saved("same-1", b"1"));
    be(kinds[0]);
    assert!(work.is_saved("same", b"2"));
    be(kinds[2]);
    assert_eq!(work.found("same", &["same-"]).as_deref(), Some("same"));

    // Nor does another repository see any of it.
    work.sql(
        "UPDATE ci_jobs SET repo_id = (SELECT id FROM repositories WHERE name = 'other')
         WHERE task_id IS NOT NULL",
    );
    be(kinds[0]);
    assert_eq!(readable(), Vec::<&str>::new());
    assert_eq!(work.found("same", &[]), None);
}

#[test]
fn conf_ci_04_the_least_used_caches_make_room() {
    let work = Work::start();
    let trust = |trust: &str| {
        work.sql(&format!(
            "UPDATE ci_jobs SET trust = '{trust}'; UPDATE workflow_runs SET trust = '{trust}'"
        ));
    };
    let all = || {
        let all = "SELECT coalesce(string_agg(key, ' ' ORDER BY key), '') FROM ci_caches";
        let all = work.w.s.db.query_one(all);
        let count = all.split_whitespace().count();
        assert_eq!(files(&work.w).len(), count, "a file for each: {all}");
        all
    };
    assert!(work.is_saved("a", &[1; 2000]));
    assert!(work.is_saved("b", &[2; 2000]));
    work.sql("UPDATE ci_caches SET used_at = now() - interval '1 day'");
    let id = work.find("a", &[], "v").json()["cache"]["id"].clone();
    let id = id.as_str().unwrap();
    assert_eq!(work.call("GET", &format!("/{id}"), None).status, 200);
    assert!(work.is_saved("c", &[3; 2000]));
    assert_eq!(all(), "a c");

    // External runs push out nothing of the team's, but the team what's
    // theirs, even if it's newer.
    trust("external");
    assert_eq!(why(&work.save("out", &[4; 2000], &[])), "size no_room");
    assert!(work.is_saved("out-1", &[4; 800]));
    assert!(work.is_saved("out-2", &[5; 800]));
    assert_eq!(all(), "a c out-2");
    trust("trusted");
    assert!(work.is_saved("d", &[6; 1000]));
    assert_eq!(all(), "a c d");

    // There's a limit for their number, too.
    for key in ["e", "f", "g", "h", "i"] {
        assert!(work.is_saved(key, key.as_bytes()));
    }
    assert_eq!(all(), "d e f g h i");
    let mut w = work.w;

    // Those that nobody uses go, and files without an entry, but not what's
    // just arriving.
    w.s.db
        .execute("UPDATE ci_caches SET used_at = now() - interval '31 days' WHERE key <= 'd'");
    let place = w.s.data_dir().join("ci/caches");
    let (left, new) = (hash(b"left"), hash(b"new"));
    for name in [&left, &new] {
        std::fs::create_dir_all(place.join(&name[..2])).unwrap();
        std::fs::write(place.join(&name[..2]).join(name), "x").unwrap();
    }
    for name in files(&w).into_iter().filter(|name| *name != new) {
        let path = place.join(&name[..2]).join(name);
        let file = std::fs::File::options().append(true).open(path).unwrap();
        let long_ago = SystemTime::now() - Duration::from_secs(7200);
        file.set_modified(long_ago).unwrap();
    }
    w.s.stop();
    w.s.start_again(&slath_bin()).unwrap();
    let expected: BTreeSet<_> = ["e", "f", "g", "h", "i"]
        .map(|key| hash(key.as_bytes()))
        .into_iter()
        .chain([new])
        .collect();
    eventually(&w.s, "old caches are removed", || files(&w) == expected);
}

#[test]
fn conf_ci_04_people_who_can_write_look_at_caches_and_delete_them() {
    let work = Work::start();
    let w = &work.w;
    for (key, content) in [("a", &b"1"[..]), ("b", b"22"), ("c", b"333")] {
        assert!(work.is_saved(key, content));
    }
    work.sql("UPDATE ci_caches SET used_at = now() - interval '1 day' WHERE key = 'c'");
    let all = |token: &str, more: &str| w.api(token, "GET", &format!("/ci/caches{more}"), None);
    let keys = |page: &Value| -> Vec<String> {
        let items = page["items"].as_array().unwrap().iter();
        items
            .map(|c| c["key"].as_str().unwrap().to_owned())
            .collect()
    };
    let page = all(&w.bob, "").json();
    assert_eq!(keys(&page), ["b", "a", "c"], "the last used first");
    let last = &page["items"][2];
    let about = (&last["ref"], &last["is_external"], &last["size"]);
    assert_eq!(about, (&json!("refs/heads/main"), &json!(false), &json!(3)));
    let first = all(&w.bob, "?limit=2").json();
    assert_eq!(keys(&first), ["b", "a"]);
    let next = first["next_cursor"].as_str().unwrap();
    let next = all(&w.bob, &format!("?limit=2&cursor={next}")).json();
    assert_eq!(
        (keys(&next), &next["next_cursor"]),
        (vec!["c".to_owned()], &Value::Null)
    );

    // Only those who can write see them, and only those of this repository.
    let mut dave = w.s.login("dave", PASSWORD);
    let dave = create_token(&mut dave, "write", &["repo:write"]);
    let id = |n: usize| page["items"][n]["id"].as_str().unwrap().to_owned();
    let delete = |token: &str, rest: &str| {
        w.api(token, "DELETE", &format!("/ci/caches{rest}"), None)
            .status
    };
    let of_a = format!("/{}", id(1));
    assert_eq!(
        (all(&w.carol, "").status, all(&dave, "").status),
        (403, 404)
    );
    assert_eq!((delete(&w.carol, &of_a), delete(&dave, "")), (403, 404));
    let mut alice = w.s.login("alice", PASSWORD);
    let made = create_repo(&mut alice, "alice", "other", "private");
    assert_eq!(made.status, 303);
    let path = format!("/api/v1/repos/alice/other/ci/caches{of_a}");
    let r = w.s.client().api("DELETE", &path, Some(&w.alice), None);
    assert_eq!(r.status, 404);
    assert_eq!((delete(&w.bob, "/nothing"), files(w).len()), (404, 3));
    assert_eq!((delete(&w.bob, &of_a), delete(&w.bob, &of_a)), (204, 404));
    assert_eq!(files(w), [&b"22"[..], b"333"].map(hash).into());

    assert_eq!((delete(&w.bob, ""), delete(&w.bob, "")), (204, 204));
    assert_eq!(files(w), BTreeSet::new());
    let audited = "SELECT string_agg(data->>'count', ' ' ORDER BY id) FROM audit_events
        WHERE action = 'ci.cache_removed'";
    assert_eq!(w.s.db.query_one(audited), "1 2");
}

#[test]
fn conf_ci_04_the_settings_show_how_much_room_caches_take() {
    let work = Work::start();
    let w = &work.w;
    let mut alice = w.s.login("alice", PASSWORD);
    let settings = "/alice/demo/settings/ci";
    assert!(!alice.get(settings).body.contains("storage-heading"));
    assert!(work.is_saved("a", &[1; 600]) && work.is_saved("b", &[2; 1900]));
    let page = alice.get(settings).body;
    for part in [
        "2.4 KiB of 4.8 KiB",
        "value=\"50\" aria-label=\"Caches: 2.4 KiB of 4.8 KiB\"",
    ] {
        assert!(page.contains(part), "{part}: {page}");
    }
    assert!(!page.contains("Artifacts:"), "there are none");
    let delete = format!("{settings}/caches/delete");
    let mut bob = w.s.login("bob", PASSWORD);
    let csrf = csrf_token(&bob.get("/-/settings/profile").body).unwrap();
    let r = bob.post_form(&delete, &[("_csrf", &csrf)]);
    assert_eq!(
        (r.status, files(w).len()),
        (404, 2),
        "it's a page of admins"
    );
    let r = submit(&mut alice, settings, &delete, &[]);
    assert_eq!(r.status, 303, "{}", r.body);
    assert_eq!(files(w), BTreeSet::new());
    assert!(!alice.get(settings).body.contains("storage-heading"));
}
