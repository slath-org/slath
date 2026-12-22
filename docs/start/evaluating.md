<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Evaluating Slath

Slath is a code forge you run yourself: Git hosting, merge requests with
review, issues, and an API, in one program. It's built for teams where
some people use Git and others use [Jujutsu](https://jj-vcs.github.io/jj/)
(jj): both push with their own tool's commands, without client setup,
and see the same pages. One person with `git push` is as much at home as
a team.

## Is it for you?

Slath may suit you if you want:

- **Review change by change.** A merge request of several commits is a
  [stack](../user/stacks.md): each change has its own versions, diffs
  between them, and approvals that hold while its patch stays the same,
  whether it was rebased with Git or jj.
- **A forge that's small to run.** A small installation is Slath,
  PostgreSQL, Git, and OpenSSH. It loads nothing from other sites and
  serves its own documentation at `/-/docs/`.
- **Agents you can check.** [Bots and work orders](../user/agents.md)
  give AI agents limited, revocable access, and merge requests keep what
  an agent claims apart from what Slath saw.
- **Monorepos.** [Projects](../user/projects.md) split a large
  repository into parts with their own owners and required checks.

What it doesn't do yet:

- **CI.** Slath shows the statuses and annotations other systems report
  and can require them before a merge, but runs no jobs itself yet. That
  comes with the next release; [how it compares](../ci/comparison.md)
  tells what to expect.
- **Stable interfaces.** Releases since 0.3 update in place, but before
  1.0 a minor release may still change the API or configuration; read
  the changelog before updating.

## Try it in a sandbox

The agent sandbox starts a throwaway Slath on your computer with Docker
or Podman, with an administrator, an organization, and a repository. It
isn't for production: its database password is fixed and it has no TLS.
It's in `deploy/compose/agent-sandbox/` of the repository and in each
release's `slath-compose-<version>.tar.gz`.

```sh
cd deploy/compose/agent-sandbox
docker compose up -d          # Podman: podman compose up -d
docker compose logs seed      # wait for "Slath agent sandbox"
```

Open <http://127.0.0.1:3080> and sign in as `ada` with the password in
`secrets/ada-password`. Things to try:

1. Create a repository of your own and push to it with Git or jj; the
   repository's empty page shows the commands for both.
2. Push a branch with two or three commits and open a merge request
   from it ([Opening a merge request](../user/merge-requests.md#opening-a-merge-request)).
3. Change the first commit, push again, and see which changes are new
   in the second revision ([Stacks](../user/stacks.md)).
4. Review it change by change and merge it.
5. Point an agent at the sandbox's bots
   ([Try it in a sandbox](../user/agents.md#try-it-in-a-sandbox) lists
   their tokens).

`docker compose down -v` removes the sandbox and its data.

## Next

When you're ready to run it for real, [install it](../admin/install.md)
with Docker Compose or on a Linux host with systemd.
