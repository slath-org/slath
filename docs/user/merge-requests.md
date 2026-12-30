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

Commit your work on a branch and push it. The push prints the link to
open the merge request (see [Opening a merge request](#opening-a-merge-request)):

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
the target and pushing (or use [Update branch](merging.md#updating-the-branch) on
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
  requested only once you mark it as ready. Pushing its commits to the
  target still merges it ([Merging by pushing the target](merging.md#merging-by-pushing-the-target)).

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
has one (jj's, or a `Change-Id` trailer, see [Changes](changes.md)), so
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

The same holds for any branch whose name starts with `push-`, however it
was pushed. Whatever lets you push is enough: an SSH key, or over HTTPS a
token with `repo:write`, since the push itself asks for the merge request.
Opening one in the browser or through the API, reviewing, and merging in
Slath need `mrs:write` as usual. Repository administrators choose the prefix under **Settings →
General → Merge requests → Branches that open a merge request**, or turn
all this off by leaving it empty. In forks, such branches are ordinary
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

## Checking out a merge request

**Check out** next to the merge request's title shows commands to copy,
each with a copy button, for Git or for jj. Slath shows your tool's: the
one you chose under **Settings → Appearance → Commands for**, or, set to
automatic, the one your recent pushes came from (jj writes a change ID
into every commit, Git doesn't). Only commits a push brings count, not
ones a branch or tag already had: landing a merge request that Slath
rebased (which gives each commit a change ID) doesn't make you a jj user.
Until it knows, it shows Git; switching
to jj on the page works at any time, and your browser remembers it. Only commands differ; every page looks the
same whichever tool made the commits. With Git, the current revision is
always at `refs/merge-requests/<n>/head` (here merge request 12):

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

## Notifications

Your notifications list merge requests next to issues, marked `!N`. You
hear about a merge request when:

- it has waited for your review, or on you, past a reminder age
  (**Waiting for review**; see [Reviews](reviewing.md#saying-what-you-think));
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
