<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: AGPL-3.0-or-later
-->

# Repositories on your server

How people create repositories and work with them is described in the [user
guide](../user/repositories.md). This page is about what happens on the server:
where repositories come from, how Slath keeps them fast, and what you can
limit. All settings with their defaults are listed under
[Configuration](configuration.md).

Slath stores every repository with SHA-1 object IDs and Git's files ref format,
no matter what the installed Git does by default. Git 3.0 will create new
repositories with SHA-256 and reftable, which Slath doesn't support yet. If
somebody tries to push such a repository, their Git stops with "the receiving
end does not support this repository's hash algorithm".

## Importing from another server

When somebody [imports a
repository](../user/repositories.md#importing-a-repository), your server
connects to an address that they have chosen. Slath makes sure that nobody can
use this to reach something they shouldn't:

- Only `https://` addresses work. You can allow `http://` with
  `[import] allow_http = true`, but nothing makes Slath read local files or use
  SSH.
- Slath looks up the name of the server when the import is requested and again
  when it runs. All of its addresses must be public, and Git connects to
  exactly the address that was checked. This rules out your internal network,
  the metadata service of a cloud, and Slath itself.
- It doesn't follow redirects and doesn't fetch submodules, and it checks every
  object it gets.
- A password for the other server is stored encrypted until the import runs.
  Git reads it from a file that only the server can read, so it never appears
  in the list of processes, and Slath deletes it afterwards.

To import from a server in your own network, list the network:

```toml
[import]
allow_networks = ["10.20.0.0/16"]
```

An import can take up to an hour (`import_timeout`) and fetch as much as a push
can bring (`push_max_bytes`). If you don't want imports at all, set
`[import] enabled = false`.

## Maintenance

Slath tidies up each repository after 50 pushes, and once a day if there were
any. You don't have to do anything for it. This is what keeps large
repositories fast:

- It merges small packs step by step instead of writing everything again each
  time, and keeps one index and a bitmap over all of them, so clones and
  fetches start quickly.
- It updates the commit-graph with a filter for changed paths, so the history
  of a file and blame are fast.
- Every 30 days (`deep_repack_days`), it packs the whole repository again and
  looks for better deltas, which saves space.
- It keeps objects that nothing uses anymore for two weeks and then removes
  them with the next complete run. What a branch, a tag, or a merge request
  reaches is never removed.

A run starts by asking Git whether there's anything to do. If there isn't,
nobody notices it. If there is, pushes to this repository wait until it's done,
which takes seconds for most of them. It waits up to a minute for pushes that
are under way, and if they take longer, it tries again after the next ones. A
run that takes longer than an hour (`repo_maintenance_timeout`) is stopped and
counts as failed. Nothing is lost then, because Git writes new packs before it
removes old ones.

You may notice two empty files in the directory of a repository,
`slath-push.lock` and `slath-push-gate.lock`. They belong to this. You can
include them in a backup or leave them out.

### Health of the repositories

Each run also measures the repository. `slath doctor` warns you if the last run
of a repository failed, or if it has more than 50 packs or 10,000 loose
objects, and names up to 10 of them. The [metrics](monitoring.md#metrics) show
how the last runs ended and the largest values of all repositories, but not
which one it is.

### Work that maintenance doesn't do

Some things are computed when somebody needs them, and they have limits, too:

- The commit that last changed each entry of a folder is computed once and kept
  in the database, for up to 2,000 folders of a repository. If a folder takes
  longer than two seconds (`tree_last_change_timeout`), the page shows without
  it and Slath finishes in the background. `slath fsck --reconcile` drops what
  has been stored, and it's computed again.
- A [search in files](../user/code.md#searching-in-files) reads the files of
  one commit and keeps nothing. It stops after 10 seconds (`code_search_time`),
  2 GiB (`code_search_bytes`), or 1,000 lines (`code_search_lines`), and leaves
  out files over 1 MiB (`code_search_file_bytes`). Four searches can run at the
  same time (`code_searches`), one for each person, and visitors without an
  account get at most half of them. Others wait for two seconds and are then
  asked to try again.
- Mermaid [diagrams](../user/code.md#diagrams) are drawn when somebody opens a
  document, which takes milliseconds for most. A document can have 20 of them
  (`diagrams_per_document`) with up to 32 KiB each
  (`diagram_max_source_bytes`), and all together may take a second
  (`diagram_render_timeout`). What's beyond that shows as code with a note. The
  drawings are checked and shown as images, so they can't run scripts or load
  anything.
- For branches with [review
  tiers](../user/merge-requests.md#whether-the-tiers-ask-for-enough), Slath
  looks at what became of the changes that landed in the last 14 days
  (`outcome_days`). It leaves out what's too large (`outcome_patch_bytes`,
  `outcome_files`, `outcome_commits`, and `outcome_history`), and the numbers
  say so.

### Partial clones

People can clone without the files they don't need yet, with
`--filter=blob:none`, `--filter=blob:limit=<size>`, or `--filter=tree:0` ([how
to](../user/code.md#cloning-part-of-a-large-repository)). Slath refuses
`sparse:oid` filters, because with them a client tells the server which file to
read.

## Webhooks

[Webhooks](../user/webhooks.md) are requests from your server to addresses that
the administrators of repositories and organizations choose. If your firewall
limits what the server can reach, allow these requests. The same rules as for
imports apply: only `https://`, only public addresses, a new check for each
attempt, and no redirects. For receivers in your own network, list it:

```toml
[webhooks]
allow_networks = ["10.20.0.0/16"]
```

An attempt can take 10 seconds. If it fails, Slath tries again, eight times in
all within about two hours. After 50 failures in a row, it switches the webhook
off, writes `webhook.disabled` to the audit log, and sends an email to the
person the webhook acts for. You can see deliveries for 30 days.

Each repository and organization can have 20 webhooks (`webhooks_per_owner`).
Their secrets are encrypted with the [master key](secrets.md), and the audit
log records when somebody adds, changes, or deletes one.

## Search engines

Search engines and other crawlers follow every link, and a forge has a page for
every version of every file. That's a lot of work for your server and of no use
to anybody. The file `/robots.txt` tells crawlers what they may read:

| | |
| --- | --- |
| They may read | Repositories, issues, merge requests, releases, and the files of default branches |
| They should leave out | Other branches, history, blame, diffs, archives, search, CI runs, and everything about accounts |

As long as no repository is public, it asks them to stay away altogether, so
nobody finds a private server through its sign-in page.

Well-behaved crawlers follow these requests, but they protect nothing. What
nobody should read belongs in a private repository.

If you want rules of your own, for example to keep out a certain crawler, name
a file in the [configuration](configuration.md#server). It replaces Slath's
rules, and when you change it, that counts at once:

```toml
[server]
robots_file = "/etc/slath/robots.txt"
```

## Deleted repositories

If somebody deletes a repository, Slath keeps it for seven days
(`deleted_repo_days`), but nobody can open it, and its name is free. Until
then, you can restore it under **Administration → Repositories**. If another
repository has taken its name by then, rename that one first.

## Forks

A [fork](../user/forks.md) takes almost no space or time if it's on the same
filesystem as the original, because Slath links the packs instead of copying
them. Even so, a fork is a whole repository of its own. You can delete the
original or tidy it up without breaking its forks.

Two things are good to know when you look after a server with private
repositories:

- If the person who made a fork of a private or internal repository loses
  access to the original, Slath locks the fork. Only administrators of the
  server still see it, under **Administration → Repositories** as "Locked". If
  the person gets access again, it's unlocked, and otherwise deleted after
  seven days (`deleted_repo_days`).
- What only deleted branches of the original reached normally isn't copied to a
  fork. There's one exception: if somebody has just pushed a lot and then
  deleted the branch, a fork that's made before the next maintenance can still
  contain these objects until its own maintenance removes them. Until then,
  people who can read the fork could fetch them if they knew their IDs. If a
  secret was pushed by mistake, replace it ([Push
  protection](push-protection.md)).

## Sensitive paths

Rules for branches and tags are up to each repository's administrators
([Protecting branches and tags](../user/branch-rules.md)). One thing you can
set for all repositories: which files bots can never change, and which need a
maintainer's approval on protected branches. Slath has a [list of such
files](../user/bots.md#sensitive-paths), for example CI workflows and
`AGENTS.md`. If your teams use another CI system, or give their agents
instructions in other files, add them:

```toml
[sensitive_paths]
extra = [".buildkite/**", ".gitlab-ci.yml", "**/CONVENTIONS.md"]
```

The patterns start at the root of a repository. `**` stands for any path (and
`**/` for any folders), `*` for anything within a name, and `?` for one
character, and upper and lower case make no difference. You can list up to 100
patterns of up to 255 bytes each. They apply after a restart. If one of them is
invalid, Slath doesn't start and names it.

Each repository shows your patterns next to the built-in ones and its own, and
nobody can remove them there. The built-in ones always apply; this setting can't
remove them either.

## Merge request lists

The list of merge requests is grouped by what each one still needs. Slath
stores this and computes it again when something changes. If a change affects
many merge requests at once, for example when a team gets new members, opening
the list computes up to 100 of them (`mr_list_readiness_rebuilds`). The others
show under "Readiness not computed yet" until somebody opens the list again.
The start page, **Your work**, does the same and shows them as "not checked
yet". With `0`, lists only group what's up to date.

Everybody can save 20 views of the list for each repository
(`saved_views_per_repo`), and 10 merge requests of different repositories can
be linked so that they land together (`mr_group_members`).

## Change sources

People can [open a merge request with a
push](../user/merge-requests.md#without-naming-a-branch), without naming a
branch. Slath then keeps a branch for it, which it calls a change source, and
deletes it when the merge request is done:

```mermaid
flowchart TD
    accTitle: The life of a change source
    accDescr: A push of a branch with the change source prefix, or a Git push to refs/for/main that the proc-receive hook turns into a change source, updates the change source. If a merge request from it is open, that merge request gets a new revision. Otherwise Slath opens one into the default branch, or into the target named after refs/for. When the merge request merges or closes, the change source is deleted unless it moved, is protected against deletion, or is the source of another open merge request.

    For[Git push to refs/for/main] --> Hook[proc-receive hook writes the change source]
    Hook --> Open{A merge request from it open?}
    Branch[Push of a branch such as push-kxyz] --> Open
    Open -->|yes| Rev[That merge request gets a new revision]
    Open -->|no| New[Slath opens one into the default branch or the refs/for target]
    Rev --> Ends[The merge request merges or closes]
    New --> Ends
    Ends --> Keep{Moved, protected, or source of another open one?}
    Keep -->|no| Deleted[Change source deleted]
    Keep -->|yes| Kept[Branch kept]
```

Such a branch starts with `push-`, which is also what jj uses, and the
administrators of a repository can choose another prefix or turn this off with
an empty one. Lists of branches leave these branches out, but for Git and jj
they're ordinary branches, so everybody who can read the repository can fetch
them.

A push to `refs/for/<target>` never creates a ref with this name. Git hands it
to the `proc-receive` hook, which Slath installs in `<data_dir>/hooks` like the
others, and the server writes the branch after the same checks as for any push.

In a repository that already had branches with this prefix when you upgraded to
the version that brought change sources, they're turned off, so that nothing
disappears from its lists.

## Texts, files, and searches

How people work with issues, notifications, and attachments is described in the
user guide ([Issues](../user/issues.md), [Writing texts](../user/writing.md),
[Notifications](../user/notifications.md)). Here is what it means for your
server, and what you can limit. You find all settings and their defaults on the
page on the [configuration](configuration.md#limits).

### Rendering

No document can keep the server busy, because rendering Markdown and
reStructuredText has limits:

- Quotes, lists, and other markup that's nested deeper than
  `markdown_max_nesting` (100) only keep their text.
- A document whose HTML would be larger than `markdown_max_html_bytes` (4 MiB)
  is shown as its source.
- The server renders as many documents at the same time as it has CPU cores, and
  the others wait for their turn.
- The source and blame views of a file show up to `source_max_html_bytes`
  (8 MiB) of HTML. If the colors would take more than that, the file appears
  without them, and if that's still too much, it's cut with a note. The raw file
  is always complete.
- Lists of files, branches, tags, and commits cut a commit's subject and its
  author's name and address after `commit_subject_max_bytes` (1 KiB) and end
  them with "…". The commit's own page shows the message up to
  `render_max_file_bytes` (1 MiB).

Titles can have 256 characters, and descriptions and comments
`text_max_bytes` (256 KiB).

### Search

The search uses PostgreSQL's full-text search and its extension `pg_trgm`,
which belongs to PostgreSQL's standard contrib modules and is enabled by the
upgrade. Words are compared as they are, in any language, without reducing them
to a stem. The database leaves out what somebody can't read before it ranks and
counts the results, so a search never gives away that there's more.

### Attachments

People who can comment can attach files of up to `attachment_max_bytes`
(25 MiB). Slath treats every file as something that a stranger may have sent:

- Each request for a file checks whether that person can read the repository.
  There's no address that works without this check, and an attachment's ID only
  works in its own repository.
- Only PNG, JPEG, GIF, and WebP images show inside a page, and Slath recognizes
  them by their content, not their name. All other files, such as SVG, HTML, and
  PDF, are downloads with headers that keep a browser from running them.
- Images are stored without their metadata. Slath keeps the parts that a browser
  needs, such as the pixels, the palette, and the color profile, and drops the
  rest, including EXIF and GPS data, comments, and anything after the end of the
  image. It never changes the pixels themselves.
- Before it drops the metadata, it checks it and the text of the color profile
  with the repository's [push protection](push-protection.md). A secret that
  would stop a push also stops the upload, and a finding that would only cause
  a warning is shown to whoever uploads the image. Turning push protection off
  turns this check off, too.
- Images with more than `image_max_pixels` (40 million) are refused, and so are
  those that can't be decoded. For an animation, all its frames count together.
- Slath decodes at most `image_max_concurrent` (2) images at a time, including
  avatars and logos, and each may take up to eight bytes of memory for each
  allowed pixel. With the defaults, decoding needs 640 MB at most.

If somebody removes an attachment, its content is deleted at once, unless
another attachment has the same content. Its address then answers "410 Gone".
Slath remembers its checksum, who uploaded it, and who removed it when, and the
audit log has an entry `attachment.removed`. Only [backups](backup.md) that
were made before still contain the file.

The files are in `<data_dir>/blobs/`, each content once. A file that nothing
uses anymore, for example because its repository was deleted, goes away after
`blob_grace_period` (24 hours), and so does what interrupted uploads leave
behind.

### Avatars

Pictures of people and organizations can have up to `avatar_max_bytes` (5 MiB).
Slath crops them to a square, scales them to 256 × 256 pixels, and stores them
as a new PNG file, so nothing of the original's metadata remains. Without a
picture, Slath draws a pattern from the name. It never fetches avatars from
another service, which would tell that service who looks at your server.

### Private reports

Repository administrators can let people [report security problems
privately](../user/private-reports.md). One account can file `reports_per_day`
(10) of them within 24 hours, in all repositories together. The reports are in
the database and in your backups, their files are stored like attachments, and
site administrators can read them just like private repositories.
