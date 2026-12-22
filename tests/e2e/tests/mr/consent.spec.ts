// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// A merge request from a private fork whose opener lost access: it says that
// it stands still, and offers to go on to those who can push to the fork.
// The fixture is shared by every project, so these tests only look; agreeing
// is covered by the API tests.
import { expect, expectAccessible, listRow, OUTSIDER, signIn, tapOrClick, test, USERS } from "../../fixtures";

const TITLE = "Consent fixture";
const NOTICE = "New commits in the source aren't taken over";

test("conf_review_37_who_can_push_to_the_source_can_agree_again", async ({ page }) => {
  await signIn(page, USERS.alice);
  const row = await listRow(page, "/alice/contrib/merge-requests", TITLE);
  await tapOrClick(page, row.getByRole("link", { name: TITLE }));
  await expect(page.getByRole("heading", { level: 1 })).toContainText(TITLE);
  await expect(page.locator("main")).toContainText(NOTICE);
  await expect(page.getByRole("button", { name: "Agree and take over new commits" })).toBeVisible();
  // The hidden commit is nowhere on the page or among the commits.
  await expect(page.locator("main")).not.toContainText("Hidden from the target");
  await expectAccessible(page);
});

test("conf_review_37_others_only_read_why_it_stands_still", async ({ page }) => {
  await signIn(page, OUTSIDER);
  const row = await listRow(page, "/alice/contrib/merge-requests", TITLE);
  await tapOrClick(page, row.getByRole("link", { name: TITLE }));
  await expect(page.locator("main")).toContainText(NOTICE);
  await expect(page.getByRole("button", { name: "Agree and take over new commits" })).toHaveCount(0);
  await expectAccessible(page);
});
