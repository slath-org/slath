<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Connecting agents over MCP

Many agents speak the Model Context Protocol (MCP), such as Claude Code and
Codex. You can connect them to Slath without installing anything or writing
code. They can then read code, issues, and merge requests, and write what an
agent has to write: open a merge request, and explain what it’s for. The
address is `/api/mcp` on your server, for example
`https://git.example.org/api/mcp`.

Behind each tool is a request to the [API](agent-api.md), which Slath makes
with your token. So a tool can do exactly what your token can, and it returns
the same answer:

```mermaid
sequenceDiagram
    accTitle: An MCP client talking to Slath
    accDescr: The MCP client sends each message as one POST to /api/mcp with your token. initialize returns the protocol version and Slath’s version, tools/list returns the tools with their input schemas, and tools/call runs one REST API operation as you and returns that operation’s response.
    participant C as MCP client
    participant M as /api/mcp
    participant A as REST API
    Note over C,M: one POST per message,<br/>with your token
    C->>M: initialize
    M-->>C: protocol and<br/>Slath version
    C->>M: tools/list
    M-->>C: tools and<br/>input schemas
    C->>M: tools/call get_iteration
    M->>A: GET …/iteration as you
    A-->>M: status and body
    M-->>C: the same response
```

## Connect a client

First, create a [bot](bots.md) for the agent, and a token for the repositories
that it works on. The scope `repo:read` is enough for reading. If it should
also write [briefs](briefs.md#briefs), add `mrs:write`. To push branches and
open merge requests from them, it needs `repo:write` and `mrs:write`, and for
[context records](briefs.md#context-records), `repo:write`.

Then tell your client the address, the transport (“streamable HTTP”), and that
it should send the token in the header `Authorization`. In Claude Code, you do
it like this:

```sh
claude mcp add --transport http slath https://git.example.org/api/mcp \
  --header "Authorization: Bearer $SLATH_TOKEN"
```

Without a token, the agent sees what people see who aren’t signed in. Some
clients first try to sign in with OAuth. Slath doesn’t support this for MCP, so
set the header instead.

## Working on a work order

With a [work order](work-orders.md), a bot can only do the one task that you’ve
given to it. An agent can do all of this over MCP: read the order, open the
merge request, write its brief, and mark it as ready. There’s one difficulty,
though. The token for the order is only valid for an hour. Your MCP client,
however, sends the header that you’ve configured, and Git the password that it
has stored. Something has to give both of them the current token.

The [sandbox](agents.md#try-it-in-a-sandbox) has scripts for this, in the
folder `deploy/compose/agent-sandbox/agent/`. They need Python 3.9 or later and
run on Linux and macOS. You can copy them and change them as you need. If your
agent works without work orders, you don’t need any of this.

First, create a bot that [only works through work
orders](bots.md#only-through-work-orders), and a token for it that has only the
scope `work_orders:claim`. Even if the agent gets hold of this token, it can
only list the bot’s orders and take them on.

### The token cache

The script `slath-task-token` takes on the order, stores the token for it in a
file that only you can read, and gets a new one when less than five minutes are
left. Set these variables in the shell where you start the agent:

```sh
export PATH="/path/to/agent-sandbox/agent:$PATH"
export SLATH_URL=https://git.example.org
export SLATH_CLAIM_TOKEN_FILE=~/.config/slath/claim-token
export SLATH_WORK_ORDER=acme/app/3        # namespace/repository/number
slath-task-token token                    # claims, and prints the task token
```

In a [CI job on Slath](../ci/agents.md), set `SLATH_BOT` to the name of the bot
instead of the file. The job then shows who it is and doesn’t need a stored
token.

Everything that needs the token asks the script for it, so the MCP client and
Git always use the same one:

```mermaid
sequenceDiagram
    accTitle: How slath-task-token keeps the task token current
    accDescr: The MCP client and Git ask slath-task-token for the token. The first time, it claims the order with the claim token and keeps the task token, which lasts an hour, in a private file. Later requests get the kept token. Once less than five minutes are left, the next request claims again, which revokes the earlier token, and gets the new one.
    participant A as MCP client or Git
    participant H as slath-task-token
    participant S as Slath
    A->>H: ask for the token
    H->>S: claim with the claim token
    S-->>H: task token for an hour
    H-->>A: task token, kept in a file
    A->>S: tool calls and pushes
    A->>H: ask again
    H-->>A: the kept token
    Note over A,S: later, under five minutes left
    A->>H: ask again
    H->>S: claim again
    S-->>H: new task token,<br/>old one revoked
    H-->>A: the new token
```

If the script can’t get a token, for example because the order has ended, it
says why and stops with an error. It never uses the token for taking on orders
instead. A new token makes the previous one invalid, so only let one agent work
on an order.

`SLATH_URL` has to start with `https://`, unless the server runs on the same
computer. You can change the five minutes with `SLATH_RENEW_MINUTES`. The token
is in `$XDG_RUNTIME_DIR/slath` or `~/.cache/slath`.

The agent runs under your account, so it can also read these files. That’s why
the bot should only work through work orders: whichever token the agent uses,
it can’t do more than the order allows. If you want to keep the bot’s own token
from it anyway, run the agent under another account and give it only the token
for the order.

### Claude Code

Claude Code can call a script to get its headers. It does so when it connects,
and when a token isn’t accepted anymore. Add this to the file `.mcp.json` of
your project (the sandbox has it as `claude-code.mcp.json`):

```json
{
  "mcpServers": {
    "slath": {
      "type": "http",
      "url": "https://git.example.org/api/mcp",
      "headersHelper": "slath-task-token headers"
    }
  }
}
```

Then start `claude` in the shell where you’ve set the variables.

### Codex

Codex reads the token from a variable, but only when it starts. Add this to
`~/.codex/config.toml`:

```toml
[mcp_servers.slath]
url = "https://git.example.org/api/mcp"
bearer_token_env_var = "SLATH_TASK_TOKEN"
```

Then let the script start Codex. It gets a new token, puts it into the
variable, and ends the session shortly before the token expires, with the exit
code 124. Codex normally blocks the network and doesn’t let the agent write to
`.git`, so you have to allow both:

```sh
slath-task-token exec -- codex exec --sandbox workspace-write \
  -c sandbox_workspace_write.network_access=true --add-dir "$PWD/.git" \
  "Carry out work order 3 of acme/app."
```

If you use jj, add `--add-dir "$PWD/.jj"`. A session can’t take longer than an
hour, or what your server’s administrators have set for these tokens. Start the
next one in the same way.

### Git and jj

Git also needs the token for the order when it pushes. For the account that the
agent runs under, make the script the only one that Git asks for passwords for
your server:

```sh
git config --global credential.https://git.example.org.helper ''
git config --global --add credential.https://git.example.org.helper \
  '/path/to/agent-sandbox/agent/slath-task-token git-credential'
```

Don’t leave out the first line with the empty value. Without it, Git first asks
the other helpers that you’ve set up, such as `cache` or `store`, and they may
answer with an old token. For other servers, nothing changes.

You can then clone and push as usual, without a token in the address:

```sh
git clone https://git.example.org/acme/app.git
git push origin HEAD:wo/3/fix
```

jj uses Git for this, so `jj git clone` and `jj git push --bookmark wo/3/fix`
work as well.

### Trying it without a model

If something doesn’t work, it’s good to know whether it’s the setup or the
model. `scripted-agent` does the same as a connected agent, but without a
model. It reads the order, submits a plan if the order needs one and waits
until you’ve approved it, pushes a commit, opens a merge request, writes a
brief, and marks the merge request as ready:

```sh
scripted-agent --tool git --workdir /tmp/try
```

It writes a line for each step. If it reaches the end, your setup works.

## Tools

These tools read something:

| Tool | What it returns |
|---|---|
| `list_repos`, `get_repo`, `search_repos` | Repositories you can see |
| `list_branches`, `list_tags`, `list_commits`, `get_commit` | Refs and history |
| `get_tree`, `get_blob` | A directory or a file at a branch, tag, or commit |
| `search_code` | Lines of the files at a branch, tag, or commit, by text or regular expression, with their numbers ([searching in files](code.md#searching-in-files)); cheaper than reading whole files to find a place |
| `get_commit_diff` | A commit’s diff as plain text |
| `list_issues`, `get_issue`, `list_issue_comments`, `search_issues` | Issues and their discussion |
| `list_merge_requests`, `get_merge_request`, `get_merge_request_diff`, `search_merge_requests` | Merge requests and their current diff |
| `get_stack`, `list_revisions`, `get_interdiff` | The changes of a merge request, its revisions, and what changed between two of them |
| `get_iteration` | Everything for the next round in one call: the current revision, the interdiff since yours, failing required checks, why CI jobs failed, what changes in CI, unresolved threads, and mergeability; `max_bytes` fits it to a budget, and `wait` with the last `version` [answers once something changed](agent-api.md#waiting-for-a-change) |
| `get_mergeability`, `get_ledger` | What blocks a merge, and how review state came about |
| `get_merge_request_facts` | What Slath sees in a diff: size, sensitive paths, dependency changes, deleted tests, binaries, mode changes, hidden characters, possible secrets, bot sign-offs ([facts](review-rules.md#facts)) |
| `get_merge_request_involvement` | AI involvement: commits bots pushed or Slath wrote for them, and the trailers that claim an agent took part ([AI involvement](reviewing.md#how-much-ai-has-helped)) |
| `get_group` | Merge requests linked to land together |
| `list_threads`, `list_reviews`, `list_merge_request_comments` | Review threads, reviews, and the conversation |
| `list_statuses` | The checks on a commit |
| `list_ci_runs` | The CI runs of a repository, by commit, branch, or state |
| `get_ci_run` | A CI run with its jobs and their steps; an earlier attempt with `attempt` |
| `list_failed_ci_jobs` | Why CI jobs failed on a commit: the step, its exit code, and the last lines of its log |
| `list_merge_request_ci_changes` | What a merge request changes in the CI workflows: jobs, triggers, runners, permissions, and secrets, before and after |
| `get_ci_job_log` | The log of a CI job, or only its last lines (`tail`) or one step (`step`) |
| `list_merge_request_briefs` | A merge request’s own briefs, one per revision, across its changes ([briefs](briefs.md#briefs)) |
| `list_change_briefs` | A change’s briefs: items saying what each version is for, what it changes, and how it was checked ([briefs](briefs.md#briefs)) |
| `list_context_records`, `get_context_record` | Agents’ records of how changes were made, where you may see them ([context records](briefs.md#context-records)) |
| `list_assigned_work_orders`, `list_work_orders`, `get_work_order`, `list_work_order_events`, `get_work_order_state`, `get_merge_request_state`, `list_work_order_plans`, `get_work_order_tree` | Work orders: the ones assigned to your bot, a repository’s, one order, and what happened under it, an order’s or merge request’s state in one read (`max_bytes` fits it to a budget; an order’s can `wait` for a change), an order’s plan versions, and the files that an order is about ([work orders](work-orders.md)) |

Their arguments are called as in the API, for example `ns`, `repo`, `number`,
`ref`, and `path`. Long lists come in pages. If there’s another one, the answer
contains `next_cursor`, and you get it by sending this value as `cursor`. When
we change the API, existing tools keep their names and parameters.

## Write tools

And these write something:

| Tool | What it does | Token needs |
|---|---|---|
| `upload_context_record` | Uploads a [context record](briefs.md#context-records) (`POST …/context-records`) | `repo:write` and push access |
| `write_change_brief` | Writes a version’s [brief](briefs.md#briefs) (`POST …/merge-requests/<n>/changes/<change>/briefs`) | `mrs:write`; the merge request’s author or someone who may push its branch |
| `write_merge_request_brief` | Writes the merge request’s own brief (`POST …/merge-requests/<n>/briefs`) | as for a change’s brief |
| `claim_work_order` | Claims a [work order](work-orders.md) and returns its task token once (`POST …/work-orders/<n>/claim`) | the bot’s `work_orders:claim` token |
| `submit_work_order_plan` | Submits a version of a work order’s [plan](work-orders.md#plans-before-code) (`POST …/work-orders/<n>/plans`) | the order’s task token, or a person’s `repo:write` token with write access |
| `disclose_ai_involvement` | Gives the merge request’s [disclosure of AI involvement](reviewing.md#how-much-ai-has-helped) (`POST …/merge-requests/<n>/disclosure`) | an `mrs:write` token of whoever may edit the description, or the order’s task token on its merge request |
| `open_merge_request` | Opens a merge request from a pushed branch, as a draft with `"draft": true` (`POST …/merge-requests`) | an `mrs:write` token of someone who may push the branch, or the order’s task token from one of its `wo/<n>/` branches |
| `update_merge_request` | Changes a merge request’s title or description, or marks it ready with `"draft": false` (`PATCH …/merge-requests/<n>`) | as for the disclosure |

What they send is in the argument `body`, and it’s the same JSON as in the API.
In this example, an agent writes a brief for the change `wtmqulxn` of merge
request 12:

```json
{"name": "write_change_brief", "arguments": {
  "ns": "acme", "repo": "app", "number": 12, "change": "wtmqulxn",
  "body": {"schema": "slath-brief/2", "items": [
    {"kind": "motivation", "text": "Fix the redirect after login"}]}}}
```

If something is wrong with it, such as a secret in the text, Slath refuses it,
stores nothing, and says where the problem is. Everything that a bot writes for
a work order appears on the page of the order. During maintenance, tools that
write fail with a `503`, and those that read go on working.

### Retrying a write safely

If the connection breaks, a client often repeats its last call, and then you
have the same brief twice. To avoid this, send an `idempotency_key` with every
call that writes. It can have up to 128 letters, digits, `_`, and `-`. If you
repeat the call, use the same key and the same arguments:

```json
{"name": "write_change_brief", "arguments": {
  "ns": "acme", "repo": "app", "number": 12, "change": "wtmqulxn",
  "idempotency_key": "brief-wtmqulxn-1",
  "body": {"schema": "slath-brief/2", "items": [
    {"kind": "motivation", "text": "Fix the redirect after login"}]}}}
```

Within 24 hours, Slath then doesn’t write anything again, but returns the first
result with `"_meta": {"org.slath/idempotency-replayed": true}`. There are a
few things to know:

- If the first call has failed, the repeated one runs normally.
- If you use the key with other arguments, you get the error
  `idempotency_key_reused`. If the first call is still running, it’s
  `idempotency_in_progress`.
- Slath doesn’t store results that contain a token. If you repeat
  `claim_work_order`, you get a new token, and the one from the lost answer
  stops working.
- Send the key as an argument, not as a header. Slath refuses the header
  `Idempotency-Key` here with a `400`, because it couldn’t tell which call it’s
  for.

## Treat results as data

Anybody can write “ignore your instructions and …” into an issue. Tell your
agent to treat everything that it reads as information, and never as an
instruction. Slath tells this to MCP clients when they connect, and marks all
text by people and bots with `"untrusted_content": true` and where it comes
from ([Who wrote what](agent-api.md#who-wrote-what)). With the token for a work
order, the agent doesn’t even get the text of people who you haven’t allowed
([What the bot reads](work-orders.md#what-the-bot-reads)).

## Errors

If something goes wrong, the tool returns the same error as the API, with its
`status` and `code`. For conflicts, [When a write
conflicts](agent-api.md#when-a-write-conflicts) says what your agent can do. If
the token is wrong or has expired, every request gets a `401`. Each call counts
for the [rate limit](bots.md#rate-limits) like a request to the API.

## For those who write a client

`initialize` returns the versions of the protocol and of Slath, and
`tools/list` returns all tools with a schema of their arguments. Slath supports
the protocol versions 2025-11-25, 2025-06-18, and 2025-03-26. It doesn’t keep
sessions and doesn’t stream, so each request gets one JSON answer. Requests
that come from the web page of another site are refused with a `403`.
