// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// The settings of CI. The e2e server registers the runner "build-1" for
// alice/ci and alice/again. Each project uses names of its own and deletes
// what it sets.
import { expect, expectAccessible, expectConfirmed, expectFitsNarrow, signIn, tapOrClick, test, USERS } from "../fixtures";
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
  await expect(page.getByText("Podman 6.2.0, without root’s rights")).toBeVisible();
  await expect(page.getByRole("button", { name: "Stop giving it jobs" })).toBeVisible();
  await expectAccessible(page);
  await expectFitsNarrow(page);
  await tapOrClick(page, page.locator(".item-list").getByRole("link").first());
  await expect(page).toHaveURL(/\/alice\/ci\/runs\/\d+\/jobs\//);
});

test("conf_ci_22_a_runner_is_set_up_and_tested_on_the_page", async ({ page, request }, info) => {
  /** Says something as the runner that is set up here. */
  const say = async (path: string, data: object, credential = "") => {
    const headers = { "slath-runner-protocol": "1", ...(credential && { authorization: `Bearer ${credential}` }) };
    const answer = await request.post(`/api/runner/v1/${path}`, { data, headers });
    expect(answer.status(), await answer.text()).toBe(200);
    return answer.json();
  };
  const name = `e2e-${info.project.name}`;
  await signIn(page, USERS.alice);
  await page.goto("/alice/again/settings/ci");
  await tapOrClick(page, page.getByText("Add a runner"));
  await expect(page.getByRole("radio", { name: "In containers" })).toBeChecked();
  await tapOrClick(page, page.getByRole("radio", { name: "Directly on the machine" }));
  await expectAccessible(page);
  await tapOrClick(page, page.getByRole("button", { name: "Show commands" }));
  const commands = page.getByRole("region", { name: "Commands that set up the runner" });
  await expect(commands).toContainText(/slath-runner register http\S+ --token slath_reg_\w+ --host &&/);
  await expect(page.getByRole("button", { name: "Copy commands" })).toBeVisible();
  const steps = page.locator(".steps > li");
  await expect(steps).toHaveClass(["tone-waiting", "tone-unknown", "tone-unknown"]);
  await expectAccessible(page);
  await expectFitsNarrow(page);

  // The page follows what happens on the machine.
  const token = /slath_reg_\w+/.exec(await commands.innerText())?.[0];
  const machine = { name, version: "0.5.0", os: "linux", arch: "x86_64", labels: ["e2e"], mode: "host" };
  const { credential } = await say("register", { ...machine, token });
  await expect(steps).toHaveClass(["tone-done", "tone-waiting", "tone-unknown"]);
  await say("checks", { checks: [{ code: "git.works", status: "fail" }] }, credential);
  await expect(page.getByText("Git doesn’t work")).toBeVisible();
  await expect(steps).toHaveClass(["tone-done", "tone-blocking", "tone-unknown"]);
  await expectAccessible(page);
  await say("checks", { checks: [{ code: "git.works", status: "ok" }] }, credential);
  await expect(steps).toHaveClass(["tone-done", "tone-done", "tone-waiting"]);
  await say("about", { version: "0.5.0", jobs: 1, containers: null }, credential);
  await expect(steps).toHaveClass(["tone-done", "tone-done", "tone-done"]);
  await expectAccessible(page);

  await tapOrClick(page, page.getByRole("button", { name: "Run a test job" }));
  await expect(page.getByRole("heading", { level: 1 })).toHaveText(name);
  const test = page.locator("#runner-test");
  await expect(test).toContainText("Waiting for a runner");
  const { task } = await say("tasks/next", { version: "0.5.0", free: 1 }, credential);
  const took = { started_ms: 5, took_ms: 20, outcome: "success" };
  const rows = [{ at_ms: 9, step: 1, text: "Slath can run jobs here." }];
  const finished = [0, 1].map((step) => ({ step, state: { finished: took } }));
  const end = { result: "success", message: null };
  await say(`tasks/${task.id}/report`, { from: 0, rows, steps: finished, end }, credential);
  await expect(test).toContainText("Succeeded");
  await expect(page.getByRole("region", { name: "Output of the test job" })).toHaveText("Slath can run jobs here.");
  await expectAccessible(page);

  await tapOrClick(page, page.getByRole("button", { name: `Delete the runner ${name}` }));
  await expectConfirmed(page);
  await expect(page.getByRole("link", { name })).toHaveCount(0);
  // The commands were shown only once.
  await tapOrClick(page, page.getByText("Add a runner"));
  await expect(page.getByRole("button", { name: "Show commands" })).toBeVisible();
  await expect(commands).toHaveCount(0);
});

test("conf_ci_12_an_admin_decides_how_code_of_bots_runs", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/robots/settings/ci");
  // The runner there isn't for one job, and the page says why jobs wait.
  await expect(page.getByText("It’s bots’ code, which needs a runner for one job that accepts code from outside.")).toBeVisible();
  const bots = page.getByRole("group", { name: "What bots with write access push" });
  const isolated = bots.getByRole("radio", { name: "Start by itself, without secrets" });
  await expect(isolated).toBeChecked();
  await expect(bots.getByText("Runs that read a secret still wait for approval.")).toBeVisible();
  await expect(bots.getByRole("radio")).toHaveCount(3);
  await expectAccessible(page);
  await tapOrClick(page, page.getByRole("button", { name: "Save rules" }));
  await expect(isolated).toBeChecked();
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
  // Nobody can look it up again, so one tap doesn't delete it.
  await tapOrClick(page, row.locator("summary", { hasText: `Delete ${name}` }));
  await expectAccessible(page);
  await tapOrClick(page, row.getByRole("button", { name: "Delete for good" }));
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
