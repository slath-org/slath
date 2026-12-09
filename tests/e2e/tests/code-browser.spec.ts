// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// The code browser in a monorepo (alice/mono): every folder shows its
// README and the commit that last changed each entry; Find file (button or
// t) searches the folder and below; a folder of 3,000 files lists 100 at a
// time with its total, within the page budget. What the last changes say is tested against Git in the
// compat suite.
import { USERS, expect, expectAccessible, signIn, tapOrClick, test } from "../fixtures";

test("conf_git_11_a_folder_shows_its_readme_and_last_changes", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/mono/tree/main/crates/core");
  await expect(page.getByRole("heading", { name: "README.md" })).toBeVisible();
  await expect(page.getByText("Parses and evaluates expressions.")).toBeVisible();
  const files = page.getByRole("region", { name: "Files" });
  await expect(files.getByRole("columnheader", { name: "Last change" })).toBeVisible();
  const src = files.getByRole("row", { name: /src/ });
  await expect(src.getByRole("link", { name: "Evaluate expressions" })).toBeVisible();
  await expectAccessible(page);
  await tapOrClick(page, src.getByRole("link", { name: "Evaluate expressions" }));
  await expect(page).toHaveURL(/\/alice\/mono\/commit\/[0-9a-f]{40}$/);
});

test("conf_git_11_find_file_searches_the_folder", async ({ page }, info) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/mono/tree/main/crates");
  if (info.project.use.hasTouch) {
    await tapOrClick(page, page.getByRole("link", { name: "Find file" }));
  } else {
    await page.keyboard.press("t");
  }
  await expect(page).toHaveURL(/\/alice\/mono\/find\/main\/crates$/);
  await expect(page.getByRole("heading", { level: 1, name: "Find a file in crates" })).toBeVisible();
  // Results follow typing, without submitting; the count is announced.
  const field = page.getByLabel("Part of the path");
  await field.fill("CORE lib");
  await expect(page.locator("#find-status")).toHaveText("1 file");
  const found = page.getByRole("list", { name: "Files found" });
  await expect(found.getByRole("link", { name: "core/src/lib.rs" })).toBeVisible();
  await expect(page).toHaveURL(/q=CORE(\+|%20)lib/);
  await expect(field).toBeFocused();
  await field.fill("rs");
  await expect(page.locator("#find-status")).toHaveText("2 files");
  await expect(page.getByText("assets/")).toHaveCount(0);
  await expectAccessible(page);
  if (info.project.use.hasTouch) {
    await tapOrClick(page, found.getByRole("link", { name: "core/src/lib.rs" }));
  } else {
    // ↓ into the results, ↑ back to the field, Enter opens the first.
    await page.keyboard.press("ArrowDown");
    await expect(found.getByRole("link").first()).toBeFocused();
    await page.keyboard.press("ArrowUp");
    await expect(field).toBeFocused();
    await field.fill("CORE lib");
    await expect(page.locator("#find-status")).toHaveText("1 file");
    await page.keyboard.press("Enter");
  }
  await expect(page).toHaveURL(/\/alice\/mono\/blob\/main\/crates\/core\/src\/lib\.rs$/);
});

test("conf_git_11_a_long_folder_loads_more_on_request_within_the_budget", async ({ page }, info) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/mono/tree/main/assets");
  // The first 100, the total, and the next 100 on request.
  await expect(page.getByRole("link", { name: /icon-0099\.svg/ })).toBeVisible();
  await expect(page.getByRole("link", { name: /icon-0100\.svg/ })).toHaveCount(0);
  await expect(page.getByText("100 of 3,000 entries")).toBeVisible();
  await expectAccessible(page);
  await tapOrClick(page, page.getByRole("link", { name: "Load 100 more" }));
  await expect(page.getByRole("link", { name: /icon-0199\.svg/ })).toBeVisible();
  await expect(page.getByText("200 of 3,000 entries")).toBeVisible();
  // One measurement is enough; the budget holds for the server.
  if (info.project.name !== "chromium-light-desktop") return;
  const budget = Number(process.env.SLATH_E2E_RENDER_BUDGET_MS ?? 300);
  const times: number[] = [];
  for (let i = 0; i < 20; i++) {
    const start = Date.now();
    const r = await page.request.get("/alice/mono/tree/main/assets");
    expect(r.status()).toBe(200);
    await r.body();
    times.push(Date.now() - start);
  }
  times.sort((a, b) => a - b);
  const p95 = times[Math.ceil(times.length * 0.95) - 1];
  console.log(`tree of 3000 files: p95 ${p95} ms (${times.join(", ")})`);
  expect(p95, `p95 ${p95} ms`).toBeLessThan(budget);
});
