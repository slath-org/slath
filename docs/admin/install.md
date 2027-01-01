<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Installing Slath

Slath is a single program, `slath`. It needs PostgreSQL 15 or newer, Git, and
OpenSSH for access over SSH. Git has to be 2.56.1 or newer, and
`slath config check` tells you if yours is too old.

There are two supported ways to run it: in containers with
[Docker Compose](#docker-compose) or [Podman](#podman), or directly on a
[Linux machine with systemd](#systemd).

You don’t need a powerful machine for this. For one person or a small team, an
older computer with Linux and a 64-bit processor is enough, for example a Mac
with an Intel processor. Our example server with 67 small repositories uses
about 150 MB of memory, including its database, while nobody works on it.
You’ll need more for more people and larger repositories. CI jobs run on a
[runner](../ci/runner-setup.md). If it only runs code of people you trust, it
can share the machine with Slath.

## Docker Compose

The files in `deploy/compose/` start PostgreSQL, Slath, and sshd. They use the
published image `ghcr.io/slath-org/slath`, which already contains the right
versions of Git and OpenSSH, so nothing has to be built on your machine. The
`sshd` container only has access to the volume with the IPC socket, and not to
the one with your data. You can read why under [Users and
permissions](#users-and-permissions).

1. Download the four files of the release that you want to install. If you’d
   like to check their signature, use the `slath-compose-<version>.tar.gz` from
   the release instead, as described in [Verifying a release](verify.md).
   You’ll find them in its folder `compose`.

   ```sh
   mkdir slath && cd slath
   v=0.5.0
   for f in compose.yml Caddyfile postgres-init.sh .env.example; do
       curl -fsSLO "https://raw.githubusercontent.com/slath-org/slath/v$v/deploy/compose/$f"
   done
   cp .env.example .env
   ```

2. Set two values in `.env`. `SLATH_DB_PASSWORD` can be any long random string,
   for example from `openssl rand -hex 24`. `SLATH_PUBLIC_URL` is the address
   that people will use. Everything else has a default, and the file lists all
   optional settings.

3. Start everything:

   ```sh
   docker compose up -d --wait
   ```

   On the first start, the `init` service creates the master key in the data
   volume, and `slath` sets up the database. This takes a few seconds, and
   thanks to `--wait`, the command only ends when Slath is ready.

4. Create the first administrator. Please use your own name, because names such
   as `admin` and `root` are reserved. Slath generates a random password and
   prints it once:

   ```sh
   docker compose run --rm slath admin create-user --admin \
       --username ada --email ada@example.org
   ```

5. Open `SLATH_PUBLIC_URL` (<http://localhost:3000> by default) and sign in.
   The administration requires two-factor authentication. Set it up under
   **Settings → Security**, then sign out and sign in again with a code. You’ll
   find more about this in [Accounts and sign-in](accounts.md).

   Now you can create a repository and clone it. Over HTTPS, the password is a
   personal access token. If you want to use SSH, add your key under
   **Settings → SSH keys** first:

   ```sh
   git clone http://localhost:3000/ada/project.git
   git clone ssh://git@localhost:2222/ada/project.git
   ```

6. Copy the master key to a safe place now, and keep it separate from your
   backups:

   ```sh
   docker compose cp slath:/var/lib/slath/master.key ./master.key
   ```

7. If you want to change a setting, for example to [switch on
   CI](../ci/server.md), put it into a `compose.override.yml`, as described
   under [With Docker Compose](configuration.md#with-docker-compose).

If you want to update Slath later, set `SLATH_VERSION` in `.env` to the new
release or download its `compose.yml`, and run `docker compose up -d`. Before
each update, Slath makes a backup in the `backups` volume, where it keeps the
two newest ones. [Upgrading](upgrading.md) explains the details.

If you only wanted to try Slath, you can remove it again together with
everything that’s stored in it. This deletes all repositories, accounts, and
backups, and you can’t undo it:

```sh
docker compose down -v
```

### TLS

If your server is public, leave HTTP on `127.0.0.1`, which is the default, and
use the `tls` profile. It starts Caddy in front of Slath, and Caddy gets a
certificate for the host in `SLATH_PUBLIC_URL`:

```sh
# in .env
SLATH_PUBLIC_URL=https://git.example.org
```

```sh
docker compose --profile tls up -d
```

On a private network, you can choose between two other ways. With
`SLATH_TLS=internal`, Caddy uses a certificate authority of its own. Your
clients have to trust its root certificate, which you can print with
`docker compose exec caddy cat /data/caddy/pki/authorities/local/root.crt`.
With `SLATH_TLS=files`, you can use your own certificate. Put `cert.pem` and
`key.pem` into `./certs`, or set `SLATH_CERTS_DIR` to a different folder.
`slath doctor` warns you before a certificate of a public authority expires,
but not before one that you’ve made yourself does.

Caddy has a fixed address in the Compose network. Slath trusts only this
address to report where a request really comes from (`X-Forwarded-For`). If
your machine already uses the default subnet `172.29.79.0/24` for something
else, set `SLATH_SUBNET`, `SLATH_DYNAMIC_RANGE`, and `SLATH_PROXY_IP` in
`.env`.

### Behind your own web server

If a web server on the same machine already uses the ports 80 and 443, leave out
the `tls` profile and let that server pass the requests on to `127.0.0.1:3000`.
This is a complete example for nginx 1.25.1 or newer:

```nginx
server {
    listen 443 ssl;
    listen [::]:443 ssl;
    http2 on;
    server_name git.example.org;

    ssl_certificate /etc/letsencrypt/live/git.example.org/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/git.example.org/privkey.pem;

    # Slath has limits of its own, and it explains them to Git and jj.
    client_max_body_size 0;

    location / {
        proxy_pass http://127.0.0.1:3000;
        proxy_http_version 1.1;
        proxy_set_header Connection "";
        proxy_set_header Host $host;
        # Replaces what the visitor sent, so that nobody can fake an address.
        proxy_set_header X-Forwarded-For $remote_addr;

        # Pass clones and pushes on directly, without writing them to disk.
        proxy_buffering off;
        proxy_request_buffering off;
        # A little longer than Slath's own limit of 10 minutes without data.
        proxy_read_timeout 11m;
        proxy_send_timeout 11m;
        client_body_timeout 11m;
    }
}
```

Slath only believes `X-Forwarded-For` if the request comes from a proxy that it
trusts. For Slath, your web server has the address of the gateway of the
container network. Start the containers once, read the address, and set it as
`SLATH_PROXY_IP` in `.env`. Then run `docker compose up -d` again:

```sh
docker network inspect slath_default \
    --format '{{(index .IPAM.Config 0).Gateway}}'
```

With rootless Podman, your web server doesn’t have the address of the gateway,
but the one of Slath’s own container. Because this one can change, trust the
whole network of the containers in your `compose.override.yml` instead:

```yaml
services:
  slath:
    environment:
      SLATH__SERVER__TRUSTED_PROXIES: '["172.29.79.0/24"]'
```

To check that it works, sign in and look at **Settings → Sessions**, or at the
audit log in the administration. You should see your own address there. If you
see the one of the gateway, Slath takes all visitors for the same person, so
they also share the limit for failed sign-ins.

SSH doesn’t go through the web server. Its port `2222` is open to the outside by
default. If you’d like to have short clone addresses without a port, port 22 has
to be free on the machine: set `SLATH_SSH_BIND=0.0.0.0:22` and
`SLATH_SSH_PORT=22`.

### Health checks

All containers report their health to Docker or Podman. `postgres` is healthy
when it accepts connections. `slath` is healthy when `/-/readyz` answers, which
means that the database, the data directory, and the background workers are
fine. `sshd` is healthy when it greets SSH clients. The last two use
`slath healthcheck` for this, which is part of the image.

```sh
docker compose ps              # STATUS shows (healthy) or (unhealthy)
docker events --filter event=health_status
```

If the first start includes an update, it can take a while. That’s why the
check allows ten minutes before it counts failures. If you want to monitor
Slath from outside, use `GET /-/readyz`. It answers with 200 if Slath can work,
and with 503 if it can’t. In that case, the logs tell you the reason.
[Monitoring](monitoring.md) describes what else you can keep an eye on.

### When SSH closes the connection

After a few failed attempts to sign in, sshd refuses the client’s address for
up to ten minutes. People then see `Connection closed` or `Connection reset`
instead of `Permission denied`, even with the right key. Waiting helps, and the
log says what happened:

```sh
docker compose logs sshd | grep penalty
```

Docker and Podman can pass on many clients with the same address, which belongs
to the container’s network. The image excludes that address, so one person with
a wrong key doesn’t lock out the others. But it can’t know about a network of
yours whose members share an address on the way to your server, such as an
office. You can exclude it as well: write `PerSourcePenaltyExemptList` and the
addresses into a file, separated by commas, and mount it in the `sshd`
container as `/etc/ssh/sshd_config.d/05-addresses.conf`. sshd takes the first
list that it finds, so also add the addresses that
`docker compose exec sshd cat /etc/ssh/sshd_config.d/10-shared-addresses.conf`
shows.

### Configuration

The image reads `/etc/slath/slath.toml`, which comes from
`deploy/docker/slath.toml`. You can override each key with an environment
variable `SLATH__<SECTION>__<KEY>` in your
[`compose.override.yml`](configuration.md#with-docker-compose), or mount your
own file in the same place. You’ll find all keys and their defaults in
[Configuration](configuration.md).

## Podman

The same Compose file also works with rootless Podman 4.7 or newer. We’ve
tested it with Podman 6.1 and Docker Compose 5.6 as its provider. You can
follow all steps under [Docker Compose](#docker-compose) if you replace
`docker compose` with `podman compose`. Before you start, run these commands
once, as the user who runs Slath:

```sh
systemctl --user enable --now podman.socket   # the API that Compose talks to
loginctl enable-linger "$USER"                # keep running after logout
systemctl --user enable podman-restart.service  # start the containers at boot
```

Then go to the folder with the four files and start the containers:

```sh
podman compose up -d --wait
podman compose ps            # (healthy) next to each service
```

There are a few differences you should know about:

- `podman compose` needs another program to do its work. It uses
  `docker-compose` (Compose v2) if it’s installed, and `podman-compose`
  otherwise. Please use Compose v2, because the file expects that `slath` only
  starts once `postgres` is healthy.
- Podman runs the health checks with systemd timers of your user session. They
  need `systemd --user`, and the lingering that you’ve switched on above keeps
  it running. You can run a check by hand with
  `podman healthcheck run <container>`, and follow changes with
  `podman events --filter event=health_status`.
- Rootless Podman can’t use ports below 1024. The ports for HTTP (`3000`) and
  SSH (`2222`) are fine, but the `tls` profile needs `80` and `443`. You can
  allow them with `sudo sysctl net.ipv4.ip_unprivileged_port_start=80`, and
  make this permanent in `/etc/sysctl.d/`. Or you can use a reverse proxy that
  runs on the machine itself.
- You can leave SELinux in enforcing mode, because the Compose file labels the
  files that it mounts (`Caddyfile` and `postgres-init.sh`). Only the folder
  with your own certificates is left as it is. If you use `SLATH_TLS=files`,
  label it yourself with `chcon -Rt container_file_t certs`.
- The containers run as separate users inside your user namespace, and their
  volumes are in `~/.local/share/containers/storage/`. Please don’t copy this
  folder while Slath is running. [Backup](backup.md) describes how to back up
  the volumes instead.
- If the networks don’t start and you see
  `netavark: nftables error: "nft" did not return successfully`, the nftables
  of your machine doesn’t work with the firewall rules of netavark. Rootless
  setups don’t need these rules, so you can set `firewall_driver = "none"` in
  the `[network]` section of `~/.config/containers/containers.conf`.

## systemd

On a Linux machine with systemd, `slath setup` does most of the work for you.

1. Install PostgreSQL 15 or newer, Git, and OpenSSH from your distribution, and
   start PostgreSQL. Slath also needs the contrib modules of PostgreSQL. On
   RHEL-based systems, they’re in the package `postgresql-contrib`.

   Look at `git --version` now. Many distributions still come with a Git that’s
   older than 2.56.1, and then the setup stops in step 3. On Ubuntu, you get a
   new one from the [PPA of the Git
   maintainers](https://launchpad.net/~git-core/+archive/ubuntu/ppa). Anywhere
   else, you can [build
   it](https://git-scm.com/book/en/v2/Getting-Started-Installing-Git) and
   install it into `/usr/local`. The setup takes `/usr/local/bin/git` if it’s
   there, and otherwise the one of your distribution.

2. Download the binary for your machine from the release and [verify its
   signature](verify.md). It needs glibc 2.39 or newer, which comes with Debian
   13, Ubuntu 24.04, RHEL 10, Fedora 40, and later versions. Then install it as
   root, because sshd only runs the key lookup if nobody else can write to the
   program. `$v` is the version, as in the guide on verifying, and on ARM64,
   the name contains `aarch64`:

   ```sh
   install -m 0755 "slath-$v-x86_64-linux" /usr/local/bin/slath
   ```

   Instead of downloading it, you can also copy `/usr/bin/slath` out of the
   container image, or build the program yourself with
   `(cd web && npm ci && npm run build) && cargo build --release --locked -p slath`.
   The [development setup](../dev/setup.md) lists what you need for this.

3. Look at what the setup would do, and then run it as root:

   ```sh
   slath setup --check --public-url https://git.example.org
   slath setup --public-url https://git.example.org \
       --admin-username ada --admin-email ada@example.org
   ```

   This creates everything that Slath needs:

   - the service account `slath` and the user `git` for SSH, which are
     described under [Users and permissions](#users-and-permissions);
   - `/etc/slath` with the master key, the configuration, and a file with the
     database URL, which contains a random password;
   - the database and its role. The setup does this as the local `postgres`
     user or through the address in `--pg-admin-url`. If neither is possible,
     it prints the two SQL statements that you have to run;
   - the systemd unit and the drop-in file for sshd.

   After that, it checks the result, sets up the schema, creates the
   administrator and prints the password once, starts `slath.service`, and
   reloads sshd. If you leave out the options, it asks you for the values.

   You can run the setup again whenever you want. It repairs missing files and
   wrong owners or modes, but it never rewrites your configuration, your master
   key, or your database URL. If everything is as it should be, it doesn’t
   change anything.

4. Copy `/etc/slath/master.key` to a safe place, and keep it separate from your
   backups.

5. Set up a reverse proxy that forwards HTTPS for your public URL to
   `127.0.0.1:3000`. You can use the [example for
   nginx](#behind-your-own-web-server). Slath only trusts a proxy that connects
   from `127.0.0.1`. If yours has a different address, add it to
   `server.trusted_proxies` in `/etc/slath/slath.toml`.

6. Sign in and set up two-factor authentication under **Settings → Security**,
   which the administration requires. Then sign in again with a code, create a
   repository, and clone it over HTTPS and SSH.

If your machine already has a `git` user for something else, you have to set up
Slath by hand and choose another name. The files that the setup writes are in
`deploy/systemd/` and `deploy/sshd/slath.conf` in the source. Use your name in
`sysusers-slath.conf`, in the service’s `SupplementaryGroups=`, and in the
drop-in file for sshd, and in the configuration in `storage.socket_group` and
in `git.ssh_user`, which is the name that the pages show in clone addresses.

## Users and permissions

Slath uses two users of the operating system to keep the server and the SSH
login apart:

- `slath` runs `slath serve`. It owns the data directory and reads the
  configuration, the database URL, and the master key. Git also runs as
  `slath`, for HTTPS as well as SSH.
- `git` is the user for the SSH login. sshd runs `slath ssh-keys` and
  `slath ssh-serve` as this user. It has its own UID and isn’t in the group
  `slath`. All that its group may do is connect to the IPC socket. The two
  helpers use this socket to send the key lookup and the SSH session to the
  server. The server then decides whether the access is allowed, and runs Git
  on the session’s stdin and stdout.

The socket is `/run/slath/slath.sock`. It has the mode 0660 and is in a
directory with the mode 0710, and `slath serve` hands both of them to the group
in `storage.socket_group`.

This diagram shows what each user runs, and what it can reach:

```mermaid
flowchart TD
    accTitle: What runs as which user
    accDescr: HTTPS reaches slath serve through the reverse proxy. SSH reaches sshd, which runs slath ssh-keys and slath ssh-serve as the user git. They reach slath serve only over the IPC socket. slath serve runs as the user slath, runs Git and its hooks, and alone reads the data directory, the configuration, the master key, and PostgreSQL.

    Https[Browsers, git, and jj over HTTPS] --> Proxy[Reverse proxy]
    Ssh[git and jj over SSH] --> Sshd[sshd]
    subgraph GitUser [User git]
        Helpers[slath ssh-keys and slath ssh-serve]
    end
    subgraph SlathUser [User slath]
        Serve[slath serve]
        Git[Git, with slath hook]
        Files[Data directory, configuration, master key]
    end
    Proxy -->|HTTP| Serve
    Sshd --> Helpers
    Helpers -->|IPC socket| Serve
    Serve --> Git
    Git -.->|hooks, IPC socket| Serve
    Serve --> Files
    Serve --> Db[(PostgreSQL)]
```

If there’s a bug in the helpers, or in anything else that runs as `git`, it
therefore doesn’t expose the database credentials, the master key, or the
repositories. With Docker Compose, the `sshd` container doesn’t have access to
them, either. A few rules keep it that way:

- Don’t add anyone but `slath` to the group `git`, and don’t run anything but
  sshd’s helpers as `git`. Whoever can open the socket can name any SSH key to
  the server.
- Don’t add `git` to the group `slath`, and don’t make the data directory,
  `/etc/slath`, or the secret files readable for the group `git` or for
  everyone. `slath config check` tells you if they are.
- Pass the database URL with `database.url_file` (mode 0640, group `slath`),
  and not in a configuration file that others can read.
- Keep the user `slath` in the group that’s set in `storage.socket_group`.
  Otherwise, `slath serve` can’t hand the socket to this group and doesn’t
  start.

## Disks and power loss

When Slath confirms a push or a merge, it has already synced everything that
belongs to it to the disk. This means that your work survives a power cut or a
crash of the machine. However, that’s only true if the disk and the file system
really keep what they report as synced:

- Put the data directory on a local file system such as ext4, XFS, or Btrfs,
  and don’t change how it handles syncs. For example, don’t use `nobarrier`, or
  `sync=disabled` on ZFS.
- If Slath runs in a virtual machine, choose a cache mode for its disk that
  passes syncs on. With QEMU and libvirt, that’s any mode except `unsafe`.
- The same applies to the data of PostgreSQL. Its settings `fsync`,
  `synchronous_commit`, and `full_page_writes` are on by default, and you
  should leave them on.

The time that a small push takes depends on how fast your disk can sync. If a
push has fewer than 20 objects, Slath stores each of them in a file of its own
and syncs it. This is why we recommend a solid-state disk: on a spinning disk,
small pushes are noticeably slower. Larger pushes are stored as a single pack,
which only takes a few syncs, no matter how big it is.

## Next steps

- `slath doctor` checks your installation and tells you what to fix. You can
  read more about it in [Diagnosing an installation](doctor.md).
- [Backup and restore](backup.md) explains how to protect your data.
- [Upgrading](upgrading.md) explains how to update to a new release.
- `slath fsck` compares the repositories with the database. If you add
  `--reconcile`, it also repairs refs that were changed outside of Slath. The
  command checks the lists of merge requests, too. They show a stored value for
  whether a merge request is ready, and `--reconcile` corrects it where it’s
  wrong. This value is only for display and never decides about a merge.
- [Monitoring](monitoring.md) describes the health checks, the metrics for
  Prometheus, the logs, and the audit log.
- [Configuration](configuration.md) lists all settings with their defaults.
