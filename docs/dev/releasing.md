<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: AGPL-3.0-or-later
-->

# Releasing

A release is built once and qualified on exactly what was built. Pushing a
tag `vX.Y.Z` runs `.github/workflows/release.yml`:

1. **Preconditions:** `upgrade-notes/X.Y.Z.toml` exists and matches
   `REQUIRED_SCHEMA`, no guide still promises something for the next
   release, and the newest finished runs on `main` of the nightly
   workflows (upgrade matrix, OIDC providers, Git/jj matrix, runner matrix)
   are green. A run started by hand under **Actions** counts like a
   scheduled one, for example when a new nightly hasn't run on its schedule
   yet. A red nightly blocks the release until it's fixed.
2. **Build:** one image per architecture (x86-64 and aarch64, on native
   runners), pushed to `ghcr.io/slath-org/slath` by digest only, and the
   `slath` binary copied out of it with its SHA-256. The binary is built
   on Debian trixie and needs glibc 2.41 or newer. `slath-runner` is built
   from the same Dockerfile (stage `runner`) as one static program with
   musl, so it needs nothing from the machine or a job's image. For a Mac
   with Apple's processor, a job of its own (`runner-macos`) builds it on
   macOS and runs the runner's tests with exactly that program.
3. **Qualify** on the other artifacts: the test suite (with the pinned jj
   versions, plus the helper scripts' tests, among them the checks of this
   workflow, as `junit-scripts`) and the browser tests in three shards, with
   `SLATH_BIN` set to the downloaded binary; `scripts/test-compose.sh` and
   `scripts/test-setup.sh` with the image by digest, which these jobs pull with
   their own token (`packages: read`), since the package is private until
   someone makes it public; `scripts/test-runner.sh` with the downloaded
   runner, in Podman and Docker on both architectures; and the upgrade matrix
   from the published binary of every earlier release since 0.3.0 and of the
   coming release's candidates (`SLATH_MATRIX_FROM=releases`, sources chosen by
   `scripts/upgrade_sources.py`).
4. **Gate:** fails unless every job above succeeded; a skipped or
   cancelled job counts as a failure. It writes `report.md`
   and `report.json` (`scripts/release_report.py`): every artifact with
   its SHA-256 and size, the image digests, the image's size for each
   architecture (as downloaded and unpacked), and each job's test totals.
   No size fails the gate: compare them with the last release's report,
   and look into growth you don't expect.
5. **Sign and publish:** Sigstore signatures with build provenance for the
   binaries, `SHA256SUMS`, the Compose bundle, and the image index, made
   with the workflow's own GitHub identity. They're verified online and
   offline (and a modified file must fail) before the image gets its tags
   `X.Y.Z`, `X.Y`, and `latest` (a pre-release such as `X.Y.Z-rc.1` gets
   only its own tag and is marked as a pre-release) and the GitHub
   release is created with the files, the signature bundle, and the
   report. Users verify as in `docs/admin/verify.md`.
   The licenses of the Rust crates in both programs are files of the
   release, too (`slath-X.Y.Z-licenses.txt` and
   `slath-runner-X.Y.Z-licenses.txt`). `scripts/rust_notices.py` makes them
   while the binaries are built. `just check` runs it, so a new dependency
   without a license text fails there: add the text of its license to
   `LICENSES/`.
