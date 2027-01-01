<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Evaluating Slath

Slath is a code forge that you run yourself. It combines Git hosting, merge
requests with code review, issues, and an API in a single program. It’s made for
teams where some people use Git and others use
[Jujutsu](https://jj-vcs.github.io/jj/) (jj). Everyone pushes with the normal
commands of their own tool, nobody has to set up anything on their computer, and
all of them see the same pages. Slath also works well if you’re on your own and
just want to use `git push`.

## Is it for you?

Slath could be a good choice if one of these matters to you:

- You want to review change by change. If a merge request has several commits,
  Slath treats it as a [stack](../user/stacks.md). Each change has its own
  versions, and you can compare them with each other. An approval stays valid as
  long as the patch of the change stays the same, no matter whether someone has
  rebased it with Git or jj.
- You want a forge that’s easy to run. A small installation only needs Slath,
  PostgreSQL, Git, and OpenSSH. Its pages don’t load fonts, scripts, or
  anything else from other sites, and it comes with its own documentation at
  `/-/docs/`.
- You want to be able to check the work of AI agents. With [bots and work
  orders](../user/agents.md), you give them limited access that you can take
  back at any time. Merge requests also keep what an agent claims separate from
  what Slath has seen itself.
- You want CI that runs on your own machines and uses workflows you may already
  know. [Slath’s CI](../ci/runs.md) reads the syntax of GitHub Actions, and its
  [runner](../ci/runner-setup.md) works on Linux and on Macs.
- You work with a monorepo. [Projects](../user/projects.md) divide a large
  repository into parts with their own owners and required checks.

There are also some things that Slath can’t do yet:

- Its CI is new, and it doesn’t run jobs on Windows yet. The page on [how it
  compares](../ci/comparison.md) to other systems says what else is missing. If
  you’d like to keep your current CI, Slath shows its statuses and annotations,
  and you can require them before a merge.
- Its interfaces aren’t stable yet. You can update every release since 0.3 in
  place, but before 1.0, a minor release may still change the API or the
  configuration. Please read the changelog before you update.

## Try it in a sandbox

The agent sandbox starts a temporary Slath on your computer with Docker or
Podman. It already contains an administrator, an organization, and a
repository. Please don’t use it in production, because its database password is
always the same and it doesn’t use TLS. You’ll find it in
`deploy/compose/agent-sandbox/` in the repository, and in
`compose/agent-sandbox/` in the `slath-compose-<version>.tar.gz` of each
release.

```sh
cd deploy/compose/agent-sandbox
docker compose up -d          # Podman: podman compose up -d
docker compose logs seed      # wait for "Slath agent sandbox"
```

Open <http://127.0.0.1:3080> and sign in as `ada`. The password is in
`secrets/ada-password`. Here are some things you can try:

1. Create a repository of your own and push something to it with Git or jj. The
   page of the empty repository shows you the commands for both.
2. Push a branch with two or three commits and [open a merge
   request](../user/merge-requests.md#opening-a-merge-request) from it.
3. Change the first commit, push again, and find out which changes are new in
   the second revision. The guide on [stacks](../user/stacks.md) explains how
   this works.
4. Review the merge request change by change, and merge it.
5. Try CI, which is already switched on here. Under **Settings → CI → Add a
   runner**, your repository shows you the command that connects [a
   runner](../ci/runner-setup.md) on your computer to it. After that, push a
   [workflow](../ci/features.md).
6. Let an agent work with the bots of the sandbox. You can read where their
   tokens are under [Try it in a
   sandbox](../user/agents.md#try-it-in-a-sandbox).

If you want to remove the sandbox and its data, run `docker compose down -v`.

## Next

When you’re ready to use Slath for real, [install it](../admin/install.md) with
Docker Compose, or on a Linux machine with systemd.
