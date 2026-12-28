// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Releases on their pages.
// The e2e server seeds alice/tool with v1.2.0 (the latest), v1.1.0
// (withdrawn), v2.0.0-rc.1 (a prerelease), and the draft v2.0.0.
import { expect, signIn, tapOrClick, test, USERS } from "../fixtures";

test("conf_release_01_the_latest_release_is_on_the_front_page", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/tool");
  await expect(page.getByText("Latest release v1.2.0")).toBeVisible();
  await tapOrClick(page, page.getByRole("link", { name: "v1.2.0" }));
  await expect(page).toHaveURL(/\/releases\/tag\/v1\.2\.0$/);
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Tool 1.2.0");
  await tapOrClick(page, page.getByRole("link", { name: "Releases", exact: true }));
  await expect(page.locator(".item-row", { hasText: "Tool 1.2.0" }).getByText("Latest")).toBeVisible();
  await tapOrClick(page, page.getByRole("link", { name: "Tool 1.1.0" }));
  await expect(page.getByText("Withdrawn: It moved photos")).toBeVisible();
  await expect(page.getByRole("link", { name: "tool-1.1.0-linux-x86_64.tar.gz" })).toHaveCount(0);
});
