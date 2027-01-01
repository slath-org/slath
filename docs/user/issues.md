<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Issues

Every repository has a list of issues. It’s the place for what’s broken, what
should change, and what you’d like to talk about before anybody writes code.
Issues and merge requests share one sequence of numbers, so `#12` always means
one thing in a repository.

## Opening and answering an issue

Choose **New issue** at the top of the list, give it a title, and describe what
you mean. If the repository has [templates](templates.md), you choose one first,
and it asks for what the maintainers need to know. If it has
[projects](projects.md), you can also say which one the issue is about. How to
format your text, attach a picture, or point to other issues is described in
[Writing texts](writing.md).

Everybody who is signed in and can read the repository can open issues and
comment on them. What else you can do depends on your role:

| Your role | What you can do in addition |
|---|---|
| None, or read | Edit and close the issues you opened, and edit or delete your own comments |
| Write | Edit, close, and reopen every issue, and set its labels, milestone, and assignees |
| Maintain or admin | Hide or delete comments of others, and manage the labels and milestones |

If a maintainer hides a comment, only its author and the maintainers can still
read it. Everybody else sees that it was hidden, and a maintainer can show it
again. A deleted comment is gone, and only a note says that there was one. When
somebody hides a comment or deletes one of somebody else, the audit log records
it.

If you’ve found a security problem, don’t open an issue, because everybody who
can read the repository would see it. Use a
[private report](private-reports.md) instead, if the repository takes them.

## Closing an issue

When you close an issue, you say why: it’s completed, it’s not planned, or it’s
a duplicate. The reason shows next to the issue’s state, so that somebody who
finds it later knows whether the problem is solved.

Most issues never have to be closed by hand. If a commit message or the
description of a merge request says `Fixes #12`, Slath closes the issue as soon
as the work lands on the default branch, however you’ve merged it. You can also
write `closes` or `resolves`, or one of the other forms of these verbs, and
name an issue of another repository, such as `closes: acme/web#3`. Each issue
needs its own word: `Fixes #1, fixes #2` closes both, but `Fixes #1 and #2`
only the first. This only works if you could also close the issue by hand. The
history of the issue links to the commit or the merge request.

## Labels, milestones, and assignees

If you have the write role, you find all three in the column next to an issue,
or below it on a phone. Each change shows in the issue’s history, so others can
see who made it.

Labels sort issues and merge requests by kind. A new repository starts with bug,
enhancement, documentation, question, good first issue, help wanted, duplicate,
and wontfix. Maintainers can change or delete them and add others on the
**Labels** page next to the list of issues. A label has a name of up to 50
characters, a color, and a description if you like. When you delete a label, all
issues and merge requests lose it.

A milestone collects what you want to finish together, for example for a
release. It has a title and can have a due date and a description, and the
**Milestones** page shows with a bar how much of it is done. When you delete a
milestone, its issues stay and just don’t belong to one anymore.

Assignees are the people who take care of an issue. You can choose up to 10 of
them, and only from those who can read the repository. They’re notified, and
the issue shows up in their [Your work](navigation.md#your-work).

## Finding an issue

The list shows the open issues, the newest first. Above it you can switch to the
closed ones or to all of them, and sort by the last update instead. **Filters**
narrows the list to labels, an assignee, an author, a milestone, or a project.
Filters add up: if you name two labels, you only see the issues that have both.
The address in your browser contains the filters, so you can keep it as a
bookmark or send it to somebody.

To look for words, choose **Search** at the top of the list. It looks through
titles, descriptions, and comments. The Search page (`/-/search`) does the same
for all repositories at once. It also finds merge requests in the same way,
except for comments on lines of code, and repositories by a part of their name
or description. In your search,

- several words find the issues that contain all of them, either in the title
  and description or in the same comment,
- `"exact phrases"` in quotes find these words next to each other,
- `-word` leaves out what contains the word, and
- `or` between two words finds either of them.

Slath compares whole words: a search for `test` doesn’t find “tests”. You only
ever find what you can read, and Slath doesn’t tell you when there’s more. As in
the list, a merge request that waits for a member’s first look is only found by
its author.

## Turning issues off

If you keep your issues somewhere else, you can turn them off under **Settings
→ General → Issues**. The repository then has no page for issues, and nobody
can open or find one. Those it has are kept, and they’re back when you turn
issues on again.

## For programs

Everything on this page also works through the [API](../api/openapi.json).
Reading needs a token with `repo:read` (or none, if the repository is public),
and writing one with `issues:write`:

| What you want | Request |
|---|---|
| List issues | `GET /api/v1/repos/{ns}/{repo}/issues` with `state`, `labels`, `assignee`, `author`, `milestone`, `project`, and `sort` |
| Open one | `POST /api/v1/repos/{ns}/{repo}/issues` |
| Change one | `PATCH /api/v1/repos/{ns}/{repo}/issues/{number}` with `title`, `body`, `state`, `state_reason`, `labels`, `assignees`, `milestone`, or `project` |
| Comment | `POST /api/v1/repos/{ns}/{repo}/issues/{number}/comments` |
| Manage labels and milestones | `/api/v1/repos/{ns}/{repo}/labels` and `/api/v1/repos/{ns}/{repo}/milestones` |
| Search | `GET /api/v1/search/issues?q=` and `GET /api/v1/search/merge-requests?q=` (with `repo` for one repository), and `GET /api/v1/search/repos?q=` |
| Turn issues on or off | `PATCH /api/v1/repos/{ns}/{repo}` with `issues_enabled` and a token with `repo:write` |

A token without `repo:read` finds only what’s public, like a visitor without an
account.
