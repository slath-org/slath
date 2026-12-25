<!-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de> -->
<!-- SPDX-License-Identifier: CC-BY-SA-4.0 -->
# Architecture

This page explains how Slath is built: which processes run where, where
data lives, what happens on a push, and how merge requests follow
changes made with Git and with Jujutsu (jj). The last section compares
Slath with [JJ Server](https://github.com/jj-vcs/jj-server), a newer
open-source project that also stores jj repositories on a server.

## Overview

Slath is one Rust binary, `slath`. `slath serve` runs everything that
needs the database or the repositories: the web UI, the REST API under
`/api/v1`, the MCP endpoint for agents, Git over HTTPS, and the
background workers. Its state lives in two places, PostgreSQL and a
data directory of bare Git repositories, and nowhere else.

In this diagram and the comparison with JJ Server below, the filled
green box is Slath's server, outlined boxes are clients and helpers,
cylinders hold data, and a dashed outline marks something that isn't
built yet or isn't part of Slath. Solid arrows are network connections
and calls; dotted arrows go over a local socket or are only planned.

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"curve": "basis", "wrappingWidth": 400, "nodeSpacing": 22, "rankSpacing": 36, "padding": 12}}}%%
flowchart TB
    accTitle: Processes of a Slath installation
    accDescr: Clients reach slath serve over HTTPS through a reverse proxy or over SSH through sshd; SSH helpers and Git hooks talk to slath serve over a Unix socket; slath serve uses PostgreSQL and the data directory; CI runners on other machines connect over HTTPS.
    classDef client fill:#6F8F7F14,stroke:#6F8F7F,stroke-width:1.5px,rx:10,ry:10;
    classDef server fill:#4A5E55,stroke:#6F8F7F,stroke-width:1.5px,color:#FFFFFF,rx:10,ry:10;
    classDef store fill:#6F8F7F2E,stroke:#6F8F7F,stroke-width:1.5px;
    classDef later fill:#6F8F7F0A,stroke:#6F8F7F,stroke-width:1.5px,stroke-dasharray:5 4,rx:10,ry:10;

    subgraph Clients["Anywhere"]
        direction LR
        Browser("Browser, API client,<br/>or agent (MCP)"):::client
        Tool("git or jj"):::client
        Runner("CI runners elsewhere<br/>next release"):::later
    end

    subgraph Host["Forge host: no untrusted code runs here"]
        Proxy("Reverse proxy<br/>TLS"):::client
        Sshd("sshd"):::client
        Helpers("slath ssh-keys<br/>slath ssh-serve"):::client
        Hooks("slath hook<br/>run by Git"):::client
        Serve("slath serve<br/>UI, API, MCP,<br/>Git over HTTPS, workers"):::server
        Db[("PostgreSQL")]:::store
        Repos[("Data directory<br/>Git repositories")]:::store
    end

    Browser -->|HTTPS| Proxy
    Tool -->|HTTPS| Proxy
    Tool -->|SSH| Sshd
    Runner -.->|HTTPS| Proxy
    Proxy --> Serve
    Sshd --> Helpers
    Helpers -.->|socket| Serve
    Hooks -.->|socket| Serve
    Serve --> Db
    Serve --> Repos

    style Clients fill:#6F8F7F08,stroke:#6F8F7F55,stroke-width:1.5px,rx:12,ry:12
    style Host fill:#6F8F7F08,stroke:#6F8F7F55,stroke-width:1.5px,rx:12,ry:12

    linkStyle default stroke:#6F8F7F,stroke-width:1.5px
