<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Merge requests

A merge request asks to merge a branch into another branch of the same
repository, usually the default branch. It works the same whether you use
Git or jj, and it needs no hooks or client configuration.

![The merge request Coupon codes at checkout by lin: open, with two revisions. Its readiness card says Approval required and lists what's missing: an approval for one of three changes, an approval by a person for the changed dependencies, and the owners of two areas.](images/merge-request-light.webp "A merge request and its readiness card")

A merge request moves between these states; while it's open, each push
to its branch adds a revision:

```mermaid
stateDiagram-v2
    accTitle: The states of a merge request
    accDescr: A push and Create merge request open it, as ready or as a draft, and Mark as ready and Mark as draft switch between them. An open merge request is merged in Slath or by pushing the target, and closed by Close merge request or by deleting its branch. A closed one can be reopened, a merged one can't.
    [*] --> Open: push and open
    state Open {
        [*] --> Ready
        [*] --> Draft: Create as draft
        Ready --> Draft: Mark as draft
        Draft --> Ready: Mark as ready
    }
    Open --> Merged: merge, or push the target
    Open --> Closed: close, or delete the branch
    Closed --> Open: reopen
    Merged --> [*]
```

## Working with Git or jj

Every step works the same with Git and with jj: nothing to install or
configure beyond the repository's address and your credentials (an SSH
key, or a personal access token from **Settings → Access tokens** as the
HTTPS password). The commands below use `https://slath.example/alice/demo.git`;
use your repository's address from **Clone**, which shows the clone
command for your tool over HTTPS or SSH. Each pair shows the same
step with Git, then with jj.

Get the repository:

```sh git clone
git clone https://slath.example/alice/demo.git demo && cd demo
```

```sh jj clone
jj git clone https://slath.example/alice/demo.git demo && cd demo
```

