<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# More or less review

Not every change needs the same attention. A typo in the documentation isn’t a
migration of the database. This guide shows you how to tell Slath the
difference: it looks at what a change does, you say which files are special and
who knows them, and a [rule for the branch](branch-rules.md) says how much
review that needs.

If your repository is small, you can do without all of this. The
[facts](#facts) are there anyway, and they help you to see what to look at
first.

## Facts

The section **Facts** next to a merge request says what Slath has found in the
changes. This isn’t what somebody claims, but what’s in Git. You only see those
that apply:

| Fact | What it tells you |
|---|---|
| Size | How many files and lines have changed |
| Outside the work order’s scope | A bot has changed files that its [work order](work-orders.md) wasn’t meant for |
| Agent instructions, used after merge | Files such as `AGENTS.md` have changed. Agents [only follow them](work-orders.md#instructions-come-from-the-target-branch) when they’ve landed |
| Agent configuration, can run code when opened | Files such as `.mcp.json` or `.vscode/tasks.json` have changed, and could start a program on your computer. Read them before you check out the branch |
| Sensitive paths | [Files that decide](bots.md#sensitive-paths) what’s checked or who reviews |
| Path classes | [Kinds of files](#path-classes) that you’ve defined |
| Projects | Which [parts of the repository](projects.md) have changed |
| Owner files | Problems in the [`OWNERS.toml` files](#owners) |
| Dependencies | Which packages were added, removed, or updated |
| Deleted tests | Files with tests that are gone |
| Added binaries | New files that you can’t read as text |
| Mode changes | Files that can now be executed, or no longer, and new symbolic links |
| Hidden characters | Characters that you can’t see, but that change the meaning of a text or give an agent secret instructions |
| Possible secrets | Lines that look like a password or a key. You see the place, but not the text |
| Signed off by a bot | A bot has confirmed with `Signed-off-by` that the code may be used. Only a person can do that |

Slath compares packages in `Cargo.lock`, `package-lock.json`,
`npm-shrinkwrap.json`, `poetry.lock`, `uv.lock`, `go.mod`, and
`requirements*.txt`. For other files of this kind, such as `pnpm-lock.yaml` or
`pom.xml`, it only says that they’ve changed. It recognizes tests by their
folder (`test`, `tests`, `__tests__`, `spec`, `specs`) or their name, for
example `*_test.go` or `*.spec.ts`. If yours are somewhere else, define the
[path class](#path-classes) `tests`.

If something is too large to look at, the facts say so, and never that
everything is fine. `GET …/merge-requests/{n}/facts` returns them, and so does
the MCP tool `get_merge_request_facts`.

### Requiring a person for some facts

In the rule for the branch, open **Stricter review for some changes**. Under
**Needs an approval by a person when it**, choose the facts that you want
somebody to look at, for example that a change deletes tests or adds a
dependency. Such a merge request then needs an approval by a person who isn’t
its author. If a change is too large for Slath to check, it’s treated as if the
fact applied, so nobody can hide something in a huge change.

With **Every changed file viewed by an approver**, whoever approves also has to
mark the files as viewed before. In the API, these settings are `fact_rules`
and `require_viewed_files`.

## Path classes

A path class is a name for a kind of files, for example `migration`. You can
then make rules for it, run
[checks](checks.md#checks-for-one-part-of-a-repository) only when it changes,
and tell reviewers what to look out for. Six of them always exist:

| Class | Its files |
|---|---|
| `ci` | The workflows of Slath, GitHub, Gitea, and Forgejo |
| `containers` | `Dockerfile`, `Containerfile`, files for Compose, and `.dockerignore` |
| `dependencies` | Lists of packages, such as `package.json` and `Cargo.lock` |
| `instructions` | What agents are told, such as `AGENTS.md` and `CLAUDE.md` |
| `agent-config` | Settings that can make an agent or an editor start a program |
| `owners` | `OWNERS.toml` and `CODEOWNERS` |

You define your own in `.slath/paths.toml`. You can also add files to the ones
above, but not remove any:

```toml
[migration]
paths = ["db/migrations/**", "db/schema.sql"]
description = "Must work with the previous release's code: drop columns in two releases."

[ci]
paths = ["build/pipeline.yml"]   # adds to the built-in class

[api-docs]
paths = ["docs/api/*.json"]
fold = true                      # fold these files in review
```

- Write in `description` what has to be checked in these files. Reviewers see
  it next to the merge request, and agents get it with their instructions. It
  can be up to 1 KiB long.
- With `fold = true`, the files are folded in a review, like generated ones,
  and nobody has to mark them as viewed. You can still open them. Sensitive
  files are never folded.

In a path, `**` stands for any folders, `*` for any part of a name, and `?` for
one character. Upper and lower case make no difference. A name consists of
lowercase letters, digits, and `-`. If you use Bazel, this may be useful for
its build files, which don’t belong to any class:

```toml
[bazel-build]
paths = ["**/BUILD", "**/BUILD.bazel", "**/*.bzl", "**/.bazelrc"]
description = "Keep visibility as narrow as the targets allow; new external dependencies go in MODULE.bazel."
```

Slath uses the file on the default branch. A merge request therefore can’t
change how it’s judged itself. The file can contain 50 classes with 100 paths
each.

**Settings → Path classes** shows all classes, how many files belong to each,
and the errors in the file. If a class has an error, it doesn’t apply, but the
others do. Slath also suggests classes if it finds folders that look like
migrations or like code for signing in. In the API, it’s `GET …/path-classes`.

### Who has to approve a class

In the rule for the branch, under **Path classes that need certain approvers**,
write for example `migration by alice, acme/ops`. If a merge request then
changes a migration, one of these people has to approve it. It can’t be the
author or a bot. If the default branch doesn’t define the class, or its
definition has an error, nothing can be merged into the branch until you’ve
corrected this, because Slath doesn’t know which files you mean. In the API,
this is `class_rules`.

## Owners

In a large repository, nobody knows everything. With files called
`OWNERS.toml`, you say who knows which part. Each of them is for its folder and
everything below:

```toml
owners = ["alice", "acme/web"]   # people and teams (org/team)
approvals = 1                    # approvals each area needs (default 1)
inherit = true                   # false: owners of parent folders don't own this one

[[files]]                        # some files get owners of their own
paths = ["**/*.sql"]             # globs from this folder; or classes = ["migration"]
owners = ["acme/dba"]
approvals = 2
inherit = false                  # only these owners (default: also the folder's)

[[files]]
paths = ["gen/**"]
exclude = true                   # these files need no owner
```

To find the owners of a file, Slath starts in its folder and goes up. The first
table under `[[files]]` that matches counts, even if it’s in a folder further
up. If there’s none, the nearest `OWNERS.toml` counts. The owners of the
folders above are added, until there’s an `inherit = false`. If there’s no such
file at all, the people with the Maintain role are the owners. So put an
`OWNERS.toml` into the root to say who’s responsible for the rest.

This does two things. When somebody opens a merge request, or changes further
parts later, Slath asks the owners for a review. And with **Owners of every
touched area approve** in the rule for the branch, the merge request needs
their approval for each part that it changes. The card at the top says who’s
missing.

An owner’s approval only counts for exactly what they’ve seen, and never for
their own work. If the owners of a part are often away, name a team under
**Team that may approve for any owner**. Slath then shows that this team has
approved in their place.

As with path classes, the files on the default branch count. Bots can’t change
them, and if the branch is protected, changes need the approval of a person
with the Maintain role.

**Settings → Owners** shows you the files and their problems, for example if
somebody has left or a pattern doesn’t match any file. It also lists the
folders without owners, and who has approved changes there in the last 90 days,
as a suggestion. If one of the files contains an error, the parts that it’s for
can’t be merged until it’s corrected. In the API, it’s `GET …/owners`.

### Moving from GitHub

Slath doesn’t use a `CODEOWNERS` file, but it can translate it. On **Settings →
Owners**, choose **Propose owner files**. This opens a merge request with an
`OWNERS.toml`, and its description says what couldn’t be translated, such as
email addresses and people who don’t have an account here.

There are two differences. On GitHub, the last matching line counts, and here
it’s the first, so Slath reverses the order. And on GitHub, one owner is enough
for each file, while Slath asks for an approval for each part.

## Review tiers

With tiers, a rule for a branch can ask for more or less review, depending on
what a change does. You write them under **Review tiers**, one per line, and
the strictest comes first. `standard` stands for what the rule normally asks
for:

```
high: changes dependencies, migration; needs 2 approvals; every file viewed
standard
docs: only docs; at most 200 lines; needs 0 approvals
```

In this example, a migration or a new dependency needs two approvals and
somebody who has marked every file as viewed. A small change to nothing but the
documentation can land without an approval.

Each change of a merge request gets the first tier that fits. If you have a
stack with a change to the documentation and a migration, only the migration
needs two people. The card at the top says which tier applies and why.

You can use these conditions:

| Condition | When it’s true |
|---|---|
| `changes` | One of these facts or path classes applies, for example `changes dependencies, migration` |
| `only` | All files belong to these path classes |
| `by` | It’s from a `person`, a `bot`, a `work_order`, an `outside_contributor`, or a `first_time_contributor` |
| `over 200 lines`, `at most 200 lines` | The number of added and deleted lines |
| `reported` | One of these checks has failed, for example a program that estimates the risk |

The names of the facts are `sensitive_paths`, `outside_scope`, `dependencies`,
`deleted_tests`, `added_binaries`, `mode_changes`, `hidden_characters`,
`secrets`, and `bot_sign_offs`. A tier above `standard` applies if one of its
conditions is true, and a tier below only if all of them are. So if you’re in
doubt, you get more review and not less.

And these are what a tier can ask for:

| Requirement | What it means |
|---|---|
| `needs 2 approvals` | The number of approvals. Every tier except `standard` needs this |
| `every file viewed` | Whoever approves has marked every file as viewed |
| `needs owners` | The [owners](#owners) of each part have approved |
| `checks security by sec-bot` | This check has passed |
| `needs accountable review` | For the work of a bot, [whoever answers for it](reviewing.md#reviewing-a-bots-work) has looked at it |

Be careful with `needs 0 approvals`. This lets changes land that nobody has
read, so only a person can save such a tier, and the list of rules says so. It
never applies to sensitive files, hidden characters, or files outside a work
order. Everything else that the rule asks for still applies.

If a tier names a path class that doesn’t exist, or if two rules for the same
branch have tiers, nothing can be merged until you’ve corrected this. In the
API, a rule has its `tiers`, and `…/mergeability` returns the `tier` of a merge
request and the kind of `review` that it would land with: `independent`,
`accountable`, or `none`.

### Review after landing

If something may land without a review, somebody can still read it later. Slath
keeps a list of these changes, which you find in the list of merge requests
under **View → Review after landing**. It contains what has landed with fewer
approvals than the branch normally needs, because of a tier, because only the
person who answers for a bot has looked at it, or because somebody [works
alone](reviewing.md#working-alone).

On the page of such a merge request, you can do three things:

- **Mark as reviewed**, if it’s fine. Everybody who can approve can do this,
  except the author and whoever has answered for it.
- **Open an issue**, if there’s something left to do.
- **Revert**, if it should go. This opens a merge request that undoes the
  change. If later changes touch the same lines, Slath says which files you
  have to solve by hand.

If nobody looks at it, Slath sends one reminder. In the API, it’s
`GET …/landings?reviewed=false`, and
`POST …/merge-requests/{n}/landings/{landing}/review` or `/revert`.

### Whether the tiers ask for enough

How do you know if a tier is too lax? Slath looks at what becomes of the
changes: whether they were reverted, or whether somebody had to change the same
lines again within 14 days. Under **Settings → Branch protection**, a bar for
each tier shows how the changes of the last 90 days have turned out. If a lot
was reverted or changed again, more review may help. If everything has lasted,
you may need less. You don’t see any numbers about people there.

If you want an agent to estimate the risk of a change, try it out first. Let it
report a status with the state `success` and the name of a tier as its
`description`, and enter the name of this check under **Check that proposes a
tier**, for example `risk by eval-bot`. Slath writes down what it has proposed,
and the page shows how these changes have turned out. The proposal itself
doesn’t change anything, so you can see whether it’s any good before you rely
on it.

In the API, `GET …/landings` contains the `outcome` of each, and
`GET …/landings/outcomes?branch=main&days=30` the numbers.
