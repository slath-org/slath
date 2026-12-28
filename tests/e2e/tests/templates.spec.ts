// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Issues and merge requests that start from templates. The seed has made
// alice/helpdesk with two templates that work, one that doesn't, two links,
// and a branch `topic`.
import { expect, expectAccessible, expectFitsNarrow, signIn, tapOrClick, test, USERS } from "../fixtures";

test("conf_issue_03_an_issue_starts_from_a_template", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/helpdesk/issues");
  await tapOrClick(page, page.getByRole("link", { name: "New issue" }));
  const main = page.getByRole("main");
  await expect(main.locator(".item-title")).toHaveText([
    "Something doesn't work",
    "Idea",
    "Blank issue",
    "Report a security problem",
    /^Chat with others/,
  ]);
  // Alice can push, so the page says what's wrong with the third one.
  await expect(main.getByRole("link", { name: ".slath/issue_templates/3-question.md:2" })).toBeVisible();
  await expectAccessible(page);
  await expectFitsNarrow(page);

  await tapOrClick(page, main.getByRole("link", { name: "Something doesn't work" }));
  await expect(page.getByLabel("Title")).toHaveValue("[Bug] ");
  await expect(page.locator("textarea[name=body]")).toHaveValue(/^\*\*What happened\?\*\*/);
  await expect(main.getByText("needs triage")).toBeVisible();
  await expectAccessible(page);
  await expectFitsNarrow(page);
  await page.getByLabel("Title").fill("[Bug] The door is locked");
  await tapOrClick(page, page.getByRole("button", { name: "Open issue" }));
  await expect(page.getByRole("heading", { level: 1 })).toContainText("[Bug] The door is locked");
  const details = page.getByRole("complementary", { name: "Issue details" });
  await expect(details.getByRole("link", { name: "needs triage" })).toBeVisible();
  await expect(details.getByRole("link", { name: "alice" })).toBeVisible();
});

test("conf_issue_03_a_merge_request_starts_from_the_template", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/helpdesk/compare?source=topic");
  await expect(page.locator("textarea[name=description]")).toHaveValue(/^\*\*Why\?\*\*/);
  await expectAccessible(page);
});
