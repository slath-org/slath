<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Security of CI

CI runs code that people push. This page says whose code runs where, what
it can reach, and what a container doesn't protect you from.

> Running workflows comes with the next release, which this page
> describes.

## What isolates what

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"curve": "basis", "wrappingWidth": 400, "nodeSpacing": 22, "rankSpacing": 36, "padding": 12}}}%%
flowchart LR
    accTitle: What isolates what in Slath's CI
    accDescr: The server runs nothing from a repository. Jobs run on another machine. There, each job has a container of its own, which is the only thing between the job and that machine.
    classDef client fill:#6F8F7F14,stroke:#6F8F7F,stroke-width:1.5px,rx:10,ry:10;
    classDef server fill:#4A5E55,stroke:#6F8F7F,stroke-width:1.5px,color:#FFFFFF,rx:10,ry:10;

    Server("Slath<br/>reads workflows as data,<br/>runs nothing of them"):::server
    subgraph Machine ["Another machine"]
        Runner("Runner<br/>holds its own credential"):::client
        A("Job<br/>in its container"):::client
        B("Job<br/>in its container"):::client
    end
    Runner -->|asks for jobs| Server
    Runner --> A
    Runner --> B

    linkStyle default stroke:#6F8F7F,stroke-width:1.5px
    style Machine fill:none,stroke:#6F8F7F,stroke-dasharray:4 4
```

- **Never run a runner on the machine of your Slath server.** A job that
  breaks out of its container would reach every repository.
- The runner connects to the server, not the other way round. Its machine
  needs no open port.
- The server can't change a runner's limits, its container engine, or
  whether it uses containers. Only the configuration file on its machine
  can.

## Whose code runs

Slath asks who pushed a commit, not who opened the merge request.

| The code was pushed by | It runs | Secrets | The job's token |
| --- | --- | --- | --- |
| people who can write to the repository | at once | yes | what `permissions` says |
| the same people, from a fork | at once | yes | can't write to the code |
| anybody else | after an approval | never | can only read |
| a bot | [as the repository decides](#code-of-bots) | only if its bots are trusted | only then more than read |

- **An approval is for one commit.** The next push needs a new one. Look at
  the changes to workflows and scripts first: a merge request
  [shows what they change](features.md#seeing-what-would-run).
- An approval doesn't make code trusted. The job still gets no secrets and
  can't write anything. [Running it as trusted](#running-code-from-outside-as-trusted)
  does.
- When someone loses access while a job waits, the job doesn't start.
- `pull_request_target` and `workflow_run` don't exist in Slath. On GitHub,
  workflows with them can run code from outside with secrets.

### Running code from outside as trusted

Some jobs can't run with an approval alone: they read a secret, or the only
runners for them take no code from outside, such as a machine that builds
images. A job of the second kind waits and says "Needs a trusted run". Once
you've read the changes, you can vouch for them, as if you had pushed them
yourself.

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"curve": "basis", "wrappingWidth": 400, "nodeSpacing": 22, "rankSpacing": 40, "padding": 12}}}%%
flowchart LR
    accTitle: Two decisions about code from outside
    accDescr: Code from outside waits. After you approve it, its jobs run on runners for code from outside, without secrets. After somebody has reviewed the revision and you run it as trusted, the jobs that are left run on all runners, with secrets.
    classDef client fill:#6F8F7F14,stroke:#6F8F7F,stroke-width:1.5px,rx:10,ry:10;
    classDef server fill:#4A5E55,stroke:#6F8F7F,stroke-width:1.5px,color:#FFFFFF,rx:10,ry:10;

    Push("Code from outside"):::client
    Out("Runners for code from outside,<br/>no secrets"):::server
    In("All runners,<br/>with secrets"):::server

    Push -->|"Approve and run"| Out
    Push -->|"reviewed, then Run trusted"| In
    Out -->|"reviewed, then Run trusted"| In

    linkStyle default stroke:#6F8F7F,stroke-width:1.5px
```

- **Somebody has to review the revision first:** a person with write access
  who isn't its author. It can be you. A review that asks for changes doesn't
  count.
- **Then select Run trusted** on the run's page. It names the secrets that the
  code reads.
- What has passed already isn't repeated. The jobs that are left become a new
  attempt of the same run.
- **It counts for this commit in this merge request.** The next push starts
  from the beginning. If you lose write access, jobs that still wait don't
  start.
