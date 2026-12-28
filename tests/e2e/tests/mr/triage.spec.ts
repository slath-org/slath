// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Merge requests from outside: one waits in triage until a member accepts it
// or closes it with a reason. alice/open-door has a branch for each project
// in the fork of e2e-passerby, so the projects don't meet.
import { type Page } from "@playwright/test";
import { expect, expectAccessible, expectFitsNarrow, signIn, tapOrClick, test, USERS } from "../../fixtures";

const PASSERBY = { name: "e2e-passerby", password: USERS.alice.password };
const REPO = "/alice/open-door";

/** They open a merge request from the project's branch. */
async function propose(page: Page): Promise<string> {
  const branch = `for-${test.info().project.name}`;
  await signIn(page, PASSERBY);
  await page.goto(`${REPO}/compare?source_repo=e2e-passerby/open-door&source=${branch}&target=main`);
  await page.getByLabel("Title").fill(`An idea (${test.info().project.name})`);
  await tapOrClick(page, page.getByRole("button", { name: "Create merge request" }));
  await expect(page).toHaveURL(/\/merge-requests\/[0-9]+$/);
  return new URL(page.url()).pathname;
}

test("conf_review_22_a_member_decides_about_one_from_outside", async ({ page }) => {
  const path = await propose(page);
  const card = page.locator("#readiness");
  await expect(card).toContainText("In triage");
  await expect(card).toContainText("a member looks at it first");
  await expect(page.getByRole("button", { name: "Accept" })).toHaveCount(0);
  await expectAccessible(page);

  // Not in the list, but behind its own button, which says how many wait.
  await page.context().clearCookies();
  await signIn(page, USERS.alice);
  const title = `An idea (${test.info().project.name})`;
  await page.goto(`${REPO}/merge-requests`);
  await expect(page.getByRole("link", { name: title, exact: true })).toHaveCount(0);
  await tapOrClick(page, page.getByRole("link", { name: /^Triage/ }));
  const row = page.getByRole("listitem").filter({ has: page.getByRole("link", { name: title, exact: true }) });
  await expect(row).toContainText("No description");
  await expect(row).toContainText(/First one here|earlier ones? landed/);
  await expectAccessible(page);
  await expectFitsNarrow(page);

  // Closing says why, in one step.
  await tapOrClick(page, row.getByRole("link", { name: title, exact: true }));
  await expect(page).toHaveURL(new RegExp(`${path}$`));
  const choices = page.locator("summary", { hasText: "Other choices" });
  await tapOrClick(page, choices);
  await expectAccessible(page);
  await tapOrClick(page, page.getByRole("button", { name: "Close: not planned" }));
  await expect(page.locator(".timeline")).toContainText("closed this: not planned");

  // It comes back into triage, and then alice accepts it.
  await tapOrClick(page, page.getByRole("button", { name: /^Reopen/ }).first());
  await expect(card).toContainText("In triage");
  await tapOrClick(page, page.getByRole("button", { name: "Accept", exact: true }));
  await expect(page.locator(".timeline")).toContainText("accepted this");
  await expect(card).not.toContainText("In triage");
  await expectAccessible(page);

  // Out of the way for the next run.
  await tapOrClick(page, page.getByRole("button", { name: /^Close/ }).first());
  await expect(page.locator(".state-label").first()).toHaveText("Closed");
});

test("conf_review_22_trusted_contributors_have_a_page", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto(`${REPO}/settings/general`);
  const question = page.getByRole("group", { name: "Merge requests from outside" });
  await expect(question.getByLabel("A member looks at them first")).toBeChecked();
  await expectAccessible(page);
  await expectFitsNarrow(page);
  await tapOrClick(page, page.getByRole("link", { name: "trusted contributors" }));
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Trusted contributors");
  const add = page.getByRole("button", { name: "Add", exact: true });
  await page.getByLabel("Username").fill("nobody-at-all");
  await tapOrClick(page, add);
  await expect(page.getByLabel("Username")).toHaveAttribute("aria-invalid", "true");
  await expectAccessible(page);
  await page.getByLabel("Username").fill("e2e-rhea");
  await tapOrClick(page, add);
  const row = page.getByRole("row").filter({ hasText: "e2e-rhea" });
  await expect(row).toContainText("by alice");
  await expectAccessible(page);
  await expectFitsNarrow(page);
});
