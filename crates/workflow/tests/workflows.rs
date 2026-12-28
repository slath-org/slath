// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Reads whole workflow files.
#![allow(clippy::unwrap_used, clippy::panic)]

use slath_workflow::settings::Access;
use slath_workflow::step::{Action, Shell, Source};
use slath_workflow::{Options, Setting, Workflow, parse};

fn problems(text: &str) -> Vec<String> {
    let parsed = parse(text, &Options::default());
    parsed.problems.iter().map(ToString::to_string).collect()
}

fn good(text: &str) -> Workflow {
    assert_eq!(problems(text), [""; 0], "{text}");
    parse(text, &Options::default()).workflow.unwrap()
}

/// A workflow with these lines in its only job, from line 3.
fn with_job(lines: &str) -> String {
    let lines = lines.lines().map(|line| format!("    {line}\n"));
    format!(
        "on: push\njobs: {{a: {{\n{}  }}}}\n",
        lines.collect::<String>()
    )
}

/// A workflow with this step, whose keys start in line 5.
fn with_step(lines: &str) -> String {
    let lines = lines.lines().map(|line| format!("        {line}\n"));
    let head = "on: push\njobs:\n  a:\n    runs-on: x\n    steps:\n      -\n";
    format!("{head}{}", lines.collect::<String>())
}

const PINNED: &str = "0123456789abcdef0123456789abcdef01234567";

#[test]
fn a_usual_workflow_is_read() {
    let workflow = good(&format!(
        "name: CI
on:
  push:
    branches: [main]
  pull_request:
env: {{RUST_BACKTRACE: 1, EMPTY: }}
jobs:
  test:
    runs-on: ubuntu-latest
    timeout-minutes: 30
    outputs:
      version: ${{{{ steps.version.outputs.value }}}}
    steps:
      - uses: actions/checkout@v6
        with: {{fetch-depth: 0}}
      - id: version
        run: |
          echo \"value=1.0\" >> \"$GITHUB_OUTPUT\"
        shell: sh
      - uses: tools/scan/deep@{PINNED}
        if: always()
  release:
    needs: test
    if: github.ref == 'refs/heads/main'
    runs-on: [self-hosted, linux]
    continue-on-error: ${{{{ vars.LAX == 'yes' }}}}
    steps:
      - uses: ./.slath/actions/release/
        env:
          VERSION: ${{{{ needs.test.outputs.version }}}}
"
    ));
    assert_eq!(workflow.env[0].1.fixed(), Some("1"));
    assert_eq!(workflow.env[1].1.fixed(), Some(""));
    let [test, release] = &workflow.jobs[..] else {
        panic!("not two jobs")
    };
    assert!(matches!(test.timeout_minutes, Some(Setting::Fixed(30))));
    let Action::Use { action, with } = &test.steps[0].action else {
        panic!("not an action")
    };
    assert_eq!(*action, Source::BuiltIn("actions/checkout"));
    assert_eq!(with[0].1.fixed(), Some("0"));
    let Action::Run { script, shell, .. } = &test.steps[1].action else {
        panic!("not a script")
    };
    assert_eq!(script, "echo \"value=1.0\" >> \"$GITHUB_OUTPUT\"\n");
    assert_eq!(*shell, Some(Shell::Sh));
    let Action::Use { action, .. } = &test.steps[2].action else {
        panic!("not an action")
    };
    let remote = Source::Remote {
        repository: "tools/scan".into(),
        path: "deep".into(),
        commit: PINNED.into(),
    };
    assert_eq!(*action, remote);
    assert!(test.steps[2].condition.as_ref().unwrap().checks_status);
    assert_eq!(release.needs, ["test"]);
    assert_eq!(release.runs_on.len(), 2);
    assert!(matches!(
        release.continue_on_error,
        Some(Setting::Computed(_))
    ));
    let Action::Use { action, .. } = &release.steps[0].action else {
        panic!("not an action")
    };
    assert_eq!(*action, Source::Local(".slath/actions/release".into()));
}

#[test]
fn conf_ci_07_scripts_cannot_contain_expressions() {
    let run = with_step("run: |\n  echo a\n  echo ${{ github.head_ref }} ${{ 1 }}");
    let found = problems(&run);
    assert_eq!(found.len(), 2);
    assert!(found[0].starts_with("9:16: error: `run` can't contain `${{ }}`"));
    assert!(found[0].contains("`env`"), "{found:?}");
    let script = format!(
        "uses: actions/github-script@{PINNED}\nwith:\n  script: return '${{{{ github.actor }}}}'"
    );
    let found = problems(&with_step(&script));
    assert!(
        found[0].starts_with("9:27: error: `script` can't contain"),
        "{found:?}"
    );
    // Other inputs, and other actions, aren't scripts.
    good(&with_step(&script.replace("github-script", "other")));
    good(&with_step(&script.replace("script: ", "scripts: ")));
}

