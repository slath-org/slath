<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Backup and restore

## Create a backup

You can create a backup while the server is running:

```sh
slath backup create --output /var/backups/slath/2026-11-01
```

With Docker Compose, write it into the `backups` volume and copy it from there:

```sh
docker compose exec slath \
    slath backup create --output /var/lib/slath/backups/2026-11-01
docker compose cp slath:/var/lib/slath/backups/2026-11-01 .
```

The command needs a folder that’s empty or doesn’t exist yet. Only the Slath
user can read it afterwards. This is what you’ll find in it:

| Path | Contents |
| --- | --- |
| `manifest.json` | Versions, entity counts, tables, and a SHA-256 checksum for every file |
| `config.toml` | Your configuration, without passwords, secrets, and tokens |
| `db/*.copy` | A consistent snapshot of the database |
| `repos/<id>.git/` | Refs and objects of every repository |
| `repos/<id>.refs` | The refs of a repository that uses Git’s reftable format, with one `<object ID> <ref name>` line for each |
| `trash/<id>.git/` | The same for deleted repositories that haven’t been purged yet |
| `blobs/<aa>/<sha256>` | Attachments, files of releases, uploaded avatars, and logos, named by their SHA-256 |
| `ci/logs/<run>/<job>.log`, `.index` | What CI jobs have printed, for as long as their runs are kept |

Artifacts and caches of CI jobs aren’t part of a backup. They can be large,
they’re only kept for some weeks, and a new run creates them again. After a
restore, there are none.

**The master key is never part of a backup, either.** Please back up the file
from `secrets.master_key_file` (or `<data_dir>/instance.key`) separately, and
keep it apart from the backups. If you lose it, a restored instance can’t
decrypt the stored secrets, and it signs everyone out.

Slath removes the passwords from the copy of your configuration. If you want to
keep them, use `--include-secrets`, but only if you store the backup as safely
as the server itself.

You don’t need `pg_dump`, so it doesn’t matter which version of the PostgreSQL
client you have.

### What happens to changes during a backup

Slath reads the database in a single snapshot. It copies the refs of each
repository before its objects, so all objects that a ref needs are in the
backup. If someone pushes while the backup is running, the push may or may not
be included, and a restore adjusts the database to the refs that it finds.

The files of attachments and avatars are copied after the snapshot. Slath only
deletes unused files after 24 hours (`limits.blob_grace_period`), so all files
that the snapshot needs are still there. There are two exceptions, because
these files are deleted at once: attachments that somebody removes, and files
of a release that’s withdrawn. If this happens during a backup, the backup may
mention them without containing them.

### Removed attachments in older backups

If somebody removes an attachment, Slath deletes its file on the server. Older
backups still contain it, and it comes back if you restore one of them. If an
attachment was removed because it showed something that it shouldn’t have, you
should delete the backups from before or create them again. Otherwise, remove
the attachment again after a restore.

### Backup formats

There are two formats for backups. Format 1 is for repositories that store
their refs in files, which is Slath’s default. Every release since 0.3.0 can
restore it. The backup before an update also uses this format, so the previous
release can always restore it. If a repository uses Git’s reftable format, the
backup has format 2. You need Slath 0.5.0 or newer to restore it, and older
releases refuse it. After a restore, each repository has the same ref format as
before.

## Scheduled backups

Slath can create a backup every day by itself:

```toml
[backup]
schedule = "03:15"   # daily, in UTC
keep = 7             # newest scheduled backups to keep
```

With Docker Compose, this is `SLATH__BACKUP__SCHEDULE: "03:15"` in your
[`compose.override.yml`](configuration.md#with-docker-compose).

While it keeps working, the server writes backups with the name
`scheduled-<time>` to `<data_dir>/backups`, which is the `backups` volume in
Compose. After that, it deletes the oldest scheduled backups if there are more
than you’ve set in `keep`. It doesn’t touch other backups in this folder, such
as those from before an update.

If a backup fails, nothing incomplete is left behind. You’ll see the failure on
the **Health** page of the administration and in `slath doctor`, and Slath
tries again on the next day.

### Copy backups off the host

If your backups are on the same disk as Slath, you lose them together with the
disk. That’s why you should copy them to another place, for example every night
after the scheduled backup:

```sh
rsync -a --delete /var/lib/slath/backups/ backup-host:/srv/slath-backups/
# or: restic -r sftp:backup-host:/srv/restic backup /var/lib/slath/backups
```

With Compose, the volume is called `slath_backups`. You can copy its contents
with
`docker run --rm -v slath_backups:/b:ro -v "$PWD":/out alpine tar -C /b -czf /out/backups.tgz .`

Please keep the master key apart from these copies, and test from time to time
whether you can restore a backup.

## Restore

1. Install the same release of Slath or a newer one.
2. Create an empty database and an empty data directory. Add both to a
   configuration file, and copy the master key to its place.
3. Run the restore:

   ```sh
   slath backup restore --input /var/backups/slath/2026-11-01
   ```

If you use Compose, please follow the steps [below](#restoring-with-compose)
instead.

Before it changes anything, Slath checks the whole backup. It stops if a file
is missing, isn’t listed, is a link, lies outside of the backup, or has the
wrong checksum. It also stops if the database or the data directory isn’t
empty.

After that, it loads the database and updates it to the current schema. It
creates every repository again with Slath’s own Git configuration, because it
never uses hooks or settings from a backup. Then it copies the objects, the
refs, the files of attachments and avatars, and the logs of CI jobs. Git checks
each name and object ID of a reftable repository, and the name of each file has
to match its content. In the end, Slath checks that no objects are missing,
adjusts the database to the restored refs, and prints how many things it has
restored next to the numbers in the manifest.

If the stored secrets were encrypted with another master key than the one that’s
in place, you get a warning with the IDs of both keys. Please copy the right key
to its place before you start Slath. `slath doctor` also tells you about it, as
`keys.missing`.

If you no longer have the key, your repositories, merge requests, and accounts
still work, but you have to renew everything that was encrypted with it:

- People have to set up their second factor again if they use an app for it. You
  can remove the old one with `slath admin reset-mfa`.
- Webhooks and CI jobs need their secrets again.
- CI jobs get their identities again once you’ve run
  `slath admin replace-identity-keys`.
- What agents have recorded about their work stays unreadable.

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

### Restoring with Compose

You need a folder with the files of the [Compose
installation](install.md#docker-compose), a backup such as
`scheduled-20261231T031500Z`, and the master key. The installation has to be
new, without any volumes from before. If you only want to try whether your
backups work, please use another machine.

Only start the database at first. If you start everything, Slath creates a new
master key and fills the database:

```sh
docker compose up -d --wait postgres
```

Then copy the master key and the backup into the volumes. This way, they belong
to Slath’s user, even if the files on your machine belong to someone else:

```sh
docker compose run --rm --no-deps -T --entrypoint sh slath \
    -c 'umask 077; cat > /var/lib/slath/master.key' < master.key

tar -C scheduled-20261231T031500Z -c . |
    docker compose run --rm --no-deps -T --entrypoint sh slath \
    -c 'cd /var/lib/slath/backups && mkdir restore && tar -x -C restore'
```

Now you can restore the backup and start Slath:

```sh
docker compose run --rm --no-deps slath \
    backup restore --input /var/lib/slath/backups/restore
docker compose up -d
```

If everything works, delete the copy, because Slath doesn’t clean it up:

```sh
docker compose exec slath rm -r /var/lib/slath/backups/restore
```
