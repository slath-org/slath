<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: AGPL-3.0-or-later
-->

# Repositories

Slath creates every repository and fork with SHA-1 object IDs and Git's
files ref format, whatever the installed Git's defaults are (Git 3.0 makes
SHA-256 and reftable the defaults for new repositories). SHA-256
repositories aren't supported yet. A local repository that uses SHA-256
can't push to Slath: Git stops with "the receiving end does not support
this repository's hash algorithm". Create local repositories with
`git init --object-format=sha1`, or clone them from Slath.

## Importing from another server

**Import a repository** (`/-/import`, linked from the home page and the
new-repository page) creates a repository and copies all branches and
tags of a Git repository on another server into it. With a token
(`repo:write`), `POST /api/v1/repos/import` does the same and answers
with a report that `GET /api/v1/repos/{owner}/{repo}/import` keeps
current (`queued`, `running`, `done` with branch and tag counts, or
`failed` with the reason). The repository's front page shows the progress
and, for administrators, the result.

- Only `https://` URLs work, unless `[import] allow_http = true`. `file://`,
  `ssh://`, `git://`, and other transports are refused, and so is anything
  that looks like a Git option.
- The server name is resolved when the import is requested and again when
  it runs; every address must be public, and Git connects only to the
  checked address. Loopback, private, shared, link-local (including cloud
  metadata), unique-local, multicast, and reserved addresses, IPv6 forms
  that embed such an IPv4 address, and the instance itself are refused.
  To import from an internal server, list its network in
  `[import] allow_networks` (e.g. `["10.20.0.0/16"]`).
- Redirects aren't followed (use the final URL), bundle URIs are ignored,
  every object is checked, and submodules aren't fetched.
- A username and password (or access token) for private sources are used
  once: they travel encrypted, Git reads them from a file only the server
  can read for the duration of the fetch, and they are deleted afterwards.
  They never appear in a process's arguments or in the stored URL.
- An import may take `limits.import_timeout` (1 hour by default) and fetch
  up to `limits.push_max_bytes`. If it fails, delete the repository and
  try again.
- Only Git data is imported, not issues, merge requests, wikis, or
  releases. `[import] enabled = false` turns imports off.
- Branches whose names begin with `mr/` are left out: Slath keeps those
  names for the branches of merge requests.

## Maintenance

After every 50 pushes, and once a day if there were pushes, Slath tidies
a repository's objects so it stays fast to serve, also when it's large:

