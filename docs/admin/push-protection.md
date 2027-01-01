<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Push protection

If a push contains a secret such as an access token, Slath rejects it before
anybody can see it. No branch moves, no objects stay in the repository, and
there are no notifications, merge request updates, or webhooks. This works in
the same way for Git and jj, over HTTPS and SSH, and nobody has to set up
anything on their computer.

This diagram shows how Slath checks a push. The sections below explain the
parts:

```mermaid
flowchart TD
    accTitle: How push protection checks a push
    accDescr: A push arrives with its objects in quarantine. In mode off it is accepted. Otherwise Slath scans what the push adds and sets aside findings that an allowance or the allowlist on the default branch covers. In block mode, a remaining block-rule finding or a scan that could not finish rejects the push, leaves nothing behind, and prints allow links. Otherwise the remaining findings are printed as warnings and the push is accepted. After a rejection, removing the secret or allowing the finding lets the push through.

    Push[Push arrives, its objects in quarantine] --> Mode{Mode, at least the site minimum}
    Mode -->|off| Accept[Push accepted]
    Mode -->|warn or block| Scan[Scan what the push adds]
    Scan --> Allow[Set aside findings an allowance or the allowlist covers]
    Allow --> Block{Block mode, and a block-rule finding or an unfinished scan?}
    Block -->|no| Warn[Print the rest as warnings]
    Warn --> Accept
    Block -->|yes| Reject[Push rejected, nothing stays, allow links printed]
    Reject --> Fix[Remove the secret, or a writer allows it]
    Fix -.->|push again| Push
```

Slath applies the settings of a repository to every supported way into it,
before new content becomes visible. This doesn’t mean that a secret can never
get in. The rules find known formats and not every secret, and there are some
exceptions on purpose: the modes `warn` and `off`, allowances, the allowlist,
and imports, where Slath only reports what it finds.

Slath never shows a secret in full, neither in the output of the push nor in
API errors, logs, the audit log, notifications, or webhooks. Each rejected push
is recorded in the audit log as `push.secret_rejected`. The entry contains the
IDs of the rules and the fingerprints, but no secret, file name, or excerpt.

## What is scanned

Slath only scans what a push adds to the repository. This includes the files of
the new commits, their messages, and the messages of new annotated tags. It
skips binary files, and it never scans content again that’s already in the
repository.

For merge requests from forks, the settings of the target repository apply, no
matter which mode the fork has. If someone pushes to the branch in the fork,
Slath first checks what this would add to the target, and it doesn’t copy
anything until the check has passed. If it finds a secret that blocks the push,
the merge request stays at its previous revision. It lists the findings without
showing the secrets, and people who can write to the target get links to allow
them. The merge request is updated as soon as somebody allows the findings in
the target or pushes again without the secret. The allowlist of the target also
applies, as for any other push.

If you import a repository from another server, Slath scans it after the
import. It only reports what it finds, because the history already exists
elsewhere. The front page of the repository tells its administrators how many
possible secrets there are, so that they can revoke them. Findings that the
allowlist on the imported default branch covers are counted separately, as
allowed by the repository.

Slath also scans the messages of merge and squash commits, and suggestions that
somebody applies. The allowances and the allowlist of the repository apply
here, too.

## What a rejection looks like

```text
remote: slath: push rejected: 1 secret found (push protection)
remote: slath:   commit 3f2a9c81d0e4 config/deploy.env line 4: GitHub token (github-token)
remote: slath:     GITHUB_TOKEN=ghp_…
remote: slath:   Remove the secret from every commit that has it, revoke it, then push again:
remote: slath:     Git: git rebase -i 3f2a9c81d0e4^ (mark the commit "edit", fix it, git commit --amend, git rebase --continue)
remote: slath:     jj:  jj edit 3f2a9c81d0e4 (fix the file; descendants are rebased), then jj git push
remote: slath:   Not a secret? A repository writer can allow it, then push again unchanged:
remote: slath:     https://git.example.org/team/app/-/secret-scan/allow?fingerprint=9b1f…&rule=github-token
```

The output never contains the full secret. Please revoke the secret even if
you’ve removed it from your commits, because it has already left your machine.

## False positives and fixtures

Sometimes Slath finds something that isn’t a real secret. There are three ways
to deal with this.

If it’s a single finding, someone who can write to the repository can open the
link from the rejection. There, they can allow the finding for 1, 7, or 30 days
and give a reason if they like. After that, you can push again. You don’t need
any push options, so this also works with jj. The allowance only covers this
one value in this repository, which Slath recognizes by its fingerprint. The
page lists all current allowances, and the audit log records each of them
(`secret_scan.allow`). Bots can’t allow findings. If you want a second person
to decide, turn on **Only administrators may allow findings** next to the mode.
Writers still get the link then, but they can’t use it.

If you want to allow something permanently, add the file
`.slath/secret-scan.toml` to the default branch:

  ```toml
  [[allow]]
  path = "tests/fixtures/**"          # `**` any path (`**/` whole folders), `*` within a segment, `?` one character
  reason = "test keys, never used anywhere"

  [[allow]]
  fingerprint = "9b1f0c3e5a7d2b4f6e8a0c2d4f6b8a0e"   # from a rejection link
  ```

Slath only reads this file from the default branch, so a push can’t allow
itself. If you add an entry together with the secret, it has no effect. Merge
the entry first, for example in a merge request of its own.

If you move an existing repository to Slath, your first push to the empty
repository may contain secrets that are already known elsewhere. In this case,
the rejection also contains a link for the administrators of the repository.
With this link, they can accept all findings of the push in one step, which
allows them for a day. The audit log records this as
`secret_scan.accept_first_push`. Please revoke these secrets anyway.

