#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# Takes the documentation's screenshots from this checkout's build: starts
# a fresh instance with made-up sample data (slath-docs-server and the
# scripts in tests/docs-shots), captures every shot of
# tests/e2e/shots/docs.shots.ts in the light and the dark theme at twice the
# pixel density, and writes them as WebP to docs/<section>/images/,
# replacing the images there. Builds nothing: build the web bundle, slath,
# and the test binaries first (`just docs-screenshots` does).
#
# Usage: scripts/docs-screenshots.sh [--serve] [playwright args...]
#   --serve  seed the instance, print its address and the sign-in, and keep
#            it running until Enter (to look at the sample data or try cuts)
#
# Needs git, jj (newest from `just tools`, or $JJ), python3, cwebp, and
# Docker or Podman for the Playwright container (E2E_LOCAL=1 runs the
# browsers on this host instead).

set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
serve=0
if [[ "${1:-}" == --serve ]]; then
    serve=1
    shift
fi
PW_VERSION="$(sed -nE 's/.*"@playwright\/test": "([^"]+)".*/\1/p' tests/e2e/package.json)"
ENGINE="${SLATH_CONTAINER_ENGINE:-$(command -v docker >/dev/null && echo docker || echo podman)}"
if [[ -z "${JJ:-}" ]]; then
    JJ="$(ls -d "${SLATH_TOOLS_DIR:-$HOME/.cache/slath/tools}"/jj-*/bin/jj 2>/dev/null | sort -V | tail -1)"
    JJ="${JJ:-jj}"
fi
export JJ
missing=()
for t in git "$JJ" python3 cwebp; do
    command -v "$t" >/dev/null || missing+=("$t")
done
if [[ ${#missing[@]} -gt 0 ]]; then
    echo "docs-screenshots: not found: ${missing[*]} (see docs/dev/interface.md#screenshots)" >&2
    exit 1
fi
[[ -x "${CARGO_TARGET_DIR:-target}/debug/slath-docs-server" ]] || {
    echo "docs-screenshots: build first: cargo build --locked -p slath -p slath-tests --bins" >&2
    exit 1
}
[[ -d tests/e2e/node_modules ]] || (cd tests/e2e && npm ci)

if [[ "$ENGINE" == *podman* && "$("$ENGINE" info --format '{{.Host.Security.Rootless}}' 2>/dev/null)" == true ]]; then
    as_user=(--userns=keep-id)
else
    as_user=(--user "$(id -u):$(id -g)")
fi

WORK="$(mktemp -d)"
export WORK
server_out="$WORK/server.out"
coproc SERVER { exec "${CARGO_TARGET_DIR:-target}/debug/slath-docs-server" >"$server_out"; }
cleanup() {
    exec {SERVER[1]}>&- 2>/dev/null || true
    wait "$SERVER_PID" 2>/dev/null || true
    rm -rf "$WORK"
}
trap cleanup EXIT
for _ in $(seq 1 600); do
    grep -q '^SLATH_DOCS_SECRETS=' "$server_out" 2>/dev/null && break
    sleep 0.1
done
SLATH_URL="$(sed -nE 's/^SLATH_E2E_URL=(.*)$/\1/p' "$server_out")"
SECRETS="$(sed -nE 's/^SLATH_DOCS_SECRETS=(.*)$/\1/p' "$server_out")"
[[ -n "$SLATH_URL" && -n "$SECRETS" ]] || { echo "docs-screenshots: the server did not start" >&2; exit 1; }
export SLATH_URL SECRETS
echo "docs-screenshots: seeding $SLATH_URL"
sh tests/docs-shots/seed-repo.sh
sh tests/docs-shots/seed-stack.sh
python3 tests/docs-shots/seed-mr.py

if [[ $serve == 1 ]]; then
    echo "docs-screenshots: $SLATH_URL is ready. Sign in as ada (an administrator), lin, sam, or noor"
    echo "with the password \"$(cat "$SECRETS/sam-password")\". Press Enter to stop."
    read -r
    exit 0
fi

out=target/docs-shots
rm -rf "$out"
mkdir -p "$out"
echo "docs-screenshots: capturing"
if [[ "${E2E_LOCAL:-0}" == 1 ]]; then
    (cd tests/e2e && SLATH_E2E_URL="$SLATH_URL" npx playwright test -c shots.config.ts "$@")
else
    "$ENGINE" run --rm --network host --ipc host --init \
        "${as_user[@]}" -e HOME=/tmp -e SLATH_E2E_URL="$SLATH_URL" \
        -v "$ROOT:/work:z" -w /work/tests/e2e \
        "mcr.microsoft.com/playwright:v${PW_VERSION}-noble" \
        npx playwright test -c shots.config.ts "$@"
fi

# Every image is replaced, so one no shot takes any more disappears (and a
# page that still shows it fails the documentation build).
rm -f docs/*/images/*.webp
for png in "$out"/png/*/*.png; do
    section="$(basename "$(dirname "$png")")"
    mkdir -p "docs/$section/images"
    cwebp -quiet -q 90 -m 6 -metadata none "$png" \
        -o "docs/$section/images/$(basename "$png" .png).webp"
done
ls -l docs/*/images/*.webp
du -ch docs/*/images/*.webp | tail -1
