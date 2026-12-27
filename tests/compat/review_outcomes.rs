// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Review outcomes (REVIEW-34): Slath sees in Git what becomes of a change
//! after it has landed, and counts it per review tier. Nothing that it finds
//! changes what a merge request needs.

use serde_json::{Value, json};
use slath_tests::http::create_token;
use slath_tests::server::PASSWORD;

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
    assert_eq!(d.outcome(&guide), ("reverted".to_owned(), number.clone()));
    // Nobody has to look at it anymore, and its page says why.
    let waits = |l: &Value| l["merge_request"] == 1;
    assert!(!d.landings("?reviewed=false").iter().any(waits));
    let mut bob = d.s.login("bob", PASSWORD);
    let page = bob.get(&guide).body;
    let link = format!("reverted this with <a href=\"{undo}\">!{number}</a>");
    assert!(page.contains(&link), "{page}");
    assert!(!page.contains("Mark as reviewed"), "{page}");
    let list = bob
        .get("/alice/demo/merge-requests?view=after-landing")
        .body;
    let row = |path: &str| list.contains(&format!("href=\"{path}\""));
    assert_eq!((row(&guide), row(&more)), (false, true), "{list}");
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
    // Whoever reviews it can go there.
    let last = d.open("c", &[("docs/a.md", b"ONE\nII\nthree\nfour\nV\n")]);
    d.merge(&last, None);
    let commit = d.push(|| d.commit("docs/a.md", "ONE\nII\nthree\nfour\n5\n", "Correct it"));
    assert_eq!(d.outcome(&last), is("changed_again"));
    let mut bob = d.s.login("bob", PASSWORD);
    let behind = [
        (&path, next.clone(), format!("!{number}")),
        (
            &last,
            format!("/alice/demo/commit/{commit}"),
            "a later commit".to_owned(),
        ),
    ];
    for (landed, url, what) in behind {
        let page = bob.get(landed).body;
        let says = format!(", and <a href=\"{url}\">{what}</a> has changed it since. Look");
        assert!(page.contains(&says), "{page}");
    }

    // Later, it's an ordinary change.
    d.age(15);
    assert_eq!(d.outcome(&next), is("held"));
    d.push(|| d.commit("docs/a.md", "ONE\nzwei\nthree\nfour\nfive\n", "Much later"));
    assert_eq!(d.outcome(&next), is("held"));
}

#[test]
fn conf_review_34_outcomes_are_counted_per_tier() {
    let d = Demo::start();
    let code = d.open("code", &[("src/main.rs", b"fn main() {}\n")]);
    d.approve(&code);
    d.merge(&code, None);
    for name in ["a", "b", "c"] {
        let path = d.open(name, &[(&format!("docs/{name}.md"), b"one\n")]);
        d.merge(&path, None);
    }
    // What had the full review counts, but nobody is asked to look at it.
    assert_eq!(d.landings("").len(), 4);
    assert_eq!(d.landings("?reviewed=false").len(), 3);
    settled(&d.s);
    d.age(20);
    let last = d.open("d", &[("docs/d.md", b"one\n")]);
    d.merge(&last, None);
    settled(&d.s);
    d.push(|| {
        d.git.ok(&d.w, &["rm", "-q", "docs/a.md"]);
        d.git.ok(&d.w, &["commit", "-q", "-m", "Without it"]);
    });
    settled(&d.s);
    let counts = |query: &str| d.get(&d.alice, &format!("/alice/demo/landings/outcomes{query}"));
    let all = counts("");
    let docs = json!({"tier": "docs", "landings": 4, "held": 2, "changed_again": 0,
        "reverted": 1, "unknown": 0, "open": 1});
    let standard = json!({"tier": "standard", "landings": 1, "held": 1, "changed_again": 0,
        "reverted": 0, "unknown": 0, "open": 0});
    assert_eq!(all["tiers"], json!([docs, standard]));
    assert_eq!(counts("?branch=other")["tiers"], json!([]));
    assert_eq!(counts("?days=10")["tiers"][0]["landings"], 1);

    let mut alice = d.s.login("alice", PASSWORD);
    let page = alice.get("/alice/demo/settings/protections").body;
    for words in [
        "After landing",
        "2 held",
        "1 reverted",
        "1 too recent to say",
    ] {
        assert!(page.contains(words), "{words}: {page}");
    }

    // Only for those who can see the merge requests.
    d.s.create_user("mallory", PASSWORD, false);
    let mut mallory = d.s.login("mallory", PASSWORD);
    let mallory = create_token(&mut mallory, "mallory", &["repo:read"]);
    let seen = api(&d.s, &mallory, "GET", &code, None).status;
    let r = api(&d.s, &mallory, "GET", "/alice/demo/landings/outcomes", None);
    assert_eq!(r.status, seen);
}

