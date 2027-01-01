<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Merging

When a merge request has everything that it needs, it can land. You can merge
it on its page, let Slath do it as soon as the last check has passed, or just
push. If many changes land on your branch, a [merge queue](#merge-queue) makes
sure that they also work together.

## Is it ready?

At the top of each merge request, a card tells you how far it is. It has a
headline, such as “Ready to merge” or “Approval required”, and a button for
what you can do next. The bar below it has a part for each requirement of the
target branch: green if it’s met, and red if something has to change. Under it,
you find what’s still missing. Open a line to see why, and what helps.

![The readiness card says Ready to merge: every requirement is met. Below it, the merge form with the strategy Rebase and the option to delete the branch cart-count after merging.](images/merge-box-light.webp "A merge request that is ready to merge")

The list of merge requests uses the same headlines as groups. What you can
merge now is at the top, then comes what somebody has to do something about,
and then what’s waiting. In the API, `GET …/merge-requests/{n}/mergeability`
returns the requirements.

What a merge request needs depends on the [rules for the
branch](branch-rules.md). Without a rule, it only has to be ready, which means
that it isn’t a draft, it has to be free of conflicts, and nobody with write
access may have requested changes.

## Merging on the page

If you have write access, choose **Merge** on the card. You then choose how, if
the repository allows more than one way:

| Strategy | What it does |
|---|---|
| Fast-forward | The target moves to your last commit. This only works if nothing else has landed since you started |
| Rebase | Puts your commits on top of the target. Their authors and messages stay, but they get new commit IDs, so signatures are lost. jj still recognizes the changes. This is the default |
| Merge commit | Adds a commit that joins both branches |
| Squash | Makes a single commit from all of yours, with the title and the description as its message |

With **Delete the branch after merging**, Slath also tidies up the branch.

Slath merges exactly the version that you’ve looked at. If somebody pushes in
the meantime, it stops and shows you what’s new. If the branch conflicts with
the target, the page lists the files and the commands that you need to solve
this with Git or jj. If you write a message for the commit, it’s checked for
secrets as if you had pushed it.

In the API, send
`{"strategy": "rebase", "expected_head_oid": "<the commit you've reviewed>"}`
to `POST …/merge-requests/{n}/merge`. In the answer, `merged_oid` is the commit
that the target branch is at after the merge.

## Updating the branch

If the target has moved on, you can choose **Update branch**, and Slath brings
the new commits into your branch. You need the right to push to it, or the
author allows [edits by maintainers](forks.md#edits-by-maintainers).

- **Merge** adds a merge commit. Your commits stay as they are.
- **Rebase** puts your commits on top of the target. This doesn’t work if a
  rule protects the branch from force pushes.

This makes a new revision, so get it before you go on working: with Git,
`git pull --rebase`, and with jj, `jj git fetch`. In the API, it’s
`POST …/merge-requests/{n}/update-branch` with
`{"method": "merge", "expected_head_oid": "<the commit you've seen>"}`.

## Landing part of a stack

If a merge request consists of several changes, and the first ones are ready,
you don’t have to wait for the others. Open the page of the last change that
should land and choose **Land up to here**. For this, only these changes need
approvals, and only the checks of the last one of them count. If the branch
requires that all threads are resolved, those on the pages of later changes
don’t matter yet.

The merge request stays open with the rest. If you land with a rebase or a
squash, Slath also rebases the rest, so you need the right to push to the
branch. Fetch the new version before you go on
([Stacks](stacks.md#landing-the-bottom-of-a-stack) has the commands). If
somebody pushes at this very moment, their push wins. The branch then still
contains the old commits, and **Update branch** with a rebase removes them.

In the API, add `"upto_change": "kxyzabcd"` to the request for merging, with
the first eight characters of the change’s ID.
`GET …/mergeability?upto_change=kxyzabcd` says what’s missing for that.

## Merging by pushing the target

You don’t need the page at all. Merge on your computer and push, as you would
without a merge request:

```text
git switch main && git merge topic && git push origin main
jj bookmark set main -r topic && jj git push --bookmark main
```

Slath notices that the target now contains the work, and marks the merge
request as merged by you. You can delete the branch with the same push.

This also works if you’ve rebased or cherry-picked the commits, so that they
have other IDs now. Slath compares what they change, and ticks off each change
that has landed. When the last one has, the merge request is merged. The
content has to be exactly the same, though. If you’ve altered a commit along
the way, the merge request only notes that the change has possibly landed, and
stays open.

## Merge when ready

If only a check or an approval is missing, you don’t have to come back later.
Under **Merge when ready**, choose **Turn on**, and Slath merges in your name
as soon as everything is there:

```mermaid
stateDiagram-v2
    accTitle: Merge when ready, from setting it to its end
    accDescr: Merge when ready waits while a requirement is missing, and Slath checks again whenever something might meet one. Once every requirement is met, it merges once, as the person who set it. If that merge fails, for example on a conflict, it ends. It’s cancelled when someone else pushes a new revision, when the merge request is closed, with Cancel merge when ready, or when the person who set it can no longer merge.
    state "Waiting" as Waiting
    [*] --> Waiting: Merge when ready
    Waiting --> Waiting: checked again, still missing
    Waiting --> Merged: every requirement met
    Waiting --> Failed: the merge fails
    Waiting --> Cancelled: someone else pushes,<br/>closed, cancelled by hand,<br/>or the setter can’t merge
```

This is only for the version that you’ve seen. If somebody else pushes, Slath
cancels it and tells you, so nothing lands that you haven’t looked at. Your own
pushes don’t cancel it. You, the author, and everybody who can merge can also
cancel it by hand. You get a notification when it’s merged, has failed, or was
cancelled.

In the API, it’s `PUT …/merge-requests/{n}/auto-merge` with the same body as
for merging, and `DELETE` cancels it.

## Merge requests that belong together

Sometimes a change needs two repositories, for example a library and the
application that uses it. Under **Linked merge requests**, choose **Link a
merge request** and enter the other one, such as `acme/app!7`, or its address.
You can do this if you may edit both. With **Move up** and **Move down**, you
decide which one lands first.

From then on, they only land together. When all of them are ready, the button
under **Merge the group** merges one after the other. Nobody can change several
repositories at exactly the same time, so something can still go wrong in
between, for example if somebody pushes to one of the targets. Slath then
stops, and the page shows what has landed and what hasn’t. When you’ve solved
the problem, merge the group again, and it goes on with the rest.

A group can have up to 10 merge requests. If you don’t want them to wait for
each other anymore, choose **Unlink this one**. Everybody only sees those that
they can read.

In the API, `PUT …/merge-requests/{n}/group` with
`{"members": ["acme/lib!4", "acme/app!7"]}` sets the group and its order.
`POST …/merge-requests/{n}/group/merge` merges it. This request names each
member with the commit that you’ve looked at:
`{"members": [{"merge_request": "acme/lib!4", "expected_head_oid": "…"}, …]}`.
If one of them isn’t ready, nothing is merged, and the answer says why.

## Merge queue

Two changes can both pass their tests and still break the branch together, for
example if one renames a function that the other one uses. To rule this out,
everybody would have to update their branch and wait for the tests each time
something else has landed. A merge queue does this for you. It lines up the
changes and tests each together with those in front of it. What lands is
exactly what was tested.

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

To turn it on, choose **Land changes one after the other through a merge
queue** in the [rule for the branch](branch-rules.md). The rule needs at least
one required check, because otherwise the queue would have nothing to wait for.
In place of **Merge**, you then see **Add to queue**. **Merge when ready** also
uses the queue.

**The checks have to run for the queue, too.** In Slath’s CI, add the event
[`merge_group`](../ci/features.md#onmerge_group) to your workflows. Other
systems hear of the commits that they should test with the
[webhook](webhooks.md#events) `merge_queue`. If the queue keeps saying “No
check has started yet”, this is what’s missing.

### If a change leaves the queue

A change leaves the queue if one of its checks fails or takes too long, if it
conflicts with the branch, if somebody pushes a new version, or if something
that it needs is missing again. You can also take it out yourself with
**Leave**. The page says why it has left, and whoever has added it gets a
notification. If you’ve added it and push a new version yourself, it goes back
into the queue when it’s ready.

A few things don’t go together with a queue. Linked merge requests can’t use
one yet. A fast-forward only works if nothing else has landed in the meantime,
so choose another strategy. And if the rule lets somebody push to the branch
directly, they can still do that.

In the API, `POST …/merge-requests/{n}/queue` with the same body as for merging
adds a merge request, `DELETE` takes it out, and
`GET …/merge-queue?branch=main` returns the queue. If you try to merge
directly, you get a `409` with the code `merge_queue`.

### Several changes at once

The queue tests up to five changes at the same time (`merge_queue_candidates`).
If many more are waiting, that may not be enough. With **Changes to test
together when many wait**, the queue puts up to 20 of them into one commit and
tests this. If it passes, all of them land. If it fails, the queue tests
smaller parts until it has found out which one is to blame, and only this one
has to leave:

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

Nobody has to wait until there are enough changes for this. As long as there’s
room, each one is tested alone. The history of each merge request says which
others it was tested with. A change that conflicts with another one, or that’s
only a part of a stack, is always tested alone. In the API, this is
`merge_queue_batch`.

### Lanes for projects

If a repository contains several [projects](projects.md), a change to one of
them doesn’t have to wait for the tests of another. With **Test changes to
different projects independently**, it only waits for those that touch the same
project:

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

A change to a file that belongs to no project affects everything, so all
changes behind it wait for it, and so it is with the files that define the
projects.

With lanes, up to 20 changes are tested at the same time
(`merge_queue_lane_candidates`), and at most five of them wait for each other.
There’s one difference to a normal queue: if `!9` lands while `!12` is tested,
the tested commit doesn’t contain `!9`. Slath makes sure that the two only
differ in projects that `!12` doesn’t touch, and otherwise tests again. The
history then says which commit was tested and what has landed in between.

Slath can’t see from the paths that one project uses another. If your build
tool knows this, let it [report which targets a change
affects](checks.md#what-a-build-tool-knows), and enter the name of this check
under **Check that reports affected targets**. Changes that affect the same
target then wait for each other as well, and a change without a report waits
for all. In the API, these settings are `merge_queue_lanes` and
`merge_queue_targets`.
