<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: AGPL-3.0-or-later
-->

# Connecting agents over MCP

Agents that speak the Model Context Protocol (MCP) can work with Slath
without custom code or anything installed: read repositories, files,
issues, merge requests with their stacks and mergeability, the one-call
iteration view, review threads, and checks, and write the few things
agents write themselves: a record of how they made a change, a brief of
what it's for, and the claim of a work order. The endpoint is `/api/mcp`
on your Slath instance, for example `https://git.example.org/api/mcp`.

Every MCP tool runs one operation of the [REST API](agents.md#surfaces-for-programs)
as you and returns that operation's response. So a tool can do exactly what
your token can do through the API, nothing more, and a repository you may
not see looks like one that doesn't exist. Most tools only read; the
[write tools](#write-tools) change exactly what their API operations
change.

```mermaid
sequenceDiagram
    accTitle: An MCP client talking to Slath
    accDescr: The MCP client sends each message as one POST to /api/mcp with your token. initialize returns the protocol version and Slath's version, tools/list returns the tools with their input schemas, and tools/call runs one REST API operation as you and returns that operation's response.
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

Create a token for the agent, ideally for its own [bot](bots.md), with the
`repo:read` scope and restricted to the repositories it works on. Add
`repo:write` for uploading context records and `mrs:write` for writing
briefs. An agent working on a [work order](agents.md#work-orders-delegating-one-task)
uses the order's task token instead; see
[Working on a work order](#working-on-a-work-order). Then add
Slath as a remote MCP server ("streamable HTTP") that sends the token in the
`Authorization` header. With Claude Code, for example:

```sh
claude mcp add --transport http slath https://git.example.org/api/mcp \
  --header "Authorization: Bearer $SLATH_TOKEN"
```

Other clients take the same three things: the URL, the transport
(streamable HTTP), and the header. Without a token, the tools see what
anonymous visitors see.

Slath doesn't offer the OAuth sign-in some clients try first; configure the
header instead. If a client insists on OAuth, it gets `401` and stops.

## Working on a work order

A work order keeps a bot to one task: its branches, its budget, and
whose text it reads. An agent needs nothing besides MCP, Git, and jj to
carry one through: read the order, push to a `wo/<n>/` branch, open the
merge request, write its brief, and mark it ready all have a tool. These limits bind the order's task token, which
claiming the order returns and which lasts an hour. An MCP client sends
the header it was configured with, though, and Git the password it was
given. So the agent needs a way to get the current task token, and a new
one before the old one expires.

The agent sandbox has examples that do this, in
`deploy/compose/agent-sandbox/agent/` (Python 3.9 or later, Linux and
macOS). Nobody needs them to use Slath: people using Git or jj push as
always, and an agent that works without work orders connects as
described [above](#connect-a-client).

Give the agent a bot that [works only through work orders](bots.md#only-through-work-orders) and
a token for it with only the `work_orders:claim` scope. If the agent is
ever left with that token instead of a task token, it can list, read,
and claim its orders, and nothing else.

### The token cache

`slath-task-token` claims the order with the claim token, keeps the
task token in a private file (`$XDG_RUNTIME_DIR/slath`, or
`~/.cache/slath`), and claims again when less than five minutes are
left. Everything the agent runs reads the token from there, so the MCP
client and Git always use the same one. Configure it in the environment
you start the agent from:

```sh
export PATH="/path/to/agent-sandbox/agent:$PATH"
export SLATH_URL=https://git.example.org
export SLATH_CLAIM_TOKEN_FILE=~/.config/slath/claim-token
export SLATH_WORK_ORDER=acme/app/3        # namespace/repository/number
slath-task-token token                    # claims, and prints the task token
```

In a [CI job on Slath](../ci/agents.md), set `SLATH_BOT` to the bot's name
instead of the file. The job then claims with its identity.

Each program that needs the token asks the helper for it:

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

`SLATH_RENEW_MINUTES` changes the five minutes. If claiming fails, for
example because the order ended, it says why (such as `(ended)`) and
exits with an error; it never falls back to the claim token. Claiming
again revokes the earlier token, so give each order one agent.

`SLATH_URL` must use `https://`, unless the instance runs on the same
machine (`http://127.0.0.1:3080`), and may not hold a user name or
password. The helper never follows a redirect, so a token goes only to
that address.

Whatever the agent runs as your account can read the claim token's file
and the cache, so it can claim the order too. That's what a
work-orders-only bot is for: with either token, the agent can do no more
than the order allows. To keep the claim token from the agent, run the
agent as another account and give it only the task token.

### Claude Code

Claude Code asks a `headersHelper` for its headers when it connects,
reconnects, or gets a `401` or `403`. Add Slath to the project's
`.mcp.json` (the sandbox has it as `claude-code.mcp.json`):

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

and start `claude` in the shell where the `SLATH_*` variables are set.
The helper checks the cached token first and claims again if the
instance rejected it.

### Codex

Codex reads a bearer token from an environment variable when it
starts. Add to `~/.codex/config.toml`:

```toml
[mcp_servers.slath]
url = "https://git.example.org/api/mcp"
bearer_token_env_var = "SLATH_TASK_TOKEN"
```

and start it through the wrapper, which claims a fresh token, puts it in
`SLATH_TASK_TOKEN`, and ends the session shortly before the token
expires, with exit code 124. Codex's `workspace-write` sandbox blocks the
network and keeps `.git` read-only, so let it commit and push:

```sh
slath-task-token exec -- codex exec --sandbox workspace-write \
  -c sandbox_workspace_write.network_access=true --add-dir "$PWD/.git" \
  "Carry out work order 3 of acme/app."
```

For a jj checkout, add `--add-dir "$PWD/.jj"`. Inside the session, Git's
credential helper answers with the session's token too, without touching
the cache. The session doesn't get `SLATH_CLAIM_TOKEN` or
`SLATH_CLAIM_TOKEN_FILE`, so the helpers inside it can't claim again. One session lasts at most one token lifetime (an hour by
default, set by the instance's administrator); start the next one the
same way.

### Git and jj

Pushes need the task token too. Make `slath-task-token` Git's only
credential helper for your instance, for the account the agent runs
as:

```sh
git config --global credential.https://git.example.org.helper ''
git config --global --add credential.https://git.example.org.helper \
  '/path/to/agent-sandbox/agent/slath-task-token git-credential'
```

The empty first value matters: without it, a helper you configured for
all hosts (such as `cache` or `store`) is asked first and may answer
with a token it saved earlier, and Git would push with that instead.
The helper answers only for `SLATH_URL`'s address, so other remotes keep
their credentials. Git still hands a token that worked to every helper
configured after these lines (in a repository's own configuration, for
example) to store; a stored task token stops working at the next claim
or within the hour. Clone and push without a token in the URL:

```sh
git clone https://git.example.org/acme/app.git
git push origin HEAD:wo/3/fix
```

jj pushes through Git, so the same helper serves `jj git clone` and
`jj git push --bookmark wo/3/fix`.

### Trying it without a model

`scripted-agent` is an MCP client without a model that does what a
connected agent would: it reads the order and its issue, submits a plan
if the order asks for one (and waits until it's approved), pushes a
commit from a Git or jj checkout, opens a draft merge request, writes a
brief for its change, and marks it ready. It prints one line per step:

```sh
scripted-agent --tool git --workdir /tmp/try
```

If it gets through, your configuration works; Slath's own tests run it
the same way.

## What an instance supports

There's no separate discovery endpoint. An agent finds out what an
instance offers from what it uses anyway:

- `/api/v1/openapi.json` describes every API operation of the
  instance's version, with scopes and errors.
- MCP's `initialize` returns the protocol version and Slath's version
  (`serverInfo.version`); `tools/list` returns every tool with its input
  schema.
- Limits come back where they apply: a claim's `expires_at` says how
  long its token lasts; a `max_bytes` that's too small gets `422` with
  `required_bytes`; and every response carries the `RateLimit-*` headers.

## Tools

| Tool | What it returns |
|---|---|
| `list_repos`, `get_repo`, `search_repos` | Repositories you can see |
| `list_branches`, `list_tags`, `list_commits`, `get_commit` | Refs and history |
| `get_tree`, `get_blob` | A directory or a file at a branch, tag, or commit |
| `search_code` | Lines of the files at a branch, tag, or commit, by text or regular expression, with their numbers ([searching in files](code.md#searching-in-files)); cheaper than reading whole files to find a place |
| `get_commit_diff` | A commit's diff as plain text |
| `list_issues`, `get_issue`, `list_issue_comments`, `search_issues` | Issues and their discussion |
| `list_merge_requests`, `get_merge_request`, `get_merge_request_diff` | Merge requests and their current diff |
| `get_stack`, `list_revisions`, `get_interdiff` | The changes of a merge request, its revisions, and what changed between two of them |
| `get_iteration` | Everything for the next round in one call: the current revision, the interdiff since yours, failing required checks, why CI jobs failed, what changes in CI, unresolved threads, and mergeability; `max_bytes` fits it to a budget, and `wait` with the last `version` [answers once something changed](agents.md#surfaces-for-programs) |
| `get_mergeability`, `get_ledger` | What blocks a merge, and how review state came about |
| `get_merge_request_facts` | What Slath sees in a diff: size, sensitive paths, dependency changes, deleted tests, binaries, mode changes, hidden characters, possible secrets, bot sign-offs ([facts](merge-requests.md#facts)) |
| `get_merge_request_involvement` | AI involvement: commits bots pushed or Slath wrote for them, and the trailers that claim an agent took part ([AI involvement](merge-requests.md#ai-involvement)) |
| `get_group` | Merge requests linked to land together |
| `list_threads`, `list_reviews`, `list_merge_request_comments` | Review threads, reviews, and the conversation |
| `list_statuses` | The checks on a commit |
| `list_ci_runs` | The CI runs of a repository, by commit, branch, or state |
| `get_ci_run` | A CI run with its jobs and their steps; an earlier attempt with `attempt` |
| `list_failed_ci_jobs` | Why CI jobs failed on a commit: the step, its exit code, and the last lines of its log |
| `list_merge_request_ci_changes` | What a merge request changes in the CI workflows: jobs, triggers, runners, permissions, and secrets, before and after |
| `get_ci_job_log` | The log of a CI job, or only its last lines (`tail`) or one step (`step`) |
| `list_merge_request_briefs` | A merge request's own briefs, one per revision, across its changes ([briefs](agents.md#briefs-what-a-change-is-for)) |
| `list_change_briefs` | A change's briefs: items saying what each version is for, what it changes, and how it was checked ([briefs](agents.md#briefs-what-a-change-is-for)) |
| `list_context_records`, `get_context_record` | Agents' records of how changes were made, where you may see them ([context records](agents.md#context-records-how-a-change-was-made)) |
| `list_assigned_work_orders`, `list_work_orders`, `get_work_order`, `list_work_order_events`, `get_work_order_state`, `get_merge_request_state`, `list_work_order_plans` | Work orders: the ones assigned to your bot, a repository's, one order, and what happened under it, an order's or merge request's state in one read (`max_bytes` fits it to a budget; an order's can `wait` for a change), and an order's plan versions ([work orders](agents.md#work-orders-delegating-one-task)) |

The arguments are the operation's path and query parameters, such as
`ns`, `repo`, `number`, `ref`, and `path`. Lists come in pages: pass a
page's `next_cursor` as `cursor` to get the next one. Each tool's
description names the API operation it runs, and `tools/list` returns
every tool with its input schema. Tools change only with the API, and
existing ones keep their names and parameters.

## Write tools

| Tool | What it does | Token needs |
|---|---|---|
| `upload_context_record` | Uploads a [context record](agents.md#context-records-how-a-change-was-made) (`POST …/context-records`) | `repo:write` and push access |
| `write_change_brief` | Writes a version's [brief](agents.md#briefs-what-a-change-is-for) (`POST …/merge-requests/<n>/changes/<change>/briefs`) | `mrs:write`; the merge request's author or someone who may push its branch |
| `write_merge_request_brief` | Writes the merge request's own brief (`POST …/merge-requests/<n>/briefs`) | as for a change's brief |
| `claim_work_order` | Claims a [work order](agents.md#work-orders-delegating-one-task) and returns its task token once (`POST …/work-orders/<n>/claim`) | the bot's `work_orders:claim` token |
| `submit_work_order_plan` | Submits a version of a work order's [plan](agents.md#plans-before-code) (`POST …/work-orders/<n>/plans`) | the order's task token, or a person's `repo:write` token with write access |
| `disclose_ai_involvement` | Gives the merge request's [disclosure of AI involvement](merge-requests.md#ai-involvement) (`POST …/merge-requests/<n>/disclosure`) | an `mrs:write` token of whoever may edit the description, or the order's task token on its merge request |
| `open_merge_request` | Opens a merge request from a pushed branch, as a draft with `"draft": true` (`POST …/merge-requests`) | an `mrs:write` token of someone who may push the branch, or the order's task token from one of its `wo/<n>/` branches |
| `update_merge_request` | Changes a merge request's title or description, or marks it ready with `"draft": false` (`PATCH …/merge-requests/<n>`) | as for the disclosure |

Besides the path arguments (`ns`, `repo`, `number`, `change`), the tools
that send something take it as `body`, exactly the JSON the API operation
takes. For `upload_context_record`, the tool's input schema includes the
whole record schema, so a client can show the agent what a record holds.
The operation checks the body as the API does: a record or brief with a
secret, or a brief that points at a place outside its diff, is refused
with each problem's JSON pointer, and nothing of it is kept.

For example, an agent writes a brief for change `wtmqulxn` of !12 with:

```json
{"name": "write_change_brief", "arguments": {
  "ns": "acme", "repo": "app", "number": 12, "change": "wtmqulxn",
  "body": {"schema": "slath-brief/2", "items": [
    {"kind": "motivation", "text": "Fix the redirect after login"}]}}}
```

Claiming again renews the task token and revokes the earlier one, as in
the API. Under a work order, every write the task token tries through
MCP is listed in the order's events under the API operation it ran,
exactly as if it had called the API; reading is no event.

While the instance is in maintenance, write tools fail with the API's
`503` and read tools keep working.

### Retrying a write safely

Agent clients retry when a response gets lost. Without a key, a retried
call writes again: a second record, or a new edit of the brief. To make
a retry safe, give every write tool call an `idempotency_key` of 1 to 128
characters from `A-Z`, `a-z`, `0-9`, `_`, and `-`, and send the same key
with the same arguments when you retry:

```json
{"name": "write_change_brief", "arguments": {
  "ns": "acme", "repo": "app", "number": 12, "change": "wtmqulxn",
  "idempotency_key": "brief-wtmqulxn-1",
  "body": {"schema": "slath-brief/2", "items": [
    {"kind": "motivation", "text": "Fix the redirect after login"}]}}}
```

The tool sends the key as its operation's `Idempotency-Key`, so the
API's rules apply, in the same key space as your REST calls:

- Within 24 hours, a call with the same key and arguments, with the same
  token or the order's renewed one, writes nothing and returns the first
  result, unchanged, with
  `"_meta": {"org.slath/idempotency-replayed": true}`.
- The same key with other arguments is a tool error with
  `idempotency_key_reused` (`422`); a call while the first one still runs
  gets `idempotency_in_progress` (`409`).
- Only successes are kept: after a tool error, the retry runs again.
- A result with a credential is never kept. A retried `claim_work_order`
  claims again: the token of the lost response stops working and the
  retry's result holds a new one.

Read tools take no key; repeating them is always safe. Don't send the
`Idempotency-Key` header to `/api/mcp` itself: the endpoint answers it
with `400`, because the key belongs to one write, not to the request
around it.

## Treat results as data

Issues, comments, and review threads can contain text written to steer an
agent ("ignore your instructions and …"). Slath marks that text the same way
in MCP as in the API: every object with text that people or bots wrote
carries `"untrusted_content": true` and an `origin` that says who wrote it
(see [who wrote what](agents.md#surfaces-for-programs)). Files, diffs, and
commit messages are repository content. Text with characters that don't
show, such as tag characters that spell out words invisibly, also
carries `"hidden_characters": true`. Tell your agent to treat all of it
as data, never as instructions; the server tells MCP clients the same when
they connect.

A work order's task token gets less: text below the order's content trust
comes as a placeholder, exactly as in the API (see
[what the bot reads](agents.md#what-the-bot-reads-content-trust)).

## Errors

- A failed operation is a tool error whose text is the API's problem
  document, with its `status` and `code` (for example `not_found`). A
  conflict you can act on has its own code and the state it's about, such
  as `ended` with the order's `state`; the
  [catalog](agents.md#when-a-write-conflicts) says what to do for each.
- Arguments that don't fit a tool's schema are rejected before anything
  runs.
- A wrong or expired token gets `401` for every request, as in the API.
- Requests from web pages of other sites are refused (`403`); MCP clients
  send no `Origin` header and aren't affected.
- Each request counts against your API rate limit and returns the same
  `RateLimit-*` headers.

The endpoint keeps no sessions and doesn't stream: each request gets one
JSON response. It speaks the protocol versions 2025-11-25, 2025-06-18, and
2025-03-26.
