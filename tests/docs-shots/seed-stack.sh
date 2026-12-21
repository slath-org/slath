#!/bin/sh
# SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# Lin's stack of three changes on acme/storefront, made with jj and pushed
# as the bookmark "coupons". Needs SLATH_URL, SECRETS, and WORK, and jj
# ($JJ, or jj on PATH).
set -eu
W=$WORK/lin
rm -rf "$W"
export JJ_CONFIG=/dev/null
jjl() { "${JJ:-jj}" --quiet --config "user.name=Lin Okafor" --config user.email=lin@docs.invalid "$@"; }
f() { mkdir -p "$(dirname "$1")"; cat > "$1"; }

jjl git clone "http://lin:$(cat "$SECRETS/lin-token")@${SLATH_URL#http://}/acme/storefront.git" "$W"
cd "$W"
export JJ_TIMESTAMP=$(date -d "-26 hours" -Iseconds)

jjl new main
f services/api/migrations/0003_coupons.sql <<'EOF'
CREATE TABLE coupons (
    code text PRIMARY KEY,
    percent_off integer NOT NULL CHECK (percent_off BETWEEN 1 AND 100),
    expires_at timestamptz NOT NULL
);
EOF
f services/api/migrations/0004_cart_coupons.sql <<'EOF'
ALTER TABLE carts ADD COLUMN coupon_code text REFERENCES coupons;
EOF
f services/api/src/coupons.rs <<'EOF'
use axum::{Router, routing::put};

/// The coupon codes a cart can carry: one per cart, checked against
/// its expiry when it's applied and again at checkout.
pub fn routes() -> Router {
    Router::new().route("/{cart}/coupon", put(apply_coupon))
}

async fn apply_coupon() -> &'static str {
    "{}"
}
EOF
sed -i 's/^mod checkout;/mod checkout;\nmod coupons;/; s|.nest("/checkout", checkout::routes());|.nest("/checkout", checkout::routes())\n        .nest("/cart", coupons::routes());|' services/api/src/main.rs
jjl describe -m "Accept coupon codes on carts

A cart can carry one coupon. The API checks the code and its expiry
when it's applied, and again at checkout."

export JJ_TIMESTAMP=$(date -d "-25 hours" -Iseconds)
jjl new
f apps/web/src/cart/CouponField.tsx <<'EOF'
import { Button } from "@acme/ui";
import { useState } from "react";

export function CouponField(props: { onApply: (code: string) => Promise<string | null> }) {
  const [code, setCode] = useState("");
  const [error, setError] = useState<string | null>(null);
  return (
    <form onSubmit={async (e) => { e.preventDefault(); setError(await props.onApply(code)); }}>
      <label htmlFor="coupon">Coupon code</label>
      <input id="coupon" value={code} onChange={(e) => setCode(e.target.value)} aria-describedby="coupon-error" />
      <Button label="Apply" onClick={() => {}} />
      {error && <p id="coupon-error" role="alert">{error}</p>}
    </form>
  );
}
EOF
python3 - <<'EOF'
import json
p='apps/web/package.json'
d=json.load(open(p))
d['dependencies']['react']='^19.2.0'
open(p,'w').write(json.dumps(d,indent=2)+'\n')
EOF
f pnpm-lock.yaml <<'EOF'
lockfileVersion: '9.0'

importers:
  apps/web:
    dependencies:
      '@acme/ui':
        specifier: workspace:*
        version: link:../../packages/ui
      react:
        specifier: ^19.2.0
        version: 19.2.3

packages:
  react@19.2.3:
    resolution: {integrity: sha512-Ku/hhYbVjOQnXDZFv2+RibmLFGwFdeeKHFcOTlrt7xplBnya5OGn/hIRDsqDiSUcfORsDC7MPxwork8jBwsIWA==}
EOF
sed -i 's|^      <p>Total: <Price cents={total} /></p>|      <CouponField onApply={applyCoupon} />\n      <p>Total: <Price cents={total} /></p>|; s|const { items, total, checkout } = useCart();|const { items, total, checkout, applyCoupon } = useCart();|; s|^import { useCart } from "./useCart";|import { CouponField } from "./CouponField";\nimport { useCart } from "./useCart";|' apps/web/src/cart/Cart.tsx
jjl describe -m "Let customers enter a coupon in the cart

The field shows the API's reason when a code is refused, such as an
expired coupon."

export JJ_TIMESTAMP=$(date -d "-24 hours" -Iseconds)
jjl new
f docs/coupons.md <<'EOF'
# Coupons

A cart can carry one coupon code. A coupon takes 1 to 100 percent off
the cart's total and stops working at its expiry, also for carts that
already carry it: checkout checks it again.

Create coupons in the admin pages or with `POST /admin/coupons`.
EOF
jjl describe -m "Document how coupons work"

jjl bookmark create coupons -r @
jjl git push -b coupons
