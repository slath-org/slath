// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// The merge queue: its page, and a merge request's place in it in the merge
// box, by taps or clicks, in every browser cell. The e2e server seeds
// alice/queue: `main` with a busy queue, and `land/<project>` for the
// project alone.
import type { Page } from "@playwright/test";
import { USERS, expect, expectAccessible, signIn, tapOrClick, test } from "../../fixtures";

const line = (page: Page) => page.getByRole("list", { name: "In the order they land" }).getByRole("listitem");
const box = (page: Page) => page.getByRole("region", { name: "Merge queue", exact: true });

/** The address of the merge request with this title. */
async function find(page: Page, title: string): Promise<string> {
  await page.goto("/alice/queue/merge-requests");
  const link = page.getByRole("link", { name: title });
  return (await link.getAttribute("href")) ?? "";
}

test("conf_review_18_the_queue_shows_what_lands_next_and_why_others_wait", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/queue/merge-requests");
  // Those in it need nobody, so they aren't among what's ready to merge.
  const waiting = page.locator("section.item-group", { hasText: "In the merge queue" });
  await expect(waiting.getByRole("link", { name: "Round prices to cents" })).toBeVisible();
  await expect(waiting.getByRole("link", { name: "Export the orders as a table" })).toHaveCount(0);
  // It counts all queues, and other tests use theirs.
  await tapOrClick(page, page.getByRole("link", { name: /^Queue \d+ waiting$/ }));
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Merge queue");
  await expect(line(page)).toHaveCount(5);
  const words = [
    ["Round prices to cents", "1 of 3 checks running"],
    ["Show what is in stock", "1 of 2 checks running"],
    ["Show prices in the currency of the visitor", "It conflicts with a change ahead in: prices.txt."],
    ["Find articles by their number", "1 of 2 checks failed"],
    ["Print the bill", "Not tested yet"],
  ];
  for (const [at, texts] of words.entries()) {
    for (const text of texts) await expect(line(page).nth(at)).toContainText(text);
  }
  await expectAccessible(page);

  // On its own page, one sees those right ahead, and how many more.
  await tapOrClick(page, page.getByRole("link", { name: "Print the bill" }));
  await expect(page.locator("#readiness")).toContainText("5th in the merge queue");
  await expect(box(page)).toContainText("2 more ahead");
  await expect(line(page)).toHaveCount(3);
  await expect(line(page).last()).toContainText("This merge request");
  await expect(line(page).last()).toHaveAttribute("aria-current", "true");
  await expect(page.locator("#merge-form")).toHaveCount(0);
  await expect(page.locator("#auto-merge")).toHaveCount(0);
  await expectAccessible(page);
  await tapOrClick(page, box(page).getByRole("link", { name: "All 5 in the merge queue" }));
  await expect(line(page)).toHaveCount(5);
  // A failure may come from one ahead, so it isn't out yet.
  await tapOrClick(page, page.getByRole("link", { name: "Find articles by their number" }));
  await expect(page.locator("#readiness")).toContainText("A check failed. A change ahead may be the cause");
});

test("conf_review_18_join_and_leave_the_queue", async ({ page }, info) => {
  const project = info.project.name;
  await signIn(page, USERS.alice);
  const first = await find(page, `Add the first for ${project}`);
  const second = await find(page, `Add the second for ${project}`);

  // The button at the top leads to the form, which says what happens.
  await page.goto(first);
  await tapOrClick(page, page.locator("#readiness").getByRole("link", { name: "Add to queue" }));
  await expect(box(page)).toContainText(`on top of land/${project} and of those ahead of it`);
  await expectAccessible(page);
  await tapOrClick(page, box(page).getByRole("button", { name: "Add to the merge queue" }));
  await expect(page.getByText("Added to the merge queue.")).toBeVisible();
  await expect(page.locator("#readiness")).toContainText("1st in the merge queue");
  await expect(page.getByText(`added this to the merge queue for land/${project}`)).toBeVisible();

  await page.goto(second);
  await tapOrClick(page, box(page).getByRole("button", { name: "Add to the merge queue" }));
  await expect(page.locator("#readiness")).toContainText("2nd in the merge queue");
  await expect(line(page)).toHaveCount(2);
  await expect(line(page).first()).toContainText(`Add the first for ${project}`);

  // Whoever leaves can come back.
  await tapOrClick(page, box(page).getByRole("button", { name: "Leave the merge queue" }));
  await expect(page.getByText("It left the merge queue.")).toBeVisible();
  await expect(page.getByText("took this out of the merge queue")).toBeVisible();
  await expect(box(page).getByRole("button", { name: "Add to the merge queue" })).toBeVisible();
  await page.goto(first);
  await expect(page.locator("#readiness")).toContainText("1st in the merge queue");
  await expect(line(page)).toHaveCount(1);
});
