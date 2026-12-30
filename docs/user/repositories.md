<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: AGPL-3.0-or-later
-->

# Repositories

This guide is about a repository as a whole: how you create one, who can see it
and work on it, and what you can do with it later. For working with the code in
it, see [Browsing code](code.md) and [Merge requests](merge-requests.md).

## Creating a repository

Choose **New repository** and say where it belongs and what it's called. It can
belong to you or to an organization you're a member of. A name can have up to
39 characters: letters, digits, `.`, `_`, and `-`. It starts with a letter or a
digit and can't end with `.git`.

The new repository is empty, and its page shows the commands to push what you
have, for Git or for jj. If the project already exists on your computer, that's
all you need. Slath can't take repositories that use SHA-256 for their object
IDs, though. Almost no repository does today, but Git 3.0 will make it the
default for new ones. To be safe, create a new repository with
`git init --object-format=sha1`, or clone the empty one from Slath and start
there.

## Importing a repository

If the project is on another server, choose **Import a repository** next to the
form for a new one, and enter its `https://` address. Slath copies all branches
and tags. For a private repository, you also enter a username and a password or
token for the other server. Slath uses them once, keeps them encrypted until
then, and deletes them afterwards.

The copy is made in the background, and the front page of the new repository
shows how far it is. If it fails, the page says why. Delete the repository then
and try again.

Only code is copied. Issues, merge requests, wikis, and releases stay on the
other server. Branches that start with `mr/` are also left out, because Slath
uses these names itself.

If the other server is in your own network, Slath refuses the address, unless
an administrator of the server [allows
it](../admin/repositories.md#importing-from-another-server).

## Who can see it

You choose this when you create a repository, and you can change it later under
**Settings → General**:

| Visibility | Who can read the repository |
|---|---|
| Private | Only people you give access |
| Internal | Everybody who is signed in on this server |
| Public | Everybody, also without an account |

Who can read a repository can also clone it, open issues, and comment, if
they're signed in. They can't push or change settings. For everybody else,
Slath answers as if the repository didn't exist, so not even its name gets out.

A fork can never be easier to see than the repository it was made from. And if
you make a repository private, the forks of people who lose access to it are
locked ([Forks](forks.md#losing-access-to-the-original)).

## Who can do what

There are four roles, and each includes the ones before it:

| Role | What it allows |
|---|---|
| Read | Clone, open issues, comment, review, and offer changes from a [fork](forks.md) |
| Write | Push branches and new tags, open and merge merge requests, approve changes, sort issues, publish releases, and start or cancel CI runs |
| Maintain | Move and delete tags, withdraw releases, manage labels and milestones, hide comments, and answer [private reports](private-reports.md) |
| Admin | Change the settings, manage access, rules, webhooks, and secrets, and rename, archive, or delete the repository |

[Rules for branches and tags](branch-rules.md) can ask for more than the role,
for example that nobody pushes to `main` directly.

You're an admin of your own repositories. In an organization, its owners are
admins of all its repositories, and so is the administrator of the server.
Others get a role in one of these ways:

- You add them as a collaborator under **Settings → Access**.
- You give a role to a team there, and all its members have it. This works for
  teams of the organization that the repository belongs to.
- The organization lets all its members read every repository
  ([Organizations and teams](../admin/accounts.md#organizations-and-teams)).

If somebody has several roles, the highest one counts. When you take a role
away, it's gone with the next request, also for somebody who is just signed in.
A [bot](bots.md) needs a role just like a person.

## Keys for machines

A deploy key is an SSH key that belongs to a repository instead of a person. It
suits a build server that clones, or a program that publishes something. Add
the public key under **Settings → Deploy keys**. Slath asks for your password
before.

A deploy key can only read, unless you allow it to push. Then it pushes like
somebody with the write role, so the rules for branches and tags hold for it,
and it can't move or delete tags. It never changes settings, and it doesn't
reach any other repository, not even a public one or a fork.

A key can only be used in one place. If another person or repository already
has it, Slath refuses it, so create a new pair for each repository. The list
shows when each key was used last. When you remove one, the next connection
with it fails.

## Renaming

When you rename a repository under **Settings → General**, the old address
keeps working: links, clones, and requests to the API lead to the new name, for
everybody who can read the repository. That ends when somebody creates another
repository with the old name.

You can't move a repository to another owner yet. What you can do is to create
an empty one there and push all branches and tags to it. Issues and merge
requests don't come along.

## Archiving

If a project is finished, archive it under **Settings → General**. Everybody
can still read and fork it, but nobody can push, comment, or change anything,
and you can bring it back at any time. To rename or delete an archived
repository, bring it back first.

## Deleting

Under **Settings → Danger zone**, you delete the repository, after you've typed
its name. Nobody can open it from then on, and the name is free again. Forks of
it stay as they are.

If it was a mistake, ask an administrator of your server. For some days (seven,
unless they've changed that) they can [restore
it](../admin/repositories.md#deleted-repositories). After that, it's gone for
good.

## Other settings

The settings also hold a few things that have their own guides:

- [Push protection](../admin/push-protection.md), which keeps secrets out of the
  repository, and [private reports](private-reports.md) of security problems.
- What happens with [merge requests from
  outside](merge-requests.md#merge-requests-from-outside), when a merge request
  counts as stalled, and when reviewers are reminded.
- [Path classes and owners](merge-requests.md#path-classes), which say who
  looks after which files.
- [Webhooks](webhooks.md), and the runners, secrets, and variables of
  [CI](../ci/runs.md).
- What [agents](agents.md) have to say about their work, and how long Slath
  keeps it.

## For programs

A token with `repo:write` can do all of this through the
[API](../api/openapi.json), if its owner has the role for it:

| What | Request |
|---|---|
| Create | `POST /api/v1/repos` with `namespace`, `name`, and `visibility`, and optionally `description` and `default_branch` |
| Import | `POST /api/v1/repos/import` with `url`, `namespace`, and `name`. `GET /api/v1/repos/{ns}/{repo}/import` says `queued`, `running`, `done`, or `failed` |
| Fork | `POST /api/v1/repos/{ns}/{repo}/forks` with `namespace`, and optionally `name`, `visibility`, and `default_branch_only`. `GET …/fork` of the new one says when it's `done`, and until then it takes no pushes |
| Change | `PATCH /api/v1/repos/{ns}/{repo}`, for example with `visibility`, `name`, `default_branch`, or `archived` |
| Delete | `DELETE /api/v1/repos/{ns}/{repo}` |
| Give access | `PUT /api/v1/repos/{ns}/{repo}/collaborators/{user}` with `role` |
| Deploy keys | `GET` and `POST /api/v1/repos/{ns}/{repo}/keys`, `DELETE …/keys/{id}` |

This adds a key that can only read:

```sh
curl -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/json" \
  -d '{"key": "ssh-ed25519 AAAA… deploy@ci", "can_push": false}' \
  https://slath.example/api/v1/repos/alice/demo/keys
```
