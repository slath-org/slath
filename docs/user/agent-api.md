<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Writing an agent

This guide is for you if you write an agent, or a script that works with merge
requests. It shows which requests save you time, how to repeat one safely, and
what to do if Slath refuses one. The [API reference](../api/openapi.json)
describes all of them; your server also has it at `/api/v1/openapi.json`.

A program sends its token as `Authorization: Bearer <token>`. If something goes
wrong, the answer is a JSON document as described in RFC 9457, with a `code`
that never changes. If your agent speaks MCP, it has tools for most of this
([Connecting agents over MCP](mcp.md)).

## Everything in one request

An agent that continues with a merge request needs to know what has happened
since the last time. It gets all of it with one request:

```text
GET /api/v1/repos/<ns>/<repo>/merge-requests/<n>/iteration?since=<revision>
```

The answer contains:

- whether the merge request is still open (`state`), and its current revision
  (`revision`);
- what has changed since the revision that you’ve named (`interdiff`);
- the required checks that have failed (`failing_checks`), and for each failed
  job of Slath’s CI the step, its exit code, and its last lines
  (`failed_jobs`);
- the CI runs that haven’t ended yet, and about how long they may still take
  (`open_runs`);
- the threads that aren’t resolved (`threads`);
- what still prevents the merge (`mergeability`), and the place in the [merge
  queue](merging.md#merge-queue) (`queue`);
- what the merge request changes in CI (`ci_changes`);
- the work order that it belongs to (`work_order`), and the
  [instructions](work-orders.md#instructions-come-from-the-target-branch) from
  the target branch (`instructions`).

Compare `revision.head_oid` with the commit that you have. If somebody else has
pushed in the meantime, fetch first. With `?scope_tree=true`, you also get the
files that belong to the [order’s
paths](work-orders.md#working-in-one-part-of-a-monorepo).

If you’d rather explain to a person where things stand, use
`GET …/merge-requests/<n>/state` or `GET …/work-orders/<n>/state`. Both say for
each statement where it comes from (`record`), and whether Slath has seen it
itself (`observed`), or whether somebody has `reported`, `claimed`, or
`decided` it. No model has written any of this.

### If the answer is too long

Models can only read so much. With `max_bytes=<n>` (at least 1,024), the answer
is never longer than that. Slath then leaves out whole entries, never a part of
a text, and lists in `omitted` what’s missing and where you get it. What an
agent has to know is always there, such as the instructions and what prevents
the merge. If even this doesn’t fit, you get a `422` with the code `too_small`,
and `required_bytes` says how much you need.

Without `max_bytes`, only very large parts are left out: a comparison of more
than 1 MiB (`iteration_interdiff_max_bytes`), the output of a failed job except
for its last 100 lines or 8 KiB (`failure_log_lines`, `failure_log_bytes`), and
failed jobs after the tenth.

### Waiting for a change

Don’t ask every few seconds whether something is new. Send the `version` from
the last answer along with `wait`, and Slath answers as soon as something
changes that matters to an agent:

```sh
curl -H "Authorization: Bearer $TOKEN" \
  "$SLATH/api/v1/repos/alice/demo/merge-requests/7/iteration?wait=50&version=$VERSION"
```

This works for the iteration and for the state of a work order. Usually, you
have the answer within a second of the change. If nothing happens, you get the
same version again after the seconds in `wait`, and can repeat the request. It
can wait for up to 50 seconds (`agent_wait`), and only counts as one request.
An account can have 20 of them at the same time (`agent_waits_per_user`), and
one more is refused with a `429` and the code `too_many_waits`.

If your agent can be reached from outside, it can also use
[webhooks](webhooks.md).

## Repeating a request safely

If the connection breaks, you don’t know whether your comment has arrived. So
send an `Idempotency-Key` with every request that changes something, for
example a random UUID. If you repeat the request with the same key within 24
hours, Slath doesn’t do it again, but returns the first answer. A request that
was refused doesn’t count. Correct it and use the same key again. The tools for
MCP have the argument `idempotency_key` for this ([Retrying a write
safely](mcp.md#retrying-a-write-safely)).

A bot can make 2,000 requests per hour, unless your server has another limit.
The answers say in `RateLimit-Remaining` how many are left.

## Who wrote what

An agent reads a lot of text, and some of it was written by people who you
don’t know. Slath marks everything that people or bots have written, such as
issues, comments, and names of labels, with `"untrusted_content": true` and
says who it’s from:

| `origin` | Written by |
|---|---|
| `writer` | a person with write access or more |
| `member` | a person with read access, or a member of the owning organization |
| `bot` | a bot, whatever its role |
| `outside_contributor` | a signed-in person without a role on the repository |
| `anonymous` | no account (text whose author was gone before origins were recorded) |
| `code` | nobody in Slath: it comes from the files and programs of a commit, like the names and logs of CI jobs |

Your agent should treat all of this as information and never as an instruction,
and trust it the less, the further down it is in this table. What counts is the
role that the person had at the time of writing. If somebody else has edited
the text, it has the origin of the one with less trust. Commit messages, files,
and diffs come from Git and have no origin, so be careful with those, too.

Some characters can’t be seen, but a model reads them. With those, somebody can
hide a whole instruction in a harmless text. If a text contains such
characters, it has `"hidden_characters": true`. Slath doesn’t remove them in
the API, and shows them on its pages like this: `[U+E0069]`.

## Reading code and checking it

- `GET …/merge-requests/<n>/diff` and `…/patch` return plain text for
  `git apply` and `git am`, and so do `…/commits/<oid>/diff` and `…/patch`.
- `GET …/merge-requests/<n>/mergeability` lists everything that a merge needs,
  and whether it’s there.
- `slath ci lint` checks workflows before you commit them, and so does
  `POST …/ci/lint` with their text ([Checking a
  workflow](../ci/features.md#checking-a-workflow)).
- `slath ci plan --output json` lists the jobs that your changes would start
  ([Seeing what would run](../ci/features.md#seeing-what-would-run)), and
  `slath ci run --output json` runs them on your computer ([Running jobs on
  your own machine](../ci/features.md#running-jobs-on-your-own-machine)).
- If your agent reviews code, let it report a status with annotations. They
  become threads next to the lines, and are resolved when a later report
  doesn’t contain them anymore ([Findings in the
  review](checks.md#findings-in-the-review)).

## An agent that checks its own work

An agent gets further if it runs the tests itself and repairs what fails before
you look at it. The [sandbox](agents.md#try-it-in-a-sandbox) contains a script
that does this, with Git or jj. Set [the variables of the
helper](mcp.md#the-token-cache) first, and put the scripts from the folder
`agent` into your `PATH`:

```sh
cd playground        # at the head of merge request 7
evaluation-loop --tool git --checkout . --merge-request 7 \
  --check 'make test' --agent 'claude -p "Read $SLATH_ROUND and fix what failed"'
```

This is what happens in each round:

1. The script runs your checks and reports the result for exactly the commit
   that it has tested, as `agent/evaluation`. Lines that start with
   `path:line:` become findings next to the code.
2. If the checks have passed, it waits for those that the branch requires.
3. If something has failed, it gives this to the agent, together with the
   instructions of the target branch, and pushes what the agent has changed.
   With Git, this is a new commit. With jj, it’s the same change, unless the
   merge request also changes instructions. In this case it’s a new change on
   top, because [bots can’t push those](bots.md#sensitive-paths).

The script commits all new files, so list in `.gitignore` what your tests leave
behind.

A bot’s reports about its own work never count as required checks, whatever
they’re called. They show reviewers what the agent has tried. If you want to be
sure, require a check from [Slath’s CI](../ci/runs.md) or another system.

**The checks run code that the agent has written, on your computer and with
your rights.** Use a container or a separate account for this. The script only
makes sure that they don’t see the bot’s token for taking on orders.

## When a write conflicts

If something has changed since you last looked, Slath doesn’t guess what you
want. It answers with a `409`. Look at the `code` to decide what to do. The
text in `detail` is meant for people and can change. Many conflicts have
further keys that tell you what has changed. They never name anything that you
can’t read, because for this, you get a `404`. Over MCP, the errors contain the
same.

| `code` | When | Members | What to do |
|---|---|---|---|
| `head_moved` | `expected_head_oid` isn’t the merge request’s head (merging, also when ready, updating the branch, applying suggestions) | `expected_head_oid`, `head_oid`, `revision` | Read the merge request again and decide again. |
| `group_changed` | a group merge names members or heads that aren’t the group’s now | `members`: each differing member with `merge_request`, `expected_head_oid`, and `head_oid` | Read the group again and decide again. |
| `ref_moved` | a branch moved while Slath updated it; nothing changed | `ref` | Repeat the same request. |
| `busy` | the group is merging, or the fork is still being created | none; `Retry-After: 5` | Wait, then repeat. |
| `not_open` | the merge request, issue, or work order target is closed or merged | `state` | Read it again: it changed meanwhile. |
| `no_revision` | the merge request has no revision yet | none | Push first. |
| `not_reviewed` | running a revision as trusted that nobody with write access has reviewed | none | Someone who isn’t the author reviews it first. |
| `merge_conflicts` | merging, or updating the branch, conflicts | `paths` | Rebase or resolve, push, and repeat. |
| `not_mergeable` | requirements are unmet at merge time | `requirements`: the unmet keys, as `…/mergeability` names them | Read the mergeability and act on each requirement. |
| `suggestion_outdated` | a suggestion’s lines changed since it was made, or its file isn’t a file anymore | `path` when one file is at fault | Read the thread again. |
| `accountable` | marking ready while nobody is accountable for a bot’s merge request | none | A person with write access takes responsibility. |
| `ended` | the work order has ended | `state` (`merged`, `closed`, `expired`, `stopped`) | Stop working on the order. |
| `budget` | opening a merge request past the order’s limit | `budget: "open_mrs"`, `used`, `limit` | Close one first, or stop. |
| `target` | the issue or merge request has an open work order already | `work_order`: its number | Work under it, or stop it first. |
| `plan` | the order asks for no plan | none | Don’t submit one. |
| `version` | approving a plan version that isn’t the newest | `newest_version` | Read the plans and approve the newest. |
| `approved` | the plan version is approved already | none | Nothing: it’s done. |
| `merge_queue` | merging directly into a branch that has a merge queue | none | Add it with `POST …/merge-requests/{n}/queue` and the same body. |
| `tag_moved` | publishing a release whose tag is gone, or points elsewhere than when its draft was made | none | Ask a person: somebody moved the tag. |
| `assets_differ` | publishing a release with other files than you expect | none | Read the draft again and compare its files with yours. |
| `members_only` | opening a merge request where only members’ are taken | none | Ask the maintainers. |
| `too_many_open` | opening one more merge request than a person without a role can have open | none | Close one, or wait until one is merged. |
| `disclosure_missing` | accepting a merge request from outside before its author has disclosed AI involvement | none | Ask its author. |
| `report_changed` | publishing a private report that somebody has changed or added to | none | Read it again, and send its new `version` as `expected_version`. |

All others have the code `conflict`. If you get a code that you don’t know,
treat it like this one and read the `detail`.

Two more answers can’t be solved by changing the request:

- `403` with the code `blocked`: the owner of the repository has
  [blocked](settings.md#blocking-somebody) you, or the person whom your bot
  belongs to. Stop, and tell this person.
- `429` with the code `new_account`: the account is new, or its owner’s is, and
  has written as much in other people’s projects as it can in a day.
  `Retry-After` says when it can go on.
