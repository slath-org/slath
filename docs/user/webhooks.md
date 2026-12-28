<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: AGPL-3.0-or-later
-->

# Webhooks

A webhook sends an HTTP request to a URL of your choice whenever something
happens in a repository: a push, a merge request or issue event, a
comment, a review, a status, a fork, or a change to the repository itself.
Use it to start a build, post to a chat, or keep another system up to
date.

## Adding a webhook

Repository administrators add webhooks under **Settings → Webhooks** of the
repository. Organization owners add them under the organization's
**Settings → Webhooks**; those receive the events of every repository of
the organization.

- **URL:** where Slath sends the events, an `https://` address. Addresses
  in internal networks (loopback, private ranges, link-local, and the
  like) are refused unless the site administrator allowed them.
- **Events:** one or more of the events below.
- **Payload:** **Everything**, or **IDs and API links only** (see
  [Payloads without text](#payloads-without-text)).
- **Secret:** 16 to 256 characters that you and the receiver share. Leave
  it empty and Slath generates one; it's shown once, so copy it then.
  Slath stores it encrypted and never shows it again.
- **Active:** whether it sends anything.

**Send a ping** checks that the receiver is reachable. The webhook's page
lists its deliveries from the last 30 days, each with the request, every
attempt's status and response, and **Redeliver**.

The same is available in the API under
`/api/v1/repos/{owner}/{repo}/webhooks` and `/api/v1/orgs/{org}/webhooks`.

## Events

| Event | Sent when |
|---|---|
| `push` | a branch or tag is created, updated, or deleted (`action`: `created`, `updated`, `deleted`) |
| `merge_request` | a merge request is `opened`, `updated` (a new revision), `ready`, `accepted` (it was [from outside](merge-requests.md#merge-requests-from-outside) and waited in triage), `closed`, `reopened`, or `merged` |
| `merge_request_comment` | someone comments on a merge request or in one of its review threads |
| `merge_request_review` | someone submits a review (`approve`, `request_changes`, or `comment`) |
| `merge_queue` | the [merge queue](merge-requests.md#merge-queue) needs a commit tested (`candidate`): report the required checks on `candidate.commit`, which is also at `candidate.ref`. `candidate.merge_requests` has the numbers of all that it tests; `merge_request` is the last of them |
| `issue` | an issue is `opened`, `closed`, `reopened`, or `assigned` |
| `issue_comment` | someone comments on an issue |
| `status` | a check reports a status on a commit (`action`: the state; the `status` object includes its `annotations` and `affected_targets`) |
| `fork` | someone forks the repository |
| `repo` | the repository is `created`, `renamed`, `deleted`, or changes `visibility` |
| `work_order` | a [work order](agents.md#work-orders-delegating-one-task) is `created`, `claimed`, `planned` (a plan version was submitted), `plan_approved`, or `ended` (the `work_order` object says why in `end_reason`, and names the approved plan's version in `approved_plan`) |
| `ping` | you send a ping |

Every payload is JSON with `event`, `action` (where the event has one),
`repository` (`id`, `full_name`, `visibility`, `html_url`, `api_url`),
`sender` (`username`, `kind`), and the event's object: `push`,
`merge_request`, `issue`, `comment`, `review`, `status`, `fork`,
`candidate` (with its `merge_request`), or `change`. A `push` lists at most 20 commits; very long texts are cut and
end in "… (cut)". Issues, merge requests, comments, reviews, and statuses
carry `untrusted_content` and the `origin` of their text, and
`hidden_characters` when it has characters that don't show, as in the API
(see [who wrote what](agents.md#surfaces-for-programs)).
Each object also has the `api_url` to read it again: the commit of a
push, the issue or merge request, the issue's or merge request's
comments (or its review threads, with `thread_id`), the merge request's reviews, the
commit's statuses, the fork.

### Payloads without text

A receiver's logs are often kept longer, and read by more people, than
the repository. If the receiver only needs to know that something
happened, set **Payload** to **IDs and API links only** (`"payload":
"ids"` in the API). Each delivery then carries the event, IDs, names
(of the repository, branches, users, and status contexts), states, and
the `api_url`s, but no titles, descriptions, comments, review texts,
commit messages or authors, or status descriptions:

```json
{
  "event": "merge_request",
  "action": "opened",
  "repository": {"id": "…", "full_name": "alice/demo", "html_url": "https://slath.example/alice/demo", "api_url": "https://slath.example/api/v1/repos/alice/demo"},
  "sender": {"username": "bob", "kind": "user"},
  "merge_request": {"number": 12, "state": "open", "draft": false, "head_oid": "…", "revisions": 1, "source_branch": "my-topic", "target_branch": "main", "html_url": "…", "api_url": "https://slath.example/api/v1/repos/alice/demo/merge-requests/12"}
}
```

The receiver fetches the rest from `api_url` with a token of its own,
such as a [bot's](bots.md) with read scopes: it gets only what that
token may read, and a 404 for anything else. The deliveries Slath keeps,
and redeliveries of earlier ones, have no text either. Signatures,
retries, and delivery IDs work as for full payloads.

A webhook acts for the person who created it or last changed its URL or
secret. It sends an event only if that person can read the repository (and
its issues or merge requests) at that moment, so it never carries more than
they could see. If that account is deleted or suspended, the webhook is
switched off.

## Receiving events

Each request is a `POST` with these headers:

| Header | Value |
|---|---|
| `X-Slath-Event` | the event, e.g. `push` |
| `X-Slath-Delivery` | the delivery's ID; the same on every retry of that delivery |
| `X-Slath-Timestamp` | when this attempt was signed, in seconds since 1970 (UTC) |
| `X-Slath-Signature-256` | `sha256=` and the hex HMAC-SHA256 of the timestamp, a `.`, and the body, keyed with the secret |

Answer with any `2xx` status within 10 seconds. Anything else, a redirect,
or no answer counts as a failure: Slath tries again after 1, 2, 4, … minutes
(at most 6 hours apart), 8 attempts in all. After 50 failed attempts in a
row, Slath switches the webhook off and emails the person it acts for; turn
it on again once the receiver works. Because of retries, a receiver can see
a delivery more than once: use `X-Slath-Delivery` to ignore repeats.

```mermaid
sequenceDiagram
    accTitle: A webhook delivery
    accDescr: An event becomes one delivery for each webhook that wants it. Each attempt signs the timestamp and the body and posts them to the receiver, which checks the signature and the timestamp and ignores deliveries it has seen. A 2xx answer within 10 seconds delivers it, and anything else is tried again after 1, 2, 4, and more minutes, 8 attempts in all. After 50 failed attempts in a row, Slath switches the webhook off.
    participant S as Slath
    participant R as Receiver
    S->>S: an event, one delivery<br/>per webhook
    loop up to 8 attempts
        S->>S: sign timestamp and body
        S->>R: POST with delivery ID,<br/>timestamp, signature
        R->>R: check signature and age,<br/>skip repeats
        alt 2xx within 10 seconds
            R-->>S: delivered
        else anything else or no answer
            R-->>S: failed, try again after<br/>1, 2, 4 … minutes
        end
    end
    Note over S: 50 failures in a row<br/>switch the webhook off
```

### Checking the signature

Check every request before acting on it: compute the signature over the
timestamp and the raw body with your secret, compare it in constant time,
and reject timestamps older than 5 minutes so a recorded request can't be
replayed later. The samples below do exactly that; they're also available
under the Apache-2.0 license, so you can copy them into your own code.

Python:

```python
# SPDX-License-Identifier: Apache-2.0
import hashlib
import hmac
import time


def verify(secret: bytes, timestamp: str, signature: str, body: bytes) -> bool:
    """True if a Slath webhook request is genuine and recent."""
    if abs(time.time() - int(timestamp)) > 300:
        return False
    mac = hmac.new(secret, timestamp.encode() + b"." + body, hashlib.sha256)
    return hmac.compare_digest("sha256=" + mac.hexdigest(), signature)
```

JavaScript (Node.js):

```js
// SPDX-License-Identifier: Apache-2.0
const crypto = require("node:crypto");

// True if a Slath webhook request is genuine and recent.
function verify(secret, timestamp, signature, body) {
  if (Math.abs(Date.now() / 1000 - Number(timestamp)) > 300) return false;
  const mac = crypto.createHmac("sha256", secret);
  mac.update(`${timestamp}.`);
  mac.update(body);
  const expected = Buffer.from("sha256=" + mac.digest("hex"));
  const given = Buffer.from(signature);
  return expected.length === given.length && crypto.timingSafeEqual(expected, given);
}
```

Pass the body exactly as received (bytes, before any JSON parsing), and the
three header values as strings.
