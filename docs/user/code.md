<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: AGPL-3.0-or-later
-->

# Browsing code

A repository's **Files** tab shows the default branch; the branch menu
switches to another branch or a tag. Every folder works the same way,
so a large repository with many projects reads like a small one.

## Folders

A folder lists its files and folders with the commit that last changed
each, and when. The commit's title links to the commit. In a large
repository that may take a moment the first time: the column then says
"Computing…" and fills in by itself (or after **Reload** without
scripts). Later visits are instant.

A folder with more than 150 entries lists the first 100 and says how
many there are in all; **Load 100 more** below the list adds the next
ones, and **Find file** reaches any of them directly.

If a folder has a `README.md`, `README`, `README.txt`, or `readme.md`,
it's shown below the list, Markdown rendered. Its relative links and
images work from that folder: `[guide](docs/guide.md)` in
`apps/web/README.md` opens `apps/web/docs/guide.md`.

## Finding a file

**Find file** on a folder (or the key `t`) searches the files in that
folder and below by their path. Type parts of the path in any order:
`web test` finds `apps/web/tests/cart.test.ts`. Files whose name
matches come first, then shorter paths. The search never leaves the
folder, so starting it in a project's folder searches only that
project. It shows up to 100 files; add a word to narrow it down. Results follow
as you type; ↓ moves into them, and Enter opens the first.

## History and blame

**History** on a folder lists the commits that changed something in it;
on a file, those that changed the file. **Blame** shows, for each line
of a file, the commit that last changed it. Both stay fast in large
repositories, because Slath keeps an index of which paths each commit
changes.

## Cloning part of a large repository

You don't need all of a large repository's history and files to work
on one part of it. Git can leave out file contents until they're needed
and check out only some folders:

```sh
git clone --filter=blob:none --sparse https://slath.example/acme/mono.git
cd mono
git sparse-checkout set apps/web
```

Slath serves `--filter=blob:none`, `--filter=blob:limit=<size>`, and
`--filter=tree:0`. jj has no partial clone, but it can clone only
recent history and limit its working copy to some folders:

```sh
jj git clone --depth 50 https://slath.example/acme/mono.git
cd mono
jj sparse set --clear --add apps/web
```