- Small packs are merged step by step (Git's geometric repacking), not
  all into one each time, with a multi-pack index and its bitmap for
  fast clones and fetches.
- The commit-graph is updated in layers, with changed-path Bloom
  filters, so history and blame for a path stay fast.
- Every 30 days, the next run repacks everything with path-walk packing,
  which finds better deltas in trees with many similar files.
- Objects nothing references anymore are kept in a cruft pack for two
  weeks, then removed by the next run that packs everything: at most
  the full-repack interval plus two weeks after they became unreachable.
  Objects reachable from any branch, tag, or merge request are never
  removed.

A run first asks Git whether there is anything to do, and when there
isn't, it ends without holding up pushes. Otherwise pushes to the
repository wait while it runs, which takes seconds for most
repositories. Maintenance waits up to a minute for running pushes to
finish; if they don't, it runs after the next pushes instead. The two
lock files this uses, `slath-push.lock` and `slath-push-gate.lock` in
each repository's directory, are empty and are safe to back up or leave
in place.

```toml
[maintenance]
deep_repack_days = 30              # full repack with path-walk packing; 0 never

[limits]
repo_maintenance_timeout = "1h"    # one run; past it the run stops and counts as failed
```

A run that stops at its time limit loses nothing: Git writes new packs
before it removes old ones.

**Health.** Each run measures the repository: packs, loose objects,
cruft pack size, refs, whether there's a bitmap, the age of the bitmap
and the commit-graph, and the run's result and duration. `slath doctor`
warns about repositories whose last run failed or that have more than 50
packs or 10,000 loose objects (`repo.health`, naming up to 10). The
metrics endpoint has the number of repositories by their last run's
result (`slath_repo_maintenance_last{result}`, where `result` is `ran`,
`deep`, `not_needed`, `busy`, or `failed`) and the largest value of each
measurement across repositories (`slath_repo_health{signal}`), refreshed
hourly, without repository names.

**What became of landed changes.** After each update of a branch with
[review tiers](../user/merge-requests.md#whether-the-tiers-ask-for-enough),
a job compares it with what landed there before. What's larger than these
limits isn't compared, and the numbers say so:

```toml
[maintenance]
outcome_days = 14                  # so long a change of landed lines counts

[limits]
outcome_patch_bytes = 1048576      # of a patch without context
outcome_files = 200                # in which a change removes lines
outcome_commits = 100              # of one update, looked at one by one
outcome_history = 20000            # commits of a branch in those days
```

**Folders.** The commit that last changed each entry of a folder is
computed once per commit and folder and kept in the database (at most
2,000 folders per repository; `slath fsck --reconcile` drops them, and
they're computed again). A folder that takes longer than
`[limits] tree_last_change_timeout` (2 s) is finished in the background
while the page says so.

**Searching in files.** A search reads the files of one commit, with at
most four processes of Git, and keeps nothing afterwards. It stops at these
limits, and says so:

```toml
[limits]
code_search_time = "10s"
code_search_bytes = "2GiB"          # read by one search
code_search_file_bytes = "1MiB"     # larger files are left out
code_search_lines = 1000            # found by one search
code_searches = 4                   # at the same time
```

Everybody has one search at a time, and visitors without an account get at
most half of `code_searches` together. Others wait for up to two seconds
and are then asked to try again.

**Diagrams.** Mermaid diagrams in Markdown and reStructuredText
documents are drawn by the server when a document is shown (in
milliseconds for ordinary diagrams), with merman's limits for shared
services, and kept in memory for the next view. These limits apply per
document; a diagram past them shows as code with a note:

```toml
[limits]
diagram_max_source_bytes = "32KiB"  # the source of one diagram
diagrams_per_document = 20
diagram_render_timeout = "1s"       # all diagrams of one document together
```

The drawings are checked against an allowlist and shown as images, so
they run no scripts and load nothing. Comments never draw diagrams.

**Partial clones.** Clients may clone with `--filter=blob:none`,
`--filter=blob:limit=<size>`, or `--filter=tree:0`, and combine them
with `git sparse-checkout`. `sparse:oid` filters are refused: they make
the server read a file the client names.

## Webhooks

Repository administrators and organization owners add webhooks (see the
[user guide](../user/webhooks.md)). Deliveries leave the server from the
job workers; plan for them in outbound firewall rules.

- Only `https://` URLs work, unless `[webhooks] allow_http = true`.
- The address policy is the one imports use: the receiver's name is
  resolved at every attempt, every address must be public, and Slath
  connects only to the checked address (DNS rebinding can't redirect a
  delivery). To deliver to internal receivers, list their networks in
  `[webhooks] allow_networks` (e.g. `["10.20.0.0/16"]`).
- Redirects aren't followed. An attempt may take 10 seconds; failures are
  retried, 8 attempts in all over about two hours, and 50 failed attempts in a
  row switch a webhook off (audit event `webhook.disabled`, and an email
  to the person it acts for).
- At most `limits.webhooks_per_owner` (20) webhooks per repository or
  organization. Deliveries are kept 30 days. Creating, changing, and
  deleting webhooks is audited (`webhook.create`, `webhook.update`,
  `webhook.delete`).
- Webhook secrets are encrypted with the master key; rotating it
  re-encrypts them (see [secrets](secrets.md)).

## Visibility

Every repository is **private** (only people with access), **internal**
(every signed-in user of the instance can read it, open issues, and
clone it; signed-out visitors and anonymous Git clients get "not
found"), or **public** (everyone). Owners choose it when creating or
importing a repository and change it under **Settings → General**, which
asks for the password again; the API takes `"visibility": "internal"`.
Internal works like public for everyone who is signed in: it gives no
role, so only collaborators, teams, and organization members can push or
change settings. Raw files and attachments of internal repositories are
never cached by shared caches.

## Search engines

Search engines and other crawlers follow every link, and a forge has a page
for every version of every file. `/robots.txt` tells them what to read:

| | |
| --- | --- |
| May be read | Repositories, issues, merge requests, releases, and the files of default branches |
| Left out | Other branches, history, blame, diffs, archives, search, CI runs, and everything about accounts |

While no repository is public, it asks them to stay away altogether, so a
private instance isn't found through its sign-in page.

These are requests that well-behaved crawlers follow. They protect nothing:
what nobody should read belongs in a private repository.

For rules of your own, for example to keep out a certain crawler, name a
file in the [configuration](install.md#configuration). It replaces Slath's
rules, and changes to it count at once:

```toml
[server]
robots_file = "/etc/slath/robots.txt"
```

## Deleted repositories

Repository administrators delete a repository under **Settings → Danger
zone**. Nobody can open it from then on, and its name is free for another
one. Slath keeps it for `maintenance.deleted_repo_days` (7 by default);
until then, a site administrator can restore it under **Administration →
Repositories**. If another repository has its name by then, rename that one
first.

## Forks

Anyone who can read a repository can fork it into their own namespace or
an organization where they can create repositories, with a token
(`repo:write`): `POST /api/v1/repos/{ns}/{repo}/forks` with `namespace`,
and optionally `name` (default: the parent's), `visibility` (default: the
parent's), and `default_branch_only`. The fork exists right away, empty;
its branches and tags are copied in the background, and pushes to it are
refused until `GET /api/v1/repos/{ns}/{repo}/fork` says `done`.

- Only branches and tags are copied, never merge request or internal
  refs. The parent's packs are hardlinked when both are on the same
  filesystem (so a fork takes almost no space or time) and copied
  otherwise; the rest is fetched. The fork shares nothing with its parent
  afterwards: garbage collection or deletion of the parent doesn't affect
  it.
- Objects only the parent's deleted branches reached aren't copied when
  they are loose or in a cruft pack, which is where they are once the
  parent's maintenance ran. Objects of a recent large push whose branch
  was deleted before that can come along until the fork's own maintenance
  removes them; anyone who can read the fork can fetch them by ID.
- A fork can never be more visible than its parent was when it was
  forked: a fork of a private repository stays private, even after the
  parent is deleted.
- When the person who made a fork of a non-public repository loses read
  access to it (a removed collaborator, team, or organization membership,
  or a visibility change), the fork is locked: only site administrators
  see it, under **Administration → Repositories** as "Locked". It's
  unlocked when access returns, and deleted after
  `maintenance.deleted_repo_days` otherwise. Deleting the parent leaves
  its forks alone.

## Branch protection

Repository administrators protect branches under **Settings → Branch
protection** (or `POST /api/v1/repos/{ns}/{repo}/protections`). A rule
names a branch or a pattern: `*` matches any characters except `/`, and
`?` one such character (`main`, `release/*`). When several rules match a
branch, the strictest setting of each applies. **Change** next to a rule
opens it in the form with all its settings; saving a pattern that already
has a rule replaces that rule.

![The branch protection rules of acme/storefront: main requires merge requests, which admins may bypass, blocks force pushes and deletion, needs one approval, a person's approval for changed dependencies, and the owners of every touched area, and requires the checks ci/test and ci/web, the latter for the web project.](images/branch-protection-light.webp "A branch protection rule")

- **Block force pushes** refuses updates that don't contain the previous
  commit. The check runs on the pushed objects before Git accepts them.
- **Block deletion** refuses deleting the branch.
- **Who may push directly:** the write role and up (default), maintain,
  admins, or nobody (changes land only through merge requests).
- **Require merge requests** refuses direct pushes. Repository admins may
  still push; Git tells them so, and each such push is recorded in the
  audit log (`protection.bypass`).
- **Bots that may merge and push:** bot names, separated by commas. Bots
  not listed can't push to the branch or merge into it (by hand, when
  ready, or by updating a merge request's branch), whatever their role.

A push checks these settings in this order, for each protected branch it
updates; one refused branch refuses the whole push:

```mermaid
flowchart TD
    accTitle: How a push to a protected branch is checked
    accDescr: A bot the rule does not list is refused. Then a deletion or force push the rule blocks is refused, and so is a pusher without the role the rule needs for direct pushes. If the rule requires merge requests, only repository admins may push, as a bypass recorded in the audit log. Pushes that pass go on to the checks of sensitive paths and push protection.

    Update[A push updates a protected branch] --> Bot{A bot the rule does not list?}
    Bot -->|yes| Refused[Push refused]
    Bot -->|no| Kind{Deletion or force push the rule blocks?}
    Kind -->|yes| Refused
    Kind -->|no| Role{Pusher may push directly?}
    Role -->|no| Refused
    Role -->|yes| Mr{Merge requests required?}
    Mr -->|yes, not an admin| Refused
    Mr -->|yes, an admin| Bypass[Allowed, recorded as a bypass]
    Mr -->|no| Next[Sensitive paths, then push protection]
    Bypass --> Next
```

For merging merge requests into a protected branch:

- **Approvals needed** (default 1): approvals from people with write
  access, not counting the author, or bots unless **Count approvals by
  bots** is on. Bots the author owns never count.
- **Dismiss approvals when the changes change** (on by default): a new
  revision makes earlier approvals stale, unless it's a rebase that keeps
  every change's patch the same.
- **Dismiss approvals on every new revision** (off by default): stricter,
  even a rebase that keeps every patch needs new approvals, since the code
  it builds on changed.
- **Require resolved threads** and **Require the branch to be up to date
  with the target**.
- **Only one maintainer: their own review counts** (off by default): for
  repositories where exactly one person has write access, so nobody else
  could approve. While that holds, their review of the latest revision
  counts in place of approvals (see
  [working alone](../user/merge-requests.md#working-alone)). People with
  write access through collaborators, teams, or an organization's owners
  count; bots and instance admins without such a role don't. A second
  person with write access ends it at once. Bots can't turn it on. Under
  it, a required check also counts statuses from a bot of that person
  that the rule names as the check's reporter, unless that bot pushed to
  the merge request.
- **Stricter review for some changes** (folded away until opened):
  - **Needs an approval by a person when it …** (none by default): facts
    of the merge request's diff that need an approval by a person other
    than the author, whatever bots' approvals count for otherwise: files
    outside its work order's scope, dependency changes, deleted tests,
    added binaries, mode changes, hidden characters, or possible secrets (see
    [facts](../user/merge-requests.md#facts)). In the API: `fact_rules`.
  - **Every changed file viewed by an approver** (off by default): every
    file of the diff must have been viewed by a counting approver when
    they approved. In the API: `require_viewed_files`.
  - **Owners of every touched area approve** (off by default): each area a
    merge request touches needs approvals from its owners, as the
    `OWNERS.toml` files of the default branch name them (see
    [owners](../user/merge-requests.md#owners)). In the API:
    `require_owners`.
  - **Team that may approve for any owner** (optional, `org/team`): its
    members' approvals meet any area, shown and recorded as overrides. In
    the API: `owners_override`.
- **Review tiers** (folded away until opened): how much review a change
  needs from what it changes, one tier per line, the most demanding first
  (see [review tiers](../user/merge-requests.md#review-tiers)). A tier
  that needs no approvals lets its changes merge without human review;
  only people can save one, and the rules table marks it. In the API:
  `tiers`.

- **Required status checks:** status contexts that must report `success`
  on the commit that lands, one per line (`ci/build`). Add `by` and names
  to count only those reporters' statuses (`ci/build by ci-bot`).
  `slath` stands for the CI of Slath itself: with `ci/Tests/build by slath`,
  only what Slath saw a job do counts, never what somebody reported.
  Add `or skipped` (`ci/web or skipped by ci-bot`) for a check that doesn't
  always have to run, such as one of a workflow for part of the files. It
  then also counts when it reports `skipped`. In the API:
  `status_skipped_ok`.
  Statuses from the merge request's author and from the author's bots
  (owned by them, or by an organization whose only owner they are) never
  count, whatever the rule says, except under the one-maintainer policy
  above.
- **Accept statuses on the merge request's head for rebase and merge
  commits** (on by default). Off, only a fast-forward merge can use the
  head's statuses.

With several matching rules, the highest number of approvals applies, any
rule can turn on a requirement, bots count only if every rule allows it,
the one-maintainer policy applies only if every rule has it,
tiers come from one rule (two rules with tiers for one branch block merging),
any rule can require owners and an override team counts only if every rule names it,
and may merge only if every rule lists them,
and the required checks of all rules apply (with reporter lists, only
reporters on every list count, and `skipped` counts only if every rule
that requires the check accepts it).

### Sensitive paths

Bots can't change sensitive paths on any branch, and on protected branches
a merge request that changes one needs a maintainer's approval (see
[sensitive paths](../user/bots.md#sensitive-paths)). Slath has a built-in
list: CI workflows, `.slath/`, code-owner files, and agent instruction
files such as `AGENTS.md`. Repository administrators add their own under
**Settings → Branch protection → Sensitive paths**.

To add paths for every repository of the instance, for example another
CI system's files or the instruction files your teams' agents read, list
them in the configuration:

```toml
[sensitive_paths]
extra = [".buildkite/**", ".gitlab-ci.yml", "**/CONVENTIONS.md"]
```

The globs use the same syntax as a repository's own: from the repository
root, `**` any path (`**/` whole folders), `*` within a folder name, `?`
one character, at most 100 globs of at most 255 bytes, matched regardless
of upper and lower case. An invalid glob stops `slath serve` from starting
and names it. The paths apply after a restart, to bot pushes and merge
requirements alike. Neither the configuration nor repositories can remove
a built-in path; repository settings and
`GET /api/v1/repos/{ns}/{repo}/sensitive-paths` (`instance`) show the
instance's paths next to the built-in ones.

A refused push changes nothing: no ref moves and nothing is recorded. Tags
aren't affected by branch rules (moving or deleting a tag needs the
maintain role). Changes to rules are recorded in the audit log.

## Tag rules

Releases are tags, and a published version shouldn't change. By default
anyone with push permission creates tags, and maintainers and admins move
or delete them. Tag rules change that for tags matching a pattern, under
**Settings → Tags** (or `POST /api/v1/repos/{ns}/{repo}/tag-rules`):

- **Who may create** matching tags: writers (the default), maintainers,
  admins, or nobody (to keep a pattern free).
- **Who may move or delete** them: maintainers (the default), admins, or
  nobody. With nobody, matching tags are **immutable**: once pushed, not
  even an administrator can move or delete them.
- **Teams** of the repository's organization whose members may also do
  what the rule allows, for example a release team that publishes
  `web@*` tags while other writers can't. They still need push
  permission.

Patterns use the branch protection syntax: `v*`, `web@*`, `api/v*` (`*`
doesn't match `/`). When several rules match a tag, each must allow the
push. A rejected push names the rule:

```text
remote: slath: refs/tags/v1.0: the tag rule v* makes matching tags immutable: they can't be moved or deleted
```

The rules hold for `git push` and `jj git push` (`--tag`, `--all`, and
tracked tags) alike, and a push with one refused tag is refused as a
whole. The settings page shows each rule's roles as a row of steps,
filled for the roles that may, and a lock where nobody may. Saving a
pattern that has a rule replaces it; adding and removing rules is in the
audit log.

## Deploy keys

A deploy key is an SSH key of one repository, for a machine rather than a
person: a build server that clones, or a deployment that pushes. Admins of
the repository add them under **Settings → Deploy keys** (in sudo mode) or
through the API with a `repo:write` token:

```sh
curl -H "Authorization: Bearer $TOKEN" -d '{"key": "ssh-ed25519 AAAA… deploy@ci", "can_push": false}' \
  https://slath.example/api/v1/repos/alice/demo/keys
```

- A key is **read-only** unless `can_push` is set. With it, the key pushes
  like a writer: branch protection and tag rules apply, it can add tags but
  not move or delete them, and it never changes settings.
- A key reaches **its repository only**. Every other repository, public
  ones and forks of this one included, answers "repository not found".
- A key belongs to exactly one person or repository: one already in use
  anywhere is refused without saying where. Generate a key per repository.
- `GET …/keys` lists them with their last use, and `DELETE …/keys/{id}`
  removes one; the next connection with it fails. Adding and removing are
  in the audit log, and actions taken with a key name it there.

## Merge request lists

The list of open merge requests is grouped by each one's readiness, as
its readiness card shows it. Slath stores that readiness and computes it
again after anything it depends on changes. A list view first computes
up to 100 outdated ones matching its filter, then groups them. After a
change that touches many merge requests at once, such as a change of
team membership, any beyond that show under "Readiness not computed yet"
until a later view computes them. A person's start page, Your work, uses
the same limit for all the merge requests it shows; those beyond it count
as "not checked yet" in its readiness bars:

```toml
[limits]
mr_list_readiness_rebuilds = 100   # 0 groups only what is current
saved_views_per_repo = 20          # saved list views per person and repository
mr_group_members = 10              # merge requests in one linked group
```

People can save views of the list (its state, filters, view, and order)
under a name. A saved view is only the list's query: opening it shows
what that person can read at the time. Saved views are deleted with the
account or the repository.

Linked merge requests, which merge together across repositories, hold
at most `mr_group_members` merge requests each.

## Change sources

Branches that exist only to carry a merge request, such as the
`push-<change ID>` bookmarks of `jj git push --change`, are change
sources. Each repository names them by a prefix, `push-` by default,
under **Settings → General → Merge requests → Branches that open a merge
request** or as `change_source_prefix` in the repository API (audited as
`repo.change_source_prefix`). Pushing a change source without an open
merge request opens one as the pusher, into the default branch, titled by
the tip commit; pushes over HTTPS need a token with `mrs:write` for that.
Git users get the same by pushing to `refs/for/<target>[/<topic>]`: Git
runs receive-pack with `receive.procReceiveRefs=refs/for`, so the managed
`proc-receive` hook (another link to `slath` in `<data_dir>/hooks`, made
at startup like the others) has the server write the change source
instead, after the same checks as a push of that branch; no `refs/for/`
ref is ever stored. An empty prefix refuses such pushes.
When that merge request merges or closes, Slath deletes the change source,
unless it moved since, is protected against deletion, or is the source of
another open merge request.
Forks' branches are never change sources. Branch lists, branch selectors, and the
"recently pushed" banner leave them out; they stay ordinary branches for
Git and jj, so anyone who can read the repository can fetch them. An empty
prefix turns this off. Repositories that already had `push-` branches
when the instance was upgraded to this version start with it off, so
nothing they list disappears unasked.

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

## Issues

Every repository has issues unless they are turned off. Issues and merge
requests share one sequence of numbers per repository, so `#12` is never
ambiguous.

- Anyone who can read the repository and is signed in can open issues and
  comment. Authors edit and close their own issues and edit their own
  comments; the write role edits and closes any issue; the maintain role
  also hides and deletes others' comments (recorded in the audit log).
- Markdown in issues and comments links references: `#12` and
  `owner/repo#12` (issues), `@name` (people), `@org/team` (teams),
  `~bug` or `~"needs review"` (labels of the repository), `%v1.0` or
  `%"Q3 cleanup"` (milestones), and commit IDs (7 to 40 hexadecimal
  characters, or `owner/repo@abc1234`). A reference shows the target's
  title and state only to people who can read it; for everyone else it
  stays plain text and reveals nothing. Team references link only for
  members of the organization.
- The editor suggests references while typing. The same suggestions are
  available with a token at
  `GET /api/v1/repos/{owner}/{repo}/references?kind=user|team|item|label|milestone&q=`:
  at most 10, only from repositories the caller can read, never with email
  addresses, and 60 requests a minute per user. People are ranked by taking
  part in the issue (`item=<number>`), then by access to the repository.
  With open registration, someone without access of their own to the
  repository is only offered people who already took part in it. A reference to another
  issue adds "mentioned this in" to that issue, shown only to people who
  can read where the mention was made.
- Titles have up to 256 characters; descriptions and comments are limited
  by `limits.text_max_bytes` (256 KiB by default).
- Rendering Markdown and reStructuredText, in texts and in files, has
  limits too, so that no document can hold the server up. Quotes, lists,
  and other markup nested deeper than `limits.markdown_max_nesting` (100)
  keep only their text, and a document whose HTML would be larger than
  `limits.markdown_max_html_bytes` (4 MiB) is shown as its source. At most
  as many documents as the host has CPU cores are rendered at once; the
  others wait their turn. Previews need a signed-in person.
- The source and blame views of a file show at most
  `limits.source_max_html_bytes` (8 MiB) of HTML: without highlighting if
  that would take more, and cut after the lines that fit, with a note. The
  raw file has them all.
- Lists of files, branches, tags, and commits, in pages, the API, and
  webhooks, cut the subject of a commit and its author's name and address
  after `limits.commit_subject_max_bytes` (1 KiB) and end them with "…". A
  commit's own page shows its message up to `limits.render_max_file_bytes`
  (1 MiB).

### Search

- `/-/search` (the Search link in the header) finds issues by words in
  their title, description, or comments, and repositories by part of their
  name or description. Issues accept `"exact phrases"`, `-excluded` words,
  and `or`. Each repository's issue list links to a search limited to it.
- Results contain only what the searcher can read: the database filters
  before ranking and paging, so private matches are never counted and
  pages are always full. Deleted and hidden comments don't match.
- The API offers the same with `GET /api/v1/search/issues?q=&repo=` and
  `GET /api/v1/search/repos?q=`. A token without `repo:read` searches like
  an anonymous visitor.
- Search uses PostgreSQL's full-text search with the language-neutral
  `simple` configuration (words are matched exactly, without stemming) and
  the `pg_trgm` extension, which the upgrade enables. It is part of
  PostgreSQL's standard contrib modules.

### Notifications

- People are notified about issues they opened, commented on, or are
  assigned to, when they are mentioned (`@name`, or `@org/team` for the
  team's members), and about every issue in repositories they watch.
  Creating a repository watches it. Nobody is notified about their own
  actions.
- The Watch button at the top of every repository page watches it; Unwatch goes
  back to being notified only about issues you take part in. The
  Notifications box in an issue's sidebar shows whether you are subscribed
  and subscribes to or unsubscribes from that issue; unsubscribing silences
  it even if you opened it or watch the repository.
- Notifications collect in the inbox (`/-/notifications`, one entry per
  issue, marked unread on new activity) and, if the instance sends email
  and the address is confirmed, as one email per event, threaded per issue
  with `List-Id` and a one-click `List-Unsubscribe` link. People turn email
  off under Settings → Notifications.
- Read access is checked when a notification is created, when its email
  is sent, and when the inbox is shown: someone who loses access hears
  nothing more and no longer sees earlier entries. With a token, the API
  (`GET /api/v1/notifications`, `PATCH /api/v1/notifications/{id}`) needs
  `user:read` (`user:write` to change) and shows entries of private
  repositories only with `repo:read`.

### Private reports

- An administrator of a repository can let people
  [report security problems privately](../user/private-reports.md). They are
  off at first.
- An account can file `limits.reports_per_day` reports within 24 hours (10 by
  default), in all repositories together.
- Reports are in the database and in backups. Their files are stored like
  attachments. Site administrators can read a report as they can read a
  private repository.

### Attachments

- People who can comment can attach files, up to `limits.attachment_max_bytes`
  (25 MiB by default). The API takes them as `multipart/form-data` (a `file`
  part, token scope `issues:write`) at
  `POST /api/v1/repos/{owner}/{repo}/attachments` and answers with the URL and
  ready-made Markdown.
- Attachments are served from `/{owner}/{repo}/attachments/{id}/{name}` to
  people who can read the repository, and from nowhere else: an attachment of
  a private repository is "not found" for everyone else, and an ID only works
  with its own repository.
- PNG, JPEG, GIF, and WebP images (recognized by their content, not their
  name) display inline. Everything else, including SVG, HTML, and PDF, is a
  download, served in a sandbox with `nosniff`.
- Images are stored without their metadata. Slath keeps only the parts a
  browser needs to show the image (pixel data, palette, color profile, and
  similar) and drops the rest: EXIF and GPS data, XMP, comments, text and
  unknown chunks, and anything after the image's end. The pixels themselves
  are never re-encoded.
- Before it's dropped, the metadata, and the text of a kept color profile,
  is scanned with the repository's push protection rules: a block-rule
  finding refuses the upload, other findings are shown to the uploader as
  warnings. Allowances and the allowlist apply as they do for pushes, and
  push protection set to `off` turns the scan off. Slath can't check what
  an image shows, only its metadata.
- Images over `limits.image_max_pixels` (40 million by default) are
  refused, and so are images that don't decode. Animated GIF, PNG, and WebP
  images are kept but offered only as a download, never shown inline; only
  their first frame is decoded. The limit counts all frames of an
  animation together, as the file declares them, since whoever downloads
  it decodes them all; a frame that doesn't fit the image is refused.
- At most `limits.image_max_concurrent` (2 by default) images are decoded
  at once, for attachments, avatars, and logos together; more uploads wait
  their turn. Each decode may use up to eight bytes per allowed pixel.
- The uploader and repository admins can remove an attachment: **Remove
  image** under an image they may remove, or
  `DELETE /api/v1/repos/{owner}/{repo}/attachments/{id}` (token scope
  `issues:write`). Its bytes are deleted at once (the file too, unless
  another attachment has the same content), its URL then answers "410
  Gone", and comments show "Image removed by @name" in its place. A
  record of it stays: its digest, who uploaded and who removed it, and
  when. Removals are in the audit log as `attachment.removed`. Removing an
  attachment is the one way to delete content short of deleting the
  repository; backups taken before still have it (see
  [Backups](backup.md)).
- Files are stored once per content under `<data_dir>/blobs/`. A file nothing
  uses any more (its repository was deleted, or an avatar was replaced) is
  deleted after `limits.blob_grace_period` (24 hours by default). Files left
  by interrupted uploads are deleted after the same time.

### Avatars

Users (Settings → Profile) and organization owners (organization settings)
can upload a PNG, JPEG, or WebP avatar of up to `limits.avatar_max_bytes`
(5 MiB by default). It is cropped to a square, scaled to 256 × 256 pixels,
and stored as a new PNG, so EXIF data such as GPS coordinates and camera
details is not kept. Without an upload, a pattern generated from the name is
shown. Avatars never come from external services.

### Writing Markdown

Issue descriptions and comments use the Markdown editor:

- **Rich text** shows formatting while you type; **Markdown** shows the
  source with highlighting. The button next to the toolbar switches between
  them, and the choice is remembered. Text the rich editor would rewrite
  (for example setext headings or reference-style links) opens as source.
  Text you don't change is saved exactly as it was.
- The toolbar and its shortcuts (listed under **Shortcuts**) format text;
  Tab always leaves the editor. Typing `@`, `#`, `~`, `%`, or `owner/repo#`
  offers people, issues, labels, and milestones.
- **Preview** shows the text as it will be published.
- An alert stands out as a notice: start a quote with `[!NOTE]`, `[!TIP]`,
  `[!IMPORTANT]`, `[!WARNING]`, or `[!CAUTION]` on its own line.
- A code block that names its language after the opening fence
  (```` ```rust ````, ```` ```py ````) is highlighted as in the code view;
  the names are Pygments' names and aliases of the languages it knows.
- Ctrl+Enter sends the form. In a comment, Ctrl+Shift+Enter comments and
  closes the issue (or reopens a closed one); without text it only changes
  the state.
- Files can be attached with the paperclip button, by pasting, or by
  dropping them; links to issues and commits on this instance become short
  references when pasted.
- Unsent text is kept in the browser until the form is sent; signing out
  removes it.
- Without JavaScript, the field is a plain text box.

### Labels, milestones, and assignees

- A new repository starts with the labels bug, enhancement, documentation,
  question, good first issue, help wanted, duplicate, and wontfix, which
  can be changed or deleted like any other.
- The maintain role creates, edits, and deletes labels (name up to 50
  characters, a color, an optional description) and milestones (title up
  to 100 characters, optional due date and description; open or closed)
  on the repository's Labels and Milestones pages. Label names and
  milestone titles are unique per repository regardless of case.
  Deleting a label removes it from all issues; deleting a milestone leaves
  its issues without one.
- The write role applies labels, sets the milestone, and assigns up to 10
  people from the issue's sidebar, which suggests names while you type. Only people who can read the repository
  can be assigned. Each change appears on the issue's timeline.
- The issue list filters by labels, assignee, author, and milestone, and
  sorts by creation or last update. Filters combine: an issue must match
  all of them, including every listed label. The API takes the same
  filters (`labels`, `assignee`, `author`, `milestone`, `sort`) and sets
  `labels`, `assignees`, and `milestone` with `PATCH` on an issue.
