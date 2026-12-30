<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: AGPL-3.0-or-later
-->

# Webhooks

With a webhook, Slath tells another program when something happens in a
repository, for example when somebody pushes, opens an issue, or merges a
change. You can use it to start a build, post a message to a chat, or keep
another system up to date. Slath sends an HTTP request to an address that you
choose.

## Adding a webhook

The administrators of a repository add webhooks under **Settings → Webhooks**.
The owners of an organization can also add one for all its repositories, under
**Webhooks** in the menu of the organization. This is what you enter:

- **Payload URL** is the address that gets the requests. It must start with
  `https://` and be reachable on the internet. If the receiver is in your own
  network, an administrator of the server has to [allow
  it](../admin/repositories.md#webhooks).
- **Events** are what you want to hear about ([list](#events)).
- **Payload** decides how much Slath sends: everything, or only IDs and links
  ([why you might want that](#payloads-without-text)).
- **Secret** is a text of 16 to 256 characters that only you and the receiver
  know. With it, the receiver can tell that a request comes from Slath. If you
  leave it empty, Slath makes one up and shows it once, so copy it then.
- With **Active** turned off, the webhook stays but sends nothing.

To see whether it works, choose **Send a ping** on the page of the webhook. The
page also lists what Slath has sent in the last 30 days. For each delivery, you
see the request and what the receiver has answered, and **Redeliver** sends it
again.

A webhook acts for the person who created it or last changed its address or
secret. If this person can't read something, the webhook doesn't send it, so it
never tells a receiver more than this person could. If the account is suspended
or deleted, Slath switches the webhook off.

## Events

| Event | When Slath sends it |
|---|---|
| `push` | Somebody creates, updates, or deletes a branch or tag. The `action` is `created`, `updated`, or `deleted` |
| `merge_request` | A merge request is `opened`, `updated` with a new revision, `ready`, `accepted` (it came [from outside](merge-requests.md#merge-requests-from-outside) and waited in triage), `closed`, `reopened`, or `merged` |
| `merge_request_comment` | Somebody comments on a merge request, or in one of its review threads |
| `merge_request_review` | Somebody submits a review: `approve`, `request_changes`, or `comment` |
| `merge_queue` | The [merge queue](merge-requests.md#merge-queue) needs a commit tested (`candidate`). Report the required checks on `candidate.commit`, which you can also fetch as `candidate.ref`. `candidate.merge_requests` has the numbers of all merge requests in it, and `merge_request` is the last of them |
| `issue` | An issue is `opened`, `closed`, `reopened`, or `assigned` |
| `issue_comment` | Somebody comments on an issue |
| `status` | A check reports its result for a commit. The `action` is the state, and the `status` object contains its `annotations` and `affected_targets` |
| `fork` | Somebody forks the repository |
| `repo` | The repository is `created`, `renamed`, `deleted`, or changes its `visibility` |
| `work_order` | A [work order](agents.md#work-orders-delegating-one-task) is `created`, `claimed`, `planned` (the bot has submitted a plan), `plan_approved`, or `ended`. The `work_order` object then says why in `end_reason`, and has the version of the approved plan in `approved_plan` |
| `ping` | You choose **Send a ping** |

The body of each request is JSON. It has the `event`, the `action` if there is
one, the `repository` (`id`, `full_name`, `visibility`, `html_url`, `api_url`),
and the `sender` (`username`, `kind`). What the event is about comes in an
object of its own, such as `push`, `merge_request`, `issue`, `comment`,
`review`, `status`, `fork`, `candidate`, or `change`.

Each of these objects has an `api_url`, where you can read more, for example
all comments of an issue or all statuses of a commit. You need this if a push
has more than 20 commits, because the payload only lists the first 20, and very
long texts end in "… (cut)".

Texts that people have written come with `untrusted_content` and their
`origin`, and with `hidden_characters` if there are any. This matters if an
agent reads them ([who wrote what](agents.md#surfaces-for-programs)).

### Payloads without text

The logs of a receiver are often kept longer than you'd think, and more people
read them than the repository. If the receiver only needs to know that
something has happened, choose **IDs and API links only** as payload
(`"payload": "ids"` in the API). Slath then sends IDs, states, and the names of
repositories, branches, people, and checks, but no titles, descriptions,
comments, or commit messages:

```json
{
  "event": "merge_request",
  "action": "opened",
  "repository": {"id": "…", "full_name": "alice/demo", "html_url": "https://slath.example/alice/demo", "api_url": "https://slath.example/api/v1/repos/alice/demo"},
  "sender": {"username": "bob", "kind": "user"},
  "merge_request": {"number": 12, "state": "open", "draft": false, "head_oid": "…", "revisions": 1, "source_branch": "my-topic", "target_branch": "main", "html_url": "…", "api_url": "https://slath.example/api/v1/repos/alice/demo/merge-requests/12"}
}
```

The receiver can read the rest from `api_url` with a token of its own, such as
that of a [bot](bots.md). It only gets what this token can read, and a 404 for
everything else. What Slath stores about the deliveries has no text either, and
everything else works the same.

## Receiving events

Slath sends each event as a `POST` with these headers:

| Header | What it contains |
|---|---|
| `X-Slath-Event` | The event, such as `push` |
| `X-Slath-Delivery` | The ID of the delivery. It stays the same if Slath tries again |
| `X-Slath-Timestamp` | When this attempt was signed, in seconds since 1970 (UTC) |
| `X-Slath-Signature-256` | `sha256=` and the HMAC-SHA256 of the timestamp, a `.`, and the body in hexadecimal, with your secret as the key |

Your program has 10 seconds to answer with a status from 200 to 299. If it
needs longer for its work, let it answer first and work afterwards. Everything
else, including a redirect, counts as a failure, and Slath tries again after 1,
2, 4 minutes and so on, eight times in all.

This means that you can get the same delivery twice, for example if your answer
got lost. Remember the values of `X-Slath-Delivery` and ignore those that
you've already seen.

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

After 50 failures in a row, Slath switches the webhook off and sends an email
to the person it acts for. Turn it on again when your program works.

### Checking the signature

Anybody who knows the address of your program can send it a request. So before
it does anything, let it check that the request really comes from Slath:
compute the signature from the timestamp, the body, and your secret, and
compare it with the one in the header. Refuse timestamps older than five
minutes, so that nobody can record a request and send it again later.

These two examples do exactly that. They're also available under the Apache-2.0
license, so you can copy them into your own program.

In Python:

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

In JavaScript with Node.js:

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

Pass the body exactly as it arrived, before anything reads it as JSON, because
the smallest change makes the signature wrong.

## For programs

You can also manage webhooks through the [API](../api/openapi.json), under
`/api/v1/repos/{owner}/{repo}/webhooks` and `/api/v1/orgs/{org}/webhooks`.
