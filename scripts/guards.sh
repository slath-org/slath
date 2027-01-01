#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# Static guards for rules that reviewers would otherwise have to catch by eye
# (security hardening checklist).
#
#   spdx          every source file starts with the SPDX header for its crate,
#                 and every guide with that of the documentation
#   git-spawn     `Command::new` only in crates/git/src/runner.rs
#   no-shell      no shell binaries or `-c` in server code
#   askama-safe   no `|safe` filter in templates unless allowlisted
#   external-url  no third-party URLs in resource positions
#   htmx          hx-* elements carry the nonce macro; no eval-based htmx features
#   e2e-hover     browser tests never hover (no hover-only affordances)
#   weave         templates follow the Weave rules (disclosures, headings, statuses,
#                 groups of fields, no inline style) and use only components
#                 the design catalog shows; known violations in
#                 weave-allowlist.txt, which only shrinks
#   commit-scan   server code that writes Git objects also runs push
#                 protection's scanner (`scan_rules`)
#   planning-refs code and docs don't name planning documents, which aren't in
#                 the repository, nor the numbers of their entries
#   authz-matrix  the permission matrix is what its generator writes
#   secret-literal no complete token-shaped strings or private keys in the
#                 tree (code hosts reject such pushes; split test samples)
#   hidden-file   Git tracks only the hidden files that are known here, so a
#                 local one with passwords doesn't slip into a commit
#
# Usage: scripts/guards.sh [ROOT]   (ROOT defaults to the repository root)
# Exceptions: scripts/guards-allowlist.txt, one `<guard> <path>  # reason` per line.

set -euo pipefail

ROOT="${1:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)}"
cd "$ROOT"
ALLOWLIST="scripts/guards-allowlist.txt"
failures=0

fail() {
    echo "guard $1: $2" >&2
    failures=$((failures + 1))
}

allowed() { # guard path
    [[ -f "$ALLOWLIST" ]] || return 1
    grep -Eq "^$1[[:space:]]+$2[[:space:]]+#[[:space:]]*[^[:space:]]" "$ALLOWLIST"
}

