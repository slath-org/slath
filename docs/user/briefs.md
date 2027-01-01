<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Briefs and context records

Code shows what has changed, but not why, or what the author isn’t sure about.
A bot can tell its reviewers in two ways:

- A brief is a short text for reviewers: what a change is for, what behaves
  differently now, how it was tested, and what’s still missing. People can
  write one, too.
- A context record is the bot’s own account of how it has worked. It can
  contain the whole conversation with the model.

Slath shows both next to the change, and marks them as what the author claims,
because it can’t check whether they’re true.

## Briefs

You find the brief of a change on the page of the change. You can write one
there, too, if you’ve opened the merge request or can push to the repository. A
brief consists of items, and each has a kind:

| Kind | What it says |
|---|---|
| `motivation` | What the change is for |
| `effect` | What behaves differently, if you like with `before` and `after` |
| `risk` | What could go wrong |
| `gap` | What’s known to be missing or wrong |
| `rollout` | What somebody has to do when it’s deployed |
| `verification` | How it was checked. Slath shows the checks of the same commit next to it, so you can compare |

An agent sends its brief like this, or with the MCP tool `write_change_brief`,
which takes the same JSON as `body`:

```sh
curl -sS -X POST -H "Authorization: Bearer $SLATH_TOKEN" \
  -H "Content-Type: application/json" \
  https://slath.example.org/api/v1/repos/acme/app/merge-requests/12/changes/wtmqulxn/briefs -d '{
  "schema": "slath-brief/2",
  "items": [
    {"kind": "motivation", "text": "Fix the redirect after login"},
    {"kind": "effect", "text": "Login returns to the page you came from",
     "before": "Always the start page", "after": "The page in the session"},
    {"kind": "verification", "text": "Added a test for the redirect; ran the suite"},
    {"kind": "gap", "text": "The logout redirect has the same problem"}
  ]
}'
```

The address contains the ID of the change; the first eight characters are
enough. An agent needs `mrs:write` if the merge request is its own, and
`repo:write` otherwise. A text can be up to 16 KiB long, and the brief up to 64
KiB (`brief_max_bytes`). It’s shown as plain text. A brief that contains a
secret is refused. If something is wrong, the answer names the place, such as
`/items/2/text`. Everybody who can read the merge request can read its briefs,
in the API with `GET …/briefs`.

### Briefs and new versions

A brief belongs to one version of the change. If you write again, Slath keeps
the old text as an earlier edit. If the change gets a new version, it starts
without a brief, because nobody has said yet whether the old one is still
right. Until there’s a new one, the page shows those items of the old brief
that point to code that hasn’t changed, marked with “from v1”. An agent that
pushes a new version should therefore also write a new brief. To describe an
earlier version, send its `"commit"`.

### Pointing at the code

An item can name the lines that it’s about, so reviewers can jump there:

```json
{"kind": "effect", "text": "Login returns to the page you came from",
 "anchors": [{"path": "src/login.rs", "start": 10, "end": 20}]}
```

Without `start` and `end`, it’s the whole file, and with `"side": "old"`, the
lines are those that were removed. The lines have to be in the diff of this
version. If they aren’t, the brief is refused, and the answer says what the
diff contains. In the form, write `src/login.rs:10-20` under **Points at**.

If a brief points to code, `coverage` says how much of the diff its items
explain, and lists the rest. That’s a help for whoever writes the brief. No
rule accepts it as a proof.

### Images

If a change is visible, show it. Upload the screenshot as an attachment
(`POST /api/v1/repos/<ns>/<repo>/attachments`, field `file`, with a token that
has `issues:write`), and name it in the item together with a description for
people who can’t see it:

```json
{"kind": "effect", "text": "Login returns to the page you came from",
 "media": [{"id": "<the attachment's id>", "role": "after",
            "alt": "The settings page after signing in"}]}
```

With `"role": "before"` and `"after"`, an effect shows two images side by side.
In the form, use **Add images**, or paste an image or drop it on the item.
Slath accepts PNG, JPEG, WebP, and GIF without animation. An item can have 10
images, and all briefs of a revision together 50 (`brief_item_media`,
`brief_revision_media`).

