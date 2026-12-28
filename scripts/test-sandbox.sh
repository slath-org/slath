#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# Conformance for the agent sandbox, following its compose.yml
# with an image built beforehand (`docker build -t slath:test .`, or
# SLATH_IMAGE): one `up` yields a bot token in secrets/bot-token, mode
# 0600, that clones the seeded repository, pushes a branch, and opens a
# merge request through the API; the bot "worker", which works only
# through work orders, carries a delegated issue through with the
# scripted MCP client in agent/ and evaluates it with the loop there;
# starting again changes nothing.
#
# Usage: scripts/test-sandbox.sh   (needs docker or podman with compose, git, curl, python3)

set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ENGINE="${SLATH_CONTAINER_ENGINE:-$(command -v docker >/dev/null && echo docker || echo podman)}"
PROJECT="slath-sandbox-$$"
export SLATH_IMAGE="${SLATH_IMAGE:-slath:test}"
export SANDBOX_HTTP_PORT="${SLATH_TEST_HTTP_PORT:-38180}"
export SANDBOX_SSH_PORT="${SLATH_TEST_SSH_PORT:-38122}"
URL="http://127.0.0.1:$SANDBOX_HTTP_PORT"

"$ENGINE" image inspect "$SLATH_IMAGE" >/dev/null 2>&1 || {
    echo "sandbox: image $SLATH_IMAGE not found; build it first: docker build -t $SLATH_IMAGE ." >&2
    exit 1
}

