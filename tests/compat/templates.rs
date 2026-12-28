// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Templates of issues and merge requests, from the default branch.

use std::path::PathBuf;

use serde_json::{Value, json};
use slath_tests::http::submit;
use slath_tests::server::{GitClient, PASSWORD};

use crate::ci_runs::{clone, commit};
use crate::work_orders::World;

const BUG: &str = "---\nname: Bug report\nabout: Something doesn't work\ntitle: \"[Bug]\"\n\
                   labels: bug, nonsense\nassignees: [bob, nobody]\n---\n**What happened?**\n";
const IDEA: &str = "---\nname: Idea\n---\nWhat would you like?\n";
const CONFIG: &str = "blank_issues_enabled: false\ncontact_links:\n\
                      \x20 - name: Report a security problem\n    url: SECURITY.md\n\
                      \x20 - name: Chat\n    url: https://chat.example/room\n    about: Ask us\n";
const ISSUES: &str = "/alice/demo/issues";
const NEW: &str = "/alice/demo/issues/new";

struct Templates {
    w: World,
    git: GitClient,
    dir: PathBuf,
    _tmp: tempfile::TempDir,
}

impl Templates {
    /// A repository with these files under `.slath/` on `main`. Like every
    /// new one, it has a label `bug`.
    fn start(files: &[(&str, &str)]) -> Self {
        let w = World::start();
        let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
        let dir = tmp.path().join("work");
        clone(&w, &git, &dir);
        let _tmp = tmp;
        let t = Self { w, git, dir, _tmp };
        t.push("main", files);
        t
    }

    fn push(&self, branch: &str, files: &[(&str, &str)]) {
        let named: Vec<_> = files
            .iter()
            .map(|(name, text)| (format!(".slath/{name}"), *text))
            .collect();
        let named: Vec<_> = named.iter().map(|(n, text)| (n.as_str(), *text)).collect();
        commit(&self.git, &self.dir, &named);
        self.git.ok(
            &self.dir,
            &["push", "-q", "origin", &format!("HEAD:{branch}")],
        );
    }

    fn api(&self, who: &str) -> Value {
        let r = self.w.api(who, "GET", "/templates", None);
        assert_eq!(r.status, 200, "{}", r.body);
        r.json()
    }

    fn issue(&self, number: &str) -> Value {
        let r = self
            .w
            .api(&self.w.alice, "GET", &format!("/issues/{number}"), None);
        r.json()
    }
}

