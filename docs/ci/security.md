<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Security of CI

CI runs code that people push to your repositories. This page explains whose
code runs on which runner, what a job has access to, and what a container
can’t protect you from.

> Running workflows comes with the next release, which this page
> describes.

## How jobs are kept apart

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"curve": "basis", "wrappingWidth": 400, "nodeSpacing": 22, "rankSpacing": 36, "padding": 12}}}%%
flowchart LR
    accTitle: How jobs are kept apart in Slath’s CI
    accDescr: The server runs nothing from a repository. A runner does, usually on another machine. There, each job has a container of its own, which is the only thing between the job and that machine.
    classDef client fill:#6F8F7F14,stroke:#6F8F7F,stroke-width:1.5px,rx:10,ry:10;
    classDef server fill:#4A5E55,stroke:#6F8F7F,stroke-width:1.5px,color:#FFFFFF,rx:10,ry:10;

    Server("Slath<br/>reads workflows as data,<br/>runs nothing of them"):::server
    subgraph Machine ["The runner’s machine"]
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

It’s best if the runner has a machine of its own. If a job managed to break out
of its container on the machine that Slath runs on, only the rights of the
runner’s user would keep it from your repositories. You can still set up a
runner there if you trust everyone who can push, and
[a few things are different then](runner-setup.md#on-the-same-machine-as-slath):
its jobs always run in containers, and it never gets code from outside.

The runner connects to the server and not the other way round, so its machine
doesn’t need any open ports. The server also can’t change a runner’s limits,
its container engine, or whether it uses containers. All of this can only be
changed on the runner’s machine.

## Whose code runs

When Slath decides what a job may do, it looks at who pushed the commit, not
at who opened the merge request:

| Who pushed the code | When it runs | Secrets | The job’s token |
| --- | --- | --- | --- |
| People with write access to the repository | Immediately | Yes | As set in `permissions` |
| The same people, from a fork | Immediately | Yes | Can’t write to the code |
| Anybody else | After an approval | Never | Can only read |
| A bot | [As set for the repository](#code-of-bots) | Only if the repository trusts its bots | Can only read, unless the repository trusts its bots |

An approval applies to a single commit, so the next push needs a new one.
Before you approve a run, take a look at the changes to workflows and scripts.
The merge request [shows what they change](features.md#seeing-what-would-run).

If you don’t want to approve every push of people who have helped you before,
open **Settings → CI** and let runs start by themselves after somebody’s first
merged merge request. These runs still get no secrets.

Approving a run doesn’t make its code trusted: the jobs still get no secrets
and can’t write anything. If they need to, you can
[run the code as trusted](#running-code-from-outside-as-trusted).

If someone loses their access while one of their jobs is waiting, the job
doesn’t start.

You can’t use `pull_request_target` and `workflow_run` in Slath, because
workflows with these events can run code from outside with access to secrets
on GitHub.

### Running code from outside as trusted

Sometimes an approval isn’t enough, because a job needs a secret, or because
the only runners with its labels don’t accept code from outside, for example a
machine that builds images. In the second case, the job keeps waiting and says
“Needs a trusted run”. Once you’ve read the changes, you can vouch for them, as
if you had pushed them yourself.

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

Before you can do that, someone with write access who isn’t the author has to
review the revision. This can be you. A review that asks for changes doesn’t
count.

Then select **Run trusted** on the run’s page, which also tells you what
secrets the code reads. Jobs that have already passed aren’t repeated. The
remaining ones become a new attempt of the same run.

Your decision only applies to this commit in this merge request, so after the
next push you have to start over. If you lose your write access, jobs that are
still waiting don’t start.

You also vouch for a change when you put it into the merge queue or push it to
a branch of the repository yourself. This has the same effect.

The merge request and the audit log record who has run code as trusted.

### Code of bots

An agent can’t work on its own if it has to wait for a person after each push.
That’s why an admin can choose under **Settings → CI** what happens to code
that is pushed by bots with write access:

| | When it runs | Secrets | Runners |
| --- | --- | --- | --- |
| Wait for approval (default) | After an approval | No | Those that accept code from outside |
| Start without secrets | Immediately | No | Those that take a single job and accept code from outside |
| Start with secrets | Immediately | Yes | Any |

With the second option, agents find out right away whether their change works,
and there’s little to lose: the machine is gone afterwards, the token can only
read, and caches are kept separate. If a job reads a secret, the run waits for
an approval instead and tells you which secret it is. Even with an approval,
the job doesn’t get it. Jobs that this push wouldn’t start anyway, such as a
deployment of `main`, don’t matter for this.

You need runners that are set up
[for one job each](runner-setup.md#a-new-machine-for-each-job) to use this
option.

## What a job can reach

What a job has access to depends on whose code it runs:

| | Code of people with write access | Code from outside |
| --- | --- | --- |
| Runners | Any with the right labels | Only in containers, and only if an admin allows it |
| Secrets | In the steps that name them | None |
| [Identity for other services](identities.md) | If the workflow asks for one, but never for code of bots | None |
| Variables | All | Only those marked for code from outside |
| Caches | Those of its branch and the default branch | The same, but what it saves is only available to runs of the same merge request |
| Other private repositories | No | No |
| Internet and your network | Yes | Yes |

Please keep in mind that jobs can reach your network. Slath doesn’t filter the
connections of a container, so if a runner’s machine can open your database,
every job on it can do that, too. It’s best to put runners in a separate
network.

## What containers protect you from

Every job gets a new container with fewer privileges than Podman and Docker
grant by default. It can’t gain any new privileges, and it has no access to
devices, to folders of the machine, or to the socket of the container engine.
There are limits for memory, processors, processes, disk space, and time. When
the job ends, the runner removes its containers, network, and files.

Containers keep only five capabilities, which allow changing users and the
owners of files. Jobs need them to
[install packages](runner-configuration.md#installing-packages-in-a-job). The
owner of a runner can take them away, or add two more for
[building images](runner-configuration.md#building-images-in-a-job). If the
engine runs without root privileges, they only apply inside the container.
Building images isn’t possible without this.

However, all containers share the kernel of their machine. A vulnerability in
the kernel or in the container engine could allow a job to break out. What
that means for you depends on the code you run:

- If the code comes from people with write access, containers protect other
  jobs and the machine from mistakes and leftovers.
- If the code comes from outside, a container isn’t enough for a machine that
  matters to you. That’s why runners don’t take such jobs until an admin
  allows it for one of them.

## A runner for code from outside

1. Use a machine that does nothing else, ideally a virtual machine that you
   can throw away. It can be on the same computer as Slath, because it has a
   kernel of its own. A runner directly on Slath’s machine never gets code from
   outside.
2. Run Podman without root privileges. `slath-runner doctor` warns you if the
   engine runs as root.
3. Give the machine a network where it can reach your Slath server and the
   internet, but nothing else of yours.
4. Register the runner with `--ephemeral` so that it only takes one job, and
   create a new machine for the next one. This way, everything that a job
   leaves behind is gone.
5. Allow code from outside when you create the registration token. There’s a
   checkbox for this on the page. If a script creates your machines, it can
   send `{"accept_external_jobs": true}` in the body of
   `POST /api/v1/repos/{ns}/{repo}/ci/runners/registration-token`. The script
   needs an API token for this, but the machines only get the registration
   token. For an existing runner, there’s a button on its page.
6. Keep the kernel and the container engine up to date.

## Runners without containers

If you register a runner with `--host`, its jobs run directly on the machine,
which is useful if they have to test its hardware, for example. These jobs can
do everything that the runner’s user can, and what they leave behind stays on
the machine. Such a runner never gets code from outside: the server doesn’t
offer it any, and the runner would refuse it.

You should use a machine and a user that aren’t needed for anything else. On a
Mac, you can’t avoid this, because
[macOS doesn’t have containers](runner-setup.md#why-a-mac-has-no-containers).
A few programs can also [keep running](runner-setup.md#on-a-mac) there after
their job has ended.

You can’t register such a runner on the machine that Slath runs on, because
nothing would keep the jobs away from it.

## Scripts and actions

Slath protects your workflows from some common attacks:

- Values from outside never become part of a script. `${{ }}` in `run` is an
  error, so nobody can run a command by hiding it in the title of a merge
  request. [`slath ci lint --fix`](features.md#checking-a-workflow) moves such
  values into variables for you.
- Actions are pinned to a commit and only come from
  [your own server](actions.md), so nobody can change what your builds run by
  moving a tag.
- Secrets are hidden in the log wherever their value appears. But a job could
  still change the form of a secret and print it, so you should only give
  secrets to repositories whose writers you trust.

## Reporting a vulnerability

If you find a security problem, please tell us
[in private](https://github.com/slath-org/slath/security/policy) instead of
opening an issue.
