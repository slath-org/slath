<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Bots

A program that pushes, comments, or reports checks should have an account of
its own, so that everybody can see what it has done and nobody mistakes its
work for yours. In Slath, such an account is a bot. It can be a CI system, a
script that makes releases, or an AI agent. It belongs to a person or an
organization, and it can only do what its owner allows.

If you want to work with agents, read this guide first and then [Working with
AI agents](agents.md).

## Creating a bot

You create a bot of your own under **Settings → Bots**. For an organization,
its owners do this on the **Bots** page of the organization. A bot’s name
follows the same rules as a username and can’t be the name of anybody or
anything else.

Every bot has a page (`/-/bots/<name>`), where you manage its tokens and keys,
its picture, and its display name. Only you can open it, or for the bot of an
organization, the owners.

Programs create bots with a token that has the scope `user:write`:

```sh
# A bot of your own
curl -X POST https://git.example.org/api/v1/user/bots \
  -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/json" \
  -d '{"username": "alice-ci", "display_name": "Alice'\''s CI"}'

# A bot of the organization acme (organization owners)
curl -X POST https://git.example.org/api/v1/orgs/acme/bots \
  -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/json" \
  -d '{"username": "acme-release"}'
```

`GET /api/v1/user/bots`, `GET /api/v1/orgs/{org}/bots`, and
`GET /api/v1/bots/{name}` return the bots that you manage. You don’t find other
people’s bots there.

## Giving it access

A new bot can’t do anything yet. It needs two things: a role in the repository
and a way to sign in.

The role works like that of a person. Add the bot as a collaborator under
**Settings → Access** of the repository, or to a team. A bot of yours can never
do more than you can. If you give it the Maintain role somewhere but can only
read there yourself, it can also only read. What you can’t see doesn’t exist
for your bot. For the bot of an organization, only its own roles count, because
the owners decide about them anyway.

What a bot creates under its own name, such as a fork, belongs to you as well.

### Tokens

A bot signs in with a token that starts with `slath_bot_`. You create it on the
bot’s page under **Tokens**, after you’ve entered your password again. Slath
shows it only once. Such a token is more limited than your own:

- You name 1 to 50 repositories, and it works only there. Choose just the ones
  that the bot needs.
- You choose its scopes: `repo:read`, `repo:write`, `issues:write`,
  `mrs:write`, `statuses:write`, `user:read`, `reports:write` for [private
  reports](private-reports.md), and `work_orders:claim` to take on [work
  orders](work-orders.md). There’s no `user:write`
  or `admin`, so a bot can’t give itself new tokens or keys.
