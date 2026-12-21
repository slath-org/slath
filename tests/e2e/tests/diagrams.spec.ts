// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Mermaid diagrams in a rendered document (alice/mono's docs/flows.md):
// drawn by the server in the page's theme, zoomed by buttons, a level
// menu, and keys, shown full screen, with their source as text; one that can't be drawn
// shows as code with a note. Also the documentation's diagrams, drawn
// into its pages. Runs in every cell, since the theme decides which
// drawing shows. What the drawings may contain is tested in the
// compat suite and the markup crate.
import { USERS, expect, expectAccessible, signIn, tapOrClick, test } from "../fixtures";

const DOC = "/alice/mono/blob/main/docs/flows.md";
const NAME = "Request flow: A request is parsed, evaluated, and answered";

/** The zoom level a diagram's controls show, as a number of percent. */
async function level(figure: import("@playwright/test").Locator): Promise<number> {
  return Number((await figure.locator("output.visually-hidden").textContent())?.replace("%", ""));
}

test("conf_git_15_diagrams_show_in_the_page_theme", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto(DOC);
  const figure = page.locator("figure.diagram").first();
  const light = figure.locator(":scope > .diagram-view img.diagram-light");
  const dark = figure.locator(":scope > .diagram-view img.diagram-dark");
  // One drawing per theme, and the page's theme shows one: the system's
  // (set here, as not every engine takes the cell's), or the one chosen
  // under Appearance. Both have loaded: the CSP lets data: images in.
  for (const scheme of ["dark", "light"] as const) {
    await page.emulateMedia({ colorScheme: scheme });
    await expect(scheme === "dark" ? dark : light).toBeVisible();
    await expect(scheme === "dark" ? light : dark).toBeHidden();
  }
  await page.evaluate(() => (document.documentElement.dataset.theme = "dark"));
  await expect(dark).toBeVisible();
  await expect(light).toBeHidden();
  await page.evaluate(() => delete document.documentElement.dataset.theme);
  await page.emulateMedia({ colorScheme: test.info().project.use.colorScheme ?? "light" });
  for (const img of [light, dark]) {
    await expect.poll(() => img.evaluate((i: HTMLImageElement) => i.complete && i.naturalWidth > 0)).toBe(true);
  }
  await expect(page.getByRole("img", { name: NAME })).toHaveCount(1);
  await expect(page.getByRole("group", { name: NAME })).toBeVisible();
  // The source is the diagram as text.
  await tapOrClick(page, figure.getByText("Diagram source"));
  await expect(figure.locator("details code")).toContainText("request[Request] --> parse[Parse]");
  // One that can't be drawn says why and shows its code.
  await expect(page.getByText(/This diagram couldn't be drawn: Mermaid can't read it/)).toBeVisible();
  await expect(page.locator(".diagram-failed code")).toContainText("broken -->");
  await expectAccessible(page);
});

test("conf_git_15_diagrams_zoom_by_buttons_and_keys", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto(DOC);
  // The wide one starts fitted into its box, smaller than its natural size.
  const figure = page.locator("figure.diagram", { has: page.getByRole("group", { name: "Release stages" }) });
  const view = figure.locator(":scope > .diagram-view");
  const menu = figure.getByRole("combobox", { name: "Zoom level" });
  await expect(menu.locator("option:checked")).toHaveText(/^Fit \(\d+%\)$/);
  const fitted = await level(figure);
  expect(fitted).toBeLessThan(100);
  const width = async () => (await view.locator("img:visible").boundingBox())!.width;
  const before = await width();
  await tapOrClick(page, figure.getByRole("button", { name: "Zoom in" }));
  await expect.poll(() => level(figure)).toBeGreaterThan(fitted);
  expect(await width()).toBeGreaterThan(before);
  // Zoomed in, the box scrolls to show the rest.
  expect(await view.evaluate((v) => v.scrollWidth > v.clientWidth)).toBe(true);
  await tapOrClick(page, figure.getByRole("button", { name: "Zoom out" }));
  await expect.poll(() => level(figure)).toBe(fitted);
  // On the focused box: + zooms in, - out, 0 fits.
  await view.focus();
  await page.keyboard.press("+");
  await expect.poll(() => level(figure)).toBeGreaterThan(fitted);
  await page.keyboard.press("-");
  await page.keyboard.press("-");
  await expect.poll(() => level(figure)).toBeLessThan(fitted);
  await page.keyboard.press("0");
  await expect.poll(() => level(figure)).toBe(fitted);
  // The menu: 100% shows the natural size, a level between the listed
  // ones is an entry of its own, Fit fits again; 1 is 100% too.
  const natural = Number(await view.locator("img:visible").getAttribute("width"));
  await menu.selectOption("100");
  await expect.poll(() => level(figure)).toBe(100);
  expect(Math.round(await width())).toBe(natural);
  await tapOrClick(page, figure.getByRole("button", { name: "Zoom in" }));
  await expect(menu.locator("option:checked")).toHaveText("125%");
  await menu.selectOption("fit");
  await expect.poll(() => level(figure)).toBe(fitted);
  await expect(menu.locator("option[data-other]")).toHaveCount(0);
  await view.focus();
  await page.keyboard.press("1");
  await expect.poll(() => level(figure)).toBe(100);
  await expect(menu).toHaveValue("100");
  await expectAccessible(page);
});