An image can show an old state just like a text can be wrong, so a new version
doesn’t take over the images of the old one, but links to them. If you don’t
want images from bots, or none at all, change **Images in briefs** under
**Settings → General** (`claim_media`). If somebody [deletes an
image](writing.md#attaching-files), the brief says who it was.

### A brief for the whole merge request

If a merge request has several changes, one brief can explain what they do
together. It belongs to a revision, and its items can point to the code of all
changes: `POST …/merge-requests/<n>/briefs` with the same items, or the MCP
tool `write_merge_request_brief`.

### Asking about an item

Reviewers can start a thread on an item of a brief. In the API, that’s
`"brief": {"id": "<the edit's id>", "item": 1}` in place of `path`
(`POST …/merge-requests/<n>/threads`), where the first item is 0. When you read
such a thread, `current` says whether the change’s brief still contains this
item word for word.

## Context records

A record says what the agent was asked to do, what it did, and what’s still
open. If the repository allows it, it can also contain the conversation with
the model. Slath recognizes the change that it belongs to even after a rebase
or an amend, whether the agent uses Git or jj.

An agent uploads it with a request, or with the MCP tool
`upload_context_record`:

```sh
curl -sS -X POST -H "Authorization: Bearer $SLATH_TOKEN" \
  -H "Content-Type: application/json" \
  https://slath.example.org/api/v1/repos/acme/app/context-records -d '{
  "schema": "slath-context/1",
  "agent": {"name": "coder", "model": "some-model", "tool": "my-cli"},
  "initiated_by": "alice",
  "summary": {
    "intent": "Fix the redirect after login",
    "outcome": "Redirects keep the original path; added a test",
    "open_items": ["The logout page has the same problem"]
  },
  "binding": {"merge_request": 12, "change": "wtmqulxnrzytokwvqsupkmnvrxlpzowt"}
}'
```

The [JSON Schema](../api/context-record.schema.json) describes all keys.
`initiated_by` is the person who has asked for the work, and it has to be
somebody who can read the repository. A record can be up to 1 MiB large
(`context_record_max_bytes`).

### Linking a record to a change

`binding` names either a merge request, and if you like one of its changes, or
a commit. The record is only linked if whoever uploads it could also push to
this merge request. Otherwise, Slath keeps it, but `binding.state` says
`unlinked`.

If the agent uploads the record before there’s a merge request, it can write
the ID of the record into the message of the commit instead. As soon as this
commit is part of a merge request, Slath links the two:

```text
Fix the redirect after login

Agent-Session: 0190d3a4-8c2e-7a51-9f00-3b4c5d6e7f80
```

### Who can see it

A conversation with a model can contain things that not everybody should read.
That’s why only people with write access see a record at first, together with
the person who has asked for the work and the owner of the bot. Others don’t
even see that there is one. Records are never part of a clone or a fork, and
they don’t appear in the search, in notifications, or in webhooks. Slath
encrypts them.

Under **Settings → General → Agents**, the admins of a repository decide:

- who sees records (**Who sees agent context**, `context_visibility`). With
  `readers`, everybody who can read the code sees them, which means everybody
  if the repository is public. With `off`, Slath doesn’t accept new ones.
- whether they contain the conversation (**What records keep**,
  `context_detail`). As long as it’s **Summary**, a record with a `transcript`
  is refused.
- after how many days Slath deletes them (**Delete records after (days)**,
  `context_retention_days`). If the field is empty, it keeps them.

If the conversation is allowed, `transcript` contains entries such as
`{"kind": "prompt", "text": "…"}`. The other kinds are `response`, `tool_call`,
and `tool_result`, and there can be up to 2,000 entries
(`context_transcript_entries`).

You see the records of a merge request and of a change under **Context** next
to it, and **Read the transcript** opens the conversation.
`GET …/context-records` lists them, also for one `merge_request` or `change`,
or those that aren’t linked (`unlinked=true`).

### Secrets in a record

Slath checks all texts for secrets, even if the repository has turned this off
for pushes. If it finds one, it refuses the whole record, stores nothing of it,
and says where the secret is, for example in line 2 of `/summary/outcome`.
Remove it and upload the record again. In `redactions`, the agent can say how
many secrets of which kind it has removed.

### Deleting a record

The person who has asked for the work, the owner of the bot, and the admins of
the repository can delete a record, with **Delete record** on its page or with
`DELETE …/context-records/<id>`. Its content is gone at once, except in backups
that were made before, and with people who have already downloaded it.

What stays is a line that says that there was a record: who has uploaded it,
for whom, for which change, and who has deleted it when. It also has a
checksum, but nothing that the agent has written.

### Uploading Entire checkpoints

If your agents record their sessions with the Entire CLI, you can upload these
as context records. This is experimental. It was written for version 0.13, and
Entire can change its format at any time.

Entire keeps its checkpoints in your clone, under `refs/entire/…` or, in older
versions, on the branch `entire/checkpoints/v1`. Slath doesn’t accept them in a
push, because everybody who clones the repository would then get them. First,
an admin of the repository allows the upload with **Accept Entire checkpoints**
under **Settings → General → Agents** (`context_entire_import`). Then run this
in your clone. It uploads every session of the latest checkpoint, here for
merge request 12, and needs [jq](https://jqlang.org) and a token with
`repo:write` in `SLATH_TOKEN`:

```sh entire-upload
ref=$(git for-each-ref --sort=-creatordate --count=1 \
  --format='%(refname)' refs/entire/checkpoints/)
tree="$ref:"
for n in $(git ls-tree --name-only "$tree" | grep -E '^[0-9]+$'); do
  git show "$tree$n/metadata.json" > session.json
  git show "$tree$n/transcript.jsonl" > transcript.jsonl
  git show "$tree$n/prompt.txt" > prompt.txt
  jq -n --slurpfile session session.json \
    --rawfile transcript transcript.jsonl --rawfile prompt prompt.txt \
    '{session: $session[0], transcript: $transcript, prompt: $prompt,
      binding: {merge_request: 12}}' |
    curl -sS --fail-with-body -X POST \
      -H "Authorization: Bearer $SLATH_TOKEN" \
      -H "Content-Type: application/json" --data-binary @- \
      https://slath.example.org/api/v1/repos/acme/app/context-records/import/entire
done
```

If you have an older version of Entire, set `tree` to the folder of the
checkpoint on its branch, for example
`tree=entire/checkpoints/v1:a1/b2c3d4e5f6/` for the checkpoint `a1b2c3d4e5f6`.

Slath makes a normal record from each session, so everything above applies to
it as well. It checks all of the session for secrets, including parts that
don’t end up in the record.
