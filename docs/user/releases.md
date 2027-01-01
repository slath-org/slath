<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Releases

With a release, you give a version of your project to others: a tag gets a
title, notes about what’s new, and files to download. The latest release shows
on the front page of the repository, and you find all of them on the **Tags**
tab under **Releases**.

```mermaid
flowchart LR
    accTitle: The life of a release
    accDescr: A pushed tag gets a draft, which people, bots, and CI jobs prepare. A person or a CI job publishes it, and then its files stay as they are. A maintainer can withdraw it, which removes its files.
    Tag["Tag"] -->|"New release"| Draft["Draft<br/>only for those who can write"]
    Draft -->|"Publish"| Published["Published<br/>final, for everyone who reads"]
    Published -->|"Withdraw"| Withdrawn["Withdrawn<br/>without files, with a reason"]
```

## Making a release

You need write access for this.

1. Push the tag.
2. Go to **Tags** and choose **New release**, or if there are some already,
   choose **Releases** and then **New**. Select the tag, and write in the notes
   what’s new and what people should do when they upgrade.
3. Slath creates a draft that only people with write access see. Add the files
   there, several at once if you like.
4. When everything is right, choose **Publish**.

If a version is only for people who like to try things early, mark it as a
prerelease. It’s in the list, but it never shows as the latest one.

You can leave all of this to a [CI job](../ci/releases.md) that starts when you
push a tag. A bot can prepare a draft, too, but only a person or a CI job can
publish it.

## What can still change

Once a release is published, nobody can change its files, not even an
administrator of the repository. That way, people who download a file today get
exactly the same as those who did it last month. You can still correct the
title and the notes, and the page then says when that was.

If somebody moves or deletes the tag later, the page says so, but the release
stays with the commit that it was made from.

If something is wrong with a release, make a new one. A maintainer can also
withdraw the old one under **Edit**. This removes its files for good, and
everybody sees the reason that you give. The tag can’t get another release
after that.

## Downloading

Everybody who can read the repository can download the files. Each has an
address that never leads to another file:

`https://git.example.org/acme/tool/releases/download/v1.2.0/tool.tar.gz`

If you’d rather link to whatever is newest, use one of these. They skip
prereleases:

| Address | Where it leads |
| --- | --- |
| `…/releases/latest` | To the page of the latest release |
| `…/releases/latest/download/tool.tar.gz` | To its file with this name |

These two redirect, so add `-L` if you use `curl`. For a private repository, a
script needs a token and the [API](../api/openapi.json):
`/api/v1/repos/acme/tool/releases/latest` lists the files, and
`…/releases/<id>/assets/<name>` returns one.

The page of a release has a command under **Check what you have downloaded**.
It compares your files with the checksums that the server has recorded, so you
know that they’ve arrived intact. It doesn’t prove who built them. For that,
sign your files, for example with the [identity of a CI
job](../ci/identities.md).

## Finding updates

A program can ask `https://git.example.org/acme/tool/releases/feed.json`
whether there’s a new version. It lists the newest 100 releases with their
files in the format of GitHub’s API. Prereleases are only included if you add
`?prereleases=true`.

## Limits

A file can have up to 2 GiB, and a release up to 100 files. The administrators
of the server can change this with `release_asset_bytes` and `release_assets`
in the [configuration](../admin/configuration.md#limits). The files are part of
the server’s [backups](../admin/backup.md).
