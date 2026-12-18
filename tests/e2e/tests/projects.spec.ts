// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// The Projects tab of a repository with projects (alice/mono: a Cargo
// workspace, one member named in .slath/projects.toml) lists them, the
// detected one labeled, and a project's page shows its folder, owners,
// recent commits, and README. A repository without projects has no tab.
// Errors and notices of .slath/projects.toml are tested in the compat
// suite, which can push one.
import { USERS, expect, expectAccessible, signIn, tapOrClick, test } from "../fixtures";

test("conf_review_27_the_projects_tab_lists_a_repositorys_projects", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/demo");
  await expect(page.getByRole("link", { name: "Files", exact: true })).toBeVisible();
  await expect(page.getByRole("link", { name: "Projects", exact: true })).toHaveCount(0);

  await page.goto("/alice/mono");
  await tapOrClick(page, page.getByRole("link", { name: "Projects", exact: true }));
  await expect(page.getByRole("heading", { level: 1, name: "Projects" })).toBeVisible();
  await expect(page.getByRole("link", { name: "Projects", exact: true })).toHaveAttribute("aria-current", "page");
  const rows = page.locator(".item-row");
  await expect(rows).toHaveCount(3);
  await expect(rows.nth(0)).toContainText("cli");
  await expect(rows.nth(0)).toContainText("detected from Cargo.toml");
  await expect(rows.nth(1)).toContainText("engine");
  await expect(rows.nth(1)).toContainText("crates/core/");
  await expect(rows.nth(1)).toContainText("owned by alice");
  await expect(rows.nth(1)).toContainText("Keep it free of IO.");
  await expect(rows.nth(1)).not.toContainText("detected");
  // engine's open merge request shows as a bar with its words.
  await expect(rows.nth(1).locator(".readiness-bar-legend")).toContainText(/1 (ready|blocking|waiting|not checked yet)/);
  await expect(rows.nth(0).locator(".readiness-bar")).toHaveCount(0);
  await expectAccessible(page);

  await tapOrClick(page, page.getByRole("link", { name: "engine", exact: true }));
  await expect(page.getByRole("heading", { level: 1, name: "engine", exact: true })).toBeVisible();
  await expect(page.getByText("The parser and the evaluator. Keep it free of IO.")).toBeVisible();
  const commits = page.getByRole("region", { name: "Recent commits on main" });
  await expect(commits.getByRole("link", { name: "Evaluate expressions" })).toBeVisible();
  await expect(commits.getByRole("link", { name: "Start the workspace" })).toBeVisible();
  await expect(page.getByRole("heading", { name: "README.md" })).toBeVisible();
  await expect(page.getByText("Parses and evaluates expressions.")).toBeVisible();
  // Its open merge requests as a readiness bar with words beside it.
  const mrs = page.getByRole("region", { name: /Open merge requests/ });
  await expect(mrs.locator(".readiness-bar-legend")).toContainText(/1 (ready|blocking|waiting|not checked yet)/);
  await expect(mrs.getByRole("link", { name: "Simplify the evaluator" })).toBeVisible();
  const issues = page.getByRole("region", { name: /Open issues/ });
  await expect(issues.getByRole("link", { name: "New issue" })).toHaveAttribute("href", "/alice/mono/issues/new?project=engine");
  await expectAccessible(page);
  await tapOrClick(page, page.getByRole("link", { name: "crates/core/" }));
  await expect(page).toHaveURL(/\/alice\/mono\/tree\/main\/crates\/core$/);
});

test("conf_review_27_the_facts_panel_links_the_projects_a_merge_request_touches", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/mono/merge-requests/1");
  const facts = page.getByRole("region", { name: "Facts" });
  await expect(facts.getByText("Projects", { exact: true })).toBeVisible();
  await expect(facts.getByText("(1 file)")).toBeVisible();
  await tapOrClick(page, facts.getByRole("link", { name: "engine", exact: true }));
  await expect(page.getByRole("heading", { level: 1, name: "engine", exact: true })).toBeVisible();
});

test("conf_review_27_the_merge_request_list_filters_by_project", async ({ page }) => {
  await signIn(page, USERS.alice);
  // Without projects, no Project field.
  await page.goto("/alice/demo/merge-requests");
  await tapOrClick(page, page.getByText("Filters", { exact: true }));
  await expect(page.getByLabel("Milestone")).toBeVisible();
  await expect(page.getByLabel("Project")).toHaveCount(0);

  await page.goto("/alice/mono/merge-requests");
  await tapOrClick(page, page.getByText("Filters", { exact: true }));
  await page.getByLabel("Project").selectOption("web");
  await tapOrClick(page, page.getByRole("button", { name: "Apply filters" }));
  await expect(page).toHaveURL(/project=web/);
  await expect(page.getByText("No merge requests match these filters.")).toBeVisible();
  await page.goto("/alice/mono/merge-requests?state=open&project=engine");
  await expect(page.getByRole("link", { name: "Simplify the evaluator" })).toBeVisible();
  await expectAccessible(page);
  // A project that isn't one any more says so.
  await page.goto("/alice/mono/merge-requests?state=open&project=gone");
  await expect(page.getByText("gone isn't a project of this repository.")).toBeVisible();
});

test("conf_review_27_an_issue_names_a_project", async ({ page }) => {
  const title = `Parser crash ${test.info().project.name} ${Date.now()}`;
  await signIn(page, USERS.alice);
  await page.goto("/alice/mono/issues/new");
  await page.getByLabel("Title").fill(title);
  await page.getByLabel("Project").selectOption("engine");
  await expectAccessible(page);
  await tapOrClick(page, page.getByRole("button", { name: "Open issue" }));
  const side = page.getByRole("region", { name: "Project" });
  await expect(side.getByRole("link", { name: "engine", exact: true })).toBeVisible();
  await expectAccessible(page);

  await side.getByLabel("Set project").selectOption("cli");
  await tapOrClick(page, side.getByRole("button", { name: "Save project" }));
  await expect(side.getByRole("link", { name: "cli", exact: true })).toBeVisible();
  await expect(page.getByText("moved this from the project engine to cli")).toBeVisible();

  await page.goto("/alice/mono/issues");
  await tapOrClick(page, page.getByText("Filters", { exact: true }));
  await page.getByLabel("Project").selectOption("cli");
  await tapOrClick(page, page.getByRole("button", { name: "Apply filters" }));
  await expect(page).toHaveURL(/project=cli/);
  await expect(page.getByRole("link", { name: title })).toBeVisible();
});

test("conf_review_27_a_project_can_be_watched", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/mono/projects/cli");
  // Other cells may have toggled it: start from whichever it shows.
  const watch = page.getByRole("button", { name: "Watch this project", exact: true });
  const stop = page.getByRole("button", { name: "Unwatch this project" });
  await expect(watch.or(stop)).toBeVisible();
  if (await stop.isVisible()) await tapOrClick(page, stop);
  await tapOrClick(page, watch);
  await expect(stop).toBeVisible();
  await expectAccessible(page);
  await tapOrClick(page, stop);
  await expect(watch).toBeVisible();
});
