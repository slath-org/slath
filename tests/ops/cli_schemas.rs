// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the commands print for scripts matches the schemas in docs/cli/, on
//! success and on failure. `backup`, `upgrade`, and `setup` are checked
//! where they're tested.

use serde_json::Value;
use slath_tests::files::serve;
use slath_tests::fixtures;
use slath_tests::http::create_repo;
use slath_tests::server::{GitClient, PASSWORD, TestRepo, TestServer};

pub fn validate(command: &str, out: &str) -> Value {
    let v: Value =
        serde_json::from_str(out).unwrap_or_else(|e| panic!("{command}: not JSON ({e}): {out}"));
    let path = format!(
        "{}/../docs/cli/{command}.schema.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let schema: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let validator = jsonschema::draft202012::new(&schema).unwrap();
    let errors: Vec<String> = validator.iter_errors(&v).map(|e| e.to_string()).collect();
    assert!(errors.is_empty(), "{command}: {errors:?}\n{v}");
    v
}

#[test]
fn conf_ops_08_operations_commands_print_schema_valid_json() {
    let s = TestServer::start_with(&[]);
    let (ok, v) = run(&s, "config-check", &["config", "check"], None);
    assert!(ok && v["checks"].as_array().unwrap().len() > 3, "{v}");
    let (ok, v) = run(&s, "migrate", &["migrate", "--dry-run"], None);
    assert!(ok && v["dry_run"] == true, "{v}");
    assert_eq!(v["migrations"], serde_json::json!([]));
    let (ok, v) = run(&s, "fsck", &["fsck"], None);
    assert!(ok && v["repositories"].is_array(), "{v}");
    let (ok, out, _) = s.slath(&["version", "--json"], None);
    assert!(ok && validate("version", &out)["schema"].as_i64() > Some(100));

    let file = tempfile::NamedTempFile::new().unwrap();
    let path = file.path().to_str().unwrap();
    let (ok, v) = run(&s, "config-migrate", &["config", "migrate", path], None);
    assert!(ok && v["changes"] == serde_json::json!([]), "{v}");
    std::fs::write(path, "[storage\n").unwrap();
    let (ok, v) = run(&s, "config-migrate", &["config", "migrate", path], None);
    assert!(!ok && v["error"].is_string(), "{v}");
}

/// Runs a command with `--output json` and checks its output; returns it
/// and whether it succeeded.
fn run(s: &TestServer, schema: &str, args: &[&str], stdin: Option<&str>) -> (bool, Value) {
    let mut all = args.to_vec();
    all.extend(["--output", "json"]);
    let (ok, out, _) = s.slath(&all, stdin);
    let v = validate(schema, &out);
    assert_eq!(
        v["ok"] == true,
        ok,
        "{schema}: exit status and ok disagree: {v}"
    );
    (ok, v)
}

#[test]
fn conf_ops_08_a_mirror_of_actions_prints_schema_valid_json() {
    let allowed = "[ci]\naction_sources = [\"alice\"]\n\
        [import]\nallow_http = true\nallow_networks = [\"127.0.0.0/8\"]\n";
    let s = TestServer::start_full(&[], allowed);
    s.create_user("alice", PASSWORD, false);
    let dir = tempfile::tempdir().unwrap();
    fixtures::generate("basic", &dir.path().join("src"), &[]);
    let git = GitClient::new();
    git.ok(dir.path(), &["clone", "-q", "--bare", "src", "tool.git"]);
    git.ok(&dir.path().join("tool.git"), &["update-server-info"]);
    let port = serve(dir.path().to_owned());
    let (there, missing) = (
        format!("http://127.0.0.1:{port}/tool.git"),
        format!("http://127.0.0.1:{port}/missing.git"),
    );
    let sync = |url: &str| {
        let args = ["admin", "actions-mirror", "sync", url];
        run(&s, "admin-actions-mirror", &args, None)
    };
    let (is_done, first) = sync(&there);
    assert!(is_done, "{first}");
    assert_eq!(first["repository"], "alice/tool");
    assert_eq!(
        (&first["new"], &first["is_source"]),
        (&true.into(), &true.into())
    );
    assert_eq!(sync(&there).1["new"], false);
    assert!(!sync(&missing).0);
}

#[test]
fn conf_ops_08_admin_commands_print_schema_valid_json() {
    let smtp = slath_tests::smtp::SmtpServer::start();
    let s = TestServer::start_full(&[], &smtp.config());
    let dir = tempfile::tempdir().unwrap();

    let create_user = [
        "admin",
        "create-user",
        "--username",
        "ada",
        "--email",
        "ada@example.org",
    ];
    assert!(run(&s, "admin-create-user", &create_user, None).0);
    assert!(!run(&s, "admin-create-user", &create_user, None).0);
    let mut with_pw = create_user.to_vec();
    with_pw[3] = "bea";
    with_pw[5] = "bea@example.org";
    with_pw.push("--password-stdin");
    let (_, v) = run(&s, "admin-create-user", &with_pw, Some(PASSWORD));
    assert_eq!(v["password"], Value::Null);

    let bot = ["admin", "create-bot", "--owner", "ada", "--name", "ada-ci"];
    assert!(run(&s, "admin-create-bot", &bot, None).0);
    assert!(!run(&s, "admin-create-bot", &bot, None).0);

    let seed = dir.path().join("seed.toml");
    std::fs::write(
        &seed,
        "[[repos]]\nnamespace = \"ada\"\nname = \"app\"\n\n[[tokens]]\nname = \"ci\"\nbot = \"ada-ci\"\nscopes = [\"repo:read\"]\nrepos = [\"ada/app\"]\nfile = \"ci-token\"\n",
    )
    .unwrap();
    let seed = seed.to_str().unwrap();
    assert!(run(&s, "admin-apply", &["admin", "apply", seed], None).0);
    let (_, v) = run(&s, "admin-apply", &["admin", "apply", seed], None);
    assert_eq!(v["changes"], serde_json::json!([]));
    assert!(
        !run(
            &s,
            "admin-apply",
            &["admin", "apply", "/nonexistent.toml"],
            None
        )
        .0
    );

    for (args, changed) in [
        (["admin", "bot", "stop", "ada-ci"], true),
        (["admin", "bot", "stop", "ada-ci"], false),
        (["admin", "bot", "start", "ada-ci"], true),
        (["admin", "bot", "start", "ada-ci"], false),
    ] {
        let (ok, v) = run(&s, "admin-bot", &args, None);
        assert!(ok, "{v}");
        assert_eq!(v["changed"], changed, "{args:?}: {v}");
    }
    assert!(!run(&s, "admin-bot", &["admin", "bot", "stop", "nobody"], None).0);
    for (args, changed) in [
        (&["admin", "bot", "freeze"][..], true),
        (&["admin", "bot", "freeze"][..], false),
        (&["admin", "bot", "unfreeze"][..], true),
    ] {
        let (ok, v) = run(&s, "admin-bot", args, None);
        assert!(ok, "{v}");
        assert_eq!(v["changed"], changed, "{args:?}: {v}");
    }
    assert!(
        !run(
            &s,
            "admin-bot",
            &["admin", "bot", "freeze", "--org", "nope"],
            None
        )
        .0
    );

    let delete = ["admin", "delete-user", "--username"];
    assert!(
        !run(
            &s,
            "admin-delete-user",
            &[&delete[..], &["nobody"]].concat(),
            None
        )
        .0
    );

    let reset = ["admin", "reset-mfa", "--username"];
    run(
        &s,
        "admin-reset-mfa",
        &[&reset[..], &["ada"]].concat(),
        None,
    );
    assert!(
        !run(
            &s,
            "admin-reset-mfa",
            &[&reset[..], &["nobody"]].concat(),
            None
        )
        .0
    );

    let add = ["admin", "add-email", "--username", "ada", "--email"];
    for (email, works) in [("ada.two@example.org", true), ("not an address", false)] {
        let (ok, v) = run(&s, "admin-add-email", &[&add[..], &[email]].concat(), None);
        assert_eq!(ok, works, "{v}");
    }

    let reset = ["admin", "reset-password", "--username"];
    let (_, v) = run(
        &s,
        "admin-reset-password",
        &[&reset[..], &["ada"]].concat(),
        None,
    );
    assert!(v["password"].is_string(), "{v}");
    assert!(
        !run(
            &s,
            "admin-reset-password",
            &[&reset[..], &["nobody"]].concat(),
            None
        )
        .0
    );

    let mail = ["admin", "send-test-email", "--to", "ada@example.org"];
    assert!(run(&s, "admin-send-test-email", &mail, None).0);

    assert!(run(&s, "admin-rotate-key", &["admin", "rotate-key"], None).0);

    let replace = ["admin", "replace-identity-keys"];
    assert!(run(&s, "admin-replace-identity-keys", &replace, None).0);

    let bg = ["admin", "background-migrations"];
    assert!(
        run(
            &s,
            "admin-background-migrations",
            &[&bg[..], &["list"]].concat(),
            None
        )
        .0
    );
    assert!(
        !run(
            &s,
            "admin-background-migrations",
            &[&bg[..], &["pause", "no-such-migration"]].concat(),
            None
        )
        .0
    );

    let (ok, v) = run(
        &s,
        "admin-delete-user",
        &[&delete[..], &["bea"]].concat(),
        None,
    );
    assert!(ok, "{v}");
    assert_eq!(v["bots_stopped"], serde_json::json!([]));
}

/// `slath ci lint` needs no server; it runs in the checkout.
#[test]
fn conf_ci_05_lint_prints_schema_valid_json_and_fails_on_errors() {
    let dir = tempfile::tempdir().unwrap();
    let lint = |paths: &[&str]| {
        let out = std::process::Command::new(slath_tests::server::slath_bin())
            .args(["ci", "lint", "--output", "json"])
            .args(paths)
            .current_dir(dir.path())
            .output()
            .unwrap();
        let v = validate("ci-lint", &String::from_utf8(out.stdout).unwrap());
        assert_eq!(v["ok"] == true, out.status.success(), "{v}");
        v
    };
    let nothing = lint(&[]);
    assert!(
        nothing["error"]
            .as_str()
            .unwrap()
            .contains(".slath/workflows")
    );

    let workflows = dir.path().join(".slath/workflows");
    std::fs::create_dir_all(&workflows).unwrap();
    let good = "on: push\njobs: {a: {runs-on: x, steps: [{run: make}]}}\n";
    std::fs::write(workflows.join("good.yml"), good).unwrap();
    let v = lint(&[]);
    assert_eq!(v["ok"], true);
    assert_eq!(v["files"][0]["path"], ".slath/workflows/good.yml");

    let bad = good.replace("make", "'echo ${{ github.actor }}'");
    std::fs::write(workflows.join("bad.yaml"), bad).unwrap();
    let v = lint(&[]);
    assert_eq!(v["ok"], false);
    let problem = &v["files"][0]["problems"][0];
    assert_eq!(
        (&problem["line"], &problem["severity"]),
        (&2.into(), &"error".into())
    );
    assert_eq!(lint(&[".slath/workflows/good.yml"])["ok"], true);

    let v = lint(&["--fix"]);
    assert_eq!(
        (&v["ok"], &v["files"][0]["fixed"]),
        (&true.into(), &1.into())
    );
    assert_eq!(v["files"][1]["fixed"], 0);
}

/// `slath ci plan` needs no server, and no checkout if it's told the rest.
#[test]
fn conf_ci_20_plan_prints_schema_valid_json_and_fails_on_errors() {
    let dir = tempfile::tempdir().unwrap();
    let plan = |args: &[&str]| {
        let out = std::process::Command::new(slath_tests::server::slath_bin())
            .args(["ci", "plan", "--output", "json"])
            .args(args)
            .current_dir(dir.path())
            .output()
            .unwrap();
        let v = validate("ci-plan", &String::from_utf8(out.stdout).unwrap());
        assert_eq!(v["ok"] == true, out.status.success(), "{v}");
        v
    };
    let nothing = plan(&["--branch", "x"]);
    let problem = nothing["error"].as_str().unwrap();
    assert!(
        problem.contains("has no workflows in .slath/workflows"),
        "{problem}"
    );

    let workflows = dir.path().join(".slath/workflows");
    std::fs::create_dir_all(&workflows).unwrap();
    let text = "on: [push, pull_request, workflow_dispatch]
jobs:
  a: {runs-on: x, container: debian, steps: [{run: x, env: {A: '${{ secrets.KEY }}'}}]}
  b: {needs: a, if: failure(), runs-on: x, steps: [{run: x}]}
  c: {needs: b, runs-on: x, steps: [{run: x}]}
  d: {if: vars.D == 'yes', runs-on: x, steps: [{run: x, env: {A: '${{ secrets[github.job] }}'}}]}
";
    std::fs::write(workflows.join("ci.yml"), text).unwrap();
    let states = |v: &Value| {
        let jobs = v["workflows"][0]["jobs"].as_array().unwrap().iter();
        let states = jobs.map(|job| job["state"].as_str().unwrap());
        states.collect::<Vec<_>>().join(" ")
    };
    let unclear = plan(&[]);
    let problem = unclear["error"].as_str().unwrap();
    assert!(problem.contains("--branch"), "{problem}");
    let push = plan(&["--branch", "x", "--changed", "src/a.rs"]);
    assert_eq!(states(&push), "runs skipped skipped may_run");
    assert_eq!(push["changed_files"], serde_json::json!(["src/a.rs"]));
    let jobs = &push["workflows"][0]["jobs"];
    assert_eq!(jobs[0]["runs"][0]["status"], "ci/ci.yml/a");
    assert_eq!(jobs[0]["secrets"], serde_json::json!(["KEY"]));
    assert_eq!(jobs[1]["runs_after_failure"], true);
    assert_eq!(jobs[3]["unknown"], "vars.D");
    assert!(jobs[3]["secrets"].is_null());
    for (args, event) in [
        (&["--tag", "v1", "--var", "D=yes"][..], "tag"),
        (&["--event", "manual", "--var", "D=yes"], "manual"),
        (
            &[
                "--event",
                "merge-request",
                "--target",
                "main",
                "--var",
                "D=yes",
            ],
            "merge_request",
        ),
    ] {
        let v = plan(args);
        assert_eq!(
            (&v["event"], states(&v).as_str()),
            (&event.into(), "runs skipped skipped runs")
        );
    }

    // In a checkout, also what changes in the workflows.
    assert!(push["changes"].is_null());
    let git = GitClient::new();
    git.ok(dir.path(), &["init", "-q", "-b", "main"]);
    git.ok(dir.path(), &["add", "."]);
    git.ok(dir.path(), &["commit", "-qm", "one"]);
    let new = text.replace("runs-on: x, container", "runs-on: y, container");
    let new = new.replace("  c: ", "  e: ");
    std::fs::write(workflows.join("ci.yml"), new).unwrap();
    let v = plan(&["--base", "HEAD"]);
    assert_eq!(
        (&v["branch"], &v["changes"]["since"]),
        (&"main".into(), &"HEAD".into())
    );
    let changed = &v["changes"]["workflows"][0];
    let jobs = changed["jobs"].as_array().unwrap().iter();
    let jobs: Vec<_> = jobs
        .map(|job| format!("{} {}", job["id"], job["change"]))
        .collect();
    let expected = [
        ("a", "changed"),
        ("b", "same"),
        ("e", "new"),
        ("d", "same"),
        ("c", "gone"),
    ];
    assert_eq!(
        jobs,
        expected.map(|(id, change)| format!("\"{id}\" \"{change}\""))
    );
    assert_eq!(
        changed["jobs"][0]["before"]["labels"],
        serde_json::json!(["x"])
    );
    assert_eq!(
        changed["jobs"][0]["after"]["labels"],
        serde_json::json!(["y"])
    );

    std::fs::write(workflows.join("ci.yml"), "on: push\njobs: 1\n").unwrap();
    let v = plan(&["--branch", "x"]);
    assert!(v["workflows"][0]["error"].is_string(), "{v}");
}

/// `slath ci pin` asks the server it's told to, here one with a tag, an
/// annotated tag, a branch, and a private repository.
#[test]
fn conf_ci_07_pin_writes_the_commits_of_tags() {
    let s = TestServer::start();
    let tool = TestRepo {
        namespace: "alice",
        name: "tool",
    };
    create_repo(&mut s.login("alice", PASSWORD), "alice", "tool", "public");
    let git = GitClient::new();
    let dir = tempfile::tempdir().unwrap();
    let action = dir.path().join("action");
    std::fs::create_dir(&action).unwrap();
    git.ok(&action, &["init", "-q", "-b", "main"]);
    git.ok(&action, &["commit", "-q", "--allow-empty", "-m", "one"]);
    git.ok(&action, &["tag", "v1"]);
    git.ok(
        &action,
        &["-c", "tag.gpgSign=false", "tag", "-a", "-m", "x", "v2"],
    );
    git.ok(&action, &["push", "-q", &s.url(&tool), "main", "v1", "v2"]);
    let commit = git.ok(&action, &["rev-parse", "HEAD"]).trim().to_owned();

    let file = dir.path().join("ci.yml");
    let uses = |versions: &[&str]| {
        let step = |v: &&str| format!("      - uses: {}/{}@{v}\n", tool.namespace, tool.name);
        let steps: String = versions.iter().map(step).collect();
        format!("on: push\njobs:\n  a:\n    runs-on: x\n    steps:\n{steps}")
    };
    let pin = |from: &str| {
        let out = std::process::Command::new(slath_tests::server::slath_bin())
            .args(["ci", "pin", "--output", "json", "--from", from])
            .arg(&file)
            .output()
            .unwrap();
        let v = validate("ci-pin", &String::from_utf8(out.stdout).unwrap());
        assert_eq!(v["ok"] == true, out.status.success(), "{v}");
        v
    };

    std::fs::write(&file, uses(&["v1", "v2", "main"])).unwrap();
    let v = pin(&s.base());
    assert_eq!(
        (&v["ok"], &v["files"][0]["pinned"]),
        (&true.into(), &3.into()),
        "{v}"
    );
    let expected = uses(
        &["v1", "v2", "main"]
            .map(|v| format!("{commit} # {v}"))
            .each_ref()
            .map(String::as_str),
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), expected);
    // Nothing left to do.
    assert_eq!(pin(&s.base())["actions"], serde_json::json!([]));

    // What isn't there stays, with the reason; the rest is pinned.
    std::fs::write(&file, uses(&["v1", "v9"])).unwrap();
    let v = pin(&s.base());
    assert_eq!(
        (&v["ok"], &v["files"][0]["pinned"]),
        (&false.into(), &1.into())
    );
    let error = v["actions"][1]["error"].as_str().unwrap();
    assert!(error.contains("no such tag or branch"), "{error}");
    assert!(std::fs::read_to_string(&file).unwrap().contains("@v9\n"));
    assert!(
        pin("http://a.example")["error"]
            .as_str()
            .unwrap()
            .contains("https")
    );

    // A private repository looks like one that doesn't exist.
    let private = uses(&["v1"]).replace("alice/tool", "alice/demo");
    std::fs::write(&file, &private).unwrap();
    let v = pin(&s.base());
    let error = v["actions"][0]["error"].as_str().unwrap();
    assert!(
        error.contains("doesn't exist or needs signing in"),
        "{error}"
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), private);
}

