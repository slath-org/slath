// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// The settings of CI. The e2e server registers the runner "build-1" for
// alice/ci. Each project uses names of its own and deletes what it sets.
import { expect, expectAccessible, expectConfirmed, signIn, tapOrClick, test, USERS } from "../fixtures";
import { openPage } from "./pages";

test("conf_ci_22_the_page_of_a_runner_says_what_it_does", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/ci/settings/ci");
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("CI");
  await expect(page.getByRole("progressbar", { name: "Caches: 2.4 GiB of 5.0 GiB" })).toBeVisible();
  await expect(page.getByText(/^The \d+ jobs of the last 24 hours waited/)).toBeVisible();
  await expect(page.locator(".wait-graph-wait").first()).toBeVisible();
  const row = page.locator(".item-row", { hasText: "build-1" });
  await expect(row.getByRole("img", { name: /^\d of 4 places in use$/ })).toBeVisible();
  await expectAccessible(page);

  await tapOrClick(page, row.getByRole("link", { name: "build-1" }));
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("build-1");
  await expect(page.locator(".lanes rect").first()).toBeVisible();
  await expect(page.getByText("Little disk space is left")).toBeVisible();
  await expect(page.getByText("2 other checks passed")).toBeVisible();
  await expect(page.getByText("Podman 6.2.0, without root's rights")).toBeVisible();
  await expect(page.getByRole("button", { name: "Stop giving it jobs" })).toBeVisible();
  await expectAccessible(page);
  await tapOrClick(page, page.locator(".item-list").getByRole("link").first());
  await expect(page).toHaveURL(/\/alice\/ci\/runs\/\d+\/jobs\//);
});

test("conf_ci_03_a_runner_is_set_up_with_one_command", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/ci/settings/ci");
  await tapOrClick(page, page.getByRole("button", { name: "Add a runner" }));
  const command = page.getByRole("region", { name: "Command to register a runner" });
  await expect(command).toContainText(/slath-runner register http\S+ --token slath_reg_/);
  await expect(page.getByRole("button", { name: "Copy command" })).toBeVisible();
  await expectAccessible(page);

  // It's shown only once.
  await page.goto("/alice/ci/settings/ci");
  await expect(page.getByRole("button", { name: "Add a runner" })).toBeVisible();
  await expect(command).toHaveCount(0);
});

test("conf_ci_03_a_secret_is_set_and_never_shown", async ({ page }, info) => {
  const name = `E2E_${info.project.name.replaceAll("-", "_").toUpperCase()}`;
  await signIn(page, USERS.alice);
  await page.goto("/alice/ci/settings/ci");
  await tapOrClick(page, page.getByText("Set a secret"));
  const form = page.getByRole("form", { name: "Set a secret" });
  await form.getByLabel("Name").fill("not a name");
  await form.getByLabel("Value").fill("correct horse");
  await tapOrClick(page, form.getByRole("button", { name: "Save secret" }));
  await expect(form.getByLabel("Name")).toHaveAttribute("aria-invalid", "true");
  await expect(form.getByLabel("Name")).toHaveValue("not a name");
  await expect(form.getByRole("radio")).toHaveCount(0);
  await expect(form.getByLabel("Value")).toHaveValue("");
  await expectAccessible(page);

  // What went wrong is shown right away, without opening the form again.
  await form.getByLabel("Name").fill(name);
  await form.getByLabel("Value").fill("correct horse");
  await tapOrClick(page, form.getByRole("button", { name: "Save secret" }));
  await expectConfirmed(page);
  const row = page.locator(".item-row", { hasText: name });
  await expect(row).toBeVisible();
  await expect(page.getByText("correct horse")).toHaveCount(0);
  await tapOrClick(page, page.getByRole("button", { name: `Delete ${name}`, exact: true }));
  await expectConfirmed(page);
  await expect(row).toHaveCount(0);
});

test("conf_ci_26_an_organization_chooses_who_gets_a_secret", async ({ page }) => {
  await openPage(page, "org:/-/ci", "secret-repos");
  const settings = page.url();
  const org = new URL(settings).pathname.split("/")[1];
  for (const name of ["api", "docs", "site"]) {
    await page.goto(`/-/new?namespace=${org}`);
    await page.getByLabel("Name", { exact: true }).fill(name);
    await tapOrClick(page, page.getByRole("button", { name: "Create repository" }));
    await expect(page).toHaveURL(new RegExp(`/${org}/${name}`));
  }
  await page.goto(settings);
  await tapOrClick(page, page.getByText("Set a secret"));
  const form = page.getByRole("form", { name: "Set a secret" });
  await form.getByLabel("Name").fill("DEPLOY_KEY");
  await form.getByLabel("Value").fill("correct horse");
  // The narrow choice is the one it starts with, and nobody is chosen yet.
  await expect(form.getByRole("radio", { name: "Chosen repositories" })).toBeChecked();
  await tapOrClick(page, form.getByRole("button", { name: "Save secret" }));
  await expect(form.getByText("Choose which repositories get it.")).toBeVisible();
  await expect(form.getByRole("checkbox", { checked: true })).toHaveCount(0);
  await expectAccessible(page);

  await form.getByLabel("Value").fill("correct horse");
  await tapOrClick(page, form.getByRole("checkbox", { name: "docs" }));
  await tapOrClick(page, form.getByRole("button", { name: "Save secret" }));
  await expectConfirmed(page);
  const row = page.locator(".item-row", { hasText: "DEPLOY_KEY" });
  await expect(row).toContainText("1 repository");

  // The choice changes without the value, which nobody can look up.
  await tapOrClick(page, row.getByRole("link", { name: "DEPLOY_KEY" }));
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("DEPLOY_KEY");
  await expect(page.getByRole("checkbox", { name: "docs" })).toBeChecked();
  await tapOrClick(page, page.getByRole("checkbox", { name: "api" }));
  await expectAccessible(page);
  await tapOrClick(page, page.getByRole("button", { name: "Save secret" }));
  await expectConfirmed(page);
  await expect(row).toContainText("2 repositories");
  await tapOrClick(page, row.getByRole("link", { name: "DEPLOY_KEY" }));
  await tapOrClick(page, page.getByRole("radio", { name: /^All repositories/ }));
  await expect(page.getByRole("checkbox")).toHaveCount(0);
  await tapOrClick(page, page.getByRole("button", { name: "Save secret" }));
  await expect(row).toContainText("All repositories");
});
