<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Architecture

This guide explains how Slath is built: which programs run where, where your
data is, what happens when somebody pushes, and how Slath recognizes a change
that was made with Git or with Jujutsu (jj). It’s meant for those who want to
work on Slath, and for those who want to know what they’re running. At the end,
it compares Slath with [JJ Server](https://github.com/jj-vcs/jj-server), which
also stores the work of jj users on a server.

## Overview

Slath is a single program written in Rust. `slath serve` does everything that
needs the database or the repositories: the web pages, the REST API, the MCP
endpoint for agents, Git over HTTPS, and the work in the background. All data
is in PostgreSQL and in one folder with Git repositories, and nowhere else.

In the diagrams on this page, the filled green box is Slath’s server. Boxes
with an outline are clients and helpers, and cylinders contain data. What’s
dashed isn’t there yet, or doesn’t belong to Slath.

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

The dashed box is CI, which comes with the next release. The dotted arrows from
the helpers stand for a local socket.

If you run a small installation, you need Slath, PostgreSQL, Git, and OpenSSH,
and that’s all. There’s no extra queue, cache, or search server, and the pages
don’t load anything from other sites.

## Processes and trust boundaries

A server for code gets its input from strangers, so the parts that they can
reach shouldn’t be able to do much.

- Only `slath serve` knows the password of the database and the key for stored
  secrets, and only it can write to the repositories. It runs under an account
  of its own, `slath`.
- SSH connections go to the normal `sshd` of the machine. It asks
  `slath ssh-keys` whom a key belongs to, and then starts `slath ssh-serve`.
  Both run under a second account, `git`, which can’t read any of Slath’s data.
  They only pass the connection on to `slath serve`.
  [Installing](../admin/install.md) explains the two accounts.
- When somebody pushes, Git calls Slath’s hooks. These are the same program,
  and they ask `slath serve` whether the push is allowed. If they don’t get an
  answer in time, the push is refused.
- There’s a single place in the code that starts Git. It checks all arguments,
  gives Git a clean environment, and limits its time, its output, and how many
  can run at once. Nothing on the server starts a shell.
- The server never runs a job of CI, because jobs contain code that anybody
  could have written. A program of its own does that (`slath-runner`), usually
  on another machine, and connects to Slath over HTTPS. If both are on the same
  machine, the server notices and only gives the runner trusted jobs in
  containers.

## Where data lives

Git knows the truth about branches, tags, and commits. Each repository is a
normal Git repository on the disk. Its folder is named after its ID, so nothing
has to be moved if you rename it. If Slath moves a branch, it always says where
it expects the branch to be, so it never overwrites a push that has just come
in.

Everything else is in PostgreSQL: accounts, permissions, issues, merge
requests, reviews, the audit log, and the list of what has to be done in the
background. The database also contains a copy of what Git knows, so that pages
are fast. If this copy is ever wrong, `slath fsck --reconcile` corrects it.

Two things in the repositories are special:

- Slath keeps every revision of a merge request under `refs/slath/`. That’s how
  you can still see what was reviewed after somebody has force-pushed. Clients
  don’t see these refs and can’t push to them.
- Git’s own housekeeping is turned off. Slath decides when it’s time for it
  ([Maintenance](../admin/repositories.md#maintenance)).

A [backup](../admin/backup.md) always contains both, the database and the
repositories.

## Code layout

The code consists of several crates. Each has one task, and they can only
depend on each other in one direction:

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"curve": "basis", "wrappingWidth": 400, "nodeSpacing": 12, "rankSpacing": 36, "padding": 4}}}%%
flowchart BT
    accTitle: Crates and their dependencies
    accDescr: core depends on nothing; db, git, markup, auth, and ci depend on core; db also depends on git, ci on runner-protocol, and runner-protocol on workflow, which depends on nothing; service depends on those five; http depends on service; the slath binary depends on http and, for running jobs on your own machine, on runner. Runner depends on runner-protocol, and the slath-runner binary on runner.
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
    Db --> Git
    Git --> Core
    Markup --> Core
    Auth --> Core
    Ci --> Core
    Ci --> Protocol
    Protocol --> Workflow
    Service --> Db
    Service --> Git
    Service --> Markup
    Service --> Auth
    Service --> Ci
    Http --> Service
    App --> Http
    App --> Runner
    Runner --> Protocol
    RunnerApp --> Runner

    linkStyle default stroke:#6F8F7F,stroke-width:1.5px