Commit your work on a branch and push it. The push prints the link to open the
merge request (see [Opening a merge request](#opening-a-merge-request)):

```sh git push-branch
git switch -c my-topic
git add -A && git commit -m "Add notes"
git push origin my-topic
```

```sh jj push-branch
jj commit -m "Add notes"
jj bookmark create my-topic -r @-
jj git push --bookmark my-topic
```

Update it after review by pushing again: each push is a new revision.
Amending and rewriting are fine; the merge request follows each change
across revisions:

```sh git update
git add -A && git commit --amend --no-edit
git push --force-with-lease origin my-topic
```

```sh jj update
jj squash --into my-topic
jj git push --bookmark my-topic
```

When the target moved on, bring the branch up to date by rebasing it on
the target and pushing (or use [Update branch](#updating-the-branch) on
the server). If the rebase stops at a conflict, resolve it and continue
as the comment says:

```sh git rebase
git fetch origin
git rebase origin/main
# On a conflict: resolve the files, then git add <files> && git rebase --continue
git push --force-with-lease origin my-topic
```

```sh jj rebase
jj git fetch
jj rebase -b my-topic -d main@origin
# On a conflict: resolve it (jj resolve, or edit the files), then push
jj git push --bookmark my-topic
```

After a change on the server (**Update branch**, applied suggestions, a
maintainer's edit), take the new revision before you change more:

```sh git catch-up
git pull --rebase origin my-topic
```

```sh jj catch-up
jj git fetch
```

After the merge request is merged, continue from the updated target:

```sh git after-merge
git switch main && git pull origin main
```

```sh jj after-merge
jj git fetch && jj new main@origin
```

## Opening a merge request

Push a branch. Git (or jj) prints a link:

```text
remote: slath: Create a merge request for my-topic:
remote: slath:   https://slath.example/alice/demo/compare?source=my-topic
```

For an hour after the push, the repository's front page, its branch list,
and the merge request list also show a notice, "You pushed to … recently",
with **Create merge request**. After pushing several branches, it names
them all in one notice, and **Create merge request** lets you choose the
branch.

The link opens the compare page. It shows the commits and the changes of
the branch against the target, and a form with:

- **Title**: the commit message's first line if the branch has one commit,
  otherwise the branch name.
- **Description**: the repository's [template](templates.md#merge-requests),
  if its default branch has one.
- **Reviewers**, **Assignees**, **Labels**, and **Milestone**.
- **Create as draft**: a draft can't be merged in Slath, and reviews are
  requested only once you mark it as ready. Pushing its commits to the target
  still merges it ([Merging by pushing the
  target](#merging-by-pushing-the-target)).

You can also pick the branches yourself under **Merge requests → New merge
request**, or open a merge request through the API (`POST
/api/v1/repos/{namespace}/{repo}/merge-requests`).

To merge a branch of your fork into the original, see
[Merge requests from a fork](forks.md#merge-requests-from-a-fork).

### Without naming a branch

You can open a merge request straight from a push, without a branch of
your own. With Git, push to `refs/for/<target>`; with jj, push the change
with `--change` (`-c`). Slath opens the merge request right away, with
the commit's first line as the title and the rest of its message as the
description:

```sh git push-change
git add -A && git commit -m "Add notes"
git push origin HEAD:refs/for/main/notes
```

```sh jj push-change
jj commit -m "Add notes"
jj git push --change @-
```

```text
remote: slath: Opened !7 for change nxrooqlm:
remote: slath:   https://slath.example/alice/demo/merge-requests/7
```

Push the same way again to add a revision:

```sh git update-change
git add -A && git commit --amend --no-edit
git push origin HEAD:refs/for/main/notes
```

```sh jj update-change
jj squash --into @-
jj git push --change @-
```

Behind this is an ordinary branch: jj names it after the change (such as
`push-nxrooqlmmsqw`), and Git's push names it after what follows the
target, here `push-notes`. Without such a topic, `git push origin
HEAD:refs/for/main` names the branch after the commit's change ID if it
has one (jj's, or a `Change-Id` trailer, see [Changes](#changes)), so
the next push of the same
change finds it again, and otherwise after the commit ID; the push says
what to push next time. A target with slashes works too:
`refs/for/release/2.0/notes` goes into `release/2.0`. A jj user can take
over a change a Git user pushed (and the other way round): `jj git fetch`,
`jj bookmark track push-…@origin`, then push as above.

The merge request shows its source as **change nxrooqlm** where the
branch is named after a change, branch lists leave these branches out,
and Slath deletes the branch when the merge request merges (also by a
push of the target) or closes, unless someone pushed to it since. To
reopen a closed one, push it again first.

The same holds for any branch whose name starts with `push-`, however it was
pushed. Whatever lets you push is enough: an SSH key, or over HTTPS a token
with `repo:write`, since the push itself asks for the merge request. Opening
one in the browser or through the API, reviewing, and merging in Slath need
`mrs:write` as usual. Repository administrators choose the prefix under
**Settings → General → Merge requests → Branches that open a merge request**,
or turn all this off by leaving it empty. In forks, such branches are ordinary
branches, and `refs/for/` opens nothing.

Only one merge request can be open for the same source and target.
Merge requests share their numbers with issues: `/{namespace}/{repo}/12`
leads to issue 12 or merge request 12, whichever it is.

## Revisions

Every push to the source branch records a new revision, also after a
rebase or an amended commit (`git push --force`, `jj git push`). The
conversation lists each revision; **Compare with previous** shows what
changed since the one before. After a rebase, that includes the changes
that came from the target.

![The conversation of a merge request: its description, revision 1 with three commits, a thread on line 4 of a migration, revision 2 with one change modified and a link to compare it with the previous one, and two approvals.](images/timeline-light.webp "The conversation, with a revision per push")

Some merge requests can only be reviewed as a whole, for example when the
branch contains merge commits. The timeline says so at the revision.

The API lists them at `GET …/merge-requests/{n}/revisions`, oldest first,
with each revision's head, base, merge base, commit count, and who pushed
it.

## Changes

Slath tracks each commit of a merge request as a **change**, so reviews
can follow a commit through rebases, amends, and rewrites. A merge
request has three tabs: **Conversation**, **Changes** (the stack: each
change with its current commit), and **Files** (the diff of every changed
file). The Changes tab shows each change's ID. It uses jj's format: for
commits made with jj, it's the ID `jj log` shows; for commits made with
Git, it's the ID jj would give that commit. Nobody needs hooks, trailers,
or any client configuration. [Stacks](stacks.md) walks through working on a
stack of several changes with Git and jj.

![One change of a merge request in its second version: its two versions with a form to compare them, its checks, its facts with the path class migration, the stack beside it, and below, the author's brief with its motivation.](images/change-light.webp "One change, its versions, and its brief")

When you push a new revision, Slath matches each commit to a change, in
this order:

1. **IDs.** jj's `change-id` header, a `Change-Id:` trailer (as Gerrit
   tools write them), or the ID jj gives a Git commit. A Git commit that a
   jj user later edits keeps its change, because jj writes exactly that ID
   into the edited commit. IDs only count within the same merge request.
2. **Identical patch.** After a plain `git rebase`, the commits are new
   but their patches are the same.
3. **Similar content.** A commit without a known ID whose patch is close
   to a change that's no longer in the stack, for example a jj commit
   edited with `git rebase -i`. These are marked **Inferred**. They never
   carry approvals over, since the patch changed.
4. Otherwise, a **new** change.

Pushing to the source branch reports this right away, in the same form
for `git push` and `jj git push`:

```text
remote: slath: merge request !12 for my-topic, revision 3: https://slath.example/alice/demo/merge-requests/12
remote: slath:   kxyzabcd unchanged          Add the parser
remote: slath:   lmnopqrs updated (version 3) Handle empty input
remote: slath:   nopqrstu new                Add a flag
remote: slath:   qrstuvwx returned (version 2) Add tests
remote: slath:   zyxwvuts removed
```

**Unchanged** means the change was only rebased, if anything: it has the
same patch, in the same place, down to the whitespace.
**Removed** changes aren't in the stack anymore: abandoned, squashed into
another change, or rewritten without an ID. A removed change **returns**
when a later push brings it back (by its ID, for example after
`jj op restore`, or by pushing the same commit again); it's still the same
change, with its history. Squashing two changes never merges them: the one
you squash into is updated, the other is removed. When you split a change,
the part that keeps its ID continues it and the other part is new.

If recording the revision takes longer than a few seconds, the push only
prints the link, and the merge request updates a moment later.

If two equally similar changes could fit, the commit becomes a new change
and the Changes tab says which ones it may continue. The timeline sums up
each push, for example "rebased onto main, 2 changes modified, 1 added,
1 returned".

**Unresolved commits** block merging: a commit whose header and trailer
name different changes, or two commits with the same ID. The author, or
anyone who can push the source branch, picks a change for each of them on
the Changes tab. The choice is kept for the next pushes. A change that was
matched and could be matched otherwise (split into a new change, or
continuing a removed one) offers that under **Match it differently**.

The Changes tab draws the stack as the stack column on a change's page
does (see below): the target branch, then each change with its ID, icons
for its review and checks, its author, and its commit. After the first
revision, a badge says what the latest push did to each change: **New**,
**Updated**, **Unchanged** (only rebased, so there's nothing new to
review), or **Returned**; point at or tap it for the revision. Removed
changes are dashed squares below the stack with the revision that removed
them; their pages stay, with all their versions and comments.

Each change's title leads to its page. It draws the change's versions as
circles joined by a dashed line, oldest first, the shown one filled, each
with an icon for its checks, its revision, author, age, commit, size (files and
lines added and removed), comments on it, and how it was matched
(by its ID, by its patch, by similar content, or by hand), with
the change's history. **Compare version … with version …** compares any
two versions:

- **Exact**, when both versions have the same parent: the diff is
  exactly what changed between them.
- **Diff of patches**, when the parents differ (after a rebase): the two
  patches are compared, so the rebase itself doesn't show. **Tree diff,
  including the rebase** shows everything that's different. Patches don't
  always show that the same lines are in another place now; the page says
  so when that's the case.

If the commit description changed between the two versions (reworded
with `git commit --amend` or `jj describe`), **Description changed**
above the diff shows both line by line, with removed and added lines
marked.

**Briefs.** A version can have a brief: items saying what it's for
(Motivation), what behaves differently (Effects, each with what happened before
and after), its Risks, Known gaps, Rollout steps, and how it was checked
(Verification). It shows as **Brief** above the change's diff, grouped by kind
and marked as its author's claim. The merge request's author and anyone who can
push to the repository can **Write a brief** (or **Edit the brief**) on the
latest version while the merge request is open: the form starts with Motivation
and shows only the kinds that have items. For another one, choose its **Kind**
under **Add an item** (each says what it's for) and press **Add**; an item you
empty is left out. Under **Points at**, an item can name the code it's about,
one place per line: a file (`src/a.rs`), lines (`src/a.rs:10-20`), or removed
lines (`src/a.rs:old 10-20`). Each must be in the version's diff, and the brief
links it to its hunk. **Places in this diff**, above the items, lists them all:
each file and the lines of its hunks. As you type in Points at, the matching
ones are suggested (Down shows them all on an empty line; Enter, Tab, or a tap
takes one). Once an item points at the code, the brief also says, in words and
as a bar, how many changed hunks its items point at, and lists the others,
whose headers in the diff say **No brief item points here**. That's the
author's claim of what the brief covers, not a check of the code, and no
requirement uses it.

A new version starts without a brief, but its page shows the items of the
earlier version's brief whose places are unchanged in it, at their new
lines and marked **from v1**; the others stay on that version, which the
page links to. **Write a brief** then starts from the earlier brief, so
you confirm or correct it instead of starting over.

A merge request with several changes can also have a brief of its own, for what
the changes do together: **Write a brief** above the conversation, with the
same items, whose places point into the whole diff of the revision. It shows
there as **Brief**, its places leading to the Changes tab, where hunks none of
its items points at say so. Each revision has its own; a new revision shows the
items of the earlier one whose places are unchanged. A merge request of one
change doesn't offer it, as that change's brief already says the same. Saving
again keeps the earlier text as an edit. A new version starts without a brief.
Comparing two versions also shows **Brief changed** when their briefs differ,
with each item marked new, updated, or removed. Agents write briefs through the
API ([briefs](agents.md#briefs-what-a-change-is-for)). Anyone who may comment
can **Comment** on one item of the brief, right under it; the thread shows in
the conversation with the item quoted and counts like any other thread. It
stays with the item while newer briefs keep it word for word; once one changes
or drops it, the thread is marked **On an earlier brief**.

Beside the change (below it on narrow screens), **Checks** lists the
statuses reported for the shown version's commit, each with who reported
it. Statuses belong to one commit: a new version starts with none, and an
earlier version's page says its checks don't count any more.

In a stack of more than one change, the change's page draws the whole
stack beside it (below it on narrow screens) as a graph: the branch it
builds on, then each change as a square on one line, bottom first, the
shown one filled. Each change has its subject and ID, a person icon for
its review (a check when approved, a cross when someone asks for changes,
a magnifier while no one has reviewed it), an icon for its checks, and a badge
when it landed or is new or returned in this revision; point at or tap an
icon to read it in words. A dashed square is a change that a later
revision removed. Above the change, the arrows next
to **Change 2 of 6** move down and up the stack, and those next to
**Version 1 of 3** through the shown change's versions. While focus is on
the change's page (for example after tabbing to one of these buttons), the
keys **k** and **j** do the same for changes, and **[** and **]** for
versions. A merge request of a single change has none of this, as there's
nothing to move between.

**Compare with previous** on a revision in the timeline compares two
revisions with `git range-diff`. That's marked **heuristic**: it pairs
commits by similarity and may pair them differently than the change IDs.
The tree diff between both revisions is one link away. The API serves the
same comparison as plain text at
`GET …/merge-requests/{n}/interdiff?from=<revision>&to=<revision>` (`to`
defaults to the current revision).

### Conflicts recorded by jj

jj can record a conflict in a commit and resolve it later. `jj git push`
refuses to push such commits, but a Git push from the same repository
sends them, and plain Git sees only a strange tree. Slath recognizes them
(by jj's `jj:trees` header or the `.jjconflict-*` folders in the tree),
marks them **Conflict** on the Changes tab and in the stack, and won't
merge until a push resolves them. The push that sends them says so and
links the lowest change with a conflict.

The change's page explains it above the diff, which shows the tree as Git
stores it: the `.jjconflict-base-*` and `.jjconflict-side-*` folders hold
the conflict's base and sides, and `JJ-CONFLICT-README` describes them.
jj carries a conflict over to the changes above it, so the page of a
higher change links the lowest change with a conflict: resolve that one
first. Its page has the commands for jj (`jj new` on the change, resolve,
`jj squash`, push) and for Git (an interactive rebase that stops at the
commit).

On the same page you can also **split** a commit off into a new change,
when it was matched wrongly, or attach a new change to one that was
removed. Both are recorded in the timeline and the audit log, and can be
undone the same way.

## Reviews

Below the conversation, one editor, **Add a comment**, takes comments
and reviews alike; its buttons say what you decide about the current
revision: **Comment**, **Approve**, or **Request changes** (and **Comment
and close**). The author can only comment. Each reviewer's latest
approval or request for changes is the one that counts. Ctrl+Enter
comments. With comments waiting in your pending review, any of the
three sends them along.

A review can also target **one change** of the current revision, through
the API: `POST …/merge-requests/{n}/reviews` with
`{"verdict": "approve", "change": "<change ID>"}` (the full ID or its
first 8 characters, as the stack shows it). A verdict on one change
covers only that change, and stays current while the change keeps its
patch, whatever happens to the others. Requirements hold for every
change: with one required approval, each change needs an approval, of
the whole or of that change; a request for changes on any change blocks
merging; and a change to a sensitive path needs a maintainer who
approved every change. The readiness card names the changes still
missing an approval. Revisions reviewed as a whole
(with merge commits, for example) have no changes to review this way.

The author and people who can triage ask for reviews under **Ask for
reviews**, by username or as `organization/team`; the field suggests
people and the organization's teams as you type. Requested reviewers find
the merge request under **Review requests** (the icon next to
notifications, and a tab of Your work) until they review it.

**Waiting on.** Under its strip, the readiness card shows whom the merge
request waits on: each requested reviewer who hasn't reviewed yet, and the
author while a request for changes blocks it. Each comes with how long ("3
days") and a small bar of that time against the repository's last reminder age,
so the longest wait stands out; it turns amber once that age has passed.
Removing someone and asking them again starts their time again. A draft waits
on nobody. The mergeability API returns the same as `waiting_on`, with `since`
for each.

**Reminders.** When a reviewer hasn't answered for 2 days, they (or a
team's members) and the author hear about it once, and again at 7 days
(**Waiting for review**). The author hears the same while a request for
changes waits on them. Repository admins change the ages under
**Settings → Merge requests → Remind after (days)**: up to three, such as
`1, 3`, or none to turn reminders off; the API takes
`review_reminder_days`. Nobody who can't read the repository hears
about it.

If you'd approve but someone else should decide, open **More ways to review**
under the editor, name them under **Who decides**, and choose **Approve, let
them decide** (a username or `organization/team`; it suggests people and the
organization's teams as you type). Your approval is shown as yours, "approved
and left the decision to bob", but counts for no requirement, and they're asked
to review. It replaces your earlier approval or request for changes, like any
later review of yours. The readiness card says who left the decision to whom
while approvals are missing. The API takes
`{"verdict": "approve", "defer_to": "bob"}`.

When you review again later, the merge request offers the changes since
your last review.

Slath keeps a **ledger** of every such decision: how each commit was
matched to a change, which approvals were kept or went stale and why,
which statuses stopped counting because the head moved, when the target
moved, which signatures a rebase merge removed, and who answered for the
merge request when it merged (also when it merged by a push). It's append-only;
`GET …/merge-requests/{n}/ledger` returns it.

What a new revision does to approvals depends on the branch protection of
the target: by default, an approval stays only if the new revision did
nothing but rebase every change, with Git, jj, or **Update branch**. Slath
repeats the rebase to check: the result must be the same files. Any other
difference makes the approval stale, so that it no longer counts: a space
or an indentation, or the same lines in another place. The timeline notes
either case.

When the target branch is protected and the merge request changes a
[sensitive path](bots.md#sensitive-paths), such as a CI workflow, a file
under `.slath/`, a code-owner file, or an agent instruction file like
`AGENTS.md`, it also needs an approval from a person with the maintain role
or higher, other than the author. Approvals by bots never count for this,
even where bot approvals count otherwise. The readiness card says
"Maintainer approval required" and lists the files.

### Who answers for a merge request

Every merge request has one **accountable person**, who answers for it:

- for a merge request a person opened, its author;
- for one a bot opened under a [work order](work-orders.md), the person who
  delegated the order;
- for any other bot's, the person who owns the bot. A bot of an
  organization has nobody: until someone with write access chooses **Take
  responsibility** in the merge box, it can't be marked as ready or
  merged.

Like the author's, the accountable person's approval never counts for
that merge request, whatever branch protection says, so a bot's work
always needs someone else's approval where approvals are required. Their
request for changes blocks as anyone's does. When their approval is why
approvals are missing, the merge box says so.

To pass the merge request on, the accountable person chooses **Hand over
responsibility** under the merge request's **More actions** and names a
person with write access. Nothing changes until that person accepts
under **Accountable** in the details column (they get a notification);
they can decline, and you can withdraw the offer there. Taking, offering,
accepting, declining, and withdrawing show in the timeline and the audit
log.

Accountability lasts only while the person has the access it takes:
an author while they can push to the merge request's source (their fork,
or the repository itself with write access), everyone else while they
have write access. When someone leaves (their account is deleted, or a
role, team, or organization membership that gave them write access is
removed or lowered), their open merge requests have nobody accountable
and can't be marked as ready or merged until someone with write access
chooses **Take responsibility**. If they get write access back, they
answer for the merge requests nobody took over meanwhile.

Your own merge requests read as before: the merge box and the details
column name the accountable person only when it isn't the author, or
while a handover waits. The API returns it as `accountable` on the merge
request and its mergeability (`{name, how, work_order, offered_to}`, null
with nobody), and takes the steps as
`POST …/merge-requests/{n}/accountable/{step}` with `take`, `handover`
(`{"to": "bob"}`), `accept`, `decline`, or `withdraw`.

#### Reviewing a bot's work

When you answer for a bot's merge request (you own the bot, or you
delegated its work order), choose **Review as the accountable person**
under the editor (under **More ways to review** if you may also approve)
to record that you reviewed what the bot did; the API
takes `{"verdict": "accountable_review"}`. It's offered only where a
bot made a change: pushed by the bot or its work order, or written by
Slath for the bot. A change you pushed yourself is your own work, and
reviewing it yourself would be approving it.

It isn't an approval and counts for no approvals requirement. It counts
where a [review tier](#review-tiers) says `needs accountable review`,
for each of the bot's changes while its patch is the one you reviewed;
a change you added in between needs someone's approval instead. A merge
it let through without other approvals is recorded with the kind of
review `accountable`.

### Working alone

On your own repository you can push to `main` directly, and merge
requests need no approval unless you protect a branch. If you protect it
anyway, to make every change go through a merge request and its checks,
nobody else can approve: your own approval never counts. Turn on **Only
one maintainer: their own review counts** in the branch protection rule
(`"single_maintainer": true`). While you're the only person with write
access, you then review your own merge request and that review counts in
place of approvals.

Review the changes, then choose **Review as the only maintainer** under
the editor; the readiness card's **Review** leads there.
The API takes `{"verdict": "accountable_review"}`. It counts
for the revision you reviewed: after a new push, even a plain rebase,
review again. For a change to a sensitive path, or one that adds hidden
characters, it counts once you've marked every file viewed before
submitting it. Bots still can't push sensitive paths.

Required checks never count a status you report yourself: an agent working with
your token could otherwise claim its own success. Under the policy, let your CI
report with a bot instead. Create a bot (its tokens are made in the browser,
never with an API token), give your CI one of its tokens with `statuses:write`,
and name the bot as the check's reporter in the rule (`ci by my-ci`). Its
statuses then count on your merge requests, unless the bot also pushed to that
merge request: a bot that writes code doesn't certify it. The check reads
"reported by my-ci under the one-maintainer policy", and the merge records it.
Your review never shows or counts as an approval; the timeline shows it as
"reviewed as the only maintainer", and the timeline and the ledger record that
the merge happened under the one-maintainer policy.

Once a second person has write access, for example a collaborator or a
team, the normal rules apply again at once: open merge requests need
their approval as before.

Slath tells you where this matters. While you're the only person with
write access, the branch protection page says when a rule needs
approvals nobody else could give, or a required check only you or your
bots report (those statuses never count on your own merge requests). A
merge request stuck on approvals says "Nobody else with write access can
approve it." and, for repository admins, its readiness card leads to
the setting. Giving someone write access on the Access page says when
that ends the one-maintainer policy.

Every merge request page opens with a **readiness card**: one headline (such as
"Ready to merge", "Approval required", or "Conflicts with main") and the one
thing you can do next, chosen for you: **Merge**, **Review**, **Ask for
review**, **Mark as ready**, or **Resolve conflicts**. Under the headline, a
strip shows each requirement of the target branch as a segment: met (green)
first, then waiting, then blocking (red). Below it, each requirement that isn't
met yet is a line marked waiting (clock, for normal waiting such as missing
approvals or running checks) or blocking (✗, something must change); open a
line to see why and what fixes it. The met ones fold into one line, "4 of 6
requirements met" or "All 6 requirements are met" (✓), that opens to their
list. Above the merge form and the editor at the bottom, the **merge box**
repeats the headline and strip in one line, with a link up to the requirements
still missing. The list of open merge requests is grouped by their cards'
headlines: **Ready to merge** first, so what you can merge now is at the top,
then groups where someone must act (✗: conflicts, failing checks, requested
changes), then groups that are waiting (clock: drafts, missing approvals,
running checks, those in the merge queue). Each group heading counts its merge
requests on all pages. Other lists (State: **All**) show each open merge
request's card as one icon next to its title instead: ✓ ready to merge, clock
for waiting, ✗ where someone must act. Point at it, or use a screen reader, for
the headline. Below the title line, a row also names checks or approvals that
aren't done yet ("1 of 3 checks failed", "Approval required", "Changes
requested"), unless its group's heading already says the same. The API returns
the requirements at `GET …/merge-requests/{n}/mergeability`.

The **View** menu of the list narrows it, together with the state and the
filters:

- **Review requests**: merge requests you or one of your teams are asked
  to review and haven't reviewed yet (in this repository; the icon next
  to notifications lists them for all repositories).
- **Mine**: merge requests you opened.
- **Stalled**: open merge requests without activity (a push, comment,
  review, or edit) for the repository's stalled time. Administrators set it
  under **Settings → General → Merge requests**. If they leave it empty, the
  one in the settings of the organization counts, or 14 days. The menu shows
  the number of days, and whether the organization has set it.
- **Ready to merge**: open merge requests whose card says they can be
  merged.
- **AI observed** and **AI claimed**: merge requests with
  [AI involvement](#ai-involvement) that Slath saw, or that someone
  claims. The two are separate on purpose.
- **Review after landing**: what landed with less than the full review,
  until somebody has [looked at it](#review-after-landing). The menu
  offers it while there is some, and says how many.

Review requests and Mine need you to be signed in. A view only ever shows
merge requests you can read.

In a repository with [projects](projects.md), **Filters** also has
**Project**: merge requests whose current revision changes a file in the
project's folder.

To keep a list you use often, such as your open merge requests with the
label `bug`, pick its state, filters, view, and order, then open **Save
this view** below the filters and name it. Saved views are yours alone
and appear at the top of the View menu. Saving under a name you already
used replaces that view; a list that is a saved view offers **Delete the
saved view**. You can keep up to 20 per repository.

When you approve, Slath notes how many files and changes (hunks) of the diff
you approve you had viewed, counting only what you viewed as it is in that
revision (a file counts when you marked it, or every change of it, viewed). The
approvals line shows it for each approval, for example "Approved by alice (r3,
12 of 15 files and 40 of 52 hunks viewed)", and opens to list the files no
approver had viewed. When the diff is too large to show in full, the hunks are
left out rather than guessed. It's a snapshot: viewing files later doesn't
change it, and an approval kept after a rebase keeps it. Apart from this
snapshot, which files you marked viewed stays private to you. The mergeability
API returns the same as `coverage`.

The timeline stays in one order, oldest first; **Jump to newest** skips
to the end. When you come back after reviewing, the card says how many
entries are new since your review, and a divider marks where they start.
Runs of label, assignee, milestone, and review-request changes fold into
one line you can open. Comments by bots are marked as claims: they never
look like a review.

**More** next to the title marks a merge request as draft or ready, and
closes or reopens it.

## Comments on lines

A **thread** starts on one line or a range of lines of a revision's diff,
on either side (the new text, or the old text a change removed), or on the
merge request as a whole. Others answer in it, and the merge request's
author, the thread's author, or anyone who can push resolves it. Branch
protection can require every thread to be resolved before merging.

![The diff of a new migration with a thread on line 4: noor asks for an index on expires_at, and the lines below, added in the next revision, create it.](images/line-comment-light.webp "A thread on a line of the diff")

A bot can't resolve or reopen a thread a person started. It marks the
thread **addressed** instead: the thread shows "Addressed by …" and stays
open until a person resolves it, so an addressed thread still counts as
unresolved. Resolving or reopening the thread clears the mark, and so
does an answer from anyone but whoever marked it. Bots may resolve the
threads bots started, such as their own notes.

Being marked addressed is a claim, so a thread on lines also says what Git
shows about it: "the lines changed since revision 2" once its lines
changed in a later revision, or "the lines are unchanged" while they're
still there as they were. Whether the change answers the question is
still for a person to judge.

Comments can wait in your **pending review**: only you see them until you
comment, approve, or request changes, and then they appear together.

When a new revision comes in, a thread moves along with its lines if they
are unchanged (marked "from revision N"). If they changed, the thread is
**outdated**: it stays in the conversation and on the revision it was made
on, but never sits on a line it wasn't written about.

On the **Files** tab, select a line number to open a comment form under
that line; set the last line to comment on a range. It works without
JavaScript and with touch. Threads show under the lines they're about,
with a link to answer in the conversation. **Mark viewed** collapses a
file you've reviewed; it opens again by itself when the file changes in a
new revision. The file list marks the files you viewed and counts each
file's threads and how many are unresolved. **Next unviewed file** and
**Next unresolved thread** above the files take you to the next one
below where you are (with the keyboard, **v** and **t** while the diff
has focus, next to **n** and **p** for the next and previous change).

Each change (hunk) has its own **Mark viewed** button in its header too;
marking one takes you to the next. Marking a file viewed marks all its
changes. When a new revision changes a file you viewed, only the changes
that are new or different open again: the ones you saw, with exactly the
same added and removed lines, stay marked viewed, even when a rebase moved
them. Once you've viewed every change of a file, the file counts as
viewed and collapses. This works the same whether the revisions were made
with Git or jj.

In the conversation, each thread shows the code it's about, its replies, and
whether it's outdated or resolved. **Reply…** opens the reply form in place,
and **Cancel** folds it again. **Send reply** sends the answer right away;
**Add to my review** keeps it pending. If you may resolve the thread, **Resolve
thread** in the form resolves it with your reply: at once, or, with **Add to my
review**, when you next comment or review. The **Show** menu above the timeline
narrows the conversation to **Unresolved** threads or to what you wrote
(**Mine**).

The API has `GET …/merge-requests/{n}/threads` (with each thread's current
position; `?resolved=false` lists only the unresolved ones), `POST …/threads`
(`path`, `side`, `line_start`, `line_end`, `pending`),
`POST …/threads/{id}/comments` (`body`, `pending`, and `resolve`, which also
resolves the thread: at once, or with a pending reply when your review is
submitted), and `PATCH …/threads/{id}` with `{"resolved": true}`.
`PUT …/threads/{id}/addressed` marks a thread addressed (`DELETE` clears it),
for whoever may resolve it; the thread JSON names `addressed_by` and
`addressed_at`, and for a thread on lines
`addressed_check: {"lines_changed": …}` while it's marked.

## Suggestions

In a comment on lines of the new side, a `suggestion` block proposes the
text that replaces them (an empty block deletes them):

````text
Shorter:

```suggestion
let total = items.len();
```
````

People who can push to the branch, and the merge request's author,
apply suggestions on the server, one at a time or several together, in
one of two ways, the same for Git and jj users:

- **As a new commit** on top of the branch: its author is whoever made
  the suggestion (the person applying when several people did), its
  committer the person applying, and its message ends with a
  `Co-authored-by` line for each suggester.
- **Folded into its change**: the commit that introduced the lines gets
  the fix, with a `Co-authored-by` line for each suggester, and the
  commits after it are rebased onto it. Every change keeps its ID,
  authors and messages stay, and the person applying becomes their
  committer. It works only when the suggested lines come from one commit
  of the merge request and nothing later conflicts; the result is always
  the same as applying on top. A branch that blocks force pushes takes
  only new commits.

In the conversation, each suggestion shows the lines it replaces and its
text. **Apply suggestion** applies it right away; **Add to batch** collects
several, which **Apply batch** in the merge box applies together. The
merge box also chooses between a new commit and folding. Either way the
result is a revision like any push, and the threads of applied
suggestions are resolved. After a fold, `jj git fetch` shows the
same changes with the fix; with Git, reset your branch to the new one
(`git pull --rebase`) before you push again.

A suggestion can be applied only while its lines are unchanged since it
was made; once they changed, it's outdated. Suggestions changing the
same lines can't be applied together, and what a suggestion adds goes
through the repository's push protection. The branch's protection
applies as for a push.

The API applies them with `POST …/merge-requests/{n}/suggestions/apply` and
`{"comments": ["<comment id>", …], "mode": "commit", "expected_head_oid": "<head>"}`
(`"mode": "fold"` to fold).

## Merging

![The readiness card says Ready to merge: every requirement is met. Below it, the merge form with the strategy Rebase and the option to delete the branch cart-count after merging.](images/merge-box-light.webp "A merge request that is ready to merge")

When every requirement is met, the readiness card offers **Merge** to
people who can merge (the write role). It leads to the merge form at the
bottom, with the strategies the repository allows:

- **Fast-forward** moves the target to the branch's head; only possible
  when the target has nothing the branch doesn't.
- **Rebase** (the default) replays each commit on the target. Authors,
  messages, and unknown headers stay as they were; the committer is the
  person merging, and signatures are dropped because the commits change.
  Each commit carries its change's ID, so jj users who fetch see the same
  IDs as the merge request, even for commits made with Git.
- **Merge commit** adds a commit with both parents ("Merge !12: title"
  unless you write another message).
- **Squash** makes one commit from the first commit's author, with the
  title and description as the message unless you write another. It keeps
  the change's ID if there's one change, and gets a new one otherwise.

Merging uses the head you looked at: if someone pushed meanwhile, it stops
and shows the new revision. If someone pushes to the target while merging,
Slath rebuilds the merge on top, a few times at most. **Delete the branch
after merging** removes the source branch unless it's protected.

Messages you write for merge commits and squashes go through the
repository's push protection like pushed commits do.

When the branch conflicts with the target, the merge box lists the
conflicting files and the commands that resolve them with Git or jj.

The API merges with `POST …/merge-requests/{n}/merge` and
`{"strategy": "rebase", "expected_head_oid": "<head you reviewed>"}`.

### Landing part of a stack

When the bottom changes of a stack are ready and the rest isn't, land
just those: the merge request stays open with the rest. On the page of
the highest change that should land, **Land up to here** names the
changes that land; pick a strategy and land them. It shows when you may
merge and those changes meet the requirements. The API takes the change
to land up to, by its ID or its first 8 characters:
`POST …/merge-requests/{n}/merge` with
`{"strategy": "rebase", "expected_head_oid": "…", "upto_change": "kxyzabcd"}`.
`GET …/merge-requests/{n}/mergeability?upto_change=kxyzabcd` shows what
landing them needs: approvals and requests for changes of those changes
only, the checks of the top one, and no conflicts. When threads must be
resolved, those started on a later change's own page wait for that
change; general threads and threads on the Files tab still count.

Every strategy works. A rebase or squash rewrites what lands, so Slath also
rebases the rest of the branch onto it; that needs the right to push to the
branch, and the page offers them only then. A fast-forward or merge commit
leaves the rest as it is. Either way the rest becomes a new revision on the new
target and keeps its change IDs. jj picks up the rebased rest as the same
changes with `jj git fetch`; with Git, `git pull --rebase` before you push
again. If someone pushes the branch while part of it lands, their push stays
and still has the old commits of what landed; the timeline says so, and
**Update branch** with a rebase drops them. Whenever a push still has changes
that already landed, its output names them.

### Merging by pushing the target

You don't have to merge in Slath. Merge or fast-forward on your machine
and push the target branch, as you would without a merge request:

```text
git switch main && git merge topic && git push origin main
jj bookmark set main -r topic && jj git push --bookmark main
```

Once the target contains the merge request's head, the merge request is
merged by whoever pushed, and its timeline says "merged this by pushing
to main". If the same push also updates or deletes the source branch,
the merge request records that last revision first, so pushing the
target and deleting the branch at once counts as a merge, not a close.
Merge requests whose commits didn't reach the target stay open.

Rebased or cherry-picked commits get new commit IDs, so each change lands on
its own: when the target gains a commit that is the change's latest version,
only rebased, and names no other change of the merge request. Whitespace and
the place of the lines count too. Once every change has landed, the merge
request is merged; until then the timeline lists the changes that did, and the
next push of the branch reports them as `landed` instead of `removed`. A commit
that carries a change's ID but different content only adds a note that the
change possibly landed with modifications; it doesn't merge the change.

### Linked merge requests

Some changes span repositories: a library and the application that uses
it, or a service and its client. Link their merge requests so they land
together, in an order you choose. Git can't land in several repositories
at once, so Slath checks every one first and merges only when all of them
are ready, each with its own approvals, checks, and other requirements.
It then merges them one after another. If a later merge fails anyway,
for example because someone pushed to its target meanwhile, Slath stops
there: the group is partially landed and shows what landed, what remains,
and why it stopped. Merging the group again continues with the rest.

A linked merge request merges only with its group: its own merge, landing
part of its stack, and merge when ready are refused until you unlink it.
Merging by pushing the target still works, and the group then shows it as
partially landed.

You can link merge requests that you may edit (as their author, or with
the triage role), in this instance's repositories. On a merge request's
page, **Linked merge requests** in the details column has **Link a merge
request**: enter another one like `acme/app!7`, or paste its address. It
joins at the end; **Move up** and **Move down** change the order, and
**Unlink this one** takes the page's merge request out. Every member's
page draws the group as a line from the target branch, in merge order,
with each one's readiness as an icon, and its merge box
becomes **Merge the group**: once every member is ready and you may merge
each, **Merge 2 merge requests in order** merges them. Otherwise it says
which one isn't ready yet.

People see only the members they can read. The API sets a group's members in
order with `PUT …/merge-requests/{n}/group` and
`{"members": ["acme/lib!4", "acme/app!7"]}`, where the list includes `n` and a
member can also be given by its URL. `GET` on the same path shows the group and
`DELETE` unlinks `n`; a group left with one member dissolves. A group holds at
most 10 merge requests by default.

`POST …/merge-requests/{n}/group/merge` merges the group. It names every
open member in the group's order with the head you looked at, and
optionally a strategy for each (otherwise its repository's default):
`{"members": [{"merge_request": "acme/lib!4", "expected_head_oid": "…"},
{"merge_request": "acme/app!7", "expected_head_oid": "…"}]}`. You need
the right to merge every member. When any member isn't ready, nothing
merges and the answer lists each one with its reasons. Otherwise the
answer lists what `merged`, what is `remaining`, and the `failure` that
stopped it, if any.

## Merge when ready

While a requirement is still missing (an approval, a check, a resolved
thread), people who can merge can choose **Merge when ready** with a
strategy instead. The merge request then merges as them as soon as the
last requirement is met: when a check passes, a review approves, a thread
is resolved, it's marked ready, or the target moves. It merges once, and
only the commit you saw when you turned it on: if someone has pushed
another one in the meantime, Slath asks you to look again. A notice in the
merge box says who set it.

```mermaid
stateDiagram-v2
    accTitle: Merge when ready, from setting it to its end
    accDescr: Merge when ready waits while a requirement is missing, and Slath checks again whenever something might meet one. Once every requirement is met, it merges once, as the person who set it. If that merge fails, for example on a conflict, it ends. It's cancelled when someone else pushes a new revision, when the merge request is closed, with Cancel merge when ready, or when the person who set it can no longer merge.
    state "Waiting" as Waiting
    [*] --> Waiting: Merge when ready
    Waiting --> Waiting: checked again, still missing
    Waiting --> Merged: every requirement met
    Waiting --> Failed: the merge fails
    Waiting --> Cancelled: someone else pushes,<br/>closed, cancelled by hand,<br/>or the setter can't merge
```

It's cancelled when someone other than the person who set it pushes a
new revision (their own pushes keep it, for the new commit), when the
merge request is closed, with **Cancel merge when ready**, which the
setter, the author, and anyone who can merge may use, and when the person
who set it can no longer merge. If the merge itself fails, for example on
a conflict, the timeline says why. The person who set it gets a
notification when it merged, failed, or was cancelled.

The API sets it with `PUT …/merge-requests/{n}/auto-merge` and
`{"strategy": "rebase", "expected_head_oid": "<head you looked at>"}`
(without `strategy`, it's the repository's default), and cancels it with
`DELETE` on the same path; merge requests show it as `auto_merge`, with
the commit that it merges.

## Merge queue

Two changes can each pass their checks and still break the branch
together. The usual cure is to update every branch before merging, which
starts all checks again whenever something else lands. A merge queue does
this for you: changes line up, and each is tested as the commit that the
branch would then point to, on top of those ahead of it. Only a commit
that passed lands, exactly as it was tested.

An administrator turns it on for the branches of a protection rule, with
**Land changes one after the other through a merge queue** and the
minutes to wait for the checks. From then on, the merge box says **Add to
queue** instead of **Merge**. It needs everything that merging needs,
except an updated branch: the queue takes care of that. **Merge when
ready** joins the queue as soon as every requirement is met.

```mermaid
flowchart TB
    accTitle: How a merge queue tests changes
    accDescr: Three merge requests wait to land on main. Slath builds the commit of the first on top of main, that of the second on top of the first, and that of the third on top of the second, and tests all three at the same time. When the first passes, main moves to its commit, and the tests of the others go on. When the first fails, it leaves the queue, and the others are built and tested again without it.
    main["main"] --> a["!12 on main<br/>tested"]
    a --> b["!15 on !12<br/>tested"]
    b --> c["!9 on !15<br/>tested"]
    a -- "passes" --> land["main moves to !12,<br/>!15 and !9 go on"]
    a -- "fails" --> out["!12 leaves,<br/>!15 and !9 are built again"]
```

Several changes are tested at once, five by default
(`limits.merge_queue_candidates`), so a queue is as fast as the checks
allow. A change that conflicts with one ahead waits until that one has
landed or left. The merge request shows its place in the line, and the
merge request list links to the whole queue.

A merge request leaves the queue without landing when

- a required check fails, or has no result in time,
- it conflicts with the branch, or a requirement isn't met anymore,
- someone pushes a new revision. If you had added it and push yourself,
  it comes back as soon as the new revision is ready,
- it's closed, or gets another target,
- someone chooses **Leave**: whoever added it, or anyone who can merge,
- the person who added it can't merge anymore, or the branch has no queue
  anymore.

The timeline says why, and whoever added it gets a notification.

**The checks have to run for the queue.** Workflows of Slath's CI do that
with the event [`merge_group`](../ci/features.md#onmerge_group). Other
systems get the commit from the [webhook](webhooks.md#events)
`merge_queue` and report on it like on any other. If the queue says "No
check has started yet" for long, none of them does. A rule needs at least
one required check for a queue, or there would be nothing to wait for.

A fast-forward changes nothing: it lands only if the branch is where the
change starts, so prefer another strategy with a queue. Linked merge
requests can't use a queue yet, and
[pushing to the target](#merging-by-pushing-the-target) still works for
those whom the rule lets push.

In the API, `POST …/merge-requests/{n}/queue` takes the same body as
`…/merge` and adds it, `DELETE` takes it out, and
`GET …/merge-queue?branch=main` lists who waits. Merge requests show
their place as `queue`, with the commit that's tested as `candidate_oid`.
Merging directly answers `409` with the code `merge_queue`.

### Several changes at once

When more changes wait than can be tested at the same time, a queue falls
behind. With **Changes to test together when many wait**, it then tests up to
that many (2 to 20) as one commit, and they land together:

```mermaid
flowchart LR
    accTitle: How the queue finds the cause of a failure
    accDescr: Eight changes are tested as one commit, which fails. The queue tests them again in parts of four, two, one, and one, all at the same time, each part on top of the one before. The first four pass and land. The part of two fails, so its two changes are tested one by one, and the one that fails leaves the queue.
    all["8 changes<br/>fail"] --> p4["4 pass<br/>and land"]
    all --> p2["2 fail"]
    all --> p1["1"]
    all --> p0["1"]
    p2 --> good["1 passes<br/>and lands"]
    p2 --> bad["1 fails<br/>and leaves"]
```

- **Nobody waits for a batch to fill.** While there's room, each change is
  tested on its own. A batch is only as large as it has to be for all who wait.
- **If a batch fails** or has no result in time, its changes stay in the queue,
  which tests smaller parts of it until it has found the change that fails.
  Only that one leaves.
- **A change that conflicts** with one before it isn't part of the batch, and
  neither is a part of a stack.
- The timeline of each change says which others it was tested with, so
  "passed" isn't taken for "passed on its own".

In the API it's `merge_queue_batch` of a branch rule. The `queue` of a merge
request has `batch`, the merge requests that are tested as one commit, and
`split` after one with it has failed.

### Lanes for projects

In a repository with several [projects](projects.md), a change to one of
them has no reason to wait for the tests of another. With **Test changes to
different projects independently**, a change waits only for those ahead of it
that share a project with it, and for the ones that those wait for:

```mermaid
flowchart TB
    accTitle: A merge queue with lanes
    accDescr: Four merge requests wait to land on main. Numbers 12 and 15 change the project web, so 15 is tested on top of 12. Number 9 changes the project api and is tested on main alone. Number 20 changes both projects, so it is tested on top of 15 and 9 together.
    main["main"] --> a["!12 web"]
    a --> b["!15 web"]
    main --> c["!9 api"]
    b --> d["!20 web and api"]
    c --> d
```

- **Projects are seen from the paths** of the change, as in its facts. A
  change to a file outside every project waits for all, and all behind it
  wait for that change. So do changes to the files that define projects.
- **What lands can differ from what was tested, but only elsewhere.** If
  `!9` lands while `!12` is tested, Slath puts `!12` on top of it and
  compares the result with the tested commit. Files may differ only in
  projects that `!12` doesn't touch; otherwise it's tested again. The
  timeline then names the tested commit and what landed in between.
- **A push to the branch** starts all tests again, as in any queue.
- **Up to 20 changes** are tested at the same time
  (`limits.merge_queue_lane_candidates`), of which at most five wait for each
  other. With [batches](#several-changes-at-once), one test can hold several
  changes that wait for each other.

Paths don't show that one project uses another. If your build tool knows,
let it [report the affected targets](#statuses-and-required-checks) with a
check on the head of each merge request, and name that check under **Check
that reports affected targets**. Changes that affect the same target then
wait for each other, too, and one without such a report waits for all. The
reports can only add such ties: two changes to one project always wait for
each other.

In the API these are `merge_queue_lanes` and `merge_queue_targets` of a
branch rule. The `queue` of a merge request has `lanes`, with its projects
and the merge requests that it waits for.

## Updating the branch

When the target has commits the branch doesn't, the merge box offers
**Update branch** to people who can push to the source branch. On a fork
merge request, writers of the target can too while edits by maintainers
are allowed. Choose how:

- **Merge** the target into the branch: adds one merge commit, and
  nothing you pushed changes. Pull before you push again.
- **Rebase** the branch onto the target: replays its commits like a
  rebase merge, keeping authors, messages, and change IDs. jj picks the
  new commits up as the same changes with `jj git fetch`; with Git, reset
  your branch to the new one (`git pull --rebase`) before you push again.

The update becomes a new revision, and the timeline says who updated the
branch and how. The source branch's protection applies as for a push: a
branch that blocks force pushes can only be merged into, not rebased.

The API updates with `POST …/merge-requests/{n}/update-branch` and
`{"method": "merge", "expected_head_oid": "<head you saw>"}`; the
mergeability response says `"up_to_date": false` when there's something
to update.

## Statuses and required checks

CI systems and other tools report the result of a check on a commit with
`POST /api/v1/repos/{namespace}/{repo}/statuses/{commit}` and a token with
the `statuses:write` scope:

```json
{"state": "success", "context": "ci/build", "target_url": "https://ci.example.org/runs/42"}
```

`state` is `pending`, `success`, `failure`, `error`, `skipped` (the check
didn't have to run), or `neutral` (it ran and has no verdict); the latest
status per context counts. Every status shows who reported it: Slath knows the
reporter, not whether the check really ran. The commit page and the
merge request's **Checks** list them, those that were skipped in a line
that opens, and
`GET …/commits/{commit}/statuses` returns them.

When the target's branch protection requires a context, the merge box
shows it, with the reporter and why a status didn't count:

- only statuses on the merge request's head commit count, or in the
  [merge queue](#merge-queue) those on the commit that it tests;
- never the author's own statuses, or those of bots the author owns;
- if the rule lists reporters for the context, only theirs;
- `skipped` only if the rule accepts it for this check, and `neutral`
  never.

### Checks for one part of a repository

In a repository with several projects, a check often covers only one
of them. Branch protection can say so after `when`, in the **Required
status checks** field:

```text
ci/web when web, docs/**
ci/api by ci-bot when api
```

Each word is a [project](projects.md) or a [path class](#path-classes) of
the default branch, or else a glob such as `docs/**`. Saving refuses a
name that's neither; for a directory, write a glob. The check is then
required only when the merge request changes a file there: in its whole
diff, or in one of its changes, so a change that a later one undoes still
counts. Otherwise the merge box says "ci/web: not required, as nothing in
web or docs/** changed.", and a status of that check, even a failing one,
doesn't hold the merge request up. Landing part of a stack asks only what
that part changes.

Projects and classes are read from the default branch, so a merge
request can't move itself out of a check. If the default branch no
longer defines one the rule names, the check is required everywhere,
and the merge box says why. A check that another rule for the branch, a
review tier, or a work order requires without `when` is always
required. The API takes the same as `status_applies_to`, with
`projects`, `classes`, and `paths` per context.

A status can point at code with up to 50 line annotations (findings), for
example a linter's warnings or an evaluator's comments:

```json
{"state": "failure", "context": "lint", "annotations": [
  {"path": "src/lib.rs", "line_start": 12, "line_end": 14, "severity": "warning",
   "category": "maintainability", "message": "This branch is never taken."}
]}
```

- `path` is a file of the commit, and its lines must exist there (at most
  500 per annotation; `line_end` defaults to `line_start`).
- `severity` is `notice`, `warning`, or `failure`.
- `category` is `correctness`, `security`, `tests`, `dependencies`,
  `scope`, `maintainability`, `docs`, or `other` (the default).
- `message` is plain text of up to 4 KiB.

A status with one invalid annotation is rejected as a whole, and the
error names it (`annotations[3].line_start`). Annotations are returned
with their status and sent in the `status` webhook. The limits are
`limits.status_annotations` and `limits.status_annotation_max_bytes`.

A build tool that knows more than paths can say which of its targets the
commit affects, in its own names:

```json
{"state": "success", "context": "build/affected",
 "affected_targets": ["//web:app", "//web:test"]}
```

They stand with the check that reported them: Slath doesn't verify them, and
no rule counts them. An empty list says that nothing is affected. The limit is
`limits.status_targets` (500). Which [projects](projects.md) a change touches,
Slath finds out itself; [workflows](../ci/runs.md#only-what-a-change-touches)
can use that.

### Changes in CI

If a merge request changes the [workflows](../ci/features.md) of Slath's
own CI, its page says what, before anyone reads the files:

- **In words, what matters for trust:** what the jobs' tokens may do, the
  names of the secrets and variables they read, what starts the workflow,
  the labels of the runners, and conditions. The names come from the file;
  nobody learns here whether a secret exists.
- **As a diagram, the jobs of both versions:** new, changed, and removed
  ones are marked, and each box leads to its job in the file.

Slath compares what the files say, whatever event comes. Comments, layout,
and the order of keys don't count, and nothing runs for it. If the new
version has an error, or there's too much to compare (about 1 MiB of
workflows), the page says that instead. Before you push,
[`slath ci plan`](../ci/features.md#seeing-what-would-run) says the same.

### Findings in the review

Every open merge request of the same repository whose revision head is
the annotated commit shows the annotations as **finding threads** on that
revision, written by the reporter (with its Bot badge) and marked with the
status's context and the severity:

- The message shows as plain text: no Markdown, links, mentions, or
  suggestions, since it comes from a tool.
- A later status of the same context on that commit resolves the findings
  it no longer reports ("resolved by" the reporter), and reopens those it
  resolved that way if they come back. A finding a person resolved stays
  resolved.
- Findings stay on their revision. After a new push they show in the
  conversation with their revision, not in the new diff; statuses on the
  new head bring the new revision's findings. A finding left unresolved on
  an earlier revision is marked **Stale**: nothing reopens it, so what
  still applies is what the new revision's statuses report. In the API, a
  finding's `state` is `open`, `resolved`, or `stale`.
- You can reply to and resolve findings like any thread, but they never
  count as a review or approval, send no notifications, and don't count
  for "resolved threads" in branch protection. Whether a check blocks the
  merge depends only on its status.
- Statuses reported in a fork never reach a merge request in the original
  repository: like required checks, findings are read from the target
  repository. The API marks finding threads with `finding` (`context`,
  `severity`, `category`).

## Facts

Facts are what Slath itself sees in a diff, as opposed to what anyone says
about it. Slath computes them from Git for each revision's whole diff and
for each change's own diff, so they're the same whether the changes were
made with Git or jj. Nothing about them is stored: they're worked out
again whenever you look. The **Facts** panel beside the conversation
shows them for what would be merged, and the panel on a change's page
for that change. It starts with the size and lists only the facts that
apply; a long list shows five items and folds the rest.

- **Size:** files changed, lines added and removed.
- **Outside the work order's scope:** for a merge request a bot opened
  under a [work order](work-orders.md) with a path scope, the changed files the
  scope doesn't cover.
- **Agent instructions, used after merge:** changed agent instruction
  files (the path class `instructions`, such as `AGENTS.md` or
  `CLAUDE.md`). Agents get these files as they stand on the target branch
  (see [agents](work-orders.md#instructions-come-from-the-target-branch)), so a
  change to them applies only once it's merged. They're sensitive paths
  too, and listed only here.
- **Agent configuration, can run code when opened:** changed files that can
  make an agent or editor run something as soon as you open the checkout,
  such as `.claude/settings.json`, `.mcp.json`, or `.vscode/tasks.json` (the
  path class `agent-config`). Read them before you check the merge request
  out; the **Check out** menu names them, too.
- **Sensitive paths:** changed files on the repository's
  [sensitive path list](bots.md#sensitive-paths).
- **Path classes:** the [path classes](#path-classes) with changed files,
  each with its one file or how many.
- **Projects:** the [projects](projects.md) with changed files, each with
  how many and a link to its page.
- **Dependencies:** changed manifests and lockfiles. For `Cargo.lock`,
  `poetry.lock`, `uv.lock`, `package-lock.json`, `npm-shrinkwrap.json`,
  `go.mod`, and `requirements*.txt`, also the packages added, removed, and
  updated, compared by name. These are recognized without comparing
  packages: `Cargo.toml`, `package.json`, `yarn.lock`, `pnpm-lock.yaml`,
  `go.sum`, `pyproject.toml`, `Pipfile`, `Pipfile.lock`, `Gemfile`,
  `Gemfile.lock`, `composer.json`, `composer.lock`, `pom.xml`,
  `build.gradle`, `build.gradle.kts`, `gradle.lockfile`, `flake.lock`,
  and Bazel's `MODULE.bazel`, `MODULE.bazel.lock`, `WORKSPACE`,
  `WORKSPACE.bazel`, and `WORKSPACE.bzlmod`.
- **Deleted tests:** deleted files in a directory named `test`, `tests`,
  `__tests__`, `spec`, or `specs`, or named like a test (`*_test.*`,
  `*_tests.*`, `test_*.py`, `*.test.*`, `*.spec.*`, `*Test.java`,
  `*Tests.java`, `*Test.kt`, `*_spec.rb`). A repository
  that defines the path class `tests` decides by it instead.
- **Added binaries:** new files Git treats as binary.
- **Mode changes:** files that became executable or stopped being so, and
  new executables and symbolic links.
- **Hidden characters:** added lines with characters that change how
  text reads without showing: text-direction controls, zero-width
  characters, and tag characters, which can hide instructions from a
  reviewer. Each line names its characters (`U+202E`), and lines in agent
  instruction files come first. Diffs and other text show the characters
  as `[U+202E]`. Joiners inside words of scripts that need them and in
  emoji, and flag emoji, aren't reported.
- **Possible secrets:** what push protection's scanner finds on added
  lines, including warnings that never block a push, without what the
  repository's allowlist allows. Only the place and the rule are shown,
  never the text.
- **Signed off by a bot:** commits whose message ends with a
  `Signed-off-by:` naming a bot, by an address the bot confirmed or its
  no-reply address. A sign-off certifies the Developer Certificate of
  Origin, which a bot or agent can't do, so a person should sign off
  instead.

When something can't be worked out exactly, for example a lockfile larger
than the site's limit (`[limits] facts_file_max_bytes`, 8 MiB by default)
or one that doesn't parse, the facts say so instead of guessing.

`GET /api/v1/repos/{ns}/{repo}/merge-requests/{n}/facts` returns them for
the current revision (`revision` for another one, `commit` for one
change's own diff), and the mergeability API includes them as `facts`.
MCP clients read them with `get_merge_request_facts`.

A branch protection rule can make some facts need a person's review. Open
**Stricter review for some changes** in the rule's form and, under
**Needs an approval by a person when it**, tick what should: changes files
outside its work order's scope, changes dependencies, deletes tests, adds
binaries, changes file modes, adds hidden characters, adds possible
secrets, or is signed off by a bot. A merge request
into a protected branch with one of those facts then needs an approval
that counts, by a person other than its author, for every change being
merged. Bots' approvals never count for this, even where they count
otherwise; the readiness card says "Approval by a person required" and
names the facts. Under the one-maintainer policy, the maintainer's own
review counts once they've viewed every file.

A fact that a limit kept Slath from checking counts as found: a diff
over 64 MiB is checked only for its paths, push protection's scan stops
at `[limits] secret_scan_push_max_bytes`, and only the newest
`[limits] review_max_commits` commits are checked for sign-offs. The
reason then says so, such as "Too large to check for secrets", so a
large change can't get past a rule unseen.

**Every changed file viewed by an approver**, in the same place, goes further:
each file of the merge request's diff must be among the files a counting
approver had viewed when they approved. An approver who views more files later
approves again, since an approval records what was viewed at that moment. In
the API, a rule's `fact_rules` lists the facts (`outside_scope`,
`dependencies`, `deleted_tests`, `added_binaries`, `mode_changes`,
`hidden_characters`, `secrets`) and `require_viewed_files` the other setting.

### Path classes

A path class names a group of files, such as the database migrations or
the CI workflows, so that facts and branch protection can talk about them.
Six classes are built in and apply everywhere:

- `agent-config`: files that can make an agent or editor run something, the
  same as on the [sensitive path list](bots.md#sensitive-paths);
- `ci`: CI workflows (`.slath/workflows/**`, `.github/workflows/**`,
  `.gitea/workflows/**`, `.forgejo/workflows/**`);
- `containers`: `Dockerfile`, `Containerfile`, `*.Dockerfile`,
  `Dockerfile.*`, `Containerfile.*`, compose files, and `.dockerignore`,
  in any folder;
- `dependencies`: the manifests and lockfiles of the Dependencies fact;
- `instructions`: agent instruction files such as `AGENTS.md` and `CLAUDE.md`,
  the same as on the [sensitive path list](bots.md#sensitive-paths);
- `owners`: `OWNERS.toml` in any folder and `CODEOWNERS` files.

A repository adds its own classes, and paths to the built-in ones, in
`.slath/paths.toml`. Each table is a class:

```toml
[migration]
paths = ["db/migrations/**", "db/schema.sql"]
description = "Must work with the previous release's code: drop columns in two releases."

[ci]
paths = ["build/pipeline.yml"]   # adds to the built-in class

[api-docs]
paths = ["docs/api/*.json"]
fold = true                      # fold these files in review
```

With `fold = true`, a merge request's diffs fold the class's files
("Folded: in path class api-docs.") like generated files; **Load diff**
still shows them. They're left out of review on purpose: approval
coverage lists them as excluded by rule instead of viewed or not viewed,
and **Every changed file viewed by an approver** doesn't ask for them. A
sensitive path is never folded.

A `description` (plain text, at most 1 KiB) says what to check in the class's
files. Reviewers see it with the class in the merge request's Facts panel
("From .slath/paths.toml: …") and on the Path classes page, and agents get it
with their
[instructions](work-orders.md#instructions-come-from-the-target-branch) when
their work touches the class. It's advice: it changes no requirement. Checks,
path class rules, and owners enforce. A longer one is reported as an error, and
the class applies without it.

Bazel's build files aren't dependency manifests, so they're in no
built-in class. A repository built with Bazel can name them in a class
of its own, for example to fold them or to have its build owners
approve changes to them:

```toml
[bazel-build]
paths = ["**/BUILD", "**/BUILD.bazel", "**/*.bzl", "**/.bazelrc"]
description = "Keep visibility as narrow as the targets allow; new external dependencies go in MODULE.bazel."
```

Class names use lowercase letters, digits, and `-`, and start with a
letter. Paths are globs from the repository root: `**` matches any path,
`*` anything within a folder name, `?` one character; letter case doesn't
matter. A file can define at most 50 classes of 100 paths each, in at most
64 KiB. Paths can be added to a built-in class, never taken away.

Only the file on the default branch counts. A merge request that changes it is
still checked against the classes the default branch has, so a change can't
reclassify itself; the file is under `.slath/`, so changing it needs a
maintainer's approval like any [sensitive path](bots.md#sensitive-paths).

Mistakes in the file are reported, not ignored. The repository's **Settings →
Path classes** page (and, for anyone who can read the repository,
`GET /api/v1/repos/{ns}/{repo}/path-classes`) lists the classes in effect, how
many files of the default branch each one has, and each error with its class. A
class with an error doesn't apply; the others still do, and a file that isn't
valid TOML leaves only the built-in classes. The same answer proposes classes
that names in the tree only suggest, `migration` (folders named `migrations`,
`migrate`, or `alembic`) and `auth` (names with `auth`, `login`, `oauth`,
`oidc`, `session`, or `password`), with the lines to paste into the file. Slath
never applies a proposal by itself: it takes a merge request that adds it to
`.slath/paths.toml`.

A branch protection rule can make changes to a class need particular
approvers. Open **Stricter review for some changes** in the rule's form
and, under **Path classes that need certain approvers**, write one class
per line with the people or teams (`org/team`) one of whom must approve:
`migration by alice, acme/ops`. A merge request into a protected branch
that changes a file of the class then needs an approval that counts, for
every change being merged, from one of them, a person other than the
author. Bots can't be named and their approvals never count. Under the
one-maintainer policy, the maintainer's own review counts when they're
one of the approvers and have viewed every file.

A rule for a class the default branch doesn't define, or defines with an
error, blocks every merge request into the branch until the class is
fixed or the rule removed: Slath doesn't guess which files were meant.
In the API, a rule's `class_rules` lists `{class, approvers}`.

### Owners

In a repository many people share, `OWNERS.toml` files say who owns which
part. A file covers its folder and everything below it:

```toml
owners = ["alice", "acme/web"]   # people and teams (org/team)
approvals = 1                    # approvals each area needs (default 1)
inherit = true                   # false: owners of parent folders don't own this one

[[files]]                        # some files get owners of their own
paths = ["**/*.sql"]             # globs from this folder; or classes = ["migration"]
owners = ["acme/dba"]
approvals = 2
inherit = false                  # only these owners (default: also the folder's)

[[files]]
paths = ["gen/**"]
exclude = true                   # these files need no owner
```

A changed file's **area** is the first `[[files]]` table that matches it
in the nearest owner file that has one, else its nearest owner file. Its
owners are the table's, plus, unless the table says `inherit = false`, the
owners of the nearest owner file and of the owner files above it, up to
the first one with `inherit = false`. Files that no owner file covers are
owned by the repository's maintainers, so give the root an `OWNERS.toml`
to name who owns the rest. Files of a [path class](#path-classes) with
`fold = true` need no owner, like excluded files.

Only the owner files on the default branch count, so a merge request
can't change who must approve it. They're sensitive paths: bots can't
change them, and a change to them needs a maintainer's approval.

When branch protection asks that **Owners of every touched area approve**, or a
[review tier](#review-tiers) says `needs owners`, each change being merged
needs, for every area it touches, the area's number of approvals from its
owners. A renamed file counts for its old and its new area. An approval counts
for every area its approver owns, but only while the change's patch is the one
approved, even where other approvals carry over. Approvals by the author, by
the person accountable for the merge request, and by bots never count. A team
named in protection as **Team that may approve for any owner** can meet any
area; the merge box shows it as an override, and the merge's ledger entry and
the audit log record it. Under the one-maintainer policy, the maintainer's
review with every file viewed meets every area.

Owner files also route reviews, whether or not protection requires
owners: opening a merge request, and each new revision that touches an
area no earlier revision touched, asks that area's owners to review, in
the author's name. The author, the accountable person, bots, and people
who can't read the repository aren't asked; teams are asked as teams; at
most 20 are asked per revision, and nobody twice. The timeline says
"requested a review from carol as an owner".

**Settings → Owners** shows the owner files of the default branch with
their problems: errors (a file that doesn't parse, a name that is no user
or team of the organization, a bot named as an owner) and warnings (an
owner without write access, an empty team, a `[[files]]` table that
matches no file). It lists the folders whose files have no owner, owners
who can't approve anymore, and, from review history, who approved changes
in folders without an owner file during the last 90 days; that list is a
hint, never a rule. The API has the same as `GET …/owners`.

A merge request that changes owner files shows their problems in its
Facts panel. Where branch protection requires owners, errors block the
merge, since the files would leave the owners requirement unable to tell
who must approve; warnings never block.

#### Moving from GitHub

Slath doesn't read `CODEOWNERS`. On **Settings → Owners**, **Propose
owner files from CODEOWNERS** converts `.github/CODEOWNERS`, `CODEOWNERS`,
or `docs/CODEOWNERS` from the default branch into a root `OWNERS.toml` and
opens a merge request with it (the API: `POST …/owners/from-codeowners`).
Each line becomes a `[[files]]` table, in reverse order, since the last
matching line wins there and the first matching table wins here. The
merge request's description lists what doesn't convert exactly: email
owners, names that aren't users or teams of the organization, patterns
with character ranges, and lines left without owners. Matching ignores
letter case, and each touched area needs its own approval where GitHub
asked one code owner per file. Review the result like any change to
owner files; the `CODEOWNERS` file stays as it is.

The merge box lists each area as done, waiting, or blocking, with its
owners and files: "1 of 2 touched areas needs its owners: db/ **/*.sql
needs 2 approvals by acme/dba (1 so far)." An owner file with errors
blocks the areas it covers until it's fixed on the default branch: Slath
doesn't guess who was meant. In the API, the mergeability answer's
`owners` lists the areas.

### Review tiers

Review tiers scale review to what a change does, not to who wrote it. A
branch protection rule lists them under **Review tiers**, one per line,
the most demanding first. `standard` stands for the rule's own settings:

```
high: changes dependencies, migration; needs 2 approvals; every file viewed
standard
docs: only docs; at most 200 lines; needs 0 approvals
```

Each change of a merge request gets the first tier whose conditions hold
for its own diff; a revision reviewed as a whole is one unit. The merge
request's tier is the most demanding of its changes'. Each change needs
its own tier's approvals, so in a stack of a docs change and a migration,
the docs change needs nobody and the migration two people. The readiness
card says which tier applies and why, in a row of its own: "Review tier:
high, as lmnopqrs changes migration; the other changes: docs.", with the
tiers below it from the most demanding, the applied one filled.

Conditions:

- `changes`: facts (`sensitive_paths`, `outside_scope`, `dependencies`,
  `deleted_tests`, `added_binaries`, `mode_changes`, `hidden_characters`,
  `secrets`, `bot_sign_offs`) or [path classes](#path-classes); any of them.
- `only`: path classes every changed file is in.
- `by`: `person`, `bot`, `work_order`, `outside_contributor`, or
  `first_time_contributor` (no merged merge request in the repository yet).
- `reported`: status contexts whose latest status on the change's commit,
  from a reporter whose statuses count, is a failure or an error. Use it for
  an evaluator that rates risk: a failing `risk` status raises the tier.
- `over N lines`, `at most N lines`: added plus deleted lines.

Requirements: `needs N approvals` (on every line but `standard`),
`checks` with status contexts (`checks security by sec-bot`) required on
the commit that lands, `every file viewed`, and `needs owners` (the
[owners](#owners) of every touched area approve; tiers above `standard`
keep it when protection asks for owners, tiers below need it only when
they say so), and `needs accountable review` (the person accountable for
a bot's merge request [reviews the bot's work](#reviewing-a-bots-work);
a person's change in it needs an approval instead).

A tier above `standard` applies when **any** of its conditions holds, a
tier below it only when **all** of them do, so tiers that ask for more catch
more and tiers that ask for less catch less. Leave `standard` out and it
goes where its number of approvals fits. Each tier needs at least as many
approvals as those below it, and only tiers above `standard` can use
`reported`: a status someone reports can raise a tier, never lower it.

A tier with `needs 0 approvals` lets changes merge without anyone's
review: writing it is the decision, and the rules table marks it ("docs
(merges without human review)"). Only people can save such a tier, and
it never applies to a change of a sensitive path, of files outside its
work order's scope, or with hidden characters; such a change gets the
next tier down. Everything else the rule asks for, such as approvals for
sensitive paths, facts, and path classes, applies under every tier.

Slath fails closed: a tier naming a path class the default branch doesn't
define blocks merging into the branch, and so do tiers in two rules that
match the same branch, since Slath doesn't combine them. In the API, a
rule's `tiers` lists the tiers. The mergeability answer's `tier` says
which applies to each change and why, and its `review` what review the
merge request would land with: `independent` (every change approved by
someone other than its author and the accountable person), `accountable`
(the maintainer's own review under the one-maintainer policy), or `none`.
Every merge records both in the merge request's ledger.

### Review after landing

A tier that asks for fewer approvals, or the
[one-maintainer policy](#working-alone), lets a change land that no
second person has read. Slath keeps it on a list until somebody has. It
never holds anything up.

- **What's on it:** what landed with fewer approvals than the branch asks
  for without its tiers, after a review only by the
  [accountable person](#who-answers-for-a-merge-request), or under the
  one-maintainer policy. Where the branch asks for no approval, nothing is.
- **Where:** the view **Review after landing** in the list of merge
  requests. The merge request says at its top how it landed.
- **Mark as reviewed** is for people who can approve merge requests, but not
  for the author or whoever was accountable. The timeline keeps who it was,
  and how many of the files they had marked as viewed. It's no approval, and
  bots can't do it.
- **Open an issue** starts one about the merge request.
- **Revert** opens a merge request that undoes what landed. It needs the
  same reviews and checks as any other. If later changes touch the same
  lines, Slath names the files, and you undo it in a clone.
- **A reminder** goes to whoever was asked for a review and to the
  accountable person, once, when it's as old as the last of the
  [reminder ages](#reviews).

What was reverted leaves the list by itself.

In the API: `GET …/landings?reviewed=false`, and
`POST …/merge-requests/{n}/landings/{landing}/review` and `/revert`.

### Whether the tiers ask for enough

Slath looks in Git at what becomes of each change that lands on a branch
with review tiers, whatever review it had:

- **Reverted:** a later change undoes it exactly, by a merge request or a
  push, at any time. The timeline says so. A message such as "This reverts
  commit …" isn't enough, and a change that undoes only a part isn't a
  revert.
- **Changed again:** a later change removes or replaces a line that it
  brought, within 14 days unless your server is set up otherwise.
- **Held:** neither.

**Settings → Branch protection** shows how the changes of the last 90 days
turned out, a bar for each tier. If much of what lands under a tier is
reverted or changed again, it may need more review; if everything holds,
maybe less. There are no numbers about people, and none of this changes
what a merge request needs.

**Trying out a check that rates changes.** An agent or script that judges
how risky a change is can propose a tier: it reports a status on the head
of the merge request with `state` `success` and the tier's name as its
`description`. Name its status in the rule's **Check that proposes a tier**,
best with who may report it, such as `risk by eval-bot`. When the merge
request lands, Slath records the proposal, and the page shows how those
changes turned out. The proposal is never applied: the merge request needs
what its own tier says. So you see on real changes how well the check
judges, before anything depends on it.

In the API: `outcome` in `GET …/landings`, and
`GET …/landings/outcomes?branch=main&days=30` for the numbers.

## AI involvement

Whether AI helped with a merge request is recorded as data, in two kinds
that are never mixed: what Slath saw itself, and what someone says. You
don't need to write special trailers or set anything up for the first
kind, and it's the same whether the changes were made with Git or jj.

**Observed** (what Slath saw):

- **Pushed by a bot:** commits that first came in with a bot's push, and
  the [work order](work-orders.md) when the bot pushed with the order's task
  token.
- **Written by Slath for a bot:** commits Slath wrote when a bot asked it
  to, for example to apply suggestions or update the branch.
- **Context records:** how many [context
  records](agents.md#context-records-how-a-change-was-made) bound to the merge
  request you can see.

Commits that came in before Slath 0.4.0 show their bot, but not the work
order or whether Slath wrote them.

**Claimed** (what someone says): trailers in the last paragraph of a
commit message that say an agent took part: `Assisted-by`,
`Generated-by`, `AI-used-for`, `Agent-Logs-Url`, `Entire-Checkpoint`,
`Agent-Session`, `Made-with`, and `Co-authored-by` when its address
belongs to a known agent: `noreply@anthropic.com` (Claude),
`cursoragent@cursor.com` (Cursor Agent), any address at `aider.chat`
(aider), and the GitHub no-reply addresses of `Copilot`,
`devin-ai-integration[bot]`, and `google-labs-jules[bot]`. Names don't
count, only addresses. Anyone can write or leave out a trailer, so it's
never taken as evidence. A trailer whose value is a web address is shown
as a link to another site; Slath never opens it.

**Disclosure** (what the author says): how much AI did for the code, the
tests, the docs, and the review, each none, assisted, or generated, and
which tools, in your own words. Whoever may edit the merge request's
description can give it, a bot with its work order's task token too.
Giving it again replaces it. "None" everywhere is a disclosure as well:
it says no AI was used.

To give it, choose **Disclose AI involvement** in the **AI involvement**
section beside the conversation (**Change the disclosure** once given),
answer None, Assisted, or Generated for each area, and name the tools if
you like.

The **AI involvement** section shows what applies, each part with its
evidence: **Seen by Slath** (Observed), **Disclosed** (Author's claim),
and **Commit trailers** (Claimed). A change's page shows what Slath saw
and the trailers for that change's commit.

A repository can require the disclosure before merging, from outside
contributors or from everyone: administrators choose under **Settings →
General → Merge requests → Disclosure of AI involvement**, or by API
(`PATCH /api/v1/repos/{ns}/{repo}` with `ai_disclosure` set to
`optional`, `outside`, or `everyone`). Until it's given, the merge box
says "AI involvement isn't disclosed; this repository asks for it." Any
disclosure meets it, "None" included. Like every claim, a disclosure
counts for nothing else: it never replaces an approval or a check.

`GET /api/v1/repos/{ns}/{repo}/merge-requests/{n}/involvement` returns
all of it for the current revision, or for one change with `commit`
(`disclosure_required` says whether the repository asks for the
disclosure); MCP clients read it with `get_merge_request_involvement`.
`POST …/merge-requests/{n}/disclosure` gives the disclosure, as does the
MCP tool `disclose_ai_involvement`.

The merge request list API filters by both, apart: `observed=yes` or
`no` (a bot's commits in the current revision, or context records bound
to it, counted only if you can see all of the repository's records), and
`claimed=yes` or `no` (a disclosure other than "None" everywhere, or a
trailer in the current revision). A merge request whose current revision
was pushed before Slath 0.4.0 matches neither until its next push.

## Reading diffs

Diffs look the same on commits, the compare page, and merge requests:

- Code is syntax-highlighted as in the file view, in both themes and
  both views. Each side is highlighted as a whole file, so a line inside
  a comment or string that starts above the hunk reads correctly. Files
  larger than `[limits] diff_highlight_max_file_bytes` (512 KiB), and
  files past `diff_highlight_max_bytes` (4 MiB) on one page, are shown
  plain with a note saying so.
- In a changed line, the characters that changed are marked with a
  background and an underline, on top of the syntax colors. Lines are
  paired with the most similar line of the hunk; lines that changed
  almost entirely, and very long lines, get no marks.
- A file tree above the files links to each of them. It lists the files
  with changed content; **All files** adds the folded ones (see below),
  each with the reason it's folded.
- **Split** shows old and new side by side; it's offered on screens at
  least 1024 pixels wide. **Ignore whitespace** hides changes that only
  touch spaces and indentation. Once you're signed in, both choices are
  remembered.
- Only files with changed content are shown right away. Everything else
  is folded with its reason, and **Load diff** shows it where there are
  lines to show: renamed or copied files without changes, files whose
  mode is the only change, files where only whitespace changed, files
  marked as generated in the repository's `.gitattributes`
  (`linguist-generated` or `slath-generated`), binary files, symbolic
  links, submodules, and files cut at the line limit. Above the diff,
  Slath says how many files are folded and how many are past the file
  limit, so nothing is left out without saying so.
- Large diffs load as you scroll, and very large files on request.
- Each change starts with where it is: its first line, and the function
  it's in, such as **Line 42 in `fn parse_args(&self) {`**. Git's own
  language rules find the function for Rust, Python (methods too), Go,
  Java, Kotlin, C and C++, C#, Ruby, PHP, Perl, Elixir, shell scripts,
  and more; other files get the nearest line that starts at the left
  margin. A repository can choose the rules for its files in the
  `.gitattributes` of its default branch (`*.inc diff=php`); changes to
  that file in a merge request count once they're merged. The plain-text
  diffs below carry the same function in their `@@` lines.
- Above, between, and below a file's changes, **12 unchanged lines** (with the
  expand icon) shows the lines the diff leaves out (for longer stretches, **20
  more lines**, from either end). The lines appear in place; without
  JavaScript, the link opens the file alone with them. They're there to read
  and can't be commented on. Files too large to highlight, and binary files,
  don't have these links.

### As plain text

For tools, scripts, and agents, diffs also come as plain text:

| What | In the browser | Through the API |
| --- | --- | --- |
| A commit's diff (against its first parent) | `/<ns>/<repo>/commit/<oid>.diff` | `GET /api/v1/repos/<ns>/<repo>/commits/<oid>/diff` |
| A commit as a patch mail | `/<ns>/<repo>/commit/<oid>.patch` | `GET /api/v1/repos/<ns>/<repo>/commits/<oid>/patch` |
| A merge request's diff (current revision, from its merge base) | `/<ns>/<repo>/merge-requests/<n>.diff` | `GET /api/v1/repos/<ns>/<repo>/merge-requests/<n>/diff` |
| A merge request's commits as patch mails | `/<ns>/<repo>/merge-requests/<n>.patch` | `GET /api/v1/repos/<ns>/<repo>/merge-requests/<n>/patch` |

Diffs are what `git diff` prints and patches what `git format-patch`
prints, so `git apply` and `git am` take them. They're never folded or
cut, up to 64 MiB. Who can read the repository can read them; the API
needs a token with `repo:read` for private repositories.

## Checking out a merge request

**Check out** next to the merge request's title shows commands to copy, each
with a copy button, for Git or for jj. Slath shows your tool's: the one you
chose under **Settings → Appearance → Commands for**, or, set to automatic, the
one your recent pushes came from (jj writes a change ID into every commit, Git
doesn't). Only commits a push brings count, not ones a branch or tag already
had: landing a merge request that Slath rebased (which gives each commit a
change ID) doesn't make you a jj user. Until it knows, it shows Git; switching
to jj on the page works at any time, and your browser remembers it. Only
commands differ; every page looks the same whichever tool made the commits.
With Git, the current revision is always at `refs/merge-requests/<n>/head`
(here merge request 12):

```sh git checkout
git fetch origin refs/merge-requests/12/head && git switch --detach FETCH_HEAD
```

A normal clone or fetch doesn't download these refs. With jj, which
fetches branches, fetch the source branch:

```sh jj checkout
jj git fetch --remote origin --branch my-topic && jj new my-topic@origin
```

A merge request from a fork is the branch `mr/<n>` in the original for
those who check it out, so neither tool needs the fork as a remote; see
[The branch mr/\<n\> in the original](forks.md#the-branch-mrn-in-the-original).

## Attachments

Attach a file to a description or comment with the editor's attach
button, by pasting, or by dropping it on the editor. PNG, JPEG, GIF, and
WebP images show in the text; other files, animated images, and SVG are
links to download.

Images are stored without their metadata, such as EXIF and GPS data or
comments. Slath checks that metadata for secrets before removing it: if
it finds a token or key, the upload is refused, so you can clean the
image and try again. Slath can't check what an image shows, so look at a
screenshot before you attach it.

If an image shows something it shouldn't, choose **Remove image** under
it (you see it for images you attached, and for all images in
repositories you administer). The image is deleted for everyone at once,
and its place says who removed it. Backups the administrators took
before still have it.

## References

Issues and merge requests share numbers, so `#N` (or `owner/repo#N` for
another repository) in a description or comment links to whichever it
is, showing its title and state on hover. The issue or merge request you
mention shows "mentioned this in" with a link back, once for each place
that mentions it. You see that line only if you can read where the
mention was written, and mentions of something you can't read stay plain
text.

## Closing issues

A closing keyword right before an issue reference closes the issue once
the work lands on the default branch:

```text
Fixes #12
closes: owner/other-repo#3
```

The keywords are `close`, `closes`, `closed`, `fix`, `fixes`, `fixed`,
`resolve`, `resolves`, and `resolved`, in any case, optionally followed
by a colon. Put one before each issue: in `Fixes #1, fixes #2` both
close, in `Fixes #1 and #2` only `#1` does. They count in:

- commit messages pushed to the default branch, by Git, jj, or a merge
  in Slath (up to `[limits] review_max_commits` commits per push);
- the description of a merge request when it's merged into the default
  branch.

The issue closes as completed, and its timeline links the commit or
merge request for everyone who can read it. A keyword acts only if
whoever pushed or merged may close that issue: keywords naming an issue
you can't close, or a repository you can't read, do nothing.

## Closing and reopening

The author and people who can triage close a merge request with **Close
merge request**, or **Comment and close**. Deleting the source branch
closes it too. **Restore branch and reopen** recreates the branch at its
last revision; it needs write access to the repository.

## Merge requests from outside

Anybody who can read a repository can fork it and open a merge request.
That's welcome in most projects, and too much in some. Under **Settings →
General → Merge requests → Merge requests from outside**, administrators
choose what happens with those of people who have no role in the repository
or its organization:

| Choice | API | What happens |
|---|---|---|
| Take them like any other | `open` | Nothing special. That's the default. |
| A member looks at them first | `triage` | They wait in triage until a member accepts them. |
| Take none | `members` | Only members and trusted contributors can open one. |

**Most open ones per person from outside** limits how many of them one
person, with their bots, can have open at once, whatever the choice.

### Triage

While a merge request is in triage, it asks nobody for attention: its
reviewers aren't asked, watchers and people it mentions don't hear of it, CI
doesn't start, and lists leave it out. Its author sees it as always, and
reads that a member looks at it first.

Members with write access see a button **Triage** with the number waiting at
the list of merge requests. Each row says how many earlier merge requests of
its author landed here, and whether the description or a required
[disclosure](#ai-involvement) is missing. On the page of a merge request:

- **Accept** makes it like any other: its reviewers are asked, watchers hear
  of it, and CI starts. It doesn't let CI run a stranger's code; that needs
  its own approval as before ([Security of CI](../ci/security.md)).
- **Other choices** accepts the author's next ones, too, or closes this one
  with a reason: it doesn't follow the contribution rules, isn't planned, is
  a duplicate, or is spam. Its author reads the reason, and only a member can
  reopen it.

If its author closes one and reopens it, it waits in triage like a new one,
unless a member has accepted it before.

### Trusted contributors

The merge requests of a trusted contributor don't wait in triage and don't
count toward the limit. It's no role: they can't push, and CI treats their
code as before. The list is linked from the setting; everybody with write
access can change it. Owners of an organization can trust somebody in all of
its repositories.

### For programs

- `PATCH /api/v1/repos/{ns}/{repo}` sets `outside_merge_requests` and
  `outside_open_max` (`null` for no limit).
- `GET …/merge-requests?attention=triage` lists what waits, for members.
- `POST …/merge-requests/{n}/accept` accepts it, with `{"trust": true}` the
  author's next ones, too. Only people can do that.
- `PATCH …/merge-requests/{n}` with `{"state": "closed", "close_reason":
  "spam"}` closes it with a reason: `policy`, `not_planned`, `duplicate`, or
  `spam`. A bot with write access can do that, so an agent can sort.
- `…/trusted-contributors` lists, adds (`PUT …/{name}`), and removes
  (`DELETE …/{name}`) trusted contributors, also below `/api/v1/orgs/{org}`.

The webhook event `merge_request` is sent for merge requests in triage, too,
with `"attention": "triage"`. A CI system of your own should wait for the
action `accepted`.

## Notifications

Your notifications list merge requests next to issues, marked `!N`. You
hear about a merge request when:

- it has waited for your review, or on you, past a reminder age
  (**Waiting for review**; see [Reviews](#reviews));
- you're asked to review it (**Review requested**). A draft asks no one
  yet: its requested reviewers hear about it once it's marked ready
  (**Ready for your review**). So does a bot's merge request while it's
  [iterating](bots.md#iterating-merge-requests);
- you opened it (**You opened it**), or took part: commented, reviewed,
  wrote in a review thread, are assigned, or are a requested reviewer
  (**You took part**);
- someone mentions you, or a team you're in (**You were mentioned**);
- you watch the merge request or the repository (**You're watching**).

**Watch** and **Unwatch** in a merge request's page head, as on an
issue's, start or stop notifications about it, also when you took part.

Taking part notifies you of new comments, submitted reviews, new
revisions, readiness, merging, closing, and reopening. Comments of a
review that isn't submitted yet stay quiet until it is. You never hear
about what you did yourself, and someone who can no longer read the
repository hears nothing more. Every email has an unsubscribe link for
that merge request; ignoring a repository still lets review requests and
mentions through.
