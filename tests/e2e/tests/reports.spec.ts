// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Private reports of security problems. The seed has made alice/safe, where
// `e2e-finder` has reported some.
import { expect, expectAccessible, expectFitsNarrow, signIn, tapOrClick, test, USERS } from "../fixtures";

const FINDER = { name: "e2e-finder", password: USERS.alice.password };

test("conf_issue_04_somebody_reports_a_problem_and_withdraws_it", async ({ page }) => {
  await signIn(page, FINDER);
  await page.goto("/alice/safe/issues/new");
  await tapOrClick(page, page.getByRole("link", { name: "Report it privately" }));
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Report a security problem");
  await tapOrClick(page, page.getByRole("button", { name: "Send" }));
  await expect(page.getByLabel("Title")).toHaveAccessibleDescription(/Enter a title/);
  await expectAccessible(page);

  const title = `A window is open (${test.info().project.name}, ${test.info().retry})`;
  await page.getByLabel("Title").fill(title);
  await tapOrClick(page, page.getByRole("button", { name: "Send" }));
  await expect(page).toHaveURL(/\/reports\/[0-9a-f-]{36}$/);
  await expect(page.getByRole("heading", { level: 1 })).toHaveText(title);
  // Whoever reported it can only withdraw it.
  await tapOrClick(page, page.locator("summary", { hasText: "Close" }));
  await expect(page.getByRole("button", { name: "Close as fixed" })).toHaveCount(0);
  await expect(page.getByRole("link", { name: "Publish…" })).toHaveCount(0);
  await expectAccessible(page);
  await tapOrClick(page, page.getByRole("button", { name: "Withdraw" }));
  await expect(page.getByText("withdrew this")).toBeVisible();
  await expect(page.getByRole("button", { name: "Reopen report" })).toBeVisible();
  await expectFitsNarrow(page);
});

test("conf_issue_04_a_maintainer_answers_and_sees_what_would_be_public", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/safe/issues");
  await tapOrClick(page, page.getByRole("link", { name: /^Private reports/ }));
  await expectAccessible(page);
  await expectFitsNarrow(page);
  await tapOrClick(page, page.getByRole("link", { name: "The code of the safe is in every log" }));
  const people = page.getByRole("complementary", { name: "Who sees this" });
  await expect(people.getByRole("link", { name: "e2e-helper" })).toBeVisible();
  await expect(page.getByRole("link", { name: "door.log" })).toHaveAttribute("href", /\/reports\/.*\/files\//);
  await expectAccessible(page);
  await expectFitsNarrow(page);

  await tapOrClick(page, people.getByRole("button", { name: "Add person" }));
  await expect(people.getByLabel("Show it to")).toHaveAttribute("aria-invalid", "true");
  await expect(page).toHaveURL(/\/people$/);
  await page.goBack();

  await tapOrClick(page, page.getByRole("link", { name: "Publish…" }));
  const main = page.getByRole("main");
  await expect(main).toContainText("everybody can see");
  await expect(main).toContainText("1 file: door.log");
  await expect(main).toContainText("2 comments, by alice, e2e-finder");
  await expect(main).not.toContainText("e2e-helper");
  await expectAccessible(page);
  await expectFitsNarrow(page);
  await tapOrClick(page, main.getByRole("link", { name: "Cancel" }));
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("The code of the safe is in every log");
});
