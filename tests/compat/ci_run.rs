// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `slath ci run` does on a person's machine what a run of the server does.

use std::collections::BTreeMap;
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use regex::Regex;
use serde_json::{Value, json};
use slath_tests::server::{GitClient, slath_bin};

use crate::ci_runs::{clone, commit};
use crate::ci_slath_runner::{Machine, logs, states};
use crate::fork_merge_requests::http_url;
use crate::work_orders::World;

const CONFIG: &str = "[ci]\nenabled = true\n";

const CHECKS: &str = "\
name: Checks
on: push
env: {KEY: \"${{ secrets.KEY }}\", NOT_GIVEN: \"${{ secrets.NOT_GIVEN }}\"}
jobs:
  build:
    runs-on: linux
    outputs: {parts: \"${{ steps.list.outputs.parts }}\"}
    steps:
      - uses: actions/checkout@v6
      - id: list
        run: |
          cat a.txt; ls
          echo \"key $KEY not <$NOT_GIVEN>\"
          echo 'parts=[\"x\",\"y\"]' >> \"$GITHUB_OUTPUT\"
          mkdir out; echo built > out/file
      - uses: actions/upload-artifact@v7
        with: {name: out, path: out}
  test:
    needs: build
    runs-on: linux
    strategy:
      fail-fast: false
      matrix: {part: \"${{ fromJSON(needs.build.outputs.parts) }}\"}
    steps:
      - uses: actions/download-artifact@v7
        with: {name: out, path: in}
      - name: Test ${{ matrix.part }}
        continue-on-error: true
        run: cat in/file; exit 4
      - id: second
        env: {PART: \"${{ matrix.part }}\"}
        run: test \"$PART\" = x
      - if: failure()
        run: echo \"it was $OUTCOME\"
        env: {OUTCOME: \"${{ steps.second.outcome }}\"}
  where:
    runs-on: linux
    steps:
      - run: echo \"$GITHUB_REPOSITORY $GITHUB_REF $GITHUB_EVENT_NAME $GITHUB_WORKFLOW $GITHUB_JOB\"
      - if: github.ref_name != 'main'
        run: echo no
  report:
    needs: [test, where]
    if: always()
    runs-on: linux
    steps: [{run: \"echo result $R\", env: {R: \"${{ needs.test.result }}\"}}]
  publish: {needs: test, runs-on: linux, steps: [{run: echo never}]}
";

/// The lines of logs in a fixed order, without what differs each time.
fn comparable(lines: impl Iterator<Item = String>) -> Vec<String> {
    let varies = Regex::new(r"[0-9a-f]{12}|\d+\.\d s").unwrap();
    let lines = lines.map(|line| varies.replace_all(&line, "…").into_owned());
    let mut lines: Vec<String> = lines.collect();
    lines.sort_unstable();
    lines
}

/// The value that `slath ci run` prints with this type, in order.
fn of_type<'a>(all: &'a [Value], name: &'a str) -> impl Iterator<Item = &'a Value> {
    all.iter().filter(move |value| value["type"] == name)
}

/// How each job ended, and how each of its steps did.
fn results(all: &[Value]) -> BTreeMap<String, (String, Vec<String>)> {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let jobs = of_type(all, "job").filter(|job| job["state"] == "running");
    let result = |job: &Value| {
        let is_it = |value: &&Value| value["job"] == job["job"];
        let end = of_type(all, "job").filter(is_it).last().unwrap();
        let mut steps = vec![String::new(); job["steps"].as_array().unwrap().len()];
        for step in of_type(all, "step").filter(is_it) {
            let at = usize::try_from(step["step"].as_u64().unwrap()).unwrap();
            steps[at] = text(&step["state"]);
        }
        (text(&job["name"]), (text(&end["state"]), steps))
    };
    jobs.map(result).collect()
}

#[test]
fn conf_ci_21_a_local_run_does_the_same_as_the_server() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let dir = tmp.path().join("work");
    clone(&w, &git, &dir);
    commit(&git, &dir, &[("a.txt", "old\n"), (".gitignore", "*.log\n")]);
    // Nothing of this is committed.
    let file = dir.join(".slath/workflows/ci.yml");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, CHECKS).unwrap();
    std::fs::write(dir.join("a.txt"), "changed\n").unwrap();
    std::fs::write(dir.join("new.txt"), "new\n").unwrap();
    std::fs::write(dir.join("ignored.log"), "x").unwrap();
    let secrets = tmp.path().join("secrets");
    std::fs::write(&secrets, "KEY=a long secret\n").unwrap();
    let private = std::fs::Permissions::from_mode(0o600);
    std::fs::set_permissions(&secrets, private).unwrap();
    // Whoever asked the server would be noticed here.
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let url = format!("http://{}/alice/demo.git", server.local_addr().unwrap());
    git.ok(&dir, &["remote", "set-url", "origin", &url]);

    let run = |args: &[&str]| {
        let out = Command::new(slath_bin())
            .args(["ci", "run", "--host", "--output", "json", "--jobs", "2"])
            .args(args)
            .current_dir(&dir)
            .env("XDG_CACHE_HOME", tmp.path().join("cache"))
            .env("NOT_GIVEN", "from the environment")
            .output()
            .unwrap();
        let said = String::from_utf8(out.stdout).unwrap();
        let lines = said.lines().map(|line| serde_json::from_str(line).unwrap());
        (out.status.success(), lines.collect::<Vec<Value>>())
    };
    let status = |dir: &Path| git.ok(dir, &["status", "--porcelain", "-uall"]);
    let before = status(&dir);
    let secret = secrets.to_str().unwrap();
    let (is_fine, local) = run(&["--secrets", secret]);
    assert!(!is_fine, "one of its jobs fails");
    assert_eq!(status(&dir), before);
    let asked = server.accept().map(|_| ()).unwrap_err();
    assert_eq!(asked.kind(), std::io::ErrorKind::WouldBlock);
    let notes: Vec<&str> = of_type(&local, "note")
        .filter_map(|note| note["text"].as_str())
        .collect();
    assert!(
        notes.iter().any(|note| note.contains("NOT_GIVEN")),
        "{notes:?}"
    );
    assert!(!json!(local).to_string().contains("a long secret"));
    let left = std::fs::read_dir(tmp.path().join("cache/slath/ci/runs"));
    assert_eq!(left.unwrap().count(), 0);

    // The same on the server.
    let path = "/api/v1/repos/alice/demo/ci/secrets/KEY";
    let body = json!({"value": "a long secret"});
    let r = w.s.client().api("PUT", path, Some(&w.alice), Some(&body));
    assert_eq!(r.status, 204, "{}", r.body);
    let mut machine = Machine::new(&w, 2, &[]);
    machine.start();
    git.ok(
        &dir,
        &[
            "remote",
            "set-url",
            "origin",
            &http_url(&w.s, &w.alice, "alice/demo"),
        ],
    );
    commit(&git, &dir, &[]);
    git.ok(&dir, &["push", "-q", "origin", "HEAD:main"]);
    let state = "SELECT coalesce(string_agg(state, ','), '') FROM workflow_runs";
    machine.until("the run has ended", || w.s.db.query_one(state) == "failure");

    let results = results(&local);
    let found = results
        .iter()
        .map(|(name, (state, _))| format!("{name} {state}"));
    let mut on_server: Vec<String> = states(&w.s).split(", ").map(str::to_owned).collect();
    on_server.sort_unstable();
    assert_eq!(found.collect::<Vec<_>>(), on_server);
    let steps = "SELECT json_object_agg(name, jsonb_path_query_array(steps, '$.**.outcome'))::text
                 FROM ci_jobs";
    let steps: BTreeMap<String, Vec<String>> =
        serde_json::from_str(&w.s.db.query_one(steps)).unwrap();
    let found = results.into_iter().map(|(name, (_, steps))| (name, steps));
    assert_eq!(found.collect::<BTreeMap<_, _>>(), steps);
    let outputs = of_type(&local, "job").filter_map(|job| job["outputs"].get("parts"));
    assert_eq!(outputs.collect::<Vec<_>>(), [r#"["x","y"]"#]);

    let of_log = |row: &Value| row["text"].as_str().unwrap().to_owned();
    let found = comparable(of_type(&local, "log").map(of_log));
    let expected = comparable(logs(&w.s).lines().map(str::to_owned));
    assert_eq!(found, expected);
    for line in ["changed", "new.txt", "key *** not <>", "it was failure"] {
        assert!(
            found.iter().any(|known| known == line),
            "{line}: {found:#?}"
        );
    }

    // One job with what it needs. It finds what's committed by now.
    let (is_fine, one) = run(&["ci.yml", "--job", "where"]);
    assert!(is_fine, "{one:?}");
    let names = of_type(&one, "job").filter_map(|job| job["name"].as_str());
    assert_eq!(names.collect::<Vec<_>>(), ["where"]);
}
