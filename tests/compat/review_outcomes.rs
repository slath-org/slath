// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Review outcomes (REVIEW-34): Slath sees in Git what becomes of a change
//! after it has landed, and counts it per review tier. Nothing that it finds
//! changes what a merge request needs.

use serde_json::{Value, json};

use crate::ci_runs::settled;
use crate::facts::write;
use crate::fork_merge_requests::api;
use crate::review_after_landing::Demo;

impl Demo {
    /// The outcome of the first landing of a merge request, and the merge
    /// request behind it, once nothing is left to do.
    fn outcome(&self, path: &str) -> (String, Value) {
        settled(&self.s);
        let number: i64 = path.rsplit('/').next().unwrap().parse().unwrap();
        let all = self.landings("");
        let of = all.iter().find(|l| l["merge_request"] == number).unwrap();
        let by = of["outcome_merge_request"].clone();
        (of["outcome"].as_str().unwrap().to_owned(), by)
    }

    /// alice commits to main and pushes it. Returns the commit.
    fn push(&self, change: impl Fn()) -> String {
        self.git.ok(&self.w, &["fetch", "-q", &self.url, "main"]);
        self.git
            .ok(&self.w, &["switch", "-q", "-C", "main", "FETCH_HEAD"]);
        change();
        self.git.ok(&self.w, &["push", "-q", &self.url, "main"]);
        let head = self.git.ok(&self.w, &["rev-parse", "HEAD"]);
        head.trim().to_owned()
    }

    fn commit(&self, file: &str, text: &str, message: &str) {
        write(&self.w, file, text.as_bytes());
        self.git.ok(&self.w, &["add", "-A"]);
        self.git.ok(&self.w, &["commit", "-q", "-m", message]);
    }

    /// Lets everything that has landed be so many days old.
    fn age(&self, days: i32) {
        self.s.db.execute(&format!(
            "UPDATE mr_landings SET landed_at = now() - interval '{days} days'"
        ));
    }
}

fn is(outcome: &str) -> (String, Value) {
    (outcome.to_owned(), Value::Null)
}

#[test]
fn conf_review_34_an_exact_revert_is_noticed() {
    let d = Demo::start();
    let guide = d.open("guide", &[("docs/guide.md", b"How to\nand why\n")]);
    d.merge(&guide, None);
    let more = d.open("more", &[("docs/more.md", b"One\nTwo\n")]);
    d.merge(&more, None);
    assert_eq!(d.outcome(&guide), is("open"));

    // What a message says isn't enough.
    let commit = d.landings("")[0]["after_oid"].clone();
    let claim = format!("Revert \"guide\"\n\nThis reverts commit {commit}.");
    d.push(|| d.commit("README", "other\n", &claim));
    assert_eq!(d.outcome(&guide), is("open"));

    // By a merge request, though another file has changed since.
    let made = api(
        &d.s,
        &d.bob,
        "POST",
        &format!("{guide}/landings/1/revert"),
        None,
    );
    assert_eq!(made.status, 201, "{}", made.body);
    let number = made.json()["number"].clone();
    let undo = format!("/alice/demo/merge-requests/{number}");
    settled(&d.s);
    d.merge(&undo, None);
    assert_eq!(d.outcome(&guide), ("reverted".to_owned(), number));
    // Nobody has to look at it anymore.
    let waits = |l: &Value| l["merge_request"] == 1;
    assert!(!d.landings("?reviewed=false").iter().any(waits));
    assert_eq!(d.outcome(&more), is("open"));

    // By a push, as one of several commits.
    let merge = d.landings("")[1]["after_oid"].as_str().unwrap().to_owned();
    let head = d.push(|| {
        d.commit("README", "again\n", "Say it again");
        let revert = ["revert", "--no-edit", "-m", "1", &merge];
        d.git.ok(&d.w, &revert);
        d.commit("README", "and again\n", "And again");
    });
    let undone = d.git.ok(&d.w, &["rev-parse", "HEAD~1"]);
    assert_eq!(d.outcome(&more), is("reverted"));
    let of = &d.landings("")[1];
    assert_eq!(of["outcome_oid"], undone.trim());
    assert_ne!(of["outcome_oid"], head);
    // Even long after it has landed.
    let late = d.open("late", &[("docs/late.md", b"Late\n")]);
    d.merge(&late, None);
    settled(&d.s);
    d.age(300);
    assert_eq!(d.outcome(&late), is("held"));
    d.push(|| {
        d.git.ok(&d.w, &["rm", "-q", "docs/late.md"]);
        d.git.ok(&d.w, &["commit", "-q", "-m", "Tidy up"]);
    });
    assert_eq!(d.outcome(&late), is("reverted"));
}

#[test]
fn conf_review_34_lines_that_change_again_soon_are_noticed() {
    let d = Demo::start();
    d.push(|| d.commit("docs/a.md", "one\ntwo\nthree\n", "Begin"));
    let path = d.open("a", &[("docs/a.md", b"one\n2\nthree\nfour\n")]);
    d.merge(&path, None);
    // Lines from before it, and new ones, say nothing about it.
    d.push(|| d.commit("docs/a.md", "ONE\n2\nthree\nfour\nfive\n", "Go on"));
    assert_eq!(d.outcome(&path), is("open"));
    let next = d.open("b", &[("docs/a.md", b"ONE\nII\nthree\nfour\nfive\n")]);
    d.merge(&next, None);
    let number: i64 = next.rsplit('/').next().unwrap().parse().unwrap();
    assert_eq!(
        d.outcome(&path),
        ("changed_again".to_owned(), json!(number))
    );
    assert_eq!(d.outcome(&next), is("open"));

    // Later, it's an ordinary change.
    d.age(15);
    assert_eq!(d.outcome(&next), is("held"));
    d.push(|| d.commit("docs/a.md", "ONE\nzwei\nthree\nfour\nfive\n", "Much later"));
    assert_eq!(d.outcome(&next), is("held"));
}
