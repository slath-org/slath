// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! A merge and a push to the same merge request at the same moment. The
//! database is slowed down where they could get into each other's way.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::json;
use slath_tests::server::DEMO;

use crate::landed::{Ctx, commit, seed};

struct Race {
    c: Ctx,
    w: PathBuf,
    _dir: tempfile::TempDir,
    /// The merge request's number, and its head.
    n: i64,
    head: String,
}

impl Race {
    /// A merge request with one version, and a second commit that isn't
    /// pushed yet.
    fn start() -> Self {
        let c = Ctx::start();
        let dir = tempfile::tempdir().unwrap();
        let w = dir.path().join("w");
        seed(&c, &w);
        c.git.ok(&w, &["switch", "-q", "-c", "topic", "main"]);
        commit(&c, &w, "a.txt", "a\n", "Add a");
        c.push(&w, &["topic"]);
        let n = c.open_mr("topic");
        let head = c.git.ok(&w, &["rev-parse", "HEAD"]).trim().to_owned();
        std::fs::write(w.join("a.txt"), "b\n").unwrap();
        c.git.ok(&w, &["commit", "-q", "-a", "-m", "Sneak b in"]);
        let r = Self {
            c,
            w,
            _dir: dir,
            n,
            head,
        };
        r.is_quiet();
        r
    }

    fn eventually(&self, what: &str, sql: &str, wanted: &str) {
        let start = Instant::now();
        loop {
            let is = self.c.s.db.query_one(sql);
            if is == wanted {
                return;
            }
            let in_time = start.elapsed() < Duration::from_secs(30);
            assert!(in_time, "{what}: {is}\n{}", self.c.s.log());
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Every push has been handled.
    fn is_quiet(&self) {
        let left = "SELECT count(*)::text FROM jobs WHERE state IN ('ready', 'running')
                    AND kind = 'ref.updated'";
        self.eventually("a push isn't handled", left, "0");
    }

    /// Makes the database wait two seconds at `event`.
    fn slow(&self, event: &str) {
        self.c.s.db.execute(&format!(
            "CREATE FUNCTION slowly() RETURNS trigger LANGUAGE plpgsql
             AS $$ BEGIN PERFORM pg_sleep(2); RETURN NEW; END $$;
             CREATE TRIGGER slowly {event} EXECUTE FUNCTION slowly()"
        ));
    }

    fn waits(&self) {
        let asleep = "SELECT count(*)::text FROM pg_stat_activity
                      WHERE wait_event = 'PgSleep' AND datname = current_database()";
        self.eventually("nothing waits", asleep, "1");
    }

    fn merge(&self) -> slath_tests::http::Resp {
        let body = json!({"strategy": "merge-commit", "expected_head_oid": self.head});
        let path = format!("/merge-requests/{}/merge", self.n);
        self.c.api("POST", &path, Some(body))
    }

    /// The state of the merge request, its head, and how many versions it has.
    fn is(&self) -> (String, String, i64) {
        self.is_quiet();
        let m = self.c.mr(self.n);
        let text = |key: &str| m[key].as_str().unwrap().to_owned();
        (
            text("state"),
            text("head_oid"),
            m["revisions"].as_i64().unwrap(),
        )
    }

    fn new_head(&self) -> String {
        let head = self.c.git.ok(&self.w, &["rev-parse", "HEAD"]);
        head.trim().to_owned()
    }

    fn main_has(&self, commit: &str) -> bool {
        let dir = self.c.s.repo_path(&DEMO);
        let mut git = self.c.git.cmd(&dir);
        git.args(["merge-base", "--is-ancestor", commit, "main"]);
        git.output().unwrap().status.success()
    }
}

#[test]
fn conf_review_05_what_is_pushed_during_a_merge_is_no_part_of_it() {
    let r = Race::start();
    r.slow("BEFORE UPDATE OF state ON merge_requests FOR EACH ROW WHEN (NEW.state = 'merged')");
    std::thread::scope(|scope| {
        let merge = scope.spawn(|| r.merge());
        r.waits();
        r.c.push(&r.w, &["topic"]);
        let merge = merge.join().unwrap();
        assert_eq!(merge.status, 200, "{}\n{}", merge.body, r.c.s.log());
    });
    // It doesn't show a commit that hasn't landed.
    assert_eq!(r.is(), ("merged".to_owned(), r.head.clone(), 1));
    assert!(r.main_has(&r.head) && !r.main_has(&r.new_head()));
}

#[test]
fn conf_review_05_a_merge_sees_the_version_that_is_being_recorded() {
    let r = Race::start();
    r.slow("AFTER INSERT ON mr_revisions FOR EACH ROW WHEN (NEW.seq = 2)");
    std::thread::scope(|scope| {
        // The push shows what it changed, so it ends after that.
        scope.spawn(|| r.c.push(&r.w, &["topic"]));
        r.waits();
        let merge = r.merge();
        assert_eq!(merge.status, 409, "{}\n{}", merge.body, r.c.s.log());
    });
    assert_eq!(r.is(), ("open".to_owned(), r.new_head(), 2));
    assert!(!r.main_has(&r.head));
}

#[test]
fn conf_review_05_an_attempt_that_failed_does_not_block_new_versions() {
    let r = Race::start();
    let id = r.c.s.db.query_one("SELECT id::text FROM merge_requests");
    let pin = format!("refs/slath/mr/{id}/r2");
    let dir = r.c.s.repo_path(&DEMO);
    // It had pinned another commit, and then the server stopped.
    r.c.git.ok(&dir, &["update-ref", &pin, "main"]);
    r.c.push(&r.w, &["topic"]);
    r.eventually(
        "the push makes no version",
        "SELECT count(*)::text FROM mr_revisions",
        "2",
    );
    assert_eq!(r.is(), ("open".to_owned(), r.new_head(), 2));
    let pinned = r.c.git.ok(&dir, &["rev-parse", &pin]);
    assert_eq!(pinned.trim(), r.new_head());
}
