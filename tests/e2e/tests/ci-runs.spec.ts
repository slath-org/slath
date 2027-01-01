// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// The pages of CI runs. The e2e server seeds alice/ci with run 1, whose
// "test (stable)" failed, three that went well, and run 5, whose "test
// (stable)" never ends.
import type { Page } from "@playwright/test";
import { expect, expectAccessible, sideMenu, signIn, tapOrClick, test, USERS } from "../fixtures";

const RUNNING = "/alice/ci/runs/5";

/** Waits until the page has asked twice for what is new: it goes on asking. */
async function updates(page: Page, path: string): Promise<void> {
  for (let n = 0; n < 2; n += 1) {
    await page.waitForResponse((r) => new URL(r.url()).pathname === path && r.request().headers()["hx-request"] === "true");
  }
}

test("conf_ci_04_from_the_list_of_runs_to_the_line_that_failed", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/ci");
  await tapOrClick(page, (await sideMenu(page, "Repository")).getByRole("link", { name: "CI runs" }));
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("CI runs");
  await expect(page.getByRole("region", { name: "Running now" }).getByRole("listitem")).toHaveCount(1);
  await expect(page.getByRole("region", { name: "Finished" }).getByRole("listitem")).toHaveCount(4);
  await expectAccessible(page);

  // Only those that failed.
  await tapOrClick(page, page.getByText("State: All"));
  await tapOrClick(page, page.getByRole("link", { name: "Failed", exact: true }));
  await expect(page.locator(".item-row")).toHaveCount(1);
  await tapOrClick(page, page.getByRole("link", { name: "Parse text", exact: true }));

  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Checks #1");
  await expect(page.locator(".run-summary").getByRole("status")).toHaveText("Failed");
  await expect(page.getByRole("heading", { name: "4 jobs" })).toBeVisible();
  const rows = page.locator(".run-row");
  await expect(rows).toHaveCount(4);
  await expect(rows.nth(3)).toContainText("Skipped");
  // What the jobs have kept; an image is shown.
  await expect(page.getByRole("heading", { name: "2 artifacts" })).toBeVisible();
  const image = page.getByRole("img", { name: "parses-text.png" });
  await image.scrollIntoViewIfNeeded();
  await expect.poll(() => image.evaluate((img: HTMLImageElement) => img.naturalWidth)).toBe(640);
  const download = page.waitForEvent("download");
  await tapOrClick(page, page.getByRole("link", { name: "demo-linux-x86_64" }));
  expect((await download).suggestedFilename()).toBe("demo-linux-x86_64.zip");
  await expectAccessible(page);

  await tapOrClick(page, rows.getByRole("link", { name: "test (stable)" }));
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("test (stable)");
  // It starts with the step that failed, and only with that.
  const log = page.getByRole("region", { name: "Run the tests" });
  await expect(log).toContainText("Error: The program ended with the code 101.");
  await expect(log.locator(".ansi-red")).toHaveText("FAILED");
  const steps = page.getByRole("navigation", { name: "Steps" });
  await expect(steps.locator('[aria-current="page"]')).toHaveText("Run the tests");
  await expectAccessible(page);

  await tapOrClick(page, steps.getByRole("link", { name: "Upload the report" }));
  await expect(page.getByText("Nothing was printed.")).toBeVisible();
  await tapOrClick(page, steps.getByRole("link", { name: "All steps" }));
  await expect(page.getByRole("region", { name: "Log" })).toContainText("running 3 tests");
  await expectAccessible(page);
});

test("conf_ci_04_a_menu_stays_open_while_the_run_goes_on", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto(RUNNING);
  const row = page.locator(".item-row", { hasText: "coverage" });
  await tapOrClick(page, row.locator("summary"));
  const remove = row.getByRole("button", { name: "Delete for good" });
  await expect(remove).toBeVisible();
  await updates(page, RUNNING);
  await expect(remove).toBeVisible();
  await expectAccessible(page);
});

