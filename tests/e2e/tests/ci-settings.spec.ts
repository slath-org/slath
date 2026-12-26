// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// The settings of CI. The e2e server registers the runner "build-1" for
// alice/ci. Each project uses names of its own and deletes what it sets.
import { expect, expectAccessible, expectConfirmed, signIn, tapOrClick, test, USERS } from "../fixtures";

test("conf_ci_03_a_runner_is_set_up_with_one_command", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/ci/settings/ci");
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("CI");
  await expect(page.getByRole("progressbar", { name: "Caches: 2.4 GiB of 5.0 GiB" })).toBeVisible();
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

test("conf_ci_03_a_secret_is_set_and_never_shown", async ({ page }, info) => {
  const name = `E2E_${info.project.name.replaceAll("-", "_").toUpperCase()}`;
  await signIn(page, USERS.alice);
  await page.goto("/alice/ci/settings/ci");
  await tapOrClick(page, page.getByText("Set a secret"));
  const form = page.getByRole("form", { name: "Set a secret" });
  await form.getByLabel("Name").fill("not a name");
  await form.getByLabel("Value").fill("correct horse");
  await tapOrClick(page, form.getByRole("button", { name: "Save secret" }));
  await expect(form.getByLabel("Name")).toHaveAttribute("aria-invalid", "true");
  await expect(form.getByLabel("Name")).toHaveValue("not a name");
  await expect(form.getByLabel("Value")).toHaveValue("");
  await expectAccessible(page);

  // What went wrong is shown right away, without opening the form again.
  await form.getByLabel("Name").fill(name);
  await form.getByLabel("Value").fill("correct horse");
  await tapOrClick(page, form.getByRole("button", { name: "Save secret" }));
  await expectConfirmed(page);
  const row = page.locator(".item-row", { hasText: name });
  await expect(row).toBeVisible();
  await expect(page.getByText("correct horse")).toHaveCount(0);
  await tapOrClick(page, page.getByRole("button", { name: `Delete ${name}`, exact: true }));
  await expectConfirmed(page);
  await expect(row).toHaveCount(0);
});
