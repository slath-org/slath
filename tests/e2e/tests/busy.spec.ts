// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Busy states: what arrives later than the page shows its state only
// after the busy delay, says "Loading…" once, keeps its layout, and a
// submit that takes a while can't be sent twice.
import { USERS, expect, signIn, tapOrClick, test } from "../fixtures";

test("busy_signs_wait_for_the_delay_and_announce_once", async ({ page }) => {
  test.skip(!!test.info().project.use.hasTouch, "the side menu is a drawer there; the frame swap is the same");
  await signIn(page, USERS.alice);
  await page.goto("/alice/demo/issues");
  // A slow page load inside the frame.
  let release!: () => void;
  const held = new Promise<void>((r) => (release = r));
  await page.route("**/alice/demo/merge-requests", async (route) => {
    await held;
    await route.continue();
  });
  const frame = page.locator("#app-frame");
  const status = page.locator("#busy-status");
  await expect(status).toHaveText("");
  await tapOrClick(page, page.getByRole("navigation", { name: "Repository", exact: true }).getByRole("link", { name: "Merge requests" }));
  await expect(frame).toHaveAttribute("aria-busy", "true");
  // Not at once: the bar is still transparent, nothing is said yet.
  const opacity = () => frame.evaluate((el) => getComputedStyle(el, "::before").opacity);
  expect(await opacity()).toBe("0");
  await expect(status).toHaveText("");
  // After the delay: the bar shows, and "Loading…" is said once.
  await expect.poll(opacity).toBe("1");
  await expect(status).toHaveText(/^Loading…/);
  release();
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Merge requests");
  await expect(frame).not.toHaveAttribute("aria-busy", "true");
  await expect(status).toHaveText("");
});

test("a_slow_submit_shows_its_spinner_and_is_sent_once", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/-/settings/emails");
  let posts = 0;
  let release!: () => void;
  const held = new Promise<void>((r) => (release = r));
  await page.route("**/-/settings/emails", async (route) => {
    if (route.request().method() === "POST") {
      posts++;
      await held;
    }
    await route.continue();
  });
  await page.getByRole("textbox", { name: "Email address" }).fill("busy@example.org");
  // While a form's navigation is pending the page can't be inspected, so
  // both submits and the reading happen in one go in the page.
  const result = await page.evaluate(() => {
    const form = document.querySelector<HTMLFormElement>('form[action="/-/settings/emails"]')!;
    const button = form.querySelector("button")!;
    form.requestSubmit(button);
    const busy = button.getAttribute("aria-busy");
    let refused = false;
    // Registered after the page's own listener, so it sees its decision.
    document.addEventListener("submit", (e) => (refused = e.defaultPrevented), { once: true });
    form.requestSubmit(button);
    return { busy, refused };
  });
  expect(result).toEqual({ busy: "true", refused: true });
  release();
  await expect(page.getByText("busy@example.org").first()).toBeVisible();
  expect(posts).toBe(1);
});

test("a_skeleton_keeps_the_size_of_the_text_it_stands_for", { tag: "@catalog" }, async ({ page }) => {
  await page.goto("/-/design/messages");
  const cell = page.locator("section[aria-labelledby=busy] .pending").first();
  const row = cell.locator("xpath=ancestor::tr");
  const text = page.locator("section[aria-labelledby=busy] tbody td").first();
  const c = await cell.boundingBox();
  const t = await text.boundingBox();
  expect(c!.height).toBeGreaterThan(0);
  // The pending cell is as tall as the line of text next to it.
  expect(Math.abs((await row.boundingBox())!.height - t!.height)).toBeLessThan(1);
});

test("conf_a11y_01_values_arriving_into_a_skeleton_shift_nothing", { tag: "@catalog" }, async ({ page }) => {
  await page.goto("/-/design/messages");
  const shift = await page.evaluate(async () => {
    const region = document.querySelector<HTMLElement>("section[aria-labelledby=busy] .table-wrap[aria-busy]")!;
    region.scrollIntoView();
    let total = 0;
    new PerformanceObserver((list) => {
      for (const e of list.getEntries() as unknown as { value: number; hadRecentInput: boolean }[]) {
        if (!e.hadRecentInput) total += e.value;
      }
    }).observe({ type: "layout-shift", buffered: false });
    await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
    // What the table's reload does: the values arrive, the region is done.
    for (const p of region.querySelectorAll(".pending")) p.replaceWith("Change it on main");
    region.removeAttribute("aria-busy");
    await new Promise((r) => setTimeout(r, 300));
    return total;
  });
  expect(shift).toBeLessThan(0.01);
});