test("conf_ci_04_a_running_job_asks_for_what_is_new", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto(RUNNING);
  await expect(page.locator(".run-summary").getByRole("status")).toHaveText("Running");
  await expect(page.getByRole("button", { name: "Cancel run" })).toBeVisible();
  // The part that changes is replaced without a jump: focus stays.
  const job = page.getByRole("link", { name: "test (stable)" });
  await job.focus();
  await updates(page, RUNNING);
  await expect(job).toBeFocused();
  await expectAccessible(page);

  await tapOrClick(page, job);
  await expect(page.getByRole("region", { name: "Log" })).toContainText("test parses_numbers ... ok");
  const lines = page.locator(".log-table .line-no");
  await expect(lines).toHaveCount(2);
  // Twice, so each answer asks for the next; no line comes twice.
  for (let i = 0; i < 2; i++) await page.waitForResponse((r) => r.url().includes("after=2"));
  await expect(lines).toHaveCount(2);
  await expectAccessible(page);
});

test("conf_ci_23_only_the_diagram_scrolls_not_the_page", async ({ page }) => {
  // The narrowest screen that pages have to fit: the third box is outside.
  await page.setViewportSize({ width: 320, height: 640 });
  await signIn(page, USERS.alice);
  await page.goto(RUNNING);
  const beyond = (selector: string) => page.locator(selector).evaluate((e) => e.scrollWidth - e.clientWidth);
  expect(await beyond(".job-graph")).toBeGreaterThan(0);
  expect(await beyond("html")).toBe(0);
});

test("conf_ci_23_a_diagram_shows_which_job_waits_for_which", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto(RUNNING);
  const graph = page.getByRole("group", { name: "Order of the jobs" });
  await expect(graph.getByRole("link")).toHaveText([/Succeeded: build/, /Running: test.*\/2.*needs build/, /publish.*needs test/]);
  await expect(graph.getByRole("link").last()).toHaveAccessibleName(/publish \(needs test\)$/);
  // From left to right, and each line meets the middle of its boxes.
  const boxes = graph.locator(".job-graph-job");
  const places = await boxes.evaluateAll((all) => all.map((box) => box.getBoundingClientRect().toJSON() as DOMRect));
  const lines = await graph.locator(".job-graph-lines path").evaluateAll((all) =>
    all.map((line) => {
      const path = line as SVGPathElement;
      const at = (length: number) => {
        const point = path.getPointAtLength(length);
        return point.matrixTransform(path.getScreenCTM() ?? undefined);
      };
      const [start, end] = [at(0), at(path.getTotalLength())];
      return { from: [start.x, start.y], to: [end.x, end.y] };
    }),
  );
  expect(lines).toHaveLength(2);
  for (const [n, line] of lines.entries()) {
    const [left, right] = [places[n], places[n + 1]];
    expect(Math.abs(line.from[0] - left.right)).toBeLessThan(1.5);
    expect(Math.abs(line.from[1] - (left.top + left.height / 2))).toBeLessThan(1.5);
    expect(Math.abs(line.to[0] - right.left)).toBeLessThan(1.5);
    expect(Math.abs(line.to[1] - (right.top + right.height / 2))).toBeLessThan(1.5);
  }
  // The time gets shorter with every full minute, and nothing moves.
  const moved = await page.locator(".run-summary").evaluate((summary) => {
    const clock = summary.querySelector("[data-running]");
    const button = summary.querySelector("button");
    if (!clock || !button) return ["no time or no button"];
    const text = clock.textContent;
    const at = ["59 min 59 s", "1 s"].map((time) => {
      clock.textContent = time;
      return JSON.stringify(button.getBoundingClientRect());
    });
    clock.textContent = text;
    return at[0] === at[1] ? [] : at;
  });
  expect(moved).toEqual([]);
  // Each box has room for the name of its job.
  for (const name of await graph.locator(".job-graph-name").all()) {
    expect(await name.evaluate((e) => e.scrollWidth - e.clientWidth)).toBeLessThanOrEqual(0);
  }
  // Nothing moves while the run goes on, and focus stays.
  const test = graph.locator('a[href="#job-test"]');
  await test.focus();
  await updates(page, RUNNING);
  await expect(test).toBeFocused();
  expect(await boxes.evaluateAll((all) => all.map((box) => box.getBoundingClientRect().toJSON() as DOMRect))).toEqual(places);
  await expectAccessible(page);

  // A matrix leads to its rows, another job to its page.
  await tapOrClick(page, test);
  await expect(page).toHaveURL(/#job-test$/);
  await expect(page.locator("#job-test")).toContainText("test (stable)");
  await tapOrClick(page, graph.locator('a[href$="/jobs/build"]'));
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("build");
});