/// The text counts after YAML has been read, however it's written.
#[test]
fn conf_ci_07_expressions_cannot_be_smuggled_into_scripts() {
    let sly = [
        "run: >-\n  echo\n  ${{ github.head_ref }}",
        "run: |2\n    echo ${{ github.head_ref }}",
        r#"run: "echo \x24{{ github.head_ref }}""#,
        r#"run: "echo $\u007b\U0000007B github.head_ref }}""#,
        "run: \"echo $\\\n  {{ github.head_ref }}\"",
        "run: 'echo ''${{ github.head_ref }}'' x'",
        "{\"run\": 'echo ${{ github.head_ref }}'}",
        "name: &x 'echo ${{ github.head_ref }}'\nrun: *x",
        "run: 'echo ${{ github.head_ref'",
        "run: 'echo $${{{ github.head_ref }}'",
    ];
    for step in sly {
        let found = problems(&with_step(step));
        let refused = found.iter().any(|p| p.contains("`run` can't contain"));
        assert!(refused, "{step}: {found:?}");
    }
    for (action, input) in [
        ("actions/github-script", "SCRIPT"),
        ("Actions/GitHub-Script", "script"),
        ("actions/github-script/", "script"),
    ] {
        let step = format!("uses: {action}@{PINNED}\nwith:\n  {input}: '${{{{ github.actor }}}}'");
        let found = problems(&with_step(&step));
        assert!(!found.is_empty(), "{action} {input}");
    }
}

#[test]
fn conf_ci_07_actions_are_pinned() {
    let short = &PINNED[..39];
    for version in [
        "@v4",
        "@main",
        "",
        &format!("@{short}"),
        &format!("@{short}G"),
    ] {
        let found = problems(&with_step(&format!("uses: tools/scan{version}")));
        assert_eq!(found.len(), 1);
        assert!(found[0].contains("full commit ID"), "{found:?}");
        assert!(found[0].contains("slath ci pin"), "{found:?}");
    }
    for uses in [
        "./../x",
        "./a//b",
        "./a/./b",
        "scan",
        "/x@v1",
        "docker://alpine",
        "a/b/../c@v1",
    ] {
        assert_eq!(
            problems(&with_step(&format!("uses: {uses}"))).len(),
            1,
            "{uses}"
        );
    }
}

#[test]
fn conf_ci_05_jobs_every_mistake_is_reported_where_it_is() {
    for (job, problem) in [
        ("steps: [{run: x}]", "2:8: error: a job needs `runs-on`"),
        ("runs-on: x", "2:8: error: a job needs `steps`"),
        ("runs-on: x, steps: []", "2:8: error: a job needs `steps`"),
        (
            "runs-on: {group: x},\nsteps: [{run: x}]",
            "3:14: error: runner groups",
        ),
        (
            "runs-on: x, steps: [{run: x}],\nenvironment: prod",
            "4:5: error: `environment` isn't supported in `jobs.<job>`",
        ),
        (
            "runs-on: x, steps: [{run: x}],\nuses: ./x.yml",
            "4:5: error: `uses` isn't supported",
        ),
        (
            "runs-on: x, steps: [{run: x}],\ntimeout: 3",
            "4:5: error: `jobs.<job>` doesn't know `timeout`",
        ),
        (
            "runs-on: x, steps: [{run: x}],\ntimeout-minutes: 0",
            "4:22: error: `timeout-minutes` must be a whole number",
        ),
        (
            "runs-on: x, steps: [{run: x}],\ncontinue-on-error: 'yes'",
            "4:24: error: `continue-on-error` must be",
        ),
        (
            "runs-on: x, steps: [{run: x}],\nif: secrets.X == ''",
            "4:9: error: Unrecognized named-value: 'secrets'",
        ),
        (
            "runs-on: x, steps: [{run: x}],\nenv: {a=b: 1}",
            "4:11: error: `a=b` can't be a name in `env`",
        ),
        (
            "runs-on: x, steps: [{run: x}],\nneeds: b",
            "2:8: error: `a` needs `b`, which doesn't exist",
        ),
        (
            "runs-on: x, steps: [{run: x}],\nneeds: a",
            "2:8: error: these jobs wait for each other: `a` needs `a`",
        ),
    ] {
        let found = problems(&with_job(job));
        assert!(found[0].starts_with(problem), "{job}: {found:?}");
    }
}

