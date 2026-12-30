<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Stacks

Large changes are hard to review. It's easier if each step is a commit of its
own, for example first a parser, then the code that uses it, and then its
documentation. A merge request with several such commits is a stack. Slath
treats each commit as a [change](merge-requests.md#changes) that has its own
review and its own checks. It recognizes the change again when you rewrite the
commit, and the lower ones can land while the others are still in review.

You need no special tool for this. It works with Git, with jj, and if both are
used for the same stack.

![The Changes tab of a merge request with three changes on main. The first is marked Updated in the latest revision, the other two Unchanged, each with its change ID, author, and commit.](images/stack-light.webp "A stack of three changes")

The examples use the repository `https://slath.example/alice/demo.git` and the
branch `my-stack`. For each step, you see the commands for Git first, then
those for jj. If you don't have a clone yet, start with [Working with Git or
jj](merge-requests.md#working-with-git-or-jj).

## Pushing a stack

Make a commit for each step, starting with the one that the others build on,
and push the branch:

```sh git stack-push
git switch -c my-stack
git add parser.txt && git commit -m "Add the parser"
git add main.txt && git commit -m "Use the parser"
git push origin my-stack
```

```sh jj stack-push
jj commit -m "Add the parser" parser.txt
jj commit -m "Use the parser"
jj bookmark create my-stack -r @-
jj git push --bookmark my-stack
```

The push prints a link. Open it to create the merge request ([Opening a merge
request](merge-requests.md#opening-a-merge-request)). On its **Changes** tab,
you see both changes, the lowest first. Each has a page with its own reviews
and checks.

## Changing a commit in the middle

Say a reviewer wants something changed in the first commit. Edit the files,
fold the edit into the commit it belongs to, and push again:

```sh git stack-fix
git commit -a --fixup ":/Add the parser"
git rebase --autosquash origin/main
git push --force-with-lease origin my-stack
```

```sh jj stack-fix
jj squash --into 'subject("Add the parser")'
jj git push --bookmark my-stack
```

`:/Add the parser` stands for the newest commit whose message contains this
text, and `subject("Add the parser")` for the change with this subject. You can
also use the ID of the commit, or with jj that of the change. If you use jj,
you can work in the change directly, too: run `jj edit <change>`, change the
files, and push.

The commits above are only rebased, so they're still the same changes, and
reviews of them still count. Each push becomes a revision of the merge request,
which contains a version of every change:

```mermaid
flowchart TD
    accTitle: Revisions and changes of a stack
    accDescr: The first push is revision 1, with version 1 of Add the parser and version 1 of Use the parser. After the fixup, revision 2 holds version 2 of each change: Add the parser is updated, and Use the parser is unchanged because it was only rebased, so a review of it still counts.
    subgraph R1["Revision 1: the first push"]
        A1["Add the parser<br/>version 1"]
        B1["Use the parser<br/>version 1"]
    end
    subgraph R2["Revision 2: after the fixup"]
        A2["Add the parser<br/>version 2, updated"]
        B2["Use the parser<br/>version 2, unchanged"]
    end
    A1 -->|same change| A2
    B1 -->|same change,<br/>only rebased| B2
```

## Adding a change on top

Commit and push again. With jj, first move the bookmark to the new commit:

```sh git stack-grow
git add -A && git commit -m "Document the parser"
git push origin my-stack
```

```sh jj stack-grow
jj commit -m "Document the parser"
jj bookmark move my-stack --to @-
jj git push --bookmark my-stack
```

If you've pushed the stack [without naming a
branch](merge-requests.md#without-naming-a-branch), push to the same
`refs/for/<target>/<topic>` again with Git. With jj, don't use
`jj git push --change @-` here, because that would open a second merge request
for the new commit. Move the bookmark that the first push has created, as shown
above. `jj log` shows its name, which starts with `push-`.

## Taking over a stack

Everybody who can push to the branch can continue the stack. It doesn't matter
which tool the other person has used:

```sh git stack-take-over
git fetch origin
git switch my-stack
```

```sh jj stack-take-over
jj git fetch
jj bookmark track my-stack@origin
jj new my-stack
```

From here on, all the steps above work as before, and Slath still recognizes
the changes. This is how: jj writes an ID for the change into every commit it
creates or rewrites, and Git keeps this ID when it rebases or amends the
commit. A commit that only Git has ever touched has no such ID. After a rebase,
Slath recognizes it because its patch is the same. After you've amended it,
Slath looks for the most similar one and marks it as **Inferred**
([Changes](merge-requests.md#changes)). If a commit has nothing in common with
the old one anymore, it counts as a new change.

## Catching up

Sometimes the branch changes without you, for example because somebody else has
pushed, a part of the stack has landed, or Slath has updated the branch. Fetch
the new version before you go on:

```sh git stack-catch-up
git pull --rebase origin my-stack
```

```sh jj stack-catch-up
jj git fetch
jj new my-stack
```

## Landing the bottom of a stack

If the lower changes are ready and the others aren't, let them land already.
The merge request stays open with the rest.

In Slath, go to the highest change that should land and choose **Land up to
here** ([Landing part of a stack](merge-requests.md#landing-part-of-a-stack)).
If you land with a rebase or a squash, Slath rebases the rest onto it. Catch up
before you push again.

You can also do it with a push. Move the target branch to the highest change
that should land. Here, that's the second of three, so it's the commit below
the top:

```sh git stack-land-next
git push origin my-stack~1:main
```

```sh jj stack-land-next
jj bookmark set main -r my-stack-
jj git push --bookmark main
```

This works if your stack starts from the current state of the target. If it
doesn't, rebase it onto the target and push it first. What has landed is marked
as **Landed**, and your next push doesn't include it anymore.

## Landing the whole stack

Merge it in Slath, or push its top to the target:

```sh git stack-land-all
git push origin my-stack:main
```

```sh jj stack-land-all
jj bookmark set main -r my-stack
jj git push --bookmark main
```

Slath then marks the merge request as merged by the person who has pushed
([Merging by pushing the
target](merge-requests.md#merging-by-pushing-the-target)). When you're done,
delete the branch. If you've pushed [without naming
one](merge-requests.md#without-naming-a-branch), Slath does this for you:

```sh git stack-done
git switch main && git pull origin main
git branch -d my-stack && git push origin --delete my-stack
```

```sh jj stack-done
jj bookmark delete my-stack
jj git push --deleted
jj new main
```

If you work alone, that's all there is to it: push the stack, look through it
in Slath or let CI check it, and land it with a push, all at once or from the
bottom.

## Stacks from a fork

With a fork, you push the stack to your fork and open the merge request in the
original ([Merge requests from a fork](forks.md#merge-requests-from-a-fork)).
When the original has moved on, rebase your stack onto it ([Keeping a fork up
to date](forks.md#keeping-a-fork-up-to-date)); the changes stay the same ones.
Maintainers of the original can continue your stack on the branch `mr/<n>` with
the steps above ([The branch `mr/<n>` in the
original](forks.md#the-branch-mrn-in-the-original)).
