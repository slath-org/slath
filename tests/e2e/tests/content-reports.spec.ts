// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Reporting content to the administrators. Strangers can make accounts on
// the browser tests' server, so the entries show.
import { expect, expectAccessible, expectFitsNarrow, signIn, tapOrClick, test, USERS } from "../fixtures";

const FINDER = { name: "e2e-finder", password: USERS.alice.password };

test("conf_auth_08_content_is_reported_and_resolved", async ({ page }) => {
  const title = `Watches (${test.info().project.name}, ${test.info().retry})`;
  await signIn(page, FINDER);
  await page.goto("/alice/safe/issues/new");
  await page.getByLabel("Title").fill(title);
  await page.getByRole("textbox", { name: "Description" }).fill("Cheap ones!");
  await tapOrClick(page, page.getByRole("button", { name: "Open issue" }));
  await expect(page).toHaveURL(/\/issues\/[0-9]+$/);
  // One doesn't report oneself.
  await expect(page.getByRole("link", { name: "Report issue" })).toHaveCount(0);

  await page.context().clearCookies();
  await signIn(page, USERS.alice);
  await page.goto("/alice/safe/issues");
  await tapOrClick(page, page.getByRole("link", { name: title }));
  await tapOrClick(page, page.getByRole("link", { name: "Report issue" }));
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Report an issue");
  await expect(page.getByRole("group", { name: "Text" })).toHaveText("Cheap ones!");
  const send = page.getByRole("button", { name: "Send" });
  await tapOrClick(page, send);
  await expect(page.getByText("Choose what's wrong with it.").first()).toBeVisible();
  await expectAccessible(page);
  await tapOrClick(page, page.getByText("Spam", { exact: true }));
  await page.getByLabel("Details").fill("Again and again");
  await tapOrClick(page, send);
  await expect(page.getByRole("status").filter({ hasText: "Report sent." })).toBeVisible();
  await expectAccessible(page);

  await page.context().clearCookies();
  await signIn(page, USERS.admin);
  await page.goto("/-/admin/reported");
  const thing = page.getByRole("article", { name: title });
  await expect(thing).toContainText("Cheap ones!");
  await expect(thing).toContainText("Again and again");
  await expectAccessible(page);
  await expectFitsNarrow(page);
  await thing.getByLabel("What you did").fill("Told them to stop");
  await tapOrClick(page, thing.getByRole("button", { name: /^Resolve/ }));
  await expect(page.getByRole("status").filter({ hasText: "Report resolved." })).toBeVisible();
  await expect(thing).toHaveCount(0);
  await tapOrClick(page, page.getByRole("link", { name: "Resolved" }));
  await expect(thing).toContainText("by sysadmin");
});

test("conf_auth_08_an_account_and_a_repository_have_the_entry", async ({ page }) => {
  await signIn(page, FINDER);
  await page.goto("/e2e-loud");
  await tapOrClick(page, page.locator("summary", { hasText: "More actions" }));
  await expectAccessible(page);
  await tapOrClick(page, page.getByRole("link", { name: "Report to administrators…" }));
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Report an account");
  await page.goto("/alice/safe");
  await tapOrClick(page, page.getByRole("link", { name: "Report repository" }));
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Report a repository");
  await expectAccessible(page);
});

test("conf_auth_08_an_account_is_hidden_and_shown_again", async ({ page }) => {
  const name = `ad-${test.info().project.name.replace(/[^a-z0-9]/g, "")}-${Date.now().toString(36)}`.slice(0, 39);
  await signIn(page, USERS.admin);
  await page.goto("/-/admin/users");
  await page.getByLabel("Username").fill(name);
  await tapOrClick(page, page.getByRole("button", { name: "Create user" }));
  const password = await page.locator("#new-password").inputValue();
  await page.context().clearCookies();
  await signIn(page, { name, password });
  await page.goto("/alice/safe/issues/new");
  await page.getByLabel("Title").fill("Pans and pots");
  await page.getByRole("textbox", { name: "Description" }).fill("Half the price");
  await tapOrClick(page, page.getByRole("button", { name: "Open issue" }));
  await expect(page).toHaveURL(/\/issues\/[0-9]+$/);
  const issue = page.url();

  await page.context().clearCookies();
  await signIn(page, USERS.admin);
  const menu = page.locator("summary", { hasText: `More actions ${name}` });
  const row = page.getByRole("row").filter({ has: menu });
  const act = async (item: string) => {
    await page.goto("/-/admin/users");
    await tapOrClick(page, menu);
    await expectAccessible(page, "details[open] .menu-panel");
    // The table doesn't cut it off, whichever row it belongs to.
    const cut = await page.locator(".table-wrap").evaluate((el) => el.scrollHeight - el.clientHeight);
    expect(cut).toBeLessThanOrEqual(0);
    await tapOrClick(page, row.getByRole("button", { name: item }));
  };
  await act("Suspend and hide everything they wrote");
  await expect(page.getByRole("status").filter({ hasText: "what it wrote is hidden" })).toBeVisible();
  await expect(row).toContainText("Suspended and hidden");
  await page.goto(issue);
  await expect(page.getByRole("heading", { level: 1 })).toContainText("Hidden by an administrator");
  await expect(page.getByText("Half the price")).toHaveCount(0);

  await act("Show what they wrote");
  await expect(page.getByRole("status").filter({ hasText: "shown again" })).toBeVisible();
  await expect(row).toContainText("Suspended");
  await page.goto(issue);
  await expect(page.getByRole("heading", { level: 1 })).toContainText("Pans and pots");
  await expect(page.getByText("Half the price")).toBeVisible();
});
