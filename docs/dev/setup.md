<!-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de> -->
<!-- SPDX-License-Identifier: CC-BY-SA-4.0 -->
# Developer setup

This gets a clean Linux machine from zero to a green `just check`.

## Prerequisites

- Rust via [rustup](https://rustup.rs). `rust-toolchain.toml` pins the version,
  and rustup installs it on first use.
- The newest stable Git release (currently 2.98.0), and at least 2.56.1,
  which Slath requires. `scripts/install-git.sh 2.98.0` builds it if your
  distribution lags behind, and `SLATH_TEST_GIT` points the tests at it.
- Python ≥ 3.11 (helper scripts and their tests).
- Node.js ≥ 22 (`web/.nvmrc` names the version CI uses) to build the UI
  bundle that the server embeds. It's needed at build time only.
- curl and jq: a test runs the agents guide's upload script, which uses
  them.
- Docker (with the compose plugin) or Podman (with `podman compose`) for the
  development database.

## Steps

```sh
cargo install --locked just     # once, if you don't have just yet
just setup                      # installs cargo-nextest, cargo-deny, zizmor, sqlx-cli; creates .env
just dev-db                     # starts PostgreSQL 18 on 127.0.0.1:54329
just tools                      # installs the pinned jj versions for the compat tests
just check                      # UI bundle, fmt, clippy, tests, cargo deny, guards, zizmor
just test-e2e                   # browser tests (Playwright container, all browsers)
```

`cargo install` puts binaries in `~/.cargo/bin`, which must be on `PATH`.
`just check` first runs `just tools-check`, which fails at once and names
any tool it needs that isn't on `PATH`, rather than after the long steps.
CI runs `just check` in three parts on three machines: one runs every
check with a third of the tests, the others the rest of the tests
(`SLATH_TEST_PARTITION=hash:2/3 just test` runs the second third locally).

The compatibility tests also need Docker (or Podman, via
`SLATH_CONTAINER_ENGINE=podman`) for the SSH server fixture. Set
`SLATH_SKIP_SSH_TESTS=1` or `SLATH_SKIP_JJ_TESTS=1` to skip those suites.

### Git and jj clients

`tests/compat/versions.toml` pins the client versions with their
SHA-256: the newest stable Git, and the current jj release plus the
previous two. The compatibility tests use `$SLATH_TEST_GIT` (default
`/usr/bin/git`) and every jj in `$SLATH_TEST_JJ` (colon-separated paths;
default: the ones `just tools` installed). `scripts/install-git.sh
<version>` builds a pinned Git, with `--breaking-changes` the way Git
3.0 will be by default; `scripts/install-jj-latest.sh` installs the
latest jj release, checked against the digest GitHub publishes for it.

The nightly workflow `.github/workflows/compat-matrix.yml` runs the
whole client suite with the pinned Git, every pinned jj, and the latest
jj release. It compares Slath's predicted jj IDs with each real jj
binary, and runs a jj without `change-id` headers, mixed Git and jj
teams, every merge request flow for Git-made, jj-made, and mixed stacks,
forks, and tag pushes. Its report (`scripts/compat_report.py`) names
each client and marks a jj release that isn't pinned yet. A red nightly
or manual run opens or comments on the issue labeled `compat-matrix` and
blocks the next release; the next green run closes it. A second cell
runs the suite with the pinned Git built for the defaults of Git 3.0.
Its report says which formats that build gives new repositories, and its
failures go to the issue labeled `git-3-preview` without blocking
anything. The tests' clients make SHA-1 repositories even then, because
Slath doesn't host SHA-256 ones yet. When a new jj release passes, pin
it in `versions.toml` and drop the oldest.

### Push benchmark

`tests/perf/` measures push throughput: several Git clients push new
commits to their own branches of one repository over HTTP, as one person,
against a real server. The test suite runs it for 3 seconds with 4 clients
so it keeps working; `just bench-push` runs it against a release build
with 8 clients for 60 seconds (`SLATH_BENCH_PUSH_CLIENTS`,
`SLATH_BENCH_PUSH_SECONDS`). With `SLATH_BENCH_PUSH_REF_FORMAT=reftable`,
the repository has its refs in Git's newer format. Every push is synced to
disk, which costs nothing where `/tmp` is in memory: point `TMPDIR` at a
disk for numbers that mean something. It writes pushes per second, push
latency (p50, p95, p99), and the hardware and versions it ran on to
`target/perf-report/push-throughput.json` and `.md`. The nightly workflow
`.github/workflows/push-benchmark.yml` runs it on the hosted runner, shows
the Markdown report in the run's summary, and keeps both files as an
artifact for 90 days. There is no pass threshold: compare the numbers
between commits on the same kind of hardware.

### CI benchmark

`just bench-ci` measures CI with a release build and the real
`slath-runner` on the same machine: from a push to the first step of its
job, and where that time goes; the checkout of a small and a large
repository, by a runner that has never seen it (cold) and one that has
(warm); and restoring a cache. Each happens 20 times
(`SLATH_BENCH_CI_RUNS`), the large repository has 20,000 files
(`SLATH_BENCH_CI_FILES`), and the cache 500 MiB
(`SLATH_BENCH_CI_CACHE_MIB`). Jobs run in containers of Podman;
`SLATH_BENCH_CI_ENGINE=docker` takes Docker, and an empty value none. The
report with p50, p95, and the hardware goes to
`target/perf-report/ci-speed.json` and `.md`. The test suite runs it with
small numbers and without containers. Here, too, point `TMPDIR` at a disk.

### Power cuts

Once Slath has confirmed a push or a merge, it must survive a power cut. The
tests count that every file is synced in time; this one cuts the power:

```sh
docker build -t slath:test .
just test-power-cut                      # 20 cuts, ext4
just test-power-cut --file-system btrfs  # or xfs
just test-power-cut --no-sync --cuts 5   # for comparison
```

- Slath runs in a virtual machine, and clients push branches and merge into
  `main`. After 8 to 20 seconds QEMU is killed, and what only the machine's
  memory held is gone.
- After the next start, `git fsck` checks every repository, and each branch
  and merge that the server had confirmed must be there.
- With `--no-sync`, the calls that write data to the disk do nothing. It must
  find losses; otherwise the test proves nothing.
- It needs only Docker or Podman: QEMU runs in a container. Without
  `/dev/kvm`, each cut takes a minute or two, as the processor is emulated.
- It doesn't show a disk that confirms a write and then loses it. Slath can't
  protect from that; use disks whose cache survives a power cut, or a UPS.

## Documentation

`docs/user`, `docs/admin`, `docs/cli`, `docs/dev`, and the OpenAPI
document are the documentation every binary serves at `/-/docs/`, built
with the theme in `docs/theme/`. Planning documents (`docs/spec`,
`docs/plan`, and the others) are never part of it. Links between
documents use relative `.md` paths (`../user/webhooks.md#events`); a link
to a missing document or heading fails `just check`. A `mermaid` code
block is drawn as a diagram, light and dark, by the renderer that draws
diagrams in repositories, into the page itself; one it can't draw fails
the build too. Keep diagrams narrow enough for the content column (about
740 pixels): phones scroll them sideways, and there's no zoom.

`docs/README.md` is the contents and the start page: its sections list
every page in the order a reader learns Slath (evaluate, install, set
up, use, automate, operate, contribute), and the navigation and the
**Previous**/**Next** links follow it. Add a new page there, where a
reader needs it; a page missing from it fails the build. To look at the
output as static files:

```sh
cargo run -p slath -- docs build --out target/docs
```

## Screenshots

The guides show parts of Slath's pages as screenshots in
`docs/<section>/images/`, each in a light and a dark version: in
Markdown, `![What it shows](images/merge-request-light.webp "Caption")`
in a paragraph of its own. The pages show the version that matches the
reader's color scheme, at half its pixel size, linked to the full-size
file; Markdown viewers show the light one. The alt text says what the
shot shows, for readers who can't see it. A missing image or dark
version, or an image no page shows, fails the build.

Don't edit the images by hand: `just docs-screenshots` takes all of them
again from this checkout's build. It starts a fresh instance, adds the
made-up people, repository, stack, and merge requests of
`tests/docs-shots/` with Git, jj, and the API, and the CI runs of
`tests/bin/docs_ci.rs`, captures every shot of
`tests/e2e/shots/docs.shots.ts` in Chromium at twice the pixel density,
and replaces `docs/*/images/*.webp`. It needs Git, jj (from `just tools`),
Python 3, `cwebp` (libwebp), and Docker or Podman for the Playwright
container, and takes under a minute. Each shot names a page and the
elements whose edges bound its cut, so it stays right when the layout
around them changes. When a page changes, adjust the cut or the sample
data, run it again, and look at every shot in both themes before
committing. `just docs-screenshots --serve` seeds the instance and keeps
it running, to look at the sample data or try a cut.

The images are embedded in the binary with the rest of the
documentation, so keep shots to what a guide explains: about 50 to 150
KB each.

## Configuration

`.env` (copied from `.env.example`, ignored by Git) sets `DATABASE_URL` for
tests and `sqlx`. To use another port, set `SLATH_DEV_DB_PORT` before
`just dev-db` and adjust `DATABASE_URL` to match.

To use Podman instead of Docker when both are installed, set
`SLATH_CONTAINER_ENGINE=podman`.

## Useful recipes

| Recipe | Does |
|---|---|
| `just test -E 'test(name)'` | Run matching tests (any nextest filter works) |
| `just test -p slath-git` | Run one crate's tests |
| `just test-failed` | Rerun only the tests that failed or didn't finish in the latest `just test` or `just check` run; tests that passed are skipped |
| `just fmt` | Format all code |
| `just web` | Rebuild the UI bundle after changing `web/src` |
| `just test-e2e -g name` | Run matching browser tests; `E2E_LOCAL=1` runs Playwright without its container |
| `just test-e2e-quick <specs>` | Run browser tests in Chromium only; see [Running part of the browser tests](#running-part-of-the-browser-tests) |
| `just test-e2e-failed` | Rerun only the browser tests that failed in the last run |
| `just test-e2e-all` | Run every browser spec in every engine, as before a release |
| `just css-lint` | Check CSS against the design-token rules |
| `just hooks` | Use the optional pre-commit hook: audits the workflows with zizmor when a commit changes `.github/` |
| `just test-backup-restore` | Run the backup and restore drill |
| `just bench-push` | Measure push throughput against a release build; see [Push benchmark](#push-benchmark) |
| `just bench-ci` | Measure how fast CI starts, checks out, and restores caches; see [CI benchmark](#ci-benchmark) |
| `docker build -t slath:test . && just test-compose` | Install with Docker Compose as the guide says, then render every page offline |
| `just test-runner` | The CI runner with real containers of Podman and Docker; `just test-runner podman` for one of them |
| `just test-power-cut` | Cut the power of a virtual machine that runs Slath; see [Power cuts](#power-cuts) |
| `just schema-fixture` | Write the release schema and data fixture |
| `just dev-mail` | Start a mail catcher: SMTP on `127.0.0.1:1025` (`tls = "none"`), inbox at <http://127.0.0.1:8025> |
| `just dev-db-stop` | Stop PostgreSQL, keeping its data |
| `just dev-db-reset` | Delete the development database volume |

## Trying the CI runner

`slath-runner` runs the jobs of workflows. On your own machine:

1. Turn CI on with `enabled = true` under `[ci]` in the server's
   configuration, and start the server.
2. Open **Settings > CI** of a repository you manage and choose **Add**
   under **Runners**. The page shows the command that registers a runner,
   with a token that works once within an hour. Scripts get one with
   `POST /api/v1/repos/OWNER/NAME/ci/runners/registration-token`.

3. Write `runner.toml`, so that it doesn't need directories of the system:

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

4. Register it with the command from the page and this file, and start it:

   ```sh
   slath-runner --config runner.toml register http://127.0.0.1:3000 --token TOKEN
   slath-runner --config runner.toml run
   ```

If jobs don't start, `slath-runner --config runner.toml doctor` checks the
server, Git, the container engine, limits, and free space, and says what to
do. It starts an empty container of its own and removes it again.

The runner copies itself into each job's container, so it must not need
shared libraries; `just test-runner` leaves such a build in
`target/static`. With `register --host`, jobs run on your machine itself,
without a container and without isolation. Only do that with workflows of
your own.

The nightly workflow `.github/workflows/runner-matrix.yml` tests the runner
on x86-64 and ARM, each with Podman, with Docker, and in host mode, and the
runner of the latest release with the current server. A red nightly or
manual run opens or comments on the issue labeled `runner-matrix` and
blocks the next release; the next green run closes it.

`scripts/test-own-image.sh` builds Slath's own image in a CI job on your
machine, with Podman and without a privileged container. It takes a
quarter of an hour with 16 cores. The workflow
`.github/workflows/own-image.yml` does the same on x86-64 and ARM. Start it
by hand under **Actions** after changes to the `Dockerfile` or to how jobs
build images.

## Web UI

The UI is rendered on the server (Askama templates in
`crates/http/templates`), with htmx and small TypeScript islands from
`web/src`. Every page works without JavaScript; scripts only add
conveniences on top.

Browser support:

- Use Baseline Widely available HTML, CSS, and JavaScript features freely.
- Use Newly available or limited features only as progressive enhancement
  (the page still works where they're missing, as with `field-sizing` or
  `text-wrap`) or with a fallback: a polyfill from npm, bundled and loaded
  with a dynamic `import()` only after feature detection, or a small
  fallback of our own.
- Prefer HTML and CSS solutions to JavaScript ones.
- Bundled third-party code is listed in `THIRD-PARTY-NOTICES.md`.

### Layout and components

Pages are built from the components of the design catalog, which a
debug build serves at `/-/design`: one page per family (for example
`/-/design/layout`), each component with its status, its contract
(purpose, markup, variants and states, accessibility, and what it's not
for), and examples of every variant.

What a page inherits, includes, or calls as a macro is compiled again for
that page. Large parts that many pages share, such as the end of the top
bar, are therefore templates of their own (`crates/http/src/ui/frame.rs`),
which keeps building fast and its memory small.

Space between components comes only from the layout components
(`web/src/components/layout.css`): a stack places its children at one of
four distances, set by the tokens `--gap-inside`, `--gap-items`,
`--gap-groups`, and `--gap-sections`, which compact density makes one step
smaller. Components set no outer margins of their own. Widths come from
tokens too (`--measure-form`, `--measure-text`, `--measure-narrow`,
`--details-width`). To change a token, edit `web/src/tokens.json` and run
`just tokens`.

A new or changed component comes with its contract and catalog entry in
the same change.

`just guards` checks the templates against the rules
(`scripts/check_weave.py`): every `<details>` is a disclosure, menu,
popover, or reply box; heading levels never skip; two or more fields in a
`fieldset` make a group of fields; no inline styles; every class a page
uses is shown in the catalog, and every catalog entry is used by a page.
Pages not yet built from the components are listed in
`scripts/weave-allowlist.txt`; the list only shrinks, so moving a page
means removing its lines, and the check fails on a line that no longer
applies.

The browser tests measure the same rules on the rendered pages
(`tests/e2e/tests/weave.spec.ts`): on every catalog page, gaps inside the
layout components are the relationship distances in both densities,
headings have more space above than below, and every disclosure shows a
chevron that turns. One page per page group is checked for indicators and
heading levels against `tests/e2e/weave-baseline.json`, which lists what
pages not yet built from the components still break; it only shrinks too.

The browser tests run in Chromium, Firefox, and WebKit, each in light and
dark, on a desktop and on a phone, but each test only where what it checks
can differ (`tests/e2e/playwright.config.ts`). Behavior tests run in every
engine on the desktop and in Chromium and WebKit on the phone, in the
light theme. The layout specs (`weave`, `appearance`, `design*`) run in
every engine and size. What the color theme changes runs in both themes:
`design-people.spec.ts` checks the generated avatars in all twelve cells,
and `contrast.spec.ts` every page in `tests/e2e/tests/pages.ts` with axe
in the four Chromium cells. The colors a page resolves to don't depend on
the engine, `just check` verifies the contrast of the declared token pairs
(`web/src/contrast-pairs.json`) without a browser, and the behavior specs
run axe in every engine. A new page
goes into `pages.ts`; a test about appearance goes into one of those
specs, so it runs where it matters. Tests find elements by role and name
and check what happens, not the wording of a page.

### Running part of the browser tests

The usual matrix is about 1,100 test runs. Chromium runs every spec on the
desktop and the phone; Firefox and WebKit run the specs about what engines
do differently (layout and the design catalog, the editor, keys, dialogs,
the side menu, diagrams, htmx, passkeys, signing in); the dark cells run
the specs about themes. `just test-e2e-all` runs every spec in every
engine, about 1,800 test runs, as before a release. CI runs the usual
matrix in three shards on every push. While working on a change, run only
what the change can break, and the whole matrix before handing UI work
over for review:

| When | Run |
|---|---|
| Working on a spec or the page it covers | `just test-e2e-quick tests/mr/stack.spec.ts`: Chromium on the desktop and the phone. Add `-g name` for one test, `-x` to stop at the first failure |
| Before a commit | `just test-e2e` with the specs of the pages the change touches, in every cell they run in |
| The change touches templates, CSS, or a component | Add the layout and theme specs: `tests/contrast.spec.ts tests/weave.spec.ts tests/appearance.spec.ts tests/design` |
| After a run with failures | `just test-e2e-failed` runs only the tests that failed; the ones that passed aren't run again |
| Before a review, and after changing `tests/e2e/fixtures.ts`, `tests/e2e/tests/pages.ts`, `tests/e2e/playwright.config.ts`, or `tests/bin/e2e_server.rs` | `just test-e2e --workers 4`: the whole matrix |

Spec files are named after the area they cover (`issues`, `mr/stack`,
`settings`, …). `grep -rl '/settings/keys' tests/e2e/tests` finds the
specs that open a page. Each run starts a fresh server and seeds it, which
takes about half a minute, so several specs in one run are faster than one
run per spec. Tests never depend on each other, so any subset runs on its
own.

The Rust tests work the same way: `just check` and `just test` run every
test to the end and record the run, and `just test-failed` reruns only
what failed or didn't finish. Before a commit, run `just check` once more
in full.

Judge a full run with `--workers 4`, as CI does: more workers finish
sooner but slow every browser down, and the timing tests (the render
budget, layout shift while fonts load) then fail although nothing is wrong.
The render budget is 300 ms; `SLATH_E2E_RENDER_BUDGET_MS` replaces it.
CI sets 400 ms, since shared runners are slower and less steady than a
workstation.
