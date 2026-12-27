// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// What a merge request changes in CI. The e2e server seeds alice/pipeline
// with one that changes a workflow, adds one, removes one, and breaks one.
import { expect, expectAccessible, signIn, tapOrClick, test, USERS } from "../fixtures";

const MR = "/alice/pipeline/merge-requests/1";

test("conf_ci_20_a_merge_request_shows_what_changes_in_ci", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto(MR);
  const changes = page.getByRole("region", { name: "What changes in CI" });
  await expect(changes.getByRole("heading", { level: 3 })).toHaveText([
    /^Changed: Checks/, /^Removed: Mirror/, /^New: Nightly/, /^Changed: .*spelling\.yml$/,
  ]);

  // First what matters for trust, in words.
  const checks = changes.getByRole("article", { name: "Checks" });
  await expect(checks.locator("dt")).toHaveText([
    "Permissions", "Secrets", "Starts on", "Runners", "Variables", "Also changed",
  ]);
  const said = async (term: string) =>
    (await checks.locator(`dt:text-is("${term}") + dd`).innerText()).replace(/\s+/g, " ").trim();
  expect(await said("Permissions")).toBe("New: contents write in deploy");
  expect(await said("Secrets")).toBe("New: DEPLOY_KEY in deploy");
  expect(await said("Starts on")).toBe("New: workflow_dispatch");
  expect(await said("Runners")).toBe("Changed: linux, gpu (was linux) in test");

  // Then the jobs of both versions.
  const jobs = checks.getByRole("group", { name: "Jobs of Checks" }).getByRole("link");
  await expect(jobs).toHaveCount(6);
  const box = (name: string) => jobs.filter({ hasText: name });
  await expect(box("build").first()).toHaveAccessibleName("Unchanged: build");
  await expect(box("test").first()).toHaveAccessibleName("Changed: test 2 \u2192 3 jobs (needs build)");
  await expect(box("docs")).toHaveAccessibleName("Removed: docs (needs build)");
  await expect(box("deploy").last()).toHaveAccessibleName("New: deploy (needs package-for-every-platform)");
  await expect(changes.getByRole("article", { name: /spelling/ })).toContainText("Line 3: a job needs runs-on");
  await expectAccessible(page);

  // Wide diagrams scroll in their frame, never the page.
  const wider = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
  expect(wider).toBe(0);

  // A box leads to its job in the version that has it.
  await tapOrClick(page, box("docs"));
  await expect(page).toHaveURL(/checks\.yml#L15$/);
  await expect(page.locator("#L15")).toContainText("docs:");
});

test("conf_ci_20_without_changes_there_is_nothing_to_see", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/again/merge-requests/1");
  await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
  await expect(page.getByText("What changes in CI")).toHaveCount(0);
});
