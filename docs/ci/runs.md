<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# CI runs

How to start a workflow, see why it failed, and run it again.

> Runs come with the next release, which this page describes.

## What makes a run

Each workflow that a push, a merge request, a schedule, or a person starts
makes a run. It belongs to one commit and never changes: another push makes
another run.

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"curve": "basis", "wrappingWidth": 400, "nodeSpacing": 22, "rankSpacing": 36, "padding": 12}}}%%
flowchart LR
    accTitle: What a run consists of
    accDescr: A push, a merge request, a schedule, or a person starts a run. It has jobs, which can need each other. Each job reports a check on the commit, and can keep files. Failed jobs run again as another attempt of the same run.
    classDef client fill:#6F8F7F14,stroke:#6F8F7F,stroke-width:1.5px,rx:10,ry:10;
    classDef server fill:#4A5E55,stroke:#6F8F7F,stroke-width:1.5px,color:#FFFFFF,rx:10,ry:10;

    Start("Push, merge request,<br/>schedule, or person"):::client
    Run("Run"):::server
    Jobs("Jobs"):::server
    Check("A check<br/>on the commit"):::client
    Files("Artifacts"):::client

    Start --> Run
    Run --> Jobs
    Jobs --> Check
    Jobs --> Files
    Jobs -->|failed ones, as another attempt| Run

    linkStyle default stroke:#6F8F7F,stroke-width:1.5px
```

- **All runs of a repository** are under **CI runs**. Those that go on come
  first.
- **What runs right now in an organization** is under **CI runs** on its
  page.
- **Before you push,** [`slath ci plan`](features.md#seeing-what-would-run)
  shows what would run, and
  [`slath ci run`](features.md#running-jobs-on-your-own-machine) runs it on
  your machine.

## Start one by hand

A workflow with `workflow_dispatch` in its `on` can be started without a
push:

1. Open **CI runs → Run workflow**.
2. Choose the branch or tag, and the workflow.
3. Fill in its inputs, if it has any, and start it.

You need write access.

## Only what a change touches

In a repository with several [projects](../user/projects.md), a workflow can
ask which of them a change touches. Slath has compared the change already, so
no job fetches the whole history to find out:

```yaml
name: Check
on: [push, pull_request]
jobs:
  web:
    if: contains(slath.affected.projects, 'web')
    runs-on: linux
    steps:
      - uses: actions/checkout@v7
      - run: make -C apps/web test
  each:
    if: join(slath.affected.projects) != ''
    strategy:
      matrix:
        project: ${{ slath.affected.projects }}
    runs-on: linux
    env:
      PROJECT: ${{ matrix.project }}
    steps:
      - uses: actions/checkout@v7
      - run: make "$PROJECT"
