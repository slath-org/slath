<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Running agents as CI jobs

You can let an AI agent work on your own runners: a CI job starts it, and
it works on a [work order](../user/agents.md#work-orders-delegating-one-task)
that you gave its bot. The job needs no stored token. It shows its
[identity](identities.md), and the bot trusts the workflow.

> Running workflows comes with the next release, which this page describes.

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"curve": "basis", "wrappingWidth": 400, "nodeSpacing": 22, "rankSpacing": 48, "padding": 12}}}%%
flowchart LR
    accTitle: How an agent in a CI job gets to write
    accDescr: You delegate an issue to a bot. A job of a workflow that the bot trusts claims the work order with its identity and gets a task token. With that token the agent pushes to the branches of the order and opens a merge request, which you review. The token ends with the job.
    classDef client fill:#6F8F7F14,stroke:#6F8F7F,stroke-width:1.5px,rx:10,ry:10;
    classDef server fill:#4A5E55,stroke:#6F8F7F,stroke-width:1.5px,color:#FFFFFF,rx:10,ry:10;

    You("You"):::client
    Order("Work order 3"):::server
    Job("CI job<br/>with the agent"):::client
    Request("Merge request<br/>from wo/3/fix"):::server

    You -->|1. delegate| Order
    Job -->|2. claims with its identity| Order
    Order -->|3. task token, until the job ends| Job
    Job -->|4. pushes| Request
    You -->|5. review| Request

    linkStyle default stroke:#6F8F7F,stroke-width:1.5px
```

## Setting it up

1. Create a bot, and give it write access to the repository. On its page,
   switch on **Only through work orders**. It then needs no token or key.
2. Under **CI workflows** on the same page, add the repository and the file,
   such as `agent.yml`.
3. Commit the workflow below to the default branch.
4. [Protect that branch](../admin/repositories.md). Whoever can change the
   workflow there decides what runs as the bot.

```yaml
name: Agent
on:
  workflow_dispatch:
    inputs:
      order:
        description: Number of the work order
        type: number
        required: true
permissions:
  contents: read
  id-token: write
jobs:
  work:
    runs-on: linux
    timeout-minutes: 60
    env:
      BOT: agent
      ORDER: ${{ inputs.order }}
      API: ${{ github.api_url }}/repos/${{ github.repository }}
    steps:
      - uses: actions/checkout@v6
      - name: Claim the work order
        run: |
          identity="$(curl -sSf -H "Authorization: Bearer $ACTIONS_ID_TOKEN_REQUEST_TOKEN" \
            "$ACTIONS_ID_TOKEN_REQUEST_URL&audience=work-orders:$BOT" | jq -r .value)"
          token="$(curl -sSf -X POST -H "Authorization: Bearer $identity" \
            "$API/work-orders/$ORDER/claim" | jq -r .token)"
          echo "SLATH_TOKEN=$token" >> "$GITHUB_ENV"
      - name: Start the agent
        run: ./start-agent.sh
```

`start-agent.sh` stands for your agent. It finds its task at
`$API/work-orders/$ORDER`, and it uses `SLATH_TOKEN` for the API, for MCP,
and as the password for pushes to `wo/<number>/…`.

To see which orders wait, a job can ask `/api/v1/user/work-orders` with the
same identity. With `on: schedule`, a workflow can then pick up new ones by
itself.

## What the agent can do

- **Write** only as the order allows: on its branches and its merge
  requests. Each write is listed on the order's page, and so is the run that
  claimed it.
- **Read** the repository. The job's own token only reads, too, as
  `permissions` says.
- **Not sign in elsewhere.** Once the job has claimed an order, Slath gives
  it no identity for another service, whatever text talks the agent into
  asking.
- **Work until the job ends.** Its token then stops at once. A longer task
  can claim again in the same job, which gives it a new token.
- **Use the order's time for CI.** The job counts for it like the runs of
  what it pushes, and it's stopped when the time is used up.

A job can claim one order only.

## With the helper from the sandbox

A task token lasts an hour. The script
[`slath-task-token`](../user/mcp.md#working-on-a-work-order)
claims the order, claims again before the token ends, and serves as a
credential helper for Git and MCP clients. In a job it needs no claim token
but the name of the bot:

```yaml
name: Agent with the helper
on: workflow_dispatch
permissions:
  contents: read
  id-token: write
jobs:
  work:
    runs-on: linux
    env:
      SLATH_URL: ${{ github.server_url }}
      SLATH_WORK_ORDER: ${{ github.repository }}/3
      SLATH_BOT: agent
    steps:
      - uses: actions/checkout@v6
      - run: ./slath-task-token exec -- ./start-agent.sh
```

With `exec`, the agent gets one task token and no way to claim again, and it
ends when the token does. The [recipes for MCP](../user/mcp.md) work the same
way.

## When a claim is refused

The answer is `401` if one of these isn't so:

- The identity was asked for with the audience `work-orders:` and the name of
  the bot, less than five minutes ago, and its job still runs.
- The run is one of the default branch. A merge request or another branch
  can't claim, since everyone who may push could change the workflow there.
- The bot has this file of this repository under **CI workflows**.
- The bot is neither stopped nor frozen.

`404` means that the order belongs to another bot, and `409` that it has
ended or that the job works on another one already.

## Secrets for the agent

An agent mostly needs a key for its model. Set it as a
[secret](security.md) of the repository and name it in the step that starts
the agent. An agent reads text that others have written, and such text can
try to talk it into giving things away. So give it a key with a spending
limit, and no other secrets. [Content trust](../user/agents.md#what-the-bot-reads-content-trust)
limits whose text it reads.
