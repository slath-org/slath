<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Testing

`just check` runs everything that has to be green before a commit, except the
browser tests. It takes a while, so while you’re working, only run what your
change can break. This guide says how, and what the special tests are for.

## While you’re working

| You want to | Command |
|---|---|
| Run tests by name | `just test -E 'test(name)'`. Every filter of nextest works |
| Run the tests of one crate | `just test -p slath-git` |
| Run only what has just failed | `just test-failed` |
| Run a browser test | `just test-e2e-quick tests/mr/stack.spec.ts`, with `-g name` for a single one |
| Run only the browser tests that have failed | `just test-e2e-failed` |

A run always goes on to the end, even if something fails, and remembers the
result. So correct everything that has failed, run only these tests until they
pass, and then run `just check` once more before you commit.

Some tests need Docker for an SSH server. With Podman, set
`SLATH_CONTAINER_ENGINE=podman`. If you don’t have either, you can leave them
out with `SLATH_SKIP_SSH_TESTS=1`, and those with jj with
`SLATH_SKIP_JJ_TESTS=1`. CI runs all of them. It splits the tests between three
machines, and `SLATH_TEST_PARTITION=hash:2/3 just test` runs the second part on
yours.

## Running part of the browser tests

The browser tests run in Chromium, Firefox, and WebKit, light and dark, on a
desktop and on a phone. Not every test runs everywhere, because most things
can’t differ between them. That still makes about 1,100 runs, so choose what
you need:

| When | What to run |
|---|---|
| You’re working on a page or its test | `just test-e2e-quick` with the files of its tests. This only uses Chromium. `-x` stops at the first failure |
| Before a commit | `just test-e2e` with the same files, in all browsers that they’re meant for |
| You’ve changed a template that many pages use, the CSS, or a component | Also `tests/contrast.spec.ts tests/weave.spec.ts tests/appearance.spec.ts tests/design` |
| Before a review, and if you’ve changed `tests/e2e/fixtures.ts`, `tests/e2e/tests/pages.ts`, `tests/e2e/playwright.config.ts`, or `tests/bin/e2e_server.rs` | `just test-e2e --workers 4`, which runs everything as CI does |
| Before a release | `just test-e2e-all`, which runs every test in every browser, about 1,800 runs |

The files are named after what they test, such as `issues`, `mr/stack`, or
`settings`. If you want to know which tests open a page, search for its
address: `grep -rl '/settings/keys' tests/e2e/tests`. Each run starts a server
with fresh data, which takes about half a minute, so run several files at once
rather than one after the other.

Don’t use more than 4 workers. The run would end sooner, but the browsers get
so slow that the tests for speed fail. A page has to appear within 300 ms.
`SLATH_E2E_RENDER_BUDGET_MS` changes this, and CI allows 400 ms because its
machines are slower.

### Writing a browser test

A new page goes into `tests/e2e/tests/pages.ts`. It’s then checked for contrast
and accessibility in every theme. If your test is about how something looks,
put it into `appearance` or one of the `design` files, because these run in all
browsers. `tests/e2e/playwright.config.ts` says what runs where. Find elements
by their role and name, and check what happens, not how a text is worded. Tests
mustn’t depend on each other.

## Git and jj clients

Slath has to work with the Git and jj that people have.
`tests/compat/versions.toml` lists the versions that we test: the latest stable
Git, and the latest jj with the two before. `just tools` installs these
versions of jj. For Git, the tests use `/usr/bin/git`, or the one in
`SLATH_TEST_GIT`. `scripts/install-git.sh <version>` builds one for you if the
file lists it. If you want to test with other versions of jj, list them in
`SLATH_TEST_JJ`, separated by colons.

Every night, `.github/workflows/compat-matrix.yml` runs all of these tests with
every version, and with the very latest jj as well. If something fails, it
opens an issue with the label `compat-matrix`, and there can’t be a release
until it’s green again. If a new version of jj passes, add it to
`versions.toml` and remove the oldest.

A second run uses Git with the defaults that version 3.0 is going to have. Its
failures don’t stop a release. They go to an issue with the label
`git-3-preview`.

## The CI runner

`just test-runner` tests `slath-runner` with real containers, in Podman and
Docker, or only in one with `just test-runner podman`. Every night,
`.github/workflows/runner-matrix.yml` does the same on x86-64 and ARM, also
without containers, and tests the runner of the last release with the current
server. As with the clients, a failure opens an issue (`runner-matrix`) and
stops the next release.

If you’ve changed the `Dockerfile` or how jobs build images, also run
`scripts/test-own-image.sh`. It builds Slath’s image in a job of Slath’s own CI
and needs Podman and about a quarter of an hour with 16 cores. On GitHub, you
can start the workflow `own-image.yml` by hand for this.

## Installing, backups, and upgrades

- `docker build -t slath:test . && just test-compose` installs Slath with
  Docker Compose as the guide says, and opens every page without a network.
- `just test-backup-restore` makes a backup and restores it.
- `just upgrade-matrix` upgrades servers of every earlier release ([Keeping
  upgrades safe](upgrades.md#testing-upgrades)).

## Power cuts

If Slath has confirmed a push or a merge, it must still be there after a power
cut. The normal tests check that every file is written to the disk in time.
This one really cuts the power, though only that of a virtual machine:

```sh
docker build -t slath:test .
just test-power-cut                      # 20 cuts, ext4
just test-power-cut --file-system btrfs  # or xfs
just test-power-cut --no-sync --cuts 5   # for comparison
```

Clients push and merge while the test ends the machine without a warning. When
it has started again, everything that Slath had confirmed has to be there, and
all repositories have to be intact. With `--no-sync`, nothing is written to the
disk in time, and the test has to find losses. If it doesn’t, it isn’t worth
anything.

You only need Docker or Podman for this. Without `/dev/kvm`, each cut takes a
minute or two. The test can’t find out if a disk itself claims to have written
something that it hasn’t.

## Measuring speed

These two measure a release build on your machine. There’s no limit that they’d
fail at, so compare the numbers before and after your change, on the same
machine. In many systems, `/tmp` is in memory, where writing costs nothing. Set
`TMPDIR` to a folder on a disk, or the numbers mean little.

The results are in `target/perf-report/`, as JSON and as Markdown, with the
times that half, 95 %, and 99 % of the attempts stay below.

### Push benchmark

`just bench-push` lets 8 clients push to one repository for a minute, each to a
branch of its own. You can change this with `SLATH_BENCH_PUSH_CLIENTS` and
`SLATH_BENCH_PUSH_SECONDS`, and with `SLATH_BENCH_PUSH_REF_FORMAT=reftable`,
the repository uses Git’s newer format for branches. The workflow
`push-benchmark.yml` does this every night and keeps the results for 90 days.

### CI benchmark

`just bench-ci` measures what people wait for in CI: the time from a push until
the first step runs, checking out a small and a large repository, both on a
runner that knows it already and on a new one, and restoring a cache. It does
each 20 times (`SLATH_BENCH_CI_RUNS`). The large repository has 20,000 files
(`SLATH_BENCH_CI_FILES`), and the cache 500 MiB (`SLATH_BENCH_CI_CACHE_MIB`).
The jobs run in Podman. With `SLATH_BENCH_CI_ENGINE=docker`, they use Docker,
and with an empty value, no containers.
