<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Developer setup

This guide takes you from an empty Linux machine to a Slath that you’ve built
yourself, with all checks green. If you want to contribute, also read
[CONTRIBUTING.md](https://github.com/slath-org/slath/blob/main/CONTRIBUTING.md),
and [Architecture](architecture.md) for how everything fits together.

## Prerequisites

You need these programs:

- Rust, installed with [rustup](https://rustup.rs). It fetches the right
  version by itself, because `rust-toolchain.toml` names it.
- Git 2.56.1 or later, and better the latest, which is what CI uses. If your
  distribution has an older one, `scripts/install-git.sh 2.98.0` builds it for
  you. Set `SLATH_TEST_GIT` to its path then, so that the tests use it.
- Node.js 22 or later, for building the scripts and styles of the pages.
  `web/.nvmrc` says which version CI uses.
- Python 3.11 or later, curl, and jq, for scripts and tests.
- Docker with Compose, or Podman, for the database. If you have both and prefer
  Podman, set `SLATH_CONTAINER_ENGINE=podman`.

## Steps

Run these commands in your clone:

```sh
cargo install --locked just     # once, if you don't have just yet
just setup                      # installs cargo-nextest, cargo-deny, zizmor, sqlx-cli; creates .env
just dev-db                     # starts PostgreSQL 18 on 127.0.0.1:54329
just tools                      # installs the pinned jj versions for the compat tests
just check                      # UI bundle, fmt, clippy, tests, cargo deny, guards, zizmor
just test-e2e                   # browser tests (Playwright container, all browsers)
```

`cargo install` puts programs into `~/.cargo/bin`, so this folder has to be in
your `PATH`. If something is missing, `just check` says so right at the
beginning.

The database listens on port 54329. If you need another one, set
`SLATH_DEV_DB_PORT` before `just dev-db`, and change `DATABASE_URL` in the file
`.env`, which `just setup` has created.

## Running your own server

To see your changes in the browser, start a server from your clone. It needs a
small configuration and a key. You only create them once:

```sh
mkdir -p target/dev
cat > target/dev/slath.toml <<END
[server]
public_url = "http://localhost:3000"
listen = "127.0.0.1:3000"

[database]
url = "postgres://slath:slath@127.0.0.1:54329/slath"

[storage]
data_dir = "$PWD/target/dev/data"
run_dir = "$PWD/target/dev/run"

[secrets]
master_key_file = "$PWD/target/dev/master.key"
END
export SLATH_CONFIG=$PWD/target/dev/slath.toml
cargo run -p slath -- admin gen-key --output target/dev/master.key
```

Then start it. It creates its tables by itself:

```sh
just web                        # the scripts and styles of the pages
cargo run -p slath -- serve
```

In a second terminal, where you’ve also set `SLATH_CONFIG`, create an account.
The command prints a password, and you can then sign in at
<http://localhost:3000>:

```sh
cargo run -p slath -- admin create-user --admin --username ada
```

Git works over HTTP with this server, but not over SSH, because this needs
accounts of its own on the machine. If you’d rather have a server that already
contains people, code, and merge requests, use `just docs-screenshots --serve`.
For emails, `just dev-mail` starts a server that catches them. It listens for
SMTP on `127.0.0.1:1025` (with `tls = "none"`), and you can read them at
<http://127.0.0.1:8025>.

## Useful recipes

`just --list` shows all recipes. You’ll need these most often:

| Recipe | What it does |
|---|---|
| `just check` | Runs everything that has to be green before a commit |
| `just test`, `just test-e2e-quick` | Run the tests that you choose ([Testing](testing.md)) |
| `just fmt` | Formats the code |
| `just web` | Builds the scripts and styles after a change in `web/src` |
| `just migrate` | Applies your new migration to the development database |
| `just sqlx-prepare` | Writes down the queries after you’ve changed one, so that Slath can be built without a database |
| `just dev-db-stop`, `just dev-db-reset` | Stops the database, or deletes it |
| `just hooks` | Checks the workflows with zizmor whenever you commit a change to `.github/` |

## Trying the CI runner

To try CI with your own server, add `enabled = true` under `[ci]` to its
configuration and start it again. Then write a `runner.toml` for the runner, so
that it doesn’t need any folders of the system. What’s commented out is
optional:

```toml
state_dir = "target/runner"
# jobs = 2
# [container]
# engine = "podman"
# image = "docker.io/library/debian:13"
# memory_mib = 4096
# cpus = 2.0
# processes = 4096
# disk_mib = 20480
# Without it, apt and most database images don't work.
# may_change_users = false
```

Open **Settings → CI** of a repository. Under **Runners**, choose where the
jobs should run and select **Show commands**. The page then shows a command
with a token that works once within the next hour. Scripts get one with
`POST /api/v1/repos/OWNER/NAME/ci/runners/registration-token`. Use it with your
file, and start the runner:

```sh
slath-runner --config runner.toml register http://127.0.0.1:3000 --token TOKEN
slath-runner --config runner.toml run
```

If a job doesn’t start, `slath-runner --config runner.toml doctor` says why.

The runner copies itself into the container of each job, so it mustn’t need any
shared libraries. A normal `cargo build` makes one that does.
`just test-runner` leaves the right one in `target/static`. Slath refuses
`register --host`, which runs jobs without a container, on the machine that it
runs on itself. To try it, you need a second machine or a virtual one.
