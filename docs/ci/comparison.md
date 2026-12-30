<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# How Slath's CI compares

Slath uses the workflow syntax of GitHub Actions, but has its own runner. This
page explains what's different if you come from GitHub, how Slath compares to
other CI systems, and why we didn't use an existing runner.

> Running workflows comes with the next release. What this page says about
> the runner describes that release; checking workflows with
> [`slath ci lint`](features.md#checking-a-workflow) works now.

## Who decides what

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"curve": "basis", "wrappingWidth": 400, "nodeSpacing": 22, "rankSpacing": 36, "padding": 12}}}%%
flowchart LR
    accTitle: Who decides what in Slath's CI
    accDescr: The repository holds the workflow; the server reads it, decides whether a change is trusted, plans the jobs, and hands single jobs to a runner; the runner isolates each job in a fresh container and reports back.
    classDef client fill:#6F8F7F14,stroke:#6F8F7F,stroke-width:1.5px,rx:10,ry:10;
    classDef server fill:#4A5E55,stroke:#6F8F7F,stroke-width:1.5px,color:#FFFFFF,rx:10,ry:10;

    Repo("Repository<br/>workflow files"):::client
    Server("Slath<br/>checks the workflow,<br/>decides on trust,<br/>plans the jobs"):::server
    Runner("Slath's runner<br/>on another machine,<br/>isolates each job"):::client
    Job("Job<br/>in a fresh container"):::client

    Repo -->|read as data| Server
    Server -->|one job at a time| Runner
    Runner -->|log and result| Server
    Runner --> Job

    linkStyle default stroke:#6F8F7F,stroke-width:1.5px
```

The server never runs anything from a repository, and the runner never decides
whether a change is trusted.

## Compared to GitHub Actions

Most workflows only need a few changes. `slath ci lint` shows you each of them
with its line.

| | GitHub Actions | Slath |
| --- | --- | --- |
| Folder for workflows | `.github/workflows/` | `.slath/workflows/`. A repository can turn on GitHub's folder, too |
| `${{ }}` in scripts | Allowed, but GitHub recommends `env` | An error, use `env` instead |
| Version of an action | Tag, branch, commit, or a lockfile | Full commit ID |
| Where actions come from | github.com | Repositories on your server |
| Checkout, cache, artifacts | Actions that run on Node.js | Built into the runner |
| `pull_request_target`, `workflow_run` | Available, with warnings. The first is blocked in public repositories unless a policy allows it | Not available |
| Changes from forks | No secrets and a read-only token. People who contribute for the first time need an approval | The same, but someone with write access has to approve each version first, unless the repository lets known contributors start their runs |
| Signing in to other services | With an identity (OpenID Connect) | [The same](identities.md), but never for code of bots, and `write-all` doesn't include it |
| Token without `permissions` | Depends on the settings of the repository or organization | Can read the code and write statuses |
| Trying a workflow before you push | With third-party tools | With [`slath ci plan`](features.md#seeing-what-would-run) and [`slath ci run`](features.md#running-jobs-on-your-own-machine), which use the same code as the server |
| Machines | Hosted by GitHub, or your own | Your own |
| Default image | Large, with many tools | The one you choose |
| Windows, Kubernetes | Yes | Not yet |
| Reusable workflows, environments | Yes | Not yet |
| Actions that are Docker images | Yes | Not yet |

The main things you give up are the hosted machines and direct access to the
actions on github.com, because you have to copy the ones you use to your own
server. In return, your builds don't depend on any outside service, and nobody
can change what they run by moving a tag.

[Workflow syntax](features.md) lists every key that Slath supports.

## Compared to other systems

The biggest differences to other systems are in the ideas behind them, not in
single features.

**Gitea Actions and Forgejo Actions** are the closest relatives, because they
use GitHub's syntax as well. Gitea can [reuse most of GitHub's
workflows](https://docs.gitea.com/usage/actions/overview/), while Forgejo wants
to be [familiar, not
compatible](https://forgejo.org/docs/latest/user/actions/github-actions/).
Forgejo ignores some keys, such as `permissions`. Slath rejects a workflow if
it contains something that Slath doesn't support, so a workflow either does
what it says or doesn't start at all.

**GitLab CI/CD** has its own language, where jobs belong to stages and
configuration is shared by including files. Its runner supports many
[executors](https://docs.gitlab.com/runner/executors/), from a shell to
Kubernetes. Slath only has two, containers and the machine itself, and the
server knows which one a runner uses.

**Woodpecker** usually runs [every step in its own
container](https://woodpecker-ci.org/docs/usage/workflow-syntax), and its
plugins are images. That's simple and works with any language. In Slath, the
steps of a job share one container, just like on GitHub, so a tool that you
install in one step is still there in the next.

**Jenkins** describes builds as programs in Groovy, and you extend it with
plugins that run in the server. This is very flexible, but it also means that
the server runs code from repositories and plugins. Slath's server only reads
workflows as data.

**Dagger and similar build tools** describe a build as a program that runs the
same way everywhere. They don't replace a CI system, but you can start them
from a step. If such a tool starts containers itself, it needs an engine on
another machine or a runner [without
containers](security.md#runners-without-containers), because jobs never get
access to the socket of the container engine.

## Why Slath has its own runner

At first, we planned to use Gitea Runner. After reading its source (version
6.2.1), we decided against it. It's a good runner for Gitea, but Slath needs
some things that it doesn't offer:

- Slath has to know how a runner isolates its jobs, because changes from outside
  may only run in containers. Gitea Runner tells the server the names of its
  labels, but not whether a label stands for a container or for the machine
  itself.
- A change from outside must never be able to prepare a cache that a trusted
  build uses later. Gitea Runner has its own cache server, which is on by
  default and doesn't know about Slath's levels of trust.
- We don't want to patch or download anything while a job runs. GitHub's
  actions for caches and artifacts expect GitHub's services, so Gitea Runner
  has to change their code to make them work. It also downloads Node.js unless
  you turn that off. In Slath, checkout, caches, and artifacts are built into
  the runner.
- The server and the runner should always agree. In Slath, they share the code
  that reads workflows, so a workflow that `slath ci lint` accepts will also
  run.

Other runners were an even worse fit. Forgejo Runner has the same origin as
Gitea Runner, but it's licensed under the GPL, and we want the parts of Slath
that run on other machines to stay under Apache-2.0. GitHub's own runner is
made for GitHub's service, and GitLab Runner expects GitLab's jobs and scripts
instead of steps with actions.

Having our own runner comes at a price. Gitea Runner has been in use for years,
and Slath's runner hasn't. It only runs on Linux and macOS, and if there's a
hole in its isolation, it's up to us to find and fix it. To keep the runner
small, we leave out everything that others support but Slath doesn't need. We
also run GitHub's own tests for expressions against it with every change.
