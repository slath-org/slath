<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Running agents as CI jobs

You can let an AI agent work on your own runners. A CI job starts the agent,
and the agent works on a [work
order](../user/work-orders.md) that you’ve given to
its bot. You don’t have to store a token for this, because the job shows its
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

1. Create a bot and give it write access to the repository. On its page, switch
   on **Only through work orders**. The bot doesn’t need a token or a key then.
2. On the same page, add the repository and the workflow file, for example
   `agent.yml`, under **CI workflows**.
3. Commit the workflow below to the default branch.
4. [Protect that branch](../user/branch-rules.md), because anyone who can
   change the workflow there decides what runs as the bot.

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

The image of the job needs `curl` and `jq`, which Debian’s image, the default,
doesn’t have. `start-agent.sh` is a placeholder for your agent. The agent finds
its task at `$API/work-orders/$ORDER`. It uses `SLATH_TOKEN` for the API and
for MCP, and as the password when it pushes to `wo/<number>/…`.

If you don’t want to start the workflow by hand each time, use `on: schedule`. A
job can ask `/api/v1/user/work-orders` with the same identity to find out which
orders are waiting.

## What the agent can do

The agent can read the repository, and it can write what the work order allows:
its own branches and merge requests. The order’s page lists each of these
writes, and also the run that has claimed the order. The job’s own token can
only read, as set in `permissions`.

Once a job has claimed an order, Slath doesn’t give it identities for other
services anymore. Even if some text talks the agent into asking for one, it
can’t sign in anywhere else.

The agent’s token stops working as soon as the job ends. If a task takes longer
than the token is valid, the job can claim the order again to get a new one. A
job can only claim a single order.

The job counts towards the CI time of the order, just like the runs for
everything that the agent pushes. When the time is used up, the job is stopped.

## With the helper from the sandbox

A task token is valid for an hour. If you don’t want to renew it yourself, you
can use the script
[`slath-task-token`](../user/mcp.md#working-on-a-work-order). It claims the
order, claims it again before the token expires, and also works as a credential
helper for Git and MCP clients. In a job, it doesn’t need a claim token, only
the name of the bot:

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

The image of this job needs Python. With `exec`, the agent finds its token in
`SLATH_TASK_TOKEN`. It gets a single task token and can’t claim again. It’s
stopped when the token expires. You can also use the [recipes for
MCP](../user/mcp.md) in the same way.

## When a claim is refused

If the answer is `401`, check the following:

- The job has to ask for its identity with the audience `work-orders:` followed
  by the name of the bot. The identity must be less than five minutes old, and
  the job must still be running.
- The run has to belong to the default branch. Merge requests and other branches
  can’t claim orders, because everyone who can push could change the workflow
  there.
- The bot needs this file of this repository under **CI workflows**.
- The bot must not be stopped or frozen.

`404` means that the order belongs to another bot. `409` means that the order
has ended, or that the job is already working on another one.

## Secrets for the agent

Most agents need a key for their model. Add it as a [secret](security.md) of the
repository and name it in the step that starts the agent.

Keep in mind that an agent reads text that other people have written, and such
text might try to talk it into giving things away. You should therefore use a
key with a spending limit, and not give the job any other secrets. With
[content trust](../user/work-orders.md#what-the-bot-reads), you can
limit whose text the agent reads.
