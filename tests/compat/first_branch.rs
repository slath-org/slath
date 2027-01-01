// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The first push into a new repository: which branch becomes the default
//! one, and what somebody is told who can't push with their token.

use std::path::PathBuf;

use serde_json::json;
use slath_tests::http::create_token;
use slath_tests::server::{DEMO, GitClient, PASSWORD, TestServer};

const REPO: &str = "/api/v1/repos/alice/demo";

struct Ctx {
    s: TestServer,
    git: GitClient,
    dir: tempfile::TempDir,
}

impl Ctx {
    /// A new server, and a project on this computer.
    fn new(branch: &str) -> Self {
        let c = Self {
            s: TestServer::start(),
            git: GitClient::new(),
            dir: tempfile::tempdir().unwrap(),
        };
        c.git.ok(&c.work(), &["init", "-q", "-b", branch]);
        c
    }

    fn work(&self) -> PathBuf {
        self.dir.path().to_owned()
    }

    fn commit(&self, name: &str) {
        std::fs::write(self.work().join(name), name).unwrap();
        self.git.ok(&self.work(), &["add", "."]);
        self.git.ok(&self.work(), &["commit", "-qm", name]);
    }

    /// Pushes as `user:token` and returns what Git printed.
    fn push(&self, token: &str, refs: &[&str]) -> (bool, String) {
        let url = self.s.url(&DEMO);
        let (_, host) = url.split_once('@').unwrap();
        let url = format!("http://git:{token}@{host}");
        let args: Vec<_> = ["push", &url]
            .into_iter()
            .chain(refs.iter().copied())
            .collect();
        let out = self.git.cmd(&self.work()).args(args).output().unwrap();
        let text = String::from_utf8_lossy(&out.stderr).into_owned();
        (out.status.success(), text)
    }

    fn token(&self, user: &str, scopes: &[&str]) -> String {
        create_token(&mut self.s.login(user, PASSWORD), "test", scopes)
    }

    fn default_branch(&self, token: &str) -> String {
        let r = self.s.client().api("GET", REPO, Some(token), None).json();
        let head = std::fs::read_to_string(self.s.repo_path(&DEMO).join("HEAD")).unwrap();
        let branch = r["default_branch"].as_str().unwrap().to_owned();
        assert_eq!(head.trim(), format!("ref: refs/heads/{branch}"));
        branch
    }
}

#[test]
fn a_first_push_with_another_name_makes_it_the_default_branch() {
    let c = Ctx::new("master");
    c.commit("one");
    let token = c.token("alice", &["repo:write"]);
    assert_eq!(c.default_branch(&token), "main");
    let (ok, said) = c.push(&token, &["master"]);
    assert!(ok, "{said}");
    assert!(
        said.contains("slath: master is this repository’s default branch now"),
        "{said}"
    );
    assert!(!said.contains("Create a merge request"), "{said}");
    assert_eq!(c.default_branch(&token), "master");

    // From then on, it stays, and merge requests go there.
    c.git.ok(&c.work(), &["switch", "-qc", "main"]);
    c.commit("two");
    let (ok, said) = c.push(&token, &["main"]);
    assert!(ok, "{said}");
    assert!(!said.contains("default branch"), "{said}");
    assert!(said.contains("Create a merge request for main"), "{said}");
    assert_eq!(c.default_branch(&token), "master");
    let mut alice = c.s.login("alice", PASSWORD);
    let page = alice.get("/alice/demo/compare?source=main");
    assert_eq!(page.status, 200, "{}", page.body);
}

