<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: AGPL-3.0-or-later
-->

# Getting around

## Your work

Once you're signed in, Slath starts on **Your work**: what waits on you,
in three groups, the most urgent first.

- **Review requests**: open merge requests asking for your review,
  directly or through one of your teams.
- **Your merge requests**: your open merge requests, ready to merge
  first, then those blocked, then those waiting.
- **Assigned issues**: open issues assigned to you.

Each group of merge requests has a readiness bar: green for ready, red for
blocked, gray for waiting, with the count of each next to it. Each row
says in words what its icon shows, such as "Ready to merge" or "2 of 3
checks failed". Next to the groups, **Starred** and **Recent** list the
repositories you starred and those you opened lately; only you see them.
A repository you can no longer read drops off the page.

**Explore**, the list of every repository you can see, is in the side
menu, at `/-/explore`. Without an account, Slath starts on Explore.

## The top bar

The bar at the top of every page holds:

- **Search or jump to…** (**Ctrl+K**, **⌘K** on a Mac): find any of the
  page's actions by name, or search for what you typed: it's the last
  entry, and Enter takes it when nothing else matches. Without scripts,
  it opens the search page. On phones it shows as a magnifier.
- **Review requests** and **Notifications**, each with a count: merge
  requests waiting for your review, and unread notifications. Above 99,
  the count shows as 99+.
- Your picture, which opens the account menu: your profile,
  **Settings**, **Admin** for administrators, the appearance (theme and
  density), and **Sign out**. Signed out, the bar has the appearance
  menu and **Sign in** instead.

## Switching repositories

The name at the top of the side menu, such as a repository's
`owner / name`, opens the switcher: **Go to** the repository's front page,
your **Starred** and **Recent** repositories, and **All repositories**
(Explore). The palette (**Ctrl+K**) lists the same repositories, so you
can type part of a name and press Enter. Without scripts, the switcher
offers **Your work** and **All repositories**, which list them.

## Stars

**Star** in a repository's header, next to **Watch**, marks the repository
so you find it again: Your work, the switcher, and the palette list it.
Choose **Unstar** to remove the mark. A star is private: nobody else sees
whom or what you starred, and repositories show no star count. Starring
doesn't change your notifications; that's what **Watch** is for.

If you lose access to a starred repository, it's no longer listed; when
you get access back, it's listed again.

Through the API, `GET /api/v1/user/starred` lists your starred
repositories, and `PUT` or `DELETE /api/v1/user/starred/{namespace}/{repository}`
stars or unstars one. Tokens need `user:read` to list and `user:write` to
change stars, and `repo:read` as well for private and internal
repositories.
