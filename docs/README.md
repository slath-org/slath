<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Slath documentation

Slath is a self-hosted code forge where Git and Jujutsu (jj) users work
together on equal terms. These pages go from trying it to running it:
read them in this order, or follow **Next** at the end of each page.

## Evaluate

- [Evaluating Slath](start/evaluating.md): what Slath is for, a sandbox
  to try it in, and what it doesn’t do yet.

## Install

- [Installing Slath](admin/install.md): with Docker Compose, Podman, or
  systemd.
- [Verifying a release](admin/verify.md): checking that a download is the
  one the project built.

## Set up

- [Configuration](admin/configuration.md): all settings and their defaults.
- [Setting up an instance from a file](admin/bootstrap.md): accounts,
  organizations, and repositories from one file.
- [Accounts and sign-in](admin/accounts.md): registration, OpenID Connect,
  two-factor authentication, organizations, and teams.
- [Email](admin/email.md): sending notifications and password resets.
- [Repositories on your server](admin/repositories.md): imports, maintenance,
  search engines, and limits.
- [Push protection](admin/push-protection.md): rejecting pushes that
  contain secrets.
- [Secrets and the master key](admin/secrets.md): what Slath encrypts and
  how to rotate the key.
- [Logo and links](admin/appearance.md): your own logo in the top bar, and links
  such as an imprint under every page.
- [CI on your server](ci/server.md): switching it on, and how much it
  may store.
- [Setting up a CI runner](ci/runner-setup.md): from an empty machine to the
  first job.
- [Configuring a runner](ci/runner-configuration.md): how many jobs it
  takes, and what each may use.

## Use

- [Getting around](user/navigation.md): your work, the top bar, and keys.
- [Signing in and connecting Git](user/connecting.md): SSH keys, access
  tokens, and how to protect your account.
- [Your settings](user/settings.md): appearance, time zone, shortcuts, and
  blocking somebody.
- [Repositories](user/repositories.md): creating one, who can see it, and
  who can do what.
- [Browsing code](user/code.md): folders, files, documents, history, and
  blame.
- [Issues](user/issues.md): keeping track of what’s broken or should change,
  and finding it again.
- [Writing texts](user/writing.md): the editor, links to people and issues,
  and attachments.
- [Notifications](user/notifications.md): what Slath tells you about, and how
  to change it.
- [Merge requests](user/merge-requests.md): from your first push to the end.
- [Stacks](user/stacks.md): merge requests of several commits that build on each
  other.
- [Changes and their versions](user/changes.md): how Slath recognizes a commit that
  you’ve rewritten.
- [Reviewing](user/reviewing.md): reading a change, commenting on it, and what an
  approval counts for.
- [Merging](user/merging.md): the ways to land a change, and testing changes together
  before they do.
- [Checks](user/checks.md): requiring that tests pass, and reporting results from
  other programs.
- [Protecting branches and tags](user/branch-rules.md): who may push, and what a
  change needs before it lands.
- [More or less review](user/review-rules.md): what a change touches, who owns it, and
  how much review it needs.
- [Templates](user/templates.md): what new issues and merge requests
  start from.
- [Forks](user/forks.md): contributing to repositories you can’t push to.
- [Merge requests from outside](user/outside.md): looking at the work of strangers
  before it takes up anybody’s time.
- [Projects](user/projects.md): the parts of a monorepo.
- [Releases](user/releases.md): giving a tag notes and files to download.
- [Private reports](user/private-reports.md): hearing of security problems
  before everybody does.

## Automate

- [CI runs](ci/runs.md): starting workflows, seeing why one failed, and
  running it again.
- [Workflow syntax](ci/features.md): what CI workflows can use, and how to
  check them.
- [Bringing workflows from GitHub](ci/migrating-from-github.md): what to
  change, and which commands do it for you.
- [Actions on your own server](ci/actions.md): how jobs get them without
  access to the internet.
- [Signing in elsewhere without a password](ci/identities.md): how a job
  proves to another service what it is.
- [Running agents as CI jobs](ci/agents.md): on your own runners, without
  storing a token of their bot.
- [Releasing from CI](ci/releases.md): building and publishing files when
  you push a tag.
- [Security of CI](ci/security.md): whose code runs where, and what a
  container doesn’t protect you from.
- [How Slath’s CI compares](ci/comparison.md): to GitHub Actions and other
  systems, and why Slath has its own runner.
- [Bots](user/bots.md): accounts for programs, with their own tokens and
  limits.
- [Webhooks](user/webhooks.md): telling other services what happened.
- [Working with AI agents](user/agents.md): how to start, and what an agent
  should be allowed to do.
- [Work orders](user/work-orders.md): giving a bot one task, and seeing its plan
  before it writes code.
- [Briefs and context records](user/briefs.md): what an agent tells its
  reviewers about a change.
- [Writing an agent](user/agent-api.md): getting everything in one request, and
  what to do if one is refused.
- [Connecting agents over MCP](user/mcp.md): Claude Code, Codex, and other
  MCP clients.

## Operate

- [Monitoring](admin/monitoring.md): health checks, metrics, logs, and the
  audit log.
- [Diagnosing an installation](admin/doctor.md): what `slath doctor` checks.
- [Operating runners](ci/runner-operation.md): whether jobs wait, and what
  to do if one doesn’t start.
- [Backup and restore](admin/backup.md)
- [Upgrading Slath](admin/upgrading.md)

## Reference

- [The `slath` command](cli/README.md): all commands, and their output for scripts.
- [API reference](api/openapi.json): the REST API under `/api/v1`.

## Contribute

- [Architecture](dev/architecture.md): how Slath is built.
- [Developer setup](dev/setup.md): building and testing Slath.
- [Testing](dev/testing.md): which tests to run when, and what the special ones are for.
- [Working on pages and guides](dev/interface.md): components, the documentation, and its
  pictures.
- [Keeping upgrades safe](dev/upgrades.md)
- [Releasing](dev/releasing.md)
