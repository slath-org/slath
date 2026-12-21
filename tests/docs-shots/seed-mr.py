# SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Lin's merge request !1 with branch protection, reviews, a second
version of its first change, briefs, and checks. Needs SLATH_URL, SECRETS,
and WORK, and runs after seed-repo.sh and seed-stack.sh."""

import json
import os
import subprocess
import sys
import urllib.error
import urllib.request

URL = os.environ["SLATH_URL"]
SECRETS = os.environ["SECRETS"]
LIN = os.path.join(os.environ["WORK"], "lin")
API = f"{URL}/api/v1/repos/acme/storefront"


def call(user, method, path, body=None):
    with open(os.path.join(SECRETS, f"{user}-token")) as f:
        token = f.read().strip()
    req = urllib.request.Request(
        API + path,
        method=method,
        data=None if body is None else json.dumps(body).encode(),
        headers={"Authorization": f"Bearer {token}", "Content-Type": "application/json"},
    )
    try:
        with urllib.request.urlopen(req) as r:
            raw = r.read()
            return json.loads(raw) if raw else None
    except urllib.error.HTTPError as e:
        sys.exit(f"{method} {path}: {e.code} {e.read().decode()[:800]}")


def jj(*args):
    subprocess.run(
        [os.environ.get("JJ", "jj"), "--quiet", "--config", "user.name=Lin Okafor",
         "--config", "user.email=lin@docs.invalid", *args],
        cwd=LIN, check=True, env={**os.environ, "JJ_CONFIG": "/dev/null"},
    )


call("ada", "POST", "/protections", {
    "pattern": "main",
    "require_mr": True,
    "required_approvals": 1,
    "require_owners": True,
    "required_status_contexts": ["ci/test", "ci/web"],
    "status_applies_to": {"ci/web": {"projects": ["web"]}},
    "dismiss_stale_approvals": True,
    "block_force_push": True,
    "fact_rules": ["dependencies"],
})

n = call("lin", "POST", "/merge-requests", {
    "title": "Coupon codes at checkout",
    "source_branch": "coupons",
    "description": "Customers can enter one coupon code per cart. The API checks it when "
                   "it's applied and again at checkout; the cart shows why a code was refused.",
    "reviewers": ["sam", "noor"],
})["number"]
first = call("lin", "GET", f"/merge-requests/{n}/stack")["entries"][0]["change_id"]

# Noor asks about the migration; Lin answers with a second version of the
# first change, which leaves the other two unchanged.
call("noor", "POST", f"/merge-requests/{n}/threads", {
    "path": "services/api/migrations/0003_coupons.sql",
    "line_start": 4, "line_end": 4,
    "body": "Checkout looks coupons up by expiry too. Could this get an index on `expires_at`?",
})
jj("edit", first)
with open(os.path.join(LIN, "services/api/migrations/0003_coupons.sql"), "a") as f:
    f.write("CREATE INDEX coupons_expires_at ON coupons (expires_at);\n")
jj("new", "coupons")
jj("git", "push", "-b", "coupons")

stack = call("lin", "GET", f"/merge-requests/{n}/stack")
if stack["revision"] != 2:
    sys.exit(f"expected revision 2, got {stack['revision']}")
changes = [e["change_id"][:8] for e in stack["entries"]]
# CI passed on the commits it has finished; the first change's new version
# is still being tested.
for i, e in enumerate(stack["entries"]):
    for ctx, desc in [("ci/test", "212 tests passed"), ("ci/web", "48 tests passed")]:
        running = i == 0 and ctx == "ci/test"
        call("sam", "POST", f"/statuses/{e['commit_oid']}", {
            "context": ctx,
            "state": "pending" if running else "success",
            "description": "Running 212 tests" if running else desc,
        })

call("lin", "POST", f"/merge-requests/{n}/changes/{changes[0]}/briefs", {
    "schema": "slath-brief/2",
    "items": [
        {"kind": "motivation", "text": "Marketing wants coupon codes for the spring sale."},
        {"kind": "effect", "text": "A cart can carry one coupon code",
         "before": "Carts have no discounts", "after": "PUT /cart/{id}/coupon applies a code",
         "anchors": [{"path": "services/api/src/coupons.rs"},
                     {"path": "services/api/migrations/0003_coupons.sql"}]},
        {"kind": "risk", "text": "The migration adds a column to carts; old code ignores it.",
         "anchors": [{"path": "services/api/migrations/0004_cart_coupons.sql", "start": 1, "end": 1}]},
        {"kind": "verification", "text": "Added tests for expired and unknown codes; ran the suite."},
    ],
})
call("lin", "POST", f"/merge-requests/{n}/changes/{changes[1]}/briefs", {
    "schema": "slath-brief/2",
    "items": [
        {"kind": "effect", "text": "The cart has a coupon field that shows why a code was refused",
         "anchors": [{"path": "apps/web/src/cart/CouponField.tsx"}]},
        {"kind": "rollout", "text": "Deploy the API first: the field calls its new endpoint."},
        {"kind": "gap", "text": "The field isn't translated yet."},
    ],
})

call("noor", "POST", f"/merge-requests/{n}/reviews",
     {"verdict": "approve", "change": changes[0], "body": "Thanks for the index."})
call("sam", "POST", f"/merge-requests/{n}/reviews", {"verdict": "approve", "change": changes[2]})


# A Git-made merge request beside the jj-made stack: Noor shows the cart's
# item count; Lin, who owns apps/web, approves, and CI passed, so it's
# ready to merge.
def git(cwd, *args, who=("Noor Haddad", "noor@docs.invalid")):
    env = {**os.environ, "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_NOSYSTEM": "1",
           "GIT_AUTHOR_NAME": who[0], "GIT_AUTHOR_EMAIL": who[1],
           "GIT_COMMITTER_NAME": who[0], "GIT_COMMITTER_EMAIL": who[1]}
    subprocess.run(["git", "-c", "init.defaultBranch=main", *args], cwd=cwd, check=True, env=env,
                   stdout=subprocess.DEVNULL)


def token(user):
    with open(os.path.join(SECRETS, f"{user}-token")) as f:
        return f.read().strip()


NOOR = os.path.join(os.environ["WORK"], "noor")
host = URL.removeprefix("http://")
git(os.environ["WORK"], "clone", "-q", f"http://noor:{token('noor')}@{host}/acme/storefront.git", NOOR)
git(NOOR, "switch", "-q", "-c", "cart-count")
os.makedirs(os.path.join(NOOR, "apps/web/src/cart"), exist_ok=True)
with open(os.path.join(NOOR, "apps/web/src/cart/CartCount.tsx"), "w") as f:
    f.write('import { useCart } from "./useCart";\n\n'
            "/** The number of items in the cart, for the header. */\n"
            "export function CartCount() {\n"
            "  const { items } = useCart();\n"
            "  const count = items.reduce((n, i) => n + i.quantity, 0);\n"
            '  return <span aria-label={`${count} items in the cart`}>{count}</span>;\n'
            "}\n")
git(NOOR, "add", "-A")
git(NOOR, "commit", "-q", "-m", "Show the number of items in the cart\n\nThe header shows it next to the cart link.")
git(NOOR, "push", "-q", "origin", "cart-count")
count = call("noor", "POST", "/merge-requests", {
    "title": "Show the cart's item count in the header",
    "source_branch": "cart-count",
    "description": "Customers asked how full their cart is without opening it.",
    "reviewers": ["lin"],
})["number"]
entry = call("noor", "GET", f"/merge-requests/{count}/stack")["entries"][0]
for ctx, desc in [("ci/test", "212 tests passed"), ("ci/web", "49 tests passed")]:
    call("sam", "POST", f"/statuses/{entry['commit_oid']}",
         {"context": ctx, "state": "success", "description": desc})
call("lin", "POST", f"/merge-requests/{count}/reviews", {"verdict": "approve", "body": "Nice and small."})

# A draft of Sam's, which waits on nobody yet.
git(NOOR, "switch", "-q", "-c", "search", "main")
os.makedirs(os.path.join(NOOR, "docs"), exist_ok=True)
with open(os.path.join(NOOR, "docs/search.md"), "w") as f:
    f.write("# Search\n\nThe catalog's search looks at product names and descriptions.\n")
git(NOOR, "add", "-A")
git(NOOR, "commit", "-q", "-m", "Describe how the catalog search works", who=("Sam Weller", "sam@docs.invalid"))
git(NOOR, "push", "-q", f"http://sam:{token('sam')}@{host}/acme/storefront.git", "search")
call("sam", "POST", "/merge-requests", {
    "title": "Search the catalog",
    "source_branch": "search",
    "description": "First the docs, then the endpoint.",
    "draft": True,
})

# Two issues for the lists.
call("lin", "POST", "/issues", {
    "title": "Translate the coupon field",
    "body": "The cart's coupon field and its error messages are English only.",
    "project": "web",
})
call("sam", "POST", "/issues", {
    "title": "Expired coupons stay on carts",
    "body": "A cart keeps an expired coupon until checkout refuses it. Should applying "
            "the cart drop it earlier?",
})
