# SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
# SPDX-License-Identifier: AGPL-3.0-or-later
# Task runner for Slath. `just --list` shows all recipes.

set shell := ["bash", "-euo", "pipefail", "-c"]
set dotenv-load

# Container engine for dev services: docker or podman.
engine := env("SLATH_CONTAINER_ENGINE", if `command -v docker || true` != "" { "docker" } else { "podman" })

# Run every check a pull request must pass.
default: check

# Every check, the quick ones first so a slip fails within a minute. The
# tests run to the end and show every failure; `just test-failed` then
# reruns only those.
check: tools-check fmt-check tokens-check guards py-test upgrade-notes asset-licenses license-deps rust-notices css-lint workflows deny web bundle-size clippy api-check test sqlx-check

# Regenerate web/src/tokens.css from web/src/tokens.json.
tokens:
    python3 scripts/build_tokens.py
    python3 scripts/check_contrast.py

# Fail if tokens.css is stale or any declared color pair lacks contrast.
tokens-check:
    python3 scripts/build_tokens.py --check
    python3 scripts/check_contrast.py

# Build the UI bundle (web/ -> web/dist), which the server embeds. Needs Node.js >= 22.
web:
    @node -e 'if (+process.versions.node.split(".")[0] < 22) { console.error("Node.js >= 22 is required (see web/.nvmrc), found " + process.version); process.exit(1) }'
    cd web && { [ -d node_modules ] || npm ci; } && npm run build

# The Markdown editor stays within its download budget per mode.
bundle-size:
    python3 scripts/check_bundle_size.py

# Browser tests (Playwright, three browsers in the matrix cells that
# tests/e2e/playwright.config.ts gives each test). Playwright runs in
# its container unless E2E_LOCAL=1. Pass Playwright args, e.g. `-g name`.
test-e2e *ARGS: web
    cargo build --locked -p slath -p slath-tests --bins
    scripts/e2e.sh {{ARGS}}

# The quick browser test run while working on a change: Chromium only, on
# the desktop and the phone, light theme. Pass spec files or `-g name`;
# `just test-e2e` runs every engine and cell.
test-e2e-quick *ARGS: web
    cargo build --locked -p slath -p slath-tests --bins
    scripts/e2e.sh --project='chromium-light-*' {{ARGS}}

# Rerun only the browser tests that failed in the last run.
test-e2e-failed *ARGS: web
    cargo build --locked -p slath -p slath-tests --bins
    scripts/e2e.sh --last-failed {{ARGS}}

# Every spec in every engine's light cells, as before a release (the usual
# run keeps Firefox and WebKit to what engines do differently).
test-e2e-all *ARGS: web
    cargo build --locked -p slath -p slath-tests --bins
    SLATH_E2E_ALL_ENGINES=1 scripts/e2e.sh {{ARGS}}

# Take the documentation's screenshots again from this checkout (a fresh
# instance with made-up sample data, light and dark) into
# docs/<section>/images/. `--serve` keeps the seeded instance up instead.
docs-screenshots *ARGS: web
    cargo build --locked -p slath -p slath-tests --bins
    scripts/docs-screenshots.sh {{ARGS}}

# Restore drill: back up a populated instance during pushes, restore it to an
# empty database and data directory, and compare; plus hostile backups.
test-backup-restore:
    cargo build --locked -p slath --bins
    cargo nextest run --locked -p slath-tests --test ops -E 'test(/backup|restore/)'

# Push throughput against a release build: clients push new commits over
# HTTP for a while; the report is in target/perf-report/. Defaults: 8 clients
# for 60 s (SLATH_BENCH_PUSH_CLIENTS, SLATH_BENCH_PUSH_SECONDS).
bench-push:
    cargo build --locked --release -p slath --bins
    SLATH_BIN={{justfile_directory()}}/target/release/slath SLATH_BENCH_PUSH_CLIENTS=${SLATH_BENCH_PUSH_CLIENTS:-8} \
        SLATH_BENCH_PUSH_SECONDS=${SLATH_BENCH_PUSH_SECONDS:-60} \
        cargo nextest run --locked -p slath-tests --test perf --no-capture -E 'test(/push_throughput/)'

