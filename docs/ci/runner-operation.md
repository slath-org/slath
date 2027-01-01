<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Operating runners

This page explains how to check on your runners, what to do if a job doesn’t
start, and how to update a runner or take it out of service.

> Runners come with the next release, which this page describes.

## Checking on your runners

You’ll find an overview in the CI settings of a repository, an organization,
or the server. If there are jobs that can’t start, they’re at the top,
together with the labels they’re waiting for. You need to do something about
these, since they won’t start by themselves.

Below that, you can see how long jobs had to wait for a runner in each of the
last 24 hours, followed by your runners. For each one, you can see its state
and how many jobs it can run at once. The places that are in use are filled.

![The runners of an organization: 64 jobs waited 5 seconds, the longest 54, with a bar for each hour, and below that the runners build-1 with four free places and build-2 with two.](images/runners-light.webp "An organization’s runners")

Select a runner to see its latest jobs, its settings, and the results of its
last check. In the timeline, jobs that ran at the same time are shown above
each other. Point at a job or tap it to see its name.

![The runner build-1, which is ready: its jobs of the last day on a line of time, one of them red, and the newest ones as a list with how long they took.](images/runner-light.webp "What a runner did")

## What happens to a job

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"curve": "basis", "wrappingWidth": 400, "nodeSpacing": 22, "rankSpacing": 36, "padding": 12}}}%%
flowchart LR
    accTitle: What happens to a job
    accDescr: A push makes a run. Its jobs wait for a runner with their labels that has a free place. The runner makes a container, runs the steps, reports the log and the result, and removes everything.
    classDef client fill:#6F8F7F14,stroke:#6F8F7F,stroke-width:1.5px,rx:10,ry:10;
    classDef server fill:#4A5E55,stroke:#6F8F7F,stroke-width:1.5px,color:#FFFFFF,rx:10,ry:10;

    Push("Push"):::client
    Wait("The job waits<br/>on the server"):::server
    Run("A runner with its labels<br/>and a free place<br/>makes a container"):::client
    Report("Log and result<br/>on the server"):::server
    Clean("Container and<br/>files are removed"):::client

    Push --> Wait
    Wait -->|at once, if there’s one| Run
    Run -->|while it runs| Report
    Run --> Clean

    linkStyle default stroke:#6F8F7F,stroke-width:1.5px
```

## How fast it is

We measured each of these 20 times. The server and the runner were on the same
machine, and the jobs ran in Podman containers.

| | Median | 95% within |
| --- | ---: | ---: |
| From a push to the first step of its job | 0.41 s | 0.46 s |
| Checkout of 100 files | 0.14 s | 0.15 s |
| Checkout of 20,000 files | 3.6 s | 3.7 s |
| Restoring a cache of 500 MiB | 2.3 s | 2.4 s |

We used a laptop with an AMD Ryzen 7 4800H, 32 GB of memory, and Btrfs on an
SSD. Most of the time before the first step is spent creating the container.
It takes longer if the image has to be downloaded first, or if there’s a slow
network between the server and the runner.

Runners keep a copy of each repository, so later checkouts only have to fetch
what’s new. After that, writing the files takes the most time, so a faster
disk helps more than anything else.

## A job doesn’t start

| The page of the run says | What to do |
| --- | --- |
| Waiting for a runner | Look at the CI settings. If the job’s labels are listed there, no runner has them, or the ones that do don’t take this job. The list also says why. If they aren’t listed, the matching runners are busy or offline, or the repository already runs as many jobs at once as [the server allows](server.md#settings). The job then starts as soon as it can. |
| Waiting for approval | Someone with write access has to look at the changes and approve them. |
| Needs a trusted run | The runners with these labels don’t accept code from outside. Review the changes and [run the job as trusted](security.md#running-code-from-outside-as-trusted). You can also allow code from outside on one of these runners, if it uses containers. |
| Waiting for other jobs | The job `needs` other jobs to finish first, or another run in the same `concurrency` group is ahead of it. |

## Taking a machine out of service

1. Select **Stop giving it jobs** on the runner’s page. Jobs that are already
   running will continue, and new ones go to other runners.
2. Wait until the runner has finished its jobs, then do your work on the
   machine.
3. Select **Give it jobs again**.

If you just stop the program instead, jobs that are still running end with an
error.

## Updating

Replace the program with the new version and restart the runner. The server and
the runners don’t need to have the same version, as long as they speak the
same version of their protocol. If they don’t, both tell you which one you
need to update.

Runners that are older than the server are marked as *Outdated*.

## What `slath-runner doctor` checks

Run this command as the runner’s user if something doesn’t work. It doesn’t
change anything or take any jobs, and it tells you how to fix each problem it
finds. You can also see the results on the runner’s page, but without the
details.

| Code | What it checks |
| --- | --- |
| `config.valid` | The configuration can be read and has no unknown settings |
| `runner.registered` | This machine is registered as a runner |
| `runner.private` | Only the runner’s user can read its credential |
| `server.reachable` | The server responds, and its certificate is trusted |
| `server.version` | The server and the runner speak the same version of the protocol |
| `server.credential` | The server still knows this runner |
| `server.apart` | If Slath runs on the same machine, the runner’s user can’t become root or get at Slath’s files. [What to do](runner-setup.md#on-the-same-machine-as-slath) |
| `git.works` | Git is installed, which the runner needs to check out code |
| `host.user` | Jobs that run directly on the machine don’t run as root |
| `limits.memory` | All jobs together can’t use more memory than the machine has. If Slath runs there, too, a quarter is left for it |
| `limits.disk` | All jobs together can’t write more than there is free space |
| `engine.works` | Podman or Docker is installed and responds |
| `engine.rootless` | Podman or Docker runs without root privileges |
| `engine.images` | If `may_build_images` is on, the runner uses rootless Podman |
| `engine.container` | A container with the settings of a job can start |
| `disk.low` | At least 10 GiB are free. Below 2 GiB, the runner takes no jobs |

If you want to use the results in a script, add `--output json`. The command
fails if it finds a problem, but not if there are only warnings.

## After an interruption

If the server is down for a while, the runners continue with their jobs and
report the results when it’s back. They keep trying for up to 15 minutes after
the end of a job.

If a runner was killed, it removes any leftover containers, networks, and
folders the next time it starts. If something can’t be removed, it says so in
its log and goes on. This happens with `--host`, when a job has started Docker
containers that write files as root. Delete such a folder with root privileges.

Jobs that the runner hadn’t started yet go to another runner. Jobs that were
already running end with an error after 2 minutes.

If you think that someone has read a runner’s credential, delete the runner on
its page. This locks it out immediately. Then remove `runner.json` from its
state directory and register the runner again.