```

The dashed box is CI, which comes with the next release; the dotted
arrows from the helpers go over a local Unix socket.

A small installation needs only Slath, PostgreSQL, Git, and OpenSSH.
There is no separate queue, cache, search server, or object store, and
the web UI loads nothing from other sites.

## Processes and trust boundaries

- **`slath serve`** is the only process that holds the database
  credentials, the master key for stored secrets, and write access to the
  repositories. It runs as the service account `slath`.
- **SSH goes through the system's sshd.** sshd asks
  `slath ssh-keys` which account a key belongs to, and runs
  `slath ssh-serve` as the forced command. Both run as a separate login,
  `git`, that can't read the database, the secrets, or the repositories.
  They only talk to `slath serve` over a Unix socket; the server runs Git
  on the connection that `ssh-serve` hands over.
  [Installing](../admin/install.md) explains the two accounts.
- **Git hooks are the same binary.** The repositories' `pre-receive`,
  `proc-receive`, and `post-receive` hooks are links to `slath`, which asks
  `slath serve` over the socket whether a push is allowed. If the server
  can't be reached in time, the push is refused.
- **Git itself is run in one place only**, a hardened runner that passes
  validated arguments, sets a clean environment, and applies time,
  output, and concurrency limits. Nothing on the server runs a shell.
- **CI runs elsewhere.** Workflows will run on separate machines with
  Slath's own runner, a program of its own that connects to Slath over
  HTTPS. Code from a repository never runs on the forge host.

## Where data lives

- **Git is the truth for refs and commits.** Each repository is a bare Git
  repository in the data directory, named by its ID, so renaming or
  moving a repository doesn't touch the disk. Ref updates go through one
  compare-and-swap function, so the server never overwrites a ref that
  moved underneath it.
- **PostgreSQL holds everything else**: accounts, permissions, issues,
  merge requests with their revisions and reviews, the audit log, and the
  job queue the workers take work from. What the database records about
  refs and commits is derived, and `slath fsck --reconcile` rebuilds it
  from the repositories.
- **Slath's own refs are hidden.** Refs under `refs/slath/` keep what a
  merge request needs, such as every revision that was pushed, so review
  history survives force pushes. Clients don't see them and can't push
  to them.
- **Maintenance is Slath's job.** Git's automatic housekeeping is off in
  hosted repositories; Slath schedules it instead
  ([repository maintenance](../admin/repositories.md#maintenance)).

[Backups](../admin/backup.md) take the database and the data directory
together.

## Code layout

The Rust workspace is a modular monolith. Each crate has one job, and
dependencies point one way:

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"curve": "basis", "wrappingWidth": 400, "nodeSpacing": 12, "rankSpacing": 36, "padding": 4}}}%%
flowchart BT
    accTitle: Crates and their dependencies
    accDescr: core depends on nothing; db, git, markup, auth, and ci depend on core; ci and runner-protocol depend on workflow, which depends on nothing; service depends on those five; http depends on service; the slath binary depends on http. Apart from these, runner depends on runner-protocol, and the slath-runner binary on runner.
    classDef io fill:#6F8F7F14,stroke:#6F8F7F,stroke-width:1.5px,rx:10,ry:10;
    classDef pure fill:#6F8F7F2E,stroke:#6F8F7F,stroke-width:1.5px,rx:10,ry:10;
    classDef top fill:#4A5E55,stroke:#6F8F7F,stroke-width:1.5px,color:#FFFFFF,rx:10,ry:10;

    Core("core<br/>no IO"):::pure
    Db("db<br/>PostgreSQL"):::io
    Git("git<br/>runs Git"):::io
    Markup("markup<br/>Markdown"):::io
    Auth("auth<br/>sign-in"):::io
    Ci("ci<br/>runs and jobs"):::io
    Workflow("workflow<br/>no IO"):::pure
    Protocol("runner-protocol<br/>no IO"):::pure
    Service("service<br/>use cases, permissions"):::io
    Http("http<br/>UI, API, MCP, Git"):::io
    App("slath<br/>the server"):::top
    Runner("runner<br/>works on jobs"):::io
    RunnerApp("slath-runner<br/>the CI runner"):::top

    Db --> Core
    Git --> Core
    Markup --> Core
    Auth --> Core
    Ci --> Core
    Ci --> Workflow
    Protocol --> Workflow
    Service --> Db
    Service --> Git
    Service --> Markup
    Service --> Auth
    Service --> Ci
    Http --> Service
    App --> Http
    Runner --> Protocol
    RunnerApp --> Runner

    linkStyle default stroke:#6F8F7F,stroke-width:1.5px
```

