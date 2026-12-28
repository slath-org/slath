<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: AGPL-3.0-or-later
-->
# Secrets and the master key

Slath stores passwords and access tokens only as hashes. Secrets it must be
able to read again (two-factor seeds, webhook secrets, CI secrets, the keys
that sign the identities of CI jobs, queued emails, and the credentials of a
running import) are encrypted with
AES-256-GCM under a key derived from the **master key**
(`secrets.master_key_file`). A database dump on its own contains no
readable secret.

Agents' context records are encrypted too: each record's content is a file
in the blob store, encrypted with a key of its own, and that key is
encrypted with the master key in the database. Backups contain both, so a
restore needs the master key to read them. Rotating the master key
re-encrypts only those small keys, not the files. Deleting a record, by
hand or when its repository's retention ends, deletes its key with it, so
its content is unreadable at once and its file goes with the next cleanup
of unused files. Backups taken before still hold it until you delete them.

What the master key protects, and where each part is kept:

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

Each encrypted value records the ID of the master key that sealed it. The
key itself never enters the database or a backup: back up the key file
separately (see [backup](backup.md)).

## Rotating the master key

1. Generate a new key next to the old one:

   ```sh
   slath admin gen-key --output /etc/slath/master.key.new
   ```

2. In the configuration, point `secrets.master_key_file` at the new file and
   list the old one under `secrets.old_key_files`:

   ```toml
   [secrets]
   master_key_file = "/etc/slath/master.key.new"
   old_key_files = ["/etc/slath/master.key"]
   ```

3. Restart `slath serve`. New secrets are now sealed with the new key, and
   existing ones are still readable with the old key.

4. Re-encrypt everything:

   ```sh
   slath admin rotate-key
   ```

   The command re-encrypts value by value. It is safe to interrupt and run
   again; values already under the new key are skipped. When every value
   uses the new key, it marks the old key as retired and says so.
   Queued emails and import credentials aren't re-encrypted, as they're
   used within minutes: while one sealed with the old key still waits,
   the command says how many and leaves the key; run it again once
   they're done.

5. Remove the old file from `secrets.old_key_files`, restart, and destroy
   the old key once no backup you might restore still needs it: restoring
   an older backup brings back values sealed with the old key, which then
   need it again.

If a value can't be decrypted (for example because an old key file is
missing), `rotate-key` names the row, exits with status 1, and retires
nothing.

Rotating the master key also signs the CSRF tokens of open pages with a new
key, so forms opened before the restart have to be reloaded.

## Keys for the identities of CI jobs

With CI switched on, Slath signs [identities](../ci/identities.md) with which
jobs sign in to other services. The keys for that are in the database,
encrypted with the master key. They renew themselves every 90 days.

If someone else may know them, for example because a backup and the master
key got into the wrong hands, replace them:

```sh
slath admin replace-identity-keys
```

The next job already uses the new key. Services accept the old ones until
they read the list of keys again, mostly within hours. Where that's too
long, remove the rule for this server there until then.
