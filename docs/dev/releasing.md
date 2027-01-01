<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Releasing

You publish a release by pushing a tag such as `v0.5.0`. GitHub then builds it
once, tests exactly these files, signs them, and publishes them. This guide
says what you have to do before and after that, and what happens in between.

## Before the tag

Start with the updates, because the release has to be tested with what it
contains. Look for newer versions of each of these, and update each in a commit
of its own:

- The Rust crates, with `cargo update`, and `cargo upgrade --dry-run` (from
  cargo-edit) for new major versions. The database of time zones is part of the
  crate `jiff-tzdb`, and the server warns if it’s older than that of the
  machine.
- Rust itself, in `rust-toolchain.toml` and in the images `rust:` of the
  `Dockerfile`. Think about whether `rust-version` in `Cargo.toml` should
  change, too.
- The other images in the `Dockerfile`, Git (`GIT_VERSION` there and
  `tests/compat/versions.toml`), and the versions of jj in the second file.
- Node.js (`web/.nvmrc`) and the packages in `web/` and `tests/e2e/`, with
  `npm outdated`. The version of Playwright also decides about the container
  for the browser tests.
- The images in `deploy/` and in the workflows, such as PostgreSQL and Caddy,
  and the actions. Dependabot opens pull requests for the actions, so merge
  these.
- Your own tools, with `just setup`. CI always uses the latest ones, so this
  way you find the same problems as CI. `cargo deny check` tells you about
  known vulnerabilities.

Then prepare the release itself:

1. Finish the CHANGELOG and `upgrade-notes/X.Y.Z.toml`.
2. Change the version of the workspace, the default of `SLATH_VERSION` in
   `deploy/compose/compose.yml` and `deploy/compose/agent-sandbox/compose.yml`,
   and `v=` in `docs/admin/install.md`, `docs/admin/verify.md`, and
   `docs/ci/runner-setup.md`.
3. Remove what the guides say about the next release.
   `python3 scripts/check_upgrade_notes.py --tag vX.Y.Z` lists these places. It
   doesn’t look at `README.md`, which says what works and what’s missing, and
   not at the table of supported versions in `SECURITY.md`, so read these too.
4. Add the configurations that you ship to `tests/fixtures/config/`, and write
   the database for the upgrade tests with `just schema-fixture`.
5. Take the [screenshots](interface.md#screenshots) again with
   `just docs-screenshots`, and look at each of them, light and dark.

If you want others to try it first, publish a release candidate. It needs the
same preparation, with the version `X.Y.Z-rc.N` and upgrade notes of its own.
It doesn’t become the latest version, neither for the images nor on the
website. If something goes wrong, never use a tag twice. Delete the candidate
and publish the next one.

## What happens after the tag

The workflow is `.github/workflows/release.yml`. Each step needs the one before.

1. It checks that the upgrade notes fit the database, that no guide still
   promises something for the next release, and that the last nightly runs were
   green: upgrades, sign-in providers, Git and jj, and runners. If one of them
   was red, solve the problem first. You can also start them by hand under
   **Actions**.
2. It builds an image for x86-64 and one for ARM, and copies the program
   `slath` out of them. The program `slath-runner` doesn’t need any libraries,
   because it’s linked with musl. For Macs with Apple’s processor, another job
   builds it on macOS and tests it there.
3. It checks with [crossbin](https://crossbin.org) whether all of these programs
   would start on the oldest systems that the guides promise. Tests don’t notice
   this, because they run on new systems. The versions are in `crossbin.toml`.
4. It tests exactly these files: all tests, the browser tests, the installation
   with Compose and with `slath setup`, the runner with Podman and Docker, and
   upgrades from every earlier release since 0.3.0 and from the candidates of
   this one.
5. If a single job has failed or was left out, it stops here. Otherwise, it
   writes a report with the sizes and checksums of all files and the numbers of
   the tests. Compare the sizes with those of the last release. The workflow
   doesn’t fail if something has grown, so you have to notice it.
6. It signs the programs, the checksums, the files for Compose, and the images
   with the identity of this workflow, and checks the signatures, also without
   a network. Then the image gets its tags, and the release appears on GitHub.
   [Verifying a release](../admin/verify.md) says how users check it.
7. It builds the documentation and adds it to the release. The website fetches
   it within an hour. If you don’t want to wait, start the workflow `docs.yml`
   in the repository of the website.

The release also contains the licenses of all crates
(`slath-X.Y.Z-licenses.txt` and `slath-runner-X.Y.Z-licenses.txt`). If a new
crate has no text for its license, `just check` fails. Add the text to
`LICENSES/` then.

## After the release

1. Replace the text of the release on GitHub, which is only the report at
   first. Follow the form of the earlier ones: a sentence about what it is, the
   highlights and what matters for security, how to upgrade and what to look
   out for, what’s still missing, the numbers of the tests, and the image for
   checking the signature. You can do this with
   `gh release edit vX.Y.Z --notes-file …`.
2. Check the conformance report. Download the results with
   `gh run download <run>` and run
   `python3 scripts/conformance_report.py --cases CASES.md --junit … --gate M<n>`,
   with one `--junit` for each `junit.xml`. CI can’t do this, because the file
   with the cases isn’t in the repository.
3. The website takes new screenshots within a day and opens a pull request.
   Look at each of them before you merge it. You can also start it by hand
   under **Actions → Screenshots** there.
4. Ask somebody who hasn’t made the release to install it from the published
   files, in both ways, to restore a backup, to upgrade from the version
   before, and to check the separation of SSH. Add the result to the text of
   the release.
