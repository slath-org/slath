# Private reports of security problems

Somebody who finds a security problem in your project shouldn't have to
describe it in an issue that everybody can read. With private reports, they
tell the maintainers first, and you publish the report once the problem is
solved.

## Turn them on

They are off at first. An administrator of the repository turns them on in
**Settings → General → Security problems**, or through the API with
`"private_reports": true`. The page for new issues then offers **Report it
privately** to everybody who can read the repository and has an account.

Turning them off stops new reports. Those that exist go on.

## Who sees a report

| | See and comment | Change its texts | Close it | Add people, publish |
|---|---|---|---|---|
| Whoever reported it | ✓ | ✓ | withdraw it | |
| The Maintain role or more | ✓ | ✓ | ✓ | ✓ |
| People whom a maintainer added | ✓ | | | |

Nobody else can see that there is a report, not even people with the Write
role: its address answers as if it didn't exist. A report has no number, so
no gap between two issues tells of it either. Everybody in the table also
needs to read the repository; whoever loses that loses the report.

An issue that a report names doesn't say so. `@name` reaches only people who
can see the report. Files that you add belong to the report and have the same
rules.

Adding and removing people is in the audit log, with the ID of the report and
not its title.

## Notifications

The people of a report hear of news in their inbox on the site. Emails say
only that there's something new, with a link: mail isn't a safe place for the
description of an open hole. Webhooks and feeds never have anything about
reports.

## Publish one

**Publish…** shows first what everybody will be able to read: the texts,
comments, files, and earlier titles, and who wrote them. If somebody changes
the report or adds to it meanwhile, nothing is published, and you look again.
The report then becomes an issue
with the next number and its whole history. The names of people you added stay
private, unless they wrote a comment. Comments that were deleted stay deleted.

That can't be undone. The address of the report leads to the issue from then
on.

## For programs

Tokens need a scope of their own, `reports:write`. A token without it answers
`404`, whatever else it may do. An agent that works with your token therefore
doesn't read open security problems by accident, and the list of your
notifications in the API leaves them out.

```sh
curl -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/json" \
  -d '{"title": "Path traversal in the archive download", "body": "…"}' \
  https://slath.example.org/api/v1/repos/acme/shop/reports
```

Publishing takes the `version` of the report that you have read, as
`expected_version`. If there's another one by now, the answer is `409`
`report_changed`:

```sh
curl -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/json" \
  -d '{"expected_version": 3}' \
  https://slath.example.org/api/v1/repos/acme/shop/reports/$ID/publish
```

A bot can file reports with this scope, for example after a scan. It sees its
own and those it was added to, never all of them.

An account can file 10 reports within a day. The operator of the server
changes that with `limits.reports_per_day`.