test("conf_ci_23_lists_start_with_what_runs", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/ci/runs");
  const running = page.getByRole("region", { name: "Running now" });
  const row = running.getByRole("listitem");
  await expect(row).toContainText("Jobs: 1 passed, 1 running, 2 waiting");
  await expect(row).toContainText(/left|longer than usual/);
  // The list asks again: a row stays the one it was, with its focus, and
  // the time counts on.
  const link = row.getByRole("link", { name: "Parse text with spaces" });
  await link.focus();
  const before = await row.locator("[data-running]").textContent();
  await updates(page, "/alice/ci/runs");
  await expect(link).toBeFocused();
  await expect(row.locator("[data-running]")).not.toHaveText(before ?? "");

  // An organization has the same for all of its repositories.
  await page.goto("/e2e-org");
  await tapOrClick(page, (await sideMenu(page, "Organization")).getByRole("link", { name: "CI runs" }));
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Running now");
  const rows = page.locator(".run-row");
  await expect(rows).toHaveCount(2);
  await expect(rows.first()).toContainText("api · Checks #1");
  await expect(rows.first()).toContainText("Jobs: 1 passed, 1 failed, 1 running, 1 waiting");
  await expect(rows.last()).toContainText("Jobs: 4 waiting");
  await updates(page, "/e2e-org/-/runs");
  await expectAccessible(page);
  await tapOrClick(page, page.getByRole("link", { name: "Answer in half the time" }));
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Checks #1");
});

test("conf_ci_23_a_run_says_how_long_it_may_still_take", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto(RUNNING);
  await expect(page.locator(".run-summary")).toContainText(/ · about \d+ min left/);
  const rows = page.locator(".run-row");
  const running = rows.filter({ hasText: "test (stable)" });
  await expect(running.locator(".run-left")).toHaveText(/^about \d+ min left$/);
  await expect(running.locator(".run-bar-left")).toHaveCount(1);
  // The row is as high as one without it, so nothing moves at the end.
  const height = async (name: string) => (await rows.filter({ hasText: name }).boundingBox())?.height;
  expect(await height("test (stable)")).toBe(await height("test (beta)"));
  await expectAccessible(page);

  await tapOrClick(page, running.getByRole("link"));
  await expect(page.locator(".run-summary")).toContainText(/ · about \d+ min left/);
  await page.goto("/alice/ci/runs/1");
  await expect(page.locator(".run-left")).toHaveCount(0);
});

test("conf_ci_23_a_bar_says_what_it_shows", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto(RUNNING);
  await expect(page.locator(".run-key")).toHaveText("Waited for a runnerRanMay still run");
  const bar = page.locator(".run-row").filter({ hasText: "test (stable)" }).locator(".run-bar");
  const words = /^Waited .+ for a runner, running for .+, about \d+ min left$/;
  await tapOrClick(page, bar);
  const tip = page.locator("#slath-tooltip");
  await expect(tip).toHaveText(words);
  await expect(tip).toBeInViewport();
  // It stays when the page brings itself up to date, with the newest times.
  const first = await tip.textContent();
  await updates(page, RUNNING);
  await expect(tip).toBeVisible();
  await expect(tip).toHaveText(words);
  await expect(tip).not.toHaveText(first!);
  await page.keyboard.press("Escape");
  await expect(tip).toBeHidden();
  await updates(page, RUNNING);
  await expect(tip).toBeHidden();
});

test("conf_ci_23_a_line_of_the_diagram_looks_the_same_all_along", async ({ page }) => {
  await page.goto("/-/design/ci");
  const graph = page.getByRole("group", { name: "Example of the order of jobs" });
  const look = (selector: string) =>
    graph.locator(selector).first().evaluate((line) => {
      const { stroke, strokeWidth, vectorEffect } = getComputedStyle(line);
      return [stroke, strokeWidth, vectorEffect];
    });
  expect(await look(".job-graph-pass path")).toEqual(await look(".job-graph-lines path"));
  // It goes on where the line before it ended.
  const pass = await graph.locator(".job-graph-pass > svg").boundingBox();
  const lines = await graph.locator(".job-graph-lines").first().boundingBox();
  expect(pass!.x).toBeCloseTo(lines!.x + lines!.width, 0);
  expect(pass!.y + pass!.height / 2).toBeCloseTo(lines!.y + (lines!.height * 25) / 30, 0);
});

