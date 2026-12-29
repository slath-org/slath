<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# How Slath's CI compares

Slath reads GitHub Actions' workflow syntax and runs it with a runner of
its own. This page shows what that means if you come from GitHub, how the
idea differs from other systems, and why Slath doesn't use an existing
runner.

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

The server never runs anything from a repository, and the runner never
decides whether a change is trusted.

## Compared to GitHub Actions

Most workflows need a few changes, and `slath ci lint` names each of them
with its line.

| | GitHub Actions | Slath |
| --- | --- | --- |
| Place of the files | `.github/workflows/` | `.slath/workflows/`; the other only if a repository turns it on |
| `${{ }}` in scripts | Allowed, with advice to use `env` | An error; use `env` |
| Version of an action | Tag, branch, or commit, or a lockfile | Full commit ID |
| Where actions come from | github.com | Repositories on your instance |
| Checkout, cache, artifacts | Actions that run on Node.js | Part of the runner |
| `pull_request_target`, `workflow_run` | Available, with warnings; the first is blocked in public repositories unless a policy allows it | Not available |
| Changes from forks | No secrets, read-only token, and an approval for people who contribute for the first time | The same, and someone with write access approves each version first, unless the repository lets known contributors start them |
| Signing in to other services | With an identity (OpenID Connect) | [The same](identities.md), but never for code of bots, and `write-all` doesn't include it |
| Token without `permissions` | Depends on the repository's or organization's setting | Reads the code, writes statuses |
| Trying a workflow before you push | With tools of others | [`slath ci plan`](features.md#seeing-what-would-run) and [`slath ci run`](features.md#running-jobs-on-your-own-machine), with the server's own code |
| Machines | Hosted by GitHub, or your own | Your own |
| Default image | Large, with many tools | The one you choose |
| Windows, Kubernetes | Yes | Not yet |
| Reusable workflows, environments | Yes | Not yet |
| Actions that are Docker images | Yes | Not yet |

What you give up is mainly the hosted machines and the direct way to the
actions on github.com: you mirror the ones you use to your instance. In
return, a build needs no outside service, and nobody can change what it
runs by moving a tag.

[Workflow syntax](features.md) lists every key.

## Compared to other systems

These systems differ in their idea more than in single features.

- **Gitea Actions and Forgejo Actions** also read GitHub's syntax and are
  the closest relatives. Gitea can
  [reuse most of GitHub's workflows](https://docs.gitea.com/usage/actions/overview/),
  Forgejo wants to be
  [familiar, not compatible](https://forgejo.org/docs/latest/user/actions/github-actions/).
  Forgejo ignores some keys, such as `permissions`. Slath refuses what it
  doesn't support: a workflow either does what it says or doesn't start.
- **GitLab CI/CD** has a language of its own, with stages that jobs belong
  to, and shares configuration by including files. Its runner chooses among
  many [executors](https://docs.gitlab.com/runner/executors/), from a shell
  to Kubernetes. Slath has two, a container and the machine itself, and
  the server knows which one a runner uses.
- **Woodpecker** usually makes
  [every step a container](https://woodpecker-ci.org/docs/usage/workflow-syntax),
  and a plugin is an image. That's simple and works with any language. In
  Slath, as on GitHub, the steps of a job share one container, so a tool
  installed in one step is there in the next.
- **Jenkins** describes builds in a program (Groovy) and grows by plugins
  in the server. That can express anything, but the server then runs code
  from repositories and plugins. Slath's server reads workflows as data.
- **Dagger and other build tools** describe a build as a program that runs
  the same everywhere. They aren't an alternative to CI but fit inside: a
  step can start them. Those that start containers themselves need an
  engine elsewhere or a runner
  [without containers](security.md#runners-without-containers), since a job
  never gets the socket of the container engine.

## Why Slath has a runner of its own

We first planned to use Gitea Runner, read its source (version 6.2.1), and
decided against it. A good runner for Gitea isn't automatically one for
Slath:

- **Slath has to know how a runner isolates.** Changes from outside may
  only run in containers. Gitea Runner tells the server the names of its
  labels, but not whether a label means a container or the machine itself.
- **Caches must not mix trust.** A change from outside must never prepare a
  cache that a trusted build uses later. The runner's own cache server is
  on by default and doesn't know Slath's levels of trust.
- **Nothing should be patched or fetched on the way.** GitHub's cache and
  artifact actions expect GitHub's services; to use them elsewhere, the
  runner changes their code. It also downloads Node.js unless that's turned
  off. Slath's runner does checkout, cache, and artifacts itself.
- **Both sides change together.** Server and runner share the code that
  reads workflows, so what `slath ci lint` accepts is what runs.

Other runners fit less:

- **Forgejo Runner** shares its origin with Gitea's. It's licensed under
  the GPL, while we want the parts of Slath that run on other machines to
  stay under Apache-2.0.
- **GitHub's runner** is made for GitHub's own service.
- **GitLab Runner** expects GitLab's jobs and scripts, not steps with
  actions.

This has a price. Gitea Runner has years of use behind it, and Slath's has
not. It runs on Linux and macOS only, and a hole in its isolation is
ours to find and fix. To keep it small, it leaves out what the others
support but Slath doesn't need, and GitHub's own tests for expressions run
against it with every change.
