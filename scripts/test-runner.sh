#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# The CI runner's tests with real containers: what a job may do, services,
# and what's left after a crash. The runner is built without shared
# libraries, as it's released, since it also runs inside of the images.
#
# Usage: scripts/test-runner.sh [podman|docker]   (default: both)
# On a host whose nftables Podman can't use: NETAVARK_FW=none scripts/test-runner.sh

set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
case "${1-}" in
    podman | docker) ENGINES=("$1") ;;
    "") ENGINES=(podman docker) ;;
    *)
        echo "usage: scripts/test-runner.sh [podman|docker]" >&2
        exit 2
        ;;
esac
for engine in "${ENGINES[@]}"; do
    "$engine" version >/dev/null || {
        echo "runner: $engine doesn't work here; name the engine to test only that one" >&2
        exit 1
    }
done

HOST="$(rustc -vV | sed -n 's/^host: //p')"
TARGET="${CARGO_TARGET_DIR:-$PWD/target}/static"
RUSTFLAGS="-C target-feature=+crt-static" CARGO_TARGET_DIR="$TARGET" \
    cargo build --locked --release --target "$HOST" -p slath-runner
export SLATH_RUNNER_BIN="$TARGET/$HOST/release/slath-runner"
for engine in "${ENGINES[@]}"; do
    cargo test --locked -p slath-runner --test engine -- --ignored "_${engine}_"
done
