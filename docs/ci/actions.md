<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Actions on your own server

Workflows can use actions from other repositories. Slath only takes them from
repositories on your own server. Your jobs therefore don't need access to the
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
2. Add it to the server's configuration and restart the server:

   ```toml
   # /etc/slath/slath.toml
   [ci]
   action_sources = ["actions-mirror"]
   ```

3. Copy the actions that your workflows use:

   ```sh
   slath admin actions-mirror sync https://github.com/actions/setup-node
   ```

You don't have to change your workflows for this:
`uses: actions/setup-node@<commit>` now finds `actions-mirror/setup-node`. If
your workflows still name tags instead of commits,
[`slath ci pin`](features.md#pinning-actions) replaces them.

Use the same command to update a mirror. You could run it every night, for
example, so that new versions are already there when you need them. Branches and
tags are updated to match the original, even if they were moved. If the original
has deleted some, the mirror keeps them, because a workflow might still need
them.

A few more things about this command:

- It follows the same rules as
  [an import](../admin/repositories.md#importing-from-another-server) when it
  fetches from another server.
- With `--as other/name`, you can choose a different place for the copy, for
  example if two actions have the same name. You then have to add this place
  under [`[ci.actions]`](#where-slath-looks).
- It only updates repositories that it has created itself for the same address,
  and never touches any others.
- New copies are internal. If you use `--public`, jobs with
  [code from outside](#who-can-use-which) can use them, too.

## Where Slath looks

For `uses: owner/name@<commit>`, Slath looks for the commit in these
repositories and uses the first one that has it:

1. the repository that the configuration names for exactly this action:

   ```toml
   [ci.actions]
   "actions/setup-node" = "tools/node"
   ```

2. `name` in each of the `action_sources`, in their order;
3. `owner/name` on your server.

The commit has to be on a branch or tag of the repository. This is important
because Git gives everybody who can read a repository access to all of its
commits, including those that someone has only proposed in a merge request.
Without this rule, such a commit would look like the work of the repository's
owner.

## Who can use which

It depends on the visibility of an action's repository who can use it:

| The repository is | Jobs with code of people with write access | Jobs with code from outside |
|---|---|---|
| public | yes | yes |
| internal, and in an action source or under `[ci.actions]` | yes | no |
| internal, elsewhere | no | no |
| private | no | no |

Jobs can always use actions from their own repository.

If Slath can't find an action, the job ends before its first step and tells you
which one is missing.

## Actions that set up tools

We've tried these actions in jobs without any network access:

| Action | Version | Finds in the tool folder |
|---|---|---|
| `actions/setup-node@8fccf151e3ba8038c300f83b40c8fd1e94f9c5ce` | v7.2.0 | `node/<version>/x64` |
| `actions/setup-python@6d4fd22b20465ccc0f7354476588e8df7c9ca0e0` | v7.1.0 | `Python/<version>/x64` |
| `actions/setup-go@d8cbb8045d7f43706b9177cceb36c1f91a6644d5` | v7.1.0 | `go/<version>/x64` |
| `actions/setup-java@d1374f8ac74474200d16ef8ecee22c7ae7a51880` | v6.3.0 | `Java_Temurin-Hotspot_jdk/<version>/x64` |

They are written in JavaScript, so the image of the job needs Node.js. If your
image already contains the right version of a tool, as `node:24` does, you don't
need any of these actions.

Each of them looks into the tool folder first and downloads the tool if it isn't
there. You can prepare an image that contains this folder and names it in the
variable `RUNNER_TOOL_CACHE`. Next to each `x64`, there has to be an empty file
`x64.complete`. Without the variable, every job starts with an empty folder.
`actions/setup-dotnet` doesn't use the folder and always downloads.

The `cache` input of these actions doesn't do anything on Slath, and neither
does `Swatinem/rust-cache`, because they need a service from GitHub. Your jobs
still work, but without a cache. Use the built-in
[`actions/cache`](features.md#actionscache) instead. This example is for Rust in
the image `rust`. In other images, Cargo's downloads are usually in `~/.cargo`.

```yaml
- uses: actions/cache@v5
  with:
    path: |
      /usr/local/cargo/registry
      target
    key: rust-${{ hashFiles('**/Cargo.lock') }}
    restore-keys: rust-
```
