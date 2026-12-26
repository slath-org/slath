// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Jobs with actions of repositories.
#![allow(clippy::unwrap_used)]

mod common;
#[path = "common/repository.rs"]
mod repository;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use slath_runner_lib::client::Server;
use slath_runner_protocol::report::JobResult;

use common::{Job, printed, run, with, write};
use repository::git;

/// A step that uses an action, with more settings.
fn uses(action: &Value, inputs: &[(&str, &str)], settings: Value) -> Value {
    let inputs = inputs.iter();
    let inputs = inputs.map(|(name, value)| json!({"name": name, "value": value}));
    let mut step = with("", settings);
    step["action"] = json!({"use": {"action": action, "with": inputs.collect::<Vec<_>>()}});
    step
}

fn local(path: &str) -> Value {
    uses(&json!({"local": path}), &[], json!({}))
}

/// Takes the place of Node.js: it runs shell scripts, and says something
/// when it's asked for its version.
const NODE: &str = "#!/bin/sh
[ \"$1\" != -e ] || { echo old; exit; }
. \"$1\"
";

const USE_NODE: &str = "chmod +x bin/node; echo $PWD/bin >> $GITHUB_PATH";

#[test]
fn conf_ci_10_steps_of_an_action_run_like_those_of_the_job() {
    let action = r#"
inputs:
  version: {default: '1'}
  who: {default: 'by ${{ github.ref_name }}'}
  none:
outputs:
  all: {value: '${{ steps.a.outputs.x }} ${{ inputs.VERSION }}'}
runs:
  using: composite
  steps:
    - id: a
      run: |
        echo "$V, $WHO, [$NONE], $OUTER, $GITHUB_ACTION"
        [ "$GITHUB_ACTION_PATH" = "$WHERE" ] && cat $WHERE/text
        echo x=out >> $GITHUB_OUTPUT
        echo LATER=${V}nd >> $GITHUB_ENV
        echo $WHERE/bin >> $GITHUB_PATH
      env:
        V: ${{ inputs.version }}
        WHO: ${{ inputs.who }}
        NONE: ${{ inputs.none }}
        WHERE: ${{ github.action_path }}
    - run: echo "$LATER, $OUTER, [$V], [$OTHER]"; tool
      env: {OTHER: '${{ steps.first.outputs.x }}'}
"#;
    let settings = json!({"id": "b", "env": [{"name": "OUTER", "value": "o"}]});
    let inputs = [("Version", "2"), ("typo", "${{ secrets.KEY }}")];
    let env = json!([{"name": "ALL", "value": "${{ steps.b.outputs.all }}"}]);
    let last = "echo \"$ALL, $LATER, [$OUTER], [$GITHUB_ACTION_PATH]\"; tool";
    let mut job = Job::new(&json!([
        with(
            "chmod +x ci/build/bin/tool; echo x=1 >> $GITHUB_OUTPUT",
            json!({"id": "first"})
        ),
        uses(&json!({"local": "ci/build"}), &inputs, settings),
        with(last, json!({"env": env})),
    ]));
    job.files = vec![
        ("ci/build/action.yaml", action.to_owned()),
        ("ci/build/text", "from its directory\n".to_owned()),
        ("ci/build/bin/tool", "#!/bin/sh\necho tool".to_owned()),
    ];
    let done = job.run();
    let expected = [
        "##[warning]The action has no input `typo`.",
        "2, by main, [], o, a",
        "from its directory",
        "2nd, o, [], []",
        "tool",
        "out 2, 2nd, [], []",
        "tool",
    ];
    assert_eq!(printed(&done), expected);
    assert_eq!(done.outcomes, ["Success"; 3]);
    let given = ["Version: 2", "typo: ***"];
    let log = &done.log;
    assert!(log.windows(2).any(|lines| lines == given), "{log:#?}");
}

#[test]
fn conf_ci_10_a_step_that_fails_in_an_action_fails_its_step() {
    let action = "
outputs: {x: {value: '${{ steps.a.outputs.x }}'}}
runs:
  using: composite
  steps:
    - {id: a, run: 'echo x=1 >> $GITHUB_OUTPUT; exit 2', continue-on-error: true}
    - run: 'echo $STATUS; exit 3'
      env: {STATUS: '${{ job.status }}'}
    - run: echo no
    - {if: 'failure()', run: echo cleaned}
";
    let mut first = local("fails");
    first["id"] = json!("a");
    let mut again = local("fails");
    again["condition"] = json!("always()");
    let env = json!([{"name": "X", "value": "${{ steps.a.outputs.x }} ${{ steps.a.outcome }}"}]);
    let last = with("echo $X", json!({"condition": "always()", "env": env}));
    let mut job = Job::new(&json!([first, run("echo no"), again, last]));
    job.files = vec![("fails/action.yml", action.to_owned())];
    let done = job.run();
    let failed = |status| {
        [
            "##[error]The step ended with exit code 2.",
            status,
            "##[error]The step ended with exit code 3.",
            "cleaned",
        ]
    };
    // The second one runs although the job has failed, and so do its steps.
    let mut expected = [failed("success"), failed("failure")].concat();
    expected.push("1 failure");
    assert_eq!(printed(&done), expected);
    assert_eq!(done.outcomes, ["Failure", "Skipped", "Failure", "Success"]);
    assert_eq!(done.end.result, JobResult::Failure);
}

#[test]
fn conf_ci_10_an_action_can_be_a_program_with_another_after_the_job() {
    let action = |post_if: &str| {
        format!(
            "inputs: {{dry run: {{}}, name: {{default: a}}}}\n\
             runs: {{using: node24, main: ../dist/main.js, post: ../dist/post.js{post_if}}}\n"
        )
    };
    let main = "echo \"main $INPUT_NAME [$INPUT_DRY_RUN] $PWD\"
        echo kept=\"$INPUT_NAME\" >> $GITHUB_STATE; echo o=$INPUT_NAME >> $GITHUB_OUTPUT
        exit ${CODE:-0}";
    let post = "echo \"post $INPUT_NAME $STATE_kept $NEW [$CODE]\"; exit ${CODE:-0}";
    let named = |name, settings| uses(&json!({"local": "a"}), &[("name", name)], settings);
    let env = json!([{"name": "OUT", "value": "${{ steps.x.outputs.o }}"}]);
    let code = json!({"env": [{"name": "CODE", "value": "4"}], "continue_on_error": "true"});
    let mut job = Job::new(&json!([
        run(USE_NODE),
        named("one", json!({"id": "x"})),
        local("only-failed"),
        named("two", code),
        with("echo NEW=$OUT-new >> $GITHUB_ENV", json!({"env": env})),
    ]));
    job.files = vec![
        ("bin/node", NODE.to_owned()),
        ("a/action.yml", action("")),
        ("only-failed/action.yml", action(", post-if: failure()")),
        ("dist/main.js", main.to_owned()),
        ("dist/post.js", post.to_owned()),
    ];
    let done = job.run();
    let expected = [
        "main one [] ROOT/work",
        "main a [] ROOT/work",
        "main two [] ROOT/work",
        // Whether Node.js is too old is only asked after a failure.
        "old",
        "##[error]The step ended with exit code 4.",
        // The latest first.
        "post two two one-new [4]",
        "old",
        "##[error]The step ended with exit code 4.",
        "post a a one-new []",
        "post one one one-new []",
    ];
    assert_eq!(printed(&done), expected);
    let outcomes = ["Success", "Success", "Success", "IgnoredFailure", "Success"];
    assert_eq!(done.outcomes, outcomes);
    assert_eq!(done.end.result, JobResult::Failure);
    let why = "`./a` failed after the last step.";
    assert_eq!(done.end.message.as_deref(), Some(why));
}

#[test]
fn conf_ci_10_an_action_without_nodejs_says_what_is_missing() {
    let mut step = local("a");
    // Whatever this machine has.
    step["env"] = json!([{"name": "PATH", "value": "/nowhere"}]);
    let mut job = Job::new(&json!([step]));
    let action = "runs: {using: node24, main: a.js}";
    job.files = vec![("a/action.yml", action.to_owned())];
    let done = job.run();
    let shown = printed(&done);
    let expected = "##[error]The action needs Node.js, and the job has no `node`: ";
    assert!(shown[0].starts_with(expected), "{shown:?}");
}

#[test]
fn conf_ci_07_mistakes_in_an_action_fail_its_step() {
    let composite = |step: &str| format!("runs: {{using: composite, steps: [{{{step}}}]}}");
    let script = composite("run: 'echo ${{ inputs.a }}'");
    let commit = "0".repeat(40);
    // The instance says that this input runs as a script.
    let input = composite(&format!(
        "uses: a/b@{commit}, with: {{code: '${{{{ github.sha }}}}'}}"
    ));
    let default = "inputs: {a: {default: \"${{ fromJSON('x') }}\"}}\n\
        runs: {using: node24, main: a}";
    let outside = "runs: {using: node24, main: ../../x.js}";
    for (text, why) in [
        (
            None,
            "It has no `action.yml`. The job needs `actions/checkout` before it.",
        ),
        (
            Some(script),
            "Its `action.yml` can't be used:|action.yml:1: `run` can't contain",
        ),
        (
            Some(input),
            "Its `action.yml` can't be used:|action.yml:1: `code` can't contain",
        ),
        (
            Some(composite("uses: ./a")),
            "Actions use each other more than 10 levels deep.",
        ),
        (
            Some(outside.to_owned()),
            "`../../x.js` isn't in its repository.",
        ),
        (Some(default.to_owned()), "`a`: "),
        (
            Some("#".repeat(600_000)),
            "Its `action.yml` has more than 524288 bytes.",
        ),
    ] {
        let mut job = Job::new(&json!([local("a")]));
        job.task["script_inputs"] = json!([["a/b", "code"]]);
        job.files.extend(text.map(|text| ("a/action.yml", text)));
        let done = job.run();
        let shown = printed(&done).join("|");
        assert!(shown.starts_with(&format!("##[error]{why}")), "{shown}");
        assert_eq!(done.outcomes, ["Failure"], "{why}");
    }
}

#[test]
fn conf_ci_01_an_action_ends_with_its_step_or_job() {
    let slow = "
runs:
  using: composite
  steps:
    - run: echo in; sleep 30
    - {if: always(), run: echo cleaned}
";
    let files = vec![("slow/action.yml", slow.to_owned())];
    let mut late = local("slow");
    late["timeout_minutes"] = json!("0.005");
    let last = with("echo on", json!({"condition": "always()"}));
    let mut job = Job::new(&json!([late, last]));
    job.files.clone_from(&files);
    let done = job.run();
    let why = "##[error]The step was stopped after 0 s, its `timeout-minutes`.";
    assert_eq!(printed(&done), ["in", why, "on"]);
    assert!(done.took < Duration::from_secs(8));

    let mut job = Job::new(&json!([local("slow"), run("echo no")]));
    job.files.clone_from(&files);
    job.cancel_after = Some(Duration::from_millis(500));
    let done = job.run();
    assert_eq!(printed(&done), ["in", "cleaned"]);
    assert_eq!(done.outcomes, ["Cancelled", "Skipped"]);
    assert_eq!(done.end.result, JobResult::Cancelled);
    assert!(done.took < Duration::from_secs(8));

    let mut job = Job::new(&json!([local("slow"), run("echo no")]));
    job.files = files;
    job.limit = Duration::from_millis(500);
    let done = job.run();
    let why = "##[error]The job has used up its time.";
    assert_eq!(printed(&done), ["in", why, "cleaned"]);
    assert_eq!(done.outcomes, ["Failure", "Skipped"]);
}

/// Makes `a/<name>` on a server of files, and returns its commit.
fn publish(server: &Path, name: &str, files: &[(&str, &str)]) -> String {
    let from = server.join("from").join(name);
    let to = server.join(format!("a/{name}.git"));
    std::fs::create_dir_all(&to).unwrap();
    for (path, text) in files {
        write(&from.join(path), text);
    }
    git(&to, &["init", "--bare", "-qb", "main"]);
    git(&from, &["init", "-qb", "main"]);
    let push = |message| {
        git(&from, &["add", "."]);
        git(&from, &["commit", "-qm", message]);
        git(&from, &["push", "-q", to.to_str().unwrap(), "HEAD"]);
        git(&from, &["rev-parse", "HEAD"])
    };
    let commit = push("one");
    // The job names a commit, so what comes after it doesn't count.
    write(&from.join("action.yml"), "changed");
    push("two");
    commit
}

/// A server that has the actions of `x` in `a`, but not `x/none`. It also
/// notes how many it was asked for each time.
fn places() -> (Server, Arc<Mutex<Vec<usize>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let asked = Arc::new(Mutex::new(Vec::new()));
    let all = asked.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut from = BufReader::new(&stream);
            let mut size = 0;
            for line in from.by_ref().lines().map(Result::unwrap) {
                let line = line.to_ascii_lowercase();
                if let Some(length) = line.strip_prefix("content-length: ") {
                    size = length.parse().unwrap();
                }
                if line.is_empty() {
                    break;
                }
            }
            let mut body = vec![0; size];
            from.read_exact(&mut body).unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap();
            let actions = body["actions"].as_array().unwrap().iter();
            let actions = actions.map(|action| match action["repository"].as_str().unwrap() {
                "x/none" => json!({"problem": "It isn't there."}),
                name => json!({"repository": name.replace("x/", "a/")}),
            });
            let actions: Vec<Value> = actions.collect();
            all.lock().unwrap().push(actions.len());
            let answer = json!({ "actions": actions }).to_string();
            let head = "HTTP/1.1 200 OK\r\nslath-runner-protocol: 1\r\nconnection: close";
            let size = answer.len();
            write!(stream, "{head}\r\ncontent-length: {size}\r\n\r\n{answer}").unwrap();
        }
    });
    (Server::new(&url, None).unwrap(), asked)
}

