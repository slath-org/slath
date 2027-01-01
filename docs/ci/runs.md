<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# CI runs

This page explains how to start a workflow, find out why it failed, and run it
again.

> Runs come with the next release, which this page describes.

## What a run is

Whenever a push, a merge request, a schedule, or a person starts a workflow,
Slath creates a run. A run belongs to a single commit, so the next push gets a
new one.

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

You’ll find all runs of a repository under **CI runs**, with the ones that
haven’t finished yet at the top. In the menu of an organization, **CI runs**
leads to a page that shows what’s running in all of its repositories right now.

If you want to know what would run before you push, use
[`slath ci plan`](features.md#seeing-what-would-run). You can also run the jobs
on your own machine with
[`slath ci run`](features.md#running-jobs-on-your-own-machine).

## Starting a run by hand

If a workflow has `workflow_dispatch` in its `on`, you can start it without a
push. You need write access for this.

1. Open **CI runs → Run workflow**.
2. Choose the branch or tag, and the workflow.
3. Fill in its inputs, if it has any, and start it.

## Only what a change touches

If your repository contains several [projects](../user/projects.md), a workflow
can ask which of them a change touches. Slath has already compared the change,
so your jobs don’t have to fetch the whole history to find out:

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

These values are available:

| Value | What it is |
|---|---|
| `slath.affected.projects` | The names of the projects with changed files |
| `slath.affected.classes` | The names of the [path classes](../user/review-rules.md#path-classes) with changed files |
| `slath.affected.paths_count` | How many paths are different. A moved file counts twice |
| `slath.affected.known` | Whether there was something to compare with |

For a merge request, Slath compares its whole change, just like for the facts
that it shows. For a push, it compares the commits before and after it, or, if
the branch is new, everything since it left the default branch. In the merge
queue, it compares everything that would land up to this commit.

Projects and classes always come from the default branch, so a merge request
can’t remove itself from one.

Sometimes there’s nothing to compare with, for example for a schedule, a tag,
or a run that you’ve started by hand. The lists then contain all projects and
classes, because it’s better to run a job once too often than to miss
something.

Jobs that are left out this way report `skipped`. If your branch rules require
the check of such a job, you can require it [only for some
projects](../user/checks.md#checks-for-one-part-of-a-repository).

If your build tool knows which targets depend on a change, it can [report them
with its check](../user/checks.md).

## Finding out why a run failed

1. Select the failed check in the merge request, or the run in the list.
2. Select the job that failed. It opens at the step that failed.
3. If you want to show a line to someone else, select its number to get a link
   to it.

![The page of a failed run: build and docs passed, one of the two test jobs failed, and publish was skipped. A diagram shows which job needs which, and bars when each one waited and ran.](images/run-light.webp "A run with a job that failed")

Each job has a bar. It’s thin for the time the job waited for a runner and
thick for the time it ran. A pale part shows how much longer the job will
probably take, based on earlier runs. Point at a bar or tap it to see the exact
times. The page updates by itself while the run is going on.

![A failed job: its two steps with the times on the left, and on the right the log of the step that failed, with the errors marked.](images/failed-job-light.webp "The step that failed")

With **Plain text**, you get the log as a file. Agents and scripts don’t have to
read whole logs: `GET …/commits/<commit>/failed-jobs` returns the failed jobs of
a commit with the last lines of the step that failed. The same information is
available over [MCP](../user/mcp.md).

## Running it again

If a test failed by chance or a secret was wrong, you don’t need a new commit.
There are two buttons on the run’s page:

| | What runs |
| --- | --- |
| **Run failed jobs again** | The jobs that didn’t pass, and those that need them. If a matrix has failed, only the failed combinations run again. All other jobs keep their results, outputs, and artifacts. |
| **Run all again** | Everything |

Both start another attempt of the same run, with the same commit and the same
workflow file, but with the current variables and secrets.

You can still open earlier attempts and their logs. If a check only passed
after another attempt, it says so, and people also see this when they decide
about the merge request. That way, a test that fails now and then doesn’t go
unnoticed.

A run can have up to 20 attempts
([`ci_attempts_per_run`](server.md#settings)).

## Showing that the tests need the change

A new test that passes doesn’t prove much if it would also pass without the
change. Add one more line to a job, and Slath finds out for you:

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

After the job has passed, it runs a second time. This time, it uses the code
from before the merge request, and only the tests are new:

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

The result is a separate check in the merge request:

| The check | What it means |
| --- | --- |
| Succeeded | The tests fail without the change and pass with it |
| Failed | The tests also pass without the change, or they fail with it |
| Skipped | The merge request doesn’t add or change any tests |
| Error | The second run ended without a result, for example because it was cancelled |

If you want to require this, add `ci/Tests/unit without the change or skipped`
to the required checks of the branch.

Slath only sees that the tests fail, but not why. A test also fails if it
doesn’t compile without the change, and all of them fail if the code was
already broken before.

You can also run only the tests that have changed by passing their names to
your script. If there are none, `pytest` runs all tests:

```yaml
- run: pytest -- $TESTS
  env:
    TESTS: ${{ join(slath.changed_tests, ' ') }}
```

As tests, Slath uses the files of the
[path class](../user/review-rules.md#path-classes) `tests`. If your
repository doesn’t have this class, it uses the files that look like tests.

This only works for workflows in `.slath/workflows/`, because GitHub doesn’t
accept files with this key.

## Compare screenshots

Visual tests compare your pages with reference images in the repository. But
whoever changes such an image also decides what’s right, and an agent might do
that just to make a test pass. That’s why a person should approve new reference
images:

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"curve": "basis", "wrappingWidth": 400, "nodeSpacing": 22, "rankSpacing": 36, "padding": 12}}}%%
flowchart LR
    accTitle: What happens when a page looks different
    accDescr: A job compares a page with its reference image. If they’re alike, the check succeeds. If they differ, it fails. If the difference is a mistake, the author corrects the page, and the job runs again. If it’s intended, the author changes the reference image, and a person named in the branch rule has to approve that.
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

1. List the files in `.slath/paths.toml` on the default branch, as
   [path classes](../user/review-rules.md#path-classes). Include the settings
   of the tests with the images, because they decide how much may be
   different:

   ```toml
   [ui]
   paths = ["apps/web/**"]

   [visual-baselines]
   paths = ["apps/web/tests/screenshots/**", "apps/web/tests/visual.config.*"]
   description = "Is each new image what the page should look like?"
   ```

2. Add a workflow that compares the images and keeps the differences:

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

   It’s best to put all differences into a single picture. The run’s page can
   show it then, and nobody has to download anything.

3. Fill in these fields in the rule for the branch, under
   **Settings → Branch protection**:

   | Field | Write |
   | --- | --- |
   | **Required status checks** | `ci/Visual/compare by slath when ui` |
   | **Path classes that need certain approvers** | `visual-baselines by alice, acme/design` |

Nobody can approve their own images, and approvals of bots don’t count. Under
the one-maintainer policy, your own review counts once you’ve viewed every
file.

With `by slath`, only the check of Slath’s own CI counts, and not one with the
same name that somebody else has reported.

Nobody can remove the job from the workflow without a maintainer, because
workflows and `.slath/` are [sensitive paths](../user/bots.md#sensitive-paths).
But the job also runs normal files, here the `Makefile` and the tests. If you
don’t want anyone to weaken those unnoticed, add them to the class as well.

## If a run doesn’t start

The run’s page tells you what it’s waiting for:

- “Waiting for approval” means that the code comes from someone without write
  access or from a bot, and that nobody has approved it yet. Read the changes,
  then select **Approve and run**. The code still doesn’t get any secrets, as
  described in [Security of CI](security.md#whose-code-runs).
- “Needs a trusted run” means that the runners for this job don’t accept code
  from outside. After a review, someone with write access can
  [run it as trusted](security.md#running-code-from-outside-as-trusted).
- “Waiting for a runner” can have several reasons, which are explained under
  [A job doesn’t start](runner-operation.md#a-job-doesnt-start).

## Files that jobs keep

Jobs can upload files with
[`actions/upload-artifact`](features.md#actionsupload-artifact), and you’ll find
them on the run’s page. If an artifact is a single PNG or JPEG file, the page
shows the picture. If it has several files, you can download them as an
archive.

Artifacts are kept for 30 days, unless the workflow asks for less. Runs and
their logs are kept for 90 days. The administrator of the server can
[change this](server.md#settings).

## Using the API

You can do all of this from a script, too. Only people can start, approve, or
trust a run, so a bot’s token isn’t enough for that.

| What you want to do | Request |
| --- | --- |
| List runs | `GET …/runs` |
| Start a workflow | `POST …/runs` |
| Read a run and its jobs | `GET …/runs/<number>` |
| Run it again | `POST …/runs/<number>/rerun` with `{"jobs": "failed"}` or `"all"` |
| Cancel it | `POST …/runs/<number>/cancel` |
| Approve it | `POST …/runs/<number>/approve` |
| Run a reviewed merge request as trusted | `POST …/merge-requests/<number>/run-trusted` with `{"expected_head_oid": "<commit>"}` |
| Read a job’s log | `GET …/runs/<number>/jobs/<job>/log.txt` |
| Download an artifact | `GET …/runs/<number>/artifacts/<name>` |

You’ll find the details in the [API reference](../api/openapi.json).
