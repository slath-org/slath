<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# CI on your server

Slath’s CI is off by default. Once you switch it on, the server starts the
workflows of repositories and keeps their results. It never runs any jobs
itself. That’s what [runners](runner-setup.md) are for.

> CI comes with the next release, which this page describes.

## Switching it on

Add this to the server’s `slath.toml` and restart the server:

```toml
[ci]
enabled = true
```

If you use Docker Compose, put it into your
[`compose.override.yml`](../admin/configuration.md#with-docker-compose) instead:

```yaml
services:
  slath:
    environment:
      SLATH__CI__ENABLED: "true"
```

After that, set up [a runner](runner-setup.md). If you add it in the
administration, it works for every repository on the server. Organizations and
repositories can also have runners of their own.

## What CI stores, and for how long

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"curve": "basis", "wrappingWidth": 400, "nodeSpacing": 22, "rankSpacing": 36, "padding": 12}}}%%
flowchart LR
    accTitle: What CI keeps on the server
    accDescr: A job on a runner sends three things to the server. Its log is kept with the run for 90 days and is in backups. Artifacts are kept for 30 days, up to 2 GiB for each repository, and caches until nobody has used them for 30 days, up to 5 GiB. Neither of them is in backups.
    classDef client fill:#6F8F7F14,stroke:#6F8F7F,stroke-width:1.5px,rx:10,ry:10;
    classDef server fill:#4A5E55,stroke:#6F8F7F,stroke-width:1.5px,color:#FFFFFF,rx:10,ry:10;

    Job("Job on a runner"):::client
    Log("Log<br/>90 days, in backups"):::server
    Artifacts("Artifacts<br/>30 days, up to 2 GiB"):::server
    Caches("Caches<br/>30 days unused, up to 5 GiB"):::server

    Job --> Log
    Job --> Artifacts
    Job --> Caches

    linkStyle default stroke:#6F8F7F,stroke-width:1.5px
```

All of this is stored in the folder `ci` of the data directory. A single
repository can take up 7 GiB there, plus its logs. If that’s too much for your
disk, reduce the two limits below.

When the artifacts of a repository reach their limit, Slath deletes the oldest
ones first, but keeps those of runs that haven’t ended yet. When the caches
reach theirs, it deletes the ones that haven’t been used for the longest time.

## Settings

All of these settings belong in the section `[ci]`. If Slath finds a setting
there that it doesn’t know, it reports an error.

| Setting | What it does | Default |
| --- | --- | --- |
| `enabled` | Switches CI on | `false` |
| `max_concurrent_per_repo` | Number of jobs of one repository that can run at the same time, on all runners together | 4 |
| `task_idle_timeout` | If the server hasn’t heard from a runner for this long, the runner loses its job. The job goes to another runner if none of its steps has started yet, and fails otherwise | `"120s"` |
| `run_retention_days` | Number of days that runs and their logs are kept | 90 |
| `max_artifact_bytes_per_repo` | Space for the artifacts of a repository | `"2GiB"` |
| `artifact_retention_days` | Number of days that artifacts are kept, unless a workflow asks for less | 30 |
| `max_cache_bytes_per_repo` | Space for the caches of a repository | `"5GiB"` |
| `cache_retention_days` | Number of days after which an unused cache is deleted | 30 |
| `action_sources` | Namespaces with [actions for everyone](actions.md) | none |
| `actions` | Repositories of [single actions](actions.md) | none |
| `script_inputs` | Additional inputs of actions that can’t contain expressions, because the action runs them as code | none |

If jobs are waiting even though there are free runners, the reason is usually
`max_concurrent_per_repo`. Set it to the number of jobs that your runners can
handle.

There are also limits for what a single job can send. They belong in the
section `[limits]`:

| Setting | What it limits | Default |
| --- | --- | --- |
| `ci_log_bytes` | Size of a job’s log | `"64MiB"` |
| `ci_artifact_bytes` | Size of an artifact | `"1GiB"` |
| `ci_artifacts_per_run` | Number of artifacts in a run | 500 |
| `ci_cache_bytes` | Size of a single cache entry | `"2GiB"` |
| `ci_identities_per_job` | How often a job can ask for [an identity](identities.md) | 100 |
| `ci_attempts_per_run` | How often a run can be started | 20 |
| `ci_changed_tests` | Number of files in `slath.changed_tests`. If there are more, the list is empty | 1000 |

## Who may do what

People with write access to a repository can start, cancel, and repeat runs,
and they can let code from outside run. Admins of a repository and owners of an
organization can also add runners, secrets, and variables there. Only
administrators of the server can add runners for all of its repositories.

[Security of CI](security.md) explains whose code gets which secrets, and what
a runner’s machine should be able to reach.
