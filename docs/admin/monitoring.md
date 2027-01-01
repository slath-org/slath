<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Monitoring

This page explains how you can tell whether Slath is fine, and where to look if
it isn’t. If you run a small server, `slath doctor` and the **Health** page of
the administration are probably enough. For a larger one, you can connect your
own monitoring to the addresses below.

| If you want to know | look at |
| --- | --- |
| whether Slath can work right now | [the health checks](#health-checks) |
| whether your installation has a problem, and how to fix it | [`slath doctor`](doctor.md) |
| whether backups, emails, and jobs in the background work | **Administration → Health** |
| how busy Slath is, and how fast it answers | [the metrics](#metrics) |
| why something has failed | [the logs](#logs) |
| who has changed something | [the audit log](#the-audit-log) |
| whether CI jobs have to wait | [Operating runners](../ci/runner-operation.md) |

## Health checks

There are two addresses that your monitoring or a load balancer can ask.
Neither of them needs an account:

- `GET /-/readyz` answers with 200 if Slath can work. This means that the
  database answers and has the right schema, that the data directory is
  writable, and that the workers in the background are running. Otherwise, it
  answers with 503. It doesn’t tell strangers the reason, but you’ll find it in
  the logs as `not ready`.
- `GET /-/healthz` answers with 200 as long as the server is running, even if
  the database is gone. Use it to decide whether Slath has to be restarted.

The containers of the Compose file already [check their
health](install.md#health-checks) with the first one.

To get a warning before something breaks, you can run
`slath doctor --output json` regularly. It notices, for example, when the disk
fills up, when the last backup is too old, or when the certificate is about to
expire. The codes in its output [stay the same](doctor.md), so you can build
alerts on them.

## Metrics

Slath provides metrics in the format of [Prometheus](https://prometheus.io/) at
`/metrics`. They have an address of their own, `127.0.0.1:9100`, which you can
change with `server.metrics_listen`. There’s no sign-in, so please don’t make
this address public. The metrics never contain names of repositories or people.

In the container image, metrics are turned off. To turn them on, create a file
`compose.override.yml` next to `compose.yml`, and let your Prometheus join the
network of Slath:

```yaml
services:
  slath:
    environment:
      SLATH__SERVER__METRICS_LISTEN: "0.0.0.0:9100"
```

These are the metrics:

| Metric | What it says |
| --- | --- |
| `slath_http_requests_total` | How many requests there were, by `route`, `method`, and `status_class`, for example `5xx` |
| `slath_http_request_duration_seconds` | How long the answers took, by `route`, as a histogram |
| `slath_hook_denials_total` | How many pushes were refused, by `reason`, for example `protected`, `secret`, or `no_permission` |
| `slath_reconcile_repairs_total` | How often Slath had to correct the database, because the branches or tags in a repository were different. This should stay at 0 |
| `slath_ci_jobs` | How many CI jobs there are by `state`: `queued` if they wait for a runner, or `running` |
| `slath_ci_longest_wait_seconds` | For how long the CI job at the front of the queue has waited |
| `slath_repo_maintenance_last` | How many repositories there are by the `result` of their last maintenance: `ran`, `deep`, `not_needed`, `busy`, or `failed` |
| `slath_repo_health` | The largest value among all repositories, by `signal`: `packs`, `loose_objects`, `cruft_bytes`, `refs`, or `duration_ms` |

Those about CI are updated every 15 seconds, if CI is on, and the last two once
an hour. [Maintenance](repositories.md#maintenance) explains what the values
mean.

If you want to set up alerts, these are a good start:

- `/-/readyz` hasn’t answered with 200 for a few minutes.
- The share of requests with `status_class="5xx"` is increasing.
- `slath_repo_maintenance_last{result="failed"}` is above 0.
- `slath_ci_longest_wait_seconds` is above 600. Your runners are then busy or
  away, or none of them fits the job.

## Logs

Slath writes its logs to the standard error output. With systemd, you can read
them with `journalctl -u slath`, and with Compose, with
`docker compose logs slath`.

Each line is a JSON object, which is easy to process for other programs. If
you’d rather read the logs yourself, set `format = "pretty"` in the section
`[log]`. With `level`, you choose how much is logged. If you’re looking for a
problem, you can start Slath with the environment variable `SLATH_LOG` instead,
which wins over `level`. It can also set a level for single parts of Slath, for
example `SLATH_LOG=info,slath_git=debug`.

For each request except successful health checks, there’s one entry with the
method, the route, the status, the time that the answer took, and an ID. The
route only says which kind of page it was, such as `/{ns}/{repo}`. Slath
doesn’t log the full address or who has opened the page.

If people see an error page, it shows them the ID of their request, and the API
sends it in the header `X-Request-Id`. Ask them for this ID, because it leads
you to the entry with the details:

```sh
journalctl -u slath | grep 01a2c7ecb1aa72328aeb6d9bd5525f3c
```

Slath never writes passwords, tokens, or other secrets to the logs.

## The audit log

The audit log records who has done something that matters for security. This
includes signing in, tokens and keys, roles, settings, branch protection, and
everything in the administration. Each entry contains the time, the account,
its IP address, the action, and what it was about.

You’ll find it under **Administration → Audit log**. You can filter it by
account and by the beginning of the action’s name. For example, `repo.` shows
you what has happened to repositories, and `login.` shows you all attempts to
sign in, including the failed ones. The owners of an organization can read the
entries about it and its repositories under **Audit log** in its side menu.
They don’t see the IP addresses, because only those who run the server should
know where somebody connects from.

Entries are deleted after 365 days. If you have to keep them longer, change
`maintenance.audit_retention_days`.