## Repositories with secrets on purpose

Some repositories contain things that look like secrets for a good reason, for
example test keys and certificates, tests for scanner rules, material for
security training, or honeytokens. Push protection only decides what gets into
a repository. Slath never changes or hides anything in its views, diffs, raw
files, archives, forks, or backups. Here’s how you can work with such a
repository:

1. The best way is to start with the allowlist. Add the paths of your fixtures
   to `.slath/secret-scan.toml` on the default branch, as described above, and
   merge this file before the fixtures. From then on, Slath accepts everything
   with these paths and fingerprints. This includes pushes, messages of merge
   and squash commits, suggestions, and merge requests from forks.

2. You can also allow all findings of a push at once. If Slath rejects a push
   with two or more findings, the output contains a link for all of them:

   ```text
   remote: slath:   Or allow all 10 findings of this push at once, with one reason and one period:
   remote: slath:     https://git.example.org/team/app/-/secret-scan/accept/0190…
   ```

   Everybody who may allow findings can use this link. These are the writers,
   or only the administrators if you’ve turned on **Only administrators may
   allow findings**. They have to confirm that it’s them, and neither bots nor
   tokens can do it. They enter one reason and choose 1, 7, or 30 days for all
   findings. The audit log records this as a single `secret_scan.allow_push`
   with all fingerprints. The link is valid for 24 hours, and the links of the
   single findings lead to it as well. Both pages say what each finding is (for
   example “OpenSSH private key”) and where it is (file, line, and commit), but
   never show the secret.

3. Forks copy the history without scanning it again, and they also get the
   allowlist, because it’s on the default branch.

4. When you import a repository, Slath counts the findings separately that the
   allowlist on its default branch covers. You’ll find them as
   `secret_findings_allowed` in the report, and on the front page as allowed by
   the repository. They aren’t counted as secrets that you have to revoke.

If you’ve set `minimum = "block"` for the whole site, nobody can choose the
mode `off`. Use paths in the allowlist for your fixtures instead.

## Modes

Administrators of a repository can choose its mode under **Settings → General →
Push protection**. They have to confirm that it’s them before they can change
it.

- With **block**, which is the default, findings of `block` rules reject the
  push, and findings of `warn` rules are printed as warnings.
- With **warn**, all findings are printed as warnings, and nothing is rejected.
- With **off**, Slath doesn’t scan pushes.

In the configuration of the site, you can set a minimum for all repositories:

```toml
[push_protection]
minimum = "block"   # off (default) | warn | block
```

## Limits

The scan has limits, so that a huge push can’t keep the server busy. If Slath
can’t finish a scan in `block` mode, it rejects the push and tells you which
limit was reached. An administrator can then raise the limit:

```toml
[limits]
secret_scan_file_max_bytes = "8MiB"    # larger text files can't be scanned
secret_scan_push_max_bytes = "512MiB"  # all new text of one push
secret_scan_timeout = "60s"
```

## Rules

This is version `2027.1.1` of the rules. Slath ignores placeholders such as
`example`, `changeme`, `<token>`, `${VAR}`, or repeated characters. The time
for a scan only grows linearly with the length of the text.

| Rule | Tier | Finds |
|---|---|---|
| `slath-token` | block | Slath’s own tokens (`slath_pat_`, `slath_bot_`, `slath_tsk_`, `slath_rnr_`, `slath_reg_`, `slath_job_`, `slath_idt_`), exactly, by prefix and checksum |
| `private-key` | block | PEM private key blocks with key material (RSA, DSA, EC, OpenSSH, PGP, PKCS #8); findings name the key type, such as “OpenSSH private key” |
| `github-token` | block | GitHub tokens (`ghp_`, `gho_`, `ghu_`, `ghs_`, `ghr_`) |
| `github-fine-grained-token` | block | GitHub fine-grained tokens (`github_pat_`) |
| `gitlab-token` | block | GitLab personal access tokens (`glpat-`) |
| `aws-access-key-id` | block | AWS access key IDs (`AKIA…`, `ASIA…`) |
| `slack-token` | block | Slack tokens (`xoxb-`, `xoxp-`, …) |
| `stripe-secret-key` | block | Stripe live secret and restricted keys (`sk_live_`, `rk_live_`) |
| `google-api-key` | block | Google API keys (`AIza…`) |
| `npm-token` | block | npm access tokens (`npm_`) |
| `pypi-token` | block | PyPI API tokens (`pypi-AgEIcHlwaS5vcmc…`) |
| `url-credentials` | block, or warn | Passwords in URLs and connection strings (`scheme://user:password@host`) |
| `generic-assignment` | warn | Assignments such as `password = "…"`, `api_key: "…"` |

Projects often contain addresses for development, such as
`postgres://postgres:postgres@localhost/app`. That’s why `url-credentials`
ignores hosts that only exist in examples, such as `example.com`. If the host is
the same machine (`localhost`) or a name without a dot, as services in a
container network have, nobody else can use the password, so you only get a
warning for it. A password that repeats the user’s name is usually a default.
Slath ignores it for such local hosts, and warns you about it for all others.

You can turn off built-in rules, or add your own:

```toml
[push_protection]
disable = ["url-credentials"]

[[push_protection.rule]]
id = "acme-key"
description = "ACME internal key"
regex = 'acme_(?P<secret>[0-9a-f]{32})'   # the "secret" group, if present, is the secret
tier = "block"                             # block | warn
```

Your team can also use the same patterns locally, for example in an editor or a
pre-commit tool, but nobody has to.
