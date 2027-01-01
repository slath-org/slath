<!-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de> -->
<!-- SPDX-License-Identifier: CC-BY-SA-4.0 -->
# Slath

Slath is a secure, self-hosted code forge where Git and
[Jujutsu](https://jj-vcs.github.io/jj/) users collaborate on equal terms.

> **Early development.** Since 0.3, releases are built for others to
> install: prebuilt, signed binaries and a container image, and every
> release updates from 0.3 on. Before 1.0, minor releases may still change
> interfaces; read the changelog before updating.

A small installation needs only Slath, PostgreSQL, Git, and OpenSSH.

Website and documentation: <https://slath.org>

## What works in 0.5

- **Merge requests:** from branches and forks, with a revision per push,
  changes tracked across rebases by jj change IDs or their content (no client
  setup for Git or jj), diffs and interdiffs, review threads, suggestions,
  approvals, requested reviewers, a merge box that names what’s missing, and
  merging on the server by fast-forward, rebase, merge commit, or squash.
- **Stacks:** a merge request of several changes is reviewed change by
  change, with versions per change, approvals that hold while a change
  keeps its patch, and a stack view beside each change. Land part of a
  stack, or merge by pushing the target branch with `git push` or `jj git
  push`; `refs/for/main` and `jj git push --change` open merge requests
  without a branch of your own.
- **Review at scale:** facts Slath computes from the diff, path classes,
  owners per folder (`OWNERS.toml`), review tiers, viewed files and hunks,
  an accountable person for every merge request, lists grouped by
  readiness, and Your work across repositories.
- **Agents:** work orders delegate an issue or merge request to a bot with
  a short-lived task token, limits, an optional plan to approve, trusted
  instructions from the target branch, and a record of what happened.
  Change briefs, context records, and AI involvement keep what an agent
  claims apart from what Slath saw. An MCP endpoint (`/api/mcp`) with
  recipes for Claude Code and Codex, and an agent sandbox to try it.
- **Monorepos:** projects from `.slath/projects.toml` or Cargo, pnpm, uv,
  and Go workspaces, required checks for some projects only, tag rules,
  function names in diffs, and repository maintenance for large
  repositories.
- **Forks:** fork a repository, keep it in sync, and open merge requests from
  it; maintainers can push to a fork’s merge request branch.
- **CI:** workflows in the syntax of GitHub Actions, run by `slath-runner` on
  your own Linux machines or Macs, in containers or on the machine itself.
  Code from outside waits for an approval and gets no secrets. `slath ci`
  checks, previews, and runs workflows on your computer, and a merge queue
  tests what will land.
- **Releases:** notes and files for a tag, prepared as a draft by people,
  bots, or a workflow, and published for good.
- **Checks and automation:** commit statuses with line annotations, required
  checks in branch protection, webhooks, deploy keys, and bot accounts with
  their own tokens, limits, and a kill switch.
- **Push protection:** pushes that contain secrets are rejected before
  anything is stored, with time-limited allowances and an allowlist for
  false positives.
- **Accounts:** local users with passwords, passkeys, two-factor
  authentication, sessions, sudo mode, SSH keys, scoped personal access
  tokens, avatars, and several confirmed email addresses. Sign-in with OpenID
  Connect providers, registration by invitation or open sign-up, and password
  reset by email.
- **Organizations and repositories:** owners, members, teams, collaborators
  with read/write/maintain/admin roles, public, internal, and private
  repositories, branch protection, sensitive paths, renames with redirects,
  archiving, a trash for deleted repositories, and import from another Git
  server.
- **Issues and notifications:** a Markdown editor, labels, milestones,
  assignees, references, closing keywords, attachments, templates, search, an
  inbox and email for issues and merge requests, and private reports of
  security problems.
- **Git and Jujutsu:** clone and push over HTTPS and SSH (protocol v0 and v2),
  with a push policy enforced in managed hooks. Every merge request flow is
  tested with Git-made, jj-made, and mixed stacks.
- **Code browser:** files, READMEs in every folder, rendered Markdown and
  reStructuredText with Mermaid diagrams, highlighted code and diffs,
  blame, history, commits, branches, tags, raw files, and archive
  downloads.
- **API:** a REST API under `/api/v1` with an OpenAPI document, and MCP for
  agents.
- **Operations:** `slath setup` for systemd hosts and Docker Compose with
  the published image; updates by installing the new version and
  restarting; scheduled backups, `slath doctor`, an audit log, encrypted
  secrets with key rotation, repository maintenance, and Prometheus
  metrics.
- **Web UI:** built for WCAG 2.2 AA and checked with axe, with light and dark
  themes; it works with mouse, touch, and keyboard, and loads no fonts or
  scripts from other sites. Every installation serves its own documentation.

Not yet: wikis, CI jobs on Windows, and moving issues and merge requests from
other forges to Slath. See the [roadmap](https://slath.org) for what comes
next.

## Installing

Follow [docs/admin/install.md](docs/admin/install.md) for Docker Compose or
systemd, [docs/admin/verify.md](docs/admin/verify.md) to verify the
downloads, [docs/admin/backup.md](docs/admin/backup.md) for backups, and
[docs/admin/upgrading.md](docs/admin/upgrading.md) for updates. See
[CHANGELOG.md](CHANGELOG.md) for everything in this release. Every
installation serves its own version’s documentation at `/-/docs/`
(**Help** in the footer), also without internet access. Those pages ask
search engines not to index them, so searches lead to the published
documentation on slath.org.

## Development

[docs/dev/architecture.md](docs/dev/architecture.md) explains how Slath
is built. See [docs/dev/setup.md](docs/dev/setup.md) to get started; in short:

```sh
just setup && just dev-db && just tools && just check
```

## Contributing

Contributions are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) first;
all commits need a DCO sign-off. Everyone taking part follows the
[Code of Conduct](CODE_OF_CONDUCT.md), and [GOVERNANCE.md](GOVERNANCE.md)
describes how decisions are made. Report security vulnerabilities privately
as described in [SECURITY.md](SECURITY.md).

## License

The server is licensed under the
[GNU Affero General Public License v3.0 or later](LICENSE). See
[LICENSES/](LICENSES/README.md) for the licenses of other parts.
Hosting repositories on Slath doesn’t affect their licenses.
