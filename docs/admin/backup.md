<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: AGPL-3.0-or-later
-->

# Backup and restore

## Create a backup

```sh
slath backup create --output /var/backups/slath/2026-11-01
```

The server keeps running. The command writes into an empty (or new)
directory, readable only by the Slath user:

| Path | Contents |
| --- | --- |
| `manifest.json` | Versions, entity counts, tables, and a SHA-256 checksum for every file |
| `config.toml` | Your configuration, with passwords, secrets, and tokens removed |
| `db/*.copy` | One consistent snapshot of the database |
| `repos/<id>.git/` | Refs and objects of every repository |
| `repos/<id>.refs` | The refs of a repository that uses Git's reftable ref format, one `<object ID> <ref name>` line each |
| `trash/<id>.git/` | The same for deleted repositories that aren't purged yet |
| `blobs/<aa>/<sha256>` | Attachments, files of releases, uploaded avatars, and logos, named by their SHA-256 |
| `ci/logs/<run>/<job>.log`, `.index` | What CI jobs have printed, for as long as their runs are kept |

Artifacts and caches of CI jobs aren't in backups: they can be large, are kept
only for some weeks, and a new run makes them again. After a restore, there
are none.

The database is read in a single snapshot, and Git refs are copied (or
listed through Git, for a repository with the reftable ref format) before
objects, so every copied ref points to objects that are in the backup.
Pushes that land while the backup runs may or may not be included; a restore
reconciles the database with the refs it finds. Attachment and avatar files
are copied after the snapshot; unused files are only deleted after
`limits.blob_grace_period` (24 hours by default), so every file the snapshot
refers to is still there. The exception is an attachment removed by its
uploader or a repository admin, and the files of a release that is
withdrawn: they are deleted at once, so a backup taken just then may list
them without their bytes.

**Backup formats.** A backup whose repositories all use Git's files ref
format, Slath's default, is format 1, which every release since 0.3.0
restores; the backup taken before an upgrade is one, so the previous
release can always restore it. A backup that holds a repository with the
reftable ref format is format 2 and needs Slath 0.5.0 or newer; older
releases refuse it. A restore creates each repository with the ref format
it had.

**Removed attachments stay in older backups.** Removing an attachment
deletes its bytes on the server, but backups taken before still have them,
and restoring such a backup brings the attachment back. If an attachment
was removed because it showed something it shouldn't, delete or re-create
the backups taken before, or remove it again after a restore.

`--include-secrets` keeps passwords in the copied configuration. Use it only
if the backup is stored as safely as the server itself.

**The master key is never part of a backup.** Back up the file named by
`secrets.master_key_file` (or `<data_dir>/instance.key`) separately and keep
it apart from the backups. Without it, a restored instance signs everyone
out and can't decrypt stored secrets.

No `pg_dump` is needed, so the PostgreSQL client version never has to match
the server.

## Scheduled backups

Slath can back itself up every day:

```toml
[backup]
schedule = "03:15"   # daily, in UTC
keep = 7             # newest scheduled backups to keep
```

The server writes `scheduled-<time>` backups into `<data_dir>/backups`
(the `backups` volume in Compose) while it keeps serving, and then deletes
the oldest scheduled ones beyond `keep`. Other backups there, such as the
pre-upgrade ones, aren't touched by this. A failed run leaves no partial
backup; the admin **Health** page and `slath doctor` report it, and the
next day's run tries again.

### Copy backups off the host

Backups on the same disk don't survive the loss of that disk or host. Copy
them somewhere else, for example nightly after the scheduled backup:

```sh
rsync -a --delete /var/lib/slath/backups/ backup-host:/srv/slath-backups/
# or: restic -r sftp:backup-host:/srv/restic backup /var/lib/slath/backups
```

With Compose, the volume is `slath_backups`; `docker run --rm -v
slath_backups:/b:ro -v "$PWD":/out alpine tar -C /b -czf /out/backups.tgz .`
copies it out. Keep the master key apart from these copies, and test a
restore from time to time.

## Restore

1. Install the same or a newer Slath release.
2. Create an empty database and point a configuration file at it and at an
   empty `data_dir`. Copy the master key into place.
3. Run:

   ```sh
   slath backup restore --input /var/backups/slath/2026-11-01
   ```

The restore first checks the whole backup and stops without changing
anything if any file is missing, unlisted, a link, outside the backup, or
fails its checksum. It then loads the database, migrates it to the current
schema, recreates every repository with Slath's own Git configuration
(repository config and hooks are never taken from a backup), copies refs and
objects (a reftable repository's refs are written in one transaction after
its objects, each name and object ID checked by Git), copies attachment and avatar files (each must match its name),
checks each repository's connectivity, reconciles the database with
the restored refs, and prints the counts next to those in the manifest.

```mermaid
flowchart TD
    accTitle: The steps of a restore
    accDescr: slath backup restore first checks every file of the backup against the manifest and that the database and data directory are empty, and stops without changing anything if not. Then it loads and migrates the database, creates each repository fresh, copies objects and refs and checks connectivity, copies attachments, avatars, and CI logs, reconciles the database with the restored refs, and prints the counts next to those in the manifest.

    Start[slath backup restore] --> Check{Every file listed, in place, and its checksum right?}
    Check -->|no| Stop[Stops, nothing changed]
    Check -->|yes| Empty{Database and data directory empty?}
    Empty -->|no| Stop
    Empty -->|yes| Db[Load the database and migrate it]
    Db --> Repos[Create each repository fresh]
    Repos --> Copy[Copy objects and refs, check connectivity]
    Copy --> Blobs[Copy attachments, avatars, and CI logs]
    Blobs --> Fsck[Reconcile the database with the refs]
    Fsck --> Counts[Print the counts next to the manifest]
```

The restore refuses to run against a database or data directory that isn't
empty.
