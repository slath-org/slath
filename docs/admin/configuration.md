<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Configuration

Slath reads its configuration from `/etc/slath/slath.toml`. You only need a few
settings to run it, and `slath setup` and the container image already write
those for you. This page lists all settings with their defaults, so you can
look up what you’d like to change.

## Changing a setting

The file uses the format [TOML](https://toml.io/). Each setting belongs to a
section, and its name is unique there:

```toml
[server]
public_url = "https://git.example.org"

[limits]
push_max_bytes = "4GiB"
```

You can also set everything with environment variables, which is useful for
containers. The name consists of `SLATH`, the section, and the setting, with
two underscores in between. An environment variable wins over the file. Lists
are written as in TOML:

```sh
SLATH__LIMITS__PUSH_MAX_BYTES=4GiB
SLATH__SERVER__TRUSTED_PROXIES='["127.0.0.1/32", "10.0.0.5/32"]'
```

After a change, check the result, and then restart Slath:

```sh
slath config check
```

### With Docker Compose

Put your settings into a file `compose.override.yml` next to `compose.yml`.
Compose reads both, so you can replace `compose.yml` in an update and keep your
settings:

```yaml
services:
  slath:
    environment:
      SLATH__CI__ENABLED: "true"
      SLATH__BACKUP__SCHEDULE: "03:15"
```

Then check the result and start Slath again with it:

```sh
docker compose run --rm slath config check
docker compose up -d --wait
```

### Mistakes and units

If you’ve misspelled a setting, Slath doesn’t ignore it. The check tells you
its name, and the server refuses to start. If you want to use a different file,
name it with `--config`.

Sizes are written as `"512KiB"`, `"10MiB"`, or `"2GiB"`, and durations as
`"500ms"`, `"30s"`, `"10m"`, `"1h"`, or `"7d"`. A number without a unit means
bytes or seconds.

## `[server]`

| Setting | What it does | Default |
| --- | --- | --- |
| `public_url` | The address that people use, for example `https://git.example.org`. Slath uses it for links, cookies, and clone URLs | required |
| `listen` | The address and port where Slath accepts HTTP | `"127.0.0.1:3000"` |
| `trusted_proxies` | Networks of your reverse proxies. Slath only believes them when they report where a request comes from (`X-Forwarded-For`) | `["127.0.0.1/32"]` |
| `metrics_listen` | The address and port for [metrics](monitoring.md#metrics). An empty text turns them off, which is what the container image does | `"127.0.0.1:9100"` |
| `robots_file` | A file with your own rules for [search engines](repositories.md#search-engines) | none |
| `usercontent_url` | One more address that pages may load images from. Slath always serves files from `public_url`, so you usually don’t need this | `""` |

## `[database]`

Set either `url_file` or `url`, but not both. We recommend the file, because
others can often read the configuration or the environment.

| Setting | What it does | Default |
| --- | --- | --- |
| `url_file` | A file that contains the address of the database, for example `postgres://slath:PASSWORD@localhost/slath` | none |
| `url` | The address itself | none |
| `max_connections` | How many connections to PostgreSQL Slath opens at most | `20` |

## `[storage]`

| Setting | What it does | Default |
| --- | --- | --- |
| `data_dir` | The folder for repositories, attachments, and everything else that isn’t in the database | `"/var/lib/slath"` |
| `run_dir` | The folder for the socket that connects the SSH login with the server | `"/run/slath"` |
| `socket_group` | The group that may use this socket, as a name or a number. It’s the group of the [SSH login](install.md#users-and-permissions). Without it, only the server’s own user can use the socket | none |

## `[secrets]`

[Secrets and the master key](secrets.md) explains what these files are for, and
how to replace the key.

| Setting | What it does | Default |
| --- | --- | --- |
| `master_key_file` | The file with the master key. Without this setting, Slath uses `instance.key` in the data directory | none |
| `old_key_files` | Files with older keys that Slath can still use for reading | `[]` |

## `[git]`

| Setting | What it does | Default |
| --- | --- | --- |
| `binary` | The Git program that Slath runs | `"/usr/bin/git"` |
| `ssh_user` | The user name in clone URLs for SSH | `"git"` |
| `ssh_host` | The host in clone URLs for SSH, if it isn’t the one in `public_url` | `""` |
| `ssh_port` | The port in clone URLs for SSH. This is only for display, because sshd decides where it listens | `22` |

## `[auth]`

[Accounts and sign-in](accounts.md) explains most of these settings in detail.

| Setting | What it does | Default |
| --- | --- | --- |
| `registration` | Who can [create an account](accounts.md#registration): `disabled`, `invite`, or `open` | `"disabled"` |
| `require_mfa_for_admins` | Whether [administrators](accounts.md#administrators) need a second factor | `true` |
| `session_idle_days` | After how many days without a visit people have to sign in again | `14` |
| `session_absolute_days` | After how many days people have to sign in again in any case | `30` |
| `users_can_create_orgs` | Whether everybody can create organizations. Otherwise, only administrators can | `true` |
| `bot_token_default_days` | How long a new token of a [bot](accounts.md#bots) is valid if its owner doesn’t choose anything else | `30` |
| `bot_token_max_days` | The longest time that an owner can choose for the token of a bot | `90` |
| `oidc` | Providers for [signing in with OpenID Connect](accounts.md#signing-in-with-openid-connect), each as a section `[[auth.oidc]]` | `[]` |

## `[smtp]`

Without `host`, Slath doesn’t send any [email](email.md).

| Setting | What it does | Default |
| --- | --- | --- |
| `host` | The mail server that sends Slath’s messages | `""` |
| `port` | Its port | `587` |
| `tls` | How the connection is encrypted: `starttls`, `tls`, or `none` | `"starttls"` |
| `username` | The user name, if the mail server requires one | `""` |
| `password_file` | A file that contains the password | none |
| `from` | The sender, for example `Slath <noreply@example.org>`. It’s required if you’ve set `host` | `""` |

## `[ci]`

You’ll find more about these settings in [CI on your server](../ci/server.md).

| Setting | What it does | Default |
| --- | --- | --- |
| `enabled` | Switches CI on | `false` |
| `max_concurrent_per_repo` | How many jobs of one repository can run at the same time | `4` |
| `task_idle_timeout` | After how long without a message from a runner its job is taken away | `"120s"` |
| `run_retention_days` | How many days runs and their logs are kept | `90` |
| `max_artifact_bytes_per_repo` | Space for the artifacts of a repository | `"2GiB"` |
| `artifact_retention_days` | How many days artifacts are kept, unless a workflow asks for less | `30` |
| `max_cache_bytes_per_repo` | Space for the caches of a repository | `"5GiB"` |
| `cache_retention_days` | After how many days an unused cache is deleted | `30` |
| `action_sources` | Namespaces with [actions for everyone](../ci/actions.md) | `[]` |
| `actions` | Repositories of [single actions](../ci/actions.md) | `{}` |
| `script_inputs` | Additional inputs of actions that can’t contain expressions, because the action runs them as code | `{}` |

## `[push_protection]`

These settings apply to all repositories. [Push protection](push-protection.md)
explains the modes and the rules.

| Setting | What it does | Default |
| --- | --- | --- |
| `minimum` | The mode that every repository has at least: `off`, `warn`, or `block`. New repositories always start with `block` | `"off"` |
| `disable` | Built-in rules that you want to turn off | `[]` |
| `rule` | Your own rules, each as a section `[[push_protection.rule]]` | `[]` |

## `[sensitive_paths]`

| Setting | What it does | Default |
| --- | --- | --- |
| `extra` | Patterns for more [sensitive paths](repositories.md#sensitive-paths) in all repositories. Bots can’t change these files | `[]` |

## `[import]`

These settings are for [imports from other
servers](repositories.md#importing-from-another-server).

| Setting | What it does | Default |
| --- | --- | --- |
| `enabled` | Whether people can import repositories | `true` |
| `allow_http` | Whether they can also do this without encryption, from `http://` addresses | `false` |
| `allow_networks` | Private networks that people can import from, for example `["10.20.0.0/16"]`. All other private addresses are refused | `[]` |

## `[webhooks]`

| Setting | What it does | Default |
| --- | --- | --- |
| `allow_http` | Whether [webhooks](repositories.md#webhooks) can also go to `http://` addresses, without encryption | `false` |
| `allow_networks` | Private networks that webhooks can reach. All other private addresses are refused | `[]` |

## `[ui]`

| Setting | What it does | Default |
| --- | --- | --- |
| `external_images` | Whether texts and documents can show images from other websites, such as badges in a README. The browsers of your visitors then contact these websites. If you turn this off, people see a link instead of the image | `true` |
| `footer_links` | [Links under every page](appearance.md#links-under-every-page), for example to an imprint or a privacy policy | `[]` |

## `[backup]`

[Backup and restore](backup.md#scheduled-backups) explains how to use these
backups.

| Setting | What it does | Default |
| --- | --- | --- |
| `schedule` | The time of the daily backup in UTC, for example `"03:15"` | none |
| `keep` | How many of these backups are kept | `7` |

## `[maintenance]`

| Setting | What it does | Default |
| --- | --- | --- |
| `reconcile_interval` | How often Slath compares the branches and tags of all repositories with the database, and corrects the database if it differs | `"1h"` |
| `deleted_repo_days` | How many days a [deleted repository](repositories.md#deleted-repositories) can be restored | `7` |
| `audit_retention_days` | How many days entries of the [audit log](monitoring.md#the-audit-log) are kept | `365` |
| `deep_repack_days` | After how many days a repository is [repacked completely](repositories.md#maintenance). With `0`, this never happens | `30` |
| `outcome_days` | For how many days Slath looks at [what became of a landed change](repositories.md#maintenance) | `14` |
| `review_reminder_interval` | How often Slath looks for [review reminders](email.md#review-reminders) that are due | `"1h"` |

## `[upgrade]`

[Upgrading Slath](upgrading.md) explains what these settings do during an
update.

| Setting | What it does | Default |
| --- | --- | --- |
| `auto_backup` | Whether Slath makes a backup before it updates the database | `true` |
| `backups_kept` | How many of these backups are kept. With `0`, all of them are | `2` |
| `check_for_updates` | Whether Slath asks for new releases once a day | `false` |
| `feed_url` | Where it asks for them | `"https://api.github.com/repos/slath-org/slath/releases"` |

## `[log]`

[Monitoring](monitoring.md#logs) explains what’s in the logs.

| Setting | What it does | Default |
| --- | --- | --- |
| `format` | `json` for programs, or `pretty` for people | `"json"` |
| `level` | How much is logged: `error`, `warn`, `info`, `debug`, or `trace` | `"info"` |

## `[limits]`

Slath has a limit for everything that could otherwise take up too much time,
memory, or disk space. The defaults are fine for most servers. If somebody
reaches a limit, Slath tells them so, and you can look up here how to raise it.

### Git and pushes

| Setting | What it does | Default |
| --- | --- | --- |
| `push_max_bytes` | The size of a push. It also applies to imports and to the archives that people download | `"2GiB"` |
| `repo_soft_quota_bytes` | The size of a repository above which people get a warning after a push. With `0`, there’s no warning | `0` |
| `push_feedback_timeout` | How long a push waits for its merge requests to be updated, so that it can tell people about them. After that, this goes on in the background | `"3s"` |
| `git_max_concurrent` | How many Git processes run at the same time. `0` stands for twice the number of CPU cores | `0` |
| `git_read_timeout` | How long Git can take to read something for a page, such as a folder, a file, or a diff | `"30s"` |
| `git_transport_idle_timeout` | After how long without any data a clone, a fetch, or a push is ended | `"10m"` |
| `ssh_key_lookups_per_second` | How many times per second sshd can ask Slath for a key | `200` |
| `import_timeout` | How long an [import](repositories.md#importing-from-another-server) can take | `"1h"` |
| `archive_timeout` | How long the download of an archive can take | `"2m"` |
| `archive_max_concurrent` | How many archives can be downloaded at the same time | `4` |
| `repo_maintenance_timeout` | How long the [maintenance](repositories.md#maintenance) of a repository can take | `"1h"` |
| `secret_scan_file_max_bytes` | The largest text file that [push protection](push-protection.md#limits) can scan | `"8MiB"` |
| `secret_scan_push_max_bytes` | How much new text push protection can scan in one push | `"512MiB"` |
| `secret_scan_timeout` | How long this scan can take | `"60s"` |

### Files, documents, and diffs

| Setting | What it does | Default |
| --- | --- | --- |
| `render_max_file_bytes` | The largest file that is highlighted or shown as a document | `"1MiB"` |
| `source_max_html_bytes` | The size of the page for a file. A longer file is shown without colors, and cut if that isn’t enough | `"8MiB"` |
| `commit_subject_max_bytes` | How much of a commit’s subject and its author’s name lists show | `"1KiB"` |
| `tree_last_change_timeout` | How long a folder’s page waits for the last change of each entry, before this goes on in the background | `"2s"` |
| `diff_max_files` | How many files a diff shows | `300` |
| `diff_max_lines` | How many lines a diff shows in all its files together | `20000` |
| `diff_intraline_max_line_bytes` | Up to which length of a line the changed words in it are marked | `1000` |
| `diff_intraline_max_pairs` | Up to how many changed lines in a file the changed words are marked | `2000` |
| `diff_highlight_max_file_bytes` | The largest file that has colors in a diff | `"512KiB"` |
| `diff_highlight_max_bytes` | How much code has colors in a diff in all | `"4MiB"` |
| `code_search_time` | How long a [search in files](repositories.md#maintenance) can take | `"10s"` |
| `code_search_bytes` | How much a search can read | `"2GiB"` |
| `code_search_lines` | How many lines a search can find | `1000` |
| `code_search_file_bytes` | The largest file that a search reads | `"1MiB"` |
| `code_searches` | How many searches run at the same time | `4` |
| `diagram_max_source_bytes` | The size of a Mermaid diagram’s source. A larger one is shown as code | `"32KiB"` |
| `diagrams_per_document` | How many diagrams are drawn in a document | `20` |
| `diagram_render_timeout` | How long drawing all diagrams of a document can take | `"1s"` |
| `path_classes_tree_max_files` | How many files Slath looks at when it suggests [path classes](../user/review-rules.md#facts) | `100000` |

### Texts and uploads

| Setting | What it does | Default |
| --- | --- | --- |
| `text_max_bytes` | The size of a description or a comment | `"256KiB"` |
| `markdown_max_nesting` | How deep quotes, lists, and other markup can be nested | `100` |
| `markdown_max_html_bytes` | The size of a rendered document. A larger one is shown as its source | `"4MiB"` |
| `attachment_max_bytes` | The size of an [attachment](repositories.md#attachments) | `"25MiB"` |
| `image_max_pixels` | The number of pixels of an uploaded image, counting all frames of an animation | `40000000` |
| `image_max_concurrent` | How many images Slath processes at the same time | `2` |
| `avatar_max_bytes` | The size of an uploaded [avatar](repositories.md#avatars) | `"5MiB"` |
| `logo_max_bytes` | The size of your server’s [logo](appearance.md) | `"1MiB"` |
| `blob_grace_period` | How long an unused file is kept before it’s deleted | `"24h"` |
| `release_asset_bytes` | The size of a file of a [release](../user/releases.md) | `"2GiB"` |
| `release_assets` | How many files a release can have | `100` |
| `issue_templates` | How many [templates](../user/templates.md) a repository can have | `50` |

### Merge requests and reviews

| Setting | What it does | Default |
| --- | --- | --- |
| `review_max_commits` | How many commits of a merge request or a push Slath looks at one by one | `250` |
| `mr_list_readiness_rebuilds` | How many merge requests a [list](repositories.md#merge-request-lists) checks again before it’s shown | `100` |
| `saved_views_per_repo` | How many views of the list a person can save per repository | `20` |
| `mr_group_members` | How many merge requests can be linked in a group | `10` |
| `merge_queue_candidates` | How many changes a [merge queue](../user/merging.md#merge-queue) tests at the same time | `5` |
| `merge_queue_lane_candidates` | The same for a queue with lanes, in all lanes together | `20` |
| `owner_files_max` | How many `OWNERS.toml` files a repository can have. If there are more and a rule requires [owners](../user/review-rules.md#owners), nothing can be merged | `10000` |
| `owner_requests_per_revision` | How many owners Slath asks for a review of a revision | `20` |
| `status_annotations` | How many annotations a status of a commit can have | `50` |
| `status_annotation_max_bytes` | The length of an annotation | `"4KiB"` |
| `status_targets` | How many affected targets a status can have | `500` |
| `facts_file_max_bytes` | The largest lockfile that Slath compares for the [facts](../user/review-rules.md#facts) of a merge request | `"8MiB"` |
| `facts_cache_entries` | For how many diffs the facts are kept in memory | `512` |
| `review_reminders_per_sweep` | How many merge requests Slath looks at each time it sends [review reminders](email.md#review-reminders) | `1000` |
| `outcome_commits` | Slath looks at [what became of landed changes](repositories.md#maintenance) for up to this many commits of one update | `100` |
| `outcome_patch_bytes` | The size of a patch that it compares for this | `1048576` |
| `outcome_files` | In how many files such a patch can remove lines | `200` |
| `outcome_history` | How many commits of a branch it looks at | `20000` |

### Agents and work orders

| Setting | What it does | Default |
| --- | --- | --- |
| `agent_wait` | How long a request of an agent can [wait for a change](../user/agent-api.md#waiting-for-a-change) | `"50s"` |
| `agent_waits_per_user` | How many requests of an account can wait at the same time | `20` |
| `work_order_max_revisions` | How many revisions people can allow for a [work order](../user/work-orders.md) | `200` |
| `work_order_max_ci_minutes` | How many minutes of CI they can allow for it | `10000` |
| `work_order_max_days` | How many days a work order can run | `30` |
| `task_token_minutes` | How long the token of a work order is valid before the agent has to claim it again | `60` |
| `context_record_max_bytes` | The size of a context record | `"1MiB"` |
| `context_transcript_entries` | How many entries the transcript of a context record can have | `2000` |
| `brief_max_bytes` | The size of a change brief | `"64KiB"` |
| `brief_item_media` | How many images an item of a brief can show | `10` |
| `brief_revision_media` | How many images all briefs of a revision can show together | `50` |
| `instructions_max_bytes` | How much text of a repository’s instruction files an agent gets at once | `"256KiB"` |
| `instructions_max_files` | How many of these files it gets at once | `100` |
| `scope_tree_max_paths` | How many paths of a work order’s scope an agent gets at once | `10000` |
| `iteration_interdiff_max_bytes` | The size of a comparison between two versions in an answer to an agent | `"1MiB"` |
| `failure_log_lines` | How many lines from the end of a failed job’s log an agent gets | `100` |
| `failure_log_bytes` | How much text this can be | `"8KiB"` |

### CI

| Setting | What it does | Default |
| --- | --- | --- |
| `ci_refs_per_push` | How many branches and tags of one push can start workflows. If a push has more, only the default branch does | `20` |
| `ci_attempts_per_run` | How often a run can be started | `20` |
| `ci_input_chars` | How long the inputs of a workflow can be that’s started by hand, in characters | `65535` |
| `ci_changed_tests` | How many files `slath.changed_tests` can contain. If there are more, the list is empty | `1000` |
| `ci_log_bytes` | The size of a job’s log | `"64MiB"` |
| `ci_report_bytes` | How much of a log a runner can send at once | `"1MiB"` |
| `ci_output_bytes` | The size of all outputs of a job together | `"1MiB"` |
| `ci_artifact_bytes` | The size of an artifact | `"1GiB"` |
| `ci_artifacts_per_run` | How many artifacts a run can have | `500` |
| `ci_cache_bytes` | The size of a single cache entry | `"2GiB"` |
| `ci_caches_per_repo` | How many cache entries a repository can have | `5000` |
| `ci_identities_per_job` | How often a job can ask for [an identity](../ci/identities.md) | `100` |
| `ci_values_per_owner` | How many secrets a repository or an organization can have, and how many variables | `100` |
| `ci_secret_bytes` | The size of a secret | `"48KiB"` |
| `ci_variable_bytes` | The size of a variable | `"4KiB"` |
| `ci_repositories_per_secret` | How many repositories can be chosen for a secret of an organization | `500` |
| `ci_task_wait` | How long a runner’s question for a job waits until there is one | `"30s"` |

### Accounts and the API

| Setting | What it does | Default |
| --- | --- | --- |
| `login_failures_per_account` | How many [failed attempts to sign in](accounts.md#limits-on-sign-in-attempts) an account can have within 15 minutes | `10` |
| `login_failures_per_ip` | The same for an IP address | `50` |
| `emails_per_account` | How many email addresses an account can have | `10` |
| `api_requests_per_hour` | How many requests a person can send to the API per hour | `5000` |
| `api_anonymous_requests_per_hour` | The same for an IP address, for requests without an account | `300` |
| `bot_requests_per_hour` | The same for a bot | `2000` |
| `bot_pushes_per_hour` | How often a bot can push per hour | `600` |
| `api_page_max` | How many entries a page of an API list can have | `100` |
| `http_max_body_bytes` | The size of a request to the API or from a form. Pushes and uploads have limits of their own | `"10MiB"` |
| `webhooks_per_owner` | How many webhooks a repository or an organization can have | `20` |
| `reports_per_day` | How many [private reports](../user/private-reports.md) an account can file per day | `10` |
| `content_reports_per_day` | How many things an account can report to you per day, as described under [Spam and abuse](accounts.md#spam-and-abuse) | `20` |
| `content_report_days` | After how many days a resolved report is deleted | `90` |
| `new_account_days` | For how many days a stranger’s account counts as new. With `0`, the next three limits don’t apply | `3` |
| `new_account_items_per_day` | How many issues and merge requests a new account can open per day | `10` |
| `new_account_comments_per_day` | How many comments and reviews it can write per day | `50` |
| `new_account_repositories_per_day` | How many repositories it can create per day | `10` |

### Work in the background

| Setting | What it does | Default |
| --- | --- | --- |
| `job_workers` | How many jobs run at the same time in the background, such as emails, webhooks, and imports | `4` |
| `background_migration_batch` | How many entries a [background migration](upgrading.md#background-migrations) changes at once | `500` |
| `background_migration_interval` | How long it pauses after that | `"100ms"` |