# Lists files under the given directories (if they exist), excluding build output.
files() { # pattern dir...
    local pattern="$1"
    shift
    local dirs=()
    for d in "$@"; do [[ -e "$d" ]] && dirs+=("$d"); done
    ((${#dirs[@]})) || return 0
    find "${dirs[@]}" \( -name target -o -name node_modules -o -name .git \) -prune -o \
        -type f -name "$pattern" -print | sort
}

# Prints the files among FILE... that PATTERN fits, all with one process.
# Exits if grep itself fails, so assign the result to a variable: elsewhere
# the shell would ignore that.
matching() { # grep-options pattern file...
    local status=0
    (($# > 2)) || return 0
    grep "$1" -- "$2" "${@:3}" || status=$?
    ((status < 2)) || exit "$status"
}

# Reports the files, one per line, that the allowlist doesn't name.
report() { # guard files message
    local f
    while IFS= read -r f; do
        [[ -z "$f" ]] || allowed "$1" "$f" || fail "$1" "$f $3"
    done <<<"$2"
}

# Whether one of the first 3 lines fits. Without a process for each file.
starts_with() { # file regex
    local line i
    for i in 1 2 3; do
        IFS= read -r line || [[ -n "$line" ]] || return 1
        [[ "$line" =~ $2 ]] && return 0
    done <"$1"
    return 1
}

# The license a Rust file must declare: from the nearest Cargo.toml.
expected_license() { # file
    local dir
    dir="$(dirname "$1")"
    while [[ "$dir" != "." && "$dir" != "/" ]]; do
        if [[ -f "$dir/Cargo.toml" ]]; then
            if grep -Eq '^license\.workspace[[:space:]]*=[[:space:]]*true' "$dir/Cargo.toml"; then
                sed -nE 's/^license[[:space:]]*=[[:space:]]*"([^"]+)".*/\1/p' Cargo.toml | head -1
            else
                sed -nE 's/^license[[:space:]]*=[[:space:]]*"([^"]+)".*/\1/p' "$dir/Cargo.toml" | head -1
            fi
            return
        fi
        dir="$(dirname "$dir")"
    done
    sed -nE 's/^license[[:space:]]*=[[:space:]]*"([^"]+)".*/\1/p' Cargo.toml | head -1
}

# --- spdx --------------------------------------------------------------------
last=""
while IFS= read -r f; do
    # The files are sorted, so this is once per directory.
    if [[ "${f%/*}" != "$last" ]]; then
        last="${f%/*}"
        want="$(expected_license "$f")"
    fi
    if ! starts_with "$f" "^// SPDX-License-Identifier: ${want//./\\.}\$" && ! allowed spdx "$f"; then
        fail spdx "$f must start with '// SPDX-License-Identifier: $want'"
    fi
done < <(files '*.rs' crates apps tests)

while IFS= read -r f; do
    if ! starts_with "$f" 'SPDX-License-Identifier: [A-Za-z0-9.+-]+' && ! allowed spdx "$f"; then
        fail spdx "$f has no SPDX-License-Identifier header in its first 3 lines"
    fi
done < <(
    files '*.sh' scripts tests deploy
    files '*.py' scripts tests
    files '*.ts' web/src tests/e2e
    files '*.css' web/src
)

# The documentation has a license of its own. The theme is code.
while IFS= read -r f; do
    if [[ "$f" != docs/theme/* ]] && ! starts_with "$f" 'SPDX-License-Identifier: CC-BY-SA-4\.0( -->)?$' &&
        ! allowed spdx "$f"; then
        fail spdx "$f must say 'SPDX-License-Identifier: CC-BY-SA-4.0' in its first 3 lines"
    fi
done < <(files '*.md' docs)

# Server code: Rust sources outside tests and benches.
server=()
while IFS= read -r f; do
    [[ "$f" == */tests/* || "$f" == */benches/* ]] || server+=("$f")
done < <(files '*.rs' crates apps)
# All but the one file that may start Git.
others=()
for f in ${server[@]+"${server[@]}"}; do
    [[ "$f" == "crates/git/src/runner.rs" ]] || others+=("$f")
done

# --- git-spawn ---------------------------------------------------------------
spawns='Command::new|process::Command|std::os::unix::process::CommandExt'
found="$(matching -lE "$spawns" ${others[@]+"${others[@]}"})"
report git-spawn "$found" "spawns processes; only crates/git/src/runner.rs may"

# --- no-shell ----------------------------------------------------------------
found="$(matching -lE '"(/usr)?(/bin/)?(ba|da|z|k|c|tc|fi)?sh"' ${server[@]+"${server[@]}"})"
report no-shell "$found" "references a shell binary"
found="$(matching -lF '"-c"' ${others[@]+"${others[@]}"})"
report no-shell "$found" "passes \"-c\" (shell command strings are forbidden)"

# --- askama-safe -------------------------------------------------------------
list=()
while IFS= read -r f; do list+=("$f"); done < <(files '*' crates/http/templates)
found="$(matching -lE '\|[[:space:]]*safe\b' ${list[@]+"${list[@]}"})"
report askama-safe "$found" "uses the |safe filter"

# --- external-url --------------------------------------------------------------
# Resource-loading positions: src/srcset/poster/data attributes, <link href>,
# CSS url() and @import, fetch/import()/Worker/EventSource/WebSocket targets.
ext='(https?:)?//'
resource_re="(\b(src|srcset|poster|data)[[:space:]]*=[[:space:]]*[\"']?$ext)"
resource_re+="|(<link\b[^>]*\bhref[[:space:]]*=[[:space:]]*[\"']?$ext)"
resource_re+="|(url\([[:space:]]*[\"']?$ext)"
resource_re+="|(@import[[:space:]]+(url\()?[[:space:]]*[\"']?$ext)"
resource_re+="|(\b(fetch|import|Worker|SharedWorker|EventSource|WebSocket|importScripts)[[:space:]]*\([[:space:]]*[\"'\`]($ext|wss?://))"
list=()
while IFS= read -r f; do list+=("$f"); done < <(files '*' crates/http/templates web/src web/dist)
found="$(matching -lEi "$resource_re" ${list[@]+"${list[@]}"})"
report external-url "$found" "loads a resource from an absolute or protocol-relative URL"

# --- htmx --------------------------------------------------------------------
# Rules live in check_templates.py (next to this script) so they can parse tags.
GUARD_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
if ! python3 "$GUARD_DIR/check_templates.py" "$ROOT"; then
    fail htmx "template or script rules violated (see above)"
fi

# --- commit-scan ---------------------------------------------------------------
# Every server-side commit writer (web edits, suggestions, API and MCP
# commits) must scan what it writes, like pushes are scanned.
writes='"(commit-tree|hash-object|mktree|write-tree|fast-import|update-index)"'
found="$(matching -lE "$writes" ${server[@]+"${server[@]}"})"
list=()
while IFS= read -r f; do [[ -z "$f" ]] || list+=("$f"); done <<<"$found"
found="$(matching -LF 'scan_rules' ${list[@]+"${list[@]}"})"
report commit-scan "$found" "writes Git objects without push protection's scanner (scan_rules)"

# --- secret-literal ------------------------------------------------------------
# Rules and the allowlist check live in check_secrets.py.
if ! python3 "$GUARD_DIR/check_secrets.py" "$ROOT"; then
    fail secret-literal "token-shaped strings or private keys in the tree (see above)"
fi

# --- hidden-file ---------------------------------------------------------------
# `ls` and `git add` don't draw attention to a hidden file. Asks Git, because
# such files may lie in a checkout as long as they aren't committed.
if [[ -e .git ]]; then
    if tracked="$(git ls-files)"; then
        found="$(grep -E '(^|/)\.[^/]+$' <<<"$tracked" |
            grep -vE '(^|/)\.(dockerignore|editorconfig|env\.example|gitignore|nvmrc)$' || true)"
        report hidden-file "$found" "is hidden and would be published; remove it from Git, or name it in guards.sh"
    else
        fail hidden-file "Git can't list the tracked files"
    fi
fi

# --- planning-refs -------------------------------------------------------------
# The numbers of decisions, cases, and tasks, and the documents that hold
# them, aren't in the repository: nobody who reads the code can look them up.
# Only test names carry a case, with underscores. The scripts that make a
# report of such cases are about them.
areas='A11Y|AGENT|API|AUTH|CI|DESIGN|DIFF|DOCS|GIT|ISSUE|JJ|OPS|PERF|RBAC|REVIEW|SEC|SELF'
planning="\\b(($areas|D|INV|M[0-9])-[0-9]{2,3})\\b|\\bspec/[0-9]{2}\\b|\\(spec: "
planning+="|docs/(spec|plan|research|security|design|archive)/|\\b(ROADMAP|DECISIONS|CONFORMANCE|TASKS)\\.md"
list=()
while IFS= read -r f; do
    [[ "$f" == */package-lock.json || "$f" == scripts/*conformance_report.py || "$f" == scripts/guards*.sh ]] || list+=("$f")
done < <(files '*' crates apps tests scripts web/src docs/{README.md,admin,api,ci,cli,dev,start,theme,user} \
    deploy migrations upgrade-notes .github justfile CHANGELOG.md CONTRIBUTING.md README.md SECURITY.md)
found="$(matching -lIE "$planning" ${list[@]+"${list[@]}"})"
report planning-refs "$found" "names a planning document or a number from one; say it in words"

# --- e2e-hover -----------------------------------------------------------------
list=()
while IFS= read -r f; do list+=("$f"); done < <(files '*.ts' tests/e2e)
found="$(matching -lE '\.hover\(' ${list[@]+"${list[@]}"})"
report e2e-hover "$found" "hovers; use tapOrClick and keyboard instead"

# --- api-request ---------------------------------------------------------------
# Axum's own extractors answer an unreadable request without saying which
# member is wrong. mcp.rs only writes answers with Axum's.
list=()
while IFS= read -r f; do
    [[ "$f" == */request.rs || "$f" == */mcp.rs ]] || list+=("$f")
done < <(files '*.rs' crates/http/src/api)
found="$(matching -lE '^use axum::(\{.*\bJson\b|Json\b|extract::(\{.*\bQuery\b|Query\b))' ${list[@]+"${list[@]}"})"
report api-request "$found" "reads requests with Axum's Json or Query; use those of api/request.rs"

# --- authz-matrix --------------------------------------------------------------
# The permission matrix that the policy is tested against comes from the table
# in its generator. A row added by hand would be lost the next time it runs.
if [[ -f scripts/gen_authz_matrix.py ]] && ! python3 scripts/gen_authz_matrix.py --check; then
    fail authz-matrix "the permission matrix and its generator differ (see above)"
fi

# --- weave ---------------------------------------------------------------------
# Rules, the catalog check, and the allowlist live in check_weave.py.
if ! python3 "$GUARD_DIR/check_weave.py" "$ROOT"; then
    fail weave "templates break the Weave rules or use components the catalog doesn't show (see above)"
fi

# --- typography ----------------------------------------------------------------
# What's text and what's code is decided in typography.py, which also fixes it.
if [[ -f scripts/typography.py ]] && ! python3 scripts/typography.py; then
    fail typography "straight quotes or apostrophes in texts for people (see above)"
fi

if ((failures)); then
    echo "guards: $failures violation(s)" >&2
    exit 1
fi
echo "guards: ok"