```

| Value | What it is |
|---|---|
| `slath.affected.projects` | The names of the projects with a changed file |
| `slath.affected.classes` | The names of the [path classes](../user/merge-requests.md#path-classes) with one |
| `slath.affected.paths_count` | How many paths differ; a moved file counts twice |
| `slath.affected.known` | Whether there was something to compare |

- **What's compared:** for a merge request its whole change, as in its facts;
  for a push the commits before and after it, and for a new branch those since
  it left the default branch; in the merge queue all that would land up to
  this commit.
- **Projects and classes come from the default branch,** so a merge request
  can't take itself out of one.
- **If there's nothing to compare,** as for a schedule, a tag, or a run started
  by hand, all projects and classes are listed. A job then runs once too often
  instead of missing something.
- **A job that's left out reports `skipped`.** If the branch rules need its
  check, let them need it
  [only for some projects](../user/merge-requests.md#checks-for-one-part-of-a-repository).

A build tool that knows which targets depend on a change can
[report them with its check](../user/merge-requests.md#statuses-and-required-checks).

## See why it failed

1. Select the failed check in the merge request, or the run in the list.
2. Select the job that failed. It opens with the step that failed.
3. Select a line number to link to the line.

![The page of a failed run: build and docs passed, one of the two test jobs failed, and publish was skipped. A diagram shows which job needs which, and bars when each one waited and ran.](images/run-light.webp "A run with a job that failed")

Each job has a bar: thin while it waited for a runner, full while it ran,
and pale for how long it may still run, estimated from earlier runs. Point
at a bar or tap it to see the times. While a run goes on, the page follows
by itself.

![A failed job: its two steps with the times on the left, and on the right the log of the step that failed, with the errors marked.](images/failed-job-light.webp "The step that failed")

**Plain text** gives you the log as a file. Agents and scripts ask
`GET …/commits/<commit>/failed-jobs`: it answers with the failed jobs of a
commit and the last lines of the step that failed, so they needn't read
whole logs. Over [MCP](../user/mcp.md), it's the same.

## Run it again

If a test failed by chance or a secret was wrong, you need no new commit:

| | What runs |
| --- | --- |
| **Run failed jobs again** | The jobs that didn't pass, and those that need them. Of a matrix, only the combinations that failed. The rest counts, with its outputs and artifacts. |
| **Run all again** | Everything |

- It's another attempt of the same run, with the same commit and workflow
  file. Variables and secrets are read anew.
- Earlier attempts stay, with their logs. A check that passed only later
  says so, also where people decide about the merge request. That way,
  nobody hides a test that fails now and then.
- A run has at most 20 attempts
  ([`ci_attempts_per_run`](server.md#settings)).

## Show that the tests need the change

A new test that passes may pass without the change, too, and then it shows
nothing. With one more line in a job, Slath finds out:

```yaml
name: Tests
on: [pull_request]
jobs:
  unit:
    runs-on: linux
    fails-without-change: true
    steps:
      - uses: actions/checkout@v6
      - run: pytest
```

Once the job has passed, it runs a second time: on the code before the merge
request, with only its tests on top.

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"curve": "basis", "wrappingWidth": 400, "nodeSpacing": 22, "rankSpacing": 36, "padding": 12}}}%%
flowchart LR
    accTitle: How a job shows that the tests need the change
    accDescr: The job runs on the new code with the new tests and has to pass. Then it runs on the old code with the new tests and has to fail. Together they make a check on the merge request.
    classDef client fill:#6F8F7F14,stroke:#6F8F7F,stroke-width:1.5px,rx:10,ry:10;
    classDef server fill:#4A5E55,stroke:#6F8F7F,stroke-width:1.5px,color:#FFFFFF,rx:10,ry:10;

    With("New code,<br/>new tests"):::client
    Without("Old code,<br/>new tests"):::client
    Check("ci/Tests/unit<br/>without the change"):::server

    With -->|have to pass| Check
    Without -->|have to fail| Check

    linkStyle default stroke:#6F8F7F,stroke-width:1.5px
```

The merge request gets a check of its own for the answer:

| The check | What Slath saw |
| --- | --- |
| Succeeded | The tests fail without the change and pass with it |
| Failed | They pass without the change, too, or they fail with it |
| Skipped | The merge request adds and changes no tests |
| Error | The second run ended without an answer, as when it was cancelled |

- **To require it,** add `ci/Tests/unit without the change or skipped` to
  the required checks of the branch.
- **"They fail" is all that Slath saw.** A test that doesn't compile without
  the change fails as well, and so does every test if the code was broken
  before.
- **To run only the tests that changed,** give their names to your script.
  If there are none, `pytest` runs all:

  ```yaml
      - run: pytest -- $TESTS
        env:
          TESTS: ${{ join(slath.changed_tests, ' ') }}
  ```

- **Tests** are the files of the [path class](../user/merge-requests.md#path-classes)
  `tests`, or else those that look like tests.
- It's for workflows in `.slath/workflows/`. GitHub refuses files with this
  key.

## Compare screenshots

Visual tests compare how pages look with reference images in the
repository. Whoever changes such an image decides what counts as right, and
an agent can do that just to make a test pass. So let a person decide on
new reference images:

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"curve": "basis", "wrappingWidth": 400, "nodeSpacing": 22, "rankSpacing": 36, "padding": 12}}}%%
flowchart LR
    accTitle: What happens when a page looks different
    accDescr: A job compares a page with its reference image. If they're alike, the check succeeds. If they differ, it fails. If the difference is a mistake, the author corrects the page, and the job runs again. If it's intended, the author changes the reference image, and a person named in the branch rule has to approve that.
    classDef client fill:#6F8F7F14,stroke:#6F8F7F,stroke-width:1.5px,rx:10,ry:10;
    classDef server fill:#4A5E55,stroke:#6F8F7F,stroke-width:1.5px,color:#FFFFFF,rx:10,ry:10;

    Compare("The job compares<br/>page and image"):::server
    Good("The check<br/>succeeds"):::client
    Fix("The author corrects<br/>the page"):::client
    Change("The author changes<br/>the image"):::client
    Person("A named person<br/>approves it"):::server

    Compare -->|alike| Good
    Compare -->|a mistake| Fix
    Compare -->|intended| Change
    Fix -->|runs again| Compare
    Change --> Person

    linkStyle default stroke:#6F8F7F,stroke-width:1.5px
