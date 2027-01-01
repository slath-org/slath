<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Setting up a runner

Runners are the machines that run your CI jobs. A runner connects to your
Slath server and asks for work, so you don’t have to open any ports for it,
and it works fine behind a firewall.

> Runners come with the next release, which this page describes.

## What you need

Before you start, an administrator has to [switch CI on](server.md) for the
server. You also need a machine for the runner:

- It can be the one that Slath runs on, as long as you only run code from
  people you trust. A few things are important then, and
  [the section about it](#on-the-same-machine-as-slath) goes through them.
  Another computer or a virtual machine is safer, because jobs run whatever
  code is in your repositories.
- It can run Linux on x86-64 or ARM64, or macOS 11 or newer on a
  [Mac](#on-a-mac) with Apple silicon. We test it on macOS 15 and 26. On Linux,
  jobs normally run in containers. On a Mac, they always run directly on the
  machine, because [macOS doesn’t have
  containers](#why-a-mac-has-no-containers). If you have a Mac with an Intel
  processor, you can [install Linux on it](#an-older-computer).
- Git has to be installed. To run jobs in containers, you also need Podman or
  Docker. We recommend Podman without root privileges (“rootless”), which is
  the safest option.

Then download `slath-runner`, a single program that doesn’t need any other
files:

```sh
v=0.5.0
name="slath-runner-$v-$(uname -m)-linux"   # on a Mac: slath-runner-$v-aarch64-macos
curl -fLO "https://github.com/slath-org/slath/releases/download/v$v/$name"
sudo install -m 0755 "$name" /usr/local/bin/slath-runner
```

The runner is signed in the same way as the server, so please
[verify the download](../admin/verify.md) before you install it.

### An older computer

If you have an old computer lying around, it can make a good runner. All it
needs is a 64-bit processor and Linux. That includes Macs with an Intel
processor, where Linux is the better choice anyway: your jobs can run in
containers, and you keep getting updates. macOS 26 is the last version for
Intel Macs, and many of them can’t even run that one.

Most Intel Macs from 2018 to 2020 have Apple’s
[T2 chip](https://support.apple.com/en-us/103265). For those, you need a
[version of Linux that supports it](https://wiki.t2linux.org/).

## Set it up

1. Open the CI settings of the repository, organization, or server that the
   runner should work for. In a repository, you find them under *Settings →
   CI*. For an organization, select *CI settings* in its menu, and for the
   whole server, *CI* in the administration. The runner of an organization
   works for all of its repositories.
2. Choose whether jobs should run in containers or directly on the machine,
   and select **Show commands**.
3. Sign in to the machine as the user that the runner should run as, and
   paste the commands:

   ```sh
   slath-runner register https://git.example.org --token slath_reg_… &&
     slath-runner doctor &&
     slath-runner run
   ```

   The first command registers the runner, the second one checks whether the
   machine is ready for jobs, and the third one starts waiting for them. You
   can follow the progress in your browser. If the check finds a problem, it
   tells you how to fix it. After that, continue with
   `slath-runner doctor && slath-runner run`.

   ![The setup of a runner: the three commands with a button that copies them, how long the token in them works, and a bar with the steps Registered, Machine checked, and Connected.](images/runner-setup-light.webp "The commands and how far they are")

4. Select **Run a test job** to see whether everything works. This job only
   writes a file and reads it back. It doesn’t need a repository and doesn’t
   get any secrets.

Please keep the token to yourself. It expires after an hour and only works
once, but anyone who has it could add a runner of their own, and runners
receive your secrets.

## Containers or the machine itself

On Linux, you can choose where your jobs run:

| | In containers | Directly on the machine |
| --- | --- | --- |
| How to choose it | Default on Linux | Register with `--host`, always needed on a Mac |
| Each job starts with | A new container and an empty folder | An empty folder |
| Tools come from | The image named in the workflow | The machine |
| After the job | Everything is removed | The job’s folder is removed, but other changes to the machine stay |
| Jobs with `container` or `services` | Yes | No, they wait for a runner with containers |
| Code of people without write access | Only if you [allow it](security.md#a-runner-for-code-from-outside) | Never |

“The machine” here always means the one the runner is on. If Slath runs there,
too, your jobs have to run in containers.

A job that runs directly on the machine can read and change everything that
the runner’s user can. You should therefore use a machine that isn’t needed
for anything else, and only run jobs for repositories whose writers you
trust. [Security of CI](security.md) explains how much protection containers
offer.

You can’t change this for an existing runner. If you want to switch, register
it again.

### Why a Mac has no containers

You can install Docker, Podman, or Apple’s `container` on a Mac, but all of
them start a virtual machine with Linux and run the containers in there. A
job in such a container can’t use Xcode or test a Mac app, and that’s usually
why you’d want a Mac as a runner in the first place. macOS itself doesn’t
have containers.

For jobs that need macOS, register the Mac with `--host`, as described
[below](#on-a-mac). If you want to run Linux jobs on a Mac, create a virtual
machine with Linux and set up the ARM64 version of the runner for Linux in
it. The jobs then run in containers as usual.

## On the same machine as Slath

You don’t need a second computer to use CI. A runner can share the machine with
Slath if it only runs code from people with write access to your repositories.
You trust them with your code anyway, and the containers keep their mistakes
away from Slath.

A container isn’t a perfect wall, though. If a job breaks out of it, it can do
everything that the runner’s user can. That’s why the runner needs a user that
has no access to Slath and can’t become root:

1. Create the user, for example with
   `sudo useradd --create-home slath-runner`. Don’t add it to the group
   `docker`. Everybody in that group can become root without a password.
2. Install Podman. It runs containers without root privileges, and it doesn’t
   matter if Slath itself runs in Docker on the same machine.
3. Sign in as the new user, for example with
   `sudo machinectl shell slath-runner@`, and [set up the runner](#set-it-up).
   On Debian and Ubuntu, `machinectl` is in the package `systemd-container`.
   Choose containers for the jobs.
4. Leave some memory for Slath. By default, a job can use 90% of the machine’s
   memory. In the
   [runner’s configuration](runner-configuration.md), you can set a lower limit,
   for example half of it:

   ```toml
   # ~/.config/slath-runner/config.toml, on a machine with 16 GiB
   [container]
   memory_mib = 8192
   ```

`slath-runner doctor` checks all of this. It notices by itself that Slath runs
on the same machine, and so does the server, which then follows two rules that
you can’t switch off:

- The runner never gets code from people without write access, not even after
  you’ve approved it. Such jobs wait for a runner on another machine.
- You can’t register a runner there with `--host`, because nothing would keep
  its jobs away from Slath.

If scripts in your jobs call Slath’s API or push to Slath, its address
(`server.public_url`) has to contain a name, such as `https://git.example.org`,
and the runner needs rootless Podman 5.3 or newer. With
`http://localhost:3000`, the runner can still check out your code and store
artifacts and caches, because it does that outside the container. Within the
container, however, `localhost` is the container itself, so a script won’t find
Slath there.

If you want to run code from outside, use a virtual machine for it. It can be
on the same computer: a virtual machine has a kernel of its own, so breaking out
of a container only leads into the virtual machine. Slath treats it like any
other computer. [Security of CI](security.md#a-runner-for-code-from-outside)
explains how to set it up.

Slath recognizes the machine by the kernel. That doesn’t work on a Mac, where
Docker runs Slath in a virtual machine with Linux. A runner on that Mac is
outside of it, so please keep in mind that its jobs could still reach Slath’s
files. The same goes for containers of systemd-nspawn, because each of them
pretends to have a kernel of its own.

## Labels

Workflows use labels to choose a runner: a job goes to a runner that has all
the labels in its `runs-on`. Every runner has the label `self-hosted` and
labels for its system and architecture, for example `linux` and `x64`, or
`macos` and `arm64` on a Mac. You can add your own labels with `--label`:

```sh
slath-runner register https://git.example.org --token slath_reg_… --label gpu
```

If you have runners of both kinds, give the ones without containers a label of
their own, and use it in `runs-on` for the jobs that need them. A job that only
asks for `linux` can end up on either kind.

If a job is waiting for a label that none of your runners has, you’ll see
that at the top of the CI settings.

## A new machine for each job

Maybe you have a script or a cloud service that creates a fresh machine for
every job. In this case, register the runner with `--ephemeral`. It then runs
a single job, reports the result, and exits, and the server removes it from
its list of runners.

```sh
slath-runner register https://git.example.org --token "$TOKEN" --ephemeral &&
  slath-runner run
```

Every machine needs its own token. Your script can request one with
`POST /api/v1/repos/{ns}/{repo}/ci/runners/registration-token`, or with the
same path under `/api/v1/orgs/{org}` for an organization. The script needs an
API token for this, but the machines never get to see it.

## Keep it running

The runner only works while its command is running. If you want it to start
together with the machine, set it up as a systemd service. This example is
for a user without root privileges who runs Podman:

```ini
# ~/.config/systemd/user/slath-runner.service
[Unit]
Description=Slath CI runner
Documentation=https://slath.org/docs/

[Service]
ExecStart=/usr/local/bin/slath-runner run
# Jobs that run are ended and reported, then what they left is stopped.
KillMode=mixed
TimeoutStopSec=60
Restart=on-failure
RestartSec=30

[Install]
WantedBy=default.target
```

If the runner is still running in your terminal, stop it with Ctrl+C. Then
start the service:

```sh
systemctl --user enable --now slath-runner
```

A service like this normally ends when its user signs out. To keep it running,
enter this once from an account that may use `sudo`, with the name of the
runner’s user at the end:

```sh
sudo loginctl enable-linger slath-runner
```

## On a Mac

On a Mac, jobs run
[directly on the machine](#containers-or-the-machine-itself) and use the
tools that are installed there. They can do everything the runner’s user can,
and any changes outside of their folder stay. It’s best to use a Mac that
isn’t needed for anything else, and to create a separate user for the runner.

1. Install Git, for example with `xcode-select --install`. If the folder
   `/usr/local/bin` doesn’t exist yet, create it with
   `sudo mkdir -p /usr/local/bin` before you install the runner.
2. Set up the runner as described [above](#set-it-up) and register it with
   `--host`.
3. To start the runner automatically when its user signs in, save this file
   as `~/Library/LaunchAgents/org.slath.runner.plist`:

   ```xml
   <?xml version="1.0" encoding="UTF-8"?>
   <!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
   <plist version="1.0">
   <dict>
     <key>Label</key>
     <string>org.slath.runner</string>
     <key>ProgramArguments</key>
     <array>
       <string>/bin/sh</string>
       <string>-c</string>
       <string>exec /usr/local/bin/slath-runner run 2>>"$HOME/Library/Logs/slath-runner.log"</string>
     </array>
     <!-- Where jobs find tools; the first one is Homebrew's. -->
     <key>EnvironmentVariables</key>
     <dict>
       <key>PATH</key>
       <string>/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin</string>
     </dict>
     <key>RunAtLoad</key>
     <true/>
     <!-- After an error it starts again. -->
     <key>KeepAlive</key>
     <dict>
       <key>SuccessfulExit</key>
       <false/>
     </dict>
     <key>ThrottleInterval</key>
     <integer>30</integer>
     <!-- Jobs that run are ended and reported first. -->
     <key>ExitTimeOut</key>
     <integer>60</integer>
     <!-- Without this, macOS slows jobs down in favor of other programs. -->
     <key>ProcessType</key>
     <string>Interactive</string>
   </dict>
   </plist>
   ```

   If the runner is still running in your terminal, stop it with Ctrl+C. Then
   load the file:

   ```sh
   launchctl bootstrap "gui/$(id -u)" ~/Library/LaunchAgents/org.slath.runner.plist
   ```

The runner works as long as its user is signed in. That way, jobs can also
test apps that open windows. If the Mac should carry on by itself after a
restart, turn on automatic login. To stop the runner, use
`launchctl bootout "gui/$(id -u)/org.slath.runner"`.

At the end of a job, the runner also stops programs that the job has left
running. It recognizes them by their parent process, their process group, or
a marker in their environment. There are a few exceptions: some programs that
come with macOS, such as `ssh-agent`, lose all three when they move to the
background. If your job starts one of them, stop it in a last step with
`if: always()`.

## Where its files are

The runner uses the folders for the whole machine if they exist or if it runs
as root. Otherwise, it uses the folders of its user.

| | For the whole machine | For its user |
| --- | --- | --- |
| [Configuration](runner-configuration.md) | `/etc/slath-runner/config.toml` | `~/.config/slath-runner/config.toml` |
| Credential and jobs | `/var/lib/slath-runner` | `~/.local/state/slath-runner` |

The runner’s credential is stored in `runner.json`. Only the runner’s user can
read this file.