#[test]
fn conf_ci_05_steps_every_mistake_is_reported_where_it_is() {
    for (step, problem) in [
        ("name: x", "7:9: error: a step needs `run` or `uses`"),
        ("run: x\nuses: ./x", "8:15: error: a step has either"),
        (
            "run: x\nwith: {a: 1}",
            "8:15: error: `with` works only together with `uses`",
        ),
        (
            "uses: ./x\nshell: sh",
            "8:16: error: `shell` works only together with `run`",
        ),
        (
            "run: x\nshell: python",
            "8:16: error: `python` isn't supported",
        ),
        ("run: x\nid: a b", "8:13: error: `a b` can't be an `id`"),
        (
            "run: x\nif: secrets.A",
            "8:13: error: Unrecognized named-value",
        ),
        (
            "run: x\nif: ${{ 1 }} == 1",
            "8:13: error: text around `${{ }}`",
        ),
        (
            "run: x\nworking_directory: x",
            "8:9: error: `jobs.<job>.steps[*]` doesn't know `working_directory`; did you mean `working-directory`?",
        ),
        (
            "uses: actions/checkout@v6\nwith: {lfs: true}",
            "8:16: error: `lfs` isn't supported in `actions/checkout`",
        ),
        (
            "uses: Actions/Cache/restore@v5\nwith: {paths: x}",
            "8:16: error: `actions/cache/restore` doesn't know `paths`; did you mean `path`?",
        ),
    ] {
        let found = problems(&with_step(step));
        assert!(found[0].starts_with(problem), "{step}: {found:?}");
    }
}

#[test]
fn a_circle_of_jobs_is_named_without_those_that_wait_for_it() {
    let job = |id: &str, needs: &str| {
        format!("  {id}: {{needs: [{needs}], runs-on: x, steps: [{{run: x}}]}}\n")
    };
    let jobs = [
        job("a", "b"),
        job("b", "c, e"),
        job("c", "d"),
        job("d", "b"),
        job("e", ""),
    ];
    let found = problems(&format!("on: push\njobs:\n{}", jobs.concat()));
    assert_eq!(
        found,
        ["4:3: error: these jobs wait for each other: `b` needs `c` needs `d` needs `b`"]
    );
}

#[test]
fn names_that_never_have_a_value_are_warnings() {
    let text = "on: {workflow_dispatch: {inputs: {x: }}}
jobs:
  a:
    runs-on: x
    env: {A: '${{ needs.b.outputs.x }}', B: '${{ inputs.X }}', C: '${{ inputs.y }}'}
    steps:
      - {id: one, run: x}
      - {if: steps.One.outcome && steps.two.outcome, run: x}
";
    let parsed = parse(text, &Options::default());
    assert!(parsed.workflow.is_some());
    let found = problems(text);
    let expected = [
        "5:15: warning: `needs.b` is always empty: this job's `needs`",
        "5:68: warning: `inputs.y` is always empty: `on.workflow_dispatch` has no",
        "8:14: warning: `steps.two` is always empty: no step",
    ];
    assert_eq!(found.len(), expected.len(), "{found:?}");
    for (found, expected) in found.iter().zip(expected) {
        assert!(found.starts_with(expected), "{found}");
    }
}

#[test]
fn a_job_may_have_a_matrix_containers_and_permissions() {
    let workflow = good(
        "on: push
permissions: {contents: write}
defaults: {run: {shell: sh}}
concurrency: {group: '${{ github.ref }}', cancel-in-progress: true}
jobs:
  a:
    runs-on: ${{ matrix.os }}
    strategy:
      fail-fast: false
      max-parallel: 2
      matrix:
        os: [linux, macos]
        version: ['3.10', 3.9]
        include: [{os: linux, extra: true}]
    container: alpine:3
    services:
      db:
        image: postgres:18
        ports: ['5432:5432']
        options: --health-cmd pg_isready
    permissions: read-all
    concurrency: deploy
    steps:
      - run: test
        if: matrix.extra
  b:
    runs-on: x
    strategy: {matrix: '${{ fromJSON(vars.MATRIX) }}'}
    steps: [{run: 'x', env: {A: '${{ matrix.anything }}'}}]
",
    );
    let permissions = workflow.permissions.unwrap();
    assert_eq!(permissions.contents, Access::Write);
    assert_eq!(permissions.statuses, Access::None);
    assert_eq!(workflow.defaults.shell, Some(Shell::Sh));
    let concurrency = workflow.concurrency.unwrap();
    assert!(matches!(
        concurrency.cancel_in_progress,
        Setting::Fixed(true)
    ));
    let job = &workflow.jobs[0];
    assert!(matches!(job.strategy.fail_fast, Setting::Fixed(false)));
    assert!(matches!(job.strategy.max_parallel, Some(Setting::Fixed(2))));
    assert_eq!(
        job.container.as_ref().unwrap().image.fixed(),
        Some("alpine:3")
    );
    let (name, service) = &job.services[0];
    assert_eq!((name.as_str(), service.ports[0].inside), ("db", 5432));
    assert_eq!(service.health.as_ref().unwrap().command, "pg_isready");
    assert_eq!(job.permissions.unwrap().merge_requests, Access::Read);
    assert_eq!(
        job.concurrency.as_ref().unwrap().group.fixed(),
        Some("deploy")
    );
}

