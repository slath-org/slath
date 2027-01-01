<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Configuring a runner

You don’t have to configure a runner. If you want to change how many jobs it
runs at once, or how much memory and processor time they get, create a
configuration file on its machine and restart the runner.

> Runners come with the next release, which this page describes.

The file is `/etc/slath-runner/config.toml`. If the folder `/etc/slath-runner`
doesn’t exist, the runner uses `~/.config/slath-runner/config.toml` instead.
Here’s an example:

```toml
# Up to 4 jobs at once, each with 2 processors and 4 GiB of memory
jobs = 4

[container]
image = "debian:13"
cpus = 2
memory_mib = 4096
```

You can see a runner’s settings on its page in the CI settings, but you can’t
change them there. This is on purpose: if someone takes over your Slath
server, they shouldn’t get control over your runners’ machines as well.

## Settings

If the file contains a setting that the runner doesn’t know, the runner
reports an error, so you’ll notice typing mistakes right away.

| Setting | What it does | Default |
| --- | --- | --- |
| `jobs` | Number of jobs that run at the same time | 1 |
| `state_dir` | Folder for the runner’s credential, its copies of repositories, and the files of jobs | `/var/lib/slath-runner` or `~/.local/state/slath-runner` |
| `ca_file` | File with certificates (PEM) to trust instead of the usual ones, if your server uses a certificate from your own authority | The public authorities that browsers trust |

### `[container]`

| Setting | What it does | Default |
| --- | --- | --- |
| `engine` | `podman` or `docker` | Podman if it’s installed, otherwise Docker |
| `image` | Image for jobs whose workflow doesn’t name one | `debian:13` |
| `memory_mib` | Memory for each container, in MiB | 90% of the machine’s memory, divided by `jobs` |
| `cpus` | Number of processors for each container, for example `1.5` | All |
| `processes` | Maximum number of processes in a container | 4096 |
| `disk_mib` | How much all containers of a job can write in total, in MiB. What they write into volumes of their image isn’t counted, which is where many databases keep their data | 20480 |
| `may_change_users` | Allows programs in a container to switch to another user inside it | `true` |
| `may_build_images` | Allows jobs to build container images. This includes `may_change_users` and only works with rootless Podman | `false` |

## Installing packages in a job

`apt-get install` and most databases switch to another user while they work.
To make this possible, containers get five of the privileges that Podman and
Docker give to every container by default. If your images already contain
everything your jobs need, you can turn this off:

```toml
[container]
may_change_users = false
```

If a service then fails because it can’t switch users, you’ll find a message
about it in the log.

## Building images in a job

Jobs can build container images without a privileged container and without
access to Podman or Docker on the machine. This only works on runners that use
rootless Podman, and you have to allow it first:

```toml
[container]
may_build_images = true
```

The job runs in the image of [Buildah](https://buildah.io), which can read the
same `Dockerfile` as Docker:

```yaml
on:
  push:
    branches: [main]
jobs:
  image:
    runs-on: linux
    container: quay.io/buildah/stable:v1.46.1-immutable
    env:
      IMAGE: registry.example.org/team/app
    steps:
      - uses: actions/checkout@v6
      - run: buildah --storage-driver overlay build --tag "$IMAGE:$GITHUB_SHA" .
      - run: |
          echo "$PASSWORD" | buildah login --username ci --password-stdin registry.example.org
          buildah --storage-driver overlay push "$IMAGE:$GITHUB_SHA"
        env:
          PASSWORD: ${{ secrets.REGISTRY_PASSWORD }}
```

The steps in your `Dockerfile` can reach the internet and your network, just
like any other job. They run as separate users that only exist during the
build, so they can’t read the job’s files or the environment variables of its
programs. But they can see the command lines of these programs. That’s why the
example passes the password through standard input, and only to the step that
needs it.

Some more tips:

- Your registry can store the layers to speed up later builds. Add
  `--layers`, `--cache-from "$IMAGE/cache"`, and `--cache-to "$IMAGE/cache"`
  to the build, and sign in to the registry before it.
- If your image should work on both ARM and x86-64, build it on one runner of
  each kind and combine the results with `buildah manifest`.
- You can try out such a job on your own machine with
  `slath ci run --may-build-images`.

With this setting, containers get two additional privileges: one for setting
up the users of the image, and one for changing the root folder. They only
apply inside the container’s own user namespace and don’t give a job more
rights on the machine. The services of a job don’t get them.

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

The CI settings show how long jobs had to wait for a runner in the last 24
hours. If they’re waiting even though the machine has processors and memory to
spare, increase `jobs`. If the machine is already busy, add another runner.

By default, the memory is divided evenly between the jobs, but every job can
use all processors. This works well unless all of them are busy at the same
time.

## Using Podman without nftables

Podman needs the kernel modules for nftables to set up its networks.
`slath-runner doctor` tells you if they’re missing on your machine. In that
case, load them, or tell Podman to do without them in
`~/.config/containers/containers.conf`:

```toml
[network]
firewall_driver = "none"
```

If Podman runs without root privileges, containers can still reach the internet
and each other this way, because it doesn’t need rules in the kernel for that.
