// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
import { USERS, expect, expectAccessible, expectFitsNarrow, sideMenu, signIn, tapOrClick, test, navLink } from "../fixtures";

test("conf_a11y_01_admin_pages_accessible", async ({ page }) => {
  // Seven pages with an axe run each; the audit log grows during the suite.
  test.slow();
  await signIn(page, USERS.admin);
  await tapOrClick(page, await navLink(page, "Admin"));
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Users");
  for (const [link, heading] of [
    ["Users", "Users"],
    ["Organizations", "Organizations"],
    ["Bots", "Bots"],
    ["Repositories", "Repositories"],
    ["Audit log", "Audit log"],
    ["Upgrades", "Upgrades"],
    ["Health", "Health"],
  ]) {
    await tapOrClick(page, (await sideMenu(page, "Administration")).getByRole("link", { name: link, exact: true }));
    await expect(page.getByRole("heading", { level: 1 })).toHaveText(heading);
    await expectAccessible(page);
  }
});

test("the_audit_log_folds_long_details", async ({ page }) => {
  await signIn(page, USERS.admin);
  await page.goto("/-/admin/audit?action=protection.");
  const row = page.getByRole("row", { name: /protection\.set/ }).first();
  await expect(row).toContainText("pattern");
  const fact = row.getByText("required approvals", { exact: true });
  await expect(fact).toBeHidden();
  // Within the row, as a tap may scroll the page.
  const places = () =>
    row.evaluate((tr) => {
      const from = tr.getBoundingClientRect();
      return [...tr.children].map((cell) => {
        const text = document.createRange();
        text.selectNodeContents(cell);
        const { x, y } = text.getClientRects()[0];
        return `${Math.round(x - from.x)},${Math.round(y - from.y)}`;
      });
    });
  const before = await places();
  await tapOrClick(page, row.locator("summary"));
  await expect(fact).toBeVisible();
  // Nothing in the row jumps, neither down nor to the side.
  expect(await places()).toEqual(before);
  await tapOrClick(page, row.locator("summary"));
  await expect(fact).toBeHidden();
  expect(await places()).toEqual(before);
  await tapOrClick(page, row.locator("summary"));
  await expectAccessible(page);
  await expectFitsNarrow(page);
});

test("admin_pages_are_not_found_for_other_users", async ({ page }) => {
  await signIn(page, USERS.alice);
  await expect(page.getByRole("navigation", { name: "Main" }).getByRole("link", { name: "Admin", exact: true })).toHaveCount(0);
  const r = await page.goto("/-/admin/users");
  expect(r?.status()).toBe(404);
});
