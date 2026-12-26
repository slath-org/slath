<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Actions on your own server

A workflow can use actions of other repositories. Slath takes them only
from repositories on your own server, so jobs work without access to the
internet, and nobody elsewhere can change or remove what they run.

> Running workflows comes with the next release. This page describes that
> release.

## How a job gets an action

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"curve": "basis", "wrappingWidth": 400, "nodeSpacing": 22, "rankSpacing": 36, "padding": 12}}}%%
flowchart LR
    accTitle: How a job gets an action
    accDescr: An administrator copies the action's repository from GitHub or another server to a mirror on your Slath. A workflow names the action as on GitHub, with the full hash of a commit. The runner asks Slath, which finds the commit in the mirror, and fetches it from there.
    classDef client fill:#6F8F7F14,stroke:#6F8F7F,stroke-width:1.5px,rx:10,ry:10;
    classDef server fill:#4A5E55,stroke:#6F8F7F,stroke-width:1.5px,color:#FFFFFF,rx:10,ry:10;

    Origin("GitHub<br/>actions/setup-node"):::client
    Mirror("Mirror on your Slath<br/>actions-mirror/setup-node"):::server
    Runner("Runner<br/>uses: actions/setup-node@…"):::client

    Origin -->|an administrator copies it| Mirror
    Mirror -->|the job gets the commit| Runner

    linkStyle default stroke:#6F8F7F,stroke-width:1.5px
```

## Setting it up

1. Create an organization for the mirrors, for example `actions-mirror`.
2. Name it in the server's configuration, and restart the server:

   ```toml
   # /etc/slath/slath.toml
   [ci]
   action_sources = ["actions-mirror"]
   ```

3. Copy what your workflows use:

   ```sh
   slath admin actions-mirror sync https://github.com/actions/setup-node
   ```

Workflows stay as they are: `uses: actions/setup-node@<commit>` now finds
`actions-mirror/setup-node`. [`slath ci pin`](features.md#pinning-actions)
writes the commits into them.

The same command brings a mirror up to date. Run it every night, for
example, to have new versions there when you want to use them. Branches and
tags follow the original, also if they were moved. Those that are gone
there stay in the mirror, since a workflow may still need them.

- It fetches under the same rules as
  [an import](../admin/repositories.md#importing-from-another-server).
- `--as other/name` puts the copy somewhere else, for example if two
  actions have the same name. Say under [`[ci.actions]`](#where-slath-looks)
  where it is.
- The command never touches a repository that it hasn't made itself for the
  same address.
- New copies are internal. With `--public`, jobs with
  [code from outside](#who-can-use-which) can use them, too.

## Where Slath looks

For `uses: owner/name@<commit>`, the first of these repositories counts
that has the commit:

1. the one that the configuration names for exactly this action:

   ```toml
   [ci.actions]
   "actions/setup-node" = "tools/node"
   ```

2. `name` in each of the `action_sources`, in their order;
3. `owner/name` itself, on your server.

The commit has to be on a branch or tag. Git gives everybody who can read a
repository any commit in it, also one that somebody has only proposed in a
merge request. Under the name of the repository, it would look like its
owner's work.

## Who can use which

| The repository is | Jobs with code of people who can write | Jobs with code from outside |
|---|---|---|
| public | yes | yes |
| internal, and in an action source or under `[ci.actions]` | yes | no |
| internal, elsewhere | no | no |
| private | no | no |

A job can always use what's in its own repository.

If an action isn't found, the job ends before its first step and names it.
