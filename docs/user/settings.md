<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: AGPL-3.0-or-later
-->

# Your settings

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

## Deleting your account

At the end of **Settings → Profile**, **Delete account…** opens a page
that says first what deleting changes, then asks you to type your
username. It's refused while you own a repository or are the only owner
of an organization; the page links to each one so you can transfer or
delete it, or give the organization another owner. The only active
administrator of a server makes someone else an administrator first.

Deleting removes your profile, email addresses, password, second factors,
sessions, tokens, and SSH keys, and you leave every organization and
team. What you wrote stays, shown as a deleted user's, and your username
stays reserved. Your bots stop, the work orders you delegated end, and
the merge requests you answer for wait until someone with write access
takes responsibility; the page lists each of these before you confirm.