test("conf_git_15_diagrams_open_full_screen", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto(DOC);
  const figure = page.locator("figure.diagram").first();
  const open = figure.getByRole("button", { name: "Full screen" });
  await tapOrClick(page, open);
  const dialog = page.getByRole("dialog", { name: NAME });
  await expect(dialog).toBeVisible();
  // The diagram fills the dialog's room, larger than in the page.
  await expect(dialog.getByRole("img", { name: NAME })).toBeVisible();
  const inPage = (await figure.locator(":scope > .diagram-view").boundingBox())!;
  const full = (await dialog.locator(".diagram-view").boundingBox())!;
  expect(full.height).toBeGreaterThan(inPage.height);
  await tapOrClick(page, dialog.getByRole("button", { name: "Zoom in" }));
  await expect.poll(() => level(dialog)).toBeGreaterThan(0);
  await expectAccessible(page);
  await page.keyboard.press("Escape");
  await expect(dialog).toBeHidden();
  await expect(open).toBeFocused();
});

test("conf_git_15_diagrams_scroll_without_scripts", async ({ browser, baseURL }) => {
  const ctx = await browser.newContext({ javaScriptEnabled: false, baseURL });
  const page = await ctx.newPage();
  await signIn(page, USERS.alice);
  await page.goto(DOC);
  const figure = page.locator("figure.diagram", { has: page.getByRole("group", { name: "Release stages" }) });
  // No controls, the drawing at its natural size, the box scrolls.
  await expect(figure.getByRole("button")).toHaveCount(0);
  const view = figure.locator(":scope > .diagram-view");
  expect(await view.evaluate((v) => v.scrollWidth > v.clientWidth)).toBe(true);
  await expect(figure.locator("details summary")).toHaveText("Diagram source");
  await ctx.close();
});

// The documentation's diagrams are drawn into its pages, which follow the
// color scheme alone: the matching drawing shows, named by its title,
// with its source in a disclosure below, and the page stays accessible.
test("conf_docs_01_diagrams_show_the_drawing_of_the_color_scheme", async ({ page }) => {
  await page.goto("/-/docs/dev/architecture.html");
  const dark = await page.evaluate(() => matchMedia("(prefers-color-scheme: dark)").matches);
  const figure = page.locator("figure.diagram").first();
  const shown = figure.locator(dark ? "img.diagram-dark" : "img.diagram-light");
  await expect(shown).toBeVisible();
  await expect(shown).toHaveAttribute("alt", /^Processes of a Slath installation/);
  expect(await shown.evaluate((img: HTMLImageElement) => img.complete && img.naturalWidth > 0)).toBe(true);
  await expect(figure.locator(dark ? "img.diagram-light" : "img.diagram-dark")).toBeHidden();
  const source = figure.locator("details.diagram-source");
  await expect(source.locator("pre")).toBeHidden();
  await tapOrClick(page, source.locator("summary"));
  await expect(source.locator("pre")).toContainText("flowchart TB");
  await expectAccessible(page);
});

test("conf_docs_01_screenshots_show_the_version_of_the_color_scheme", async ({ page }) => {
  await page.goto("/-/docs/user/merge-requests.html");
  const dark = await page.evaluate(() => matchMedia("(prefers-color-scheme: dark)").matches);
  const figure = page.locator("figure.shot").first();
  await figure.scrollIntoViewIfNeeded();
  const shown = figure.locator(dark ? "a.shot-dark" : "a.shot-light");
  await expect(shown).toBeVisible();
  await expect(figure.locator(dark ? "a.shot-light" : "a.shot-dark")).toBeHidden();
  // Linked to its full-size file, which loads from the instance.
  await expect(shown).toHaveAttribute("href", dark ? "images/merge-request-dark.webp" : "images/merge-request-light.webp");
  const img = shown.locator("img");
  await expect(img).toHaveAttribute("alt", /^The merge request Coupon codes at checkout/);
  await expect.poll(() => img.evaluate((i: HTMLImageElement) => i.complete && i.naturalWidth > 0)).toBe(true);
  // At most its own size (taken at twice the density), never wider than the text.
  const size = await img.evaluate((i: HTMLImageElement) => ({ shown: i.getBoundingClientRect().width, natural: i.naturalWidth, column: i.closest("main")!.clientWidth }));
  expect(size.shown).toBeLessThanOrEqual(size.natural / 2 + 1);
  expect(size.shown).toBeLessThanOrEqual(size.column);
  await expect(figure.locator("figcaption")).toHaveText("A merge request and its readiness card");
  await expectAccessible(page);
});
