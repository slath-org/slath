// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Review after landing: from the view of the list to the merge request, a
// revert, and the review, by taps or clicks, in every browser cell. The e2e
// server seeds alice/handbook, where a merge request for each project has
// landed without a review, one more some weeks ago, and one that was undone.
import { USERS, expect, expectAccessible, expectConfirmed, expectProblem, signIn, tapOrClick, test } from "../../fixtures";

const OPEN_MENU = "details.menu[open]";

test("conf_review_23_what_landed_without_a_review_is_found_reverted_and_reviewed", async ({ page }, info) => {
  const title = `Explain the holidays for ${info.project.name}`;
  await signIn(page, USERS.alice);
  await page.goto("/alice/handbook/merge-requests");
  await tapOrClick(page, page.locator("summary", { hasText: "View:" }));
  const view = page.getByRole("list", { name: "View" }).getByRole("link", { name: /^Review after landing/ });
  await expect(view).toHaveText(/\d+$/);
  await expectAccessible(page, OPEN_MENU);
  await tapOrClick(page, view);
  await expect(page).toHaveURL(/state=all.*view=after-landing/);
  const how = "Landed without another person’s review (tier docs)";
  const row = page.locator(".item-row", { hasText: title });
  await expect(row).toContainText(how);
  await expectAccessible(page);

  await tapOrClick(page, row.getByRole("link", { name: title }));
  const notice = page.getByRole("note").filter({ hasText: how });
  await expect(notice.getByRole("link", { name: "Open an issue" })).toBeVisible();
  await expectAccessible(page);
  const landed = page.url();
  await tapOrClick(page, notice.getByRole("button", { name: "Revert" }));
  await expect(page.getByRole("heading", { level: 1 })).toContainText(`Revert: ${title}`);

  await page.goto(landed);
  await tapOrClick(page, notice.getByRole("button", { name: "Mark as reviewed" }));
  await expectConfirmed(page);
  await expect(notice).toHaveCount(0);
  await expect(page.getByText("reviewed this after it landed (0 of 1 files viewed)")).toBeVisible();
  await expectAccessible(page);
});

test("conf_review_34_the_rules_of_a_branch_show_how_its_tiers_turned_out", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/handbook/settings/protections");
  const bars = page.getByRole("region", { name: "After landing" });
  await expect(bars.getByRole("term")).toHaveText(["docs"]);
  for (const words of ["1 held", "1 reverted", /^\d+ too recent to say$/]) {
    await expect(bars.getByText(words)).toBeVisible();
  }
  await expectAccessible(page);

  await page.goto("/alice/handbook/merge-requests?state=all");
  await tapOrClick(page, page.getByRole("link", { name: "Explain the holidays for interns" }));
  await expect(page.getByText(/reverted this in [0-9a-f]{10}/)).toBeVisible();
  await expect(page.getByRole("button", { name: "Mark as reviewed" })).toHaveCount(0);
  await expectAccessible(page);
});

test("conf_review_34_what_proposes_a_tier_needs_tiers", async ({ page }, info) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/handbook/settings/protections");
  await page.getByLabel("Branch name or pattern").fill(`proposed/${info.project.name}`);
  await tapOrClick(page, page.locator("summary", { hasText: "Review tiers" }));
  const check = page.getByLabel(/^Check that proposes a tier/);
  await check.fill("risk by alice");
  await tapOrClick(page, page.getByRole("button", { name: "Save rule" }));
  await expectProblem(page);
  await expect(page.locator("#proposed_tier-error")).toHaveText("Add review tiers first: the check proposes one of them.");
  await expect(check).toHaveValue("risk by alice");
  await expectAccessible(page);
});