An arrow points from a crate to one it depends on. `core` holds IDs,
names, domain types, and the authorization policy, and does no IO. `db`
holds the queries, migrations, and job queue; `git` is the only code
that runs Git; `markup` renders Markdown, highlighting, and diagrams;
`auth` handles passwords, sessions, tokens, OIDC, and passkeys; `ci`
decides what starts a run and what happens to its jobs. `workflow`
reads GitHub Actions' workflow syntax and computes its expressions, and
`runner-protocol` has the messages between the server and a runner, with
the rules for reports that come twice, late, or not at all. `runner`
works on the jobs of CI and goes into a program of its own,
`slath-runner`, for other machines than the server's. These three and the
program are licensed under Apache-2.0 and depend on none of the others.
`http` serves the UI, the API, MCP, Git over HTTPS, and
the socket for the helpers.

- **Authorization happens in `service`.** Every function there takes the
  acting user or token first and checks permissions itself, so the UI,
  the API, MCP, and Git transports can't disagree. A resource someone
  may not see answers "not found", never "forbidden", so its existence
  doesn't leak.
- **The web UI is rendered on the server** from templates, with htmx and
  a few small TypeScript modules for what needs a script. Pages work
  without JavaScript, and everything is embedded in the binary.
- **Configuration** is a TOML file whose keys can be overridden by
  environment variables. Unknown keys are errors, and every limit (sizes,
  timeouts, counts) has its own key.

## A push, step by step

The same steps run for HTTPS and SSH, and for `git push` and
`jj git push`.

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "sequence": {"width": 104, "actorMargin": 20, "mirrorActors": false}}}%%
sequenceDiagram
    accTitle: A push, step by step
    accDescr: slath serve authenticates the push and runs git receive-pack with new objects in quarantine; the pre-receive hook asks slath serve, which checks permissions, branch protection, tag rules, and secrets; if allowed, Git updates the refs, and post-receive lets slath serve record revisions and open or update merge requests.
    autonumber
    participant C as git or jj
    participant S as slath serve
    participant G as receive-pack
    participant H as slath hook
    participant D as PostgreSQL

    C->>S: push
    S->>S: authenticate,<br/>mint a token
    S->>G: run in quarantine
    G->>H: pre-receive
    H->>S: ask over socket
    S->>S: permissions,<br/>protection,<br/>tag rules, secrets
    S-->>H: allow or refuse
    H-->>G: result
    G->>G: keep objects,<br/>update refs
    G->>H: post-receive
    H->>S: new refs
    S->>D: revisions,<br/>merge requests
    S-->>C: links
```

New objects stay in Git's quarantine until every check has passed, so a
refused push, such as one that contains a secret, leaves nothing behind.
Policy lives on the server: no client hook, push option, or client
configuration is needed.

## Git and jj on equal terms

Slath speaks Git's protocol, so jj uses it through its Git backend with
`jj git clone`, `jj git fetch`, and `jj git push`. Slath doesn't run jj or
link jj's library, and keeps no `.jj` state on the server. What makes jj
work well is how merge requests follow changes:

- **A merge request is reviewed change by change.** A change is a record
  that belongs to the merge request, with a version for each push.
  Approvals stay with a change as long as it's only rebased. An equal
  `git patch-id` isn't enough for that, as it ignores whitespace and where
  the lines are, so Slath repeats the rebase with `git merge-tree` and
  compares the files.
- **Changes are recognized by their IDs where commits carry them**: jj's
  `change-id` commit header, or a Gerrit-style `Change-Id` trailer. A
  commit without either gets the ID jj would give it, which Slath
  computes itself. Change IDs are shown in jj's format, so jj users see
  the IDs from `jj log`, and Git users get stable short IDs too.
- **Without a matching ID**, a new commit continues a change with the
  identical patch, or else, marked "inferred", the change `git range-diff`
  pairs it with. Inferred matches never carry approvals. When IDs
  contradict each other, merging waits until someone picks the right
  change.
- **Commits Slath writes carry the change ID** (rebase merges, applied
  suggestions, web edits), so `jj git fetch` shows the same IDs as the
  merge request, and IDs that a `git rebase` dropped come back.
- **No branch of your own is needed.** `jj git push --change` (whose
  `push-…` bookmarks Slath recognizes) and `git push origin
  HEAD:refs/for/main` both open a merge request, and both update the same
  one for the same change.

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"curve": "basis", "wrappingWidth": 400, "nodeSpacing": 22, "rankSpacing": 36, "padding": 12}}}%%
flowchart TB
    accTitle: How a pushed commit joins a change
    accDescr: A change ID that names a change, or the same patch as one change, continues that change, whose approvals stay while it is only rebased; a range-diff pairing keeps it as inferred, without approvals; otherwise the commit starts a new change.
    classDef step fill:#6F8F7F14,stroke:#6F8F7F,stroke-width:1.5px,rx:10,ry:10;
    classDef sure fill:#4A5E55,stroke:#6F8F7F,stroke-width:1.5px,color:#FFFFFF,rx:10,ry:10;
    classDef weak fill:#6F8F7F0A,stroke:#6F8F7F,stroke-width:1.5px,stroke-dasharray:5 4,rx:10,ry:10;

    Commit("A pushed commit"):::step
    Id{"Change ID<br/>names a change?"}:::step
    Patch{"Same patch as<br/>one change?"}:::step
    Range{"range-diff<br/>pairs it?"}:::step
    Same("Same change<br/>approvals stay while<br/>it is only rebased"):::sure
    Inferred("Same change, inferred<br/>no approvals carried"):::weak
    New("New change"):::step

    Commit --> Id
    Id -->|yes| Same
    Id -->|no| Patch
    Patch -->|yes| Same
    Patch -->|no| Range
    Range -->|yes| Inferred
    Range -->|no| New

    linkStyle default stroke:#6F8F7F,stroke-width:1.5px
```

