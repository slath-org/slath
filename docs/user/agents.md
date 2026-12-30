<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Working with AI agents

Slath doesn't run agents or models itself. You bring your own, such as an
assistant that writes code, a job that repairs what a linter complains about,
or a program that updates dependencies. Slath gives them an account of their
own, limits their access to what they need, and shows you what they've done.
The agents propose changes, and people review and merge them.

It doesn't matter if an agent uses Git or jj. This guide shows you how to
start. The others go into the details:

- [Work orders](work-orders.md): how to give a bot a single task with limits,
  and how to see its plan before it writes code.
- [Briefs and context records](briefs.md): what an agent can tell its reviewers
  about a change.
- [Writing an agent](agent-api.md): the requests that save an agent time, and
  what to do when one is refused.
- [Connecting agents over MCP](mcp.md): how to connect Claude Code, Codex, and
  other clients.
- [Running agents as CI jobs](../ci/agents.md): how to run them on your own
  runners without storing a token.

## Try it in a sandbox

If you want to see how this works before you let an agent near your code, start
a small Slath on your own computer. The folder `deploy/compose/agent-sandbox/`
of the source code has everything for it:

```sh
cd deploy/compose/agent-sandbox
docker compose up -d          # Podman: podman compose up -d
docker compose logs seed      # wait for "Slath agent sandbox"
```

You find it at <http://127.0.0.1:3080>, and SSH is on port 2280. **Don't use it
for real work.** The password of its database is the same for everybody,
there's no TLS, and the administrator can sign in without a second factor.

This is what's already there. The files are in the folder `secrets/`:

| What | Name | How to sign in |
| --- | --- | --- |
| An administrator | `ada` | The password in `ada-password` |
| An organization with a repository | `sandbox/playground` | |
| A bot that can write to the repository | `agent` | The token in `bot-token` |
| A bot that only works on [work orders](work-orders.md) | `worker` | The token in `claim-token`, which can only take on orders |
| A token of `ada`, to open issues and delegate them | | `ada-token` |

Tell your agent where the sandbox is, and give it the token of the first bot:

```sh
export SLATH_TOKEN=$(cat secrets/bot-token)
git clone "http://agent:$SLATH_TOKEN@127.0.0.1:3080/sandbox/playground.git"
curl -H "Authorization: Bearer $SLATH_TOKEN" http://127.0.0.1:3080/api/v1/user
```

To see a whole task from the order to the merge request, delegate an issue to
the bot `worker`. [Working on a work order](mcp.md#working-on-a-work-order)
explains how to connect Claude Code, Codex, or another client to it. The
scripts for this are in the folder `agent/` of the sandbox.

If you need more accounts, bots, or repositories, add them to `seed.toml`
([Setting up a server from a file](../admin/bootstrap.md) explains the format)
and run `docker compose up -d` again. This doesn't change what's already there.
You can choose other ports with `SANDBOX_HTTP_PORT` and `SANDBOX_SSH_PORT`. To
start over, run `docker compose down -v` and delete the files in `secrets/`.

## One bot per agent

Don't give an agent your own token. It could then do everything that you can,
and nobody could tell its work from yours. Create a [bot](bots.md) for each
agent instead:

- Everybody sees that a bot has done the work, and which one.
- If the token gets into the wrong hands, not much can happen. It only works
  for the repositories that you've chosen, and expires after 30 days if you
  don't choose another period.
- If one agent causes trouble, you [stop its bot](bots.md#stopping-a-bot), and
  all the others go on working.

If only you use the agent, create the bot under your own account. It can then
never do more than you can. If a team uses it, create it in the team's
organization.

## Least privilege

Give the bot only what it needs for its task. These combinations of a role and
a token's scopes cover most cases:

| The agent | Role | Scopes |
| --- | --- | --- |
| reads code and answers questions | Read | `repo:read` |
| comments on issues and merge requests | Read | `repo:read`, `issues:write`, `mrs:write` |
| reports checks and findings | Write | `repo:read`, `statuses:write` |
| pushes branches, and opens and edits merge requests | Write | `repo:write`, `mrs:write` |
| pushes branches, and opens merge requests only that way | Write | `repo:write` |

The last one works because a push to a branch with a name like `push-…`, or to
`refs/for/<target>`, opens a merge request ([Without naming a
branch](merge-requests.md#without-naming-a-branch)). If you don't want this in
a repository, empty the field **Branches that open a merge request** under
**Settings → General**.

Two things protect you even if an agent does something that it shouldn't:

- With a [rule for a branch](branch-rules.md), bots can't push to it or merge
  into it, and their approvals don't count, unless you allow it. What a bot
  says about its own work never counts as a required check.
- Bots can't change the files that decide what they're allowed to do, such as
  CI workflows, code owners, `.slath/`, `AGENTS.md`, and `CLAUDE.md`. A push
  that does is refused ([Sensitive paths](bots.md#sensitive-paths)), so you
  have to change these files yourself.

## Branches or forks

Most agents can work in your repository. Give the bot the Write role, let it
push to branches of its own, such as `agent/<topic>`, and protect the default
branch so that only people merge.

If you trust an agent less, or if it shouldn't push to your repository at all,
give the bot only the Read role and let it work in a fork
(`POST /api/v1/repos/<ns>/<repo>/forks`). Its merge requests then come from
there. A bot's token only works for the repositories that it was made for, and
the fork doesn't exist yet at this time. So either create another token for the
fork afterwards, or give the bot an SSH key.

## What Slath doesn't do for you

Slath can show you what an agent says about its work, but not whether it's
true. That's why comments and reports by bots are always marked as such. Review
the changes of an agent as you would review anybody else's.
