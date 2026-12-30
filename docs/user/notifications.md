<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Notifications

Slath tells you when something happens that you probably want to know about. The
messages collect behind the bell at the top of every page, and if your server
sends email, you can get them there, too.

## What you hear about

You're notified about an issue or a merge request if

- somebody assigns it to you or asks you to review it,
- somebody mentions you or one of your teams,
- you opened it, commented on it, or reviewed it,
- you watch it or its repository.

After that, you hear about new comments, and when it's closed or reopened. For
a merge request, you also hear about reviews, new revisions, when it's ready,
and when it's merged. If you're asked for a review, you hear about it only when
the merge request is ready, so not while it's a draft or while [a bot is still
working on it](bots.md#iterating-merge-requests). If you don't answer, you get
a [reminder](reviewing.md#asking-for-a-review) after a few days. You never get
a message about something you did yourself.

## Watching

**Watch** at the top of a repository tells you about all its issues and merge
requests. You watch a repository automatically if you created it. **Unwatch**
brings you back to hearing only about those you take part in.

You find the same button at the top of every issue and merge request. There,
**Unwatch** silences it, even if you opened it or watch the whole repository.
In a repository with [projects](projects.md#watching-a-project), you can also
watch just one of them.

## Your inbox

The inbox (`/-/notifications`) has one entry for each issue and merge request,
with the reason why you got it. When something new happens there, the entry
becomes unread again and moves to the top. Opening the issue or merge request
marks the entry as read. You can also do it with the check mark next to it, or
with **Mark all read** for all of them. Under **All** you find those you've
already read.

## Email

If the server sends email and you've confirmed your address, you also get each
message there. The mails about one issue or merge request form one conversation
in your mail program, and each contains a link that stops the mails about it. To
turn email off altogether, go to **Settings → Notifications**.

## Privacy

Slath checks whether you can still read the repository when it writes a
notification, again before it sends the email, and once more when you open the
inbox. If you lose access, you hear nothing more, and older entries disappear.

If you've [blocked](settings.md#blocking-somebody) an account, you aren't
notified about anything it does.

## For programs

`GET /api/v1/notifications` lists the unread ones, or all of them with
`all=true`, for a token with `user:read`. Entries of private and internal
repositories are only included if the token has `repo:read`, too.
`PATCH /api/v1/notifications/{id}` with `user:write` marks one as read or
unread.
