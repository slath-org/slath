// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What a change touches, for CI: the projects and path classes that Slath
//! finds, in `slath.affected`, and the targets that a build tool reports.

use std::path::PathBuf;

use serde_json::{Value, json};
use slath_tests::http::{create_token, submit};
use slath_tests::server::{GitClient, PASSWORD, TestServer};

use crate::ci_mr_runs::{MR, open};
use crate::ci_runs::{CONFIG, clone, commit, settled};
use crate::work_orders::World;

const PROJECTS: &str = "[web]\nroot = \"apps/web\"\n[api]\nroot = \"services/api\"\n";
const CLASSES: &str = "[manuals]\npaths = [\"docs/**\"]\n";
pub(crate) const WORKFLOW: &str = "\
name: Parts
on: {push: , pull_request: , merge_group: , workflow_dispatch: }
jobs:
  web: {if: \"contains(slath.affected.projects, 'web')\", runs-on: linux, steps: [{run: x}]}
  each:
    if: join(slath.affected.projects) != ''
    strategy: {matrix: {project: \"${{ slath.affected.projects }}\"}}
    env: {PROJECT: \"${{ matrix.project }}\"}
    runs-on: linux
    steps: [{run: make $PROJECT}]
";

struct Parts {
    w: World,
    git: GitClient,
    _tmp: tempfile::TempDir,
    dir: PathBuf,
}

/// The files that make projects, a class, and the workflow.
pub(crate) const FILES: [(&str, &str); 5] = [
    (".slath/projects.toml", PROJECTS),
    (".slath/paths.toml", CLASSES),
    (".slath/workflows/parts.yml", WORKFLOW),
    ("apps/web/a", "a\nlonger text that stays\n"),
    ("services/api/b", "b\n"),
];

/// What the newest run was told.
pub(crate) fn told(s: &TestServer) -> Value {
    settled(s);
    let told = s.db.query_one(
        "SELECT (contexts -> 'slath' -> 'affected')::text FROM workflow_runs
         ORDER BY number DESC LIMIT 1",
    );
    serde_json::from_str(&told).unwrap()
}

impl Parts {
    /// `main` has two projects and a class, and CI has run for it.
    fn start() -> Self {
        let w = World::start_with(CONFIG);
        let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
        let dir = tmp.path().join("work");
        clone(&w, &git, &dir);
        git.ok(&dir, &["switch", "-qC", "main"]);
        commit(&git, &dir, &FILES);
        git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
        settled(&w.s);
        Self {
            w,
            git,
            _tmp: tmp,
            dir,
        }
    }

    /// Pushes a commit to a new branch off `main`.
    fn branch(&self, name: &str, files: &[(&str, &str)]) -> String {
        self.git.ok(&self.dir, &["switch", "-qC", name, "main"]);
        commit(&self.git, &self.dir, files);
        self.push(name)
    }

    fn push(&self, name: &str) -> String {
        self.git.ok(&self.dir, &["push", "-qf", "origin", name]);
        let head = self.git.ok(&self.dir, &["rev-parse", "HEAD"]);
        head.trim().to_owned()
    }

    /// The jobs of the newest run and their states.
    fn jobs(&self) -> String {
        settled(&self.w.s);
        self.w.s.db.query_one(
            "SELECT string_agg(coalesce(c.name || ' ' || c.state, j.key || ' ' || j.outcome), ', '
                               ORDER BY j.key, c.position)
             FROM workflow_jobs j LEFT JOIN ci_jobs c ON c.run_id = j.run_id AND c.key = j.key
             WHERE j.run_id = (SELECT id FROM workflow_runs ORDER BY number DESC LIMIT 1)",
        )
    }
}

fn names(told: &Value, of: &str) -> Vec<String> {
    let names = told[of].as_array().unwrap().iter();
    names.map(|n| n.as_str().unwrap().to_owned()).collect()
}

#[test]
fn conf_ci_15_a_push_says_which_projects_it_touches() {
    let p = Parts::start();
    // There's nothing to compare the first push with, so all are touched.
    let first = told(&p.w.s);
    assert_eq!(first["known"], false, "{first}");
    assert_eq!(names(&first, "projects"), ["api", "web"]);
    assert!(names(&first, "classes").contains(&"manuals".to_owned()));
    let all = "each (api) queued, each (web) queued, web queued";
    assert_eq!(p.jobs(), all);

    // A new branch counts from where it left.
    p.branch("topic", &[("services/api/b", "c\n"), ("docs/x", "x")]);
    let topic = told(&p.w.s);
    assert_eq!(names(&topic, "projects"), ["api"]);
    assert!(names(&topic, "classes").contains(&"manuals".to_owned()));
    assert_eq!(
        (&topic["paths_count"], &topic["known"]),
        (&json!(2), &json!(true))
    );
    assert_eq!(p.jobs(), "each (api) queued, web skipped");
    // Then each push counts by itself.
    commit(&p.git, &p.dir, &[("README", "outside every project")]);
    p.push("topic");
    let next = told(&p.w.s);
    assert_eq!(names(&next, "projects"), [""; 0]);
    assert_eq!(next["known"], true);
    assert_eq!(p.jobs(), "each skipped, web skipped");

    // Whoever starts it by hand or tags it wants all of it.
    let by_hand = json!({"workflow": "parts.yml", "ref": "topic"});
    let r = p.w.api(&p.w.bob, "POST", "/runs", Some(by_hand));
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(told(&p.w.s), first);
    p.git
        .ok(&p.dir, &["push", "-q", "origin", "HEAD:refs/tags/v1"]);
    assert_eq!(told(&p.w.s), first);
    assert_eq!(p.jobs(), all);
}

#[test]
fn conf_ci_15_a_merge_request_gets_what_its_facts_say() {
    let p = Parts::start();
    // It moves a file from one project to the other, and takes itself out of
    // both, which counts only once it has landed.
    p.git.ok(&p.dir, &["switch", "-qC", "topic", "main"]);
    p.git.ok(&p.dir, &["mv", "apps/web/a", "services/api/a"]);
    let files = [(".slath/projects.toml", "[other]\nroot = \"docs\"\n")];
    commit(&p.git, &p.dir, &files);
    p.push("topic");
    let body = json!({"title": "Move it", "source_branch": "topic"});
    open(&p.w, &p.w.bob, body);
    let told = told(&p.w.s);
    let event =
        p.w.s
            .db
            .query_one("SELECT event FROM workflow_runs ORDER BY number DESC LIMIT 1");
    assert_eq!(event, "pull_request");
    let r = p.w.api(&p.w.bob, "GET", &format!("{MR}/facts"), None);
    let facts = r.json();
    let of = |list: &str, name: &str| -> Vec<String> {
        let all = facts[list].as_array().unwrap().iter();
        all.map(|one| one[name].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(names(&told, "projects"), ["api", "web"]);
    assert_eq!(
        names(&told, "projects"),
        of("projects", "project"),
        "{facts}"
    );
    assert_eq!(names(&told, "classes"), of("classes", "class"), "{facts}");
    // The moved file counts with both of its paths.
    assert_eq!(told["paths_count"], 3.0);
    // Once more is the same, whatever has landed meanwhile.
    let before = told.clone();
    let r = p.w.api(&p.w.alice, "GET", "/runs", None).json();
    let run = r["items"][0]["number"].as_i64().unwrap();
    crate::ci_runs::end_jobs(&p.w.s, u32::try_from(run).unwrap(), "failure", "{}");
    settled(&p.w.s);
    let again = p.w.api(
        &p.w.bob,
        "POST",
        &format!("/runs/{run}/rerun"),
        Some(json!({"jobs": "all"})),
    );
    assert!(again.status < 300, "{}", again.body);
    assert_eq!(self::told(&p.w.s), before);
}

#[test]
fn conf_ci_15_targets_are_shown_as_reported() {
    let p = Parts::start();
    let head = p.branch("topic", &[("apps/web/a", "x\n")]);
    open(
        &p.w,
        &p.w.bob,
        json!({"title": "A", "source_branch": "topic"}),
    );
    let mut alice = p.w.s.login("alice", PASSWORD);
    let token = create_token(&mut alice, "build", &["statuses:write"]);
    let path = format!("/statuses/{head}");
    let report = |more: Value| {
        let mut body = json!({"context": "build/affected", "state": "success"});
        let more = more.as_object().unwrap().clone();
        body.as_object_mut().unwrap().extend(more);
        p.w.api(&token, "POST", &path, Some(body))
    };
    let targets = json!([
        "//web:app",
        "//web:test",
        "//web:lint",
        "//web:app",
        "//e2e:all"
    ]);
    let r = report(json!({"affected_targets": targets}));
    assert_eq!(r.status, 201, "{}", r.body);
    let once = json!(["//web:app", "//web:test", "//web:lint", "//e2e:all"]);
    assert_eq!(r.json()["affected_targets"], once);
    let newest = || {
        let path = format!("/commits/{head}/statuses");
        let all = p.w.api(&p.w.carol, "GET", &path, None).json();
        let all = all.as_array().unwrap().iter();
        all.clone()
            .find(|s| s["context"] == "build/affected")
            .unwrap()
            .clone()
    };
    assert_eq!(newest()["affected_targets"], once);
    assert_eq!(newest()["evidence"], "reported");
    // They stand with their check, and never among what Slath has found.
    let facts = p.w.api(&p.w.bob, "GET", &format!("{MR}/facts"), None);
    assert!(!facts.body.contains("//web"), "{}", facts.body);
    let page = alice.get(&format!("/alice/demo{MR}")).body;
    assert!(page.contains("Affects 4 targets"), "{page}");
    assert!(page.contains("//e2e:all"), "{page}");

    // The newest report counts, also if it says nothing about them.
    assert_eq!(report(json!({"affected_targets": []})).status, 201);
    assert_eq!(newest()["affected_targets"], json!([]));
    assert_eq!(report(json!({})).status, 201);
    assert_eq!(newest()["affected_targets"], Value::Null);
    for (wrong, field) in [
        (json!([""]), "affected_targets[0]"),
        (json!(["ok", "a\nb"]), "affected_targets[1]"),
        (json!(vec!["x"; 501]), "affected_targets"),
    ] {
        let r = report(json!({"affected_targets": wrong}));
        assert_eq!(r.status, 422, "{}", r.body);
        assert_eq!(r.json()["errors"][0]["field"], field, "{}", r.body);
    }
}

/// The first block of `kind` in a part of a guide, without its indentation.
fn example(part: &str, kind: &str) -> String {
    let (_, block) = part.split_once(&format!("```{kind}\n")).unwrap();
    let (block, _) = block.split_once("```").unwrap();
    let indent = block.len() - block.trim_start_matches(' ').len();
    let lines = block.lines().map(|l| l.get(indent..).unwrap_or(""));
    lines.collect::<Vec<_>>().join("\n")
}

#[test]
fn conf_ci_05_new_reference_images_need_a_person_as_the_guide_says() {
    let guide = concat!(env!("CARGO_MANIFEST_DIR"), "/../docs/ci/runs.md");
    let guide = std::fs::read_to_string(guide).unwrap();
    let (_, part) = guide.split_once("\n## Compare screenshots\n").unwrap();
    let field = |name: &str| {
        let (_, row) = part.split_once(&format!("| **{name}** | `")).unwrap();
        row.split_once('`').unwrap().0.to_owned()
    };
    let p = Parts::start();
    p.git.ok(&p.dir, &["switch", "-q", "main"]);
    let files = [
        (".slath/paths.toml", &*example(part, "toml")),
        (".slath/workflows/visual.yml", &*example(part, "yaml")),
        ("apps/web/tests/screenshots/start.png", "old"),
    ];
    commit(&p.git, &p.dir, &files);
    p.push("main");
    let member = json!({"role": "write"});
    let r =
        p.w.api(&p.w.alice, "PUT", "/collaborators/carol", Some(member));
    assert!(r.status < 300, "{}", r.body);
    let approvers = field("Path classes that need certain approvers");
    let approvers = approvers.replace("alice, acme/design", "carol");
    let page = "/alice/demo/settings/protections";
    let rule = [
        ("pattern", "main"),
        ("push_role", "maintain"),
        ("required_approvals", "0"),
        ("required_checks", &*field("Required status checks")),
        ("class_rules", &*approvers),
    ];
    let mut alice = p.w.s.login("alice", PASSWORD);
    let r = submit(&mut alice, page, page, &rule);
    assert_eq!(r.status, 303, "{}", r.body);

    // What the merge box says about the check and the class.
    let says = |branch: &str| {
        let body = json!({"title": "x", "source_branch": branch, "target_branch": "main"});
        let r = p.w.api(&p.w.bob, "POST", "/merge-requests", Some(body));
        assert_eq!(r.status, 201, "{}", r.body);
        settled(&p.w.s);
        let path = format!("/merge-requests/{}/mergeability", r.json()["number"]);
        let all = p.w.api(&p.w.bob, "GET", &path, None).json();
        let all = all["requirements"].as_array().unwrap().iter();
        let ours =
            all.filter(|r| ["statuses", "path_classes"].contains(&r["key"].as_str().unwrap()));
        ours.map(|r| {
            format!(
                "{}: {}",
                r["state"].as_str().unwrap(),
                r["reason"].as_str().unwrap()
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
    };
    p.branch("page", &[("apps/web/a", "b")]);
    let page = says("page");
    assert!(
        page.contains("ci/Visual/compare: pending, reported by Slath"),
        "{page}"
    );
    assert!(!page.contains("visual-baselines"), "{page}");
    for (branch, file) in [
        ("image", "apps/web/tests/screenshots/start.png"),
        ("settings", "apps/web/tests/visual.config.ts"),
    ] {
        p.branch(branch, &[(file, "new")]);
        let image = says(branch);
        assert!(image.contains("ci/Visual/compare: pending"), "{image}");
        assert!(
            image.contains("unmet: ") && image.contains("visual-baselines"),
            "{image}"
        );
        assert!(image.contains("carol"), "{image}");
    }
    p.branch("other", &[("services/api/b", "c")]);
    let other = says("other");
    assert!(other.contains("ci/Visual/compare: not required"), "{other}");
    assert!(!other.contains("visual-baselines"), "{other}");
}
