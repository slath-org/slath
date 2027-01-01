<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Merge requests

When you’ve changed something and want it to become part of the project, you
open a merge request. Others can then look at it, checks can run, and in the
end it lands on the target branch, which is usually the default branch. You
don’t need a special tool or any setup for this, whether you use Git or jj.

![The merge request Coupon codes at checkout by lin: open, with two revisions. Its readiness card says Approval required and lists what’s missing: an approval for one of three changes, an approval by a person for the changed dependencies, and the owners of two areas.](images/merge-request-light.webp "A merge request and its readiness card")

This guide is about your own merge requests, from the first push to the end.
For the rest, there are other guides:

- [Reviewing](reviewing.md): how to read the changes of others, comment on
  them, and approve them.
- [Changes and their versions](changes.md) and [Stacks](stacks.md): how to work
  with several commits that are reviewed one by one.
- [Merging](merging.md): how to land your work, also automatically or by
  pushing.
- [Checks](checks.md) and [More or less review](review-rules.md): how to decide
  what a merge request needs.

These are the states that a merge request can be in:

```mermaid
stateDiagram-v2
    accTitle: The states of a merge request
    accDescr: A push and Create merge request open it, as ready or as a draft, and Mark as ready and Mark as draft switch between them. An open merge request is merged in Slath or by pushing the target, and closed by Close merge request or by deleting its branch. A closed one can be reopened, a merged one can’t.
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

These are the steps that you need most of the time. For each of them, you see
the commands for Git first, then those for jj. The examples use
`https://slath.example/alice/demo.git`. You find the address of your repository
under **Clone**. If you haven’t set up a key or a token yet, read [Signing in
and connecting Git](connecting.md).

Get the repository:

```sh git clone
git clone https://slath.example/alice/demo.git demo && cd demo
```

```sh jj clone
jj git clone https://slath.example/alice/demo.git demo && cd demo
```

Commit your work on a branch and push it. The push prints a link that [opens
the merge request](#opening-a-merge-request):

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

If you want to change something later, for example after a review, push again.
You can amend and rewrite your commits as you like, because Slath [recognizes
them again](changes.md):

```sh git update
git add -A && git commit --amend --no-edit
git push --force-with-lease origin my-topic
```

```sh jj update
jj squash --into my-topic
jj git push --bookmark my-topic
```

If the target has moved on, put your branch on top of it. You can also let
Slath do this ([Updating the branch](merging.md#updating-the-branch)):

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

Sometimes your branch changes on the server, for example because you’ve applied
a suggestion or updated the branch there. Then get the new version before you
go on:

```sh git catch-up
git pull --rebase origin my-topic
```

```sh jj catch-up
jj git fetch
```

When it’s merged, continue from the new state of the target:

```sh git after-merge
git switch main && git pull origin main
```

```sh jj after-merge
jj git fetch && jj new main@origin
```

## Opening a merge request

When you push a branch, Git or jj prints a link:

```text
remote: slath: Create a merge request for my-topic:
remote: slath:   https://slath.example/alice/demo/compare?source=my-topic
```

If you’ve closed the window already, you find a notice with the same link on
the page of the repository for an hour. You can also choose **Merge requests →
New merge request**.

The page shows you the commits and the changes, and has a form. The title is
already filled in, and so is the description if the repository has a
[template](templates.md#merge-requests). You can ask people for a review and
choose labels, a milestone, and who takes care of it.

If you’re not done yet, choose **Create as draft**. Nobody is asked for a
review then, and nobody can merge it in Slath, until you choose **Mark as
ready**. If you push its commits to the target yourself, they land anyway.

If you can’t push to the repository, make a fork first ([Merge requests from a
fork](forks.md#merge-requests-from-a-fork)). There can only be one open merge
request for the same branch and target. Programs open one with
`POST /api/v1/repos/{namespace}/{repo}/merge-requests`.

### Without naming a branch

For a small change, it’s a nuisance to think of a name for a branch, and to
open the page. You can do it all with one push. With Git, push to
`refs/for/<target>`, and with jj, push the change with `--change`. The first
line of the commit’s message becomes the title, and the rest the description:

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

If you want to change something, push again in the same way:

```sh git update-change
git add -A && git commit --amend --no-edit
git push origin HEAD:refs/for/main/notes
```

```sh jj update-change
jj squash --into @-
jj git push --change @-
```

Slath creates a branch for this. With Git, its name comes from what you write
after the target, so `notes` becomes `push-notes`. If you leave this out, the
push says what to write next time. The target can also contain slashes, such as
`refs/for/release/2.0/notes`. With jj, the name comes from the ID of the
change. You don’t see these branches in the lists, and when the merge request
is merged or closed, Slath deletes them, unless somebody has pushed to them in
the meantime.

If you use Git and somebody wants to go on with jj, or the other way round,
they fetch the branch like any other. With jj, that’s
`jj bookmark track push-…@origin`.

The right to push is enough for this, so a token only needs `repo:write`. The
admins of a repository can choose another beginning than `push-`, or turn it
off by leaving the field empty (**Settings → General → Merge requests →
Branches that open a merge request**). It doesn’t work in forks.

## Revisions

Each push to your branch makes a new revision of the merge request, also after
a rebase. The conversation shows them in the order in which they came, together
with everything that was said:

![The conversation of a merge request: its description, revision 1 with three commits, a thread on line 4 of a migration, revision 2 with one change modified and a link to compare it with the previous one, and two approvals.](images/timeline-light.webp "The conversation, with a revision per push")

**Compare with previous** shows what has changed since the revision before. The
API returns them with `GET …/merge-requests/{n}/revisions`.

## Checking out a merge request

If you want to try somebody’s work, choose **Check out** next to the title. You
then see the commands to copy, for Git or for jj. Slath looks at your last
pushes to find out which of the two you use, and you can choose it yourself
under **Settings → Appearance → Commands for**.

With Git, you find the current revision of each merge request under a name of
its own. It isn’t part of a normal fetch, so you have to ask for it. For merge
request 12:

```sh git checkout
git fetch origin refs/merge-requests/12/head && git switch --detach FETCH_HEAD
```

jj only fetches branches, so fetch the one of the merge request:

```sh jj checkout
jj git fetch --remote origin --branch my-topic && jj new my-topic@origin
```

If the merge request comes from a fork, you don’t have to add the fork as a
remote. Choose **Check out** on the page, and from then on, your fetches bring
a branch `mr/12` ([The branch `mr/<n>` in the
original](forks.md#the-branch-mrn-in-the-original)).

## Closing and reopening

If you don’t need a merge request anymore, choose **Close**, or write why and
choose **Comment and close**. It also closes when you delete its branch. You
can reopen it later. If the branch is gone, **Restore branch and reopen**
brings it back as it was in the last revision. When it’s merged, it can’t be
reopened.

If the description says `Fixes #12`, Slath [closes this
issue](issues.md#closing-an-issue) when your work lands on the default branch.
