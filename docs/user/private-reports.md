<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Private reports of security problems

Somebody who finds a security problem in your project shouldn’t have to
describe it in an issue that everybody can read. With a private report, they
tell only the maintainers. You can talk about it there, fix the problem, and
then publish the report as an issue, so that everybody can learn from it.

## Turning them on

They’re off at first. As an administrator of the repository, you turn them on
under **Settings → General → Security problems**. From then on, people who are
signed in and open a new issue can choose **Report it privately** instead. If
you’ve turned off the repository’s issues, the menu has **Private reports** in
their place.

If you turn them off again, nobody can file new reports, but you can still
finish the ones you have.

## Who sees a report

| | See and comment | Change its texts | Close it | Add people and publish |
|---|---|---|---|---|
| Whoever reported it | ✓ | ✓ | Withdraw it | |
| People with the Maintain role or more | ✓ | ✓ | ✓ | ✓ |
| People a maintainer has added | ✓ | | | |

For everybody else, there’s no sign that the report exists, not even for people
with the Write role. Its address answers as if there were nothing. It also has
no number, because a gap between two issues would give it away. An issue that
you mention in a report doesn’t say so, and `@name` only reaches people who can
see the report. Files you attach follow the same rules.

People in the table also have to be able to read the repository. If they lose
that, they lose the report.

When somebody is added or removed, the audit log records it with the ID of the
report, but not with its title.

## Notifications

If there’s something new, the people of a report find it in their inbox. Emails
only say that there’s something and contain a link, because a mailbox isn’t a
safe place for the description of a hole that’s still open. Webhooks and feeds
never mention reports.

## Publishing a report

Once the problem is solved, choose **Publish…**. Before anything happens, you
see what everybody will be able to read: the texts, comments, files, and
earlier titles, and who wrote them. If somebody changes the report while you’re
reading, nothing is published, and you can look again.

The report then becomes an issue with the next free number and its whole
history, so the repository’s issues have to be turned on. The people you’ve
added aren’t named, unless they’ve written a comment, and deleted comments stay
deleted. You can’t undo this. The old address leads to the issue from then on.

## For programs

A token needs the scope `reports:write` to do anything with reports. Without
it, whatever else the token can do, reading one answers `404`, filing one
answers `403`, and your notifications in the API leave reports out. So an agent
that works with your token doesn’t come across open security problems by
accident.

This files a report:

```sh
curl -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/json" \
  -d '{"title": "Path traversal in the archive download", "body": "…"}' \
  https://slath.example.org/api/v1/repos/acme/shop/reports
```

When you publish one, send the `version` that you’ve read as
`expected_version`. If the report has changed since then, the answer is `409`
with the code `report_changed`:

```sh
curl -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/json" \
  -d '{"expected_version": 3}' \
  https://slath.example.org/api/v1/repos/acme/shop/reports/$ID/publish
```

A bot with this scope can file reports, for example after a scan. It only sees
its own and those it was added to, never all of them. To turn reports on, send
`"private_reports": true` with a `PATCH` of the repository.

One account can file 10 reports within 24 hours. The administrators of the
server can change this with `reports_per_day` in the
[configuration](../admin/configuration.md#limits).
