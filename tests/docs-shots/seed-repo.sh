#!/bin/sh
# SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# Pushes the history of the sample monorepo acme/storefront: a pnpm and
# Cargo workspace with owner files and a path class, committed by three
# people over the past six weeks. Needs SLATH_URL, SECRETS, and WORK
# (scripts/docs-screenshots.sh sets them).
set -eu
W=$WORK/storefront
rm -rf "$W" && mkdir -p "$W" && cd "$W"
git init -q -b main
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1

c() { # c <who> <days ago> <message>
    case $1 in
        lin) n="Lin Okafor"; e=lin@docs.invalid ;;
        sam) n="Sam Weller"; e=sam@docs.invalid ;;
        noor) n="Noor Haddad"; e=noor@docs.invalid ;;
    esac
    d=$(date -d "-$2 days" -R)
    git add -A
    GIT_AUTHOR_NAME=$n GIT_AUTHOR_EMAIL=$e GIT_COMMITTER_NAME=$n GIT_COMMITTER_EMAIL=$e \
    GIT_AUTHOR_DATE=$d GIT_COMMITTER_DATE=$d git commit -q -m "$3"
}
f() { mkdir -p "$(dirname "$1")"; cat > "$1"; }

f README.md <<'EOF'
# Storefront

The Acme web shop: the customer-facing site, the API behind it, and the
UI components both share.

| Folder | What's in it |
|---|---|
| `apps/web` | The shop's web front end (TypeScript, Vite) |
| `services/api` | Catalog, cart, and checkout API (Rust) |
| `packages/ui` | Shared UI components |

