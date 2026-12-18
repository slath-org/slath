// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// The frame: the global bar is one row at every width, with the account
// menu on narrow screens; context headers.
import { USERS, expect, expectAccessible, navLink, signIn, tapOrClick, test } from "../fixtures";

test("conf_design_03_global_bar_is_one_row", async ({ page }) => {
  await signIn(page, USERS.admin);
  await page.goto("/-/design/frame");
  const bar = page.locator(".site-nav");
  const h = await bar.evaluate((el) => el.getBoundingClientRect().height);
  const row = await page.locator(".site-name").evaluate((el) => el.getBoundingClientRect().height);
  // One row: no taller than its tallest control plus the bar's padding.
  expect(h).toBeLessThan(row * 2);
  await expectAccessible(page);
});

test("conf_design_03_global_bar_is_one_row_signed_out", async ({ page }) => {
  await page.goto("/-/design/frame");
  // Search, the appearance menu, and signing in share one row.
  await expect(page.getByRole("link", { name: "Search or jump to…" })).toBeVisible();
  const bar = page.locator(".site-nav");
  const h = await bar.evaluate((el) => el.getBoundingClientRect().height);
  const row = await page.locator(".site-name").evaluate((el) => el.getBoundingClientRect().height);
  expect(h).toBeLessThan(row * 2);
  await expect(page.getByRole("link", { name: "Slath", exact: true })).toBeVisible();
});

test("conf_design_03_account_menu_holds_the_persons_places", async ({ page }) => {
  await signIn(page, USERS.admin);
  await page.goto("/-/design/frame");
  // At every width: search, review requests, notifications, and the
  // account menu, in one row.
  const nav = page.getByRole("navigation", { name: "Main" });
  for (const name of ["Search or jump to…", /^Review requests/, /^Notifications/]) {
    await expect(nav.getByRole("link", { name })).toBeVisible();
  }
  const bar = page.locator(".site-nav");
  const h = await bar.evaluate((el) => el.getBoundingClientRect().height);
  const row = await page.locator(".site-name").evaluate((el) => el.getBoundingClientRect().height);
  expect(h).toBeLessThan(row * 2);
  const menu = page.locator("details.account-menu");
  await expect(menu).toBeVisible();
  const admin = await navLink(page, "Admin");
  await expect(admin).toBeVisible();
  await expect(menu.getByRole("radio", { name: "Dark" })).toBeVisible();
  await expect(menu.getByRole("link", { name: "Settings" })).toBeVisible();
  await expect(menu.getByRole("button", { name: "Sign out" })).toBeVisible();
  await expectAccessible(page, "details.account-menu .menu-panel");
  await page.keyboard.press("Escape");
  await expect(menu).not.toHaveAttribute("open", "");
  await tapOrClick(page, await navLink(page, "Admin"));
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Users");
});

test("conf_design_03_context_header", async ({ page }) => {
  await page.goto("/-/design/frame");
  const header = page.locator(".context-header").first();
  await expect(header.getByRole("link", { name: "acme" })).toHaveAttribute("href", "/acme");
  await expect(header.locator(".badge")).toHaveText("Organization");
  await expect(header.locator(".avatar")).toHaveCount(1);
  await expectAccessible(page);
});
