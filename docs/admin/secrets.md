<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Secrets and the master key

Slath only stores hashes of passwords and access tokens, so nobody can read
them from the database. There are some other secrets that Slath has to be able
to read again: the seeds for two-factor authentication, webhook secrets, CI
secrets, the keys that sign the identities of CI jobs, emails that are waiting
to be sent, and the credentials of an import that’s running. Slath encrypts
these with AES-256-GCM and a key that it derives from the **master key**
(`secrets.master_key_file`). If someone only has a copy of your database, they
can’t read any secrets.

The context records of agents are encrypted as well. The content of each record
is a file with a key of its own, and this key is stored in the database, where
it’s encrypted with the master key. If someone deletes a record or its
retention period ends, Slath deletes its key at the same time. From this moment
on, nobody can read the content anymore, and the file itself goes with the next
cleanup. Backups from before still contain the record until you delete them.

This diagram shows what the master key protects, and where each part is stored:

```mermaid
flowchart TD
    accTitle: What the master key protects
    accDescr: The master key file is never in the database or a backup. Keys derived from it sign forms, API cursors, and unsubscribe links, and encrypt the secrets in the database: two-factor seeds, webhook secrets, CI secrets, keys for identities of CI jobs, queued emails and import credentials, and the keys of context records. Each context record key encrypts the file of its record in the blob store.

    Key[Master key file, never in a backup] --> Sign[Signing keys for forms, API cursors, unsubscribe links]
    Key --> Enc[Encryption key derived from it]
    subgraph Db [Database]
        Seeds[Two-factor seeds, webhook and CI secrets, keys for identities of CI jobs]
        Jobs[Queued emails, import credentials]
        RecKeys[Context record keys]
    end
    Enc --> Seeds
    Enc --> Jobs
    Enc --> RecKeys
    RecKeys --> Files[Context record files in the blob store]
```

The master key itself is never in the database or in a backup, so please [back
it up](backup.md) separately. You need it to restore a backup. Slath also
stores the ID of the master key next to each encrypted value, so it knows which
key belongs to it.

## Rotating the master key

If you want to replace the master key, follow these steps:

1. Generate a new key next to the old one:

   ```sh
   slath admin gen-key --output /etc/slath/master.key.new
   chown slath:slath /etc/slath/master.key.new
   ```

   The second command is needed because only root can write to this folder, but
   the server runs as `slath` and has to read the key. With Docker Compose, put
   the new key into `/var/lib/slath/` instead, which is where the old one is:

   ```sh
   docker compose run --rm slath admin gen-key --output /var/lib/slath/master.key.new
   ```

2. Change your configuration. Set `secrets.master_key_file` to the new file,
   and add the old one to `secrets.old_key_files`:

   ```toml
   [secrets]
   master_key_file = "/etc/slath/master.key.new"
   old_key_files = ["/etc/slath/master.key"]
   ```

3. Restart `slath serve`. It now uses the new key for new secrets, and it can
   still read the existing ones with the old key.

4. Encrypt everything again with the new key:

   ```sh
   slath admin rotate-key
   ```

   You can interrupt this command and run it again, because it skips everything
   that already uses the new key. Once all values use the new key, it marks the
   old one as retired and tells you so. It doesn’t touch queued emails and
   import credentials, because Slath only needs them for a few minutes. If some
   of them still need the old key, the command tells you how many. In this
   case, run it again a little later.

   The files of context records don’t have to be encrypted again. Only their
   small keys in the database change.

5. Remove the old file from `secrets.old_key_files` and restart Slath. If you
   restore an older backup, you need the old key again, so only destroy it once
   you don’t need these backups anymore.

If `rotate-key` can’t decrypt a value, for example because an old key file is
missing, it tells you which row it is and exits with status 1. The old key
isn’t retired in this case.

The new master key also applies to the CSRF tokens of forms. If someone has
opened a form before the restart, they have to reload the page.

## Keys for the identities of CI jobs

If you’ve turned on CI, Slath signs [identities](../ci/identities.md) that jobs
can use to sign in to other services. The keys for this are in the database,
encrypted with the master key, and Slath renews them every 90 days.

If someone else might know these keys, for example because a backup and the
master key got into the wrong hands, you should replace them:

```sh
slath admin replace-identity-keys
```

The next job already uses the new key. However, other services accept the old
ones until they read the list of keys again, which most of them do within a few
hours. If that’s too long for you, remove the rule for your Slath server there
until then.
