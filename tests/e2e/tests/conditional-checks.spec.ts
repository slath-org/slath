// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Required checks for one part of a repository: the protection form takes
// them after "when", refuses a name that's neither a project nor a path
// class, and lists a saved rule as written; the merge box folds the checks
// that don't apply into one row that opens to say why. alice/mono's main
// requires ci/engine and ci/web, one per project, and !1 touches only
// engine. Each browser cell uses a pattern of its own that matches no
// branch, and removes its rule again. What the entries decide is tested
// in the compat suite.
import { USERS, expect, expectAccessible, expectConfirmed, expectProblem, signIn, tapOrClick, test } from "../fixtures";

test("conf_review_28_checks_for_one_part_are_written_after_when", async ({ page }, info) => {
  const pattern = `when/${info.project.name}-${info.repeatEachIndex}`;
  await signIn(page, USERS.alice);
  await page.goto("/alice/mono/settings/protections");
  await page.getByLabel("Branch name or pattern").fill(pattern);
  const checks = page.getByLabel(/Required status checks/);
  await checks.fill("ci/web when web, nosuch");
  await tapOrClick(page, page.getByRole("button", { name: "Save rule" }));
  await expectProblem(page);
  await expect(page.locator("#required_checks-error")).toHaveText(
    "nosuch is neither a project nor a path class on the default branch; for a directory, write nosuch/**.",
  );
  await expect(checks).toHaveValue("ci/web when web, nosuch");
  await expectAccessible(page);

  await checks.fill("ci/web by alice when web, docs/**\nci/all");
  await tapOrClick(page, page.getByRole("button", { name: "Save rule" }));
  await expectConfirmed(page);
  const row = page.getByRole("row", { name: new RegExp(pattern) });
  await expect(row).toContainText("ci/web by alice when web, docs/**; ci/all");
  await tapOrClick(page, row.getByRole("link", { name: `Change rule ${pattern}` }));
  await expect(checks).toHaveValue("ci/web by alice when web, docs/**\nci/all");

  await page.goto("/alice/mono/settings/protections");
  await tapOrClick(page, page.getByRole("row", { name: new RegExp(pattern) }).getByRole("button", { name: `Remove rule ${pattern}` }));
  await expect(page.getByRole("row", { name: new RegExp(pattern) })).toHaveCount(0);
});

test("conf_review_28_the_merge_box_folds_checks_that_dont_apply", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/mono/merge-requests/1");
  const card = page.locator(".readiness").first();
  await expect(card.locator(".requirement", { hasText: "ci/engine: no status yet." })).toBeVisible();
  const skipped = card.getByText("Not required here: ci/web");
  await expect(skipped).toBeVisible();
  await expect(card.getByText("ci/web: not required, as nothing in web changed.")).toBeHidden();
  await tapOrClick(page, skipped);
  await expect(card.getByText("ci/web: not required, as nothing in web changed.")).toBeVisible();
  await expectAccessible(page);
});