test("conf_ci_23_running_times_count_on_with_a_wrong_clock", async ({ page }) => {
  await page.clock.install({ time: new Date("2001-01-01T00:00:00Z") });
  await signIn(page, USERS.alice);
  // Only what the page does by itself: it gets no more answers.
  await page.route(`**${RUNNING}**`, (route) => (route.request().headers()["hx-request"] ? undefined : route.continue()));
  for (const path of [RUNNING, `${RUNNING}/jobs/test.1`]) {
    await page.goto(path);
    const times = page.locator("[data-running]");
    const seconds = async () =>
      (await times.allTextContents()).map((text) => {
        const [, h, m, s] = /^(?:(\d+) h )?(?:(\d+) min)? ?(?:(\d+) s)?$/.exec(text) ?? [];
        return Number(h ?? 0) * 3600 + Number(m ?? 0) * 60 + Number(s ?? 0);
      });
    const before = await seconds();
    expect(before.length).toBeGreaterThan(1);
    // Those of a test run, not the years between the clocks.
    for (const time of before) expect(time).toBeLessThan(6 * 3600);
    await page.clock.runFor(120_000);
    for (const [n, time] of (await seconds()).entries()) {
      expect(time - before[n]).toBeGreaterThanOrEqual(120 - 60 * Number(before[n] >= 3600));
      expect(time - before[n]).toBeLessThan(150);
    }
  }
});

test("conf_ci_12_a_run_of_a_bot_says_what_it_waits_for", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/robots/runs/1");
  await expect(page.getByText("Bots’ code: runs without secrets, on a runner for one job")).toBeVisible();
  // Nobody has to approve it, but a person may let it use other runners.
  await expect(page.getByRole("button", { name: "Let it use other runners" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Approve and run" })).toHaveCount(0);
  await expectAccessible(page);

  await page.goto("/alice/robots/runs/2");
  await expect(page.getByRole("button", { name: "Approve and run" })).toBeVisible();
  await expect(page.getByText("A bot pushed this, and it reads PREVIEW_KEY.")).toBeVisible();
  await expectAccessible(page);
});

test("conf_ci_17_a_run_says_that_it_needs_a_persons_word", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/images/runs/1");
  const notice = page.getByRole("note").filter({ hasText: "trusted" });
  const button = page.getByRole("button", { name: "Run trusted" });
  await expect(notice).toContainText("1 job can only run on a machine for trusted code.");
  await expect(notice).toContainText("Review revision 1 first.");
  await expect(button).toHaveCount(0);
  await expectAccessible(page);
  await tapOrClick(page, notice.getByRole("link", { name: "Review" }));
  await expect(page).toHaveURL("/alice/images/merge-requests/1/changes");

  // The merge request says it where one looks for what's missing.
  await page.goto("/alice/images/merge-requests/1");
  await expect(page.getByText("Needs a trusted run").first()).toBeVisible();

  // Once it's reviewed, a person decides with what they give away in view.
  await page.goto("/alice/images/runs/2");
  await expect(notice).toContainText("revision 1 gets the secret REGISTRY_KEY.");
  await expect(button).toBeVisible();
  await expectAccessible(page);
});

test("conf_ci_04_a_check_of_a_commit_leads_to_its_job", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/ci/runs/1");
  await tapOrClick(page, page.locator('.page-head-meta a[href*="/commit/"]'));
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Parse text");
  await tapOrClick(page, page.getByRole("link", { name: "ci/Checks/test stable" }));
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("test (stable)");
});

test("conf_ci_13_skipped_checks_fold_into_one_line", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/ci/runs/1");
  await tapOrClick(page, page.locator('.page-head-meta a[href*="/commit/"]'));
  const skipped = page.getByText("ci/Docs/links");
  await expect(page.getByRole("link", { name: "ci/Checks/test stable" })).toBeVisible();
  await expect(skipped).toBeHidden();
  await expectAccessible(page);
  await tapOrClick(page, page.getByText("Skipped (3)"));
  await expect(skipped).toBeVisible();
  await expectAccessible(page);
});

