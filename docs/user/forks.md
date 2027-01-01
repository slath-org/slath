<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Forks

If you want to change something in a repository that you can’t push to, make a
fork. That’s a copy that belongs to you. You can push to it as you like, and
when your change is ready, you offer it to the original with a merge request.

## Forking

Choose **Fork** at the top of the repository. You see the button if you’re
signed in and there’s a place for the fork: your own account, or an
organization where you can create repositories. You can’t fork a repository to
the owner it already has. If it’s in your own account, just push a branch.

The form asks for a few things:

- The owner and the name of the fork. If you already have a repository with
  this name, Slath suggests another one.
- Who can see it. A fork can’t be easier to see than the original. A fork of a
  private repository is private, and this stays so even if the original is
  deleted.
- Whether you only want the default branch. This leaves out the other branches,
  and tags that aren’t in the history of the default branch.

The fork opens at once, and Slath copies the branches and tags in the
background. This usually takes less than a second. Until it’s done, you can’t
push. Issues, merge requests, and settings aren’t copied.

The top of a fork names the original after **Forked from**. On the other side,
the original lists all forks that you can see, on its tab **Forks**.

## Keeping a fork up to date

While you’re working, the original moves on. The front page of your fork tells
you how many commits it’s ahead or behind. If it’s only behind, choose **Sync
fork**, and Slath brings your default branch up to date.

If the branch also has commits of your own, it can’t simply move forward. Slath
then offers to discard your commits, and it asks for your password before it
does. If you want to keep them, push them to another branch first.

To continue with your own branch on top of the original’s latest commits, add
the original as a second remote. You only do this once. Then fetch it and
rebase. In this example, the branch `my-topic` is in Bob’s fork of
`alice/demo`:

```sh git fork-rebase
git remote add upstream https://slath.example/alice/demo.git
git fetch upstream
git rebase upstream/main
git push --force-with-lease origin my-topic
```

```sh jj fork-rebase
jj git remote add upstream https://slath.example/alice/demo.git
jj git fetch --remote upstream
jj rebase -b my-topic -d main@upstream
jj git push --bookmark my-topic
```

If there’s a merge request for the branch, your push becomes its next revision.
Changes that have only been rebased keep their approvals.

Programs can sync a fork with `POST /api/v1/repos/{owner}/{repo}/sync` and
`{"branch": "main"}`, if their token has `repo:write`. The answer is
`fast_forwarded`, `created`, `up_to_date`, or `diverged` with the number of
commits. With `"discard": true`, your own commits are dropped, and the answer
is `discarded`. `GET …/fork` says how far the default branch is `ahead` and
`behind`.

## What a fork contains

A fork has the branches and tags of the original, and nothing else. It’s
complete in itself, so it keeps working if the original is deleted.

Commits that were only on deleted branches of the original aren’t copied, with
one exception: if somebody has just pushed a lot of data to such a branch, some
of it can still come along. Slath removes it from the fork when it next tidies
it up.

## Losing access to the original

If you lose access to a private or internal repository, you also lose your fork
of it, because it contains the same code. Slath locks the fork, and only the
administrators of the server still see it. If you get access again, you have
your fork back as it was. Otherwise, Slath deletes it after a while, normally
after seven days. If the fork belongs to an organization, what counts is the
access of the person who made it.

A fork of a public repository is never locked, even if the original becomes
private later.

## Merge requests from a fork

To offer your change to the original, clone your fork first. This is Bob’s fork
`bob/demo` of `alice/demo`:

```sh git fork-clone
git clone https://slath.example/bob/demo.git bob-demo && cd bob-demo
```

```sh jj fork-clone
jj git clone https://slath.example/bob/demo.git bob-demo && cd bob-demo
```

Then commit your work and push it:

```sh git fork-push
git switch -c my-topic
git add -A && git commit -m "Add notes"
git push origin my-topic
```

```sh jj fork-push
jj commit -m "Add notes"
jj bookmark create my-topic -r @-
jj git push --bookmark my-topic
```

The push prints a link that opens the page for a new merge request, with your
fork already selected. If you’ve lost the link, you also find the way there on
the front page of your fork, with **Contribute** or in the notice about what
you’ve recently pushed. On the page, **From** chooses the repository, and
**Merge** the branch. Programs send this request:

```text
POST /api/v1/repos/<owner>/<repo>/merge-requests
{"source_repo": "<you>/<fork>", "source_branch": "my-topic", "title": "…"}
```

The original only gets the history of this one branch, and it gets nothing at
all until you open the merge request. Each time you push to the branch, the
merge request gets a new revision. After it’s merged, the branch in your fork
stays as it is.

