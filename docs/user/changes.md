<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Changes and their versions

If you rebase a branch or amend a commit, Git makes new commits, and nothing in
them says which old one they replace. A reviewer then has to start again. Slath
solves this by treating each commit of a merge request as a change that can
have several versions. It recognizes the change again when you rewrite the
commit, so comments and approvals stay where they belong.

You don’t have to do anything for this, and it’s the same with Git and jj. If
you want to know how to work with several changes, read [Stacks](stacks.md).

## What you see

The tab **Changes** of a merge request lists the changes from the lowest to the
highest, each with its checks and reviews. After the first revision, a badge
says what your last push has done to it:

| Badge | What it means |
|---|---|
| New | It wasn’t there before |
| Updated | Its content is different |
| Unchanged | It has only been rebased, so there’s nothing new to review |
| Returned | It was gone and has come back |

Changes that aren’t part of the merge request anymore are shown below the
others as dashed squares. You can still open them, with everything that was
said about them.

You see the same when you push:

```text
remote: slath: merge request !12 for my-topic, revision 3: https://slath.example/alice/demo/merge-requests/12
remote: slath:   kxyzabcd unchanged          Add the parser
remote: slath:   lmnopqrs updated (version 3) Handle empty input
remote: slath:   nopqrstu new                Add a flag
remote: slath:   qrstuvwx returned (version 2) Add tests
remote: slath:   zyxwvuts removed
```

### The page of a change

The title of a change leads to its page. It shows the diff, the
[brief](briefs.md#briefs) if there’s one, the checks for exactly this version,
and next to them the whole stack.

![One change of a merge request in its second version: its two versions with a form to compare them, its checks, its facts with the path class migration, the stack beside it, and below, the author’s brief with its motivation.](images/change-light.webp "One change, its versions, and its brief")

If there’s more than one version, you can compare any two of them with
**Compare version … with version …**. If you’ve rebased in between, Slath
compares the two patches, so you only see what you’ve changed yourself. **Tree
diff, including the rebase** shows the rest as well. If the message of the
commit has changed, you also see this.

With the keyboard, you get to the next change and back with `j` and `k`, and
from version to version with `[` and `]`.

You can also compare two revisions as a whole, with **Compare with previous**
in the conversation. This uses `git range-diff`, which pairs up commits that
look alike, so it can sometimes be wrong. In the API,
`GET …/merge-requests/{n}/interdiff?from=<revision>&to=<revision>` returns it
as text.

## How Slath recognizes a change

It tries these ways, one after the other:

1. By its ID. jj writes one into each commit, and Gerrit’s tools write a line
   `Change-Id:` into the message. If a commit was made with Git, Slath
   calculates the ID that jj would give to it, so the change stays the same
   even if somebody goes on with jj.
2. By its content. After a `git rebase`, the commits are new, but what they
   change is the same.
3. By similarity. If you’ve amended a commit that has no ID, Slath takes the
   change that’s most like it and marks it as **Inferred**. Approvals don’t
   carry over then, because the content is different. If hardly anything of the
   old content is left, for example after you’ve rewritten a commit of one
   line, Slath can’t know that it’s the same one.

If none of this works, it’s a new change.

If you squash two changes, the one that you squash into is updated, and the
other is removed. If you split one, the part that keeps the ID goes on, and the
other part is new.

### Correcting it

If Slath has recognized a change wrongly, or hasn’t recognized it, go to the
tab **Changes** of the merge request and choose **Match it differently** below
the change. You can say that it’s a new one, or which one it continues. The
history of the merge request notes this. If you’ve made a mistake, choose
again.

Sometimes Slath can’t decide, for example if two commits have the same ID. The
tab **Changes** then marks them as **Unresolved**, and the merge request
can’t be merged until you, or somebody else who can push to the branch, have
chosen the right change for each. Slath remembers this for the next push.

### If a merge request has no changes

If the branch contains merge commits, Slath can’t tell the steps apart. You can
then only review the merge request as a whole, and the conversation says so.

## Conflicts recorded by jj

With jj, you can commit a conflict and solve it later. `jj git push` doesn’t
push such commits, but `git push` from the same repository does. Slath
recognizes them, marks the change (**Conflict recorded by jj**), and doesn’t
merge it.

On the page of the change, you see the folders in which jj stores the conflict,
and the commands for solving it with jj or with Git. If several changes have a
conflict, start with the lowest one, because the others usually have it only
from there. Slath links to it.