Run `pnpm install && pnpm dev` for the front end and `cargo run -p api`
for the API.
EOF
f pnpm-workspace.yaml <<'EOF'
packages:
  - apps/*
  - packages/*
EOF
f package.json <<'EOF'
{
  "name": "storefront",
  "private": true,
  "scripts": { "dev": "pnpm --filter web dev", "test": "pnpm -r test" }
}
EOF
f Cargo.toml <<'EOF'
[workspace]
members = ["services/api"]
resolver = "3"
EOF
f OWNERS.toml <<'EOF'
owners = ["sam"]
EOF
f .slath/paths.toml <<'EOF'
[migration]
paths = ["services/api/migrations/**"]
description = "Must work with the previous release's code: add columns first, drop them a release later."
EOF
c sam 41 "Start the storefront monorepo"

f services/api/Cargo.toml <<'EOF'
[package]
name = "api"
version = "0.1.0"
edition = "2024"

[dependencies]
axum = "0.8"
sqlx = { version = "0.8", features = ["postgres", "runtime-tokio"] }
tokio = { version = "1", features = ["full"] }
EOF
f services/api/src/main.rs <<'EOF'
mod cart;
mod catalog;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let app = axum::Router::new()
        .nest("/catalog", catalog::routes())
        .nest("/cart", cart::routes());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:8080").await?;
    axum::serve(listener, app).await?;
    Ok(())
}
EOF
f services/api/src/catalog.rs <<'EOF'
use axum::{Router, routing::get};

pub fn routes() -> Router {
    Router::new().route("/products", get(list_products))
}

async fn list_products() -> &'static str {
    "[]"
}
EOF
f services/api/migrations/0001_products.sql <<'EOF'
CREATE TABLE products (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    name text NOT NULL,
    price_cents integer NOT NULL CHECK (price_cents >= 0)
);
EOF
f services/api/OWNERS.toml <<'EOF'
owners = ["noor"]
EOF
f services/api/README.md <<'EOF'
# API

Catalog, cart, and checkout for the storefront, served with axum on
PostgreSQL.

- `src/catalog.rs`: products and prices
- `src/cart.rs`: carts and their totals
- `migrations/`: the schema, one file per change

Migrations must work with the code of the previous release.
EOF
c noor 34 "Serve the product catalog"

f services/api/src/cart.rs <<'EOF'
use axum::{Router, routing::post};

pub fn routes() -> Router {
    Router::new().route("/{id}/items", post(add_item))
}

async fn add_item() -> &'static str {
    "{}"
}
EOF
f services/api/migrations/0002_carts.sql <<'EOF'
CREATE TABLE carts (
    id uuid PRIMARY KEY,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE cart_items (
    cart_id uuid NOT NULL REFERENCES carts ON DELETE CASCADE,
    product_id bigint NOT NULL REFERENCES products,
    quantity integer NOT NULL CHECK (quantity > 0),
    PRIMARY KEY (cart_id, product_id)
);
EOF
c noor 20 "Keep carts in the database"

f packages/ui/package.json <<'EOF'
{
  "name": "@acme/ui",
  "version": "0.3.0",
  "type": "module",
  "exports": "./src/index.ts"
}
EOF
f packages/ui/src/index.ts <<'EOF'
export { Button } from "./Button";
export { Price } from "./Price";
EOF
f packages/ui/src/Button.tsx <<'EOF'
export function Button(props: { label: string; onClick: () => void }) {
  return <button type="button" onClick={props.onClick}>{props.label}</button>;
}
EOF
f packages/ui/src/Price.tsx <<'EOF'
const format = new Intl.NumberFormat("en", { style: "currency", currency: "EUR" });

export function Price(props: { cents: number }) {
  return <data value={props.cents}>{format.format(props.cents / 100)}</data>;
}
EOF
f packages/ui/README.md <<'EOF'
# UI

Components the shop and its admin pages share. Each takes plain props and
brings no styles of its own.
EOF
c lin 16 "Share buttons and prices between apps"

f apps/web/package.json <<'EOF'
{
  "name": "web",
  "private": true,
  "type": "module",
  "scripts": { "dev": "vite", "build": "vite build", "test": "vitest run" },
  "dependencies": { "@acme/ui": "workspace:*" },
  "devDependencies": { "vite": "^7.2.0", "vitest": "^4.0.0" }
}
EOF
f apps/web/index.html <<'EOF'
<!doctype html>
<html lang="en">
<title>Acme</title>
<div id="app"></div>
<script type="module" src="/src/main.tsx"></script>
</html>
EOF
f apps/web/src/main.tsx <<'EOF'
import { render } from "./render";
import { Catalog } from "./catalog/Catalog";

render(document.getElementById("app")!, <Catalog />);
EOF
f apps/web/src/catalog/Catalog.tsx <<'EOF'
import { Price } from "@acme/ui";
import { useProducts } from "./useProducts";

export function Catalog() {
  const products = useProducts();
  return (
    <ul>
      {products.map((p) => (
        <li key={p.id}>{p.name} <Price cents={p.priceCents} /></li>
      ))}
    </ul>
  );
}
EOF
f apps/web/OWNERS.toml <<'EOF'
owners = ["lin"]
EOF
f apps/web/README.md <<'EOF'
# Web

The shop customers see: the catalog, the cart, and checkout.

```sh
pnpm install
pnpm --filter web dev
```

Prices come from the API in cents and are shown with `Price` from
[the shared components](../../packages/ui/).
EOF
c lin 12 "Show the catalog on the start page"

f apps/web/src/cart/Cart.tsx <<'EOF'
import { Button, Price } from "@acme/ui";
import { useCart } from "./useCart";

export function Cart() {
  const { items, total, checkout } = useCart();
  return (
    <section aria-labelledby="cart-title">
      <h2 id="cart-title">Your cart</h2>
      <ul>
        {items.map((i) => (
          <li key={i.productId}>{i.quantity} × {i.name} <Price cents={i.priceCents} /></li>
        ))}
      </ul>
      <p>Total: <Price cents={total} /></p>
      <Button label="Check out" onClick={checkout} />
    </section>
  );
}
EOF
c lin 5 "Add the cart page"

f services/api/src/checkout.rs <<'EOF'
use axum::{Router, routing::post};

pub fn routes() -> Router {
    Router::new().route("/{cart}", post(checkout))
}

async fn checkout() -> &'static str {
    "{}"
}
EOF
sed -i 's/^mod catalog;/mod catalog;\nmod checkout;/; s|.nest("/cart", cart::routes());|.nest("/cart", cart::routes())\n        .nest("/checkout", checkout::routes());|' services/api/src/main.rs
c noor 2 "Accept orders at checkout"

git push -q "http://lin:$(cat "$SECRETS/lin-token")@${SLATH_URL#http://}/acme/storefront.git" main