6. **Documentation:** the publish job builds the release's documentation
   with the built image (`slath docs build --published`) and attaches it
   as `slath-docs-X.Y.Z.tar.gz`, listed in `SHA256SUMS` and signed like
   the other files. The website repository's own workflow
   (`.github/workflows/docs.yml` in slath-org/slath.org) picks it up
   within the hour, or at once when started by hand: it checks the
   checksum and that the provenance names this release workflow and tag,
   adds it as `docs/X.Y.Z/` with this release's
   `scripts/publish_docs.py` (`docs/latest/` for the newest release that
   isn't a pre-release, `docs/versions.json`, `docs/versions.html`),
   commits with its own token, and requests a Pages build. No key or
   secret connects the two repositories.

Before the tag:

- **First, update what the release is built with**, before any other
  preparation, so the release is qualified on what it ships. Check each
  of these for a newer release and update it in its own commit, with the
  checks it needs green:
  - Rust crates: `cargo update` within the semver ranges, and `cargo
    upgrade --dry-run` (cargo-edit) or crates.io for new major versions;
    the bundled time zone database comes with `jiff-tzdb` (the server
    warns at start when it's older than the host's).
  - The Rust toolchain in `rust-toolchain.toml` and the Dockerfile's
    `rust:` images (and whether `rust-version` in `Cargo.toml` should
    move with them).
  - The Dockerfile's base images (`node:`, `debian:`), Git
    (`GIT_VERSION` and `tests/compat/versions.toml`, the newest stable
    release before 1.0), and the pinned jj releases there.
  - Node.js (`web/.nvmrc`) and the npm packages of `web/` and
    `tests/e2e/` (`npm outdated`; Playwright's version also picks the
    browser test container).
  - The service images in `deploy/` and in the workflows (PostgreSQL,
    Caddy, Mailpit; digests where they're pinned), and the GitHub
    Actions (Dependabot opens those; merge its open pull requests).
  - `cargo deny check` for new advisories. CI installs its tools (just,
    cargo-nextest, cargo-deny, sqlx-cli, zizmor) at their newest release
    on every run; update the local ones too (`just setup`), so local
    checks find what CI finds.

- A release candidate (`vX.Y.Z-rc.N`) goes through the same workflow and
  needs the same preparation: the workspace version `X.Y.Z-rc.N` and its
  own `upgrade-notes/X.Y.Z-rc.N.toml`. It stays a pre-release: no `X.Y`
  or `latest` image tag, and the website's `docs/latest/` keeps the last
  release. Never reuse a tag after a failed run; delete that pre-release
  and tag the next candidate.

- Take the documentation's screenshots again (`just docs-screenshots`,
  see [Screenshots](setup.md#screenshots)) once the release's pages are
  final, and look at each one in both themes before committing them.

- Finish `upgrade-notes/X.Y.Z.toml` and the CHANGELOG section, bump the
  workspace version and `SLATH_VERSION`'s default in
  `deploy/compose/compose.yml` and `deploy/compose/agent-sandbox/compose.yml`,
  set `v=` in `docs/admin/install.md` and `docs/admin/verify.md`, and add the
  release's shipped configurations to `tests/fixtures/config/` and its schema
  fixture (`just schema-fixture`).

After the workflow:

- Replace the release's text, which the workflow fills with the
  qualification report (also attached as `report.md`), with a
  description in the form of the previous releases': a summary line,
  highlights and security changes from the CHANGELOG section, how to
  update (with the actions from `upgrade-notes/X.Y.Z.toml` most likely
  to matter and a link to the upgrade guide's section), what isn't there
  yet, the qualification counts from the report, and the image index
  for verifying (`gh release edit vX.Y.Z --notes-file …`).
- Download the run's JUnit artifacts (`gh run download <run>`) and check
  the milestone's conformance gate with `python3
  scripts/conformance_report.py --cases CASES.md --junit … --gate
  M<n>`, one `--junit` per `junit-*/junit.xml` (the cases file isn't in
  the repository, so CI can't).
- The website takes its screenshots of the release from the published
  agent sandbox within a day (`.github/workflows/screenshots.yml` in
  slath-org/slath.org, or at once under **Actions → Screenshots**) and
  pushes them to the branch `screenshots/v<version>` with a pull request.
  Look at each shot in light and dark before merging it.
- Someone other than the release author installs from the published
  artifacts on both profiles, restores a backup, updates from a previous
  build, and checks the SSH boundary; the results go into the release
  notes.
