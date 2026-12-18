<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: AGPL-3.0-or-later
-->

# Getting around

## Stars

**Star** in a repository's header, next to **Watch**, marks the repository
so you find it again: starred repositories are listed for you to jump to.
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
