<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: AGPL-3.0-or-later
-->

# Protecting branches and tags

A new repository has no rules: everybody with write access can push to every
branch, also with force, and merge without a review. That's fine for a project
of your own. As soon as others depend on a branch, a rule can make sure that
nobody overwrites it by accident, and that what lands there has been reviewed
and tested. You need the admin role to set rules.

## A rule for a branch

Go to **Settings → Branch protection** and enter the name of a branch, such as
`main`, or a pattern for several. In a pattern, `*` stands for any characters
except `/`, and `?` for one, so `release/*` covers `release/1.0` and
`release/2.0`. **Change** next to a rule opens it again with all its settings,
and saving a pattern that already has a rule replaces that rule.

![The branch protection rules of acme/storefront: main requires merge requests, which admins may bypass, blocks force pushes and deletion, needs one approval, a person's approval for changed dependencies, and the owners of every touched area, and requires the checks ci/test and ci/web, the latter for the web project.](images/branch-protection-light.webp "A branch protection rule")

If you don't know where to start, this is enough for most teams: require merge
requests, block force pushes and deletion, need one approval, and name the
checks of your CI. If you work alone, also turn on **Only one maintainer**,
because otherwise nobody could approve your changes.

## Pushing to a protected branch

These settings decide about pushes:

| Setting | What it does |
|---|---|
| Who may push directly | People with the write role and up, which is the default, maintainers and up, admins only, or nobody. With nobody, changes only land through merge requests |
| Block force pushes | Refuses a push that would drop commits the branch already has |
| Block deletion | Refuses deleting the branch |
| Require merge requests | Refuses direct pushes. Admins can still push in an emergency; Git tells them that they've gone around the rule, and the audit log records it |
| Bots that may merge and push | The names of the [bots](bots.md#guardrails-on-protected-branches) that may. All others can neither push to the branch nor merge into it, whatever their role |

Slath checks a push in this order. If it updates several branches and one of
them is refused, nothing of the push is accepted:

```mermaid
flowchart TD
    accTitle: How a push to a protected branch is checked
    accDescr: A bot the rule does not list is refused. Then a deletion or force push the rule blocks is refused, and so is a pusher without the role the rule needs for direct pushes. If the rule requires merge requests, only repository admins may push, as a bypass recorded in the audit log. Pushes that pass go on to the checks of sensitive paths and push protection.

    Update[A push updates a protected branch] --> Bot{A bot the rule does not list?}
    Bot -->|yes| Refused[Push refused]
    Bot -->|no| Kind{Deletion or force push the rule blocks?}
    Kind -->|yes| Refused
    Kind -->|no| Role{Pusher may push directly?}
    Role -->|no| Refused
    Role -->|yes| Mr{Merge requests required?}
    Mr -->|yes, not an admin| Refused
    Mr -->|yes, an admin| Bypass[Allowed, recorded as a bypass]
    Mr -->|no| Next[Sensitive paths, then push protection]
    Bypass --> Next
```

## Merging into a protected branch

The other settings decide when a merge request can be merged. Its page shows
each of them as a requirement, with what's still missing. The exact rules for
counting are in the guide on [merge requests](merge-requests.md); here is what
you can choose.

### Approvals

**Approvals needed** says how many people with write access have to approve,
not counting the author. The default for a rule is 1. Approvals of bots don't
count, unless you turn on **Count approvals by bots**, and those of the
author's own bots never do.

What happens to an approval when the author pushes something new? By default,
it stays if the changes themselves are still the same, for example after a
rebase, and is dismissed otherwise. With **Dismiss approvals on every new
revision**, it's dismissed even after a rebase, because the code around the
change is different.

**Require resolved threads** holds a merge request back until every discussion
is closed, and **Require the branch to be up to date with the target** until it
contains the latest commits of the target branch.

**Only one maintainer** is for repositories where exactly one person has write
access. Their own review then counts in place of an approval. People count who
have access as a collaborator, through a team, or as an owner of the
organization, but bots and the server's administrators don't. As soon as a
second person gets write access, the normal rules apply again ([Working
alone](merge-requests.md#working-alone)).

### Checks

Under **Required status checks**, you list the checks that must succeed on the
commit that lands, one per line. You can say more about each of them on the same
line, in this order:

```text
ci/build
ci/test by ci-bot
ci/Tests/build by slath
ci/web or skipped by ci-bot when web, docs/**
```

- `or skipped` also accepts that the check didn't have to run, for example
  because its workflow is only for a part of the files.
- `by` and names only count reports of these accounts. `slath` stands for
  Slath's own CI: then only what Slath saw a job do counts, and never what
  somebody reported.
- `when` requires the check only if a merge request changes one of these
  projects, path classes, or files ([Checks for one part of a
  repository](merge-requests.md#checks-for-one-part-of-a-repository)).

What the author of a merge request or one of their bots reports never counts.
Otherwise somebody could confirm their own work. The only exception is the
one-maintainer policy: there, a bot of the maintainer counts if the rule names
it and it hasn't pushed to the merge request.

A rebase or a merge creates a new commit that no check has seen. By default,
Slath accepts the checks of the merge request's own head for it. If you turn
off **Accept statuses on the merge request's head for rebase and merge
commits**, only a fast-forward can be merged with them. If you want each change
to be tested exactly as it lands, use the [merge
queue](merge-requests.md#merge-queue), which you turn on in the same form.

### More review for some changes

Not all changes need the same care. These settings are folded away until you
open them:

| Setting | What it asks for |
|---|---|
| Needs an approval by a person when it … | An approval by a person other than the author if a change does something risky: it touches files outside its work order's scope, changes dependencies or file modes, deletes tests, adds binaries, hidden characters, or possible secrets, or is signed off by a bot. How Slath finds that out is described under [Facts](merge-requests.md#facts) |
| Every changed file viewed by an approver | The people who approved have marked every file as viewed, together |
| Owners of every touched area approve | An approval by the [owners](merge-requests.md#owners) of each area, as the `OWNERS.toml` files name them |
| Team that may approve for any owner | Lets the members of one team stand in for owners who aren't there. Slath shows and records that they did |
| Path classes that need certain approvers | An approval by one of the people or teams you name for a [kind of files](merge-requests.md#path-classes), such as `migration by alice, acme/ops` |
| Review tiers | More or less review depending on what a change touches, for example none for documentation and two approvals for migrations ([Review tiers](merge-requests.md#review-tiers)). A tier without approvals lets changes merge that nobody has looked at, so only people can save one, and the list of rules marks it |

**Ask reviewers of a bot's merge request only once the required checks pass**
is on in a new rule, so a bot's change doesn't take anybody's time before it
works.

## If several rules match a branch

You can have a rule for `*` and another one for `main`. Then both apply to
`main`, and the stricter setting wins:

- The highest number of approvals counts, and a requirement holds if one of the
  rules has it. This is also true for the checks: those of all rules are
  required.
- What makes a rule less strict only counts if all of them agree. That's the
  case for approvals by bots, the one-maintainer policy, the bots that may
  push, the team that can approve for owners, and checks that may be skipped.
  If two rules name reporters for the same check, only those on both lists
  count.
- Review tiers can only come from one rule. If two have some, nothing can be
  merged until you remove them from one.

## Sensitive paths

Some files decide what runs, who reviews, and what agents are told, for example
CI workflows, `OWNERS.toml`, and `AGENTS.md`. Slath protects them without any
rule: bots can't change them on any branch. On a protected branch, a merge
request that changes one also needs an approval by a maintainer. You find the
whole list, and how to add files of your own at the end of the same page, under
[Sensitive paths](bots.md#sensitive-paths).

## Rules for tags

A tag usually marks a release, and people rely on it to stay the same. Without
a rule, everybody with write access can create tags, and maintainers and admins
can move or delete them. Under **Settings → Tags**, you change that for the
tags that match a pattern, such as `v*` or `web@*`:

- Who may create them can be everybody who can push, maintainers and admins,
  only admins, or nobody, if you want to keep a name free.
- Who may move or delete them can be maintainers and admins, only admins, or
  nobody. If it's nobody, the tags are immutable: once pushed, not even an
  admin can change them.
- You can also name teams of the organization whose members may do both, for
  example a release team that publishes `web@*` while others can't. They still
  need write access.

Here, too, all rules that match a tag have to allow what somebody does. Git and
jj users see why a push was refused:

```text
remote: slath: refs/tags/v1.0: the tag rule v* makes matching tags immutable: they can't be moved or deleted
```

A push with one refused tag is refused as a whole. In the list of rules, a row
of steps shows which roles may do something, and a lock means nobody may.

## For programs

All rules can be read and changed with a token that has `repo:write`, by
somebody with the admin role. Slath records every change to them in the audit
log.

| What | Requests |
|---|---|
| Rules for branches | `GET` and `POST /api/v1/repos/{ns}/{repo}/protections`, `DELETE …/protections/{id}` |
| Rules for tags | `GET` and `POST /api/v1/repos/{ns}/{repo}/tag-rules`, `DELETE …/tag-rules/{id}` |
| Sensitive paths | `GET` and `PUT /api/v1/repos/{ns}/{repo}/sensitive-paths` |

A `POST` for a pattern that already has a rule replaces the whole rule, so send
all the settings that you want to keep. This protects `main` like the
suggestion above:

```sh
curl -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/json" \
  -d '{"pattern": "main", "require_mr": true, "block_force_push": true,
       "block_deletion": true, "required_approvals": 1,
       "required_status_contexts": ["ci/test"]}' \
  https://slath.example/api/v1/repos/acme/web/protections
```

The names of all settings are in the [API reference](../api/openapi.json).
