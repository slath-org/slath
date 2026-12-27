<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Configuring a runner

A runner works without a configuration. To change how many jobs it takes or
what each may use, write a file on its machine and start the runner again.

> Runners come with the next release, which this page describes.

The file is `/etc/slath-runner/config.toml`, or
`~/.config/slath-runner/config.toml` if there's no `/etc/slath-runner`:

```toml
# Up to 4 jobs at once, each with 2 processors and 4 GiB of memory
jobs = 4

[container]
image = "debian:13"
cpus = 2
memory_mib = 4096
```

The page of the runner in the CI settings shows what counts. Nobody can
change it there: whoever takes over the server must not get into your
machines.

## Settings

A name that isn't here is an error, so a typing mistake never goes
unnoticed.

| Setting | What it does | Without it |
| --- | --- | --- |
| `jobs` | How many jobs run at once | 1 |
| `state_dir` | Where the credential, copies of repositories, and the folders of jobs are | `/var/lib/slath-runner` or `~/.local/state/slath-runner` |
| `ca_file` | A file with certificates (PEM) to trust instead of the usual ones, for a server with one of your own | The public ones that browsers trust |

### `[container]`

| Setting | What it does | Without it |
| --- | --- | --- |
| `engine` | `podman` or `docker` | The first that's there, in this order |
| `image` | For jobs whose workflow names none | `debian:13` |
| `memory_mib` | Memory of each container, in MiB | 90% of the machine's, divided by `jobs` |
| `cpus` | Processors of each container, such as `1.5` | All |
| `processes` | How many processes a container can have | 4096 |
| `disk_mib` | What all containers of a job can write together, in MiB | 20480 |
| `may_change_users` | Lets programs in a container become another user there | `false` |

## Installing packages in a job

`apt-get install` and most databases change users while they work, which
a container may not do unless you allow it:

```toml
[container]
may_change_users = true
```

That gives containers five of the rights that Podman and Docker usually
give all of them. The log says so if a service ended for the lack of them.
An image that already has what the job needs works without, and starts
faster.

## How many jobs?

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"curve": "basis", "wrappingWidth": 400, "nodeSpacing": 22, "rankSpacing": 36, "padding": 12}}}%%
flowchart LR
    accTitle: How to find the number of jobs
    accDescr: If jobs wait, look at the machine. If it has processors and memory to spare, raise the number of jobs. If not, add another runner.
    classDef client fill:#6F8F7F14,stroke:#6F8F7F,stroke-width:1.5px,rx:10,ry:10;
    classDef server fill:#4A5E55,stroke:#6F8F7F,stroke-width:1.5px,color:#FFFFFF,rx:10,ry:10;

    Wait("Jobs wait<br/>for a runner"):::client
    Look{"Processors and<br/>memory to spare?"}:::client
    More("Raise jobs"):::server
    Another("Add a runner"):::server

    Wait --> Look
    Look -->|yes| More
    Look -->|no| Another

    linkStyle default stroke:#6F8F7F,stroke-width:1.5px
```

The CI settings show how long jobs waited in the last 24 hours. If they
wait although the machine has room, raise `jobs`. Otherwise, add a runner.

Without other settings, jobs share the memory evenly. They may all use every
processor, which is fine as long as they aren't busy at the same time.

## Another firewall for Podman

Podman's networks need the kernel's modules for nftables. If the machine
doesn't have them, `slath-runner doctor` says so. Load them, or choose
another way in `~/.config/containers/containers.conf`:

```toml
[network]
firewall_driver = "iptables"
```
