<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: AGPL-3.0-or-later
-->

# Accounts and sign-in

## Registration

`[auth] registration` decides who can create accounts:

- `disabled` (default): only administrators, with `slath admin
  create-user` or under **Administration → Users**. `/-/register` doesn't
  exist.
- `invite`: people with an invitation link. Administrators create links
  under **Administration → Invitations**; a link works once, for 7 days, and
  can be revoked. A link bound to an email address requires that address,
  which then counts as confirmed (and, with email configured, the link is
  sent to it).
- `open`: anyone can register on the sign-in page. With email configured,
  new accounts must confirm their address before they can create
  repositories or organizations.

Registrations are limited to 5 per IP address per 15 minutes.

## Limits on sign-in attempts

After 10 wrong passwords or second-factor codes for one account within 15
minutes (`limits.login_failures_per_account`), or 50 from one IP address
(`limits.login_failures_per_ip`), further attempts are refused until those
15 minutes are over, even with the right password. An attempt counts before
it's checked, and the right password takes back only its own attempt: it
doesn't give more tries at the code. Entering the password again for a
sensitive action and resetting it by email count towards the same limit.

## Email addresses and password resets

With [email](email.md) configured, each new account's address gets a
confirmation link (valid for 48 hours). Users change their address under
**Settings → Profile**; the new address is unconfirmed until its link is
used, and the old address is told about the change.

**Forgot your password?** on the sign-in page sends a reset link to a
confirmed address. The answer is the same whether or not an account has the
address. A link is valid for 30 minutes and works once; at most three are
sent per account and hour. Setting a new password signs out every session
of the account. Accounts with two-factor authentication must also enter a
code (or a recovery code) to reset the password.

Without email, the sign-in page asks users to contact an administrator.

## Signing in with OpenID Connect

People can sign in with an OpenID Connect provider (Keycloak, Dex,
Authentik, Google Workspace, Microsoft Entra ID, …). Register Slath as a
confidential client with the redirect URI
`<public_url>/-/login/oidc/<key>/callback`, then add the provider:

```toml
[[auth.oidc]]
key = "company"                 # used in URLs
display_name = "Company login"  # shown on the sign-in button
issuer = "https://id.example.com/realms/main"   # must equal the tokens' iss
client_id = "slath"
client_secret_file = "/etc/slath/oidc-company.secret"
# scopes = ["openid", "email", "profile"]
# allow_registration = false    # create accounts at first sign-in
# open_to_anyone = false        # anybody can get an account there
# trust_email = false           # see below
# counts_as_mfa = false         # sign-ins satisfy second-factor requirements
```

- Slath uses the Authorization Code flow with PKCE, a single-use `state`
  that expires after ten minutes and only works in the browser that
  started the sign-in, and a `nonce`. ID tokens must be signed with RS256,
  ES256, or EdDSA by a key from the provider's key set (never `none`), and
  `iss`, `aud`, `azp`, `exp`, `iat`, and `nonce` are checked. Discovery and
  keys are fetched from the issuer and kept for a day; the provider must
  use HTTPS (plain HTTP is accepted only for a provider on the same
  machine, for testing).
- An account is linked to a provider identity by issuer and subject, never
  by email. People link a provider under **Settings → Security** after
  confirming their password; unlinking needs the same.
- The last way to sign in stays: an account made through a provider has no
  password, so its last provider can't be unlinked, or its last passkey
  removed, before its owner sets a password. A link to a provider that is
  no longer configured doesn't count as a way to sign in, and neither does
  a passkey whose browser didn't say that it works without a username.
- At the first sign-in with an unknown identity, `allow_registration`
  lets the person create an account by choosing a username. If the
  provider's verified email belongs to an existing account and
  `trust_email` is on, Slath doesn't link it; it tells the person to sign
  in to that account and link the provider there.
