<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Accounts and sign-in

## Registration

With `registration` in the section `[auth]`, you decide who can create an
account:

- With `disabled`, which is the default, only administrators can create
  accounts. They do this with `slath admin create-user` or under
  **Administration → Users**. The page `/-/register` doesn’t exist in this
  case.
- With `invite`, people need an invitation link. Administrators create these
  links under **Administration → Invitations**. A link works once and for 7
  days, and you can revoke it at any time. You can also bind a link to an email
  address. The person then has to use this address, and it counts as confirmed.
  If you’ve set up email, Slath sends them the link.
- With `open`, anyone can register on the sign-in page. If you’ve set up email,
  new accounts have to confirm their address before they can create anything,
  such as repositories, issues, or comments.

Slath allows 5 registrations per IP address within 15 minutes.

## Limits on sign-in attempts

To protect accounts from people who guess passwords, Slath limits the number of
failed attempts within 15 minutes. The limit is 10 wrong passwords or codes for
one account (`limits.login_failures_per_account`) and 50 from one IP address
(`limits.login_failures_per_ip`). After that, Slath refuses all further
attempts until the 15 minutes are over, even with the right password.

Each attempt counts before Slath checks it. If the password is right, Slath
only takes back this one attempt, so knowing the password doesn’t give anyone
more tries at the code. The same limit applies when someone enters their
password again for a sensitive action, or resets it by email.

## Email addresses and password resets

If you’ve set up [email](email.md), each new account gets a link to confirm its
address, which is valid for 48 hours. People can add more addresses and choose
the primary one under **Settings → Email addresses**. A new address only counts
once they’ve used its link, and if another one becomes the primary address,
Slath tells the old one.

If someone has forgotten their password, they can select **Forgot your
password?** on the sign-in page, and Slath sends a link to their confirmed
address. The page shows the same answer whether or not an account has this
address, so nobody can use it to find out who has an account. The link is valid
for 30 minutes and works once. Slath sends at most three of them per account
and hour. If the account uses two-factor authentication, the person also has to
enter a code or a recovery code. Once they’ve set a new password, all sessions
of the account are signed out.

Without email, the sign-in page asks people to contact an administrator.

## Signing in with OpenID Connect

People can also sign in with an OpenID Connect provider such as Keycloak, Dex,
Authentik, Google Workspace, or Microsoft Entra ID. Register Slath there as a
confidential client with the redirect URI
`<public_url>/-/login/oidc/<key>/callback`. Then add the provider to your
configuration:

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

Slath links an account to an identity of the provider by its issuer and
subject, and never by email. People can link a provider under **Settings →
Security** after they’ve confirmed their password, and they can remove the link
in the same way.

If someone signs in with an identity that Slath doesn’t know yet, they can
create an account and choose a username, but only if `allow_registration` is
on. It’s possible that the email address from the provider already belongs to
another account. If the provider has verified the address and `trust_email` is
on, Slath asks the person to sign in to that account and link the provider
there. It never links the two by itself.