# A copy, as someone would download it, so the test writes no secrets
# into the source tree.
WORK="$ROOT/target/sandbox-$$"
mkdir -p "$WORK"
cp "$ROOT/deploy/compose/postgres-init.sh" "$WORK/"
cp -r "$ROOT/deploy/compose/agent-sandbox" "$WORK/"
DIR="$WORK/agent-sandbox"
rm -f "$DIR"/secrets/*

compose() { (cd "$DIR" && "$ENGINE" compose -p "$PROJECT" "$@"); }
cleanup() {
    if [[ "${KEEP:-0}" != 1 ]]; then
        compose logs --no-color >"$ROOT/target/sandbox.log" 2>&1 || true
        compose down -v --remove-orphans >/dev/null 2>&1 || true
        rm -rf "$WORK"
    fi
}
trap cleanup EXIT

seed() {
    compose up -d
    local status
    # Compose prints the exit code, or (v5) "… exited with status code N".
    status=$(compose wait seed | tail -n 1)
    [[ "$status" =~ (^|status code )0$ ]] || { compose logs seed >&2; echo "sandbox: seed: $status" >&2; exit 1; }
}

seed
# Not `grep -q` on a pipe: under pipefail the writer's SIGPIPE would fail
# the check although the line is there.
compose logs --no-color --no-log-prefix seed | grep "Slath agent sandbox" >/dev/null || { echo "sandbox: no greeting" >&2; exit 1; }
for f in bot-token ada-password claim-token ada-token; do
    mode=$(stat -c %a "$DIR/secrets/$f")
    [[ "$mode" == 600 ]] || { echo "sandbox: secrets/$f has mode $mode" >&2; exit 1; }
done
TOKEN=$(cat "$DIR/secrets/bot-token")
[[ "$TOKEN" == slath_bot_* ]] || { echo "sandbox: no bot token" >&2; exit 1; }

# The bot clones, pushes a branch, and opens a merge request.
CLONE="$WORK/playground"
git -c init.defaultBranch=main clone -q "http://agent:$TOKEN@127.0.0.1:$SANDBOX_HTTP_PORT/sandbox/playground.git" "$CLONE"
git -C "$CLONE" -c user.name=agent -c user.email=agent@sandbox.invalid commit -q --allow-empty -m "Start"
git -C "$CLONE" push -q origin HEAD:main
echo "by an agent" >"$CLONE/notes.txt"
git -C "$CLONE" add notes.txt
git -C "$CLONE" -c user.name=agent -c user.email=agent@sandbox.invalid commit -q -m "Add notes"
git -C "$CLONE" push -q origin HEAD:agent/notes
status=$(curl -s -o "$WORK/mr.json" -w '%{http_code}' -X POST "$URL/api/v1/repos/sandbox/playground/merge-requests" \
    -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/json" \
    -d '{"source_branch": "agent/notes", "title": "Add notes"}')
[[ "$status" == 201 ]] || { cat "$WORK/mr.json" >&2; echo "sandbox: opening the merge request gave $status" >&2; exit 1; }

# ada delegates an issue to "worker", and the scripted client carries the
# order through with the helpers in agent/, using only the task token.
ADA=$(cat "$DIR/secrets/ada-token")
api() {
    curl -sf -H "Authorization: Bearer $ADA" -H "Content-Type: application/json" "$URL/api/v1/repos/sandbox/playground/$1" -d "$2"
}
issue=$(api issues '{"title": "Work for the worker"}' | python3 -c 'import json,sys; print(json.load(sys.stdin)["number"])')
order=$(api work-orders "{\"target\": {\"issue\": $issue}, \"bot\": \"worker\", \"goal\": \"Add a file\", \"plan\": \"optional\"}" \
    | python3 -c 'import json,sys; print(json.load(sys.stdin)["number"])')
mkdir -p "$WORK/agent-run" "$WORK/runtime"
SLATH_URL="$URL" SLATH_CLAIM_TOKEN_FILE="$DIR/secrets/claim-token" SLATH_WORK_ORDER="sandbox/playground/$order" \
    XDG_RUNTIME_DIR="$WORK/runtime" python3 -I "$DIR/agent/scripted-agent" --tool git --workdir "$WORK/agent-run" >"$WORK/agent.log" \
    || { cat "$WORK/agent.log" >&2; echo "sandbox: the scripted agent failed" >&2; exit 1; }
grep -q '"step": "ready"' "$WORK/agent.log" || { cat "$WORK/agent.log" >&2; echo "sandbox: the order's merge request isn't ready" >&2; exit 1; }

# The evaluation loop reports on the merge request's head. That doesn't count
# for the required check, which nobody else reports here, so it stays blocked.
ada() { curl -sf -H "Authorization: Bearer $ADA" "$URL/api/v1/repos/sandbox/playground/$1"; }
number=$(sed -n 's/.*"step": "ready", "merge_request": \([0-9]*\).*/\1/p' "$WORK/agent.log")
api protections '{"pattern": "main", "required_status_contexts": ["ci"]}' >/dev/null
code=0
SLATH_URL="$URL" SLATH_CLAIM_TOKEN_FILE="$DIR/secrets/claim-token" SLATH_WORK_ORDER="sandbox/playground/$order" \
    XDG_RUNTIME_DIR="$WORK/runtime" python3 -I "$DIR/agent/evaluation-loop" --tool git --checkout "$WORK/agent-run/playground-git" \
    --merge-request "$number" --check "test -s order-$order.txt" --wait 2 >"$WORK/loop.log" || code=$?
[[ "$code" == 3 ]] || { cat "$WORK/loop.log" >&2; echo "sandbox: the evaluation loop gave $code" >&2; exit 1; }
head=$(git -C "$WORK/agent-run/playground-git" rev-parse HEAD)
ada "commits/$head/statuses" | grep '"context":"agent/evaluation"' >/dev/null || { echo "sandbox: no report on the head" >&2; exit 1; }
ada "merge-requests/$number/mergeability" | grep '"mergeable":false' >/dev/null || { echo "sandbox: the agent's own report counted" >&2; exit 1; }

# Starting again changes nothing and keeps the token.
seed
compose logs --no-color --no-log-prefix seed | grep -x "0 changes" >/dev/null || { compose logs seed >&2; echo "sandbox: the second start changed something" >&2; exit 1; }
[[ "$(cat "$DIR/secrets/bot-token")" == "$TOKEN" ]] || { echo "sandbox: the token changed" >&2; exit 1; }
echo "sandbox: ok"
