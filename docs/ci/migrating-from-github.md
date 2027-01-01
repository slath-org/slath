<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Bringing workflows from GitHub

Slath uses the same workflow syntax as GitHub Actions, so you only have to make
a few changes to most workflows. `slath ci` finds them on your own machine and
can make some of them for you.

> Running workflows comes with the next release. You can check and change
> yours now.

1. Move the files to the folder where Slath looks for them:

   ```sh
   mkdir -p .slath
   git mv .github/workflows .slath/workflows
   ```

   If you want to keep the repository on GitHub as well, leave the files where
   they are and [turn on that folder](features.md) in Slath. Both then use the
   same files. In the commands below, add `.github/workflows` to `lint` and
   `pin`, and `--with-github` to `plan` and `run`.

2. Find out what has to change, and let Slath do what it can:

   ```sh
   slath ci lint
   slath ci lint --fix
   slath ci pin --from https://github.com
   ```

   `--fix` moves `${{ }}` out of scripts, and `pin` replaces the tags of actions
   with commits. Take a look at the changes before you commit them.

3. Copy the actions you use [to your server](actions.md#setting-it-up). You
   don’t need to do this for `actions/checkout`, `actions/cache`,
   `actions/upload-artifact`, and `actions/download-artifact`, because they are
   built into the runner.

4. Change `runs-on` to labels that your [runners](runner-setup.md) have, and
   choose an image for each job. GitHub’s machines come with lots of tools, but
   on your runners, a job only has what’s in its image.

5. Set your secrets and variables under **Settings → CI**. If your jobs sign in
   to another service without a password (`id-token: write`), this service also
   needs [a rule for your server](identities.md#in-the-service).

6. Try it out before you push:

   ```sh
   slath ci plan
   slath ci run
   ```

   `plan` shows you which jobs would start, and
   [`run`](features.md#running-jobs-on-your-own-machine) runs them on your
   machine. Jobs that use actions from step 3 fail there, because a local run
   doesn’t ask your server for them. These only work once you’ve pushed.

## Before and after

Here’s a small workflow as it looks on GitHub:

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

And this is the same workflow on Slath:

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

The image `node:24` already contains Node.js, so you don’t need an action to set
it up. The built-in cache replaces the one in `actions/setup-node`, which only
works on GitHub.

## What to replace

| On GitHub | On Slath |
| --- | --- |
| `runs-on: ubuntu-latest` | A label of your runner, and `container` with an image |
| `actions/setup-node`, `-python`, `-go`, `-java` | An image that contains the tool, or [the action from your server](actions.md#actions-that-set-up-tools) |
| `docker build`, `docker/build-push-action` | [Buildah](runner-configuration.md#building-images-in-a-job), with the same `Dockerfile` |
| `cache` of these actions, `Swatinem/rust-cache` | [`actions/cache`](features.md#actionscache) |
| `pull_request_target`, for example to label merge requests | A [webhook](../user/webhooks.md) or a [bot](../user/bots.md) |
| `workflow_run` | `needs` in a single workflow |
| Reusable workflows (`uses` of a job) | An action in your repository that contains the shared steps |
| `environment` with approvals | A workflow with `workflow_dispatch` that someone starts by hand |
| Actions that are Docker images | The same program in a `run` step, in a job that uses this image |

You’ll find the remaining differences under
[What differs from GitHub](features.md#what-differs-from-github).
`slath ci lint` also reports everything that Slath doesn’t support, together
with the line.

## Letting an agent do it

A coding agent can do all of this for you. The commands work without a server,
print JSON with `--output json`, and fail as long as there’s something left to
do. Ask the agent to repeat them until `slath ci lint` succeeds, and to give you
a list of the places where a person has to decide.