- It expires after 30 days, unless you choose another period of up to 90 days.
  The administrators of the server can [change
  both](../admin/accounts.md#bots).

The role and the token limit each other. A token never gives a bot more than
its role, and the role is of no use without a token for this repository.

Administrators can also create a bot and its token on the server:

```sh
slath admin create-bot --owner alice --name alice-ci \
  --token-scopes repo:write,mrs:write,statuses:write --repo alice/app
```

Repeat `--repo` for several repositories. `--token-days` sets how long the
token is valid, and `--output json` prints the result in a form that scripts
can read.

You can’t create tokens through the API, so nobody can make new ones with a
stolen token. `GET /api/v1/bots/{name}/tokens` lists them without their
secrets, and `DELETE /api/v1/bots/{name}/tokens/{id}` revokes one.

### SSH keys

If the bot uses Git over SSH, give it a key pair of its own. Add the public key
under **SSH keys** on its page, or with a request:

```sh
curl -X POST https://git.example.org/api/v1/bots/alice-ci/keys \
  -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/json" \
  -d "{\"title\": \"ci runner\", \"key\": \"$(cat ci.pub)\"}"
```

`GET /api/v1/bots/{name}/keys` lists the keys, and
`DELETE /api/v1/bots/{name}/keys/{id}` removes one.

### CI workflows

An agent that runs as a job in Slath’s own CI doesn’t need a token that you
store somewhere. Under **CI workflows** on the bot’s page, you name the
repository and the workflow file, and jobs of this workflow can then act as the
bot ([Running agents as CI jobs](../ci/agents.md)).

### If you are suspended

If an administrator of the server suspends you, your bots are suspended as
well, and they come back when you do. A bot that was suspended on its own stays
suspended.

## Guardrails on protected branches

A [rule for a branch](branch-rules.md) also protects it from bots:

- An approval by a bot doesn’t count, unless you turn on **Count approvals by
  bots** (`bots_count_as_approvers`). Even then, a bot can’t approve what its
  owner has written. The checks it reports don’t count for its owner’s merge
  requests either, unless the rule has **Only one maintainer** turned on and
  names the bot for the check.
- A bot can’t push to the branch or merge into it, whatever its role is, unless
  the rule names it under **Bots that may merge and push**
  (`bot_merge_allowlist`). If several rules match the branch, all of them have
  to name it.

## Sensitive paths

Some files decide what runs, who reviews, which secrets are allowed, or what
agents are told. If a bot could change them, it could remove the limits that
you’ve set for it. That’s why bots can’t change these files on any branch:

- CI workflows: `.slath/workflows/`, `.github/workflows/`, `.gitea/workflows/`,
  and `.forgejo/workflows/`.
- Everything else in `.slath/`, such as `.slath/secret-scan.toml`, which says
  what the search for secrets ignores.
- Owner files: `OWNERS.toml` in any folder, and `CODEOWNERS`,
  `.github/CODEOWNERS`, `.gitea/CODEOWNERS`, and `docs/CODEOWNERS`.
- Instructions for agents: `AGENTS.md`, `AGENT.md`, `CLAUDE.md`, and
  `GEMINI.md` in any folder, `.github/copilot-instructions.md`,
  `.github/instructions/`, `.cursorrules`, `.cursor/rules/`, `.windsurfrules`,
  `.clinerules`, and `REVIEW.md`.
- Settings of agents and editors, because they can start programs on the
  computer of whoever opens the project, for example hooks, MCP servers, tasks,
  and skills with scripts. In any folder, these are `.claude/`, `.codex/`,
  `.cursor/`, `.gemini/`, `.windsurf/`, `.clinerules/`, `.opencode/`, `.kiro/`,
  `.junie/`, `.agents/`, `.vscode/`, `.zed/`, `.devcontainer/`, and the files
  `.mcp.json`, `opencode.json`, `opencode.jsonc`, `SKILL.md`,
  `.devcontainer.json`, and `*.code-workspace`. In `.github/`, they’re
  `agents/`, `copilot/`, `extensions/`, `hooks/`, `prompts/`, `skills/`,
  `mcp.json`, and `lsp.json`.

A hook can start a script that’s somewhere else in the repository. Slath can’t
know that, so add the folders of such scripts yourself. You do this under
**Settings → Branch protection → Sensitive paths**, with one pattern per line,
such as `deploy/**` or `Makefile`. `**` stands for any path, `*` for anything
within a name, and `?` for one character. Programs use
`PUT /api/v1/repos/{ns}/{repo}/sensitive-paths` with `{"paths": [...]}`. Your
paths are added to the built-in ones and to those the server’s administrators
have set, and nobody can remove these two. Everybody who can read the
repository can see the whole list, there or with `GET …/sensitive-paths`.

If a bot pushes a commit that creates, changes, renames, or deletes such a
file, Slath refuses the push and names each file and commit. Upper and lower
case make no difference:

```text
remote: slath: bots can't change sensitive paths:
remote: slath:   .slath/workflows/ci.yml (commit 3f2a9c1d0e)
remote: slath: ask a person to make this change
remote: slath: push rejected
```

Commits that the repository already has don’t count, for example if the bot
merges a person’s work into its branch. Bots also can’t apply a reviewer’s
suggestion to these files. The audit log records each push that was refused.

People can still push changes to these files. On a protected branch, however, a
merge request that changes one needs an approval by a person with the Maintain
role ([What an approval counts for](reviewing.md#what-an-approval-counts-for)),
and approvals by bots never count for that.

## Iterating merge requests

An agent often needs several attempts until its work is ready, and you don’t
want to hear about each of them. So if a bot opens a merge request, it starts
out as iterating. The bot can push as often as it likes, and CI runs as usual,
but the reviewers it has chosen aren’t asked yet. People who watch the
repository, are mentioned, or are assigned hear about it as always. While a
merge request is iterating, it can’t be merged.

When the bot is done, it marks the merge request as ready, by sending
`{"draft": false}` with `PATCH /api/v1/repos/{ns}/{repo}/merge-requests/{n}`. A
person who can edit the merge request can also choose **Mark as ready**. On a
protected branch, Slath then waits until all required checks have passed for
the latest revision, and only then asks the reviewers, once:

```mermaid
stateDiagram-v2
    accTitle: How a bot’s merge request reaches its reviewers
    accDescr: A merge request a bot opens starts as iterating, and a person’s as ready. Marked as ready, a bot’s merge request waits for checks while a required check hasn’t passed on its latest revision, and becomes ready once they all pass. Otherwise it’s ready at once. Its reviewers are asked when it becomes ready. A failing check or a later push doesn’t send it back.
    state "Iterating" as Iterating
    state "Waiting for checks" as Waiting
    state "Ready" as Ready
    [*] --> Iterating: a bot opens it
    [*] --> Ready: a person opens it
    Iterating --> Waiting: Mark as ready, checks not passed
    Iterating --> Ready: Mark as ready, nothing to wait for
    Waiting --> Ready: required checks pass
    note right of Ready: Reviewers are asked
```

After that, a check that fails or another push doesn’t change anything about
it. In the API, `attention` says how far it is:

| `attention` | What it means |
|---|---|
| `iterating` | The bot is still working, and nobody is asked for a review |
| `waiting_for_checks` | It’s marked as ready, and the reviewers are asked as soon as the required checks have passed |
| `ready` | The reviewers have been asked |

If you want the reviewers to be asked without waiting for checks, turn off
**Ask reviewers of a bot’s merge request only once the required checks pass**
in the rule for the branch (`ready_waits_for_checks`).

## Rate limits

A bot can make 2,000 requests to the API per hour. The answers say in
`RateLimit-Limit`, `RateLimit-Remaining`, and `RateLimit-Reset` where it
stands. It can also push 600 times per hour, over HTTPS and SSH together.
Several pushes at once are fine, as long as there aren’t more on average. If
it’s too many, the bot reads when it can try again:

```text
remote: slath: push rejected: this bot has used its 600 pushes per hour; try again in 6 s
```

The administrators of the server can change both limits with
`bot_requests_per_hour` and `bot_pushes_per_hour` in the
[configuration](../admin/configuration.md#limits).

## What your bots are doing

The lists under **Settings → Bots** and on the **Bots** page of an organization
show for each bot whether it’s active, its open merge requests, its last push,
when its next token expires, and how many requests it has made in this hour. On
the page of a bot, you also see its latest merge requests and pushes. What
happens in repositories that you can’t read is left out.

`GET /api/v1/bots/<name>/overview` returns the same for a token with
`user:read`. If your server runs several processes of Slath, the number of
requests is only that of the process that has answered.

## Only through work orders

You can restrict a bot to what somebody has explicitly asked it to do. With
**Only through work orders** on its page, its own tokens and keys can only read
and take on [work orders](work-orders.md). For
everything else, it needs the token that comes with such an order, and this one
is limited to the order. That’s a good choice for agents. If the agent [runs as
a CI job](../ci/agents.md), the bot doesn’t need a token of its own at all.

Programs send `{"work_orders_only": true}` with `PATCH /api/v1/bots/<name>`,
and in a [bootstrap file](../admin/bootstrap.md), it’s
`work_orders_only = true`.

## Stopping a bot

If a bot does something it shouldn’t, or somebody may have got hold of its
token, choose **Stop bot** at the bottom of its page, or send this:

```sh
curl -X POST https://git.example.org/api/v1/bots/alice-ci/stop \
  -H "Authorization: Bearer $TOKEN"     # a token with user:write
```

The bot is suspended at once. All its tokens are revoked, its SSH keys and CI
workflows are removed, and even a push that has already started is refused.
What it has written stays, and so do its roles. You can do this for your own
bots, and the administrators of the server can do it for all of them, also with
`slath admin bot stop alice-ci`.

When you know that everything is fine again, choose **Re-enable**, send
`POST /api/v1/bots/alice-ci/start`, or run `slath admin bot start alice-ci`.
The bot has no tokens, keys, or workflows then, so add them again. If an
administrator has suspended the bot, or if it was suspended together with its
owner, you can’t bring it back yourself. The audit log has entries for both
(`bot.stop`, `bot.start`).

## Freezing all bots

If something looks wrong and you don’t know yet which bot it is, the owners of
an organization can pause all its bots at once, with **Freeze bots** on the
**Bots** page or with a request:

```sh
curl -X PUT https://git.example.org/api/v1/orgs/acme/bot-freeze \
  -H "Authorization: Bearer $TOKEN"     # an owner's token with user:write
```

Until you unfreeze them, their tokens and keys don’t work, and their pushes are
refused. Nothing is revoked, so everything continues as before when you’re
done. A `DELETE` request to the same address unfreezes them, and `GET` says
since when they’re frozen and by whom. This doesn’t affect the bots of
individual people. You find `bot.freeze` and `bot.unfreeze` in the audit log.

## How bots appear

Wherever Slath shows the name of a bot, a badge **Bot** follows it, and the
bot’s profile says who owns it. Comments by bots are also marked as claims,
because Slath can show you what a bot says, but not whether it’s true.

### Commits by bots

If a bot pushes commits, they show with its name, picture, and badge. The only
exception is the author: if a bot rebases the commits of a person, that person
stays their author.

Bots have no real email address. Instead, each has a no-reply address, and
commits with this address always show as the bot’s, whoever pushes them. You
find the address on the bot’s page, together with the command that sets it for
Git or for jj:

```sh
git config user.email ci-bot@users.noreply.slath.example
jj config set --repo user.email ci-bot@users.noreply.slath.example
```

## What a bot can’t do

Some things are only for people, whatever role a bot has:

- It can’t sign in on the website. It has no password, and the sign-in page
  answers as if the bot didn’t exist.
- It can be a member of an organization, but not an owner. It can’t create
  organizations or other bots.
- It can’t resolve or reopen a review thread that a person has started. It can
  mark the thread as addressed
  (`PUT …/merge-requests/{n}/threads/{id}/addressed`), and then a person
  decides ([Commenting on lines](reviewing.md#commenting-on-lines)). Threads
  that bots have started, it can resolve.
