// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// The settings of CI. The e2e server registers the runner "build-1" for
// alice/ci.
import { expect, expectAccessible, signIn, tapOrClick, test, USERS } from "../fixtures";

test("conf_ci_03_a_runner_is_set_up_with_one_command", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/ci/settings/ci");
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("CI");
  const row = page.locator(".item-row", { hasText: "build-1" });
  await tapOrClick(page, row.locator("summary"));
  await expect(row.getByRole("button", { name: "Stop giving it jobs" })).toBeVisible();
  await expectAccessible(page);
  await page.keyboard.press("Escape");

  await tapOrClick(page, page.getByRole("button", { name: "Add a runner" }));
  const command = page.getByRole("region", { name: "Command to register a runner" });
  await expect(command).toContainText(/slath-runner register http\S+ --token slath_reg_/);
  await expect(page.getByRole("button", { name: "Copy command" })).toBeVisible();
  await expectAccessible(page);

  // It's shown only once.
  await page.goto("/alice/ci/settings/ci");
  await expect(page.getByRole("button", { name: "Add a runner" })).toBeVisible();
  await expect(command).toHaveCount(0);
});
