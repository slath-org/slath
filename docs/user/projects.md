<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: AGPL-3.0-or-later
-->

# Projects

A repository can hold several projects: a web front end, an API, a few
libraries. In Slath a project is a named folder of the repository, its
**root**. Projects come from the default branch, like
[path classes](merge-requests.md#path-classes) and
[owner files](merge-requests.md#owners), so a merge request can't move
itself into or out of a project, and merge requests made with Git, with
jj, or with both see the same projects.

```mermaid
flowchart TD
    accTitle: Where projects come from and what uses them
    accDescr: The default branch's workspace manifests and its .slath/projects.toml define the projects, each a name and a root folder. Merge requests touch a project when they change a file in its root, issues name one, required checks can apply only when a project is touched, and tags such as web@1.2.0 are a project's releases.
    Branch["Default branch"]
    Manifests["Workspace manifests<br/>detected"]
    File[".slath/projects.toml<br/>named"]
    Projects["Projects<br/>a name and a root folder"]
    MRs["Merge requests"]
    Issues["Issues"]
    Checks["Required checks"]
    Tags["Tags"]
    Branch --> Manifests
    Branch --> File
    Manifests --> Projects
    File --> Projects
    Projects -->|"a file in the root"| MRs
    Projects -->|"name one"| Issues
    Projects -->|"ci/web when web"| Checks
    Projects -->|"web@1.2.0"| Tags
```

## Without setup: workspaces

A workspace repository gets its projects without any file. Slath reads
the workspace manifests in the default branch's root folder and makes a
project of each member folder:

| Workspace | Read from | A member is a folder with |
|---|---|---|
| Cargo | `Cargo.toml`: `[workspace] members`, without `exclude` | `Cargo.toml` |
| pnpm | `pnpm-workspace.yaml`: `packages` (`!` excludes) | `package.json` |
| uv | `pyproject.toml`: `[tool.uv.workspace] members`, without `exclude` | `pyproject.toml` |
| Go | `go.work`: `use` | `go.mod` |

A detected project is named after its folder, in lowercase, with
characters other than letters, digits, and `-` as `-`: `crates/core`
becomes `core`, `py/my_lib` becomes `my-lib`. It's labeled with where it
was detected from ("detected from Cargo.toml"). The repository's root
folder is never a project. From `pnpm-workspace.yaml`, only a plain list
of `packages` is read.

## The Projects tab

![The Projects tab of acme/storefront: api in services/api, detected from Cargo.toml, with a merge request waiting; ui in packages/ui; and web in apps/web, both detected from pnpm-workspace.yaml, with one merge request ready, one waiting, and an open issue. Each names its owners.](images/projects-light.webp "The Projects tab")

A repository with projects has a **Projects** tab next to its files. It
lists each project with its folder, where it was detected from, its
owners, and its description, and above them what's wrong with the file
(see below). A project with open work also shows a small bar of its open
merge requests by readiness and how many open issues name it. A
project's page shows the same and what's open in the
project:

- its open merge requests, those whose current revision changes a file
  in its folder: a bar shows at a glance how many are ready, blocking,
  or waiting, and below it the first ten, ready ones first (**All N**
  opens the merge request list filtered by the project);
- its open issues, those that name it, with **New issue**, which starts
  an issue with the project chosen;
- the newest commits of the default branch in its folder (**All
  commits** for the rest), and the README of its folder.

## In merge requests

A changed file touches a project when it's in the project's folder or
below, ignoring letter case; a renamed file touches by its old and its
new path. The **Facts** panel of a merge request and of each change says
which projects it touches ("Projects: engine (1 file)"), each linking to
its page, and the facts API has them as `projects`. Projects come from
the default branch, so a merge request that edits
`.slath/projects.toml` is still read with the default branch's projects.

The merge request list's **Filters** have a **Project** field in a
repository with projects: it shows the merge requests whose current
revision changes a file in the project's folder, as the default branch
defines the project now. The API takes the same as `project=<name>` on
`GET …/merge-requests`; a name that isn't a project is an error there,
and in the list a notice says so.

Branch protection can require a check only for merge requests that touch a
project: `ci/web when web` in its **Required status checks** (see [Checks for
one part of a
repository](merge-requests.md#checks-for-one-part-of-a-repository)). CI
workflows can [run only what a change
touches](../ci/runs.md#only-what-a-change-touches).

## Watching a project

**Watch** on a project's page notifies you, as watching the repository
would, of merge requests whose current revision changes a file in the
project's folder and of issues that name the project; **Unwatch**
ends it. Ignoring the repository or a thread still wins, and you hear
only of what you can read. A watch is kept by the project's name: when
the project goes away it notifies of nothing, and it applies again if a
project of that name comes back. The API has the same as
`PUT /api/v1/repos/{ns}/{repo}/projects/{name}/subscription` with
`{"state": "watching"}`, and `DELETE` to stop.

## In issues

An issue can name one project. Choose it under **Project** when you open
the issue; the issue then starts with the labels the project names in
`.slath/projects.toml`. Those who may set an issue's milestone can change
or remove its project in the issue's sidebar, and the timeline records
each change. The issue list's **Filters** have a **Project** field in a
repository with projects, and the API takes `project` when opening,
editing (an empty name removes it), and listing issues.

An issue keeps its project's name when the project goes away later: the
sidebar then shows the name without a link, and the list still finds the
issue by it.

## Releases: tags

Each project's releases are usually tags named after it. The **Tags**
page's **Project** field, shown in a repository with projects, lists a
project's tags: those named `web@1.2.0`, `web/v1.2.0`, `web-v1.2.0`, or,
as Go does, after its root (`apps/web/v1.2.0`). **Name starts with**
narrows the list further. The API takes the same as `project` and
`prefix` (`GET /api/v1/repos/{ns}/{repo}/tags?project=web`).

To decide who may publish a project's releases, and to keep published
ones from moving, repository administrators add a tag rule for its tags,
such as `web@*` (see [Rules for tags](branch-rules.md#rules-for-tags)).

## Naming projects: `.slath/projects.toml`

To name a project, describe it, or leave detection out, add
`.slath/projects.toml` to the default branch:

```toml
detect = ["cargo"]           # workspaces to read: cargo, pnpm, uv, go (default all; [] for none)

[web]
root = "apps/web"
description = "The web front end."
labels = ["frontend"]        # labels a new issue for the project starts with

[engine]
root = "crates/core"         # replaces the project detected for this folder
```

Names have 1 to 40 lowercase letters, digits, and `-`, and start with a
letter. `root` is a folder from the repository's root, such as
`apps/web`; it doesn't have to exist yet. The description is plain text
of at most 1 KiB. Labels must be labels of the repository; others are
left out. A project's **owners** are the owners of its root folder in the
[owner files](merge-requests.md#owners), so the file has no owners of
its own. The file is under `.slath/`, so it's a sensitive path: bots
can't change it, and a change to it needs a maintainer's approval.

A repository has at most 500 projects, from the file and detected
workspaces together; past that, the problems with the file say so and
the rest don't apply. A file change takes effect when it reaches the
default branch.

## What's wrong with the file

Slath reports every entry it can't use, and an entry with an error
doesn't apply while the others do:

- the file isn't TOML (then only detected projects apply), a key Slath
  doesn't know, a bad name, or a bad root;
- two projects with the same root: the one whose name sorts later
  doesn't apply, and a detected one gives way to the file's;
- a detected name that another project has, or a folder whose name makes
  no valid one: name it in the file;
- a workspace manifest that doesn't parse.

Notices change nothing: a root that isn't a folder on the default branch
yet, an unknown label, and **nested roots**. A project inside another
one's root is allowed; a change there touches both.

The Projects tab shows the errors and notices above the list. The API
lists the projects with them, `GET /api/v1/repos/{ns}/{repo}/projects`,
and shows one project with its newest commits and its open merge
requests (counted by readiness) and issues,
`GET /api/v1/repos/{ns}/{repo}/projects/{name}`. Anyone who can read the
repository can read them.