/// `slath ci run` prints a line for each thing that happens.
#[test]
fn conf_ci_21_run_prints_schema_valid_json_and_fails_with_a_job() {
    let (dir, cache) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let run = |args: &[&str]| {
        let out = std::process::Command::new(slath_tests::server::slath_bin())
            .args(["ci", "run", "--host", "--output", "json"])
            .args(args)
            .current_dir(dir.path())
            .env("XDG_CACHE_HOME", cache.path())
            .output()
            .unwrap();
        let said = String::from_utf8(out.stdout).unwrap();
        let lines: Vec<Value> = said.lines().map(|line| validate("ci-run", line)).collect();
        let last = lines.last().unwrap();
        assert_eq!(last["ok"] == true, out.status.success(), "{said}");
        lines
    };
    let nothing = run(&[]);
    let problem = nothing[0]["error"].as_str().unwrap();
    assert!(problem.contains("isn't in a Git repository"), "{problem}");

    GitClient::new().ok(dir.path(), &["init", "-q", "-b", "main"]);
    let workflows = dir.path().join(".slath/workflows");
    std::fs::create_dir_all(&workflows).unwrap();
    let text = "on: [push, workflow_dispatch]
jobs:
  a:
    runs-on: x
    outputs: {o: '${{ steps.s.outputs.o }}'}
    steps: [{id: s, run: 'echo o=1 >> $GITHUB_OUTPUT'}, {if: false, run: x}]
  b: {needs: a, runs-on: x, steps: [{run: 'exit 3', env: {K: '${{ secrets.K }}'}}]}
  c: {needs: b, runs-on: x, steps: [{run: x}]}
";
    std::fs::write(workflows.join("ci.yml"), text).unwrap();
    let all = run(&[]);
    let of = |name: &str| {
        let all = all.iter().filter(|line| line["type"] == name);
        all.collect::<Vec<_>>()
    };
    assert_eq!(of("note").len(), 1);
    let states = of("job")
        .into_iter()
        .map(|job| job["state"].as_str().unwrap());
    let states: Vec<&str> = states.collect();
    assert_eq!(
        states,
        ["running", "success", "running", "failure", "skipped"]
    );
    assert!(of("step").iter().any(|step| step["exit_code"] == 3));
    assert!(run(&["--job", "a"]).last().unwrap()["ok"] == true);
    let problem = run(&["--job", "z"])[0]["error"].clone();
    assert!(
        problem.as_str().unwrap().contains("no job `z`"),
        "{problem}"
    );
}