```

1. Name the files in `.slath/paths.toml` on the default branch, as
   [path classes](../user/merge-requests.md#path-classes). The settings of
   the tests belong to the images, since they say how much may differ:

   ```toml
   [ui]
   paths = ["apps/web/**"]

   [visual-baselines]
   paths = ["apps/web/tests/screenshots/**", "apps/web/tests/visual.config.*"]
   description = "Is each new image what the page should look like?"
   ```

2. Add a workflow that compares them and keeps the differences:

   ```yaml
   name: Visual
   on: pull_request
   jobs:
     compare:
       if: contains(slath.affected.classes, 'ui')
       runs-on: linux
       steps:
         - uses: actions/checkout@v7
         - run: make -C apps/web visual-test
         - uses: actions/upload-artifact@v7
           if: failure()
           with:
             name: differences
             path: apps/web/tests/differences.png
   ```

   One picture with all differences is best: the run's page shows it, so
   nobody has to download anything.

3. In the rule for the branch, under **Settings → Branch protection**:

   | Field | Write |
   | --- | --- |
   | **Required status checks** | `ci/Visual/compare by slath when ui` |
   | **Path classes that need certain approvers** | `visual-baselines by alice, acme/design` |

- **Nobody approves their own images,** and approvals of bots don't count.
  Under the one-maintainer policy, your own review counts once you have
  viewed every file.
- **`by slath` counts only what Slath's own CI saw,** not a check of the same
  name that somebody reported.
- **Taking the job out of the workflow needs a maintainer:** workflows and
  `.slath/` are [sensitive paths](../user/bots.md#sensitive-paths). What the
  job runs is a file like any other, here the `Makefile` and the tests. Add
  them to the class, too, if nobody should weaken them unnoticed.

## If it doesn't start

- **Waiting for approval:** nobody with write access has vouched for the
  code. Read the changes, then select **Approve and run**. The code still
  gets no secrets ([whose code runs where](security.md)).
- **Needs a trusted run:** its runners take no code from outside. Someone
  with write access can
  [run it as trusted](security.md#running-code-from-outside-as-trusted) after a
  review.
- **Waiting for a runner:** see
  [A job doesn't start](runner-operation.md#a-job-doesnt-start).

## Files that jobs keep

What a job uploads with
[`actions/upload-artifact`](features.md#actionsupload-artifact) is on the
run's page. If it's a single PNG or JPEG file, the page shows it. Several
files are one archive to download. Artifacts are kept for 30 days, or for
less if the workflow says so; runs and logs for 90. The admin of the server
can [change that](server.md#settings).

## From the API

| To | Send |
| --- | --- |
| List runs | `GET …/runs` |
| Start a workflow | `POST …/runs` |
| Read a run with its jobs | `GET …/runs/<number>` |
| Run it again | `POST …/runs/<number>/rerun` with `{"jobs": "failed"}` or `"all"` |
| Cancel it | `POST …/runs/<number>/cancel` |
| Approve it | `POST …/runs/<number>/approve` |
| Run a reviewed merge request as trusted | `POST …/merge-requests/<number>/run-trusted` with `{"expected_head_oid": "<commit>"}` |
| Read a job's log | `GET …/runs/<number>/jobs/<job>/log.txt` |
| Get an artifact | `GET …/runs/<number>/artifacts/<name>` |

The [API reference](../api/openapi.json) has the details.
