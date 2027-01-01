<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Getting around

## Your work

After you’ve signed in, Slath starts with **Your work**. It shows what’s
waiting for you, the most urgent first: merge requests that somebody wants you
to review, your own merge requests, and the issues that are assigned to you. If
a team of yours is asked for a review, that counts, too.

![Your work for Sam: a review request that is ready to merge, Sam’s own draft merge request, which waits, no assigned issues, and the repository Sam opened lately.](images/your-work-light.webp "Your work: review requests, your merge requests, and assigned issues")

The bar above a group shows how its merge requests are doing. Green ones are
ready, red ones are blocked, which means that somebody has to do something, and
gray ones are waiting, for example for a check. Below the bar, you see the
first ten, and the tabs next to **Overview** have the whole lists. There, merge
requests are sorted by the same three groups, so you find what you can merge
right away at the top. Each row also says in words what its icon means, such as
“Ready to merge” or “2 of 3 checks failed”.

![The open merge requests of acme/storefront in three groups: one ready to merge, one waiting for an approval, and a draft.](images/merge-request-list-light.webp "A repository’s merge requests, grouped by readiness")

Next to these groups, you find the repositories that you’ve [starred](#stars)
and those you’ve opened lately. Nobody else can see these lists.

**Explore** in the side menu (`/-/explore`) lists all repositories that you can
see. Without an account, Slath starts there.

## The top bar

At the top of every page, you find:

- **Search or jump to…**, which also opens with **Ctrl+K** (**⌘K** on a Mac).
  Type a part of what you’re looking for, such as a button on this page, a
  place, or one of your starred or recent repositories, choose with the arrow
  keys, and press Enter. If nothing fits, the last entry searches for your
  words. On a phone, it’s the magnifier.
- Two counters, one for merge requests that wait for your review, and one for
  unread [notifications](notifications.md).
- Your picture. It opens a menu with your profile, your
  [settings](settings.md), the theme, and **Sign out**. If you look after the
  server, you also get to the administration from here.

## Switching repositories

The name at the top of the side menu, such as `owner / name`, opens a list with
your starred and recent repositories, so you can go from one to another in two
clicks. You can also press **Ctrl+K** and type a part of the name.

## Finding your way back

On a page deep inside a repository, a line above the heading shows where you
are, for example **Issues** above an issue, or the folders above a file. Each
part is a link. On a phone, only the nearest one is shown, with an arrow back.

In menus and tabs, the place where you are is bold and has a colored line next
to it.

## Getting somewhere with two keys

If you like to keep your hands on the keyboard, press **g** and then one of
these keys:

| Keys | Where they take you |
|---|---|
| **g** **r** | To your review requests |
| **g** **n** | To your notifications |
| **g** **c** | To the code of the repository you’re in |
| **g** **i** | To its issues |
| **g** **m** | To its merge requests |

They only work while you aren’t typing in a field, and you can [turn them
off](settings.md#keyboard-shortcuts). Press **?** to see all shortcuts.

## Stars

A star is a bookmark for a repository. Choose **Star** at the top of it, and
you find it again under **Your work** and in the list for switching. Nobody
else can see your stars, and repositories don’t show how many they have. If you
want to hear what happens in a repository, use **Watch** instead
([Notifications](notifications.md)).

If you lose access to a repository, it disappears from your lists, and it comes
back if you get access again.

## For programs

`GET /api/v1/user/merge-requests` lists your open merge requests, or with
`?role=reviewer` those that wait for your review, and `GET /api/v1/user/issues`
the issues assigned to you, in the same order as on the page.
`GET /api/v1/user/starred` lists your stars, and `PUT` or
`DELETE /api/v1/user/starred/{namespace}/{repository}` sets or removes one. A
token needs `user:read` to read and `user:write` to change stars, and also
`repo:read` if private and internal repositories should be included.
