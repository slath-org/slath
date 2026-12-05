// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Review tiers in the protection form: one tier per line, folded away
// until opened; a line that doesn't parse names its number and keeps what
// was typed; a saved rule lists its tiers' names, marking those that
// merge without human review, and opens with them. Each browser cell uses
// a pattern of its own that matches no branch, and removes its rule again. What tiers do to merge requests is
// tested in the compat suite.
import { USERS, expect, expectAccessible, expectConfirmed, expectProblem, signIn, tapOrClick, test } from "../fixtures";

test("conf_review_20_review_tiers_are_written_one_per_line", async ({ page }, info) => {
  const pattern = `tiers/${info.project.name}-${info.repeatEachIndex}`;
  await signIn(page, USERS.alice);
  await page.goto("/alice/demo/settings/protections");
  await expect(page.getByLabel(/^One tier per line/)).toBeHidden();
  await page.getByLabel("Branch name or pattern").fill(pattern);
  await tapOrClick(page, page.locator("summary", { hasText: "Review tiers" }));
  const tiers = page.getByLabel(/^One tier per line/);
  await tiers.fill("high: changes dependencies; needs 2 approvals\ndocs: sometimes; needs 0 approvals");
  await tapOrClick(page, page.getByRole("button", { name: "Save rule" }));
  await expectProblem(page);
  await expect(page.locator("#tiers-error")).toHaveText(/^Line 2: “sometimes” isn't a clause/);
  await expect(tiers).toHaveValue("high: changes dependencies; needs 2 approvals\ndocs: sometimes; needs 0 approvals");
  await expectAccessible(page);

  await tiers.fill("high: changes dependencies; needs 2 approvals\ndocs: only docs; needs 0 approvals");
  await tapOrClick(page, page.getByRole("button", { name: "Save rule" }));
  await expectConfirmed(page);
  const row = page.getByRole("row", { name: new RegExp(pattern) });
  await expect(row).toContainText("review tiers: high, standard, docs (merges without human review)");

  // Change opens it with standard in its place.
  await tapOrClick(page, row.getByRole("link", { name: `Change rule ${pattern}` }));
  await expect(tiers).toBeVisible();
  await expect(tiers).toHaveValue("high: changes dependencies; needs 2 approvals\nstandard\ndocs: only docs; needs 0 approvals");
  await expectAccessible(page);

  await page.goto("/alice/demo/settings/protections");
  await tapOrClick(page, page.getByRole("row", { name: new RegExp(pattern) }).getByRole("button", { name: `Remove rule ${pattern}` }));
  await expect(page.getByRole("row", { name: new RegExp(pattern) })).toHaveCount(0);
});
