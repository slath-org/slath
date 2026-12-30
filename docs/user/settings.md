<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: AGPL-3.0-or-later
-->

# Your settings

## Your name and picture

Under **Settings → Profile**, you can add a display name of up to 100
characters. It stands at the top of your page, above your username. The username
itself can't be changed yet.

You can also upload a picture there, as a PNG, JPEG, or WebP file of up to
5 MiB. Slath cuts it to a square and leaves out what the file says about you,
such as the place where a photo was taken. Without a picture, you get a pattern
made from your username. An organization's owners do the same in its settings.

## Appearance and time zone

**Settings → Appearance** holds how Slath looks for you. The choices belong
to your account, so they follow you to every device you sign in on.

![The appearance settings: the theme (System, Light, or Dark), the density, the code font size, the time zone, and the tool that commands are shown for.](images/appearance-light.webp "Settings → Appearance")

- **Theme**: System (follows your device), Light, or Dark.
- **Density**: Comfortable or Compact. Compact has less padding; text and
  touch targets keep their size.
- **Code font size**: 12 to 20 pixels, for code, diffs, and commands.
- **Time zone**: the zone pages and emails show times in.
- **Commands for**: whether pages show checkout and conflict commands for
  Git or for jj. Automatic follows what your recent pushes came from. See
  [Merge requests](merge-requests.md).
- **Keyboard shortcuts**: All, or Only with Ctrl or ⌘. See
  [Keyboard shortcuts](#keyboard-shortcuts).

Menus, folded sections, and buttons have small transitions, and a new
page's content settles in quickly while the top bar and side menu stay as
they are. If your device asks for reduced motion, Slath shows every
change at once instead; loading signs still appear, standing still.

## Time zones

Until you choose one, times are in UTC. When you open the page, it
proposes the zone of the device you're using ("Proposed from this device:
Europe/Berlin"); nothing changes until you save. The list is the IANA time
zone database built into Slath, by region; `Etc` holds fixed offsets such
as UTC−12.

With a zone chosen:

- Pages show times in it, correct across daylight saving changes:
  recent ones as "3 hours ago", older ones as a date ("14 Nov 2026"),
  with the exact time and the zone's abbreviation or offset in a tooltip
  ("2026-11-14 10:05 CET", "2026-11-14 14:50 UTC+05:45").
- Emails Slath sends you, such as security notices, use it too.
- Dates without a time, such as a milestone's due date, are calendar
  dates: the same day for everyone, whatever their zone.
- The API always returns times in UTC (RFC 3339), whatever your setting.
- Scheduled work, such as an instance's daily backup, runs at a time
  stated in UTC.

## Keyboard shortcuts

Press **?** on any page, or choose **Keyboard shortcuts** at the foot of
the page, for the list of all shortcuts by where they work.

Press **Ctrl+K** (**⌘K** on a Mac), or **Search or jump to…** in the bar at
the top, to find any of the page's actions by name: the links and buttons
of the top bar, the side menu, the tabs, the page heading, and the foot
of the page, and every control with a shortcut, with its keys. Type part
of a name to narrow the list, choose with the arrow keys, and press Enter.
It does exactly what that link or button does. In the Markdown editor,
Ctrl+K still adds a link. Some are a
single key, such as **j** for the next change of a
stack or **n** for the next change in a diff. They act only where they're
listed, never while you type in a field, and every one of them has a
button that does the same.

If you use speech input, or keys get pressed by mistake, choose **Only
with Ctrl or ⌘** under **Keyboard shortcuts**, or **Turn off single-key
shortcuts** at the end of the list: single keys then do
nothing, and shortcuts with Ctrl or ⌘, such as Ctrl+Enter to send a
comment, keep working. Without an account, the choice is kept in a cookie
of your browser.

## Reporting something

On a server where anybody can make an account, the flag next to an issue, a
merge request, a comment, or a repository reports it to the administrators of
the server. For an account, it's under "More actions" on its page. Say what's
wrong, and what they should know about it. They see the text as it was when you
reported it, even if it's changed later. Whoever wrote it isn't told.

Reporting the same thing again changes what you said about it.

To stop somebody in your own repositories, [block them](#blocking-somebody).
For a security problem in a project, use its
[private reports](private-reports.md) instead.

## Blocking somebody

Under **Settings → Blocked accounts**, or with **More actions → Block…** on
somebody's page, you stop an account that you want nothing to do with:

- In your repositories, it can only read, even if it has a role there. That
  covers issues, comments, merge requests, forks, and pushes, on the web, in
  the API, and with Git. An open merge request of theirs takes no new
  commits, except from people with write access to your repository.
- In all repositories, you get no notification and no email about what it
  does, and it can't assign you or ask you for a review.
- Its bots are blocked with it.

If they try something, they read that the owner has blocked them. Nobody else
learns of it, and only you see your note. When you unblock them, their roles
count again.

The owners of an organization do the same for its repositories, at **Blocked
accounts** in the menu of the organization. A member can be blocked, but not
an owner.

Whoever has blocked an account can still see what it writes in repositories
of others. Site administrators can't be stopped by a block.

With the API, for yourself or for an organization (`/orgs/acme/blocks/…`):

```sh
curl -X PUT -H "Authorization: Bearer $TOKEN" \
  -H "Content-Type: application/json" -d '{"note": "Spam"}' \
  https://git.example.org/api/v1/user/blocks/mallory    # user:write
```

A refused request answers `403` with the code `blocked`.

## Deleting your account

At the end of **Settings → Profile**, **Delete account…** opens a page
that says first what deleting changes, then asks you to type your
username. It's refused while you own a repository or are the only owner
of an organization; the page links to each one so you can delete the
repository, or give the organization another owner. A repository can't be
moved to somebody else yet ([Renaming](repositories.md#renaming) says what
you can do instead). The only active
administrator of a server makes someone else an administrator first.

Deleting removes your profile, email addresses, password, second factors,
sessions, tokens, and SSH keys, and you leave every organization and
team. What you wrote stays, shown as a deleted user's, and your username
stays reserved. Your bots stop, the work orders you delegated end, and
the merge requests you answer for wait until someone with write access
takes responsibility; the page lists each of these before you confirm.
