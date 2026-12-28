<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# CI on your server

Slath's CI is off until you switch it on. The server then starts the
workflows of repositories and keeps their results. It never runs a job
itself: that's what [runners](runner-setup.md) on other machines are for.

> CI comes with the next release, which this page describes.

## Switching it on

Set this in the server's `slath.toml`, and start the server again:

```toml
[ci]
enabled = true
```

With Docker Compose, a file `compose.override.yml` beside `compose.yml` does
the same:

```yaml
services:
  slath:
    environment:
      SLATH__CI__ENABLED: "true"
```

Then add [a runner](runner-setup.md). One in the administration works for
every repository of the server. Organizations and repositories can have
their own.

## What CI keeps, and how long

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

All of it lies in the folder `ci` of the data directory. A repository can
fill 7 GiB there, and its logs. If that's too much for your disk, lower
the two sizes.

- **If the room for artifacts is full,** the oldest go first. Those of a run
  that hasn't ended stay.
- **If the room for caches is full,** those go first that nobody has used
  for longest.

## Settings

All of them are in the section `[ci]`. A name that isn't here is an error.

| Setting | What it does | Without it |
| --- | --- | --- |
| `enabled` | Switches CI on | `false` |
| `max_concurrent_per_repo` | How many jobs of a repository run at once, on all runners together | 4 |
| `task_idle_timeout` | A runner that says nothing for so long loses its job. Another one gets it if no step has started; otherwise it fails | `"120s"` |
| `run_retention_days` | How long runs and their logs are kept | 90 |
| `max_artifact_bytes_per_repo` | Room for the artifacts of a repository | `"2GiB"` |
| `artifact_retention_days` | How long artifacts are kept, unless a workflow asks for less | 30 |
| `max_cache_bytes_per_repo` | Room for the caches of a repository | `"5GiB"` |
| `cache_retention_days` | How long a cache is kept that nobody uses | 30 |
| `action_sources` | Namespaces with [actions for everyone](actions.md) | none |
| `actions` | Where [single actions](actions.md) are | none |
| `script_inputs` | More inputs of actions that can't contain expressions, because the action runs them | none |

If jobs wait although runners are free, `max_concurrent_per_repo` is the
usual reason: raise it to as many jobs as your runners can take.

What a single job may send has limits, too, in the section `[limits]`:

| Setting | What it limits | Without it |
| --- | --- | --- |
| `ci_log_bytes` | The log of a job | `"64MiB"` |
| `ci_artifact_bytes` | One artifact | `"1GiB"` |
| `ci_artifacts_per_run` | The artifacts of a run | 500 |
| `ci_cache_bytes` | One entry of a cache | `"2GiB"` |
| `ci_identities_per_job` | How often a job can ask for [an identity](identities.md) | 100 |
| `ci_attempts_per_run` | How often a run can be started | 20 |
| `ci_changed_tests` | The files in `slath.changed_tests`; with more, it's empty | 1000 |

## Who may do what

- **People with write access** start, cancel, and repeat runs, and let code
  from outside run.
- **Admins of a repository or organization** add runners, secrets, and
  variables there.
- **You** add runners for the whole server.

[Security of CI](security.md) says whose code gets which secrets, and what a
runner's machine should be able to reach.
