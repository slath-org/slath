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
- **A machine of its own,** never the one of your Slath server. A virtual
  machine is fine.
- **Linux** on x86-64 or ARM64.
- **Git,** and **Podman or Docker** if jobs run in containers. Podman
  without root's rights is the safest choice.
- **`slath-runner`,** one program without other files:

  ```sh
  v=0.5.0
  name="slath-runner-$v-$(uname -m)-linux"
  curl -fLO "https://github.com/slath-org/slath/releases/download/v$v/$name"
  sudo install -m 0755 "$name" /usr/local/bin/slath-runner
  ```

  It's signed like the server, so [verify it](../admin/verify.md) first.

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
| Chosen with | nothing, it's the usual way | `--host` |
| Each job gets | a new container and an empty folder | an empty folder |
| Tools come from | the image that the workflow names | the machine |
| What a job leaves behind | is removed | stays, outside its folder |
| Code of people without write access | if you [allow it](security.md#a-runner-for-code-from-outside) | never |

A runner can't change this later. Register it again instead.

[Security of CI](security.md) says what a container protects you from.

## Labels

A job names labels in `runs-on` and goes to a runner that has all of them.
Each runner has its system and architecture, such as `linux` and `x86_64`,
and `self-hosted`. Give it more with `--label`:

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

## Where its files are

| | With `/etc/slath-runner` or `/var/lib/slath-runner`, or as root | Otherwise |
| --- | --- | --- |
| [Configuration](runner-configuration.md) | `/etc/slath-runner/config.toml` | `~/.config/slath-runner/config.toml` |
| Credential and work | `/var/lib/slath-runner` | `~/.local/state/slath-runner` |

The credential is in `runner.json`, which only the runner's user may read.