Here the filled green box is the outcome that keeps a change's approvals,
and the dashed one continues the change without them.

Every merge request flow is tested with stacks made by Git, by jj, and by
both, against real Git and jj releases.

## Slath and JJ Server

[JJ Server](https://github.com/jj-vcs/jj-server) keeps a jj repository in
a shared storage service. Commits, trees, file contents, and jj's
operation log live in a database (SQLite, PostgreSQL, or Cloud Spanner)
and an object store, rather than in `.git/` and `.jj/` on one disk. Its
client is upstream jj with remote storage backends plugged in, talking
gRPC, with an optional local cache daemon; virtual checkouts are being
built in the companion project jj-vfs. Many people and coding agents can
then work on one repository at once without cloning it, and the server
merges their concurrent operations without locks. Its README says it is
under active development, with a wire protocol and schemas that still
change without migrations.

The two projects work at different layers. JJ Server replaces where jj
keeps its repository: its server is stateless and scales out, and
storage is whatever database and object store you choose. Slath is a
forge on top of Git repositories, where people and agents review and
merge work, whichever of Git and jj they use. JJ Server is meant to
be adopted alongside existing Git hosts, CI pipelines, and code-review
tools, and Slath is such a Git host:

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"curve": "basis", "wrappingWidth": 400, "nodeSpacing": 22, "rankSpacing": 36, "padding": 12}}}%%
flowchart TB
    accTitle: JJ Server and Slath side by side
    accDescr: JJ Server stores jj repositories for jj clients over gRPC; Slath hosts Git repositories for git and jj over HTTPS or SSH; work moves between them through a local Git clone today, and JJ Server plans a continuous Git sync.
    classDef client fill:#6F8F7F14,stroke:#6F8F7F,stroke-width:1.5px,rx:10,ry:10;
    classDef slath fill:#4A5E55,stroke:#6F8F7F,stroke-width:1.5px,color:#FFFFFF,rx:10,ry:10;
    classDef other fill:#6F8F7F0A,stroke:#6F8F7F,stroke-width:1.5px,stroke-dasharray:5 4,rx:10,ry:10;
    classDef store fill:#6F8F7F2E,stroke:#6F8F7F,stroke-width:1.5px;

    subgraph JjsSide["JJ Server: jj's storage on a server"]
        direction LR
        JjCli("People, agents, sandboxes<br/>jj with server backends"):::client
        JjServer("jj-server<br/>stateless, scales out"):::other
        JjsData[("Database and<br/>object store")]:::store
        JjCli -->|gRPC| JjServer
        JjServer --> JjsData
    end

    subgraph SlathSide["Slath: a Git host"]
        direction LR
        Tools("git and jj<br/>unchanged, full clones"):::client
        Forge("slath serve<br/>review, merge requests,<br/>permissions, CI next"):::slath
        SlathData[("Git repositories<br/>and PostgreSQL")]:::store
        Tools -->|Git| Forge
        Forge --> SlathData
    end

    JjServer <-->|"import and export<br/>through a local Git clone"| Forge
    JjServer <-.->|"continuous Git sync<br/>planned"| Forge

    style JjsSide fill:#6F8F7F08,stroke:#6F8F7F55,stroke-width:1.5px,rx:12,ry:12
    style SlathSide fill:#6F8F7F08,stroke:#6F8F7F55,stroke-width:1.5px,rx:12,ry:12

    linkStyle default stroke:#6F8F7F,stroke-width:1.5px
