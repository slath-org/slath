// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Blocked accounts. The seed has blocked `e2e-spam` and `e2e-loud` for alice.
import { expect, expectAccessible, expectFitsNarrow, signIn, tapOrClick, test, USERS } from "../fixtures";
import { openPage } from "./pages";

test("conf_auth_08_an_account_is_blocked_from_its_page", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/e2e-outsider");
  await tapOrClick(page, page.locator("summary", { hasText: "More actions" }));
  await expectAccessible(page);
  await tapOrClick(page, page.getByRole("link", { name: "Block…" }));
  await expect(page).toHaveURL(/\/-\/settings\/blocked\?name=e2e-outsider$/);
  await expect(page.getByLabel("Username")).toHaveValue("e2e-outsider");
  await expect(page.getByRole("row", { name: /e2e-spam/ })).toContainText("Copies the same advertisement");

  await page.goto("/e2e-spam");
  await expect(page.getByRole("main")).toContainText("You have blocked this account.");
  // It can still be reported, but not be blocked a second time.
  await tapOrClick(page, page.locator("summary", { hasText: "More actions" }));
  await expect(page.getByRole("link", { name: "Report to administrators…" })).toBeVisible();
  await expect(page.getByRole("link", { name: "Block…" })).toHaveCount(0);
  await expectAccessible(page);
});

test("conf_auth_08_an_organization_blocks_and_unblocks", async ({ page }) => {
  await openPage(page, "org:/-/blocked", "blocks");
  await expect(page.getByText("Nobody is blocked.")).toBeVisible();
  const block = page.getByRole("button", { name: "Block", exact: true });
  await tapOrClick(page, block);
  await expect(page.getByLabel("Username")).toHaveAttribute("aria-invalid", "true");
  await expectAccessible(page);

  await page.getByLabel("Username").fill("e2e-outsider");
  await page.getByLabel("Note").fill("Off topic, again and again");
  await tapOrClick(page, block);
  await expect(page.getByRole("status").filter({ hasText: "Account blocked." })).toBeVisible();
  const row = page.getByRole("row", { name: /e2e-outsider/ });
  await expect(row).toContainText("Off topic, again and again");
  await expect(row).toContainText("by alice");
  await expectAccessible(page);
  await expectFitsNarrow(page);
  await tapOrClick(page, page.getByRole("button", { name: "Unblock e2e-outsider" }));
  await expect(page.getByText("Nobody is blocked.")).toBeVisible();
});