#[test]
fn conf_ci_05_settings_every_mistake_is_reported_where_it_is() {
    for (setting, problem) in [
        (
            "container: --privileged",
            "4:16: error: `--privileged` isn't the name of an image",
        ),
        (
            "strategy: {matrix: [a]}",
            "4:24: error: `matrix` must be a mapping",
        ),
        (
            "strategy: {matrix: {}}",
            "4:24: error: `matrix` needs values",
        ),
        (
            "strategy: {matrix: {a: []}}",
            "4:28: error: `a` must be a list with at least one",
        ),
        (
            "strategy: {matrix: {a: b}}",
            "4:28: error: `a` must be a list",
        ),
        (
            "strategy: {matrix: {a: [1], include: [b]}}",
            "4:42: error: `include` must be a list of",
        ),
        (
            "strategy: {max-parallel: 0}",
            "4:30: error: `max-parallel` must be a whole number",
        ),
        (
            "container: {image: x, volumes: [a]}",
            "4:27: error: `volumes` isn't supported",
        ),
        (
            "container: {env: {A: 1}}",
            "4:16: error: `container` needs `image`",
        ),
        (
            "services: {db: {image: x, options: --privileged}}",
            "4:40: error: `--privileged`",
        ),
        (
            "services: {db: {image: x, ports: [a]}}",
            "4:39: error: `a` isn't a port",
        ),
        ("services: {db: {}}", "4:20: error: a service needs `image`"),
        (
            "permissions: {id-token: read}",
            "4:29: error: `id-token` must be `write` or `none`",
        ),
        (
            "permissions: {contents: all}",
            "4:29: error: `contents` must be `read`",
        ),
        ("permissions: all", "4:18: error: `permissions` must be"),
        (
            "concurrency: {cancel-in-progress: true}",
            "4:18: error: `concurrency` needs `group`",
        ),
        (
            "defaults: {run: {shell: pwsh}}",
            "4:29: error: `pwsh` isn't supported",
        ),
        (
            "env: {A: '${{ matrix.b }}'}",
            "4:15: warning: `matrix.b` is always empty",
        ),
        (
            "strategy: {matrix: {a: [1.5, 3.10]}}",
            "4:34: warning: `3.10` is the number 3.1; write `'3.10'`",
        ),
    ] {
        let job = format!("runs-on: x, steps: [{{run: x}}],\n{setting}");
        let found = problems(&with_job(&job));
        assert!(found[0].starts_with(problem), "{setting}: {found:?}");
    }
}

#[test]
fn conf_ci_05_names_that_differ_only_in_case_are_refused() {
    let job = "runs-on: x, steps: [{run: x}]";
    for (text, place) in [
        (
            format!("on: push\njobs:\n  a: {{{job}}}\n  A: {{{job}}}\n"),
            "4:3",
        ),
        (
            format!(
                "on: {{workflow_dispatch: {{inputs: {{x: ,\n    X: }}}}}}\njobs: {{a: {{{job}}}}}\n"
            ),
            "2:5",
        ),
        (
            with_job(&format!(
                "{job},\nstrategy: {{matrix: {{b: [1],\nB: [2]}}}}"
            )),
            "5:5",
        ),
        (
            with_job(&format!("{job},\noutputs: {{b: 1,\nB: 2}}")),
            "5:5",
        ),
    ] {
        let found = problems(&text);
        let start = format!("{place}: error: `");
        assert!(found[0].starts_with(&start), "{text}: {found:?}");
        assert!(found[0].contains("differ only in case"), "{found:?}");
        assert_eq!(found.len(), 1, "{found:?}");
    }
    // Environment variables are told apart by case.
    good(&with_job(&format!("{job},\nenv: {{b: 1, B: 2}}")));
}
