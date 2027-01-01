// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Search finds merge requests by what they and their comments say, and only
//! for those who can read them.

use serde_json::json;
use slath_tests::server::PASSWORD;

use crate::landed::{Ctx, commit, seed};

#[test]
fn search_finds_merge_requests_and_their_comments() {
    let c = Ctx::start();
    let d = tempfile::tempdir().unwrap();
    let w = d.path().join("w");
    seed(&c, &w);
    for (branch, file) in [("quokka", "a.txt"), ("zebra", "b.txt")] {
        c.git.ok(&w, &["switch", "-q", "-c", branch, "main"]);
        commit(&c, &w, file, "new\n", "Add a file");
        c.push(&w, &[branch]);
    }
    let (first, second) = (c.open_mr("quokka"), c.open_mr("zebra"));
    let comment = json!({"body": "Like the quokka"});
    let path = format!("/merge-requests/{second}/comments");
    let r = c.api("POST", &path, Some(comment));
    assert_eq!(r.status, 201, "{}", r.body);

    let search = |token: Option<&str>, query: &str| {
        let path = format!("/api/v1/search/merge-requests?{query}");
        let r = c.s.client().api("GET", &path, token, None);
        assert_eq!(r.status, 200, "{}", r.body);
        let found = r.json()["items"].as_array().unwrap().clone();
        let found = found.iter().map(|m| m["number"].as_i64().unwrap());
        found.collect::<Vec<_>>()
    };
    let alice = Some(c.token.as_str());
    // The title counts more than a comment.
    assert_eq!(search(alice, "q=quokka"), [first, second]);
    assert_eq!(search(alice, "q=quokka&repo=alice/demo"), [first, second]);
    assert_eq!(search(alice, "q=zebra"), [second]);
    assert_eq!(search(alice, "q=quokka+-like"), [first]);

    // The page names them with their state, and keeps to the repository.
    let page = |query: &str| {
        let mut alice = c.s.login("alice", PASSWORD);
        let r = alice.get(&format!("/-/search?type=merge-requests&{query}"));
        assert_eq!(r.status, 200, "{}", r.body);
        r.body
    };
    let shown = page("q=quokka&repo=alice/demo");
    assert!(shown.contains("2 results"), "{shown}");
    assert!(shown.contains(&format!("alice/demo!{first}")), "{shown}");
    assert!(shown.contains(&format!("/alice/demo/merge-requests/{first}")));
    assert!(shown.contains("type=issues&#38;repo=alice"), "{shown}");

    // Nobody else learns of them while the repository is private.
    let set = |visibility: &str| {
        let r = c.api("PATCH", "", Some(json!({"visibility": visibility})));
        assert_eq!(r.status, 200, "{}", r.body);
    };
    set("private");
    assert!(search(None, "q=quokka").is_empty());
    let scoped = "/api/v1/search/merge-requests?q=quokka&repo=alice/demo";
    assert_eq!(c.s.client().api("GET", scoped, None, None).status, 404);
    set("public");
    assert_eq!(search(None, "q=quokka"), [first, second]);
}
