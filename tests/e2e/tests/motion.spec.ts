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
});

test("conf_a11y_01_reduced_motion_turns_motion_off", async ({ page }) => {
  // This spec file's default: the preference asks for less motion.
  await signIn(page, USERS.alice);
  await page.goto("/");
  expect((await menuTransition(page)).duration).toBe("0s");
  await expect(page.locator("details.account-menu .menu-panel")).toHaveCSS("opacity", "1");
  // A press doesn't scale the button.
  const scale = await page.getByRole("link", { name: "Search or jump to…" }).evaluate(() => {
    const b = document.querySelector<HTMLElement>(".button")!;
    return getComputedStyle(b).transitionProperty;
  });
  expect(scale).not.toContain("scale");
});
