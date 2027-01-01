<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Upgrading Slath

To update Slath, **install the new version and restart it**. You can update
directly from any release since 0.3.0, so you don’t have to install the
releases in between.

- With Docker Compose, set `SLATH_VERSION` in `.env` to the new release, or
  download its `compose.yml`. Then run `docker compose up -d`.
- With systemd, replace the binary with the new one and run
  `systemctl restart slath`. If you’ve followed the [installation
  guide](install.md#systemd), the binary is `/usr/local/bin/slath`. Otherwise,
  `systemctl cat slath` shows you its path in `ExecStart`.

When Slath starts, it notices that the database is older and updates it before
it does anything else:

1. First, it checks whether the update can work. If one of these checks fails,
   or if the release notes list a step that you have to do yourself first,
   Slath **refuses to start** and logs what you have to do. It hasn’t changed
   anything at this point, so you can fix the problem or go on using the old
   version until you have the time.
2. Then it backs up the database and the repositories to
   `<data_dir>/backups/pre-upgrade-<from>-<to>-<time>`, which is in the
   `backups` volume in Compose. After that, it deletes older backups of this
   kind, but keeps the two newest ones (`[upgrade] backups_kept`). Please copy
   your backups to another machine as well. You can turn this backup off with
   `[upgrade] auto_backup = false`, but we don’t recommend it.
3. At the end, it applies the migrations of the database schema, refreshes the
   Git hooks, registers background migrations, and checks the result. You’ll
   find a record of the update under **Administration → Upgrades**.

If something interrupts the start, just start Slath again, and it finishes the
update.

You can also update from a release candidate such as 0.3.0-rc.1 to later
candidates and to the final release. The releases 0.1.x and 0.2.0 were previews
and can’t be upgraded. If you still use one of them, read [Coming from a
preview](#coming-from-a-preview).

### Hearing about new releases

If you set `[upgrade] check_for_updates = true`, Slath looks for new releases
once a day. When there’s one, you’ll see it under **Administration → Health**
and **Upgrades**, with a link to the release notes. Slath never installs
anything by itself.

This is off by default, and Slath doesn’t send any requests then. When it’s on,
Slath asks GitHub for the list of releases of this project. You can set
`[upgrade] feed_url` to a different source that uses the same format.

## With `slath upgrade`

You can also run the update yourself with `slath upgrade`. This is useful if
you want to see what an update would do before you restart, or if people should
still be able to read everything during the update.

Install the new binary and start with a preview. It doesn’t change anything, so
you can run it at any time:

```sh
slath upgrade --check
```

This checks the versions of PostgreSQL and Git, the free disk space for the
backup, your configuration, and whether the data directory is writable. It also
checks that no other upgrade is running and that you can upgrade directly from
your current release. After that, it prints the upgrade notes of all releases
that you skip, including manual steps and background migrations.

Then run the upgrade:

```sh
slath upgrade
```

This is what happens:

1. If one of the checks fails, the command stops before it changes anything.
2. If the server is running, it switches to read-only mode. All pages show a
   banner. People can still browse and clone, but if they try to save or push
   something, they get a message.
3. The command backs up the database and the repositories to
   `<data_dir>/backups/pre-upgrade-<from>-<to>-<time>`. You can choose a
   different place with `--backup-dir`. You can also skip the backup with
   `--no-backup`, but we don’t recommend it.
4. It applies the migrations of the database schema one by one, and shows you
   each of them. A lock makes sure that nothing else does this at the same
   time.
5. It refreshes the Git hooks and registers background migrations, which the
   server runs later while it’s working.
6. It checks the result and records the upgrade under **Administration →
   Upgrades**.

After that, restart `slath serve` with the new version. This also ends the
read-only mode.

```mermaid
flowchart TD
    accTitle: The steps of slath upgrade
    accDescr: If a preflight check fails or a manual step is not confirmed, slath upgrade stops without changing anything. Otherwise a running server turns read-only, the database and repositories are backed up, the migrations are applied one by one, the hooks are refreshed and background migrations registered, and the result is checked and recorded. Restarting slath serve with the new version ends the read-only mode. An interrupted run is finished by running slath upgrade again.

    Check{Preflight checks pass, manual steps confirmed?}
    Check -->|no| Stop[Stops, nothing changed]
    Check -->|yes| Ro[A running server turns read-only]
    Ro --> Backup[Back up the database and repositories]
    Backup --> Mig[Apply the migrations one by one]
    Mig --> Hooks[Refresh hooks, register background migrations]
    Hooks --> Post[Check the result and record the upgrade]
    Post --> Restart[Restart slath serve, read-only ends]
    Backup -.->|interrupted| Again[Run slath upgrade again]
    Mig -.->|interrupted or failed| Again
    Again -.-> Check
```

If the upgrade notes contain a manual step that’s required, do it first and
then confirm it with `--accept-action <id>`. In scripts, or if an agent runs
the upgrade, you can skip the question with `--yes` and get output for programs
with `--output json`.

If the upgrade is interrupted, for example by a power cut, a killed process, or
a failed migration, run `slath upgrade` again. All steps can be repeated, and
it continues where it has stopped. The output also tells you which backup to
restore if you’d rather go back.

Slath doesn’t support downgrades. To go back to the previous version, [restore
the backup](backup.md) from before the upgrade with the previous binary. If you
start an older binary with an upgraded database, it refuses to start and tells
you which backup you need.

### Containers

You can run the same commands in the container:

```sh
docker compose run --rm slath upgrade --check
docker compose run --rm slath upgrade --accept-action <id>   # if the notes require it
```

### Background migrations

If a lot of data has to be migrated, Slath does this in the background, in
small steps while it’s working. This keeps the upgrade itself short. You can
see the progress and the estimated time under **Administration → Upgrades** or
with `slath admin background-migrations list`, and you can pause, resume, or
retry these migrations there. If a feature needs a migration that isn’t
finished yet, it shows a notice.

## PostgreSQL

Please keep PostgreSQL on the newest minor release of its major version. Minor
releases contain fixes for bugs and security problems, and they’re easy to
install, because you only have to replace the program and restart it.
`slath doctor` and `slath upgrade --check` warn you if your server lacks the
latest security release that Slath knows of.

- With Compose, run `docker compose pull postgres && docker compose up -d`. The
  image tag `postgres:18` always stands for the newest 18.x.
- With packages, update PostgreSQL with your package manager and restart the
  service.

The security releases of 2026-11-12 (18.7, 17.12, 16.16, and 15.20) fix a
problem that could damage GIN indexes. After you’ve updated to one of them,
please rebuild the GIN indexes of Slath. People can keep working with Slath in
the meantime:

```sh
psql -d slath -c 'REINDEX INDEX CONCURRENTLY repositories_name_trgm' \
  -c 'REINDEX INDEX CONCURRENTLY repositories_description_trgm' \
  -c 'REINDEX INDEX CONCURRENTLY issues_search' \
  -c 'REINDEX INDEX CONCURRENTLY comments_search' \
  -c 'REINDEX INDEX CONCURRENTLY merge_requests_search'
```

With Compose, use `docker compose exec postgres psql -U slath -d slath -c …`.

### Slath’s role in the database

Slath’s database role should never be a superuser. If it isn’t one, a bug in
Slath can’t take over the database server, and neither can a security problem
in PostgreSQL that needs a privileged role. That’s why `slath setup` creates a
role that only owns Slath’s database. The Compose file does the same for new
installations, where the superuser `postgres` can only sign in through the
socket of the container.

If your role is a superuser, `slath doctor` warns you with
`postgres.superuser`. This is the case if you’ve installed Slath with an older
Compose file, where `slath` is the superuser that comes with the image. You
can’t take these rights away from it, so you have to move Slath to a new
database. Create a backup with `slath backup create`, and restore it into a new
Compose installation with `slath backup restore`.

## Configuration across releases

You can keep using the configuration file from an earlier release. If a release
renames a key, the old name still works for at least two minor releases within
the same major version. Slath logs a warning in this case, and
`slath config check` lists the key. You can update the file like this:

```sh
slath config migrate /etc/slath/slath.toml
```

This replaces old keys with new ones, keeps your comments, and saves the
previous file as `slath.toml.bak`. If you run it again, it doesn’t change
anything. The old names also work in environment variables (`SLATH__…`), but
you have to rename those yourself.

## Changes that may need you

### 0.5.0

- **Merge when ready needs the commit in the API.** If a script or a bot turns
  this on with `PUT …/merge-requests/{n}/auto-merge`, it now has to send
  `expected_head_oid`, in the same way as for merging. This is the `head_oid`
  of the merge request that you’ve looked at. Without it, the answer is `422`.
  Until now, a commit that was pushed at the same moment could be merged
  without anyone having seen it. Nothing changes in the browser. Where it’s
  already turned on, it stays on, for the commit that the merge request has at
  the time of the upgrade.
- **Bots can’t push agent configuration anymore.** Some files can make an agent
  or an editor run something on the machine of the person who opens the
  checkout. Examples are `.claude/`, `.mcp.json`, `.vscode/`, `.devcontainer/`,
  and skills. These files are now [sensitive
  paths](../user/bots.md#sensitive-paths), just like CI workflows. If a bot
  pushes changes to them, Slath rejects the push. On protected branches, a
  merge request that changes them needs the approval of a maintainer. If one of
  your bots takes care of such files, a person has to push its changes from now
  on.
- **API lists refuse unknown filters.** `GET …/issues` and
  `GET …/merge-requests` now answer with `422` if they don’t know the value of
  `state` or `sort`, for example `state=opened`. Until now, they returned the
  open entries in this case, with the newest first. If one of your scripts
  relies on this, please correct it.
- **`slath admin apply` doesn’t run as root anymore.** If the data directory
  belongs to another user, the server couldn’t read the repositories that root
  has created there, so the command now refuses. If one of your scripts calls
  it, have it run as the server’s user, for example with `sudo -u slath`. With
  Docker Compose, nothing changes.

### 0.4.1

- **Some approvals of open merge requests may become stale.** Until now, an
  approval stayed valid if a new version only changed whitespace, or if the
  same lines were in a different place. This is no longer the case. After the
  upgrade, a background migration checks the versions of all merge requests
  again and starts with the open ones. If an approval isn’t valid anymore,
  you’ll see this in the timeline of the merge request, and you should ask for
  another look. Until the migration has reached a merge request, approvals of
  its earlier revisions don’t count. If your branch protection keeps approvals
  no matter what changes, this only affects reviews by owners and by
  accountable people.
- **Some merge requests from private forks wait for consent.** If you open a
  merge request from a repository that fewer people can read, you agree to
  publish its commits. From now on, this consent ends when you can no longer
  push to that repository. You also have to give it if a fork has become less
  visible after the merge request was opened. After the next push to such a
  fork, the merge request stays at its current revision and tells you so, until
  someone who can push to the fork [agrees on its
  page](../user/forks.md#merge-requests-from-a-fork).
- **Pushes take slightly longer.** Slath now syncs all objects and branches to
  the disk before it confirms a push or a merge, so that they survive a power
  cut. A push takes about 13 ms longer on a fast solid-state disk, and more on
  a slow one. You don’t have to change anything, but you can read what the disk
  has to support under [Disks and power loss](install.md#disks-and-power-loss).

### 0.4.0

- **Git 2.56.1 or newer.** Until version 1.0, Slath requires the newest stable
  release of Git, and `slath serve` refuses to start with an older one. The
  container image already contains the right version. If you’ve installed Slath
  in a different way, please update Git first. `slath upgrade --check` tells
  you which version you have.
- **Bots of an organization with one owner count as that owner’s.** The
  statuses of a required check never count if they come from the author of the
  merge request or from one of the author’s bots. This now also applies to bots
  of an organization if the author is its only owner, so such checks no longer
  count for this person’s own merge requests. If you need them, turn on **Only
  one maintainer: their own review counts** in the branch protection rule, and
  name the bot as the reporter of the check (`ci by acme-ci`). Or you can give
  the organization a second owner. `slath upgrade --check` lists this step.
- **Approvals by the person who answers for a bot’s work stop counting.** Each
  merge request now has an accountable person. This is its author, the person
  who has delegated its work order, or the owner of its bot. Their approval no
  longer counts, just as the approval of an author has never counted. If people
  have approved the merge requests of their own bots so far, someone else has
  to do it now. If only one person has write access, you can turn on **Only one
  maintainer: their own review counts**. For open merge requests from the bot
  of an organization, someone with write access has to choose **Take
  responsibility** before they can be marked as ready or merged.
  `slath upgrade --check` lists this step.
- **Bots have a push limit.** A bot can push up to 600 times per hour, over
  HTTP and SSH together. After that, Slath refuses its pushes and says when it
  can try again. There’s no such limit for people. If one of your bots pushes
  more often, for example because many agents share its account, raise
  `[limits] bot_pushes_per_hour` before you upgrade. `slath upgrade --check`
  lists this step.
- **AI involvement is known from the next push on.** In the list of merge
  requests, the views **AI observed** and **AI claimed** only contain merge
  requests that somebody has pushed to since the upgrade. The same is true for
  the filters `observed` and `claimed` of the API. Older commits still show the
  bot that has pushed them, but not the work order. You don’t have to do
  anything.
- **Attached images lose their metadata.** Slath now removes EXIF, XMP,
  comments, and other metadata from new images. Before that, it scans the
  metadata with the rules of push protection. If it finds a secret there and
  push protection blocks secrets, it refuses the image. Images that are already
  there keep their metadata. Slath also refuses images with more than 40
  million pixels, counting all frames of an animation together. If people need
  larger ones, raise `[limits] image_max_pixels`. `slath upgrade --check` lists
  this step.
- **Rules on facts apply to what couldn’t be checked.** A branch protection
  rule can require that a person approves certain facts, such as dependencies,
  deleted tests, or secrets. Such a rule now also applies if Slath couldn’t
  check the fact because of a limit. This happens if a diff is larger than 64
  MiB, if more text was added than `[limits] secret_scan_push_max_bytes`
  allows, or, for sign-offs by bots, if there are more commits than
  `[limits] review_max_commits`. Large merge requests that are already open may
  therefore need the approval of a person now. `slath upgrade --check` lists
  this step.
- **Bazel files are dependency files.** Slath now treats `MODULE.bazel`,
  `MODULE.bazel.lock`, `WORKSPACE`, `WORKSPACE.bazel`, and `WORKSPACE.bzlmod`
  as dependency files, no matter which folder they’re in. They’re part of the
  Dependencies fact and of the built-in path class `dependencies`, so branch
  protection rules for either of them now also apply to these files.
  `slath upgrade --check` lists this step.
- **Repository maintenance changes strategy.** Slath no longer uses `git gc`.
  It now merges packs step by step, and keeps a multi-pack index with a bitmap
  and a commit-graph with changed-path Bloom filters. It repacks everything
  every 30 days (`[maintenance] deep_repack_days`). For each repository, the 30
  days start with the first maintenance after the upgrade, so they aren’t all
  repacked at the same time. Objects that nobody can reach anymore used to stay
  for two weeks. Now they can stay for up to `deep_repack_days` plus two weeks.
  One run can still take up to 1 hour, which you can change with
  `[limits] repo_maintenance_timeout`. `slath doctor` tells you which
  repositories need a look (`repo.health`). You don’t have to do anything.
- **Partial clones with `sparse:oid` filters are refused.** With these filters,
  a client can name a file that the server then has to read as a definition for
  a sparse checkout. `blob:none`, `blob:limit`, and `tree:0` still work, and so
  does `git sparse-checkout` in a clone without blobs. The background migration
  `repo_config_v2` updates the configuration of existing repositories. You
  don’t have to do anything.
- **Merge requests are filtered by project after a background migration.**
  Slath now records which folders each revision changes, so that you can filter
  lists by [project](../user/projects.md). The background migration
  `mr_revision_dirs` does this for older revisions. Until it’s finished, the
  filter may miss some older merge requests, and the list tells you so.
  Repositories with a workspace (Cargo, pnpm, uv, Go) get projects without any
  setup. Nothing else changes for them, and you don’t have to do anything.
- **API conflicts have their own codes.** If an agent or a script can do
  something about a `409`, the `code` now says what has happened, for example
  `head_moved`, `not_open`, `merge_conflicts`, `not_mergeable`, `ended`, or
  `version`. It used to be `conflict`. The answer also contains the current
  state, as described under [When a write
  conflicts](../user/agent-api.md#when-a-write-conflicts). If one of your
  scripts looks for `conflict`, please change it to look for the status `409`
  or for the new codes.
- **MCP takes idempotency keys as an argument.** If a request to `/api/mcp` has
  the header `Idempotency-Key`, the answer is now `400`. Tools that write
  something take the key as their argument `idempotency_key` instead, as
  described under [Retrying a write
  safely](../user/mcp.md#retrying-a-write-safely). If one of your clients sends
  the header, you have to change it.
- **Some request bodies refuse unknown members.** Slath used to ignore members
  that it doesn’t know, so nobody noticed a typo. Now it answers with `422` and
  names the member. This applies to opening a merge request
  (`POST …/merge-requests`), updating one (`PATCH …/merge-requests/<n>`), and
  disclosing AI involvement (`POST …/merge-requests/<n>/disclosure`). If your
  scripts send additional members there, please remove them.

## Coming from a preview

The releases 0.1 and 0.2 were previews, and their databases can’t be upgraded.
If you try it with `slath upgrade`, `slath migrate`, `slath serve`, or
`slath backup restore`, these commands refuse the database and tell you why.
You can move to this version like this:

1. [Install it](install.md) as a new instance next to the preview, with an
   empty database and an empty data directory.
2. Create the users and organizations again. Then bring over each repository,
   either with **Import a repository** (`/-/import`) or with
   `git push --mirror`. For the import, use the HTTPS URL of the preview, and a
   token if the repository is private.
3. Create new access tokens, because the old ones don’t work anymore. People
   also have to add their SSH keys again.

Issues, settings, and other data from the preview can’t be carried over.
