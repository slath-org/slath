#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# The CI runner's tests with real containers: what a job may do, services,
# and what's left after a crash. The runner is built without shared
# libraries, since it also runs inside of the images. After that, the
# published actions that the guide names, with Node.js. If DATABASE_URL names
# a PostgreSQL server, a runner is also set up as the guide says, from the
# commands to its first job, and cosign signs with the identity of a job.
#
# Usage: scripts/test-runner.sh [podman|docker]   (default: both)
# SLATH_RUNNER_BIN tests a runner that's built already, such as a released one.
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

if [[ -z "${SLATH_RUNNER_BIN-}" ]]; then
    HOST="$(rustc -vV | sed -n 's/^host: //p')"
    TARGET="${CARGO_TARGET_DIR:-$PWD/target}/static"
    RUSTFLAGS="-C target-feature=+crt-static" CARGO_TARGET_DIR="$TARGET" \
        cargo build --locked --release --target "$HOST" -p slath-runner
    SLATH_RUNNER_BIN="$TARGET/$HOST/release/slath-runner"
fi
export SLATH_RUNNER_BIN
for engine in "${ENGINES[@]}"; do
    cargo test --locked -p slath-runner --test engine -- --ignored "_${engine}_"
done

if [[ -n "${DATABASE_URL-}" ]]; then
    cargo build --locked -p slath -p slath-tests --bins
    for engine in "${ENGINES[@]}"; do
        SLATH_ENGINE="$engine" cargo test --locked -p slath-tests --test compat -- \
            --ignored a_test_job_in_a_container
    done
    # cosign signs with a job's identity, and Fulcio checks it. Both come out
    # of their published images.
    SLATH_SIGSTORE="$(mktemp -d)"
    trap 'rm -rf "$SLATH_SIGSTORE"' EXIT
    export SLATH_SIGSTORE
    while read -r program image; do
        container="$("${ENGINES[0]}" create "$image")"
        "${ENGINES[0]}" cp "$container:$program" "$SLATH_SIGSTORE/"
        "${ENGINES[0]}" rm "$container" >/dev/null
    done <<'IMAGES'
/usr/local/bin/fulcio-server ghcr.io/sigstore/fulcio:v1.10.2@sha256:79e6617a9b16e35e9743df3efd51dcc28777b36da49b7bf9940beb0ff79e809f
/ko-app/cosign ghcr.io/sigstore/cosign/cosign:v3.1.7@sha256:14c59b6bf8c81a92558aef3628978860e0ca4997797cff8d1bb363d61266134d
IMAGES
    cargo test --locked -p slath-tests --test compat -- --ignored cosign_signs_with_the_identity
else
    echo "runner: without DATABASE_URL, setting up a runner isn't tested"
fi

# The actions that the guide names, as they're published, without a network.
SLATH_ACTIONS="$(mktemp -d)"
trap 'rm -rf "$SLATH_ACTIONS" "${SLATH_SIGSTORE-}"' EXIT
SLATH_NODE="$(command -v node)"
export SLATH_ACTIONS SLATH_NODE
grep -oE 'actions/setup-[a-z]+@[0-9a-f]{40}' docs/ci/actions.md | while IFS=@ read -r name commit; do
    git init -q "$SLATH_ACTIONS/${name#*/}"
    git -C "$SLATH_ACTIONS/${name#*/}" fetch -q --depth 1 "https://github.com/$name" "$commit"
    git -C "$SLATH_ACTIONS/${name#*/}" checkout -q FETCH_HEAD
done
cargo test --locked -p slath-runner --test published --no-run
unshare --map-root-user --net \
    cargo test --locked --offline -p slath-runner --test published -- --ignored
