<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Operating runners

How to see whether your runners are well, and what to do if a job doesn't
start.

> Runners come with the next release, which this page describes.

## At a glance

The CI settings of a repository, an organization, or the server show:

- **Jobs that can't start,** first, with the labels they wait for. They
  never start by themselves.
- **How long jobs waited** for a runner in the last 24 hours, by the hour.
- **Each runner** with its state and its places for jobs. The filled ones
  are in use.

![The runners of an organization: 64 jobs waited 5 seconds, the longest 54, with a bar for each hour, and below that the runners build-1 with four free places and build-2 with two.](images/runners-light.webp "An organization's runners")

Select a runner to see when it worked on what, how it's set up, and what
its last check found. Jobs that ran at the same time are above each other;
point at one or tap it to see its name.

![The runner build-1, which is ready: its jobs of the last day on a line of time, one of them red, and the newest ones as a list with how long they took.](images/runner-light.webp "What a runner did")

## The way of a job

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"curve": "basis", "wrappingWidth": 400, "nodeSpacing": 22, "rankSpacing": 36, "padding": 12}}}%%
flowchart LR
    accTitle: The way of a job
    accDescr: A push makes a run. Its jobs wait for a runner with their labels that has a free place. The runner makes a container, runs the steps, reports the log and the result, and removes everything.
    classDef client fill:#6F8F7F14,stroke:#6F8F7F,stroke-width:1.5px,rx:10,ry:10;
    classDef server fill:#4A5E55,stroke:#6F8F7F,stroke-width:1.5px,color:#FFFFFF,rx:10,ry:10;

    Push("Push"):::client
    Wait("The job waits<br/>on the server"):::server
    Run("A runner with its labels<br/>and a free place<br/>makes a container"):::client
    Report("Log and result<br/>on the server"):::server
    Clean("Container and<br/>files are removed"):::client

    Push --> Wait
    Wait -->|at once, if there's one| Run
    Run -->|while it runs| Report
    Run --> Clean

    linkStyle default stroke:#6F8F7F,stroke-width:1.5px
```

## How fast it is

Measured 20 times each, with the server and the runner on one machine and
jobs in containers of Podman:

| What | Half of them within | 95% within |
| --- | ---: | ---: |
| From a push to the first step of its job | 0.41 s | 0.46 s |
| Checkout of 100 files | 0.14 s | 0.15 s |
| Checkout of 20,000 files | 3.6 s | 3.7 s |
| Restoring a cache of 500 MiB | 2.3 s | 2.4 s |

The machine is a laptop with an AMD Ryzen 7 4800H, 32 GB of memory, and
Btrfs on an SSD. Most of the time until the first step goes into making the
container. An image that isn't on the machine yet comes on top of that, and
so does the network between the server and the runner. Runners keep a copy of
each repository, so that later checkouts fetch only what's new. What takes
long in a checkout is writing the files: a faster disk helps the most.

## A job doesn't start

| The page of the run says | What to do |
| --- | --- |
| Waiting for a runner | Look at the CI settings. If the labels are named there, no runner has them, or those that do get no jobs. Otherwise all places are in use. |
| Waiting for approval | Someone with write access looks at the changes and approves them. |
| Needs a trusted run | The runners with its labels take no code from outside. [Run it as trusted](security.md#running-code-from-outside-as-trusted) after a review, or let one of them take such code if it uses containers. |
| Waiting for other jobs | It `needs` them, or another run of its `concurrency` group comes first. |

## Taking a machine out of service

1. **Stop giving it jobs** on the runner's page. Jobs that run go on, new
   ones go to other runners.
2. When its places are empty, do your work.
3. **Give it jobs again.**

If you only stop the program, its jobs end with an error.

## Updating

Replace the program and start the runner again. A runner and a server of
different versions work together as long as they speak the same version of
their protocol. If they don't, both say which one to update.

A runner that's older than the server has the note *Outdated*.

## What `slath-runner doctor` checks

Run it as the runner's user. It changes nothing, takes no job, and says for
each problem what to do. The runner's page shows the results, too, but not
the details.

| Code | What it checks |
| --- | --- |
| `config.valid` | The configuration can be read and has no unknown names |
| `runner.registered` | This machine is a runner |
| `runner.private` | Only the runner's user can read its credential |
| `server.reachable` | The server answers, and its certificate is trusted |
| `server.version` | Both speak the same version of the protocol |
| `server.credential` | The server still knows this runner |
| `git.works` | Git is there, which checks out the code |
| `host.user` | Jobs that run on the machine itself don't run as root |
| `limits.memory` | All jobs together can't use more memory than there is |
| `limits.disk` | All jobs together can't write more than is free |
| `engine.works` | Podman or Docker is there and answers |
| `engine.rootless` | The engine works without root's rights |
| `engine.images` | If `may_build_images` is on: the engine is rootless Podman |
| `engine.container` | A container starts, with the settings of a job |
| `disk.low` | At least 10 GiB are free; below 2 GiB, the runner takes no jobs |

`--output json` prints the same for scripts. The command fails if there's a
problem, but not for warnings.

## When something was interrupted

- **The server was away:** runners go on with their jobs and report when
  it's back.
- **The runner was killed:** when it starts again, it removes the
  containers, networks, and folders that were left. The server gives a job
  that hadn't begun to another runner; one that had ends with an error
  after 2 minutes.
- **Someone may have read the credential:** delete the runner on its page,
  which locks it out at once. Then remove `runner.json` from its state
  directory and register it again.
