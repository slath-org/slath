<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Diagnosing an installation

`slath doctor` checks your installation and tells you what’s wrong and how to
fix it. It doesn’t change anything, it only needs the privileges of the service
account, and it never prints secrets. The only address it contacts is the
public URL of your own server.

```sh
sudo -u slath slath doctor                  # systemd
docker compose exec slath slath doctor      # Compose
slath doctor --output json                  # for monitoring
```

The command exits with status 1 if a check has failed. Warnings don’t change
the status. The JSON output follows `docs/cli/doctor.schema.json`. It contains
`ok` and a list of checks, each with a `code`, a `status` (`ok`, `warn`,
`fail`), a `detail`, and a `fix`. If you use it for monitoring, please look at
the codes and not at the texts, because only the codes stay the same.

These are the codes and what they check:

| Code | What it checks |
|---|---|
| `config.invalid` | The configuration file can be loaded |
| `config.deprecated` | The configuration has no deprecated keys. `slath config migrate` rewrites them for you |
| `git.version` | The configured Git exists and is new enough |
| `storage.writable` | The data directory is writable |
| `ssh.boundary` | The group of the SSH login can reach the IPC socket and nothing else, which means neither the data directory, nor the master key, nor the files with the database URL and with passwords |
| `db.unreachable` | PostgreSQL answers at the configured URL |
| `keys.unreadable` | The master key and any old keys can be loaded |
| `check.other` | Anything else that `slath config check` looks at |
| `keys.missing` | The keys that your stored secrets were encrypted with are the configured ones. If this fails after a restore, the wrong master key is in place (see [Backup and restore](backup.md#restore)) |
| `disk.low` | There’s enough free space on the file system of the data directory. You get a warning below 15%, and the check fails below 5% or 1 GiB |
| `backup.none`, `backup.stale` | There’s a backup in the backup directory, and it’s at most a week old, or two days if you’ve scheduled backups |
| `backup.failed` | The last scheduled backup has worked. Otherwise, the check fails and tells you why |
| `repo.health` | The last maintenance run of every repository has worked, and none has more than 50 packs or 10,000 loose objects left. Otherwise, you get a warning that names up to 10 of them (see [Maintenance](repositories.md#maintenance)) |
| `tzdb.stale` | The time zone database that’s built into Slath isn’t older than the one of your system. If it is, the rules of some zone have changed, and you get a warning. Slath never uses the system’s database, so you should update Slath. `slath serve` logs the same warning when it starts |
| `schema.state` | The database schema matches this version. If it’s older, a restart updates it |
| `postgres.superuser` | Slath’s database role isn’t a superuser, because it should only own Slath’s database. Otherwise, you get a warning |
| `update.*` | An update would work. These are the same checks as in `slath upgrade --check`: PostgreSQL (a supported major version, and a warning if it lacks the latest security release that Slath knows of) and its extensions, Git, the version you’re coming from, manual steps that are required, the configuration, the data directory, and the upgrade lock |
| `tls.expiry`, `tls.trust`, `tls.unreachable` | If your public URL uses `https`, the certificate is valid for at least 14 more days, and the public root certificates trust it. With a private certificate authority, you get a warning |
