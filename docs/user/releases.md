<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Releases

A release gives a tag a title, notes, and files to download. The latest one
is on the front page of the repository. All of them are on the **Tags** tab
under **Releases**.

```mermaid
flowchart LR
    accTitle: The life of a release
    accDescr: A pushed tag gets a draft, which people, bots, and CI jobs prepare. A person or a CI job publishes it, and then its files stay as they are. A maintainer can withdraw it, which removes its files.
    Tag["Tag"] -->|"New release"| Draft["Draft<br/>only for those who can write"]
    Draft -->|"Publish"| Published["Published<br/>final, for everyone who reads"]
    Published -->|"Withdraw"| Withdrawn["Withdrawn<br/>without files, with a reason"]
```

## Making one

You need write access.

1. Push the tag.
2. Open **Tags**, then **Releases** and **New**, and choose the tag. Notes
   are Markdown.
3. On the page of the draft, add files. You can add several at once.
4. Select **Publish**.

A prerelease is for those who want to try a version early. It's listed, but
it's never the latest release.

A [CI job](../ci/releases.md) can do all of this when you push a tag. A bot
can prepare a draft, and a person publishes it.

## What stays as it is

Once a release is published, nobody can change its files, not even an
administrator of the repository. Whoever downloads a file today gets the
same bytes as someone last month.

- **Notes and title** can be corrected. The page then says when.
- **The tag** may be moved or deleted later. The page says so, and the
  release keeps the commit that it was made of.
- **If something is wrong** with a release, make a new one. A maintainer can
  also withdraw the old one under **Edit**: that removes its files for good
  and shows everyone the reason. The tag never gets another release.

## Downloading

Every file has an address that never leads to another one:

`https://git.example.org/acme/tool/releases/download/v1.2.0/tool.tar.gz`

These addresses always lead to the latest release that isn't a prerelease:

| Address | Leads to |
| --- | --- |
| `…/releases/latest` | its page |
| `…/releases/latest/download/tool.tar.gz` | its file with this name |

With `curl`, add `-L`, since these two redirect. Who can read the repository
can download. For a private one, a script gets files from the
[API](../api/openapi.json) with a token:
`/api/v1/repos/acme/tool/releases/latest` lists them, and
`…/releases/<id>/assets/<name>` has the content.

**Check what you have downloaded** on the page of a release has a command
that compares files with the SHA-256 the server has recorded. It tells you
that a file has arrived intact. To prove who built it, sign your files, for
example with the [identity of a CI job](../ci/identities.md).

## Finding updates

`https://git.example.org/acme/tool/releases/feed.json` lists the newest 100
published releases with their files, in the format of GitHub's API. Programs
can ask it for updates. It has prereleases only with `?prereleases=true`.

## Limits

An administrator can change these under `[limits]` in the configuration:

| Setting | Default | |
| --- | --- | --- |
| `release_asset_bytes` | `2GiB` | size of one file |
| `release_assets` | `100` | files of one release |

Files of releases are part of [backups](../admin/backup.md).
