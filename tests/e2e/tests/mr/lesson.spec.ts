// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Review lessons become instructions: from a thread of the seeded "Review
// fixture", alice proposes an agent instruction file, which opens a merge
// request; the thread then points at it. Each browser cell starts its own
// thread, so each gets its own branch.
import { USERS, expect, expectAccessible, signIn, tapOrClick, test } from "../../fixtures";

test("conf_agent_23_propose_an_instruction_change_from_a_thread", async ({ page }, testInfo) => {
  test.slow();
  await signIn(page, USERS.alice);
  await page.goto("/alice/demo/merge-requests");
  await tapOrClick(page, page.getByRole("link", { name: "Review fixture" }));
  await expect(page).toHaveURL(/\/merge-requests\/\d+$/);
  const conversation = page.url();
  await tapOrClick(page, page.getByRole("navigation", { name: "Merge request" }).getByRole("link", { name: "Files" }));
  await tapOrClick(page, page.locator(".diff-unified a[data-tip='Comment on this line']").first());
  const note = `Agents keep the final wording, ${testInfo.project.name}`;
  await page.getByLabel("Comment", { exact: true }).fill(note);
  await tapOrClick(page, page.getByRole("button", { name: "Comment now" }));
  await expect(page.locator(".diff-thread-row").filter({ hasText: note })).toBeVisible();
  await page.goto(conversation);
  const thread = () => page.locator("li.timeline-thread").filter({ hasText: note });

  // The book icon on the thread opens the form, with the thread quoted.
  await tapOrClick(page, thread().getByRole("link", { name: "Propose instruction change" }));
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Propose instruction change");
  await expect(page.getByRole("region", { name: "The thread" })).toContainText(note);
  // No instruction file on main yet: a new AGENTS.md.
  const text = page.getByLabel("AGENTS.md");
  await expect(text).toHaveValue("");
  await expect(page.getByText("A new file on main.")).toBeVisible();
  await expectAccessible(page);

  // Without text, the form says so.
  await tapOrClick(page, page.getByRole("button", { name: "Open merge request" }));
  await expect(page.getByRole("alert")).toContainText("Enter the file's text.");
  await expectAccessible(page);

  // Another file: the chooser offers a new one.
  await tapOrClick(page, page.getByRole("link", { name: "Choose another file" }));
  await expect(page.getByRole("radio", { name: "A new file" })).toBeChecked();
  await page.getByRole("textbox", { name: "Path" }).fill("AGENTS.md");
  await expectAccessible(page);
  await tapOrClick(page, page.getByRole("button", { name: "Continue" }));

  await page.getByLabel("AGENTS.md").fill("Keep the reviewed wording.\n");
  await page.getByLabel("Title").fill(`Keep the wording (${testInfo.project.name})`);
  await tapOrClick(page, page.getByRole("button", { name: "Open merge request" }));
  await expect(page.getByRole("heading", { level: 1 })).toContainText(`Keep the wording (${testInfo.project.name})`);
  await expect(page.getByRole("article", { name: "Description" })).toContainText("Proposed from a review thread");
  await expectAccessible(page);

  // The thread now points at the merge request instead.
  const lesson = page.url();
  await page.goto(conversation);
  await expect(thread().locator(".comment-header")).toContainText("instruction change proposed in");
  await expect(thread().getByRole("link", { name: "Propose instruction change" })).toHaveCount(0);
  await expect(thread().locator(".comment-header a").last()).toHaveAttribute("href", new URL(lesson).pathname);
  await expectAccessible(page);
});
