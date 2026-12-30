<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Merge requests from outside

Everybody who can read a repository can fork it and open a merge request. For
most projects, that's welcome. If you get more than you can look at, for
example because agents send you changes that nobody has asked for, you can ask
for a look by a member first, or accept none from outside.

"From outside" means that somebody has no role in the repository or its
organization. To [take part with a fork](forks.md) yourself, you don't need
this guide.

## Choosing what happens

Under **Settings → General → Merge requests → Merge requests from outside**,
the admins of a repository choose one of these:

| Choice | What happens | In the API |
|---|---|---|
| Take them like any other | Nothing special, and that's how it is if you change nothing | `open` |
| A member looks at them first | They wait until a member accepts them | `triage` |
| Take none | Only members and [trusted contributors](#trusted-contributors) can open one | `members` |

With **Most open ones per person from outside**, you also limit how many one
person can have open at the same time. Their bots count, too.

You can also ask people from outside to [say how much AI has
helped](reviewing.md#how-much-ai-has-helped) before their work is merged.

## Triage

While a merge request waits for a member, it doesn't bother anybody: nobody is
asked for a review, nobody gets a notification, CI doesn't start, and it's not
in the lists. Its author still sees it, together with a note that a member will
have a look first.

If you have write access, you see the button **Triage** and a number at the
list of merge requests. For each one, the list says how many merge requests of
this person have landed here before, and whether it has a description. Then
decide on its page:

- **Accept** makes it a merge request like any other. The reviewers are asked,
  and CI starts. CI still doesn't run a stranger's code without your approval
  ([Security of CI](../ci/security.md)).
- Under **Other choices**, you can also accept all future ones of this person,
  or close it with a reason: it doesn't follow your rules, isn't planned, is a
  duplicate, or is spam. The author can read the reason. Only a member can
  reopen it.

If the author closes the merge request and opens it again, it has to wait
again, unless a member had already accepted it.

## Trusted contributors

If you know somebody from outside, add them to the list of trusted
contributors, which the setting links to. Their merge requests don't wait, and
there's no limit for them. This isn't a role: they still can't push, and CI
treats their code like that of anybody else from outside. Everybody with write
access can change the list, and the owners of an organization can trust
somebody in all of its repositories.

## For programs

A bot with write access can sort merge requests, but only people can accept
them:

- `GET …/merge-requests?attention=triage` lists those that wait.
- `PATCH …/merge-requests/{n}` with
  `{"state": "closed", "close_reason": "spam"}` closes one. The other reasons
  are `policy`, `not_planned`, and `duplicate`.
- `POST …/merge-requests/{n}/accept` accepts one, and with `{"trust": true}`
  all future ones of its author.
- `PUT` and `DELETE …/trusted-contributors/{name}` change the list, and
  `GET …/trusted-contributors` returns it. For an organization, it's below
  `/api/v1/orgs/{org}`.
- `PATCH /api/v1/repos/{ns}/{repo}` changes the settings
  `outside_merge_requests` and `outside_open_max` (`null` means that there's no
  limit).

[Webhooks](webhooks.md) also report merge requests that wait, with
`"attention": "triage"`. If you have a CI system of your own, let it wait for
the action `accepted`.
