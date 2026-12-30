<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: AGPL-3.0-or-later
-->

# Your settings

You find your settings in the menu behind your picture. This guide covers how
Slath looks for you, who can bother you, and how to delete your account. SSH
keys, tokens, and everything else about signing in have [a guide of their
own](connecting.md), and so do [notifications](notifications.md).

## Your name and picture

Under **Settings → Profile**, you can add a display name of up to 100
characters. It stands at the top of your page, above your username. The
username itself can't be changed yet.

You can also upload a picture there, as a PNG, JPEG, or WebP file of up to 5
MiB. Slath cuts it to a square and leaves out what the file says about you,
such as the place where a photo was taken. Without a picture, you get a pattern
made from your username. An organization's owners do the same in its settings.

## Appearance

The choices under **Settings → Appearance** belong to your account, so they're
the same on every device.

![The appearance settings: the theme (System, Light, or Dark), the density, the code font size, the time zone, and the tool that commands are shown for.](images/appearance-light.webp "Settings → Appearance")

| Setting | What it changes |
|---|---|
| Theme | Light, dark, or whatever your device uses |
| Density | With **Compact**, there's less space between things, so more fits on the screen. Text and buttons keep their size |
| Code font size | The size of code, diffs, and commands, from 12 to 20 pixels |
| Time zone | The zone in which you see times, see [below](#time-zones) |
| Commands for | Whether pages show commands for Git or for jj. **Automatic** looks at what you've pushed with lately |
| Keyboard shortcuts | Whether single keys do something, see [below](#keyboard-shortcuts) |

If your device is set to reduce motion, Slath leaves out its small animations.

## Time zones

Until you choose a time zone, you see all times in UTC. When you open the page
for the first time, it suggests the zone of your device, but nothing changes
until you save.

From then on, pages and emails use your zone, and Slath takes care of daylight
saving time. You see recent times as "3 hours ago" and older ones as a date. If
you point at one, you see the exact time and the zone. A date without a time,
such as the due date of a milestone, is the same day for everybody. The API
always returns times in UTC.

## Keyboard shortcuts

Press **?** on any page to see all shortcuts and where they work. Some are a
single key, such as **j** for the next change of a stack or **n** for the next
change in a diff. They never act while you're typing in a field, and for each
of them, there's also a button.

If you use speech input or often press keys by mistake, choose **Only with Ctrl
or ⌘** under **Settings → Appearance**, or **Turn off single-key shortcuts** at
the end of the list. Shortcuts such as Ctrl+Enter keep working. Without an
account, your browser remembers this in a cookie.

## Reporting something

If the server lets anybody create an account, you'll sooner or later see spam
or worse. A flag next to issues, merge requests, comments, and repositories
reports it to the people who look after the server. For an account, it's under
**More actions** on its page. Tell them what's wrong. They see the text as it
was when you reported it, even if somebody changes it later, and whoever wrote
it doesn't learn about your report. If you report the same thing again, this
replaces what you said before.

To keep somebody out of your own repositories, [block
them](#blocking-somebody). If you've found a security problem in a project, use
its [private reports](private-reports.md) instead.

## Blocking somebody

If you want nothing to do with an account, block it, either under **Settings →
Blocked accounts** or with **More actions → Block…** on its page. From then on:

- In your repositories, this account can only read, even if it has a role
  there. That covers issues, comments, merge requests, forks, and pushes. If it
  already has an open merge request, only people with write access to your
  repository can still add commits to it.
- In all other repositories, you aren't notified about anything it does, and it
  can't assign you or ask you for a review. You can still see what it writes
  there.
- Its bots are blocked, too.

If the blocked person tries something, they read that the owner has blocked
them. Nobody else learns about it, and only you see the note that you can add.
When you unblock them, they have their roles back.

The owners of an organization can do the same for its repositories, under
**Blocked accounts** in its menu. They can also block members, but not other
owners. The administrators of the server can't be stopped by a block.

Programs can do this for you, or for an organization with
`/api/v1/orgs/acme/blocks/…`:

```sh
curl -X PUT -H "Authorization: Bearer $TOKEN" \
  -H "Content-Type: application/json" -d '{"note": "Spam"}' \
  https://git.example.org/api/v1/user/blocks/mallory    # user:write
```

What a blocked account tries through the API is answered with `403` and the
code `blocked`.

## Deleting your account

You find **Delete account…** at the end of **Settings → Profile**. Before
anything happens, the page tells you what will change, and you have to type
your username.

It doesn't work while you own a repository or are the only owner of an
organization. The page links to each of them, so you can delete the repository
or give the organization another owner. You can't move a repository to somebody
else yet ([Renaming](repositories.md#renaming) says what you can do instead).
If you're the only administrator of the server, make somebody else one first.

Slath then removes your profile, email addresses, password, second factors,
sessions, tokens, and SSH keys, and you leave all organizations and teams. What
you've written stays, but it shows as written by a deleted user. Nobody else
can take your username. Your bots stop, and so do the work orders that you've
given to one. If you were responsible for a bot's merge request, it waits until
somebody else with write access takes over.
