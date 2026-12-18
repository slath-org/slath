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

  test("moving_to_another_page_moves_nothing_that_stays", async ({ page }) => {
    test.skip(!!test.info().project.use.hasTouch, "the side menu is a drawer there");
    await signIn(page, USERS.alice);
    await page.goto("/alice/demo/merge-requests");
    // From further down the page: the next page starts at its top.
    await page.mouse.wheel(0, 300);
    await expect.poll(() => page.evaluate(() => scrollY)).toBeGreaterThan(0);
    // A slow transition, so it can be caught while it runs: each frame,
    // any view transition animation plays at a twentieth of its speed.
    await page.evaluate(() => {
      const slow = () => {
        for (const a of document.getAnimations()) {
          if (((a.effect as KeyframeEffect | null)?.pseudoElement ?? "").includes("view-transition")) a.playbackRate = 0.05;
        }
        requestAnimationFrame(slow);
      };
      requestAnimationFrame(slow);
    });
    await page.getByRole("navigation", { name: "Repository", exact: true }).getByRole("link", { name: "Issues" }).click();
    // While the page's body cross-fades …
    await expect
      .poll(() =>
        page.evaluate(() =>
          document.getAnimations().some((a) => ((a.effect as KeyframeEffect | null)?.pseudoElement ?? "").includes("view-transition-new(page)")),
        ),
      )
      .toBe(true);
    // … what stays (the top bar, the side menu, the whole-page snapshot
    // behind them) doesn't move: nothing animates there, and the old top
    // bar and side menu are hidden, so they show their new state at once.
    const moving = await page.evaluate(() =>
      document
        .getAnimations()
        .map((a) => (a.effect as KeyframeEffect | null)?.pseudoElement ?? "")
        .filter((p) => p.includes("view-transition")),
    );
    expect(moving.filter((p) => !p.includes("(page)")), moving.join(", ")).toEqual([]);
    const hidden = await page.evaluate(() =>
      ["site-header", "side-menu"].map((n) => getComputedStyle(document.documentElement, `::view-transition-old(${n})`).display),
    );
    expect(hidden).toEqual(["none", "none"]);
    // The new page is captured at the top, where it stays: no scroll
    // inside the swap moves the snapshots (htmx's own scroll for boosted
    // swaps once shifted them by a few pixels, then jumped back).
    const placed = await page.evaluate(() => ({
      scroll: scrollY,
      bar: new DOMMatrix(getComputedStyle(document.documentElement, "::view-transition-group(site-header)").transform).f,
    }));
    expect(placed).toEqual({ scroll: 0, bar: 0 });
    await expect(page.getByRole("heading", { level: 1 })).toHaveText("Issues");
  });
});

test("conf_a11y_01_reduced_motion_turns_motion_off", async ({ page }) => {
  // This spec file's default: the preference asks for less motion.
  await signIn(page, USERS.alice);
  await page.goto("/");
  expect((await menuTransition(page)).duration).toBe("0s");
  // Moving to another page doesn't go through a view transition.
  expect(await page.evaluate(() => (window as unknown as { htmx: { config: { transitions: boolean } } }).htmx.config.transitions)).toBe(false);
  await expect(page.locator("details.account-menu .menu-panel")).toHaveCSS("opacity", "1");
  // A press doesn't scale the button.
  const scale = await page.getByRole("link", { name: "Search or jump to…" }).evaluate(() => {
    const b = document.querySelector<HTMLElement>(".button")!;
    return getComputedStyle(b).transitionProperty;
  });
  expect(scale).not.toContain("scale");
});
