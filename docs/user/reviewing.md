<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Reviewing

This guide is about looking at the changes of others: finding what waits for
you, reading it, saying what you think, and what your approval counts for. It
also explains what to do if there's nobody else who could review your own work.

## Finding what to review

If somebody asks you for a review, you get a notification, and the merge
request appears under **Review requests**. You find these next to the
notifications and as a tab of Your work.

The list of merge requests in a repository is sorted by what has to happen
next, so what's ready to merge is at the top. With **View**, you choose a part
of it:

| View | What it shows |
|---|---|
| Review requests | Those that wait for you or one of your teams |
| Mine | Those that you've opened |
| Ready to merge | Those that have everything they need |
| Stalled | Those where nothing has happened for a while, normally 14 days. The admins can change this under **Settings → General → Merge requests** |
| AI observed, AI claimed | Those with [help by AI](#how-much-ai-has-helped), as Slath has seen it, or as somebody says |
| Review after landing | What has landed without a full review, and [nobody has looked at yet](merge-requests.md#review-after-landing) |

You can combine a view with filters, for example for a label or a
[project](projects.md). If you need the same list often, open **Save this
view** below the filters and give it a name. You then find it at the top of the
menu, and nobody else sees it.

## Reading the changes

A merge request has a tab **Files** with everything that it changes, and a tab
**Changes** where you can go through it commit by commit. The second is often
easier, because each commit is a step with a purpose of its own
([Changes](merge-requests.md#changes)).

- Mark a file as read with **Mark viewed**. It then folds up, and only opens
  again if it changes. You can also do this for a single part of a file. If
  there's a new revision, you only have to read what's new, even if the author
  has rebased. Nobody else sees what you've marked.
- **Next unviewed file** and **Next unresolved thread** take you to what's
  left. With the keyboard, press `v` and `t`, or `n` and `p` for the next and
  the previous change.
- Between the changes, **12 unchanged lines** shows you what the diff leaves
  out. Each change also says which function it's in.
- **Split** shows the old and the new text side by side, if your window is wide
  enough. **Ignore whitespace** leaves out changes to spaces and indentation.
- What you probably don't want to read is folded, with the reason: renamed
  files, files with changes only in whitespace, binary files, and generated
  ones. **Load diff** opens them. A repository can mark files as generated in
  its `.gitattributes`, with `linguist-generated` or `slath-generated`.

If you'd rather read the code in your editor, **Check out** has the commands
for that ([Checking out a merge
request](merge-requests.md#checking-out-a-merge-request)).

## Commenting on lines

In the tab **Files**, choose a line number to write about this line. If you
mean several lines, set the last one in the form. This starts a thread, and
others can answer in it.

![The diff of a new migration with a thread on line 4: noor asks for an index on expires_at, and the lines below, added in the next revision, create it.](images/line-comment-light.webp "A thread on a line of the diff")

If you have several comments, collect them with **Add to my review**. Nobody
sees them until you send your review, so the author gets one message and not
ten.

When the matter is settled, the author of the merge request, whoever has
started the thread, or anybody who can push chooses **Resolve thread**. A rule
for the branch can require this for all threads before the merge.

If a new revision comes in, a thread moves along with its lines. If the lines
have changed, it's marked as outdated and stays in the conversation, because it
would otherwise stand next to something that it isn't about.

A bot can't resolve your thread. It can only mark it as addressed, and you
decide whether that's right. To help you, Slath says whether the lines have
changed since then.

In the conversation, **Show** narrows the list to the unresolved threads or to
your own, and **Jump to newest** takes you to the end. If you've been there
before, a line shows where the new part starts.

## Suggestions

If you know how it should read, write it down as a suggestion. It replaces the
lines that you comment on:

````text
Shorter:

```suggestion
let total = items.len();
```
````

The author, and everybody else who can push to the branch, can take it over
with **Apply suggestion**. To apply several at once, collect them with **Add to
batch**, and then choose **Apply batch**. There are two ways to do this:

- As a new commit on top.
- Folded into the commit that has introduced the lines. The history then looks
  as if it had been right from the start. This only works if the lines come
  from a single commit, and if the branch allows force pushes.

In both cases, the commit names whoever has made the suggestion, the threads
are resolved, and there's a new revision. If you're the author, fetch it before
you go on: with Git, `git pull --rebase`, and with jj, `jj git fetch`. If the
lines have changed since the suggestion was made, it can't be applied anymore.

## Saying what you think

Below the conversation, you decide: **Comment**, **Approve**, or **Request
changes**. This also sends the comments that you've collected. What counts is
your latest approval or request for changes. The author can only comment.

If you think that it's good, but somebody else should have the last word, open
**More ways to review**, name them under **Who decides**, and choose **Approve,
let them decide**. Your approval is visible, but it doesn't count, and the
other person is asked for a review.

### What an approval counts for

A [rule for the branch](branch-rules.md) says how many approvals a merge
request needs, and whether they have to come from certain people. Each change
needs them, and the card at the top says which one still lacks something. In
the API, you can also approve a single change.

If the author pushes again, your approval stays as long as the changes have
only been rebased. Slath repeats the rebase to make sure of this. If anything
else is different, even an indentation, your approval doesn't count anymore,
and you're offered a comparison with what you've approved.

Your approval also says how much of it you had marked as viewed at this moment,
for example "12 of 15 files". So mark the files before you approve.

If a merge request changes files that decide what's checked or what agents are
told, a person with the Maintain role has to approve it, too, on every
protected branch ([Sensitive paths](bots.md#sensitive-paths)).

## Asking for a review

Under **Ask for reviews**, enter a name or a team (`organization/team`). The
card then shows whom the merge request is waiting for and for how long. If
somebody has requested changes, it waits for the author.

If nobody answers, Slath reminds them after 2 days and again after 7 days, and
tells the author. The admins of a repository can choose other days under
**Settings → General → Merge requests → Remind after (days)**, or none.

## Who answers for a merge request

Somebody has to answer for every change, also if a bot has written it. If a
person has opened the merge request, it's them. If a bot has opened it for a
[work order](work-orders.md), it's whoever has delegated the work, and
otherwise the owner of the bot. For a bot that belongs to an organization,
there's nobody at first. Somebody with write access then has to choose **Take
responsibility** before the merge request can be marked as ready or merged.

The approval of this person doesn't count, just like that of an author. So if
approvals are required, somebody else always has to look at the work of a bot.

If you want to pass it on to somebody else, choose **More → Hand over
responsibility**. They have to accept it first. If somebody loses their write
access, nobody answers for their open merge requests anymore, until somebody
takes them over.

### Reviewing a bot's work

If you answer for what a bot has written, you can say that you've looked at it,
with **Review as the accountable person**. This isn't an approval. It only
counts if a [review tier](merge-requests.md#review-tiers) of the branch asks
for it (`needs accountable review`), and only for changes that the bot has
written.

## Working alone

If you're the only one who works on a repository, you can simply push to
`main`. If you want your changes to go through a merge request anyway, for
example so that the checks run first, there's a problem as soon as you protect
the branch: your own approval doesn't count, and there's nobody else.

For this, there's the option **Only one maintainer: their own review counts**
in the rule for the branch. Look at your changes, and then choose **Review as
the only maintainer**. This counts for the revision that you've looked at, so
if you push again, look at it again. If you change a file that decides what's
checked, or if there are hidden characters in the code, you also have to mark
every file as viewed first. The history says that you've reviewed your own
work, and doesn't call it an approval.

As soon as a second person has write access, this option has no effect anymore,
and you need their approval. The page for giving access tells you when that
happens.

Checks need a small detour as well. A status that you report yourself never
counts, because an agent that uses your token could otherwise confirm its own
work. So create a [bot](bots.md) for your CI system, give it a token with
`statuses:write`, and name it in the rule, for example `ci by my-ci`. If you
use Slath's CI, you don't have to do this. The bot may only report results. If
it pushes to a merge request, its status doesn't count there.

## How much AI has helped

The section **AI involvement** of a merge request says what's known about this.
It keeps apart what Slath has seen itself and what somebody says:

- **Seen by Slath**: commits that a bot has pushed, or that Slath has written
  for a bot, and the [context records](briefs.md#context-records) of agents.
- **Disclosed**: what the author says about the code, the tests, the
  documentation, and the review. For each, it's None, Assisted, or Generated.
- **Commit trailers**: lines in the message of a commit such as `Assisted-by`,
  or `Co-authored-by` with the address of a known agent. Everybody can write or
  leave out such a line.

If you've opened the merge request, choose **Disclose AI involvement** to say
it. A repository can require this before the merge, from everybody or only from
people outside (**Settings → General → Merge requests → Disclosure of AI
involvement**, or `ai_disclosure` in the API). "None" is also an answer. It
never replaces an approval or a check.

For merge requests from before version 0.4.0, less is known, because Slath
didn't record it yet.

## For programs

All of these are below `/api/v1/repos/{ns}/{repo}/merge-requests/{n}`:

| Request | What it does |
|---|---|
| `POST …/reviews` | Sends a review: `{"verdict": "approve"}`. With `"change": "<its ID>"`, it's only for one change, and with `"defer_to": "bob"`, Bob decides. `accountable_review` is the review by whoever answers for it, or by the only maintainer |
| `GET …/threads` | Returns the threads, with `?resolved=false` only the open ones |
| `POST …/threads` | Starts a thread with `path`, `side`, `line_start`, and `line_end`. With `pending`, it waits for your review |
| `POST …/threads/{id}/comments` | Answers with `body`, and with `resolve` also resolves the thread |
| `PATCH …/threads/{id}` | Resolves it with `{"resolved": true}` |
| `PUT …/threads/{id}/addressed` | Marks it as addressed, and `DELETE` removes the mark |
| `POST …/suggestions/apply` | Applies suggestions: `{"comments": ["<the comment's ID>"], "mode": "commit", "expected_head_oid": "<head>"}`, or with the mode `fold` |
| `POST …/accountable/{step}` | Changes who answers for it. The steps are `take`, `handover` with `{"to": "bob"}`, `accept`, `decline`, and `withdraw` |
| `GET …/involvement`, `POST …/disclosure` | Returns what's known about AI, and says how much it has helped |
| `GET …/ledger` | Returns every decision about reviews: which approvals were kept, which weren't, and why |

Diffs also come as plain text, for example for `git apply` and `git am`. You
need `repo:read` if the repository is private:

| What | In the browser | Through the API |
| --- | --- | --- |
| A commit's diff (against its first parent) | `/<ns>/<repo>/commit/<oid>.diff` | `GET /api/v1/repos/<ns>/<repo>/commits/<oid>/diff` |
| A commit as a patch mail | `/<ns>/<repo>/commit/<oid>.patch` | `GET /api/v1/repos/<ns>/<repo>/commits/<oid>/patch` |
| A merge request's diff (current revision, from its merge base) | `/<ns>/<repo>/merge-requests/<n>.diff` | `GET /api/v1/repos/<ns>/<repo>/merge-requests/<n>/diff` |
| A merge request's commits as patch mails | `/<ns>/<repo>/merge-requests/<n>.patch` | `GET /api/v1/repos/<ns>/<repo>/merge-requests/<n>/patch` |
