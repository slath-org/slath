<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Writing texts

Issues, merge requests, comments, and release notes are written in Markdown, a
simple way to format text with ordinary characters. You don’t need to know it,
because the editor can show the formatting while you type.

## The editor

The editor has two ways to work, and the button next to the toolbar switches
between them. With **Rich text** you see bold words, lists, and tables as they
will look. With **Markdown** you see and edit the source, with its markup in
color. Slath remembers which one you prefer. If you open a text that the rich
editor would have to rewrite, it shows you the source instead and says so, and
what you don’t change stays exactly as it was.

**Preview** shows the text as others will see it. The toolbar’s tooltips name
the shortcut of each button, such as Ctrl+B for bold, and **?** lists them all.
These two save the most time:

- **Ctrl+Enter** sends the form.
- **Ctrl+Shift+Enter** in a comment also closes the issue or merge request, or
  reopens a closed one. If you haven’t written anything, it only does that.

On a Mac, use ⌘ instead of Ctrl. The Tab key always takes you out of the editor,
so you never get stuck in it with a keyboard.

If you leave a page before you’ve sent your text, it’s still there when you come
back. It’s kept in your browser only, and signing out removes it. Without
JavaScript, you get a plain text box that takes the same Markdown.

## Pointing to people and things

Some short forms become links. When you type the first character of one, the
editor suggests what you could mean:

| You write | It links to |
|---|---|
| `#12` | Issue or merge request 12 of this repository |
| `acme/web#12` | The same in another repository |
| `@sam` | A person, who gets a [notification](notifications.md) |
| `@acme/backend` | A team, whose members get one |
| `~bug`, `~"needs review"` | A label |
| `%v1.0`, `%"Q3 cleanup"` | A milestone |
| `3f2a9c1d0e`, `acme/web@3f2a9c1d0e` | A commit, by at least 7 characters of its ID |

If you paste the address of an issue or a commit of this server, the editor
turns it into the short form.

A link to an issue or a merge request shows its title and whether it’s open. The
other side gets a line “mentioned this in” that leads back to your text. Both
only show for people who can read what’s on the other end. For everybody else,
the short form stays plain text, so mentioning a private repository doesn’t give
away that it exists. A team’s name only becomes a link for members of its
organization.

On a server where anybody can create an account, the editor suggests all people
only if you have a role in the repository. Otherwise it suggests those who have
already taken part in it.

## Notices, code, and lists

Besides headings, links, and tables, Markdown knows a few things that are easy
to miss.

A quote that starts with a kind in brackets becomes a notice with its own color
and icon. The kinds are `NOTE`, `TIP`, `IMPORTANT`, `WARNING`, and `CAUTION`:

```markdown
> [!WARNING]
> This deletes the old table.
```

Code gets its colors if you name the language after the opening fence, for
example `rust`, `py`, or `sql`. A list item that starts with `[ ]` or `[x]` gets
a checkbox. Diagrams are only drawn in files of the repository
([Diagrams](code.md#diagrams)), not in issues and comments.

## Attaching files

You can attach a file with the paper clip, by pasting it, or by dropping it on
the editor. PNG, JPEG, GIF, and WebP images show in the text. Animated images
and everything else, such as SVG and PDF files, become links to download. A file
can have up to 25 MiB, unless the administrators have changed that.

Before Slath stores an image, it removes what your camera or program has
written into it, such as the place where a photo was taken. It also checks this
part for secrets: if there’s a token or a key in it, Slath refuses the image,
so you can clean it up and try again. If the repository’s [push
protection](../admin/push-protection.md) is only set to warn, you get a warning
instead. Slath can’t tell what a picture shows, though. Look at a screenshot
before you attach it, because a password in it stays readable.

Only people who can read the repository can open its attachments.

If a picture shows something that it shouldn’t, choose **Remove image** below
it. You see this button for your own images, and for all of them if you’re an
administrator of the repository. The image is gone for everybody at once, and
its place says who removed it. Only backups that were made before still contain
it.

## For programs

Programs can upload a file with
`POST /api/v1/repos/{ns}/{repo}/attachments` as `multipart/form-data`, with the
file in the part `file`. The answer contains the address and the Markdown that
shows it. `DELETE /api/v1/repos/{ns}/{repo}/attachments/{id}` removes a file.
Both need a token with `issues:write`.

`GET /api/v1/repos/{ns}/{repo}/references` gives the same suggestions as the
editor. Set `kind` to `user`, `team`, `item`, `label`, or `milestone`, and `q`
to what has been typed. With `item`, the number of an issue or merge request,
the people who take part in it come first. You get up to 10 suggestions, only
from what you can read, and you can ask 60 times a minute.
