// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Owners per area (REVIEW-24): `OWNERS.toml` files on the default branch
//! name who owns each area, and protection can require an approval from
//! the owners of every area a merge request touches.

use serde_json::{Value, json};
use slath_tests::http::{Client, create_repo, create_token, submit};
use slath_tests::server::{PASSWORD, TestServer};

pub(crate) struct Org {
    pub s: TestServer,
    pub alice: String,
}

impl Org {
    pub fn api(
        &self,
        token: &str,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> slath_tests::http::Resp {
        self.s.client().api(
            method,
            &format!("/api/v1/repos/acme/app{path}"),
            Some(token),
            body.as_ref(),
        )
    }
}

fn post(c: &mut Client, page: &str, action: &str, fields: &[(&str, &str)]) {
    let r = submit(c, page, action, fields);
    assert_eq!(r.status, 303, "{action}: {}", r.body);
}

/// The organization acme with the private repository acme/app: bob,
/// carol, and dave write; the team acme/dba has carol, acme/leads has
/// dave.
pub(crate) fn org() -> Org {
    let s = TestServer::start();
    for u in ["bob", "carol", "dave"] {
        s.create_user(u, PASSWORD, false);
    }
    let mut a = s.login("alice", PASSWORD);
    post(
        &mut a,
        "/-/orgs/new",
        "/-/orgs",
        &[("name", "acme"), ("display_name", "")],
    );
    assert_eq!(create_repo(&mut a, "acme", "app", "private").status, 303);
    for who in ["bob", "carol", "dave"] {
        post(
            &mut a,
            "/acme/-/members",
            "/acme/-/members",
            &[("username", who), ("role", "member")],
        );
    }
    for (team, member) in [("dba", "carol"), ("leads", "dave")] {
        post(
            &mut a,
            "/acme/-/teams",
            "/acme/-/teams",
            &[("name", team), ("description", "")],
        );
        post(
            &mut a,
            &format!("/acme/-/teams/{team}"),
            &format!("/acme/-/teams/{team}/members"),
            &[("username", member)],
        );
    }
    let alice = create_token(&mut a, "alice", &["repo:write", "mrs:write"]);
    let o = Org { s, alice };
    for who in ["bob", "carol", "dave"] {
        let r = o.api(
            &o.alice,
            "PUT",
            &format!("/collaborators/{who}"),
            Some(json!({"role": "write"})),
        );
        assert!(r.status < 300, "{}", r.body);
    }
    o
}

#[test]
fn conf_review_24_protection_requires_owners_with_an_override_team() {
    let o = org();
    let rule = |extra: Value| {
        let mut body = json!({"pattern": "main", "required_approvals": 0});
        for (k, v) in extra.as_object().unwrap() {
            body[k] = v.clone();
        }
        o.api(&o.alice, "POST", "/protections", Some(body))
    };
    let r = rule(json!({"require_owners": true, "owners_override": "acme/nobody"}));
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(r.body.contains("owners_override"), "{}", r.body);
    let r = rule(json!({"require_owners": true, "owners_override": "other/leads"}));
    assert_eq!(r.status, 422, "{}", r.body);
    let r = rule(json!({"require_owners": true, "owners_override": "acme/leads"}));
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["require_owners"], true);
    assert_eq!(r.json()["owners_override"], "acme/leads");
    // A tier can ask for owners.
    let r = rule(
        json!({"tiers": [{"name": "secure", "changes": ["secrets"], "approvals": 1, "owners": true}]}),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["tiers"][0]["owners"], true);
    assert_eq!(r.json()["require_owners"], false);
    assert_eq!(r.json()["owners_override"], Value::Null);
}