- Set `open_to_anyone = true` for a provider where anybody can make an
  account, such as a public code host. Together with `allow_registration`,
  Slath then knows that strangers can come in, and offers what helps against
  [spam and abuse](#spam-and-abuse).
- Accounts with two-factor authentication still enter a code after an
  OIDC sign-in unless the provider has `counts_as_mfa = true`. Suspended
  accounts can't sign in this way either.
- Profile pictures from the provider are never loaded.

What happens when the provider sends someone back to Slath:

```mermaid
flowchart TD
    accTitle: Signing in with OpenID Connect
    accDescr: After the provider sends the browser back and the ID token is checked, a sign-in started to link the provider under Settings links the identity to the signed-in account. Otherwise an identity linked to an active account signs in, with a code if the account has a second factor and the provider does not count as one. An unknown identity whose trusted, verified email belongs to an account is told to sign in there and link the provider. Otherwise allow_registration lets the person choose a username and creates the account, and without it there is no account to sign in to. Suspended accounts never sign in.

    Back[Provider sends the browser back, ID token checked] --> Purpose{Started to link it under Settings?}
    Purpose -->|yes| Linked[Identity linked to the signed-in account]
    Purpose -->|no| Known{Identity linked to an account?}
    Known -->|yes, account active| Second[A code if it has a second factor, unless counts_as_mfa]
    Second --> In[Signed in]
    Known -->|yes, suspended| Ends[No sign-in]
    Known -->|no| Email{trust_email on and an account has the verified email?}
    Email -->|yes| There[Sign in to that account and link the provider there]
    Email -->|no| Reg{allow_registration on?}
    Reg -->|yes| Pick[Choose a username, account created]
    Pick --> In
    Reg -->|no| Ends
```

## Spam and abuse

Strangers can make accounts if `auth.registration` is `open`, or if a
provider has both `allow_registration` and `open_to_anyone`. On such a server:

- People can report issues, merge requests, comments, accounts, and
  repositories to you: with the flag next to what somebody wrote, and under
  "More actions" on the page of an account. Where only people you know have
  accounts, these entries aren't shown.
- **Administration → Reported content** lists what was reported, with the text
  as it was at that moment, even if it was changed or deleted since. Everything
  that was said about the same thing stands together. "Resolve" ends all of it;
  what you write there goes to the audit log.
- Administrators with a confirmed address get an email about new reports, at
  most one a day. It doesn't say what was reported.
- Only site administrators see reports. Whoever is reported isn't told, and
  whoever reported something doesn't hear what you did.
- An account can report `limits.content_reports_per_day` things a day (20 by
  default). A resolved report is deleted after `limits.content_report_days`
  (90 by default), with its copy.

An account that a stranger has made counts as new for `limits.new_account_days`
(3 by default; 0 turns this off). Meanwhile, it can make within a day:

| Setting | Default | What |
|---|---|---|
| `limits.new_account_items_per_day` | 10 | issues and merge requests together |
| `limits.new_account_comments_per_day` | 50 | comments and reviews |
| `limits.new_account_repositories_per_day` | 10 | repositories, with forks and imports |

What its bots make counts, too. Issues, merge requests, and comments don't
count in repositories where the account has a role, such as its own. The limits
never hold for accounts that you have made, that an invitation has brought, or
that came through a provider without `open_to_anyone`, and not for accounts
that existed before Slath 0.5.

Everybody can also [block accounts](../user/settings.md#blocking-somebody) for
their own repositories, and organizations for theirs.

### Suspending, and hiding what somebody wrote

Suspending an account keeps what it has written, because most suspended
accounts belong to people who have left. For spam and abuse, choose "Suspend
and hide everything they wrote", next to a report or under **Administration →
Users**. You can do that later, too. For the account and its bots:

- Titles and texts of issues, comments, reviews, and private reports become
  "Hidden by an administrator", for administrators as well. Open issues are
  closed.
- Merge requests that didn't land are closed and can't be found any more. Those
  that landed stay, without their texts.
- Approvals and requests for changes no longer count.
- The account's page, picture, and attachments are gone, and its repositories
  become private.

"Show what they wrote" brings the texts back, and so does reactivating the
account. What was closed stays closed, and a repository stays private if it has
another owner by now or somebody has set its visibility since. If the account is deleted, its hidden
texts are deleted, too. The history of a repository never changes: if something
bad was merged, revert it. A commit that somebody pushed to a merge request
stays readable for those who know its ID. Both choices are in the audit log.

## Two-factor authentication

Users turn on two-factor authentication under **Settings → Security**: they
scan a QR code with an authenticator app (or type the setup key), confirm
with a code, and get 10 single-use recovery codes. From then on, signing in
and confirming sensitive actions need a 6-digit code (or a recovery code)
besides the password.

- A code works once. Codes from the previous and next 30-second step are
  accepted, for clocks that are slightly off.
- Five wrong codes end the sign-in attempt; failures also count toward the
  account's sign-in limit.
- Turning two-factor authentication off needs the password and a code.
  Users get an email when it's turned on or off and when a recovery code is
  used to sign in (if email is configured).

### Passkeys

Under **Settings → Security**, users add passkeys: the device's screen lock
(fingerprint, face, PIN) or a security key. A passkey signs in on its own
(**Sign in with a passkey**), works as the second step after the password,
and confirms sensitive actions. Every passkey must verify the user, so it
counts as two-factor authentication.

Passkeys need `server.public_url` to use a host name (not an IP address)
and, except for `localhost`, HTTPS. Without that, the passkey options are
hidden. The relying party ID is the host of `public_url`, and only that
exact origin is accepted.

### Administrators

With `[auth] require_mfa_for_admins = true` (the default), administrator
powers apply only when the administrator signed in with a second factor,
and to tokens and SSH keys only if the account has one. Until then, an
administrator is treated like a regular user, and the pages show a notice
explaining what to do.

### Lost devices

A user who lost their authenticator signs in with a recovery code. Without
one, an administrator removes their second factors:

```sh
slath admin reset-mfa --username alice
```

This also signs the user out everywhere. It's recorded in the audit log, and
the user gets an email. They then sign in with their password and set up
two-factor authentication again.

### Forgotten passwords

Users reset a forgotten password themselves through the link on the sign-in
page, which Slath emails to their primary address. Without email, or when
they can't reach their address, an administrator sets a new one:

```sh
slath admin reset-password --username alice
```

This prints a generated password once; pass `--password-stdin` to choose one
instead (it must meet the usual rules: 12 characters or more, not the
username or email address). The user is signed out everywhere, the reset is
recorded in the audit log, and the user gets an email when email is on.
Their second factors stay; remove those with `reset-mfa`. Bots don't have
passwords and are refused.

### Email addresses

An account can have several email addresses and chooses one of them as
primary under *Settings → Email addresses*. Password resets and
notifications go to the primary address; commits with any confirmed
address show as the account, with its avatar. Each address counts only
once it's confirmed through the link Slath emails to it, and a confirmed
address belongs to one account. Only a confirmed address can become
primary, and the primary address can only be removed when it's the last
one. An account has at most `limits.emails_per_account` (10) addresses.

Without email, the links can't be sent: an administrator confirms an
address for the account instead (it becomes primary if the account has
none). This is recorded in the audit log. Bot accounts have no email
addresses, and the command refuses them.

```sh
slath admin add-email --username alice --email alice@work.example
```

### Deleting accounts

People delete their own account at the end of *Settings → Profile*
(**Delete account…**, after confirming their password). Administrators
delete a person's account from the command line:

```sh
slath admin delete-user --username alice
```

Deletion is refused while the person owns a repository (transfer or
delete it first) or is the only owner of an organization. The only active
site administrator can't delete their own account; the command still does,
and says that no administrator is left. Otherwise the
account is anonymized at once: its profile, email addresses, password,
second factors, passkeys, OpenID Connect links, sessions, tokens, and SSH
keys are removed, and so are its organization and team memberships and
repository grants. Comments, reviews, and records stay and show "a
deleted user"; the username stays reserved, so nobody can take it over.

What depended on the person ends with it: their bots are stopped (as by
**Stop bot**, audited with the reason `owner_deleted`), the work orders
they delegated end `stopped`, and their open merge requests need someone
with write access to take responsibility before they can be marked ready
or merged. The command lists those merge requests. Organization bots
aren't affected. The same holds, for one repository, when a person loses
write access to it. Deletion is audited as `user.delete`. Earlier backups
keep the account as it was.

## Organizations and teams

A user's role on a repository is the highest of everything that grants
one: being a collaborator, being in a team with access, owning the
organization (admin), every member's default access (none or read),
owning the namespace (admin), and site administration (admin). Removing
any grant takes effect on the next request.

- **Teams:** organization owners create teams under the organization's
  **Teams** page and add organization members. A repository's
  administrators give a team of the same organization a role under
  **Settings → Access**. Leaving the organization also removes a user
  from its teams; deleting a team ends the access it gave.
- **Member policies** (organization **Settings**): the access every member
  gets (none, or read for every repository), and **Require two-factor
  authentication**. With the requirement, members and collaborators
  without a second factor lose access to the organization's repositories
  until they set one up (public repositories stay readable).
- **Merge requests** (organization **Settings**): after how many days without
  activity a merge request counts as stalled, in the repositories that don't
  set it themselves.

## Bots

Bots are accounts for automation and AI agents, owned by a person or an
organization ([Bots](../user/bots.md)). They never sign in and work only
through the tokens and SSH keys their owner gives them. These settings
apply to all of them:

```toml
[auth]
bot_token_default_days = 30   # validity of a new bot token
bot_token_max_days = 90       # the longest validity an owner can choose

[limits]
bot_requests_per_hour = 2000  # API requests per bot and hour
bot_pushes_per_hour = 600     # pushes per bot and hour, HTTP and SSH together
agent_wait = "50s"            # the longest an API request waits for a change
agent_waits_per_user = 20     # requests of one account that wait at a time
```

Agents can let a request
[wait for a change](../user/agents.md#surfaces-for-programs) instead of
asking again and again. If a proxy in front of Slath closes requests that
take longer than a minute, keep `agent_wait` below its limit.

To create a bot and a token on the server, for example while setting up an
instance for agents:

```sh
slath admin create-bot --owner alice --name alice-ci \
  --token-scopes repo:write,mrs:write --repo alice/app --output json
```

The token is printed once. The owner can see and revoke it later.

To set up several accounts, bots, repositories, and tokens at once, and
repeatably, use a bootstrap file with `slath admin apply`
([Setting up an instance from a file](bootstrap.md)).

Suspending a person under **Administration → Users** also suspends their
bots; reactivating the person reactivates those bots. Bots suspended on
their own stay suspended, and can't be reactivated while their owner is
suspended. Each suspension's audit entry counts the bots it affected.

`slath admin bot stop NAME` stops a bot at once, without signing in: it's
suspended, its tokens are revoked, its SSH keys removed, and its pushes
refused. `slath admin bot start NAME` re-enables a stopped bot without
credentials. Owners and organization owners can do the same through the
API (see [Bots](../user/bots.md#stopping-a-bot)); reactivating a bot under
**Administration → Users** also ends its stop.

**Administration → Bots** lists every bot with its owner, state, and
activity (in every repository), with **Stop** and **Re-enable** for each,
and **Freeze bots** for all of them. On the server, freeze them with
`slath admin bot freeze` (or `PUT /api/v1/admin/bot-freeze` with a token
that has the `admin` scope). Frozen bots can't use their tokens or SSH
keys and their pushes are refused; nothing is revoked, and
`slath admin bot unfreeze` restores access. `--org ORG` freezes only an
organization's bots, as its owners can through the API.
