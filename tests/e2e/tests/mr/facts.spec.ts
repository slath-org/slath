// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// The Facts panel: what Slath sees in the facts fixture's diff, on the
// merge request's page and on its change's page, with only the facts that
// apply and the rest of a long list folded, opened by tap, click, or the
// keyboard. Exactness is tested through the API (compat suite).
import type { Locator, Page } from "@playwright/test";
import { USERS, expect, expectAccessible, signIn, tapOrClick, test } from "../../fixtures";

const panel = (page: Page) => page.getByRole("region", { name: "Facts" });

test("conf_agent_14_the_facts_panel_lists_what_applies", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/demo/merge-requests");
  await tapOrClick(page, page.getByRole("link", { name: "Facts fixture" }));
  const p = panel(page);
  await expect(p).toContainText("4 files, +37 −0");
  await expect(p).toContainText("Observed");
  await expect(p.getByRole("term")).toHaveText([
    "Agent instructions, used after merge",
    "Agent configuration, can run code when opened",
    "Path classes",
    "Dependencies",
    "Mode changes",
    "Hidden characters",
  ]);
  // Files of agents have lines of their own, not also as a sensitive path
  // or a class.
  await expect(p.getByRole("definition").first()).toHaveText("AGENTS.md");
  await expect(p.getByRole("definition").nth(1)).toHaveText(".mcp.json");
  await expect(p).toContainText("AGENTS.md: line 1: U+202E, in agent instructions");
  // Cargo.lock is in the built-in class of manifests and lockfiles, with
  // the description the repository gave it, labeled as its text.
  await expect(p).toContainText("dependencies (Cargo.lock)");
  await expect(p).toContainText("From .slath/paths.toml: Pin new dependencies to an exact version.");
  // Each description goes with the class above it: closer to it than to
  // the next class.
  const classes = p.getByRole("definition").filter({ hasText: "scripts (run.sh)" }).getByRole("listitem");
  await expect(classes).toHaveCount(2);
  const box = async (l: Locator) => (await l.boundingBox())!;
  const first = await box(classes.nth(0).locator("span").first());
  const description = await box(classes.nth(0).locator("p"));
  const next = await box(classes.nth(1).locator("span").first());
  const within = description.y - (first.y + first.height);
  const between = next.y - (description.y + description.height);
  expect(within).toBeLessThan(between);
  await expect(p).toContainText("Cargo.lock: added alpha 1.0.0");
  await expect(p).toContainText("run.sh: new executable file");
  // Five packages show; the other three fold in place, as the list's last
  // item, so they open within Dependencies.
  await expect(p.getByText("added foxtrot 1.0.0")).toBeHidden();
  await tapOrClick(page, p.getByText("and 3 more"));
  await expect(p.getByText("added foxtrot 1.0.0")).toBeVisible();
  const deps = p.getByRole("definition").filter({ hasText: "added alpha 1.0.0" });
  await expect(deps.getByText("added hotel 1.0.0")).toBeVisible();
  // One run of text: no space between a file name and its colon.
  await expect(deps.getByRole("listitem").first()).toHaveText("Cargo.lock: added alpha 1.0.0");
  await expectAccessible(page);
  // The change's page has the facts of the change's own diff.
  await tapOrClick(page, page.getByRole("navigation", { name: "Merge request" }).getByRole("link", { name: "Changes" }));
  await tapOrClick(page, page.locator("section[aria-labelledby=changes-heading] li.graph-node a.graph-title").first());
  await expect(panel(page)).toContainText("Cargo.lock: added alpha 1.0.0");
  await expectAccessible(page);
});

test("conf_agent_30_the_checkout_menu_names_agent_configuration", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/demo/merge-requests");
  await tapOrClick(page, page.getByRole("link", { name: "Facts fixture" }));
  const line = page.getByText("Changes agent configuration: .mcp.json. An agent or editor may run it");
  await expect(line).toBeHidden();
  await tapOrClick(page, page.locator("summary", { hasText: "Check out" }));
  await expect(line).toBeVisible();
  // It stands above the commands.
  const commands = page.getByRole("region", { name: "Git commands to check out this merge request" });
  const top = async (l: Locator) => (await l.boundingBox())!.y;
  expect(await top(line)).toBeLessThan(await top(commands));
  await expectAccessible(page);
});

test("conf_agent_14_the_facts_fold_opens_with_the_keyboard", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/demo/merge-requests");
  await tapOrClick(page, page.getByRole("link", { name: "Facts fixture" }));
  const more = panel(page).getByText("and 3 more");
  await more.focus();
  await page.keyboard.press("Enter");
  await expect(panel(page).getByText("added hotel 1.0.0")).toBeVisible();
});
