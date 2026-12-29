#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# Runs the browser tests (tests/e2e). The server runs on this host (fresh
# database and data dir, via slath-e2e-server); Playwright runs either in the
# official Playwright container (default, all three browsers on any host) or
# directly when E2E_LOCAL=1 (needs `npx playwright install --with-deps`).
# SLATH_E2E_RENDER_BUDGET_MS, when set, replaces the tests' render budget
# (300 ms): shared CI runners are slower and less steady than a workstation.
#
# Usage: scripts/e2e.sh [playwright args...]

set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
PW_VERSION="$(sed -nE 's/.*"@playwright\/test": "([^"]+)".*/\1/p' tests/e2e/package.json)"
ENGINE="${SLATH_CONTAINER_ENGINE:-$(command -v docker >/dev/null && echo docker || echo podman)}"

[[ -d tests/e2e/node_modules ]] || (cd tests/e2e && npm ci)

# Run Playwright as the calling user, so results in the checkout stay
# theirs: rootless Podman maps the user itself (`--userns=keep-id`); with
# Docker or rootful Podman the IDs are passed.
if [[ "$ENGINE" == *podman* && "$("$ENGINE" info --format '{{.Host.Security.Rootless}}' 2>/dev/null)" == true ]]; then
    as_user=(--userns=keep-id)
else
    as_user=(--user "$(id -u):$(id -g)")
fi

server_out="$(mktemp)"
coproc SERVER { exec "${CARGO_TARGET_DIR:-target}/debug/slath-e2e-server" >"$server_out"; }
# Bash forgets both once the server has ended by itself.
server_pid=$SERVER_PID server_in=${SERVER[1]}
cleanup() {
    exec {server_in}>&- 2>/dev/null || true
    wait "$server_pid" 2>/dev/null || true
    rm -f "$server_out"
}
trap cleanup EXIT
# Seeding the fixtures takes about a minute; allow three.
for _ in $(seq 1 1800); do
    url="$(sed -nE 's/^SLATH_E2E_URL=(.*)$/\1/p' "$server_out")"
    [[ -n "$url" ]] && break
    kill -0 "$server_pid" 2>/dev/null || break
    sleep 0.1
done
[[ -n "${url:-}" ]] || { echo "e2e: server did not start" >&2; exit 1; }
echo "e2e: server at $url"
# Release builds don't serve the design catalog (/-/design); the tests that
# need it are left out then (tests/e2e/playwright.config.ts).
catalog=1
if [[ "$(curl -s -o /dev/null -w '%{http_code}' "$url/-/design")" == 404 ]]; then
    catalog=0
    echo "e2e: no design catalog in this build; its tests are left out"
fi

if [[ "${E2E_LOCAL:-0}" == 1 ]]; then
    (cd tests/e2e && SLATH_E2E_URL="$url" SLATH_E2E_CATALOG="$catalog" SLATH_E2E_ALL_ENGINES="${SLATH_E2E_ALL_ENGINES:-}" npx playwright test "$@")
else
    "$ENGINE" run --rm --network host --ipc host --init \
        "${as_user[@]}" -e HOME=/tmp -e CI="${CI:-}" \
        -e SLATH_E2E_URL="$url" -e SLATH_E2E_CATALOG="$catalog" -e SLATH_E2E_ALL_ENGINES="${SLATH_E2E_ALL_ENGINES:-}" \
        -e SLATH_E2E_RENDER_BUDGET_MS \
        -v "$ROOT:/work:z" -w /work/tests/e2e \
        "mcr.microsoft.com/playwright:v${PW_VERSION}-noble" \
        npx playwright test "$@"
fi
