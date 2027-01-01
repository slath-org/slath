<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Checks

A check is something that a program finds out about a commit, for example
whether it builds and whether the tests pass. The program reports the result to
Slath as a status. You see it on the merge request, and with a rule for the
branch, you can make sure that nothing lands without it.

[Slath’s own CI](../ci/runs.md) reports its jobs by itself. This guide shows
you how to require checks, and how other programs report theirs.

## Requiring a check

In the [rule for the branch](branch-rules.md), list the names of the checks
under **Required status checks**. A merge request then can’t be merged until
all of them have passed on its latest commit, or in a [merge
queue](merging.md#merge-queue) on the commit that the queue tests.

A status only says that somebody has reported a result. Slath can’t know
whether the test has really run. So think about who may report it:

- `ci/build by ci-bot` only accepts the report of `ci-bot`. Without `by`,
  everybody with write access can report it.
- A status by the author of the merge request never counts, and neither does
  one by their bot. Otherwise, everybody could confirm their own work.
- `skipped` means that the check didn’t have to run. It only counts if the rule
  accepts this. `neutral` means that it has no verdict, and it never counts.

If a status doesn’t count, the merge request says why.

### Checks for one part of a repository

If your repository contains several projects, you don’t want to wait for the
tests of one that hasn’t changed. Write behind `when` what the check is for:

```text
ci/web when web, docs/**
ci/api by ci-bot when api
```

These are the names of [projects](projects.md) or [path
classes](review-rules.md#path-classes), or patterns for paths. If you mean a
folder, write `docs/**`, because a name without a pattern has to be a project
or a path class. The check is then only required if the merge request changes a
file there. If it doesn’t, the merge request says so, and even a failed status
doesn’t matter. If one commit changes a file and a later one undoes this, it
still counts as changed.

Projects and path classes come from the default branch, so a merge request
can’t get rid of a check by changing them. If the rule names one that doesn’t
exist there anymore, the check is always required. The same goes if a second
rule requires the check without `when`. In the API, this is
`status_applies_to`.

## Reporting a status

A program needs a token with the scope `statuses:write` and sends the result
for a commit:

```text
POST /api/v1/repos/{namespace}/{repo}/statuses/{commit}
```

```json
{"state": "success", "context": "ci/build", "target_url": "https://ci.example.org/runs/42"}
```

`context` is the name of the check. `state` is `pending`, `success`, `failure`,
`error`, `skipped`, or `neutral`. If a program reports the same check again,
the latest status counts. `GET …/commits/{commit}/statuses` returns the latest
one of each check.

A status belongs to one commit. If somebody pushes again, the checks have to
run again, too.

### Findings in the review

A linter or a program that reviews code can say which lines it means. Add up to
50 annotations to the status:

```json
{"state": "failure", "context": "lint", "annotations": [
  {"path": "src/lib.rs", "line_start": 12, "line_end": 14, "severity": "warning",
   "category": "maintainability", "message": "This branch is never taken."}
]}
```

They appear as threads next to the lines, with the name of the check. You can
reply to them and resolve them like any other thread. When the program reports
the same check for the same commit again, Slath resolves those that it doesn’t
mention anymore. If they come back, they’re open again, but what you’ve
resolved yourself stays resolved.

Findings are hints. They don’t block a merge, even if the branch requires that
all threads are resolved, because this is up to the status itself. They don’t
send notifications either. When there’s a new revision, the old ones stay with
the old one and are marked as **Stale**, and the next report brings those that
still apply.

These are the keys of an annotation:

| Key | What it contains |
|---|---|
| `path` | A file of the commit |
| `line_start`, `line_end` | The lines, up to 500. Without `line_end`, it’s one line |
| `severity` | `notice`, `warning`, or `failure` |
| `category` | `correctness`, `security`, `tests`, `dependencies`, `scope`, `maintainability`, `docs`, or `other` |
| `message` | A plain text of up to 4 KiB, without Markdown |

If something is wrong with one of them, Slath refuses the whole status and
names the place, such as `annotations[3].line_start`. The administrators of a
server can change the limits (`status_annotations`,
`status_annotation_max_bytes`). Findings that were reported in a fork don’t
appear in the original.

### What a build tool knows

Some build tools know exactly which of their targets a commit affects, even if
the paths don’t show it. They can report this as well:

```json
{"state": "success", "context": "build/affected",
 "affected_targets": ["//web:app", "//web:test"]}
```

An empty list means that nothing is affected, and there can be up to 500
targets (`status_targets`). Slath shows them but doesn’t check them. You can
use them for the [lanes of a merge
queue](merging.md#lanes-for-projects). Which [projects](projects.md) a
change touches, Slath finds out itself, and
[workflows](../ci/runs.md#only-what-a-change-touches) can use that.

## Changes in CI

A merge request can also change what’s checked. If it changes the
[workflows](../ci/features.md) of Slath’s CI, its page shows what this means,
so you don’t have to work it out from the files: which secrets and variables
the jobs read, what their tokens may do, what starts the workflow, and on which
runners it runs. A diagram shows the new, changed, and removed jobs.

Slath reads this from the files, and nothing runs for it. If the new version
contains an error or is too large to compare, the page says so. You can see the
same before you push, with
[`slath ci plan`](../ci/features.md#seeing-what-would-run).