- Putting the change into the merge queue, or pushing it to a branch of the
  repository yourself, has the same effect: you vouch for it.

It's on record in the merge request and in the audit log.

### Code of bots

An agent that waits for a person after each push can't work on its own. So
an admin chooses under **Settings → CI** what happens to code that bots
with write access push:

| | It runs | Secrets | On |
| --- | --- | --- | --- |
| Wait for approval (the usual way) | after an approval | no | runners that accept code from outside |
| Start without secrets | at once | no | runners for one job that accept code from outside |
| Start with secrets | at once | yes | any |

The second one lets agents see at once whether their change works, with
nothing to lose: the machine is gone afterwards, the token only reads, and
caches stay apart. If a job reads a secret, the run waits for an approval
instead, and says which one. Even then it doesn't get it. Jobs that this
push can't start, such as a deployment of `main`, don't count.

You need runners made
[for one job each](runner-setup.md#a-new-machine-for-each-job).

## What a job can reach

| | Code of people who can write | Code from outside |
| --- | --- | --- |
| Runner | any with its labels | only in containers, and only where an admin allows it |
| Secrets | in the steps that name them | none |
| [Identity for other services](identities.md) | if its workflow asks for one, but never with code of bots | none |
| Variables | all | those marked for code from outside |
| Caches | those of its branch and of the default branch | those, too; what it saves, only runs of the same merge request get |
| Other private repositories | no | no |
| Internet and your network | yes | yes |

**A job can reach your network.** Slath doesn't filter what a container
connects to. If a runner's machine can open your database, so can every
job on it. Put runners in a network of their own.

## What a container protects, and what not

Each job gets a new container with fewer rights than Podman and Docker give
by themselves: no new privileges, no devices, no folder of the machine, and
never the socket of the container engine. Memory, processors, processes,
disk space, and time are limited. When the job ends, its containers,
network, and files are removed.

Of the capabilities, a container has only the five for changing users and
owners of files, so that jobs can
[install packages](runner-configuration.md#installing-packages-in-a-job).
The owner of a runner can take them away, or give two more for
[building images](runner-configuration.md#building-images-in-a-job). They
count only inside of the container if the engine runs without root's
rights, which building images needs.

All containers share the kernel of their machine. A gap in it, or in the
container engine, lets a job out. So:

- **For code of people who can write,** a container keeps mistakes and
  leftovers from other jobs and from the machine.
- **For code from outside, a container isn't enough** if the machine
  matters to you. That's why runners don't take such jobs until an admin
  switches it on for one of them.

## A runner for code from outside

1. Take a machine that does nothing else, best a virtual machine that you
   can throw away.
2. Use Podman without root's rights. `slath-runner doctor` warns if the
   engine runs as root.
3. Give the machine a network that reaches your Slath server and the
   internet, and nothing else of yours.
4. Register the runner for one job with `--ephemeral`, and make a new
   machine for the next. What a job leaves behind is then gone with it.
5. Allow code from outside when you make the token for its registration:
   with the box on the page, or, in the script that makes the machines,
   with `{"accept_external_jobs": true}` in the body of
   `POST /api/v1/repos/{ns}/{repo}/ci/runners/registration-token`. The
   script needs an API token, the machines only what it gets for it. A
   runner that exists has a button for it on its page.
6. Keep the kernel and the container engine up to date.

## Runners without containers

With `--host`, jobs run directly on the machine, for example to test with
its hardware. They can do all that the runner's user can, and what they
leave behind stays. Such a runner never gets code from outside: the server
doesn't offer it, and the runner refuses it.

Use a machine and a user that have no other purpose. On a Mac, this is the
only way, since [macOS has no containers](runner-setup.md#why-a-mac-has-no-containers),
and a few programs can [go on running](runner-setup.md#on-a-mac) after their
job.

## Scripts and actions

- **Values from outside never become part of a script.** `${{ }}` in `run`
  is an error, so the title of a merge request can't run as a command.
  [`slath ci lint --fix`](features.md#checking-a-workflow) moves such values
  into variables.
- **Actions are pinned** to a commit and come only from
  [your own server](actions.md). Nobody can change what your builds run by
  moving a tag.
- **Secrets are hidden in the log** wherever their value appears. A job can
  still change a secret's form and print it, so give secrets only to
  repositories whose writers you trust.

## Reporting a gap

Tell us [in private](https://github.com/slath-org/slath/security/policy),
please, not in an issue.