### If your fork is private

If people can see the original but not your fork, a merge request shows them
commits that they couldn’t read before. That’s why Slath asks you first (**Make
these commits readable here**, or `"publish_source": true` in the API), and the
history of the merge request notes that you’ve agreed.

Your agreement counts as long as you can push to the fork. If you lose this
access or your account is suspended, new commits aren’t copied to the original
anymore. The merge request then stays at its last revision and says so. The
same happens if somebody makes the fork less visible after the merge request
was opened, because nobody has agreed to that yet. Somebody who can push to the
fork can then choose **Agree** on the merge request. In the API, `source_waits`
says why it’s waiting, and this request agrees:

```text
PATCH /api/v1/repos/<owner>/<repo>/merge-requests/<number>
{"publish_source": true}
```

### If your push contains a secret

The original checks what you push for secrets, even if you’ve turned this off
in your fork. If it finds something, the merge request stays at its previous
revision and shows what was found. Remove the secret and push again. If it
isn’t really a secret, ask somebody with write access to the original to allow
it.

### Edits by maintainers

Sometimes it’s quicker if a maintainer fixes a typo than if they ask you to. As
long as your merge request is open, everybody with write access to the original
can push to its branch in your fork. They can’t do anything else there, such as
deleting the branch or pushing to another one, and the audit log of the
original records each push.

If you don’t want this, uncheck **Allow edits by maintainers** when you open
the merge request, choose **More actions → Stop allowing edits by maintainers**
later, or send `"allow_maintainer_edits": false`. Only people who can push to
your fork can change this.

This only works in one direction. A merge request from the original to your
fork doesn’t let you push to the original.

### The branch `mr/<n>` in the original

You don’t need the address of somebody’s fork to try their change. While a
merge request from a fork is open, the original has a branch for it, for
example `mr/12` for merge request 12. It always points to the latest revision.
When the merge request is merged or closed, the branch disappears.

So that nobody’s clone fills up with these branches, you only get those that
concern you: if you were asked for a review, if the merge request is assigned
to you, or if you’ve used **Check out** on it. People who can edit it can also
push to it. This keeps things tidy, but it’s no secret. Everybody who can read
the original can read the commits of its merge requests.

If you’re a maintainer and push to `mr/12`, Slath moves the branch in the fork
as well. If the author has pushed in the meantime, your push is refused, or its
output says that it hasn’t reached the fork. Fetch then, and try again. Nobody
else can push to these branches, and nobody can create others whose names start
with `mr/`.

This is how a change goes back and forth:

```mermaid
sequenceDiagram
    accTitle: A merge request from a fork, and an edit by a maintainer
    accDescr: Bob pushes my-topic to his fork bob/demo. Slath fetches the branch into the original alice/demo, checks it with the original’s push protection, records a new revision, and moves mr/12 to it. A maintainer pushes a fix to mr/12, and Slath moves my-topic in the fork if it’s still where the maintainer saw it, and that becomes the next revision. Bob fetches before he changes more.
    participant B as Bob
    participant F as bob/demo
    participant O as alice/demo
    participant M as Maintainer
    B->>F: push my-topic
    F->>O: Slath fetches the branch
    O->>O: push protection,<br/>new revision, mr/12
    M->>O: push mr/12
    O->>F: Slath moves my-topic,<br/>if it didn’t move
    F->>O: next revision
    B->>F: fetch, then go on
```

There’s one catch: over HTTPS, Git only sends your token if the server asks for
it, and for a public repository, it doesn’t have to. The server then doesn’t
know who you are and doesn’t show you the branch. Use the address with
`/-/auth/`, which always asks. The commands under **Check out** already contain
it, and so does the answer to `POST …/merge-requests/{n}/checkout`. With SSH,
the normal address works.

So choose **Check out → Check out mr/<n>** on the merge request first, and then
run this in your clone of the original:

```sh git mr-checkout
git fetch https://slath.example/-/auth/alice/demo.git mr/12:mr/12 && git switch mr/12
```

```sh jj mr-checkout
jj git remote set-url origin https://slath.example/-/auth/alice/demo.git && jj git fetch --branch mr/12 && jj bookmark track mr/12@origin && jj new mr/12
```

If you’re a maintainer and want to change something, commit it and push the
branch:

```sh git mr-edit
git add -A && git commit -m "Fix a typo"
git push https://slath.example/-/auth/alice/demo.git mr/12
```

```sh jj mr-edit
jj commit -m "Fix a typo"
jj bookmark set mr/12 -r @-
jj git push --bookmark mr/12
```
