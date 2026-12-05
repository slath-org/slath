// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// The path classes page in repository settings lists the classes in
// effect with their descriptions, each built-in class's paths folded under a disclosure that
// opens by tap or click and with the keyboard. The protection form links
// to it from its path class field. Errors and proposals of
// .slath/paths.toml are tested in the compat suite, which can push one.
import { USERS, expect, expectAccessible, signIn, tapOrClick, test } from "../fixtures";

test("conf_review_15_the_path_classes_page_lists_the_classes_in_effect", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/demo/settings/protections");
  await tapOrClick(page, page.getByText("Stricter review for some changes"));
  await tapOrClick(page, page.getByRole("link", { name: "path class", exact: true }));
  await expect(page.getByRole("heading", { level: 1, name: "Path classes" })).toBeVisible();
  await expect(page.getByRole("link", { name: "Path classes", exact: true })).toHaveAttribute("aria-current", "page");
  const table = page.getByRole("table", { name: "Path classes in effect" });
  for (const name of ["ci", "containers", "dependencies", "instructions", "owners"]) {
    await expect(table.getByRole("row", { name: new RegExp(`^${name}\\b`) })).toBeVisible();
  }
  // A class shows the description .slath/paths.toml gives it.
  await expect(table.getByRole("row", { name: /^dependencies\b/ })).toContainText("Pin new dependencies to an exact version.");
  const ci = table.getByRole("row", { name: /^ci\b/ });
  await expect(ci.getByText(".github/workflows/**")).toBeHidden();
  await tapOrClick(page, ci.getByText("Built-in paths (4)"));
  await expect(ci.getByText(".github/workflows/**")).toBeVisible();
  // The keyboard opens another.
  const owners = table.getByRole("row", { name: /^owners\b/ });
  await owners.getByText("Built-in paths (5)").focus();
  await page.keyboard.press("Enter");
  await expect(owners.getByText("**/OWNERS.toml")).toBeVisible();
  await expectAccessible(page);
});
