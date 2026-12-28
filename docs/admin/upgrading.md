<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: AGPL-3.0-or-later
-->

# Upgrading Slath

To update, **install the new version and restart Slath**. You can update
directly from any release since 0.3.0; there's no need to install the
releases in between.

- **Docker Compose:** set `SLATH_VERSION` in `.env` to the new release (or
  use the new release's `compose.yml`), then `docker compose up -d`.
- **systemd:** replace the binary the unit runs with the new one
  (`/usr/local/bin/slath` if you followed the
  [install guide](install.md#systemd); `systemctl cat slath` shows it
  in `ExecStart`), then `systemctl restart slath`.

When it starts, Slath sees that the database is older and updates it
before serving:

1. It runs the preflight checks (see below). If one fails, or the release
   notes list a manual step you must do first, it **refuses to start**,
   logs what to do, and changes nothing. Fix it, or run the old version
   again until you can.
2. It backs up the database and repositories into
   `<data_dir>/backups/pre-upgrade-<from>-<to>-<time>` (the `backups`
   volume in Compose) and then deletes older pre-upgrade backups except the
   newest two (`[upgrade] backups_kept`). Copy backups off the host as
   well. `[upgrade] auto_backup = false` turns this backup off, which isn't
   recommended.
3. It applies the schema migrations, refreshes the Git hooks, registers
   background migrations, checks the result, and records the update under
   **Administration → Upgrades**.

If the start is interrupted, starting again finishes the update.

A release candidate, such as 0.3.0-rc.1, updates to later candidates and
to its release like any other version. Releases 0.1.x and 0.2.0 were
previews and can't be upgraded; see
[Coming from a preview](#coming-from-a-preview).

### Hearing about new releases

Turn on `[upgrade] check_for_updates = true` to have Slath ask for new
releases once a day. **Administration → Health** and **Upgrades** then say
when a newer release is available and link its release notes. Slath never
installs anything itself. It's off by default, and then Slath makes no
request at all. The check asks GitHub's release list for this project; set
`[upgrade] feed_url` to use another source in the same format.

## With `slath upgrade`

To see what an update would do before you restart, or to update while the
server keeps serving read-only, install the new binary and run `slath
upgrade` yourself. First the preview, which changes nothing and is safe to
run at any time:

```sh
slath upgrade --check
```

It runs the preflight checks (PostgreSQL and Git versions, free disk space
for the backup, that no other upgrade is running, the configuration,
whether the data directory is writable, and whether your current release
can upgrade directly), and prints the upgrade notes of every release you
skip, including manual steps and background migrations.

Then upgrade:

```sh
slath upgrade
```

1. If any preflight check fails, it stops before changing anything.
2. A running server switches to read-only maintenance: pages show a
   banner, saving and pushing are refused with a message, and browsing and
   cloning keep working.
3. It backs up the database and repositories into
   `<data_dir>/backups/pre-upgrade-<from>-<to>-<time>` (`--backup-dir` puts
   it elsewhere; `--no-backup` skips it, which isn't recommended).
4. It applies the schema migrations one by one under a lock and shows each.
5. It refreshes the Git hooks and registers background migrations, which
   the server runs while it's up (see below).
6. It checks the result and records the upgrade under **Administration →
   Upgrades**.

Then restart `slath serve` with the new version. The read-only mode ends
when it starts.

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

If a required manual step is listed in the upgrade notes, do it first and
confirm it with `--accept-action <id>`. Pass `--yes` to skip the
confirmation question (scripts, agents), and `--output json` for
machine-readable output.

**If the upgrade is interrupted** (power loss, a killed process, a failed
migration), run `slath upgrade` again: every step can be repeated and it
continues where it stopped. The output says which backup to restore if you
would rather go back.

**Going back** to the previous version means restoring the pre-upgrade
backup with the previous binary ([Backup and restore](backup.md));
downgrades aren't supported otherwise. An older binary refuses to start on
an upgraded database and says which backup to restore.

### Containers

The same commands run in the container:

```sh
docker compose run --rm slath upgrade --check
docker compose run --rm slath upgrade --accept-action <id>   # if the notes require it
```

### Background migrations

Long data migrations run in the background in small batches while Slath
is up, so the upgrade itself stays short. **Administration → Upgrades** and
`slath admin background-migrations list` show progress and the estimated
time left; you can pause, resume, or retry them there. Features that need
one show a notice until it has finished.

## PostgreSQL

Keep PostgreSQL on the newest minor release of its major version: minor
releases are security and bug fixes, and installing one is just replacing
the binaries (your distribution's packages, or the image) and restarting.
`slath doctor` and `slath upgrade --check` warn when the server lacks the
latest security release Slath knows of.

- **Compose:** `docker compose pull postgres && docker compose up -d`. The
  image tag `postgres:18` follows the newest 18.x.
- **Packages:** update the PostgreSQL packages and restart the service.

After updating to 18.7, 17.12, 16.16, or 15.20 (security release of
2026-11-12), rebuild Slath's GIN indexes, which those releases fix
corruption in. It takes no lock that stops Slath:

```sh
psql -d slath -c 'REINDEX INDEX CONCURRENTLY repositories_name_trgm' \
  -c 'REINDEX INDEX CONCURRENTLY repositories_description_trgm' \
  -c 'REINDEX INDEX CONCURRENTLY issues_search' \
  -c 'REINDEX INDEX CONCURRENTLY comments_search' \
  -c 'REINDEX INDEX CONCURRENTLY merge_requests_search'
```

With Compose: `docker compose exec postgres psql -U slath -d slath -c …`.

**Slath's role is never a superuser.** `slath setup` creates a role that
only owns Slath's database, and so does the Compose file for a new
installation (the superuser `postgres` logs in only through the container's
socket). Then a bug in Slath, or a PostgreSQL flaw that needs a privileged
role, can't take over the database server. `slath doctor` warns
(`postgres.superuser`) if the role is one. An installation from an older
Compose file has `slath` as the image's built-in superuser, which can't be
demoted; move it to a new database with a backup and restore
(`slath backup create`, then `slath backup restore` into a new Compose
installation).

## Configuration across releases

A configuration file written for an earlier release keeps working. When a
release renames a key, the old name still works for at least two minor
releases (and within the same major version): Slath maps it to the new name
and logs a warning, and `slath config check` lists it. To update the file:

```sh
slath config migrate /etc/slath/slath.toml
```

It rewrites deprecated keys to their replacements, keeps your comments, and
saves the previous file as `slath.toml.bak`. Running it again changes
nothing. Keys set through `SLATH__…` environment variables are mapped the
same way, but you have to rename those yourself.

## Changes that may need you

### 0.5.0

- **Merge when ready needs the commit in the API.** `PUT
  …/merge-requests/{n}/auto-merge` now requires `expected_head_oid`, the
  merge request's `head_oid` that you looked at, as merging does, and
  answers `422` without it. Before, a commit pushed at the same moment
  could merge without anyone having seen it. Add it to scripts and bots
  that turn it on. In the browser nothing changes, and settings that are
  on stay on, for the commit their merge request has at the upgrade.
- **Bots can't push agent configuration anymore.** Files that can make an
  agent or editor run something on the machine of whoever opens the
  checkout, such as `.claude/`, `.mcp.json`, `.vscode/`, `.devcontainer/`,
  and skills, are [sensitive paths](../user/bots.md#sensitive-paths) now,
  like CI workflows. Pushes of bots that change them are rejected, and on
  protected branches a merge request that changes them needs a
  maintainer's approval. If a bot of yours maintains such files, have a
  person push its changes.
- **API lists refuse unknown filters.** `GET …/issues` and `GET
  …/merge-requests` answer `422` to a `state` or `sort` they don't know,
  such as `state=opened`. Until now they answered with the list of open
  entries, newest first. Correct scripts that relied on it.

### 0.4.1

- **Some approvals of open merge requests may become stale.** Until now,
  an approval also carried over to a version that changed only whitespace,
  or had the same lines in another place. After the upgrade, a background
  migration checks the versions of every merge request again, open ones
  first. Where an approval had carried over to such a version, it no
  longer counts, and the merge request's timeline says so: ask for another
  look. Until the migration has reached a merge request, approvals of its
  earlier revisions don't count. Where branch protection keeps approvals
  whatever changes, nothing changes, except for owners' and accountable
  reviews.
- **Some merge requests from private forks wait for consent.** Whoever
  opens a merge request from a repository that fewer people can read
  agrees to publish its commits. That consent now ends when they can no
  longer push there, and a fork made less visible after its merge request
  was opened needs it, too. From the next push to such a fork on, the
  merge request stays at its current revision and says so, until someone
  who can push to the fork [agrees on its page](../user/forks.md#merge-requests-from-a-fork).
- **Pushes take slightly longer.** Every object and branch is now synced
  to disk before Slath confirms a push or a merge, so that it survives a
  power cut: about 13 ms more per push on a fast solid-state disk, more on
  a slow one. [Disks and power loss](install.md#disks-and-power-loss) says
  what the disk needs to do. Nothing to change.

### 0.4.0

- **Git 2.56.1 or newer.** Before 1.0, Slath requires the newest stable
  Git release, and `slath serve` refuses to start with an older one. The
  container image brings its own. On other installations, update Git
  first; `slath upgrade --check` reports the version it finds.
- **Bots of an organization with one owner count as that owner's.** A
  required check's statuses never count when the merge request's author
  or one of their bots reported them. Until 0.4.0, a bot of an
  organization didn't count as its owner's, even when that person was the
  organization's only owner. Now it does, so such checks stop counting on
  that owner's own merge requests. If a repository relied on it, turn on
  **Only one maintainer: their own review counts** in its branch
  protection rule and name the bot as the check's reporter (`ci by
  acme-ci`), or give the organization a second owner. `slath upgrade
  --check` lists this step.
- **Approvals by the person who answers for a bot's work stop counting.**
  Every merge request now has an accountable person: its author, the
  person who delegated its work order, or its bot's owner. Their approval
  no longer counts for it, as the author's never did. Where someone
  approved their own bot's merge requests to meet required approvals, ask
  someone else to approve them, or, if only one person has write access,
  turn on **Only one maintainer: their own review counts**. Open merge
  requests of an organization's bot need someone with write access to
  choose **Take responsibility** before they can be marked as ready or
  merged. `slath upgrade --check` lists this step.
- **Bots have a push limit.** A bot may push at most 600 times per hour,
  over HTTP and SSH together; a push over that is refused and says when
  to try again. People's pushes aren't limited. If one of your bots
  pushes more often, for example a fleet of agents behind one bot
  account, raise `[limits] bot_pushes_per_hour` before upgrading.
  `slath upgrade --check` lists this step.
- **AI involvement is known from the next push on.** The merge request
  list's **AI observed** and **AI claimed** views, and the API's
  `observed` and `claimed` filters, need a revision pushed after the
  upgrade; open merge requests appear in them after their next push.
  Commits that came in earlier still show the bot that pushed them, but
  not the work order. Nothing to do.
- **Attached images lose their metadata.** Images attached from now on
  are stored without EXIF, XMP, comments, and other metadata, and that
  metadata is scanned with push protection's rules first: where push
  protection blocks, an image whose metadata holds a secret is refused.
  Images attached earlier keep their metadata. Images over 40 million
  pixels, counting all frames of an animation together, are refused;
  raise `[limits] image_max_pixels` if people attach larger ones. `slath upgrade --check` lists this step.
- **Rules on facts apply to what couldn't be checked.** A branch
  protection rule that asks a person to approve facts (dependencies,
  deleted tests, secrets, …) now also applies when a limit kept Slath
  from checking that fact: a diff over 64 MiB, more added text than
  `[limits] secret_scan_push_max_bytes`, or more commits than
  `[limits] review_max_commits` (for sign-offs by bots). Large open merge
  requests into such branches may need a person's approval they didn't
  need before. `slath upgrade --check` lists this step.
- **Bazel files are dependency files.** `MODULE.bazel`,
  `MODULE.bazel.lock`, `WORKSPACE`, `WORKSPACE.bazel`, and
  `WORKSPACE.bzlmod`, in any folder, now appear in the Dependencies fact
  and the built-in path class `dependencies`, so branch protection rules
  on either now also apply to changes of these files. `slath upgrade
  --check` lists this step.
- **Repository maintenance changes strategy.** In place of `git gc`,
  maintenance now merges packs step by step, keeps a multi-pack index
  with a bitmap and a commit-graph with changed-path Bloom filters, and
  repacks everything every 30 days (`[maintenance] deep_repack_days`).
  Each repository's 30 days start with its first run after the upgrade,
  so full repacks don't all happen at once. Unreachable objects can now
  stay up to `deep_repack_days` plus two weeks, instead of two weeks.
  The time limit of one run is `[limits] repo_maintenance_timeout`
  (1 hour, as before). `slath doctor` reports repositories whose
  maintenance needs a look (`repo.health`). Nothing to do.
- **Partial clones with `sparse:oid` filters are refused.** They make the
  server read a file the client names as a sparse-checkout definition.
  `blob:none`, `blob:limit`, and `tree:0` keep working, and so does
  `git sparse-checkout` on a blobless clone. The background migration
  `repo_config_v2` updates the configuration of existing repositories.
  Nothing to do.
- **Merge requests are filtered by project after a background
  migration.** Each revision now records the folders it changes, so lists
  can filter by [project](../user/projects.md). The background migration
  `mr_revision_dirs` records them for older revisions; until it finishes,
  a project filter may miss older merge requests, and the list says so.
  Workspace repositories (Cargo, pnpm, uv, Go) get projects without
  setup; nothing else changes for them. Nothing to do.
- **API conflicts have their own codes.** A `409` that an agent or
  script can act on now names what happened in its `code`, such as
  `head_moved`, `not_open`, `merge_conflicts`, `not_mergeable`, `ended`,
  or `version`, instead of `conflict`, and carries the state it's about
  ([When a write conflicts](../user/agents.md#when-a-write-conflicts)).
  If a script of yours checks for `conflict`, check the status `409` or
  the new codes instead.
- **MCP takes idempotency keys as an argument.** `/api/mcp` answers
  `400` to a request with an `Idempotency-Key` header; write tools take
  the key as their `idempotency_key` argument instead
  ([Retrying a write safely](../user/mcp.md#retrying-a-write-safely)).
  Clients that sent the header need that change.
- **Some request bodies refuse unknown members.** Opening a merge request
  (`POST …/merge-requests`), updating one (`PATCH …/merge-requests/<n>`),
  and disclosing AI involvement (`POST …/merge-requests/<n>/disclosure`)
  answer `422` naming a member they don't know, instead of ignoring it,
  so a misspelled field no longer goes unnoticed. Scripts that send extra
  members to these three need to leave them out.

## Coming from a preview

The 0.1 and 0.2 releases were previews. Their databases can't be upgraded:
`slath upgrade`, `slath migrate`, `slath serve`, and `slath backup restore`
refuse them and say so. To move to this version:

1. Install it as a new instance, with an empty database and data
   directory ([Installing Slath](install.md)), next to the preview.
2. Create the users and organizations again, and bring each repository over
   with **Import a repository** (`/-/import`, from the preview's HTTPS
   URL, with a token for private repositories) or with
   `git push --mirror`.
3. Create new access tokens: tokens from the previews don't work any more.
   Users add their SSH keys again.

Issues, settings, and other data of the preview aren't carried over.
