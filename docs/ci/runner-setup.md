<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Setting up a runner

A runner is a machine that runs your CI jobs. It asks the server for them,
so it needs no open port, and it can stand behind a firewall.

> Runners come with the next release, which this page describes.

## What you need

- **CI switched on** for the server, which an administrator
  [does once](server.md).
- **A machine of its own.** Never use the one that your Slath server runs
  on, since jobs run code from your repositories. A virtual machine is fine.
- **One of these systems:**
  - **Linux** on x86-64 or ARM64. Jobs run in containers there, or directly
    on the machine if you choose so.
  - **macOS** on a [Mac](#on-a-mac) with Apple's processor. Jobs always run
    directly on it, because
    [macOS has no containers](#why-a-mac-has-no-containers). A Mac with an
    Intel processor works [with Linux on it](#an-older-computer).
- **Git,** and **Podman or Docker** for jobs in containers. Podman without
  root's rights is the safest choice.
- **`slath-runner`,** one program without other files:

  ```sh
  v=0.5.0
  name="slath-runner-$v-$(uname -m)-linux"   # on a Mac: slath-runner-$v-aarch64-macos
  curl -fLO "https://github.com/slath-org/slath/releases/download/v$v/$name"
  sudo install -m 0755 "$name" /usr/local/bin/slath-runner
  ```

  It's signed like the server, so [verify it](../admin/verify.md) first.

### An older computer

A computer that you no longer need can become a runner, if it has a 64-bit
processor and Linux on it. This includes Macs with an Intel processor. Linux
instead of macOS has two advantages there: jobs run in containers, and the
system still gets updates, while macOS 26 is the last version for these Macs
and many of them can't even run that one.

Macs with Apple's [T2 chip](https://support.apple.com/en-us/103265), which are
most of those from 2018 to 2020, need a Linux that is
[made for them](https://wiki.t2linux.org/).

## Set it up

1. Open the CI settings of whoever gets the runner:
   - **a repository:** *Settings → CI*
   - **an organization,** for all of its repositories: *CI* in its menu
   - **the whole server:** *CI* in the administration
2. Choose where jobs run, and select **Show commands**.
3. Copy the commands, and run them on the machine as the user that the
   runner should run as:

   ```sh
   slath-runner register https://git.example.org --token slath_reg_… &&
     slath-runner doctor &&
     slath-runner run
   ```

   They register the runner, check whether jobs can run on the machine, and
   then wait for jobs. The page shows how far they are. If a check fails,
   the output says what to do. After that, continue with
   `slath-runner doctor && slath-runner run`.

   ![The setup of a runner: the three commands with a button that copies them, how long the token in them works, and a bar with the steps Registered, Machine checked, and Connected.](images/runner-setup-light.webp "The commands and how far they are")

4. Select **Run a test job**. It writes a file and reads it again, needs no
   repository, and gets no secrets.

The token works once and for an hour. Whoever has it can add a runner, and
runners get your secrets. So don't send it around.

## Containers, or the machine itself

| | In containers | Directly on the machine |
| --- | --- | --- |
| Chosen with | nothing, it's the usual way on Linux | `--host`, the only way on a Mac |
| Each job gets | a new container and an empty folder | an empty folder |
| Tools come from | the image that the workflow names | the machine |
| What a job leaves behind | is removed | stays, outside its folder |
| Code of people without write access | if you [allow it](security.md#a-runner-for-code-from-outside) | never |

"The machine" is always the runner's own, not the one of your Slath server.
Without containers, nothing keeps a job from what the runner's user can read
and change there. So use a machine that has no other purpose, only for
repositories whose writers you trust.

A runner can't change this later. Register it again instead.

[Security of CI](security.md) says what a container protects you from.

### Why a Mac has no containers

Docker, Podman, and Apple's own `container` work on a Mac, but what runs in
their containers is Linux, in a virtual machine. A job there couldn't use
Xcode, or build and test an app for the Mac, which is what a Mac is needed
for. macOS itself has nothing like containers.

- **For jobs on macOS,** register the Mac with `--host`, as
  [below](#on-a-mac).
- **For jobs on Linux,** set up a virtual machine with Linux on the Mac, and
  the runner for Linux on ARM64 in it. Its jobs run in containers.

## Labels

A job names labels in `runs-on` and goes to a runner that has all of them.
Each runner has its system and architecture, such as `linux` and `x64`,
and `self-hosted`. A Mac has `macos` and `arm64`. Give it more with `--label`:

```sh
slath-runner register https://git.example.org --token slath_reg_… --label gpu
```

If jobs wait for labels that no runner has, the CI settings say so first.

## A new machine for each job

If a script or your cloud makes the machines, register each with
`--ephemeral`. Such a runner takes one job, reports it, and ends. The server
then forgets it.

```sh
slath-runner register https://git.example.org --token "$TOKEN" --ephemeral &&
  slath-runner run
```

Each machine needs a token of its own. The script gets it with
`POST /api/v1/repos/{ns}/{repo}/ci/runners/registration-token`, or the same
under `/api/v1/orgs/{org}` for an organization. The machine never sees the
API token that the script uses for this.

## Keep it running

The runner works as long as its command does. To start it with the machine,
make it a service of systemd. For a user without root's rights, who runs
Podman:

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

```sh
systemctl --user enable --now slath-runner
sudo loginctl enable-linger "$USER"   # also when nobody is signed in
```

## On a Mac

Jobs run [directly on the Mac](#containers-or-the-machine-itself), with the
tools that are installed there. They can do all that the runner's user can,
and what they leave behind stays. So take a Mac, and a user on it, that have
no other purpose.

1. Install Git, for example with `xcode-select --install`. If there's no
   `/usr/local/bin` for the runner yet, create it with
   `sudo mkdir -p /usr/local/bin`.
2. Set the runner up as [above](#set-it-up), with `--host`.
3. Make it a service of the user. Save this as
   `~/Library/LaunchAgents/org.slath.runner.plist`, and start it:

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

   ```sh
   launchctl bootstrap "gui/$(id -u)" ~/Library/LaunchAgents/org.slath.runner.plist
   ```

It works while the user is signed in, so that jobs can also test apps with
windows. Switch on automatic login if the Mac should go on by itself after a
restart. To stop the runner, use
`launchctl bootout "gui/$(id -u)/org.slath.runner"`.

When a job ends, the runner ends what the job has left running. It finds
that by its parent, its group, or a mark in its environment. A few programs
of macOS itself lose all three when they go to the background, such as
`ssh-agent`. End those in a last step with `if: always()`.

## Where its files are

| | With `/etc/slath-runner` or `/var/lib/slath-runner`, or as root | Otherwise |
| --- | --- | --- |
| [Configuration](runner-configuration.md) | `/etc/slath-runner/config.toml` | `~/.config/slath-runner/config.toml` |
| Credential and work | `/var/lib/slath-runner` | `~/.local/state/slath-runner` |

The credential is in `runner.json`, which only the runner's user may read.
