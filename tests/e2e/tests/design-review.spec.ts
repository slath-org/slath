// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// The catalog's timeline and status family: tones in words, requirement
// rows that open in place, threads that end with the reply box.
import { expect, expectAccessible, tapOrClick, test } from "../fixtures";

test("conf_design_03_review_family_accessible", async ({ page }) => {
  await page.goto("/-/design/review");
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Timeline and status");
  await expectAccessible(page);
});

test("conf_design_03_status_tones_are_words", async ({ page }) => {
  await page.goto("/-/design/review");
  const checks = page.locator("section[aria-labelledby=status-line] figure li");
  await expect(checks.nth(0)).toContainText("Done:");
  await expect(checks.nth(1)).toContainText("Waiting:");
  await expect(checks.nth(2)).toContainText("Blocking:");
  // Waiting is never red: it shares no color with blocking.
  const colors = await checks.locator(":scope > svg").evaluateAll((s) => s.map((e) => getComputedStyle(e).color));
  expect(colors[1]).not.toBe(colors[2]);
});

test("conf_design_03_requirement_opens_and_thread_ends_with_reply_box", async ({ page }) => {
  await page.goto("/-/design/review");
  const row = page.locator("li.requirement.tone-blocking details");
  await tapOrClick(page, row.locator("summary"));
  // Open, the row shows its evidence and how to fix it.
  await expect(row).toHaveAttribute("open", "");
  await expect(row.locator(":scope > :not(summary)").first()).toBeVisible();
  const thread = page.locator("li.timeline-thread");
  await expect(thread.locator("details.reply-box > summary")).toHaveText("Reply…");
  await expect(thread.locator(".reply-resolve")).toBeVisible();
  // Every name in the history starts with its avatar.
  for (const a of await page.locator(".timeline .account").all()) {
    await expect(a.locator(":scope > :first-child")).toHaveClass(/avatar/);
  }
});

test("conf_design_03_change_graph_survives_grayscale", async ({ page }) => {
  await page.goto("/-/design/review");
  // Every distinction the graph draws is a shape, a fill, or a dash, so
  // it holds without color: changes are squares, commits circles, the
  // shown node is filled, versions are linked by a dashed line, and a
  // removed change's mark is dashed.
  const mark = (sel: string) =>
    page.locator(sel).first().evaluate((el) => {
      const s = getComputedStyle(el);
      return { radius: s.borderTopLeftRadius, style: s.borderTopStyle, fill: s.backgroundColor, border: s.borderTopColor };
    });
  const stack = "section[aria-labelledby=demo-stack-heading]";
  const change = await mark(`${stack} li.graph-node:not([aria-current]) > .graph-mark-change`);
  const shown = await mark(`${stack} li.graph-node[aria-current=true] > .graph-mark-change`);
  const commit = await mark("ol.graph-versions li.graph-node > .graph-mark-commit");
  const removed = await mark("li.graph-removed > .graph-mark");
  expect(change.radius).not.toBe(commit.radius);
  expect(commit.radius).toBe("50%");
  // Hollow against filled: the shown mark's fill is its border's color.
  expect(shown.fill).toBe(shown.border);
  expect(change.fill).not.toBe(change.border);
  expect(change.style).toBe("solid");
  expect(removed.style).toBe("dashed");
  const line = (sel: string) =>
    page.locator(sel).first().evaluate((el) => {
      const s = getComputedStyle(el, "::before");
      return s.borderInlineStartStyle;
    });
  expect(await line("ol.graph-versions > li.graph-node")).toBe("dashed");
  expect(await line(`${stack} ol > li.graph-node`)).not.toBe("dashed");
});

// However long a check's text gets, its icon stays beside the first line,
// so it can't be taken for the icon of the check above.
test("conf_design_03_a_checks_icon_stays_beside_its_first_line", async ({ page }) => {
  await page.goto("/-/design/review");
  const checks = page.locator("section[aria-labelledby=status-line] figure li");
  await tapOrClick(page, page.getByText("Skipped (1)"));
  await expect(checks).toHaveCount(4);
  for (const check of await checks.all()) {
    const icon = (await check.locator("> .icon").boundingBox())!;
    const text = (await check.locator("> span").last().boundingBox())!;
    const name = (await check.locator("strong").boundingBox())!;
    expect(icon.x + icon.width).toBeLessThanOrEqual(text.x);
    const middle = (box: { y: number; height: number }) => box.y + box.height / 2;
    expect(Math.abs(middle(icon) - middle(name))).toBeLessThan(3);
  }
});
