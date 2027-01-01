// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Checking CI workflows through the API: who may, with which settings,
//! and within which limits.

use serde_json::{Value, json};
use slath_tests::contract::check;
use slath_tests::http::{create_repo, create_token};
use slath_tests::server::{PASSWORD, TestServer};

const TEMPLATE: &str = "/api/v1/repos/{ns}/{repo}/ci/lint";

/// A workflow whose only step has these lines, which start in line 6.
fn workflow(step: &str) -> String {
    format!("on: push\njobs:\n  a:\n    runs-on: x\n    steps:\n      - {step}\n")
}

fn files(files: &[(&str, &str)]) -> Value {
    let file = |(path, content): &(&str, &str)| json!({"path": path, "content": content});
    json!({"files": files.iter().map(file).collect::<Vec<_>>()})
}

#[test]
fn conf_ci_07_the_api_checks_workflows_with_the_instances_settings() {
    let extra = "\n[ci.script_inputs]\n\"acme/run\" = [\"code\"]\n";
    let s = TestServer::start_full(&[], extra);
    for user in ["alice", "bob"] {
        s.create_user(user, PASSWORD, false);
    }
    let mut alice = s.login("alice", PASSWORD);
    create_repo(&mut alice, "alice", "pub", "public");
    create_repo(&mut alice, "alice", "priv", "private");
    let alice = create_token(&mut alice, "api", &["repo:read"]);
    let bob = create_token(&mut s.login("bob", PASSWORD), "api", &["repo:read"]);
    let mut c = s.client();
    let mut call = |repo: &str, token: Option<&str>, body: &Value| {
        let path = format!("/api/v1/repos/alice/{repo}/ci/lint");
        let r = c.api("POST", &path, token, Some(body));
        check("POST", TEMPLATE, &r);
        let body: Value = serde_json::from_str(&r.body).unwrap();
        (r.status, body)
    };

    let good = workflow("run: make");
    let bad = workflow("run: echo ${{ github.head_ref }}");
    let both = files(&[("ci.yml", &good), ("<b>.yml", &bad)]);
    let (status, body) = call("pub", Some(&bob), &both);
    assert_eq!((status, &body["ok"]), (200, &json!(false)), "{body}");
    assert_eq!(body["files"][0], json!({"path": "ci.yml", "problems": []}));
    assert_eq!(body["files"][1]["path"], "<b>.yml");
    let problem = &body["files"][1]["problems"][0];
    assert_eq!(
        (&problem["line"], &problem["column"], &problem["severity"]),
        (&json!(6), &json!(19), &json!("error")),
        "{body}"
    );

    // The instance's own script inputs count besides the built-in one.
    let commit = "0123456789abcdef0123456789abcdef01234567";
    for (action, input) in [("acme/run", "code"), ("actions/github-script", "script")] {
        let step =
            format!("{{uses: {action}@{commit}, with: {{{input}: '${{{{ github.ref }}}}'}}}}");
        let (_, body) = call("pub", Some(&bob), &files(&[("ci.yml", &workflow(&step))]));
        let message = body["files"][0]["problems"][0]["message"].as_str().unwrap();
        assert!(
            message.contains(&format!("`{input}` can’t contain")),
            "{body}"
        );
    }

    // Who can't read the repository can't tell that it exists.
    let one = files(&[("ci.yml", &good)]);
    let (status, body) = call("priv", Some(&alice), &one);
    assert_eq!((status, &body["ok"]), (200, &json!(true)));
    assert_eq!(call("priv", Some(&bob), &one).0, 404);
    assert_eq!(call("missing", Some(&bob), &one).0, 404);
    assert_eq!(call("pub", None, &one).0, 401);
    assert_eq!(call("priv", None, &one).0, 401);

    // Between 1 and 50 files.
    assert_eq!(call("pub", Some(&bob), &files(&[])).0, 422);
    let many = |n| files(&vec![("ci.yml", good.as_str()); n]);
    assert_eq!(call("pub", Some(&bob), &many(50)).0, 200);
    assert_eq!(call("pub", Some(&bob), &many(51)).0, 422);
}
