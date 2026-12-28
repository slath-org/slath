<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Workflow syntax

Workflows are YAML files in `.slath/workflows/`, written like those of
GitHub Actions. This page lists what Slath reads. Anything else is an
error with its line, so a workflow never runs differently from what it
says.

Workflows in `.github/workflows/` don't run, so that a repository you
bring from GitHub doesn't suddenly start jobs. An admin of the repository
can turn them on with `PATCH /api/v1/repos/{ns}/{repo}/ci/settings` and
`{"read_github_workflows": true}`. If both folders have a file of the same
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

`slath ci plan` shows in your checkout which jobs a push would start. It
counts what you haven't committed yet, runs nothing, and asks no server:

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

- **● runs, ◐ may run, ○ doesn't, ✗ can't.** The answer assumes that every
  job succeeds; a job that's there for failures says so.
- The code that decides is the server's own. What nobody can know yet is
  named instead of guessed: the outputs of other jobs, who pushes, and
  variables. Give a variable's value with `--var NAME=VALUE`.
- Below a job you see what else it gets: permissions to write, and the
  names of the secrets and variables it reads.
- **If the workflows themselves change**, a second part says what: new and
  removed jobs and triggers, and for each changed job its runner, what its
  token may do, and the secrets and variables it reads, before and after.
  Comments and layout don't count. `--base REVISION` compares with another
  branch or commit. The page of a merge request
  [shows the same](../user/merge-requests.md#changes-in-ci).
- For other events, use `--event merge-request` (new commits in an open
  one), `--event manual`, or `--tag v1.0`.
- **The files that change** are those that differ from the branch on the
  server, as you last fetched it. A new branch is compared with the place
  where it left the default branch, and a merge request with where it left
  its target. `--changed PATH` names them instead.
- It works in checkouts of Git and jj. If it can't tell which branch you'd
  push, name it with `--branch`. In a jj workspace without a `.git`
  directory, name the changed files too.
- If the repository is set to read `.github/workflows` as well, add
  `--with-github`.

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

The command fails if a workflow has an error. `--output json` prints the
same for tools ([schema](../cli/ci-plan.schema.json)).

## Running jobs on your own machine

`slath ci run` runs the jobs that a push would start, in containers on your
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

- **It does the same as the server.** What runs is decided by the server's
  own code, and the steps are run by that of the runner. So matrices,
  conditions, outputs, artifacts, and masked secrets work, too. The command
  succeeds only if the run would.
- **Your files are as they are now.** `actions/checkout` gets them as a
  commit on top of your last one, without those that Git ignores. That
  commit is in a temporary repository: neither your files, your index, nor
  your branches change.
- **Nobody is asked.** The command doesn't contact your Slath server; the
  only thing it fetches is images for containers. So actions of other
  repositories can't run here, `github.token` is empty, and a merge request
  has the number 1. The actions that come with the runner all work.
- **Secrets** come only from the file that you name, one `NAME=VALUE` on
  each line. It's refused if others can read it (`chmod 600` changes that).
  Give variables with `--var NAME=VALUE`. If a job reads something that has
  no value here, the command says so before it starts.
- **Events:** `--event merge-request`, `--event manual` with
  `--input NAME=VALUE`, and `--tag v1.0` work as for `slath ci plan`.
- **Containers** need rootless Podman or Docker. With several jobs at once,
  each gets its share of the memory; `--jobs` says how many (one for each
  4 GiB by default). `--may-build-images` lets jobs
  [build images](runner-configuration.md#building-images-in-a-job).
- **Without containers:** `--host` runs the steps on your machine itself.
  They can then do whatever you can, so use it only for workflows that you
  trust.
- **Images with another C library,** such as Alpine, need `slath-runner` in
  the same version on your `PATH` or beside `slath`: it runs in any image.
- **Artifacts** are there for later jobs and then gone. `--artifacts DIR`
  keeps them. **Caches** stay in `~/.cache/slath/ci`, apart for each
  checkout, and up to 10 GiB.
- **Ctrl+C** cancels the run; steps with `if: always()` still clean up. A
  second one ends everything at once. If the command is killed, the next one
  removes what's left of its containers.

For tools and agents, `--output json` prints a line for each job, step, and
line of a log ([schema](../cli/ci-run.schema.json)).

## Checking a workflow

`slath ci lint` checks the workflows of the current directory, without a
server. Name files or directories to check others, such as those a
repository brings from GitHub:

```sh
slath ci lint .github/workflows
```

Each problem comes with its place in the file:

```text
.slath/workflows/ci.yml:8:21: error: `run` can't contain `${{ }}`, since the value would run as code; put it into `env` and use the variable, such as "$NAME"
  8 |       - run: echo ${{ github.head_ref }}
    |                   ^

1 file: 1 error, 0 warnings
```

The command fails if there's an error, but not for warnings.

`slath ci lint --fix` moves the expressions out of scripts for you, into
variables in `env`:

```yaml
- env:
    HEAD_REF: ${{ github.head_ref }}
  run: echo ${HEAD_REF}
```

- The script does the same as before, except that characters which mean
  something to the shell, such as quotes or `$(…)`, are now plain text.
- An expression stays, with its error, where a variable wouldn't do the
  same or could still run as code: as the command itself, in arithmetic,
  or in text for `eval` or `bash -c`. So does the `script` input of
  `actions/github-script`. Those need a person.
- Nothing else in the file changes. Look at the difference before you
  commit it.

`--output json` prints the same for tools
([schema](../cli/ci-lint.schema.json)).

Without `slath` at hand, a program can send up to 50 files to
`POST /api/v1/repos/<ns>/<repo>/ci/lint` as
`{"files": [{"path": "ci.yml", "content": "on: push\n…"}]}` and gets the
same problems back. Any token that can read the repository works, and
nothing is stored or run. This also counts the script inputs that the
instance's administrator added:

```toml
# /etc/slath/slath.toml: inputs that an action runs as a script
[ci.script_inputs]
"acme/run-script" = ["code"]
```

## Pinning actions

`slath ci pin` looks up the commit of every action that names a tag or a
branch, and writes it into your workflows:

```sh
slath ci pin --from https://github.com
```

```yaml
- uses: acme/setup-tool@0123456789abcdef0123456789abcdef01234567 # v4
```

- `--from` says where the actions' repositories are. Only this server is
  asked, over HTTPS and without signing in, and nothing is downloaded.
- The commit is the one the tag points to now. Look at what it contains
  before you trust it.
- The built-in actions need no pin and stay as they are. An action that
  isn't found stays too, and the command fails and names it.

`--output json` prints the same for tools
([schema](../cli/ci-pin.schema.json)).

## Looking for a mistake

Programs and actions can print lines for this, such as
`::debug::looking in /opt`. They are only in the log if the variable
`ACTIONS_STEP_DEBUG` is `true` when the run starts, as on GitHub. Steps then
also find `RUNNER_DEBUG=1` in their environment.

## What differs from GitHub

- **Scripts can't contain expressions.** A branch's name or a title in
  `${{ }}` would become part of the script and could run as code. Pass it
  through `env`:

  ```yaml
  - run: echo "$BRANCH"
    env:
      BRANCH: ${{ github.head_ref }}
  ```

  The same goes for the `script` input of `actions/github-script`.
- **Actions are pinned.** An action from another repository needs its full
  commit ID after `@`, since a tag or branch can be moved to other code.
  [`slath ci pin`](#pinning-actions) looks it up. Its repository has to be
  [on your own server](actions.md).
- **Some actions are built in.** The runner brings its own checkout,
  cache, and artifact actions. Any version after `@` works and changes
  nothing.
- **Actions in JavaScript need Node.js in the job**, from its image or an
  earlier step. The runner brings none.
- **Actions are fetched before the first step**, so a missing one ends the
  job before it has done anything. Only those that an action in your own
  repository names are fetched when it's their turn.
- **Nothing of an action runs before the first step.** One that has a `pre`
  program is refused, since it would do less than it says.
- **Schedules run the default branch**, and start nothing while the last
  scheduled run of the same workflow hasn't finished. If the server was
  off, what was due starts once. `github.actor` is empty.
- **Trusted and external runs never share a `concurrency` group**, so a
  fork can't cancel your deployment by naming its group.
- **Whoever starts a workflow by hand doesn't vouch for the code.** On a
  branch that a bot pushed, the run waits for approval.
- **Merge requests are `pull_request`.** `merge_request` means the same.
- **A merge request runs its own newest commit**, not a test merge with
  the target. `github.sha` is a commit you can check out, and
  `github.ref` is `refs/merge-requests/<number>/head`.
- **`merge_group` tests what lands.** With a merge queue, `github.sha` is
  the very commit that the branch then points to, and `github.ref` is
  `refs/merge-requests/<number>/queued`. A workflow that has a required
  check needs this event, too: `on: [pull_request, merge_group]`.
- **A click doesn't vouch for code.** After "Update branch" and the like,
  a run is trusted only if whoever last pushed the branch may write to
  the repository. Runs for anyone else get no secrets and need approval.
- **Of a push and a merge request, the worse result counts** if both run
  the same check on the same commit.
- **YAML is read strictly.** A key given twice, a merge key (`<<`), and a
  tag (`!!str`) are errors. `on`, `yes`, and `no` are text.
- **Values stay as written.** `1.10` in `env` or `with` is the text
  `1.10`. In a matrix it's the number 1.1, and Slath warns about it.
- **Text around `${{ }}` in an `if` is an error**, because such a
  condition is always true.

## Keys

<!-- The rest is generated: SLATH_UPDATE_SNAPSHOTS=1 cargo test -p slath-workflow -->

### `workflow`

| Key | Meaning |
| --- | --- |
| `name` | The name shown for its runs; the file's name if missing |
| `run-name` | A name for each run, with expressions |
| `on` | What starts it |
| `env` | Variables for every step of every job |
| `defaults` | Settings for every script |
| `permissions` | What the token of every job may do |
| `concurrency` | Which runs can't run at the same time |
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

- `pull_request_target`: it would run a stranger's changes with this repository's secrets; use `pull_request`
- `workflow_run`: it would give a stranger's run a way to this repository's secrets; put the jobs into one workflow and connect them with `needs`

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
| `types` | `opened`, `synchronize`, `reopened` (these three if it's missing), `ready_for_review`, `closed` |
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
| `contents` | Commits, branches, tags, and releases; `read` if missing |
| `statuses` | Statuses of commits; `write` if missing |
| `issues` | Issues |
| `pull-requests` | Merge requests |
| `merge-requests` | The same as `pull-requests` |
| `id-token` | `write` lets the job sign in to other services; `write-all` doesn't include it |

Not supported:

- `checks`: use `statuses`
- `packages`: Slath has no packages
- `pages`: Slath has no pages
- `deployments`: Slath has no deployments
- `actions`: a job can't control runs
- `attestations`: attestations come later
- `discussions`: Slath has no discussions
- `security-events`: Slath takes no security reports from jobs

### `concurrency`

| Key | Meaning |
| --- | --- |
| `group` | Of those with the same name, one runs and one waits; case doesn't matter |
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
| `concurrency` | Which jobs can't run at the same time |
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
- `ports`: a job can't reach the machine it runs on
- `volumes`: a job can't reach the machine it runs on
- `options`: a job can't reach the machine it runs on

### `jobs.<job>.services.<name>`

| Key | Meaning |
| --- | --- |
| `image` | The image |
| `env` | Variables inside it |
| `ports` | Ports the job reaches at `localhost`, such as `5432:5432` |
| `options` | Only `--health-cmd`, `--health-interval`, `--health-timeout`, `--health-retries`, and `--health-start-period` |

Not supported:

- `credentials`: sign-in to registries comes later
- `volumes`: a job can't reach the machine it runs on

### `jobs.<job>.steps[*]`

| Key | Meaning |
| --- | --- |
| `id` | The name other steps use for its outputs |
| `name` | The name shown for it |
| `if` | Whether it runs |
| `run` | A script; without expressions, which belong in `env` |
| `shell` | `bash` (the default) or `sh` |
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
| `ref` | The branch, tag, or commit; the run's commit if missing |
| `path` | Where to put it in the workspace |
| `fetch-depth` | How many commits of history; 1 if missing, 0 for all |
| `fetch-tags` | Whether to fetch tags |
| `persist-credentials` | Whether later steps can push; `false` if missing |

Not supported:

- `token`: it always uses the job's token
- `ssh-key`: it always uses the job's token
- `submodules`: fetch them in a step of their own
- `lfs`: fetch them in a step of their own

### `actions/cache`

| Key | Meaning |
| --- | --- |
| `path` | The files and directories, one per line |
| `key` | The name of the entry |
| `restore-keys` | Beginnings of other names to take instead, one per line |
| `fail-on-cache-miss` | Whether a missing entry is an error |
| `lookup-only` | Only look whether there's an entry |

### `actions/cache/restore`

| Key | Meaning |
| --- | --- |
| `path` | The files and directories, one per line |
| `key` | The name of the entry |
| `restore-keys` | Beginnings of other names to take instead, one per line |
| `fail-on-cache-miss` | Whether a missing entry is an error |
| `lookup-only` | Only look whether there's an entry |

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
- `github-token`: it always uses the job's token

## Actions of repositories

An action is a directory with an `action.yml`, in the same repository or another one. Its steps are those of a job, with the same rules, but see secrets and variables only if a workflow passes them as inputs. What such a file says besides `inputs`, `outputs`, and `runs` is for people.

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
- `image`: actions that run as an image aren't supported
- `args`: actions that run as an image aren't supported
- `entrypoint`: actions that run as an image aren't supported
- `env`: actions that run as an image aren't supported

## Expressions

What `${{ }}` can use depends on its place. `slath` holds the same as `github`, and three values of its own:

- `slath.affected`: what a change touches, compared by Slath: `projects` and `classes` (lists of names), `paths_count`, and `known`. If there's nothing to compare with, `known` is `false`, and the lists have all projects and path classes.
- `slath.changed_tests`: the paths of the test files that a merge request adds or changes, as a list. Tests are the files of the path class `tests` if the repository has one, or else those that look like tests.
- `slath.without_change`: `true` while a job runs without the change of its merge request, otherwise `false`.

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

The `if` of a step can use the contexts of a step except `secrets`.

These functions work everywhere: `case`, `contains`, `startsWith`, `endsWith`, `format`, `join`, `toJSON`, `fromJSON`. The `if` of a job or step also has `success`, `failure`, `always`, `cancelled`, and everything in a step has `hashFiles`.