#[test]
fn conf_review_34_a_proposed_tier_is_compared_and_never_applied() {
    let d = Demo::start();
    let bot = |name: &str, owner: &str| {
        let scopes = "statuses:write";
        let command = ["admin", "create-bot", "--owner", owner, "--name", name];
        let rest = [
            "--token-scopes",
            scopes,
            "--repo",
            "alice/demo",
            "--output",
            "json",
        ];
        let (ok, out, err) = d.s.slath(&[&command[..], &rest].concat(), None);
        assert!(ok, "{out}{err}");
        let role = Some(json!({"role": "write"}));
        let path = format!("/alice/demo/collaborators/{name}");
        let r = api(&d.s, &d.alice, "PUT", &path, role);
        assert!(r.status < 300, "{}", r.body);
        let made: Value = serde_json::from_str(&out).unwrap();
        made["token"].as_str().unwrap().to_owned()
    };
    let (eval, other) = (bot("eval-bot", "bob"), bot("other-bot", "bob"));
    let rule = |tiers: Value, proposed: Value| {
        let rule = json!({"pattern": "main", "required_approvals": 1, "tiers": tiers,
            "proposed_tier": proposed});
        api(
            &d.s,
            &d.alice,
            "POST",
            "/alice/demo/protections",
            Some(rule),
        )
    };
    let tiers = json!([{"name": "standard"}, {"name": "docs", "only": ["docs"], "approvals": 0}]);
    let check = json!({"context": "risk", "reporters": ["eval-bot"]});
    for (tiers, check) in [
        (json!([]), check.clone()),
        (
            tiers.clone(),
            json!({"context": "risk", "reporters": ["nobody"]}),
        ),
        (tiers.clone(), json!({"context": "", "reporters": []})),
    ] {
        let r = rule(tiers, check);
        assert_eq!(r.status, 422, "{}", r.body);
        assert!(r.body.contains("proposed_tier"), "{}", r.body);
    }
    let r = rule(tiers, check.clone());
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["proposed_tier"], check);

    let propose = |token: &str, path: &str, state: &str, tier: &str| {
        let head = d.get(&d.alice, path)["head_oid"].clone();
        let path = format!("/alice/demo/statuses/{}", head.as_str().unwrap());
        let body = json!({"context": "risk", "state": state, "description": tier});
        let r = api(&d.s, token, "POST", &path, Some(body));
        assert_eq!(r.status, 201, "{}", r.body);
    };
    let needs = |path: &str| d.get(&d.alice, &format!("{path}/mergeability"));
    // It proposes less review, and the change needs as much as before.
    let code = d.open("code", &[("src/main.rs", b"fn main() {}\n")]);
    let before = needs(&code);
    propose(&eval, &code, "success", "docs");
    let after = needs(&code);
    assert_eq!(after["requirements"], before["requirements"]);
    assert_eq!(after["tier"], before["tier"]);
    assert_eq!(after["mergeable"], false);
    d.approve(&code);
    d.merge(&code, None);
    // Neither does more review.
    let docs = d.open("docs", &[("docs/a.md", b"one\n")]);
    propose(&eval, &docs, "success", "standard");
    assert_eq!(needs(&docs)["mergeable"], true);
    d.merge(&docs, None);
    // What others report, what isn't a tier, and what isn't a success
    // proposes nothing.
    for (branch, token, state, tier) in [
        ("other", &other, "success", "docs"),
        ("name", &eval, "success", "Docs, I think"),
        ("failed", &eval, "failure", "docs"),
    ] {
        let path = d.open(branch, &[(&format!("docs/{branch}.md"), b"one\n")]);
        propose(token, &path, state, tier);
        d.merge(&path, None);
    }
    settled(&d.s);
    let of: Vec<(Value, Value)> = d
        .landings("")
        .iter()
        .map(|l| (l["tier"].clone(), l["proposed_tier"].clone()))
        .collect();
    let docs = || json!("docs");
    let expected = [
        (json!("standard"), docs()),
        (docs(), json!("standard")),
        (docs(), Value::Null),
        (docs(), Value::Null),
        (docs(), Value::Null),
    ];
    assert_eq!(of, expected);

    // How its proposals turned out.
    d.push(|| {
        d.git.ok(&d.w, &["rm", "-q", "src/main.rs"]);
        d.git.ok(&d.w, &["commit", "-q", "-m", "Without it"]);
    });
    settled(&d.s);
    let counts = d.get(&d.alice, "/alice/demo/landings/outcomes");
    let proposed = counts["proposed"].as_array().unwrap();
    let of: Vec<_> = proposed
        .iter()
        .map(|t| {
            (
                t["tier"].clone(),
                t["landings"].clone(),
                t["reverted"].clone(),
            )
        })
        .collect();
    let expected = [
        (docs(), json!(1), json!(1)),
        (json!("standard"), json!(1), json!(0)),
    ];
    assert_eq!(of, expected);
    let mut alice = d.s.login("alice", PASSWORD);
    let page = alice.get("/alice/demo/settings/protections").body;
    assert!(page.contains("(proposed)"), "{page}");
}