```

The dashed box is JJ Server's own server, and the dotted arrow its
planned Git sync. Today, work moves between the two
through a local Git clone with `jj server export-git` and
`jj server import-git`.

| | Slath | JJ Server |
| :--- | :--- | :--- |
| What it is | A self-hosted forge: code browser, merge requests and stacked review, issues, bots and agent work, CI next | A storage service for jj repositories; code review, builds, and a web console are planned as separate services |
| Clients | Unchanged `git` and `jj`, over HTTPS or SSH | jj built with JJ Server's backends, or its thin client, over gRPC |
| What the server stores | Bare Git repositories, plus PostgreSQL for the forge's own data | Commits, trees, and jj's operation log in SQLite, PostgreSQL, or Cloud Spanner; file contents on disk, in S3, or in Cloud Storage |
| jj's operation log and working copies | Stay on each machine, as with any Git remote | On the server, shared between machines and workspaces |
| Concurrent writers | Git's ref updates, checked by compare-and-swap, so an update whose ref moved meanwhile is refused rather than overwritten | Lock-free: the server merges concurrent operations, conflicts can be stored |
| Change identity | Slath-owned changes per merge request, recognized by jj's header, `Change-Id` trailers, the ID jj would assign, or content | jj's own change IDs, natively |
| Git users | First-class in the same repository and merge request | Import from and export to Git; a continuous Git bridge is planned |
| Getting a working copy | A Git clone; Slath serves partial clones (`--filter=blob:none` and others) for Git and shallow clones for both tools, which with sparse checkouts keep large repositories small | No Git clone: `jj server clone` opens a repository without copying its history; jj-vfs, in development, mounts trees on demand without downloading untouched files |
| Agents working in parallel | Each agent clones and pushes like a person; a work order hands a bot one task with a short-lived token and limits | Each agent gets its own repository in a shared project, with nothing copied; working-copy snapshots go to the server, so nothing needs pushing |
| Integrating work | Merge requests: review change by change, required approvals and checks, merging on the server; a conflict blocks the merge until it's resolved | The server merges concurrent operations; conflicts are stored in commits, as in jj, and can be resolved later |
| Scale it aims at | One person up to an organization on one host | Organizations and agent fleets, across regions |
| Access control | Users, organizations, teams, roles, branch protection, audit log, scoped and short-lived tokens | Bearer, OIDC, and Kubernetes token authentication; fine-grained ACLs and audit logs are planned |
| License | AGPL-3.0-or-later | Apache-2.0 |

The two answer different questions about agents. JJ Server answers
where many agents keep work in progress: nothing is lost when a sandbox
stops, and nobody waits for a lock or a fetch. Slath answers how that
work lands: who may change what, what a reviewer has to look at, which
checks and approvals a merge needs, and a record of what an agent
claimed beside what Slath saw. Work an agent never pushed stays in its
sandbox, as with any Git host, and every sandbox starts with a clone;
[partial and shallow clones](../user/code.md) make that clone smaller,
but don't remove it the way JJ Server's workspaces do.

Slath has no JJ Server integration of its own. Because JJ Server keeps
Git-compatible commit hashes, commits exported from it are ordinary Git
commits to Slath, and those jj wrote carry jj's `change-id` header, so a
merge request follows them change by change like any jj push. Once JJ
Server's continuous Git sync exists, a team could keep its in-progress jj
work on JJ Server and review, test, and merge it in Slath without a
local clone in between.

This comparison was written in December 2026 from JJ Server's README
and design documents; check
[its roadmap](https://github.com/jj-vcs/jj-server/blob/main/docs/roadmap.md)
for its current state.