If anybody can create an account at the provider, for example because it’s a
public code host, please set `open_to_anyone = true`. Together with
`allow_registration`, this tells Slath that strangers can come in, and it then
offers tools against [spam and abuse](#spam-and-abuse).

People who use two-factor authentication still have to enter a code after
they’ve signed in with the provider, unless you’ve set `counts_as_mfa = true`
for it. Suspended accounts can’t sign in this way, either.

Slath makes sure that nobody loses their last way to sign in. An account that
was created through a provider has no password. The owner has to set one before
they can unlink the last provider or remove the last passkey. A link to a
provider that’s no longer in your configuration doesn’t count as a way to sign
in. The same is true for a passkey if its browser didn’t say that it works
without a username.

This diagram shows what happens when the provider sends someone back to Slath:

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

If you need the technical details: Slath uses the Authorization Code flow with
PKCE, a `nonce`, and a `state` that works only once, expires after ten minutes,
and is bound to the browser that started the sign-in. ID tokens must be signed
with RS256, ES256, or EdDSA by a key from the provider’s key set, and never
with `none`. Slath checks `iss`, `aud`, `azp`, `exp`, `iat`, and `nonce`. It
fetches the discovery document and the keys from the issuer and keeps them for
a day. The provider must use HTTPS. For tests, Slath also accepts plain HTTP if
the provider runs on the same machine. It never loads profile pictures from the
provider.

## Spam and abuse

If strangers can create accounts on your server, Slath gives you some tools
against spam and abuse. This is the case if `auth.registration` is `open`, or
if a provider has both `allow_registration` and `open_to_anyone`.

People can then report issues, merge requests, comments, accounts, and
repositories to you. They’ll find a flag next to what somebody has written, and
an entry under “More actions” on the page of an account. If only people you
know have accounts, they don’t see any of this.

You’ll find the reports under **Administration → Reported content**. The page
shows the text as it was when it was reported, even if somebody has changed or
deleted it since, and it groups all reports about the same thing. “Resolve”
closes all of them at once, and what you write there goes to the audit log.
Administrators with a confirmed address also get an email about new reports,
but at most one a day. The email doesn’t say what was reported.

Only site administrators can see the reports. The person who was reported
doesn’t learn about it, and the person who reported something doesn’t hear what
you’ve done. An account can report up to 20 things a day
(`limits.content_reports_per_day`). Slath deletes a resolved report together
with its copy of the text after 90 days (`limits.content_report_days`).

If a stranger has created an account, it counts as new for 3 days. You can
change this with `limits.new_account_days`, and 0 turns it off. During this
time, the account can only create a limited number of things per day:

| Setting | Default | What it limits |
|---|---|---|
| `limits.new_account_items_per_day` | 10 | issues and merge requests together |
| `limits.new_account_comments_per_day` | 50 | comments and reviews |
| `limits.new_account_repositories_per_day` | 10 | repositories, including forks and imports |

Things that the account’s bots create count as well. Issues, merge requests,
and comments don’t count if the account has a role in the repository, for
example because it’s their own. The limits also don’t apply to accounts that
you’ve created yourself, that came with an invitation or through a provider
without `open_to_anyone`, or that existed before Slath 0.5.

Everybody can also [block accounts](../user/settings.md#blocking-somebody) for
their own repositories, and organizations can do the same for theirs.

### Suspending, and hiding what somebody wrote

If you suspend an account, everything it has written stays, because most
suspended accounts belong to people who have left. For spam and abuse, choose
“Suspend and hide everything they wrote” instead. You’ll find it next to a
report or under **Administration → Users**, and you can also do it later. This
is what happens with the account and its bots:

- The titles and texts of issues, comments, reviews, and private reports are
  replaced with “Hidden by an administrator”. Administrators can’t see them
  anymore, either. Open issues are closed.
- Merge requests that haven’t landed are closed, and nobody can find them
  anymore. Those that have landed stay, but without their texts.
- Approvals and requests for changes no longer count.
- The account’s page, picture, and attachments disappear, and its repositories
  become private.

You can bring the texts back with “Show what they wrote”, or by reactivating
the account. Everything that was closed stays closed. A repository stays
private if it has a different owner by now, or if somebody has changed its
visibility in the meantime. If you delete the account, its hidden texts are
deleted, too. The audit log records both hiding and showing.

The history of a repository never changes, so if something bad was merged, you
have to revert it. If somebody has pushed a commit to a merge request, people
who know its ID can still read it.

## Two-factor authentication

People can turn on two-factor authentication under **Settings → Security**.
They scan a QR code with an authenticator app or type in the setup key, confirm
this with a code, and get 10 recovery codes that work once each. From then on,
they need a 6-digit code or a recovery code in addition to their password, both
for signing in and for confirming sensitive actions.

Each code works only once. Slath also accepts the code before and the code
after the current one, because some clocks are slightly off. After five wrong
codes, the person has to start signing in again, and the failures also count
towards the limit of the account.

To turn two-factor authentication off, people need their password and a code.
If you’ve set up email, they get a message when it’s turned on or off, and when
someone signs in with a recovery code.

### Passkeys

People can also add passkeys under **Settings → Security**. A passkey uses a
security key or the screen lock of a device, for example a fingerprint, a face,
or a PIN. It can replace the password completely (**Sign in with a passkey**),
serve as the second step after the password, or confirm sensitive actions.
Slath requires that each passkey verifies the person, so it counts as
two-factor authentication.

Passkeys only work if `server.public_url` contains a host name instead of an IP
address, and if it uses HTTPS. The only exception is `localhost`, which works
without HTTPS. Otherwise, Slath hides the options for passkeys. The relying
party ID is the host of `public_url`, and Slath only accepts exactly this
origin.

### Administrators

By default, administrators need a second factor. As long as they haven’t signed
in with one, Slath treats them like everybody else, and a notice on the pages
explains what they have to do. Their tokens and SSH keys also only have the
rights of an administrator if the account has a second factor. You can turn
this off with `require_mfa_for_admins = false` in the section `[auth]`.

### Lost devices

If someone has lost their authenticator, they can sign in with a recovery code.
If they don’t have one, an administrator can remove their second factors:

```sh
slath admin reset-mfa --username alice
```

This also signs them out everywhere, adds an entry to the audit log, and sends
them an email. They can then sign in with their password and set up two-factor
authentication again.

### Forgotten passwords

If people forget their password, they can reset it with the link on the sign-in
page, which Slath sends to their primary address. If you haven’t set up email,
or if they can’t access their address, an administrator can set a new password:

```sh
slath admin reset-password --username alice
```

Slath generates the password and prints it once. If you want to choose it
yourself, use `--password-stdin`. The usual rules apply: it needs at least 12
characters and can’t be the username or the email address. The command signs
the person out everywhere, adds an entry to the audit log, and sends them an
email if you’ve set this up. Their second factors stay, but you can remove them
with `reset-mfa`. The command refuses bots, because they don’t have passwords.

### Email addresses

An account can have several email addresses, up to 10 by default
(`limits.emails_per_account`). Under **Settings → Email addresses**, people
choose which one is their primary address. Slath uses it for password resets
and notifications. Commits with any of the confirmed addresses are shown with
the account and its avatar.

An address only counts once the person has confirmed it with the link that
Slath sends to it, and a confirmed address can only belong to one account. Only
a confirmed address can become the primary one. People can’t remove their
primary address while they still have others.

Without email, Slath can’t send these links, so an administrator can confirm an
address for someone else. If the account has no primary address yet, it becomes
the primary one. The audit log records this. Bots have no email addresses, so
the command refuses them.

```sh
slath admin add-email --username alice --email alice@work.example
```

### Deleting accounts

People can delete their own account at the end of **Settings → Profile**. They
select **Delete account…** and confirm their password. Administrators can
delete someone’s account from the command line:

```sh
slath admin delete-user --username alice
```

Slath refuses this as long as the person owns a repository or is the only owner
of an organization. The repository has to be deleted, or the organization given
another owner, first. The only active site administrator can’t delete their own
account in the settings. The command does it anyway, and tells you that there’s
no administrator left.

When an account is deleted, Slath anonymizes it at once. It removes the
profile, email addresses, password, second factors, passkeys, OpenID Connect
links, sessions, tokens, and SSH keys. It also removes the person from all
organizations, teams, and repositories. Their comments, reviews, and records
stay, but they show “a deleted user”. The username stays reserved, so nobody
else can take it over.

This also affects everything that depended on the person. Their bots are
stopped, as if someone had selected **Stop bot**, with the reason
`owner_deleted` in the audit log. Work orders that they had delegated end as
`stopped`. Before their open merge requests can be marked ready or merged,
someone with write access has to take responsibility for them, and the command
lists these merge requests. Bots of organizations aren’t affected. The same
things happen for a single repository if a person loses write access to it.

The audit log records the deletion as `user.delete`. Please keep in mind that
older backups still contain the account.

## Organizations and teams

There are several ways to get a role in a repository. Someone can be a
collaborator, be in a team with access, or be a member of an organization that
gives all its members access (none or read). Owners of the organization or the
namespace are admins of its repositories, and so are site administrators. If
several of these apply, the highest role counts. If you take one of them away,
this takes effect with the next request.

Owners of an organization can create teams on its **Teams** page and add
members of the organization to them. The administrators of a repository can
then give a team of the same organization a role under **Settings → Access**.
If someone leaves the organization, they also leave its teams. If you delete a
team, its members lose the access that it gave them.

In the **Settings** of an organization, its owners can choose a few things for
all its repositories:

- They can choose the access that every member gets, which is either none, or
  read for every repository.
- With **Require two-factor authentication**, members and collaborators without
  a second factor lose access to the repositories of the organization until
  they’ve set one up. They can still read public repositories.
- They can choose after how many days without activity a merge request counts
  as stalled. Repositories can still set their own value.

## Bots

[Bots](../user/bots.md) are accounts for automation and AI agents. They belong
to a person or an organization, never sign in, and only work with the tokens
and SSH keys that their owner gives them. These settings apply to all bots:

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

Agents don’t have to ask again and again whether something has changed, because
a request can [wait for a change](../user/agent-api.md#waiting-for-a-change). If
you have a proxy in front of Slath that closes requests after a minute or so,
please set `agent_wait` to a shorter time.

You can also create a bot and a token on the server, for example while you’re
setting up an instance for agents:

```sh
slath admin create-bot --owner alice --name alice-ci \
  --token-scopes repo:write,mrs:write --repo alice/app --output json
```

Slath prints the token once. The owner can see it in their list later, and
revoke it.

If you want to set up several accounts, bots, repositories, and tokens at once,
you can use `slath admin apply` with a file, as described in [Setting up an
instance from a file](bootstrap.md).

If you suspend a person under **Administration → Users**, their bots are
suspended, too. If you reactivate the person, these bots come back as well.
Bots that you’ve suspended separately stay suspended, and you can’t reactivate
them while their owner is suspended. The audit log says how many bots each
suspension has affected.

In an emergency, you can stop a bot at once with `slath admin bot stop NAME`,
without having to sign in. This suspends the bot, revokes its tokens, removes
its SSH keys, and refuses its pushes. `slath admin bot start NAME` enables it
again, but it needs new tokens and keys. The owner of a bot and the owners of
an organization can do the same through the API, as described in
[Bots](../user/bots.md#stopping-a-bot). Reactivating a bot under
**Administration → Users** also ends its stop.

Under **Administration → Bots**, you’ll find all bots with their owner, their
state, and what they’ve done in all repositories. You can stop or enable each
of them with **Stop** and **Re-enable**. With **Freeze bots**, you can pause
all of them at the same time. On the server, the command for this is
`slath admin bot freeze`, or you can use `PUT /api/v1/admin/bot-freeze` with a
token that has the `admin` scope. While bots are frozen, they can’t use their
tokens or SSH keys, and Slath refuses their pushes. Nothing is revoked, so
`slath admin bot unfreeze` gives them their access back. If you add
`--org ORG`, only the bots of this organization are frozen. Its owners can do
this through the API, too.
