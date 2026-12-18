// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Who answers for a merge request, in every cell with axe: an
// organization bot's merge request that nobody answers for yet, and
// handing over a bot's merge request from More actions. Both fixtures are
// shared by every project, so these tests only look; taking, accepting,
// and declining are covered by the API tests.
import { expect, expectAccessible, listRow, signIn, tapOrClick, test, USERS } from "../../fixtures";

test("conf_review_21_nobody_answers_for_an_org_bots_merge_request_yet", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/demo/merge-requests");
  // An organization's bot is marked as a bot, as a person's is.
  const row = page.locator(".item-row").filter({ hasText: "Org bot fixture" });
  await expect(row.locator(".item-meta .badge", { hasText: "Bot" })).toBeVisible();
  await tapOrClick(page, page.getByRole("link", { name: "Org bot fixture" }));
  const card = page.locator(".readiness").first();
  await expect(card.getByRole("heading", { name: "Nobody accountable" })).toBeVisible();
  await expect(card).toContainText("No one is accountable for it.");
  await expect(card.getByRole("button", { name: "Take responsibility" })).toBeVisible();
  // The details column says so once; the merge box has the action.
  const side = page.getByRole("region", { name: "Accountable", exact: true });
  await expect(side).toContainText("Nobody yet.");
  await expect(side.getByRole("button")).toHaveCount(0);
  await expectAccessible(page);
});

test("conf_review_21_the_accountable_person_hands_over_from_more_actions", async ({ page }) => {
  await signIn(page, USERS.alice);
  const row = await listRow(page, "/alice/demo/merge-requests", "Agent fixture");
  await tapOrClick(page, row.getByRole("link", { name: "Agent fixture" }));
  // alice owns the bot, so she answers for it.
  const side = page.getByRole("region", { name: "Accountable", exact: true });
  await expect(side).toContainText("alice");
  await expect(side).toContainText("(owns the bot)");
  const more = page.locator("details.menu").filter({ has: page.locator("summary", { hasText: "More actions" }) });
  await tapOrClick(page, more.locator("summary"));
  await tapOrClick(page, more.getByRole("link", { name: "Hand over responsibility" }));
  await expect(page.getByRole("heading", { level: 1 })).toHaveText(/^Hand over !\d+$/);
  await expectAccessible(page);

  // Only a person with write access can take it over.
  await page.getByLabel("Who takes over").fill("nobody-here");
  await tapOrClick(page, page.getByRole("button", { name: "Offer" }));
  await expect(page.getByText("nobody-here isn't a person with write access to this repository.").first()).toBeVisible();
  await expect(page.getByLabel("Who takes over")).toHaveValue("nobody-here");
  await expectAccessible(page);
  await tapOrClick(page, page.getByRole("link", { name: "Cancel" }));
  await expect(page.getByRole("heading", { level: 1 })).toContainText("Agent fixture");
});

test("conf_review_21_a_persons_own_merge_request_reads_as_before", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/demo/merge-requests");
  await tapOrClick(page, page.getByRole("link", { name: "Facts fixture" }));
  await expect(page.getByRole("region", { name: "Accountable", exact: true })).toHaveCount(0);
  await expect(page.locator(".readiness").first()).not.toContainText("accountable");
});
