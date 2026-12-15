// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Tag rules under Settings → Tags: a saved rule shows who may create and
// who may move or delete matching tags as role ladders, opens in the form
// to change it, and a save that fails keeps what was entered. Each
// browser cell uses a pattern of its own and removes its rule again.
import { USERS, expect, expectAccessible, expectConfirmed, expectProblem, signIn, tapOrClick, test } from "../fixtures";

test("a tag rule is saved, shown as role ladders, changed, and removed", async ({ page }, info) => {
  const pattern = `rel-${info.project.name}-${info.repeatEachIndex}@*`;
  await signIn(page, USERS.alice);
  await page.goto("/alice/demo/settings/tags");
  await expect(page.getByRole("heading", { name: "Add a rule" })).toBeVisible();
  await page.getByLabel("Tag name or pattern").fill(pattern);
  await page.getByLabel("Who may create matching tags").selectOption("admin");
  await page.getByLabel("Who may move or delete them").selectOption("nobody");
  await tapOrClick(page, page.getByRole("button", { name: "Save rule" }));
  await expectConfirmed(page);

  const row = page.getByRole("row", { name: new RegExp(pattern.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")) });
  await expect(row.getByRole("cell").nth(1)).toContainText("Admins");
  await expect(row.getByRole("cell").nth(2)).toContainText("Nobody");
  await expectAccessible(page);

  await tapOrClick(page, row.getByRole("link", { name: `Change rule ${pattern}` }));
  await expect(page.getByRole("heading", { name: `Change the rule for ${pattern}` })).toBeVisible();
  await expect(page.getByLabel("Who may create matching tags")).toHaveValue("admin");
  await expect(page.getByLabel("Who may move or delete them")).toHaveValue("nobody");
  await page.getByLabel("Who may move or delete them").selectOption("admin");
  await tapOrClick(page, page.getByRole("button", { name: "Save rule" }));
  await expectConfirmed(page);
  await expect(row.getByRole("cell").nth(2)).toContainText("Admins");

  await tapOrClick(page, row.getByRole("button", { name: `Remove rule ${pattern}` }));
  await expect(row).toHaveCount(0);
});

test("a tag rule that can't be saved keeps what was entered", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/demo/settings/tags");
  await page.getByLabel("Tag name or pattern").fill("bad:pattern");
  await page.getByLabel("Who may move or delete them").selectOption("admin");
  await tapOrClick(page, page.getByRole("button", { name: "Save rule" }));
  await expectProblem(page);
  await expect(page.getByRole("alert")).toContainText("Use a tag name");
  await expect(page.getByLabel("Tag name or pattern")).toHaveValue("bad:pattern");
  await expect(page.getByLabel("Who may move or delete them")).toHaveValue("admin");
  await expectAccessible(page);
});
