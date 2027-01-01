<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Keeping upgrades safe

People trust Slath with their code, so an upgrade has to work every time.
Everybody can upgrade directly from any earlier release of the same major
version, back to 0.3.0. This guide says what you have to do so that this stays
true when you change the database, the configuration, or how repositories are
stored.

The versions 0.1 and 0.2 were previews. Slath refuses to upgrade them and says
what to do instead, so you don’t have to think of them.

## Upgrade notes

If those who run a server have to know or do something, write it into the notes
of the next release, `upgrade-notes/<version>.toml`, in the same commit as your
change. The notes are part of the program, and `slath upgrade --check` shows
those between the installed version and the new one.

```toml
version = "0.5.0"
schema_version = 254         # REQUIRED_SCHEMA of the release
min_upgrade_from = "0.3.0"

[requires]                   # optional: raised minimum versions
git = "2.47.0"
postgres = "16"

[[action]]                   # manual steps
id = "runner-upgrade"
severity = "required"        # required: the server doesn't start until somebody confirms it
text = "Upgrade CI runners to 0.5.0 or later"

[[background_migration]]
name = "mr_change_patch_ids"
impact = "Merge request interdiffs show 'computing' until it finishes"

[[deprecation]]
config_key = "ci.max_parallel"
replacement = "ci.max_concurrent_per_repo"
removal = "2.0.0"
```

A key that Slath doesn’t know is an error. `just upgrade-notes` checks that
there’s a file for each release, and the release workflow checks the one of the
new release.

## Changing the database

Each change is a file in `migrations/`, with the next free number. It ends by
setting `schema_info.version` to this number, and `REQUIRED_SCHEMA` in
`crates/db/src/lib.rs` has to be the same. `0100_baseline.sql` is where every
installation starts.

- Never change a migration that’s part of a release. Some servers have already
  run it, and they’d then differ from the others. Write a new one instead.
- A migration has to be fast, because the server is down while it runs. Don’t
  rewrite large tables, and don’t fill in values for existing rows.
- If existing rows need a value, write a background migration for it. It does
  its work in small steps while the server is running, and has to be able to go
  on after an interruption.
- If you want to rename or remove a column, do it over two releases. The first
  one adds the new column and writes both, and the second removes the old one.

Each migration runs in one transaction. If yours can’t, for example because of
`CREATE INDEX CONCURRENTLY`, begin the file with `-- no-transaction` and
make sure that it can be run twice.

## Renaming a configuration key

1. Rename the field in `crates/core/src/config.rs`.
2. Add an entry to `DEPRECATED_KEYS` in the same file. It has the old and the
   new name, the release that renames it, and the major version that may remove
   the old one.
3. Add the same as a `[[deprecation]]` to the upgrade notes. A test reminds you
   if you forget it.

Slath still accepts the old name then, with a warning, and
`slath config migrate` replaces it in the file. The configurations of all
releases since 0.3.0 are in `tests/fixtures/config/`, and a test makes sure
that they still work.

## Changing Git’s settings for repositories

Every repository on the server has a configuration for Git. If you change it,
edit `REPO_CONFIG` in `crates/git/src/storage.rs` and increase
`REPO_CONFIG_VERSION`. A background migration with the name `repo_config_v<N>`
then applies it to the repositories that exist already.

## Testing upgrades

- `tests/ops/upgrade.rs` upgrades databases from `tests/fixtures/schema/`.
  There’s one for each release, `baseline.sql` for the beginning, and
  `preview/v0.2.0.sql` to test that previews are refused.
- `just upgrade-matrix` is the real thing. It builds every release since 0.3.0,
  fills a server with data, and upgrades it. It also interrupts the upgrade at
  several places, as if somebody had pulled the plug, and checks that it can be
  repeated. `SLATH_UPGRADE_FAULT=<step>` chooses the place:
  `after-maintenance`, `after-backup`, `after-first-migration`,
  `after-migrations`, or `after-hooks`.
