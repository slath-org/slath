<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Bringing workflows from GitHub

Slath reads the syntax of GitHub Actions. Most workflows need a few changes
that `slath ci` finds, and partly makes, on your own machine.

> Running workflows comes with the next release. You can check and change
> yours now.

1. Move the files to the folder that Slath reads:

   ```sh
   git mv .github/workflows .slath/workflows
   ```

   If the repository stays on GitHub, too, leave them there and
   [turn on that folder](features.md). Then one file serves both.

2. See what has to change, and let Slath do what it can:

   ```sh
   slath ci lint
   slath ci lint --fix
   slath ci pin --from https://github.com
   ```

   `--fix` moves `${{ }}` out of scripts, and `pin` replaces the tags of
   actions with commits. Look at the difference, then commit it.

3. Copy the actions you use [to your server](actions.md#setting-it-up).
   `actions/checkout`, `actions/cache`, `actions/upload-artifact`, and
   `actions/download-artifact` are part of the runner.

4. Name labels in `runs-on` that your [runners](runner-setup.md) have, and
   an image. GitHub's machines bring many tools; yours have what the image
   has.

5. Set secrets and variables under **Settings → CI**. If a service lets your
   jobs in without a password (`id-token: write`), give it
   [a rule for your server](identities.md#in-the-service), too.

6. Try it before you push:

   ```sh
   slath ci plan
   slath ci run
   ```

   `plan` shows which jobs would start, and
   [`run`](features.md#running-jobs-on-your-own-machine) runs them here.

## Before and after

```yaml
# On GitHub
on: [push, pull_request]
jobs:
  test:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v6
      - uses: actions/setup-node@v7
        with: { node-version: 24, cache: npm }
      - run: npm ci && npm test
      - run: echo "Tested ${{ github.head_ref }}"
```

```yaml
# On Slath
on: [push, pull_request]
jobs:
  test:
    runs-on: linux
    container: node:24
    steps:
      - uses: actions/checkout@v6
      - uses: actions/cache@v5
        with:
          path: ~/.npm
          key: npm-${{ hashFiles('package-lock.json') }}
      - run: npm ci && npm test
      - run: echo "Tested $BRANCH"
        env:
          BRANCH: ${{ github.head_ref }}
```

The image `node:24` has Node.js already, so nothing needs to set it up. The
built-in cache takes the place of the one inside `actions/setup-node`,
which only works on GitHub.

## What to replace

| On GitHub | On Slath |
| --- | --- |
| `runs-on: ubuntu-latest` | A label of your runner, and `container` with an image |
| `actions/setup-node`, `-python`, `-go`, `-java` | An image that has the tool, or [the action from your server](actions.md#actions-that-set-up-tools) |
| `docker build`, `docker/build-push-action` | [Buildah](runner-configuration.md#building-images-in-a-job), with the same `Dockerfile` |
| `cache` of these actions, `Swatinem/rust-cache` | [`actions/cache`](features.md#actionscache) |
| `pull_request_target`, for example to label merge requests | A [webhook](../user/webhooks.md) or a [bot](../user/bots.md) |
| `workflow_run` | `needs` in one workflow |
| Reusable workflows (`uses` of a job) | An action in your repository with the steps they share |
| `environment` with approvals | A workflow with `workflow_dispatch` that somebody starts |
| Actions that are Docker images | The same program in a `run` step, in a job with that image |

[What differs from GitHub](features.md#what-differs-from-github) has the
rest, and `slath ci lint` names everything that Slath doesn't read, with
its line.

## Agents

A coding agent can do all of this: the commands need no server, print JSON
with `--output json`, and fail as long as something is left to do. Ask it to
run them until `slath ci lint` succeeds, and to list the places where a
person has to decide.