#[test]
fn conf_issue_03_an_issue_starts_from_a_template() {
    let t = Templates::start(&[
        ("issue_templates/1-bug.md", BUG),
        ("issue_templates/2-idea.md", IDEA),
        ("issue_templates/config.yml", CONFIG),
    ]);
    let (mut bob, mut carol) = (t.w.s.login("bob", PASSWORD), t.w.s.login("carol", PASSWORD));
    // The page offers both and the links, and no blank issue.
    let page = carol.get(NEW).body;
    for has in [
        "href=\"/alice/demo/issues/new?template=1-bug\"",
        "Something doesn&#39;t work",
        "href=\"/alice/demo/issues/new?template=2-idea\"",
        "href=\"/alice/demo/blob/main/SECURITY.md\"",
        "href=\"https://chat.example/room\" rel=\"nofollow noopener noreferrer\"",
    ] {
        assert!(page.contains(has), "{has}: {page}");
    }
    assert!(!page.contains("Blank issue") && !page.contains("nonsense"));
    // One that isn't there leads back to the choice.
    let gone = carol.get(&format!("{NEW}?template=3-gone")).body;
    assert!(gone.contains("?template=1-bug"));

    // Bob could set the label himself, so his issue gets it.
    let from = format!("{NEW}?template=1-bug");
    let page = bob.get(&from).body;
    for has in ["value=\"[Bug] \"", "**What happened?**", ">bug<", "bob"] {
        assert!(page.contains(has), "{has}: {page}");
    }
    let form = [
        ("template", "1-bug"),
        ("title", "[Bug] It crashes"),
        ("body", "**What happened?**\nThis."),
    ];
    let made = submit(&mut bob, &from, ISSUES, &form);
    assert_eq!(made.status, 303, "{}", made.body);
    let number = made.header("location").unwrap().rsplit('/').next().unwrap();
    let issue = t.issue(number);
    assert_eq!(
        (&issue["labels"], &issue["assignees"]),
        (&json!(["bug"]), &json!(["bob"]))
    );

    // Carol can only read. She gets the text and nothing else.
    let page = carol.get(&from).body;
    assert!(page.contains("**What happened?**") && !page.contains(">bug<"));
    let made = submit(&mut carol, &from, ISSUES, &form);
    let number = made.header("location").unwrap().rsplit('/').next().unwrap();
    let issue = t.issue(number);
    assert_eq!(
        (&issue["labels"], &issue["assignees"]),
        (&json!([]), &json!([]))
    );

    // The API says the same in one answer.
    let seen = t.api(&t.w.carol);
    let ids: Vec<_> = seen["issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| &i["id"])
        .collect();
    assert_eq!(ids, ["1-bug", "2-idea"]);
    assert_eq!(
        (&seen["blank_issues"], &seen["merge_request"]),
        (&json!(false), &Value::Null)
    );
    assert!(
        seen["links"][0]["url"]
            .as_str()
            .unwrap()
            .ends_with("/alice/demo/blob/main/SECURITY.md")
    );
    assert_eq!(seen["problems"], json!([]));
    let open = |who: &str, template: &str| {
        let body = json!({"title": "By API", "template": template});
        t.w.api(who, "POST", "/issues", Some(body))
    };
    let made = open(&t.w.alice, "1-bug");
    assert_eq!(
        (made.status, &made.json()["labels"]),
        (201, &json!(["bug"]))
    );
    let made = open(&t.w.carol, "1-bug");
    assert_eq!((made.status, &made.json()["labels"]), (201, &json!([])));
    let wrong = open(&t.w.alice, "3-gone");
    assert_eq!(
        (wrong.status, &wrong.json()["errors"][0]["field"]),
        (422, &json!("template"))
    );
}

#[test]
fn conf_issue_03_only_the_default_branch_counts() {
    let t = Templates::start(&[
        ("issue_templates/idea.md", IDEA),
        ("merge_request_template.md", "## Why\n\nFrom main.\n"),
    ]);
    let mut bob = t.w.s.login("bob", PASSWORD);
    // Another branch has other texts, and it's even a target.
    t.push(
        "release",
        &[
            ("issue_templates/idea.md", BUG),
            ("merge_request_template.md", "From release.\n"),
        ],
    );
    t.push("topic", &[("merge_request_template.md", "From topic.\n")]);
    for target in ["main", "release"] {
        let to = format!("/alice/demo/compare?source=topic&target={target}");
        let page = bob.get(&to).body;
        assert!(page.contains("From main."), "{target}: {page}");
    }
    let seen = t.api(&t.w.bob);
    assert_eq!(seen["issues"][0]["name"], "Idea");
    assert_eq!(seen["merge_request"], "## Why\n\nFrom main.\n");
    // With one template beside the blank issue, there's a choice; a
    // change of the branch is seen at once.
    let page = bob.get(NEW).body;
    assert!(page.contains("Blank issue") && page.contains("?template=idea"));
    // This brings the other template to the default branch, too.
    t.push(
        "main",
        &[(
            "issue_templates/config.yml",
            "blank_issues_enabled: false\n",
        )],
    );
    let page = bob.get(NEW).body;
    assert!(page.contains("**What happened?**") && page.contains("name=\"title\""));
}

#[test]
fn conf_issue_03_a_broken_file_breaks_nothing() {
    let t = Templates::start(&[
        (
            "issue_templates/config.yml",
            "blank_issues_enabled: false\nlinks: []\n",
        ),
        ("issue_templates/bug.md", "---\nabout: No name\n---\n"),
        ("issue_templates/form.yml", "name: Form\nbody: []\n"),
    ]);
    std::os::unix::fs::symlink(
        "../../secret.md",
        t.dir.join(".slath/issue_templates/link.md"),
    )
    .unwrap();
    t.push(
        "main",
        &[("merge_request_template.md", &"x".repeat(300 * 1024))],
    );
    // There's nothing to choose from, so there's the blank form.
    let mut carol = t.w.s.login("carol", PASSWORD);
    let page = carol.get(NEW);
    assert_eq!(page.status, 200);
    assert!(page.body.contains("name=\"title\"") && !page.body.contains("issue_templates"));
    assert_eq!(t.api(&t.w.carol)["problems"], json!([]));
    // Whoever can push sees what's wrong, and where.
    let mut bob = t.w.s.login("bob", PASSWORD);
    let page = bob.get(NEW).body;
    for has in [
        "/blob/main/.slath/issue_templates/bug.md#L2",
        "<code>name</code> is missing. The file isn't used.",
        "Issue forms aren&#39;t supported.",
        "/blob/main/.slath/issue_templates/config.yml#L2",
    ] {
        assert!(page.contains(has), "{has}: {page}");
    }
    let seen = t.api(&t.w.bob);
    let problems = seen["problems"].as_array().unwrap();
    let of: Vec<_> = problems
        .iter()
        .map(|p| (p["file"].as_str().unwrap(), &p["line"], p["fatal"] == true))
        .collect();
    let at = |name: &str| format!(".slath/{name}");
    assert_eq!(
        of,
        [
            (at("issue_templates/bug.md").as_str(), &json!(2), true),
            (at("issue_templates/config.yml").as_str(), &json!(2), false),
            (at("issue_templates/form.yml").as_str(), &Value::Null, true),
            (at("merge_request_template.md").as_str(), &Value::Null, true),
        ]
    );
    t.push("topic", &[("x.txt", "x")]);
    let to = "/alice/demo/compare?source=topic&target=main";
    let page = bob.get(to);
    assert_eq!(page.status, 200);
    assert!(
        page.body.contains("The file is larger than"),
        "{}",
        page.body
    );
}