#[test]
fn conf_ci_10_actions_of_other_repositories_are_there_before_the_first_step() {
    let server = tempfile::tempdir().unwrap();
    let inner = "
runs:
  using: composite
  steps:
    - run: cat $GITHUB_ACTION_PATH/../text; echo $GITHUB_ACTION_REPOSITORY
";
    let files = [
        ("action.yml", ""),
        ("sub/action.yml", inner),
        ("text", "of inner\n"),
    ];
    let inner = publish(server.path(), "inner", &files);
    let outer = format!(
        "runs:\n  using: composite\n  steps:\n    - uses: x/inner/sub@{inner}\n    - uses: ./own\n"
    );
    let outer = publish(server.path(), "outer", &[("action.yml", &outer)]);
    let start = |commit: &str, name: &str| {
        let action = json!({"remote": {"repository": name, "path": "", "commit": commit}});
        let mut job = Job::new(&json!([run("echo first"), uses(&action, &[], json!({})),]));
        job.server = format!("file://{}", server.path().display());
        let own = "runs: {using: composite, steps: [{run: 'echo of the workspace'}]}";
        job.files = vec![("own/action.yml", own.to_owned())];
        let (server, asked) = places();
        job.artifacts = Some(server);
        (job.run(), asked)
    };
    let (done, asked) = start(&outer, "a/outer");
    // One question for each level.
    assert_eq!(*asked.lock().unwrap(), [1, 1]);
    let lines = printed(&done);
    let fetched = |name, commit: &str| format!("Fetched the action {name} at {}", &commit[..12]);
    assert!(
        lines[0].starts_with(&fetched("a/outer", &outer)),
        "{lines:?}"
    );
    assert!(
        lines[1].starts_with(&fetched("x/inner from a/inner", &inner)),
        "{lines:?}"
    );
    let expected = ["first", "of inner", "x/inner", "of the workspace"];
    assert_eq!(lines[2..], expected);
    assert_eq!(done.outcomes, ["Success", "Success"]);

    for (commit, name, why) in [
        ("1".repeat(40).as_str(), "a/outer", "Git couldn't do it: "),
        (&outer, "a/none", "Git couldn't do it: "),
        (&outer, "x/none", "It isn't there."),
    ] {
        let expected = format!("`{name}`: {why}");
        let (done, _) = start(commit, name);
        assert_eq!(printed(&done), [""; 0]);
        assert!(done.outcomes.is_empty());
        assert_eq!(done.end.result, JobResult::Failure);
        let why = done.end.message.unwrap();
        assert!(why.starts_with(&expected), "{why}");
    }
}
