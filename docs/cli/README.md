<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# The `slath` command

Everything that Slath does on a server is in one program. This page lists its
commands and says where you can read more. `slath <command> --help` explains
all options of a command.

## On the server

These commands need the configuration, so run them as the user `slath`:
`sudo -u slath slath admin create-user …`. Only `slath setup` needs root
privileges. With Docker Compose, the same is
`docker compose exec slath slath admin create-user …`, or
`docker compose run --rm slath admin create-user …` while the server isn’t
running. If your configuration isn’t in `/etc/slath/slath.toml`, name it with
`--config` or in the variable `SLATH_CONFIG`.

| Command | What it does |
|---|---|
| `slath setup` | [Installs Slath](../admin/install.md) on a machine with systemd. `--check` only says what it would do. With `--listen`, `--ssh-port`, and `--binary`, you choose another address for the server, another SSH port, and another place of the program |
| `slath serve` | Runs the server. Normally, systemd or your container does this |
| `slath doctor` | [Looks for problems](../admin/doctor.md) and says how to solve them |
| `slath config check`, `slath config migrate` | Checks the [configuration](../admin/configuration.md), and replaces settings that have a new name |
| `slath upgrade`, `slath migrate` | [Upgrades](../admin/upgrading.md) the database. The server also does this when it starts |
| `slath backup create`, `slath backup restore` | Makes a [backup](../admin/backup.md), and restores it |
| `slath fsck` | Compares the [repositories](../admin/repositories.md) with the database. `--reconcile` records what was changed without Slath, and `--repo` checks a single one |
| `slath healthcheck` | Says with its exit code whether the server is ready, for containers. `--addr` names another address, and `--ssh` checks an SSH server instead |
| `slath version` | Says which version of Slath and Git you have. `--json` prints it for scripts |
| `slath docs build` | Writes this documentation as files |

And these are for people, bots, and keys:

| Command | What it does |
|---|---|
| `slath admin create-user`, `delete-user` | Creates and deletes an [account](../admin/accounts.md) |
| `slath admin reset-password`, `reset-mfa`, `add-email` | Helps somebody who can’t sign in anymore, or whose address you want to confirm yourself |
| `slath admin create-bot`, `slath admin bot` | Creates a [bot](../user/bots.md), and stops or freezes bots |
| `slath admin apply` | Creates everything that’s in a [file](../admin/bootstrap.md) |
| `slath admin gen-key`, `rotate-key` | Creates a [master key](../admin/secrets.md), and encrypts all secrets with a new one. `--batch` says how many at a time |
| `slath admin replace-identity-keys` | Replaces the keys that sign the [identities of CI jobs](../ci/identities.md) |
| `slath admin send-test-email` | Sends an [email](../admin/email.md) to see if this works |
| `slath admin actions-mirror sync` | Copies an [action](../ci/actions.md) to your server |
| `slath admin background-migrations` | Shows the work that goes on [after an upgrade](../admin/upgrading.md) (`list`), stops and continues it (`pause`, `resume`), repeats what has failed (`retry`), or does all of it at once (`run`) |

There are three more, `slath hook`, `slath ssh-keys`, and `slath ssh-serve`,
but these are only for Git and for the SSH server.
[Architecture](../dev/architecture.md#processes-and-trust-boundaries) says what
they do.

## In a repository

You can use these on your own computer. They don’t need a server or a
configuration:

| Command | What it does |
|---|---|
| `slath ci lint` | [Checks workflows](../ci/features.md#checking-a-workflow) and corrects some problems with `--fix` |
| `slath ci pin` | Replaces the versions of actions with [the exact commits](../ci/actions.md) |
| `slath ci plan` | Says [which jobs would run](../ci/features.md#seeing-what-would-run) |
| `slath ci run` | [Runs the jobs](../ci/features.md#running-jobs-on-your-own-machine) in containers on your computer |

## Output for scripts

Most commands have the option `--output json` (`--output-format json` for
backups, because `--output` is the folder there). They then print one JSON
document, and `slath ci run` one per line while it’s working. If a command
fails, its exit code isn’t zero.

For the following commands, a [JSON Schema](https://json-schema.org/) describes
this document. You can rely on these: later versions only add fields. If we
ever have to rename or remove one, the upgrade notes say so.

| Command | Schema |
| --- | --- |
| `slath doctor` | [doctor.schema.json](doctor.schema.json) |
| `slath version` | [version.schema.json](version.schema.json) |
| `slath setup` | [setup.schema.json](setup.schema.json) |
| `slath migrate` | [migrate.schema.json](migrate.schema.json) |
| `slath upgrade` | [upgrade.schema.json](upgrade.schema.json) |
| `slath backup create` | [backup-create.schema.json](backup-create.schema.json) |
| `slath backup restore` | [backup-restore.schema.json](backup-restore.schema.json) |
| `slath fsck` | [fsck.schema.json](fsck.schema.json) |
| `slath config check` | [config-check.schema.json](config-check.schema.json) |
| `slath config migrate` | [config-migrate.schema.json](config-migrate.schema.json) |
| `slath ci lint` | [ci-lint.schema.json](ci-lint.schema.json) |
| `slath ci pin` | [ci-pin.schema.json](ci-pin.schema.json) |
| `slath ci plan` | [ci-plan.schema.json](ci-plan.schema.json) |
| `slath ci run` | [ci-run.schema.json](ci-run.schema.json) |
| `slath admin actions-mirror` | [admin-actions-mirror.schema.json](admin-actions-mirror.schema.json) |
| `slath admin add-email` | [admin-add-email.schema.json](admin-add-email.schema.json) |
| `slath admin apply` | [admin-apply.schema.json](admin-apply.schema.json) |
| `slath admin create-bot` | [admin-create-bot.schema.json](admin-create-bot.schema.json) |
| `slath admin create-user` | [admin-create-user.schema.json](admin-create-user.schema.json) |
| `slath admin delete-user` | [admin-delete-user.schema.json](admin-delete-user.schema.json) |
| `slath admin reset-mfa` | [admin-reset-mfa.schema.json](admin-reset-mfa.schema.json) |
| `slath admin reset-password` | [admin-reset-password.schema.json](admin-reset-password.schema.json) |
| `slath admin send-test-email` | [admin-send-test-email.schema.json](admin-send-test-email.schema.json) |
| `slath admin rotate-key` | [admin-rotate-key.schema.json](admin-rotate-key.schema.json) |
| `slath admin replace-identity-keys` | [admin-replace-identity-keys.schema.json](admin-replace-identity-keys.schema.json) |
| `slath admin bot` | [admin-bot.schema.json](admin-bot.schema.json) |
| `slath admin background-migrations` | [admin-background-migrations.schema.json](admin-background-migrations.schema.json) |

The commands of `slath admin` print `"ok": true` if they’ve worked, and
otherwise `{"ok": false, "error": "…"}`. With `rotate-key`, `false` can also
mean that some secrets are still encrypted with the old key. With
`background-migrations`, `"ok": true` only means that Slath could list them,
and the command fails if one of them has. `gen-key` only prints the key.
