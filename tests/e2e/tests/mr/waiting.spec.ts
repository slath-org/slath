// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Waiting on (REVIEW-26): the readiness card names whom a merge request
// waits on, how long in words, and a bar against the last reminder age;
// past it the chip is marked overdue. The e2e server seeds "Waiting
// fixture", waiting on e2e-rhea for 9 days and e2e-sam for 3.
import { USERS, expect, expectAccessible, signIn, tapOrClick, test } from "../../fixtures";

test("conf_review_26_the_card_shows_whom_it_waits_on", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/demo/merge-requests");
  await tapOrClick(page, page.getByRole("link", { name: "Waiting fixture" }));
  await expect(page.getByRole("heading", { level: 1 })).toContainText("Waiting fixture");
  const chips = page.getByRole("list", { name: "Waiting on" }).getByRole("listitem");
  await expect(chips).toHaveCount(2);
  // Longest first; the words carry it, the bar only repeats them.
  await expect(chips.nth(0)).toContainText("e2e-rhea");
  await expect(chips.nth(0)).toContainText("9 days");
  await expect(chips.nth(0)).toHaveClass(/wait-overdue/);
  await expect(chips.nth(1)).toContainText("e2e-sam");
  await expect(chips.nth(1)).toContainText("3 days");
  await expect(chips.nth(1)).not.toHaveClass(/wait-overdue/);
  await expect(chips.nth(1).locator("svg.wait-bar")).toHaveAttribute("aria-hidden", "true");
  // Only at the top: the merge box's copy of the card leaves it out.
  await expect(page.locator(".waiting-on")).toHaveCount(1);
  await expectAccessible(page);
  // The repository's ages, in its settings.
  await page.goto("/alice/demo/settings/general");
  await expect(page.getByLabel("Remind after (days)")).toHaveValue("2, 7");
  await expectAccessible(page);
});
