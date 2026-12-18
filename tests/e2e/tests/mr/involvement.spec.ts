// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// AI involvement in the details column, in every cell with axe: what
// Slath saw (the agent fixture's bot pushes and context record) apart
// from what is claimed, and the disclosure form. Every project saves the
// same disclosure on the shared fixture, so the end state doesn't depend
// on their order.
import { expect, expectAccessible, listRow, signIn, tapOrClick, test, USERS } from "../../fixtures";

test("conf_agent_20_the_details_column_keeps_observed_and_claimed_apart", async ({ page }) => {
  await signIn(page, USERS.alice);
  const row = await listRow(page, "/alice/demo/merge-requests", "Agent fixture");
  await tapOrClick(page, row.getByRole("link", { name: "Agent fixture" }));
  const side = page.getByRole("region", { name: "AI involvement", exact: true });
  await expect(side).toContainText("Seen by Slath");
  await expect(side).toContainText("Observed");
  await expect(side).toContainText(/Pushed by\s*e2e-agent/);
  await expect(side).toContainText("(3 of 3 commits)");
  await expect(side).toContainText("1 context record");
  await expectAccessible(page);

  await tapOrClick(page, side.getByRole("link", { name: /^(Disclose AI involvement|Change the disclosure)$/ }));
  await expect(page.getByRole("heading", { level: 1 })).toHaveText(/^AI involvement in !\d+$/);
  await tapOrClick(page, page.getByRole("group", { name: "Code" }).getByLabel("Generated"));
  await tapOrClick(page, page.getByRole("group", { name: "Tests" }).getByLabel("Assisted"));
  await page.getByLabel("Tools (optional)").fill("Fixture tool");
  await expectAccessible(page);
  await tapOrClick(page, page.getByRole("button", { name: "Save" }));

  await expect(page.getByText("The disclosure is saved.")).toBeVisible();
  const after = page.getByRole("region", { name: "AI involvement", exact: true });
  await expect(after).toContainText("Code generated, tests assisted · Fixture tool");
  await expect(after).toContainText("Author's claim");
  await expect(after.getByRole("link", { name: "Change the disclosure" })).toBeVisible();
  await expectAccessible(page);
});
