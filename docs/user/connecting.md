<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Signing in and connecting Git

You use your password only in the browser. Git and jj sign in with an SSH key
or with an access token, so your password never ends up in a script or in a
file on some machine. This guide shows how to set that up, and how to protect
your account.

## Cloning with an SSH key

This is the easiest way if you work on your own computer. If you don’t have a
key yet, create one:

```sh
ssh-keygen -t ed25519
```

Then go to **Settings → SSH keys** and paste the contents of the public key,
the file that ends with `.pub`, for example `~/.ssh/id_ed25519.pub`. Slath
takes Ed25519 and ECDSA keys, and RSA keys with at least 3072 bits. A key can
only belong to one account, because Slath recognizes you by it.

After that, copy the command from the **Clone** menu of a repository, with
**SSH** selected. It’s there for Git and for jj.

If you lose the computer, remove its key on the same page. The list shows when
each key was used last, which also helps you to find old ones.

## Cloning over HTTPS with a token

If SSH is blocked in your network, or for a script, use HTTPS and an access
token. Create one under **Settings → Access tokens**, and copy it at once,
because Slath shows it only this one time. When Git asks for a password, enter
the token instead. As username, use yours.

You don’t have to type it each time. A credential helper can remember it, for
example the ones that come with Git for Windows and macOS, or
`git config --global credential.helper cache` for a while.

When you create a token, you choose how long it’s valid, from 7 days to
forever, and what it can do. Give it only what it needs, so that not much
happens if somebody else gets it:

| Scope | What it allows |
|---|---|
| `repo:read` | Clone and fetch, and read everything in repositories |
| `repo:write` | Push, and change a repository’s settings |
| `issues:write` | Create and edit issues and comments |
| `mrs:write` | Create, review, and merge merge requests |
| `statuses:write` | Report the result of a check |
| `reports:write` | File, read, and answer [private reports](private-reports.md) of security problems |
| `user:read` | Read your profile, keys, tokens, and notifications |
| `user:write` | Change your profile and your SSH keys |
| `admin` | Manage the server. Only its administrators can choose this |

For cloning and pushing, `repo:write` is enough. A token can never do more than
you can yourself. If something runs without you, such as CI or an agent, give
it a [bot](bots.md) instead of your own token. A bot’s token only works for the
repositories you name, and everybody can see what the bot has done.

## Protecting your account

Everything about signing in is under **Settings → Security**. With two-factor
authentication, you need a code from an app on your phone in addition to your
password, so a stolen password alone is of no use. Keep the 10 recovery codes
that you get in a safe place. Each works once if you ever lose the phone.

A passkey is even easier. It signs you in with a security key or the way you
unlock your device, such as a fingerprint, and it replaces both the password
and the code. If the page doesn’t offer passkeys, your server’s address doesn’t
allow them.

If your server is connected to a sign-in provider, for example that of your
company, you can link it there, too.

Before you do something that matters, such as adding a key or deleting a
repository, Slath asks for your password or passkey again. This counts for 15
minutes. If you sign in through a provider and have no password, you sign in
there once more instead.

## Where you’re signed in

**Settings → Sessions** lists the browsers that are signed in to your account.
If you don’t recognize one or have forgotten to sign out somewhere, you can end
it from here, or all of them at once. Changing your password also signs out all
others. Unless your server is set up differently, you have to sign in again
after two weeks without a visit, and after 30 days in any case.

## Your email addresses

Slath sends notifications and links for a forgotten password to your primary
address. You can add others under **Settings → Email addresses**, for example
if some of your commits have a different one. Once you’ve confirmed an address,
commits that contain it show with your name and picture. Slath never shows your
addresses to others. In the commits that you push, everybody who can read the
repository can see them, though.