```

An arrow leads from a crate to one that it needs.

| Crate | What it does |
|---|---|
| `core` | The basic types and the rules about who may do what. It never reads a file or opens a connection |
| `db` | The queries, the migrations, and the list of work |
| `git` | The only code that starts Git |
| `markup` | Turns Markdown, code, and diagrams into pages |
| `auth` | Passwords, sessions, tokens, and passkeys |
| `ci` | Decides what starts a run, and what becomes of its jobs |
| `service` | Everything that somebody can do in Slath |
| `http` | The pages, the API, MCP, and Git over HTTPS |
| `workflow` | Reads workflows in the syntax of GitHub Actions |
| `runner-protocol` | What the server and a runner tell each other, also if a message comes twice or late |
| `runner` | Works on jobs. It becomes the program `slath-runner` |

The last three are licensed under Apache-2.0 and don’t depend on the others, so
you can use them elsewhere.

These rules apply everywhere:

- `service` checks permissions. Each of its functions first gets the person or
  token that wants to do something, and checks whether they may. So it makes no
  difference whether a request comes from a page, the API, MCP, or Git. If you
  can’t see something, the answer is always “not found”, because “forbidden”
  would tell you that it exists.
- The server renders the pages. They work without JavaScript, and everything
  that they need is part of the program.
- An unknown key in the configuration is an error, so a typing mistake doesn’t
  go unnoticed. Each limit has a key of its own.

## A push, step by step

It’s always the same, whether you use HTTPS or SSH, and `git push` or
`jj git push`:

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

Until everything has been checked, Git keeps the new commits in a separate
place, the quarantine. If a push is refused, for example because it contains a
password, it’s gone without a trace. All rules are on the server. Nobody has to
set up anything on their own computer for them.

## Git and jj on equal terms

jj can use a Git server, with `jj git clone`, `jj git fetch`, and
`jj git push`. So Slath doesn’t have to run jj or store anything for it. What
makes it a good place for jj users, and also for those who often rewrite their
commits with Git, is that it recognizes a change again:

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

The filled green box is the outcome where approvals stay, and in the dashed
one, the change goes on without them.

- A change belongs to a merge request and has a version for each push that has
  altered it. An approval stays as long as the change was only rebased. To be
  sure of this, Slath repeats the rebase with `git merge-tree` and compares the
  files. Comparing the patches wouldn’t be enough, because `git patch-id`
  ignores spaces and where the lines are.
- jj writes an ID into each commit, and Gerrit’s tools write one into the
  message. If a commit has none, Slath calculates the ID that jj would give it.
  So everybody sees the same IDs, whichever tool they use.
- When Slath makes commits itself, for example for a rebase or a suggestion, it
  also writes the ID into them. After `jj git fetch`, jj users see the changes
  that they know.
- If two IDs contradict each other, Slath doesn’t guess. Somebody has to choose
  before the merge.

You also don’t need to think of a branch name. `jj git push --change` and
`git push origin HEAD:refs/for/main` both open a merge request, and if they
push the same change, it’s the same one.

[Changes and their versions](../user/changes.md) describes this for users. The
tests go through every step with commits by Git, by jj, and by both, and use
real versions of the two.

## Slath and JJ Server

[JJ Server](https://github.com/jj-vcs/jj-server) stores a jj repository on a
server, rather than in the folders `.git/` and `.jj/` on your disk. Commits,
files, and jj’s log of operations are in a database (SQLite, PostgreSQL, or
Cloud Spanner) and an object store. You use it with the normal jj, which gets
another storage for this. Many people and agents can then work in the same
repository at once, without cloning it, and the server brings their work
together without locks. According to its README, it’s still being developed,
and its protocol and database can change.

The two do different things. JJ Server replaces the place where jj stores its
data. Slath is where people and agents review work and merge it, with Git or
jj. JJ Server is made to be used together with a Git host and tools for
reviews, and Slath is such a host:

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"curve": "basis", "wrappingWidth": 400, "nodeSpacing": 22, "rankSpacing": 36, "padding": 12}}}%%
flowchart TB
    accTitle: JJ Server and Slath side by side
    accDescr: JJ Server stores jj repositories for jj clients over gRPC; Slath hosts Git repositories for git and jj over HTTPS or SSH; work moves between them through a local Git clone today, and JJ Server plans a continuous Git sync.
    classDef client fill:#6F8F7F14,stroke:#6F8F7F,stroke-width:1.5px,rx:10,ry:10;
    classDef slath fill:#4A5E55,stroke:#6F8F7F,stroke-width:1.5px,color:#FFFFFF,rx:10,ry:10;
    classDef other fill:#6F8F7F0A,stroke:#6F8F7F,stroke-width:1.5px,stroke-dasharray:5 4,rx:10,ry:10;
    classDef store fill:#6F8F7F2E,stroke:#6F8F7F,stroke-width:1.5px;

    subgraph JjsSide["JJ Server: jj’s storage on a server"]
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

The dashed box is JJ Server, and the dotted arrow is the connection to Git that
it plans. Today, you’d move work between the two with a local clone, and the
commands `jj server export-git` and `jj server import-git`.

| | Slath | JJ Server |
| :--- | :--- | :--- |
| What it is | A self-hosted forge: code browser, merge requests and stacked review, issues, bots and agent work, CI next | A storage service for jj repositories; code review, builds, and a web console are planned as separate services |
| Clients | Unchanged `git` and `jj`, over HTTPS or SSH | jj built with JJ Server’s backends, or its thin client, over gRPC |
| What the server stores | Bare Git repositories, plus PostgreSQL for the forge’s own data | Commits, trees, and jj’s operation log in SQLite, PostgreSQL, or Cloud Spanner; file contents on disk, in S3, or in Cloud Storage |
| jj’s operation log and working copies | Stay on each machine, as with any Git remote | On the server, shared between machines and workspaces |
| Concurrent writers | Git’s ref updates, checked by compare-and-swap, so an update whose ref moved meanwhile is refused rather than overwritten | Lock-free: the server merges concurrent operations, conflicts can be stored |
| Change identity | Slath-owned changes per merge request, recognized by jj’s header, `Change-Id` trailers, the ID jj would assign, or content | jj’s own change IDs, natively |
| Git users | First-class in the same repository and merge request | Import from and export to Git; a continuous Git bridge is planned |
| Getting a working copy | A Git clone; Slath serves partial clones (`--filter=blob:none` and others) for Git and shallow clones for both tools, which with sparse checkouts keep large repositories small | No Git clone: `jj server clone` opens a repository without copying its history; jj-vfs, in development, mounts trees on demand without downloading untouched files |
| Agents working in parallel | Each agent clones and pushes like a person; a work order hands a bot one task with a short-lived token and limits | Each agent gets its own repository in a shared project, with nothing copied; working-copy snapshots go to the server, so nothing needs pushing |
| Integrating work | Merge requests: review change by change, required approvals and checks, merging on the server; a conflict blocks the merge until it’s resolved | The server merges concurrent operations; conflicts are stored in commits, as in jj, and can be resolved later |
| Scale it aims at | One person up to an organization on one host | Organizations and agent fleets, across regions |
| Access control | Users, organizations, teams, roles, branch protection, audit log, scoped and short-lived tokens | Bearer, OIDC, and Kubernetes token authentication; fine-grained ACLs and audit logs are planned |
| License | AGPL-3.0-or-later | Apache-2.0 |

If many agents work at the same time, each of the two solves a different
problem. With JJ Server, nothing is lost if an agent’s machine stops, and
nobody waits for a lock or a download. Slath is about how the work lands: who
may change what, what a reviewer has to look at, which checks have to pass, and
what an agent has claimed as opposed to what Slath has seen. If an agent hasn’t
pushed its work, Slath doesn’t know of it, as with any Git host. Each agent
also has to clone the repository first. [Partial and shallow
clones](../user/code.md) make this faster, but JJ Server doesn’t need a clone
at all.

Slath has no special support for JJ Server, and it doesn’t need any. The
commits that JJ Server exports are normal Git commits with jj’s IDs, so a merge
request recognizes their changes like those of any other push. Once JJ Server
can synchronize with Git by itself, a team could keep its unfinished work
there, and review and merge it in Slath.

We wrote this in December 2026, from the README and the design documents of JJ
Server. Its
[roadmap](https://github.com/jj-vcs/jj-server/blob/main/docs/roadmap.md) says
what has changed since then.
