<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: AGPL-3.0-or-later
-->

# Projects

If a repository contains several things, such as a web front end, an API, and a
few libraries, Slath can show you each of them on its own: its merge requests,
its issues, its releases, and what happened there lately. Slath calls them
projects. A project is a folder of the repository, its root, with a name.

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

Projects are read from the default branch. That's why a merge request can't
move itself into a project or out of one, and it makes no difference whether
people work with Git or jj.

## Projects that Slath finds by itself

If your repository uses workspaces, you don't have to set anything up. Slath
reads their manifests in the root folder of the default branch and makes a
project of each member:

| Workspace | What Slath reads | A member is a folder with |
|---|---|---|
| Cargo | `Cargo.toml`: `[workspace] members`, without `exclude` | `Cargo.toml` |
| pnpm | `pnpm-workspace.yaml`: `packages` (`!` excludes) | `package.json` |
| uv | `pyproject.toml`: `[tool.uv.workspace] members`, without `exclude` | `pyproject.toml` |
| Go | `go.work`: `use` | `go.mod` |

Such a project is named after its folder: `crates/core` becomes `core`, and
`py/my_lib` becomes `my-lib`. The page says where Slath found it, for example
"detected from Cargo.toml". The root folder itself is never a project, and from
`pnpm-workspace.yaml`, Slath only reads a simple list of `packages`.

## The Projects tab

![The Projects tab of acme/storefront: api in services/api, detected from Cargo.toml, with a merge request waiting; ui in packages/ui; and web in apps/web, both detected from pnpm-workspace.yaml, with one merge request ready, one waiting, and an open issue. Each names its owners.](images/projects-light.webp "The Projects tab")

If a repository has projects, you find the tab **Projects** next to its files.
It lists them with their folder, their owners, and their description. A small
bar shows how many merge requests are ready, blocked, or waiting, and next to
it, you see the number of open issues.

The page of a project shows what's going on there:

- the open merge requests that change something in its folder, the ones that
  are ready first, and with **All** the whole list,
- the open issues that name it, and **New issue** to add one,
- the latest commits in its folder, and its README.

## In merge requests

A merge request touches a project if it changes a file in the project's folder
or below. If a file is renamed, both its old and its new place count. You see
under **Facts** which projects a merge request touches, and under **Filters**,
you can narrow the list of merge requests to one of them.

This also saves time, because not everything has to be tested for every change.
A rule for a branch can ask for a check only if a certain project is touched,
with `ci/web when web` ([Checks for one part of a
repository](merge-requests.md#checks-for-one-part-of-a-repository)), and your
CI can [run only what a change
touches](../ci/runs.md#only-what-a-change-touches).

## Watching a project

In a large repository, you may not want to hear about everything. **Watch** on
the page of a project tells you only about merge requests that change something
in its folder and about issues that name it. If you've turned off notifications
for one of them, it stays quiet.

Slath remembers the name of the project. If it disappears, you hear nothing
more, and if a project with this name comes back, you do again.

## In issues

When you open an issue, you can choose the project it's about. The issue then
starts with the project's labels. People with the write role can change the
project later in the column next to the issue, and the list of issues has a
filter for it.

If a project disappears, its issues keep the name. It just isn't a link
anymore, and you can still filter by it.

## Releases of a project

If the projects of a repository have versions of their own, their tags usually
contain the name of the project. On the **Tags** page, the field **Project**
shows only the tags of one project. Slath recognizes `web@1.2.0`, `web/v1.2.0`,
`web-v1.2.0`, and the form that Go uses, with the folder in front
(`apps/web/v1.2.0`). With **Name starts with**, you can narrow the list
further.

If only some people should publish releases of a project, add a rule for its
tags, such as `web@*` ([Rules for tags](branch-rules.md#rules-for-tags)).

## Choosing names yourself: `.slath/projects.toml`

If your repository doesn't use workspaces, or you want other names, add the
file `.slath/projects.toml`:

```toml
detect = ["cargo"]           # workspaces to read: cargo, pnpm, uv, go (default all; [] for none)

[web]
root = "apps/web"
description = "The web front end."
labels = ["frontend"]        # labels a new issue for the project starts with

[engine]
root = "crates/core"         # replaces the project detected for this folder
```

A name has 1 to 40 lowercase letters, digits, and `-`, and starts with a
letter. The `root` is a folder of the repository, which doesn't have to exist
yet. The description is plain text of up to 1 KiB. For `labels`, use labels
that the repository already has; Slath ignores others.

The file has no entry for the owners of a project, because they come from the
[owner files](merge-requests.md#owners) of its folder.

Changes count as soon as they're on the default branch. The file is one of the
[sensitive paths](bots.md#sensitive-paths), so bots can't change it, and a
merge request that does needs a maintainer's approval. A repository can have up
to 500 projects.

## If something is wrong with the file

One mistake doesn't break the rest. Slath leaves out the entry with the mistake
and shows above the list on the **Projects** tab what's wrong. If the file
isn't valid TOML at all, only the projects count that Slath has found by
itself.

These are the usual causes:

- There's a key that Slath doesn't know, or a name or a root that isn't allowed.
- Two projects have the same root. Then the first name in alphabetical order
  counts. If one of them is from the file and Slath has found the other, the
  one from the file counts.
- Slath has found a project whose name another one already has, or whose folder
  makes no valid name. Give it a name in the file.
- The manifest of a workspace can't be read.

Some things are only pointed out and change nothing: a root that doesn't exist
on the default branch yet, a label that the repository doesn't have, and a
project inside the folder of another one. The last one is allowed, and a change
in the inner project touches both.

## For programs

| What you want | Request |
|---|---|
| List the projects, with what's wrong with the file | `GET /api/v1/repos/{ns}/{repo}/projects` |
| Read one, with its commits and open work | `GET /api/v1/repos/{ns}/{repo}/projects/{name}` |
| Watch one, or stop | `PUT /api/v1/repos/{ns}/{repo}/projects/{name}/subscription` with `{"state": "watching"}`, or `DELETE` |
| Filter lists by project | `project=<name>` for merge requests, issues, and `GET /api/v1/repos/{ns}/{repo}/tags`, which also takes `prefix` |
| Set an issue's project | `project` when you open or change it; an empty name removes it |

If you filter merge requests by a name that isn't a project, the API answers
with an error. The facts of a merge request list the projects it touches as
`projects`.