# How fast CI starts and checks out, against a release build with the real
# runner; the report is in target/perf-report/. Defaults: 20 runs of each
# kind, 20,000 files, a cache of 500 MiB, and Podman (SLATH_BENCH_CI_RUNS,
# SLATH_BENCH_CI_FILES, SLATH_BENCH_CI_CACHE_MIB, SLATH_BENCH_CI_ENGINE).
bench-ci:
    #!/usr/bin/env bash
    set -euo pipefail
    cargo build --locked --release -p slath --bins
    # Without shared libraries, as in scripts/test-runner.sh.
    host="$(rustc -vV | sed -n 's/^host: //p')"
    RUSTFLAGS="-C target-feature=+crt-static" CARGO_TARGET_DIR="$PWD/target/static" \
        cargo build --locked --release --target "$host" -p slath-runner
    export SLATH_BIN="$PWD/target/release/slath" SLATH_RUNNER_BIN="$PWD/target/static/$host/release/slath-runner"
    export SLATH_BENCH_CI_RUNS="${SLATH_BENCH_CI_RUNS:-20}" SLATH_BENCH_CI_FILES="${SLATH_BENCH_CI_FILES:-20000}"
    export SLATH_BENCH_CI_CACHE_MIB="${SLATH_BENCH_CI_CACHE_MIB:-500}" SLATH_BENCH_CI_ENGINE="${SLATH_BENCH_CI_ENGINE-podman}"
    cargo nextest run --locked -p slath-tests --test perf --no-capture -E 'test(/ci_speed/)'

# Upgrade every release (built from its tag, cached in target/upgrade-matrix)
# to this checkout and check the data. Pass tags to limit it.
upgrade-matrix *TAGS:
    scripts/upgrade-matrix.sh {{TAGS}}

# Write tests/fixtures/schema/v<version>.sql (schema and data of a populated
# instance) when preparing a release. Needs the dev database container.
schema-fixture:
    cargo nextest run --locked -p slath-tests --test ops --run-ignored only -E 'test(write_schema_fixture)'

# Install conformance with deploy/compose plus the offline render check of the
# release image (`docker build -t slath:test .` first, or set SLATH_IMAGE).
test-compose:
    scripts/test-compose.sh

# The agent sandbox profile (`docker build -t slath:test .` first).
test-sandbox:
    scripts/test-sandbox.sh

# The CI runner with real containers of Podman and Docker, or only one of them.
test-runner *ENGINE:
    scripts/test-runner.sh {{ENGINE}}

# Cut the power of a virtual machine that runs Slath, under pushes and merges
# (`docker build -t slath:test .` first): `just test-power-cut --cuts 5`.
test-power-cut *ARGS:
    python3 scripts/power_cut.py {{ARGS}}

# `slath setup` on a clean Debian host container (`docker build -t slath:test .` first).
test-setup:
    scripts/test-setup.sh

# Weave restraint rules: no raw colors, font sizes, or spacing in CSS.
css-lint:
    cd web && {{ "{" }} [ -d node_modules ] || npm ci; {{ "}" }} && npm run --silent lint:css

fmt-check:
    cargo fmt --all --check

fmt:
    cargo fmt --all

clippy:
    cargo clippy --workspace --all-targets --locked -- -D warnings

# Run tests; pass extra nextest args, e.g. `just test -E 'test(name)'`.
# Each run is recorded (.config/nextest-record.toml) for `just test-failed`.
# SLATH_TEST_PARTITION (e.g. hash:1/3) runs only that part of the tests,
# as CI does on three machines.
test *ARGS:
    cargo nextest run --user-config-file .config/nextest-record.toml --workspace --locked --no-tests=pass {{ if env("SLATH_TEST_PARTITION", "") != "" { "--partition " + env("SLATH_TEST_PARTITION", "") } else { "" } }} {{ARGS}}

# Rerun only the tests that failed or didn't finish in the latest recorded
# run (and tests added since), not the ones that passed.
test-failed *ARGS:
    cargo nextest run --user-config-file .config/nextest-record.toml --workspace --locked --no-tests=pass --rerun latest {{ARGS}}

# Regenerate .sqlx/ offline query data after changing a query (needs `just dev-db`).
# sqlx rebuilds the crates with queries in its own way, so it gets its own
# build directory and leaves the test build alone (else the next build
# after `just check` takes minutes).
sqlx-prepare:
    CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target}/sqlx" cargo sqlx prepare --workspace -- --all-targets

# Fail if .sqlx/ is stale.
sqlx-check:
    CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target}/sqlx" cargo sqlx prepare --workspace --check -- --all-targets

# Apply migrations to the development database.
migrate:
    cargo sqlx migrate run --source migrations

# Dependency policy: licenses, advisories, bans, sources.
deny:
    cargo deny check

