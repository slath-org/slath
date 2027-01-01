<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Email

Slath sends emails to verify accounts, to reset passwords, and to notify
people. If you don’t set up an SMTP relay, Slath hides these features, and an
administrator has to reset passwords instead.

Add the relay to your configuration like this:

```toml
[smtp]
host = "smtp.example.org"
port = 587
tls = "starttls"                       # starttls (587) | tls (465) | none
username = "slath"
password_file = "/etc/slath/smtp-password"
from = "Slath <noreply@example.org>"
```

With `tls = "starttls"`, Slath requires STARTTLS and never falls back to an
unencrypted connection. Please only use `none` if the relay runs on the same
machine. The file with the password should only be readable for the user
`slath`.

A background job sends the messages. If there’s a temporary problem, it tries
again with increasing delays, up to 8 times in total. If the problem is
permanent, for example because the recipient doesn’t exist, it doesn’t try
again. Under **Administration → Health**, you can see how many jobs have failed
for good, and messages that couldn’t be sent are among them. The server’s log
says what went wrong.

To check your settings, send yourself a test message:

```sh
slath admin send-test-email --to you@example.org
```

You can also do this under **Administration → Health**, in the section **Test
email**.

Some messages contain links that work only once. That’s why Slath encrypts all
messages with the master key while they’re waiting to be sent.

## Review reminders

Once an hour, Slath looks for reviews that nobody has answered. It then reminds
the reviewers, and also the authors of the merge requests that are waiting for
them. This happens once after 2 days and once after 7 days, unless the admins
of the repository choose other ages. At the last age, Slath also reminds people
once of changes that have [landed without a full
review](../user/review-rules.md#review-after-landing) and that nobody has
looked at since.

Reminders are normal notifications, so they appear in the inbox, and people
also get them by email unless they’ve turned that off. You can change how often
Slath checks for them, and how many merge requests it looks at each time:

```toml
[maintenance]
review_reminder_interval = "1h"

[limits]
review_reminders_per_sweep = 1000   # those waiting longest first; the rest wait for the next run
```
