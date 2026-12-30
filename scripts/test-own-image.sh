#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# Slath's own image, built in a CI job on this machine: with its unchanged
# Dockerfile, in Podman without root's rights, and without a privileged
# container. A release build with 16 cores takes a quarter of an hour, and
# it needs about 20 GB of room and 8 GB of memory.
#
# Usage: scripts/test-own-image.sh
# SLATH_RUNNER_BIN takes a runner that's built already.
# On a host whose nftables Podman can't use: NETAVARK_FW=none scripts/test-own-image.sh

set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
OUT="${CARGO_TARGET_DIR:-$PWD/target}"
HOST="$(rustc -vV | sed -n 's/^host: //p')"

if [[ -z "${SLATH_RUNNER_BIN-}" ]]; then
    RUSTFLAGS="-C target-feature=+crt-static" CARGO_TARGET_DIR="$OUT/static" \
        cargo build --locked --release --target "$HOST" -p slath-runner
    SLATH_RUNNER_BIN="$OUT/static/$HOST/release/slath-runner"
fi
cargo build --locked -p slath

# The job gets a copy, since the repository has no such workflow of its own.
COPY="$(mktemp -d "$OUT/own-image.XXXXXX")"
trap 'rm -rf "$COPY"' EXIT
mkdir "$COPY/bin"
cp "$SLATH_RUNNER_BIN" "$COPY/bin/slath-runner"
cp "$OUT/debug/slath" "$COPY/bin/slath"
git clone -q --shared . "$COPY/repo"
cd "$COPY/repo"
git switch -q -C main
mkdir -p .slath/workflows
cat >.slath/workflows/image.yml <<'WORKFLOW'
on: push
permissions:
  contents: read
jobs:
  image:
    runs-on: linux
    timeout-minutes: 200
    container: quay.io/buildah/stable:v1.46.1-immutable
    steps:
      - uses: actions/checkout@v6
      - run: |
          grep CapEff /proc/self/status
          nproc
          df -h /var/lib/containers
      - run: buildah --storage-driver overlay build --tag slath:job .
      - run: |
          container=$(buildah --storage-driver overlay from slath:job)
          buildah --storage-driver overlay run --isolation chroot "$container" -- slath --version
      - run: |
          buildah --storage-driver overlay build --target runner --output type=local,dest=out .
          ./out/slath-runner --version
WORKFLOW
"$COPY/bin/slath" ci run --may-build-images --jobs 1