test("conf_ci_01_the_form_to_run_a_workflow_says_what_is_missing", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/ci/runs");
  await tapOrClick(page, page.getByRole("link", { name: "Run workflow" }));
  // The only workflow that can be started by hand is shown right away.
  await expect(page.getByLabel("Workflow", { exact: true })).toHaveValue(".slath/workflows/release.yml");
  await expect(page.getByLabel("dry-run")).toBeChecked();
  await expect(page.getByLabel("retries")).toHaveValue("3");
  await expectAccessible(page);

  await page.getByLabel("channel").selectOption("beta");
  await page.getByLabel("retries").fill("many");
  await tapOrClick(page, page.getByRole("button", { name: "Run workflow" }));
  await expect(page.getByRole("alert")).toBeVisible();
  await expect(page.getByLabel("version")).toHaveAttribute("aria-invalid", "true");
  await expect(page.getByLabel("retries")).toHaveValue("many");
  await expect(page.getByLabel("channel")).toHaveValue("beta");
  await expectAccessible(page);
});

test("conf_ci_24_every_attempt_of_a_run_stays_to_be_read", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/again/runs/1");
  const attempts = page.getByRole("navigation", { name: "Attempts" });
  await expect(attempts.locator('[aria-current="page"]')).toHaveText("Succeeded: Attempt 2");
  await expect(page.locator(".run-summary").getByRole("status")).toHaveText("Succeeded");
  await expect(page.locator(".run-row").first()).toContainText("From attempt 1");
  await expect(page.getByRole("button", { name: "Run again", exact: true })).toBeVisible();
  await expectAccessible(page);

  await tapOrClick(page, attempts.getByRole("link", { name: "Failed: Attempt 1" }));
  await expect(page.locator(".run-summary").getByRole("status")).toHaveText("Failed");
  await expect(page.getByRole("button", { name: /again/ })).toHaveCount(0);
  await expectAccessible(page);
  await tapOrClick(page, page.locator(".run-row").getByRole("link", { name: "test", exact: true }));
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("test attempt 1");
  await expect(page.getByRole("region", { name: "Test" })).toContainText("didn't answer in time");
  await tapOrClick(page, page.getByRole("link", { name: "All steps" }));
  await expect(page.getByRole("region", { name: "Log" })).toContainText("didn't answer in time");
});

test("conf_ci_24_people_run_a_run_again", async ({ page }, info) => {
  await signIn(page, USERS.alice);
  // Only what failed, or everything.
  await page.goto("/alice/ci/runs/1");
  await expect(page.getByRole("button", { name: "Run failed jobs again" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Run all again" })).toBeVisible();

  // Each combination has a run of its own that it may change.
  const names = info.config.projects.map((project) => project.name);
  await page.goto(`/alice/again/runs/${2 + names.indexOf(info.project.name)}`);
  const status = page.locator(".run-summary").getByRole("status");
  await expect(status).toHaveText("Cancelled");
  await tapOrClick(page, page.getByRole("button", { name: "Run again" }));
  await expect(page.getByText("Run again by alice")).toBeVisible();
  await expect(status).toHaveText(/Waiting|Running/);
  await expect(page.getByRole("navigation", { name: "Attempts" }).getByRole("link")).not.toHaveCount(0);
  await tapOrClick(page, page.getByRole("button", { name: "Cancel run" }));
  await expect(status).toHaveText("Cancelled");
  await expect(page.getByRole("button", { name: "Run again" })).toBeVisible();
});

test("conf_ci_24_a_check_says_how_often_it_was_tried", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/again/merge-requests/1");
  // In the list of checks, and where people decide about the change.
  await expect(page.getByText("Passed on attempt 2")).toBeVisible();
  const later = page.locator(".requirement", { hasText: "Passed only when run again" });
  await expect(later.locator(".tries")).toContainText("Attempts: Failed, Succeeded");
  await expect(later.locator(".tries svg")).toHaveCount(2);
  await expectAccessible(page);
  await tapOrClick(page, later.getByRole("link", { name: "ci/Checks/test" }));
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("test attempt 2");
});
