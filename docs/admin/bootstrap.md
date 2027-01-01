<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Setting up an instance from a file

`slath admin apply FILE` creates users, organizations, bots, repositories, and
tokens from a TOML file. This is useful if you want to set up an instance with
a script, for example for tests, for a demo, or for AI agents, or if you want
to create the first accounts of a new installation.

```sh
sudo -u slath slath admin apply seed.toml
sudo -u slath slath admin apply seed.toml --output json
```

The command creates repositories on its own, so it has to run as the user that
the server runs as, which is `slath` in a normal installation. This user also
needs to be able to write to the folder with your file if Slath should put
passwords or tokens there.

You can run the same file as often as you like. Slath only creates what’s
missing and leaves everything else as it is, so the second run reports
`0 changes`. There are two exceptions: if the file sets `work_orders_only` for
a bot or a role for a collaborator, Slath changes the existing value to match.
It never deletes or renames anything.

If Slath can’t apply an entry, the command stops with an error. Everything it
has done before that stays, and you still get the passwords it has made for new
accounts, so you can fix the file and run the command again.

In the audit log, organizations, their members, repositories, and collaborators
are recorded as actions of the owner. Accounts, bots, and tokens are recorded
as actions of the system. Each run that changes something also adds one
`admin.apply` entry.

## The file

```toml
[[users]]
username = "ada"
email = "ada@example.org"
admin = true                          # site administrator (default false)
password_file = "secrets/ada-password"

[[orgs]]
name = "acme"
owners = ["ada"]                      # at least one; the first creates it
members = []

[[bots]]
name = "acme-agent"
owner = "acme"                        # a user or an organization

[[repos]]
namespace = "acme"
name = "app"
visibility = "private"                # public, internal, or private (default)
default_branch = "main"               # default main
collaborators = { "acme-agent" = "write" }

[[tokens]]
name = "agent"
bot = "acme-agent"                    # or user = "ada"
scopes = ["repo:write", "mrs:write"]
repos = ["acme/app"]                  # required for bots
days = 30                             # optional
file = "secrets/bot-token"
```

Paths are relative to the file. If the file contains a key that Slath doesn’t
know, you get an error.

If a bot should only work on [work orders](../user/work-orders.md), add
`work_orders_only = true` to it. Its token can then only read and claim orders,
so give it `scopes = ["work_orders:claim"]`.

For users, you can set `password_file`. If this file exists, Slath reads the
password from it. Otherwise, it generates a password and writes it to the file.
If you leave out `password_file`, Slath prints the generated password once.

Organizations get all the owners and members from the list who aren’t in them
yet. People who are already in an organization keep their role.

Bots are created for their owner. If there’s already a bot with the same name
that belongs to someone else, you get an error.

Repositories are created by the owner of their namespace. For an organization,
that’s its first owner. The collaborators from the list get the role that
you’ve set, even if they had a different one before.

Tokens follow the rules for [bot tokens](../user/bots.md#tokens) or personal
tokens. The tokens of people never expire unless you set `days`, and only site
administrators can get the scope `admin`. Slath creates a token if the account
has no active token with this name, or if its `file` is missing. In the second
case, it revokes the old token.

Slath writes passwords and tokens only to their files and never prints them,
except for the passwords of users without a `password_file`. The files have the
mode 0600, and new directories have 0700. Please keep them in a place where
only the people and agents who need them can read them.
