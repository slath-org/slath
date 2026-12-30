<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: Apache-2.0
-->

# Agents on work orders

Examples for connecting an agent to a work order in the sandbox, so that
its MCP calls and its pushes use the order's task token. Nobody needs
them to work with Slath: people using Git or jj push as always.

| File | What it is |
|---|---|
| `slath-task-token` | Claims the order with the bot's claim token, keeps the task token, and claims again before it expires. Also a Git credential helper. |
| `claude-code.mcp.json` | A project `.mcp.json` for Claude Code |
| `codex-config.toml` | The entry for Codex's `config.toml` |
| `scripted-agent` | An MCP client without a model that carries an order through, for testing the setup |
| `evaluation-loop` | Runs your checks on a merge request, reports them, and has an agent fix what they or CI find |
| `workflow.yml` | Runs the agent as a CI job on Slath, without a stored token |

They're under the Apache License 2.0, unlike the rest of the sandbox,
so you can copy and adapt them into your own agent setup. They need
Python 3.9 or later. Quick start, from the sandbox directory
after `docker compose up -d --wait`:

```sh
export PATH="$PWD/agent:$PATH"
export SLATH_URL=http://127.0.0.1:3080
export SLATH_CLAIM_TOKEN_FILE="$PWD/secrets/claim-token"
# Open an issue and delegate it to the bot "worker" as ada:
curl -s -H "Authorization: Bearer $(cat secrets/ada-token)" -H 'Content-Type: application/json' \
  $SLATH_URL/api/v1/repos/sandbox/playground/issues -d '{"title": "Add a README"}'
curl -s -H "Authorization: Bearer $(cat secrets/ada-token)" -H 'Content-Type: application/json' \
  $SLATH_URL/api/v1/repos/sandbox/playground/work-orders \
  -d '{"target": {"issue": 1}, "bot": "worker", "goal": "Add a README"}'
export SLATH_WORK_ORDER=sandbox/playground/1
slath-task-token token   # claims the order
```

A CI job on Slath needs no claim token. Commit `workflow.yml` as
`.slath/workflows/agent.yml` and the two scripts as `agent/`, add the
workflow on the bot's page, and start it with the number of an order. Instead
of `SLATH_CLAIM_TOKEN_FILE`, it sets `SLATH_BOT`.

An agent that evaluates its own work, with your checks and your agent:

```sh
evaluation-loop --tool git --checkout ~/playground --merge-request 1 \
  --check 'make test' --agent 'claude -p "Read $SLATH_ROUND and fix what failed"'
```

The guide "Writing an agent" describes it under "An agent that checks its own
work".

The issue and order numbers are the ones those calls return. The steps
for Claude Code, Codex, Git, and jj are in Slath's user guide, under
"Connecting agents over MCP", section "Working on a work order".
