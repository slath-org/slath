// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Motion: menus open from their button and presses show, but only without
// a reduced-motion preference; with one, nothing moves and everything ends
// in its final state. (The other specs run with reduced motion.)
import { type Page } from "@playwright/test";
import { USERS, expect, signIn, test } from "../fixtures";

/** Opens the account menu; its panel's transition properties and duration. */
async function menuTransition(page: Page): Promise<{ property: string; duration: string }> {
  const menu = page.locator("details.account-menu");
  await menu.locator("summary").click();
  await expect(menu.locator(".menu-panel")).toBeVisible();
  return menu.locator(".menu-panel").evaluate((el) => {
    const s = getComputedStyle(el);
    return { property: s.transitionProperty, duration: s.transitionDuration };
  });
}

test.describe("without a reduced-motion preference", () => {
  test.use({ reducedMotion: "no-preference" });

  test("motion_runs_with_the_tokens_durations", async ({ page }) => {
    await signIn(page, USERS.alice);
    await page.goto("/");
    // It fades and slides, for the token's duration.
    const t = await menuTransition(page);
    expect(t.property).toContain("opacity");
    expect(t.property).toContain("translate");
    expect(t.duration).toContain("0.2s");
    // The panel ends fully shown.
    await expect(page.locator("details.account-menu .menu-panel")).toHaveCSS("opacity", "1");
  });

  test("the_account_menu_opens_over_the_page", async ({ page }) => {
    await signIn(page, USERS.alice);
    await page.goto("/alice/demo/merge-requests/1");
    const menu = page.locator("details.account-menu");
    await menu.locator("summary").click();
    // Each of its entries is what's on top where it shows.
    for (const name of ["Settings", "Sign out"]) {
      const item = menu.getByRole(name === "Settings" ? "link" : "button", { name, exact: true });
      const box = (await item.boundingBox())!;
      const onTop = await page.evaluate(
        ([x, y]) => document.elementFromPoint(x, y)?.closest("details.account-menu") !== null,
        [box.x + box.width / 2, box.y + box.height / 2],
      );
      expect(onTop, `${name} is covered`).toBe(true);
    }
  });

  test("moving_to_another_page_settles_in_quickly_and_moves_nothing_that_stays", async ({ page }) => {
    test.skip(!!test.info().project.use.hasTouch, "the side menu is a drawer there");
    await signIn(page, USERS.alice);
    await page.goto("/alice/demo/merge-requests");
    // From further down the page: the next page starts at its top.
    await page.mouse.wheel(0, 300);
    await expect.poll(() => page.evaluate(() => scrollY)).toBeGreaterThan(0);
    // Every frame while the page changes: where the top bar and the side
    // menu are, the scroll, and the heading shown.
    await page.evaluate(() => {
      const w = window as unknown as { frames: string[]; sampling: boolean };
      w.frames = [];
      w.sampling = true;
      const sample = () => {
        const bar = Math.round(document.querySelector(".site-nav")!.getBoundingClientRect().top + scrollY);
        const menu = Math.round(document.querySelector("#app-sidebar")!.getBoundingClientRect().top + scrollY);
        const h1 = document.querySelector("#main h1")?.textContent ?? "";
        w.frames.push(`${h1}|${scrollY}|${bar}|${menu}`);
        if (w.sampling) requestAnimationFrame(sample);
      };
      requestAnimationFrame(sample);
    });
    await page.getByRole("navigation", { name: "Repository", exact: true }).getByRole("link", { name: "Issues" }).click();
    await expect(page.getByRole("heading", { level: 1 })).toHaveText("Issues");
    // The new page's content settles in for the fast motion token.
    await expect(page.locator(".app-main")).toHaveCSS("transition-duration", "0.1s");
    await page.waitForTimeout(300);
    const frames = await page.evaluate(() => {
      const w = window as unknown as { frames: string[]; sampling: boolean };
      w.sampling = false;
      return w.frames;
    });
    const after = frames.filter((f) => f.startsWith("Issues|"));
    expect(after.length).toBeGreaterThan(0);
    // Once it's there, it's at its top in every frame, and the top bar
    // and the side menu sit where they always do.
    const places = new Set(after.map((f) => f.split("|").slice(1).join("|")));
    expect(places.size, after.join(", ")).toBe(1);
    expect(after[0].split("|")[1], "the new page showed scrolled").toBe("0");
    await expect(page.locator(".app-main")).toHaveCSS("opacity", "1");
  });
});

test("conf_a11y_01_reduced_motion_turns_motion_off", async ({ page }) => {
  // This spec file's default: the preference asks for less motion.
  await signIn(page, USERS.alice);
  await page.goto("/");
  expect((await menuTransition(page)).duration).toBe("0s");
  // Moving to another page changes it at once.
  await expect(page.locator(".app-main")).toHaveCSS("transition-duration", "0s");
  await expect(page.locator("details.account-menu .menu-panel")).toHaveCSS("opacity", "1");
  // A press doesn't scale the button.
  const scale = await page.getByRole("link", { name: "Search or jump to…" }).evaluate(() => {
    const b = document.querySelector<HTMLElement>(".button")!;
    return getComputedStyle(b).transitionProperty;
  });
  expect(scale).not.toContain("scale");
});
