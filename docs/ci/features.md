<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Workflow syntax

Workflows are YAML files in `.slath/workflows/`, with the same syntax as GitHub
Actions. This page lists everything that Slath supports. If a workflow contains
anything else, Slath reports an error with its line, so a workflow never does
something different from what it says.

Workflows in `.github/workflows/` don’t run by default, so a repository that
you bring from GitHub doesn’t suddenly start jobs. An admin of the repository
can turn them on with the checkbox **Also run the workflows in
.github/workflows** under **Settings → CI**, or with
`PATCH /api/v1/repos/{ns}/{repo}/ci/settings` and
`{"read_github_workflows": true}`. If both folders contain a file with the same
name, neither of the two runs.

> Slath can check workflows now. Running them comes with the next
> release.

```yaml
name: CI
on:
  push:
    branches: [main]
  pull_request:
jobs:
  test:
    runs-on: linux
    steps:
      - uses: actions/checkout@v6
      - run: make test
```

## Seeing what would run

`slath ci plan` shows you which jobs would start if you pushed your checkout. It
includes changes that you haven’t committed yet, doesn’t run anything, and
doesn’t need a server:

```text
A push to feature: 2 files changed since origin/main

Tests (.slath/workflows/ci.yml)
  ● changes        on linux
  ● test (debian)  on linux, big                         after changes
  ● test (alpine)  on linux, big                         after changes
  ◐ web            depends on needs.changes.outputs.web  after changes
  ○ deploy         its condition doesn't hold            after test

Docs (.slath/workflows/docs.yml): doesn't run, since no file it's for changes

3 jobs would run, 1 may run, 1 won't
```

The symbols mean that a job would run (●), may run (◐), wouldn’t run (○), or
can’t run (✗). The command assumes that every job succeeds, and it marks jobs
that are only there for failures.

To decide this, the command uses the same code as the server. Some things can’t
be known in advance, such as the outputs of other jobs, who is going to push,
and the values of variables. The command names them instead of guessing. If you
want to set the value of a variable, use `--var NAME=VALUE`.

Below a job, you can see its write permissions and the names of the secrets and
variables that it reads.

If you’ve changed the workflows themselves, a second part shows what that means:

```text
What changes in CI since origin/main

~ Tests (.slath/workflows/ci.yml)
  + on schedule: {cron: "0 4 * * *"}
  ~ deploy
      runner: linux → linux, big
      token: contents read → write
      secrets: +DEPLOY_KEY
      changed: steps
```