# Apache-2.0 crates must not depend on AGPL crates.
license-deps:
    python3 scripts/check_license_deps.py

# Every Rust crate in the binaries has a license text that a release can
# pass on.
rust-notices:
    python3 scripts/rust_notices.py slath
    python3 scripts/rust_notices.py slath-runner

# The committed OpenAPI document and MCP tool list match the code. Set
# SLATH_UPDATE_SNAPSHOTS=1 to regenerate docs/api/openapi.json and
# docs/api/mcp-tools.json. Built like `just test` (the whole workspace),
# so the test run after it in `just check` reuses the build instead of
# building most crates again with other features.
api-check:
    cargo nextest run --workspace --locked -E 'package(slath-http) & (binary(openapi) | binary(mcp_tools))'

# Every bundled font, icon set, and UI dependency has a license entry.
asset-licenses:
    python3 scripts/check_asset_licenses.py

# Every release tag has upgrade notes, and every notes file is well-formed.
upgrade-notes:
    python3 scripts/check_upgrade_notes.py

# Unit tests of the Python helper scripts.
py-test:
    python3 -m unittest -q scripts/test_*.py

# Run all tests (the helper scripts' too) with JUnit output and map them to
# the cases in CASES (a Markdown file with case tables). Pass `--gate M<n>` to fail unless that gate is met.
# Browser and compose results are included when `just test-e2e` and
# `just test-compose` have written them.
conformance-report CASES *ARGS:
    cargo nextest run --workspace --locked --profile ci --no-tests=pass || true
    python3 scripts/unittest_junit.py target/scripts/junit.xml >/dev/null 2>&1 || true
    python3 scripts/conformance_report.py --cases {{CASES}} --junit target/nextest/ci/junit.xml \
        --junit target/scripts/junit.xml \
        $(for f in target/e2e/junit.xml target/compose/junit.xml target/upgrade-matrix-report/junit.xml; do [ -f "$f" ] && printf -- '--junit %s ' "$f"; done) {{ARGS}}

# Fails at once, not after the long steps, when a tool `check` needs
# isn't on PATH.
tools-check:
    #!/usr/bin/env bash
    missing=()
    for t in cargo-nextest cargo-deny cargo-sqlx zizmor npm python3 curl jq; do
        command -v "$t" >/dev/null || missing+=("$t")
    done
    if [ ${#missing[@]} -gt 0 ]; then
        echo "not on PATH: ${missing[*]}. Run 'just setup' and put ~/.cargo/bin on PATH (Node.js from web/.nvmrc for npm; curl and jq from your system packages; see docs/dev/setup.md)." >&2
        exit 1
    fi

# Audit the GitHub workflows with zizmor (pedantic: every finding fails).
# Offline unless GH_TOKEN is set; CI also runs the online audits.
workflows:
    zizmor --persona pedantic {{ if env("GH_TOKEN", "") == "" { "--offline" } else { "" } }} .

# Static guards (SPDX, Git spawns, shells, |safe, external URLs) and their tests.
guards:
    scripts/guards.sh
    scripts/guards_test.sh

# Use the optional Git hooks in scripts/hooks (pre-commit: zizmor on
# workflow changes). `git config --unset core.hooksPath` turns them off.
hooks:
    git config core.hooksPath scripts/hooks

# Install the cargo tools the recipes use (needs rustup or cargo).
setup:
    cargo install --locked just cargo-nextest cargo-deny zizmor
    cargo install --locked sqlx-cli --no-default-features --features postgres,rustls
    [ -f .env ] || cp .env.example .env
    @echo "Tools installed. Make sure ~/.cargo/bin is on PATH."

# Install the pinned jj versions the compatibility tests run against.
tools:
    for v in $(python3 -c 'import tomllib; print(" ".join(e["version"] for e in tomllib.load(open("tests/compat/versions.toml", "rb"))["jj"]))'); do scripts/install-jj.sh "$v"; done

# Start the development PostgreSQL and wait until it accepts connections.
dev-db:
    {{engine}} compose -f deploy/dev/compose.yml up -d --wait postgres

# Start the development mail catcher: SMTP on 127.0.0.1:1025, inbox at
# http://127.0.0.1:8025.
dev-mail:
    {{engine}} compose -f deploy/dev/compose.yml up -d mail

# Stop the development services (data is kept in a volume).
dev-db-stop:
    {{engine}} compose -f deploy/dev/compose.yml down

# Delete the development database volume.
dev-db-reset:
    {{engine}} compose -f deploy/dev/compose.yml down -v