#[test]
fn several_branches_need_a_usual_name_among_them() {
    let c = Ctx::new("trunk");
    c.commit("one");
    c.git.ok(&c.work(), &["branch", "idea"]);
    let token = c.token("alice", &["repo:write"]);
    let (ok, said) = c.push(&token, &["trunk", "idea"]);
    assert!(ok, "{said}");
    assert!(
        said.contains("slath: the default branch main doesn’t exist yet; merge requests need it"),
        "{said}"
    );
    assert!(!said.contains("Create a merge request"), "{said}");
    assert_eq!(c.default_branch(&token), "main");
    let mut alice = c.s.login("alice", PASSWORD);
    let home = alice.get("/alice/demo").body;
    assert!(!home.contains("You pushed to"), "{home}");

    c.git.ok(&c.work(), &["branch", "master"]);
    let (ok, said) = c.push(&token, &["master"]);
    assert!(ok, "{said}");
    assert!(
        said.contains("master is this repository’s default branch now"),
        "{said}"
    );
    assert_eq!(c.default_branch(&token), "master");
}

#[test]
fn a_branch_for_one_change_and_people_without_the_right_change_no_default() {
    let c = Ctx::new("push-one");
    c.commit("one");
    let token = c.token("alice", &["repo:write"]);
    let (ok, said) = c.push(&token, &["push-one"]);
    assert!(ok, "{said}");
    assert!(
        said.contains("the default branch main doesn’t exist yet"),
        "{said}"
    );
    assert_eq!(c.default_branch(&token), "main");

    c.s.create_user("bob", PASSWORD, false);
    let role = json!({"role": "write"});
    let path = format!("{REPO}/collaborators/bob");
    let r = c.s.client().api("PUT", &path, Some(&token), Some(&role));
    assert!(r.status < 300, "{}", r.body);
    let bob = c.token("bob", &["repo:write"]);
    let (ok, said) = c.push(&bob, &["push-one:work"]);
    assert!(ok, "{said}");
    assert!(
        said.contains("the default branch main doesn’t exist yet"),
        "{said}"
    );
    assert_eq!(c.default_branch(&token), "main");

    let (ok, said) = c.push(&bob, &["push-one:main"]);
    assert!(ok, "{said}");
    assert!(!said.contains("default branch"), "{said}");
}

#[test]
fn a_push_with_a_token_that_can_only_read_says_what_it_lacks() {
    let c = Ctx::new("main");
    c.commit("one");
    let token = c.token("alice", &["repo:read"]);
    let (ok, said) = c.push(&token, &["main"]);
    assert!(!ok);
    assert!(
        said.contains("this token can’t push; create one with the repo:write scope"),
        "{said}"
    );
    // The page of the empty repository prepares one that can.
    let mut alice = c.s.login("alice", PASSWORD);
    assert!(
        alice
            .get("/alice/demo")
            .body
            .contains("/-/settings/tokens?for=push")
    );
    let chosen = |page: String| {
        let boxes = page
            .split("<input")
            .filter(|i| i.contains(r#"name="scopes""#));
        let on = boxes.filter(|i| i.split('>').next().unwrap().contains(" checked"));
        on.map(|i| {
            i.split(r#"value=""#)
                .nth(1)
                .unwrap()
                .split('"')
                .next()
                .unwrap()
                .to_owned()
        })
        .collect::<Vec<_>>()
    };
    assert_eq!(
        chosen(alice.get("/-/settings/tokens?for=push").body),
        ["repo:write"]
    );
    assert_eq!(
        chosen(alice.get("/-/settings/tokens?for=admin").body),
        ["repo:read"]
    );
    assert_eq!(chosen(alice.get("/-/settings/tokens").body), ["repo:read"]);

    // Without the right to push, the scope isn't what's missing.
    c.s.create_user("bob", PASSWORD, false);
    let mut admin = c.s.login("alice", PASSWORD);
    let writer = create_token(&mut admin, "admin", &["repo:write"]);
    let role = json!({"role": "read"});
    let path = format!("{REPO}/collaborators/bob");
    let r = c.s.client().api("PUT", &path, Some(&writer), Some(&role));
    assert!(r.status < 300, "{}", r.body);
    let (ok, said) = c.push(&c.token("bob", &["repo:write"]), &["main"]);
    assert!(!ok);
    assert!(said.contains("you don’t have permission to push"), "{said}");
}