It lists new and removed jobs and triggers. For each job that has changed, it
shows the runner, the permissions of the token, and the secrets and variables,
before and after your change. Comments and layout are ignored. You can compare
with another branch or commit if you add `--base REVISION`. Merge requests
[show the same](../user/checks.md#changes-in-ci) on their page.

There are some options for special cases:

- For other events, use `--event merge-request` (new commits in an open merge
  request), `--event manual`, or `--tag v1.0`.
- By default, the changed files are the ones that differ from the branch on the
  server, as of your last fetch. A new branch is compared with the point where
  it left the default branch, and a merge request with the point where it left
  its target. If you want to name the files yourself, use `--changed PATH`.
- The command works in checkouts of Git and jj. If it can’t tell which branch
  you’d push, add `--branch`. In a jj workspace without a `.git` directory, you
  also have to name the changed files.
- If the repository is set up to read `.github/workflows` as well, add
  `--with-github`.

The command fails if a workflow contains an error. If you want to use the result
in a script, `--output json` prints it as JSON
([schema](../cli/ci-plan.schema.json)).

## Running jobs on your own machine

`slath ci run` runs the jobs that a push would start in containers on your own
machine, before you commit or push anything:

```sh
slath ci run                        # all that a push of this branch starts
slath ci run ci.yml --job test      # one job, and those it needs
slath ci run --secrets ~/.ci-secrets
```

```text
build  ▸ Run make
build  │ cc -o app main.c
build  ✓ passed after 4.2 s
test   ▸ Run make test
test   │ error: main_test.c:12: expected 3, got 4
test   ✗ failed after 1.9 s: `Run make test` failed with exit code 2

  ✓ build    passed after 4.2 s
  ✗ test     failed after 1.9 s: `Run make test` failed with exit code 2
  ○ publish  skipped: a job before it failed

Didn't pass after 6.2 s
```

The jobs run in the same way as on the server, because the command uses the
server’s code to decide what runs and the runner’s code to run the steps.
Matrices, conditions, outputs, artifacts, and masked secrets all work, and the
command only succeeds if the run would.

Your files are used just as they are at the moment. `actions/checkout` gets them
as a commit on top of your last one, without the files that Git ignores. This
commit is created in a temporary repository, so your files, your index, and your
branches don’t change.

The command never contacts your Slath server, and it only downloads the images
for containers. This means that actions from other repositories don’t work here,
that `github.token` is empty, and that a merge request has the number 1. All
actions that are built into the runner work.

There are a few more things to know:

- Secrets only come from the file that you pass with `--secrets`. It contains
  one `NAME=VALUE` per line, and the command rejects it if other users can read
  it (`chmod 600` fixes that). You can set variables with `--var NAME=VALUE`. If
  a job reads something that doesn’t have a value, the command tells you before
  it starts.
- You can choose the event in the same way as for `slath ci plan`, with
  `--event merge-request`, `--event manual`, or `--tag v1.0`. For a manual
  start, you can also add `--input NAME=VALUE`.
- You need rootless Podman or Docker. Jobs that run at the same time share the
  memory. By default, there’s one job for every 4 GiB, but not more than your
  computer has processors, and you can change that with `--jobs`. With
  `--may-build-images`, jobs can [build
  images](runner-configuration.md#building-images-in-a-job).
- With `--host`, the steps run directly on your machine and not in containers.
  They can do everything that you can, so please only use this for workflows
  that you trust.
- Images with a different C library, such as Alpine, need the program
  `slath-runner`, because it runs in any image. It has to have the same version
  as `slath` and be in your `PATH` or next to `slath`.
- Later jobs can use the artifacts of earlier ones, but they’re deleted at the
  end. If you want to keep them, add `--artifacts DIR`. Caches are stored in
  `~/.cache/slath/ci`, separately for each checkout, and take up to 10 GiB.
- You can cancel the run with **Ctrl+C**. Steps with `if: always()` still get
  the chance to clean up, unless you press it a second time. If the command is
  killed, the next one removes the containers that are left.

For scripts and agents, `--output json` prints a line for each job, each step,
and each line of a log ([schema](../cli/ci-run.schema.json)).

## Checking a workflow

`slath ci lint` checks the workflows in the current directory and doesn’t need
a server. If you want to check others, for example in a repository from GitHub,
pass their files or directories:

```sh
slath ci lint .github/workflows
```

The command shows you where each problem is:

```text
.slath/workflows/ci.yml:8:19: error: `run` can’t contain `${{ }}`, since the value would run as code; put it into `env` and use the variable, such as "$NAME"
  8 |       - run: echo ${{ github.head_ref }}
    |                   ^

1 file: 1 error, 0 warnings
```

It fails if there’s an error, but not if there are only warnings.

`slath ci lint --fix` moves expressions out of your scripts and into variables
in `env`:

```yaml
- env:
    HEAD_REF: ${{ github.head_ref }}
  run: echo ${HEAD_REF}
```

Your script still does the same. The only difference is that characters with a
special meaning in the shell, such as quotes or `$(…)`, are now plain text.
Nothing else in the file changes, but you should still look at the result before
you commit it.

Slath can’t fix every expression this way. Sometimes a variable wouldn’t do the
same, or it could still run as code. This is the case if the expression is the
command itself, or if it’s part of arithmetic or of text for `eval` or
`bash -c`. It also applies to the `script` input of `actions/github-script`.
Slath leaves these places as they are and keeps reporting them, so you can fix
them by hand.

If you want to use the result in a script, `--output json` prints it as JSON
([schema](../cli/ci-lint.schema.json)).

Programs can also use the API if they don’t have `slath`. They can send up to 50
files to `POST /api/v1/repos/<ns>/<repo>/ci/lint` as
`{"files": [{"path": "ci.yml", "content": "on: push\n…"}]}` and get the same
problems back. This works with any token that can read the repository, and
nothing is stored or run. The API also knows the script inputs that the
administrator of the server has added:

```toml
# /etc/slath/slath.toml: inputs that an action runs as a script
[ci.script_inputs]
"acme/run-script" = ["code"]
```

## Pinning actions

`slath ci pin` looks up the commit of every action that’s named with a tag or a
branch, and writes it into your workflows:

```sh
slath ci pin --from https://github.com
```

```yaml
- uses: acme/setup-tool@0123456789abcdef0123456789abcdef01234567 # v4
```

With `--from`, you say where the repositories of the actions are. The command
only asks this server, over HTTPS and without signing in, and it doesn’t
download anything.

You get the commit that the tag points to at the moment. Please look at what it
contains before you trust it.

Built-in actions don’t have to be pinned and stay as they are. If the command
can’t find an action, it leaves it unchanged, tells you its name, and fails.

If you want to use the result in a script, `--output json` prints it as JSON
([schema](../cli/ci-pin.schema.json)).

## Getting more details in the log

Programs and actions can print messages for debugging, such as
`::debug::looking in /opt`. As on GitHub, you only see them in the log if the
variable `ACTIONS_STEP_DEBUG` is `true` when the run starts. Steps then also
have `RUNNER_DEBUG=1` in their environment.

## What differs from GitHub

### Scripts and actions

- Scripts can’t contain expressions. The name of a branch or a title in `${{ }}`
  would become part of the script and could run as code. Pass it through `env`
  instead:

  ```yaml
  - run: echo "$BRANCH"
    env:
      BRANCH: ${{ github.head_ref }}
  ```

  The same applies to the `script` input of `actions/github-script`.
- Actions from other repositories need the full ID of a commit after the `@`,
  because tags and branches can be moved to different code.
  [`slath ci pin`](#pinning-actions) looks up the ID for you. The repository of
  the action has to be [on your own server](actions.md).
- The actions for checkouts, caches, and artifacts are built into the runner.
  You can write any version after the `@`, and it doesn’t make a difference.
- Actions in JavaScript need Node.js in the job, either from its image or from
  an earlier step, because the runner doesn’t come with it.
- All actions are fetched before the first step, so if one is missing, the job
  ends before it has done anything. The only exceptions are actions that are
  used by an action in your own repository. They’re fetched when it’s their
  turn.
- Actions can’t run anything before the first step. Slath rejects an action with
  a `pre` program, because the action would do less than it says.

### Events and trust

- Merge requests use the event `pull_request`. You can also write
  `merge_request`, which means the same.
- A merge request runs its own newest commit, not a test merge with the target.
  `github.sha` is a commit that you can check out, and `github.ref` is
  `refs/merge-requests/<number>/head`.
- With a merge queue, the event `merge_group` tests exactly what’s going to
  land. `github.sha` is the commit that the branch will point to, and
  `github.ref` is `refs/merge-requests/<number>/queued`. If a workflow has a
  required check, it needs this event as well:
  `on: [pull_request, merge_group]`.
- If a push and a merge request run the same check on the same commit, the worse
  result counts.
- Schedules run on the default branch. No new run starts while the last
  scheduled run of the same workflow is still going. If the server was off,
  everything that was due starts once. `github.actor` is empty in these runs.
- Starting a workflow by hand doesn’t mean that you vouch for its code. If the
  branch was pushed by a bot, the run waits for an approval.
- The same applies to buttons such as “Update branch”. The run is only trusted
  if the last person who pushed the branch may write to the repository.
  Otherwise, it gets no secrets and needs an approval.
- Trusted runs never share a `concurrency` group with code from outside, so
  nobody can cancel your deployment by using the name of its group in a fork.

### YAML

- Slath reads YAML strictly. It’s an error if a key appears twice, or if a file
  uses merge keys (`<<`) or tags (`!!str`). `on`, `yes`, and `no` are text.
- Values stay as you’ve written them. `1.10` in `env` or `with` is the text
  `1.10`. In a matrix, it’s the number 1.1, and Slath warns you about it.
- It’s an error if an `if` contains text around `${{ }}`, because such a
  condition is always true.

## Keys

<!-- The rest is generated: SLATH_UPDATE_SNAPSHOTS=1 cargo test -p slath-workflow -->

### `workflow`

| Key | Meaning |
| --- | --- |
| `name` | The name shown for its runs; the file’s name if missing |
| `run-name` | A name for each run, with expressions |
| `on` | What starts it |
| `env` | Variables for every step of every job |
| `defaults` | Settings for every script |
| `permissions` | What the token of every job may do |
| `concurrency` | Which runs can’t run at the same time |
| `jobs` | The jobs, by ID |

### `on`

| Key | Meaning |
| --- | --- |
| `push` | A branch or tag was pushed |
| `pull_request` | A merge request was opened or changed |
| `merge_request` | The same as `pull_request` |
| `merge_group` | A change in the merge queue is tested, as the commit that lands |
| `workflow_dispatch` | Someone starts it by hand |
| `schedule` | At fixed times |

Not supported:

- `pull_request_target`: it would run a stranger’s changes with this repository’s secrets; use `pull_request`
- `workflow_run`: it would give a stranger’s run a way to this repository’s secrets; put the jobs into one workflow and connect them with `needs`

### `on.push`

| Key | Meaning |
| --- | --- |
| `branches` | Only these branches |
| `branches-ignore` | All but these branches |
| `tags` | Only these tags |
| `tags-ignore` | All but these tags |
| `paths` | Only if one of these files changed |
| `paths-ignore` | Unless only these files changed |

### `on.pull_request`

| Key | Meaning |
| --- | --- |
| `types` | `opened`, `synchronize`, `reopened` (these three if it’s missing), `ready_for_review`, `closed` |
| `branches` | Only into these branches |
| `branches-ignore` | Into all but these branches |
| `paths` | Only if one of these files changed |
| `paths-ignore` | Unless only these files changed |

### `on.merge_group`

| Key | Meaning |
| --- | --- |
| `types` | Only `checks_requested`, which is also the default |
| `branches` | Only into these branches |
| `branches-ignore` | Into all but these branches |

### `on.workflow_dispatch`

| Key | Meaning |
| --- | --- |
| `inputs` | What the form asks for, by name |

### `on.workflow_dispatch.inputs.<name>`

| Key | Meaning |
| --- | --- |
| `type` | `string` (the default), `boolean`, `number`, `choice` |
| `description` | The label in the form |
| `required` | Whether it must be filled in |
| `default` | The value if nothing is given |
| `options` | The values of a `choice` |

Not supported:

- `deprecationMessage`: it has no meaning for a form

### `on.schedule[*]`

| Key | Meaning |
| --- | --- |
| `cron` | Minute, hour, day, month, weekday; in UTC, at most every 5 minutes |

Not supported:

- `timezone`: schedules are in UTC

### `permissions`

| Key | Meaning |
| --- | --- |
| `contents` | Commits, branches, tags, and releases; `read` without `permissions` |
| `statuses` | Statuses of commits; `write` without `permissions` |
| `issues` | Issues |
| `pull-requests` | Merge requests |
| `merge-requests` | The same as `pull-requests` |
| `id-token` | `write` lets the job sign in to other services; `write-all` doesn’t include it |

Not supported:

- `checks`: use `statuses`
- `packages`: Slath has no packages
- `pages`: Slath has no pages
- `deployments`: Slath has no deployments
- `actions`: a job can’t control runs
- `attestations`: attestations come later
- `discussions`: Slath has no discussions
- `security-events`: Slath takes no security reports from jobs

### `concurrency`

| Key | Meaning |
| --- | --- |
| `group` | Of those with the same name, one runs and one waits; case doesn’t matter |
| `cancel-in-progress` | Whether a new one stops the one that runs |

Not supported:

- `queue`: one waits; a longer queue comes later

### `defaults`

| Key | Meaning |
| --- | --- |
| `run` | `shell` and `working-directory` of every script |

### `defaults.run`

| Key | Meaning |
| --- | --- |
| `shell` | `bash` or `sh` |
| `working-directory` | Where scripts run |

### `jobs.<job>`

| Key | Meaning |
| --- | --- |
| `name` | The name shown for it, up to 200 characters; its ID if missing |
| `runs-on` | The labels a runner must have |
| `needs` | The jobs to wait for |
| `if` | Whether it runs |
| `strategy` | Runs it several times with different values |
| `container` | The image its steps run in |
| `services` | Containers that run beside it, by name |
| `env` | Variables for every step |
| `defaults` | Settings for its scripts |
| `permissions` | What its token may do |
| `concurrency` | Which jobs can’t run at the same time |
| `outputs` | Values for the jobs that need this one |
| `timeout-minutes` | When to stop it |
| `continue-on-error` | Whether the run may succeed although this job fails |
| `fails-without-change` | Only in Slath: whether it also runs without the change of a merge request, with only its tests, and has to fail there |
| `steps` | What it does, in this order |

Not supported:

- `environment`: environments and their protection rules come later
- `uses`: reusable workflows come later; use a local action (`uses: ./path` in a step)
- `with`: it belongs to reusable workflows, which come later
- `secrets`: it belongs to reusable workflows, which come later

### `jobs.<job>.strategy`

| Key | Meaning |
| --- | --- |
| `matrix` | Lists of values by name; `include` and `exclude` add and remove combinations |
| `fail-fast` | Whether one failure cancels the others; `true` if missing |
| `max-parallel` | How many run at the same time |

### `jobs.<job>.container`

| Key | Meaning |
| --- | --- |
| `image` | The image |
| `env` | Variables inside it |

Not supported:

- `credentials`: sign-in to registries comes later
- `ports`: a job can’t reach the machine it runs on
- `volumes`: a job can’t reach the machine it runs on
- `options`: a job can’t reach the machine it runs on

### `jobs.<job>.services.<name>`

| Key | Meaning |
| --- | --- |
| `image` | The image |
| `env` | Variables inside it |
| `ports` | Ports the job reaches at `localhost`, such as `5432:5432` |
| `options` | Only `--health-cmd`, `--health-interval`, `--health-timeout`, `--health-retries`, and `--health-start-period` |

Not supported:

- `credentials`: sign-in to registries comes later
- `volumes`: a job can’t reach the machine it runs on

### `jobs.<job>.steps[*]`

| Key | Meaning |
| --- | --- |
| `id` | The name other steps use for its outputs |
| `name` | The name shown for it |
| `if` | Whether it runs |
| `run` | A script; without expressions, which belong in `env` |
| `shell` | `bash` (the default, or `sh` if the image has no Bash) or `sh` |
| `working-directory` | Where the script runs |
| `uses` | An action: built in, `./path`, or `owner/repo@commit` |
| `with` | The inputs of the action |
| `env` | Variables for this step |
| `continue-on-error` | Whether the job goes on if the step fails |
| `timeout-minutes` | When to stop it |

## Built-in actions

### `actions/checkout`

| Key | Meaning |
| --- | --- |
| `repository` | `namespace/name`; this repository if missing |
| `ref` | The branch, tag, or commit; the run’s commit if missing |
| `path` | Where to put it in the workspace |
| `fetch-depth` | How many commits of history; 1 if missing, 0 for all |
| `fetch-tags` | Whether to fetch tags |
| `persist-credentials` | Whether later steps can push; `false` if missing |

Not supported:

- `token`: it always uses the job’s token
- `ssh-key`: it always uses the job’s token
- `submodules`: fetch them in a step of their own
- `lfs`: fetch them in a step of their own

### `actions/cache`

| Key | Meaning |
| --- | --- |
| `path` | The files and directories, one per line |
| `key` | The name of the entry |
| `restore-keys` | Beginnings of other names to take instead, one per line |
| `fail-on-cache-miss` | Whether a missing entry is an error |
| `lookup-only` | Only look whether there’s an entry |

### `actions/cache/restore`

| Key | Meaning |
| --- | --- |
| `path` | The files and directories, one per line |
| `key` | The name of the entry |
| `restore-keys` | Beginnings of other names to take instead, one per line |
| `fail-on-cache-miss` | Whether a missing entry is an error |
| `lookup-only` | Only look whether there’s an entry |

### `actions/cache/save`

| Key | Meaning |
| --- | --- |
| `path` | The files and directories, one per line |
| `key` | The name of the entry |

### `actions/upload-artifact`

| Key | Meaning |
| --- | --- |
| `name` | Its name; `artifact` if missing |
| `path` | The files and directories, one per line |
| `if-no-files-found` | `warn` (the default), `error`, or `ignore` |
| `retention-days` | How long to keep it |
| `overwrite` | Whether to replace one of the same name |
| `include-hidden-files` | Whether to take files such as `.env` |

Not supported:

- `compression-level`: the runner chooses it

### `actions/download-artifact`

| Key | Meaning |
| --- | --- |
| `name` | Its name; all of the run if missing |
| `pattern` | Only those with a matching name |
| `path` | Where to put it in the workspace |
| `merge-multiple` | Whether to put all into one directory |

Not supported:

- `run-id`: it takes artifacts only from its own run
- `repository`: it takes artifacts only from its own run
- `github-token`: it always uses the job’s token

## Actions of repositories

An action is a directory with an `action.yml`, either in the same repository or in another one. Its steps work like those of a job and follow the same rules, but they can only use the secrets and variables that a workflow passes to them as inputs. Slath only uses `inputs`, `outputs`, and `runs`. Everything else in the file is there for people.

### `runs`

| Key | Meaning |
| --- | --- |
| `using` | `composite`, or `node` with a version, such as `node24` |
| `steps` | With `composite`: steps like those of a job |
| `main` | With `node`: the program |
| `post` | With `node`: a program after the last step of the job |
| `post-if` | Whether `post` runs |

Not supported:

- `pre`: nothing of an action runs before the first step
- `pre-if`: nothing of an action runs before the first step
- `image`: actions that run as an image aren’t supported
- `args`: actions that run as an image aren’t supported
- `entrypoint`: actions that run as an image aren’t supported
- `env`: actions that run as an image aren’t supported

## Expressions

What you can use in `${{ }}` depends on where it is. `slath` has the same values as `github`, and three more:

- `slath.affected` tells you what a change touches. It contains the lists `projects` and `classes`, the number `paths_count`, and `known`. If there’s nothing to compare with, `known` is `false`, and the lists contain all projects and path classes.
- `slath.changed_tests` lists the paths of the test files that a merge request adds or changes. These are the files of the path class `tests`, or, if the repository doesn’t have this class, the files that look like tests.
- `slath.without_change` is `true` while a job runs without the change of its merge request, and `false` otherwise.

| Place | Contexts |
| --- | --- |
| `run-name`, `concurrency`, `defaults` | `github`, `slath`, `inputs`, `vars` |
| `env` of the workflow | `github`, `slath`, `inputs`, `vars`, `secrets` |
| `if` of a job | `github`, `slath`, `inputs`, `vars`, `needs` |
| `strategy` | `github`, `slath`, `inputs`, `vars`, `needs` |
| Other settings of a job | `github`, `slath`, `inputs`, `vars`, `needs`, `strategy`, `matrix` |
| `env` of a job or container | `github`, `slath`, `inputs`, `vars`, `needs`, `strategy`, `matrix`, `secrets` |
| Steps and the `outputs` of a job | `github`, `slath`, `inputs`, `vars`, `needs`, `strategy`, `matrix`, `secrets`, `env`, `job`, `runner`, `steps` |
| Steps and `outputs` in an `action.yml` | `github`, `slath`, `inputs`, `strategy`, `matrix`, `env`, `job`, `runner`, `steps` |
| `default` of an input there | `github`, `slath`, `strategy`, `matrix`, `job`, `runner` |

The `if` of a step can use the same contexts as the step, except for `secrets`.

These functions work everywhere: `case`, `contains`, `startsWith`, `endsWith`, `format`, `join`, `toJSON`, `fromJSON`. In the `if` of a job or step, you can also use `success`, `failure`, `always`, `cancelled`. `hashFiles` works everywhere in a step.
